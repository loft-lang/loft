// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@FR-E-Truthy`, @C69 — which value becomes a `boolean` by itself.  Only one whose type has a `?`: it
//! asks whether the value is there.  Every other test is written out, and the refusal here shows
//! how.  Asked where the program's text is read (a condition, `!`, a slot declared `boolean`),
//! never where an operator is built: the parser makes tests of its own (a `null =>` arm, the end
//! of a loop) and those stay.

use super::{Deps, Level, Parser, Position, Type, Value, diagnostic_format};

impl Parser {
    /// Refuse `code`, of type `tp`, where the program reads it as a `boolean` and its type has no
    /// `?`.  `place` names the reader (`` `if` ``, "parameter 1 of `show`").  True when refused.
    pub(crate) fn refuse_truth_of_present(
        &mut self,
        code: &Value,
        tp: &Type,
        place: &str,
        at: Option<&Position>,
    ) -> bool {
        if self.first_pass || self.has_a_truth(code, tp) {
            return false;
        }
        let (shown, cure) = self.written_test(code, tp);
        let msg = format!(
            "{place} needs a `boolean`, and this is {shown}, which becomes one by itself only \
             with a `?` in its type — write the test: {cure}"
        );
        let at = at.copied().or_else(|| code.span_pos().copied());
        if let Some(at) = &at {
            diagnostic_at!(
                self.lexer,
                at,
                Level::Error,
                code = "test-not-written",
                "{msg}"
            );
        } else {
            diagnostic!(self.lexer, Level::Error, code = "test-not-written", "{msg}");
        }
        for (title, condition) in [
            (
                "write the test — `n != 0`, `len(v) > 0`, `s != \"\"`",
                "the question is what the value holds",
            ),
            (
                "declare the value with a `?` (`n: integer?`)",
                "the question is whether the value is there",
            ),
        ] {
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: title.to_string(),
                condition: Some(condition.to_string()),
                edit: None,
                concept: "truthiness",
                concept_ref: "@F12",
            });
        }
        true
    }

    /// Is this value a `boolean`, or one that may be absent by its declared type?  A name a guard
    /// proved present keeps the `?` it was declared with.
    fn has_a_truth(&self, code: &Value, tp: &Type) -> bool {
        if Self::is_untyped_empty_literal(code, tp) {
            return false;
        }
        let read = tp.peel_link();
        if tp.link_nullable()
            || self.data.is_nullable_wrapper(read)
            || matches!(
                read,
                Type::Boolean | Type::Null | Type::Never | Type::Void | Type::Unknown(_)
            )
        {
            return true;
        }
        matches!(code.unspan(), Value::Var(v) if self.vars.may_be_absent(*v))
            || self.proven_capture(code)
    }

    /// What the value is, and the tests that can be written for it, on the name where it has one.
    fn written_test(&self, code: &Value, tp: &Type) -> (String, String) {
        let name = match code.unspan() {
            Value::Var(v) if !self.vars.name(*v).starts_with('_') => self
                .vars
                .name(*v)
                .split('#')
                .next()
                .unwrap_or("x")
                .to_string(),
            _ => "x".to_string(),
        };
        let base = tp.peel_link().clone();
        let shown = match &base {
            // (A slice is read as the vector it makes.)
            Type::Iterator(elm, ..) if Self::slice_shaped(code) => format!(
                "a value of type `{}`",
                Type::Vector(elm.clone(), Deps::none()).source_name(&self.data)
            ),
            Type::Unknown(_) | Type::Iterator(..) => "a list".to_string(),
            _ => format!("a value of type `{}`", base.source_name(&self.data)),
        };
        let value = match &base {
            Type::Integer(_) => format!("`{name} != 0`"),
            Type::Float | Type::Single => format!("`{name} != 0.0`"),
            Type::Text(_) => format!("`{name} != \"\"`"),
            Type::Unknown(_)
            | Type::Vector(..)
            | Type::Hash(..)
            | Type::Sorted(..)
            | Type::Index(..)
            | Type::Iterator(..) => return (shown, format!("`len({name}) > 0`")),
            Type::Enum(d, ..) if self.answers_ok(*d) => return (shown, format!("`{name}.ok()`")),
            _ => return (shown, format!("`{name} != null`")),
        };
        if base.non_null_slot_reads_null() {
            (
                shown,
                format!("{value}, or `{name} != null` for a value that is there"),
            )
        } else {
            (shown, value)
        }
    }

    /// Has the enum a method `ok`, as the result of a file operation has?
    fn answers_ok(&self, enum_d: u32) -> bool {
        let name = self.data.def(enum_d).name();
        self.data
            .def_nr(&format!("t_{}{name}_ok", name.chars().count()))
            != u32::MAX
    }
}
