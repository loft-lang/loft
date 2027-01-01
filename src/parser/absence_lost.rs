// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! @F2 — `absence-lost`: a null test or a `??` behind a chain whose `?` answered the absence
//! before it (`@FR-N-Chain`, loft#3678).

use super::Parser;
use crate::data::{Type, Value};
use crate::diagnostics::{Level, diagnostic_format};
use crate::lexer::Position;

/// A chain with a `?` inside it, `v[i]?.n`: nothing behind that `?` can be absent any more.
pub(crate) struct DefaultedChain {
    start: Position,
    end: Position,
    /// The chain as written without its `?`s, where it stands on one line.
    without: Option<String>,
    /// The last `?` inside the chain.
    mark: Position,
    /// What stands before that `?`, as written.
    absent: Option<String>,
    /// The value the chain gives for an absent one, as its constant; `None` where that is no
    /// constant.
    gives: Option<Value>,
    tp: Type,
}

/// The `?` links of the operand being read.
#[derive(Default)]
pub(super) struct DefaultLinks {
    marks: Vec<Position>,
    /// A step stands behind the last of them.
    inside: bool,
}

impl DefaultLinks {
    pub(super) fn defaulted(&mut self, at: Position) {
        self.marks.push(at);
        self.inside = false;
    }

    /// A step of the chain: an index or a `!` has an absence of its own, a member has none.
    pub(super) fn step(&mut self, member: bool) {
        if member {
            self.inside = !self.marks.is_empty();
        } else {
            self.marks.clear();
            self.inside = false;
        }
    }
}

impl Parser {
    /// The operand from `start` to the cursor has been read, its value `code` of type `tp`.
    pub(super) fn chain_read(
        &mut self,
        links: &DefaultLinks,
        start: Position,
        code: &Value,
        tp: &Type,
    ) {
        self.defaulted_chain = None;
        let Some(mark) = links.marks.last().filter(|_| links.inside) else {
            return;
        };
        if self.first_pass
            || matches!(tp, Type::Optional(_) | Type::Unknown(_))
            || matches!(tp.base(), Type::Void | Type::Never | Type::Null)
            || self.call_declares_nullable(code)
        {
            return;
        }
        let end = *self.lexer.peek_pos();
        let written = self.lexer.consumed_end();
        let mut without = self.lexer.text_between(&start, &links.marks[0]);
        for (i, at) in links.marks.iter().enumerate() {
            let from = Position {
                pos: at.pos + 1,
                ..*at
            };
            let to = links.marks.get(i + 1).unwrap_or(&written);
            without = without
                .zip(self.lexer.text_between(&from, to))
                .map(|(a, b)| a + &b);
        }
        let gives = self
            .member_read
            .filter(|_| self.last_called == u32::MAX)
            .and_then(|(d, f)| self.data.def(d).attributes().get(f))
            .map(|a| a.value.unspan().clone())
            .filter(|v| !matches!(v, Value::Null));
        // What the `redundant-*` notices would say of the last member, this says of the chain.
        self.expr_not_null = false;
        self.defaulted_chain = Some(DefaultedChain {
            start,
            end,
            without,
            mark: *mark,
            absent: self.lexer.text_between(&start, mark),
            gives,
            tp: tp.clone(),
        });
    }

    /// The chain with a `?` in it that is all of the operand from `start` to `end`.
    pub(super) fn take_defaulted_chain(
        &mut self,
        start: &Position,
        end: (u32, u32),
    ) -> Option<DefaultedChain> {
        self.defaulted_chain
            .take()
            .filter(|c| c.start == *start && (c.end.line, c.end.pos) == end)
    }

    /// `@FR-N-Chain` (loft#3678) — `chain` stands on one side of `operator` and `other` on the
    /// other side: a `??` value, or a null it is compared with.
    pub(super) fn warn_absence_lost(
        &mut self,
        chain: &DefaultedChain,
        operator: &str,
        other: Option<&str>,
    ) {
        let other = other.unwrap_or("");
        if operator == "??" && self.gives_the_same(chain, other) {
            return;
        }
        let absent = match &chain.absent {
            Some(a) if !a.is_empty() => format!("where `{a}` is absent"),
            _ => "where the value before it is absent".to_string(),
        };
        let lost = if operator != "??" {
            "this test never sees that it is".to_string()
        } else if other.is_empty() {
            "this `??` is not reached".to_string()
        } else {
            format!("this `?? {other}` is not reached")
        };
        let cure = match &chain.without {
            Some(without) if operator == "??" && !other.is_empty() => {
                format!("write `{without} ?? {other}`")
            }
            Some(without) if operator != "??" => format!("write `{without} {operator} null`"),
            _ => "leave that `?` out".to_string(),
        };
        diagnostic_at!(
            self.lexer,
            &chain.mark,
            Level::Warning,
            code = "absence-lost",
            "This `?` gives an empty value {absent}, so {lost} — {cure}"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: cure,
            condition: Some("an absent value should be seen here".to_string()),
            edit: None,
            concept: "null coalescing",
            concept_ref: "@F2",
        });
    }

    /// Is `other`, as written, what the chain gives for an absent value anyway?
    fn gives_the_same(&self, chain: &DefaultedChain, other: &str) -> bool {
        let number = |t: &str| t.trim_end_matches('f').replace('_', "").parse::<f64>().ok();
        match (&chain.gives, chain.tp.base()) {
            (Some(Value::Int(n)), Type::Integer(_)) => {
                other.replace('_', "").parse::<i64>() == Ok(i64::from(*n))
            }
            (Some(Value::Long(n)), Type::Integer(_)) => {
                other.replace('_', "").parse::<i64>() == Ok(*n)
            }
            (Some(Value::Float(n)), _) => number(other) == Some(*n),
            (Some(Value::Single(n)), _) => number(other) == Some(f64::from(*n)),
            (Some(Value::Boolean(b)), _) => other == if *b { "true" } else { "false" },
            (Some(Value::Text(t)), _) => {
                other.strip_prefix('"').and_then(|o| o.strip_suffix('"')) == Some(t.as_str())
            }
            (Some(_), _) => false,
            (None, Type::Integer(_) | Type::Float | Type::Single) => number(other) == Some(0.0),
            (None, Type::Text(_)) => other == "\"\"",
            (None, Type::Boolean) => other == "false",
            (None, Type::Enum(e, false, _)) => {
                let first = self.data.def(*e).attributes().first();
                first.is_some_and(|f| other == f.name || other.ends_with(&format!(".{}", f.name)))
            }
            (None, Type::Vector(..) | Type::Hash(..) | Type::Sorted(..) | Type::Index(..)) => {
                other == "[]"
            }
            (None, Type::Reference(..)) => other
                .strip_suffix('}')
                .is_some_and(|o| o.trim_end().ends_with('{')),
            _ => false,
        }
    }
}
