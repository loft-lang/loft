// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! The advice lints a function body earns after it is parsed — a byte index driven by a
//! character length, a cognitive complexity past the limit, too many parameters, a cluster of
//! trailing boolean flags.  Advice never gates (DIAGNOSTICS.md § Two tiers).  Beside them, the
//! one WARNING of a routine's shape: its length against the coding standard's bar (@C199).

use super::{Level, Parser, Type, Value, diagnostic_format};

/// `LOFT_NO_SELF_PLACE=1` switches `self-compare` and `self-assign` off.
fn told_of_itself() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_SELF_PLACE").is_none())
}

/// Do `a` and `b` name one variable, or one field, element or tuple member of it?
pub(super) fn same_named(data: &crate::data::Data, a: &Value, b: &Value) -> bool {
    fn of_variable(v: &Value) -> bool {
        match v.unspan() {
            Value::Var(_) => true,
            Value::Call(_, args) => args.first().is_some_and(of_variable),
            _ => false,
        }
    }
    match (a.unspan(), b.unspan()) {
        (x @ Value::TupleGet(..), y) => x == y,
        // (`fit::same_place` has no read of a character of a text.)
        (Value::Call(d, xs), Value::Call(e, ys))
            if d == e && data.def(*d).name() == "OpTextCharacter" =>
        {
            same_named(data, &xs[0], &ys[0]) && super::fit::same_place(data, &xs[1], &ys[1])
        }
        (x, y) => of_variable(x) && super::fit::same_place(data, x, y),
    }
}

/// A division of whole numbers, as the function wrote it.
pub(crate) struct WholeDivision {
    /// The place its code carries (`Value::Span`).
    at: crate::lexer::Position,
    /// The text on each side of the `/`, where both stand on its line.
    sides: Option<(String, String)>,
    nullable: bool,
    sign: crate::lexer::Position,
    told: bool,
}

impl Parser {
    /// @PLN110 3a — warn on `for i in 0..len(s) { … s.byte_at(i) … }`.
    ///
    /// `len(text)` counts CHARACTERS while `byte_at` indexes BYTES, so this loop
    /// stops one byte short per multi-byte character. It fails in the worst way
    /// available: no diagnostic, no fault, a shorter buffer with plausible contents
    /// that ASCII input never exposes. The published `cbor` library shipped exactly
    /// this in its RFC 8949 text encoder — encoding `"José"` produced a short buffer,
    /// `decode` reported success with an empty string, and a signature over the
    /// round-trip still verified, because both sides ran the same truncating encoder.
    ///
    /// This is the `byte_at` sibling of the `text[i]` lint in `fields.rs`: the same
    /// units error, the same bound, a different read. Advisory (the types are
    /// correct) — the fix is `0..size(s)` for a byte walk, or `for c in s`.
    pub(super) fn warn_text_len_byte_index(&mut self, d_nr: u32, code: &Value) {
        if self.first_pass || self.default || !crate::keys::text_index_units_lint_enabled() {
            return;
        }
        let Value::Call(_, args) = code else { return };
        if self.data.def(d_nr).original_name() != "byte_at" || args.len() != 2 {
            return;
        }
        let Value::Var(iv) = args[1].unspan() else {
            return;
        };
        let Some(bound) = self.vars.loop_len_bound(*iv) else {
            return;
        };
        if crate::parser::operators::vec_key(&args[0], &self.data) != Some(bound) {
            return;
        }
        let iname = self.vars.name(*iv).to_string();
        diagnostic!(
            self.lexer,
            Level::Warning,
            code = "text-index-char-bound",
            "index `{iname}` walks `0..len(text)` (a character count) but `byte_at({iname})` \
             reads bytes — this truncates by one byte per multi-byte character and is silent \
             on ASCII"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: "walk bytes with `0..size(text)`".to_string(),
            condition: Some("you meant BYTES, not characters".to_string()),
            edit: None,
            concept: "len vs size",
            concept_ref: "@F97",
        });
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Mechanical,
            title: "iterate the characters with `for c in text`".to_string(),
            condition: None,
            edit: None,
            concept: "len vs size",
            concept_ref: "@F97",
        });
    }

    /// `@F97` — warn where a bound of `char_slice`, which counts characters, is a byte offset
    /// (`holds_byte_offset`): `s.char_slice(0, s.find(":")!)` takes one character too many per
    /// multi-byte character before the match, and is right on ASCII.
    pub(super) fn warn_char_slice_byte_bound(&mut self, d_nr: u32, code: &Value) {
        if self.first_pass || self.default || !crate::keys::text_index_units_lint_enabled() {
            return;
        }
        let Value::Call(_, args) = code else { return };
        if self.data.def(d_nr).name() != "t_4text_char_slice"
            || !args
                .iter()
                .skip(1)
                .take(2)
                .any(|a| self.holds_byte_offset(a))
        {
            return;
        }
        diagnostic!(
            self.lexer,
            Level::Warning,
            code = "char-slice-byte-bound",
            "`char_slice` counts characters, but this bound is a byte offset (`find`, `rfind`, \
             `size`, `#index` and `#after` answer one) — it lands too far on multi-byte text"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Mechanical,
            title: "slice by bytes: `text[a..b]`, or `text[a..]` for the rest".to_string(),
            condition: None,
            edit: None,
            concept: "len vs size",
            concept_ref: "@F97",
        });
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: "turn the offset into a count with `text[0..i].len()`".to_string(),
            condition: Some("you meant a number of CHARACTERS from there".to_string()),
            edit: None,
            concept: "len vs size",
            concept_ref: "@F97",
        });
    }

    /// Advice: this function's cognitive complexity has passed [`crate::keys::COMPLEXITY_ADVICE_AT`]
    /// — a whole algorithm in one body.
    ///
    /// Cognitive, so DEPTH is what costs: a construct is charged `1 + nesting`, an `else if`
    /// chain once per link at its own depth, and a flat `match` once however many arms it
    /// has. Eight sequential `if`s score 8 while three nested ones score 6, which is the
    /// ordering that matters — "many branches" is not "hard to follow", and only the second
    /// is worth interrupting anyone about.
    ///
    /// Counted at parse time because that is the only place the author's structure still
    /// exists: loft has no AST between the parser and the Value IR, and on the IR five `??`
    /// discharges with no author-written branch score 10 while one `for x in v` scores 5 — a
    /// reading that charges people for writing idiomatic loft.
    ///
    /// Names the deepest nesting line, because "score 93" is not actionable and "your
    /// deepest nesting is 7 levels at line 412" is.
    pub(super) fn warn_function_complexity(&mut self) {
        if self.first_pass || self.default || !crate::keys::complexity_lint_enabled() {
            return;
        }
        // Only whoever can act on it.  The cure this advice names — lift the innermost
        // part into its own function — is an edit to the function's OWN source, so a
        // consumer importing a library gets a nudge about code they cannot change:
        // three of the six bundled libraries printed one into every build that `use`d
        // them, the Lexer chapter of the reference among them.  `source_is_owned` is
        // relative to what is being built, so the library's own author still sees it
        // when they compile the library.  Same gate, same reason, as
        // `advise_group_apart`.
        if !self
            .data
            .source_is_owned(self.data.def(self.context).source)
        {
            return;
        }
        let score = self.complexity.get(&self.context).copied().unwrap_or(0);
        if score < crate::keys::COMPLEXITY_ADVICE_AT {
            return;
        }
        let (depth, line) = self
            .cc_deepest
            .get(&self.context)
            .copied()
            .unwrap_or((0, 0));
        let name = self.data.def(self.context).original_name().clone();
        let at = crate::keys::COMPLEXITY_ADVICE_AT;
        // The whole body is parsed before the score exists, so the cursor has
        // drifted to the NEXT definition — the caret pointed at the following
        // `fn` while the prose named this one, which reads as a diagnostic about
        // a function that is fine.  Point at the function's name.
        let at_pos = self.name_position(self.context);
        diagnostic_at!(
            self.lexer,
            &at_pos,
            Level::Advice,
            code = "function-complexity",
            "`{name}` scores {score} for control-flow complexity (nudge at {at}) — its \
             deepest nesting is {depth} levels, at line {line}"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: format!("lift the innermost part at line {line} into its own function"),
            condition: Some("nesting is what the score charges — a long flat sequence of branches costs almost nothing".to_string()),
            edit: None,
            concept: "functions",
            concept_ref: "@F16",
        });
    }

    /// Where definition `d`'s name is written, for advice about the function as a whole; its
    /// `position` (past the signature) where the name was not recorded.
    fn name_position(&self, d: u32) -> crate::lexer::Position {
        self.fn_name_at
            .get(&d)
            .copied()
            .unwrap_or(self.data.def(d).position)
    }

    /// `@FR-F-Unread` (@C201): a statement that calls a routine answering a value and reads
    /// nothing of it is warned; `_ = f()` says the drop is meant.  `callee` is the routine's
    /// name as its author wrote it, "a function value" or "a slice"; `at` is the statement's first
    /// token, where the cure's `_ = ` goes.
    pub(super) fn warn_dropped_result(&mut self, callee: &str, at: &crate::lexer::Position) {
        if !crate::cs_census::dropped_result_warned()
            || !crate::cs_census::package_meets_standard(at.file.as_str())
        {
            return;
        }
        let (shown, what) = match callee {
            "a function value" => (
                "the result of the call through a function value".to_string(),
                "call to drop the result",
            ),
            "a slice" => ("the slice".to_string(), "slice to drop it"),
            _ => (
                format!("the result of `{callee}`"),
                "call to drop the result",
            ),
        };
        diagnostic_at!(
            self.lexer,
            at,
            Level::Warning,
            code = "dropped-result",
            "{shown} is dropped: nothing reads it"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Mechanical,
            title: format!("write `_ = ` before the {what} on purpose"),
            condition: None,
            edit: Some(crate::diagnostics::Edit {
                line: at.line,
                col: at.pos,
                len: 0,
                text: "_ = ".to_string(),
            }),
            concept: "functions",
            concept_ref: "@F16",
        });
    }

    /// `@FR-F-Unread` (@C201, loft#3671) — a statement whose value nothing reads and whose code
    /// calls nothing and writes nothing does nothing.  Where it reads as a write misspelled
    /// (`x == 2;`, `x + 1;`) the message says the write.
    pub(super) fn warn_idle_statement(&mut self, at: &crate::lexer::Position) {
        if !crate::cs_census::dropped_result_warned()
            || !crate::cs_census::package_meets_standard(at.file.as_str())
        {
            return;
        }
        let meant = self.write_meant(at);
        let hint = match &meant {
            Some((place, write)) => format!(" — write `{write}` to change `{place}`"),
            None => String::new(),
        };
        diagnostic_at!(
            self.lexer,
            at,
            Level::Warning,
            code = "dropped-result",
            "this statement does nothing: its value is dropped, and nothing reads it{hint}"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: match meant {
                Some((_, write)) => format!("write `{write}`"),
                None => "delete the statement, or read its value".to_string(),
            },
            condition: Some("only you know what the statement was meant to do".to_string()),
            edit: None,
            concept: "functions",
            concept_ref: "@F16",
        });
    }

    /// The two sides of a comparison are parsed, the second from `at` to the cursor: do they name
    /// one place?  Asked before either is converted for the operator.
    pub(super) fn note_compared_twice(
        &mut self,
        left: &Value,
        right: &Value,
        at: &crate::lexer::Position,
    ) {
        self.compared_twice = (!self.first_pass && same_named(&self.data, left, right))
            .then(|| self.lexer.text_between(at, self.lexer.peek_pos()))
            .flatten()
            .map(|name| (name, *at));
    }

    /// The program divided one whole number by another at `sign`, `left` the text before it and the
    /// text after it up to the cursor, and the division became `code`.  Where its answer is turned
    /// into a float by itself the fraction is gone ([`Self::fraction_lost`]).  Two constants that
    /// divide without a remainder lose nothing.
    pub(super) fn note_whole_division(
        &mut self,
        code: &Value,
        tp: &crate::data::Type,
        left: Option<&str>,
        sign: crate::lexer::Position,
    ) {
        let Value::Span(spanned) = code else {
            return;
        };
        // A 32-bit file keeps the answer of an operation in 32 bits.
        let divided = match spanned.1.unspan() {
            Value::Call(n, a) if self.data.def(*n).name() == "OpNarrow32" => a[0].unspan(),
            other => other,
        };
        let Value::Call(d, args) = divided else {
            return;
        };
        if !matches!(self.data.def(*d).name(), "OpDivInt" | "OpDivIntNullable") || args.len() != 2 {
            return;
        }
        if let (Some(a), Some(b)) = (self.const_int(&args[0]), self.const_int(&args[1]))
            && a.checked_rem(b) == Some(0)
        {
            return;
        }
        let right = self
            .lexer
            .text_between(&sign, self.lexer.peek_pos())
            .map(|t| t.trim_start_matches('/').trim().to_string());
        self.whole_divisions.push(WholeDivision {
            at: spanned.0,
            sides: left.map(str::to_string).zip(right),
            nullable: matches!(tp, crate::data::Type::Optional(_)),
            sign,
            told: false,
        });
    }

    /// `code` is converted by `conversion`, without the program asking: does a division of whole
    /// numbers give its answer to a float here?
    pub(super) fn fraction_lost(&mut self, conversion: u32, code: &Value) {
        if self.first_pass || self.in_explicit_cast || self.whole_divisions.is_empty() {
            return;
        }
        let to = match self.data.def(conversion).name() {
            "OpConvFloatFromInt" => "float",
            "OpConvSingleFromInt" => "single",
            _ => return,
        };
        let mut found = Vec::new();
        self.divisions_answered(code, &mut found);
        let found: Vec<_> = found.into_iter().map(|i| (i, to)).collect();
        if let Some(trial) = &mut self.trial_divisions {
            trial.extend(found);
        } else {
            self.tell_whole_divisions(found);
        }
    }

    /// The divisions whose own answer is the value of `code`: through a block, a choice and a
    /// discharge (`!`, `?`, `??`), and not through an operator, which makes another number of it.
    fn divisions_answered(&self, code: &Value, found: &mut Vec<usize>) {
        if let Value::Span(b) = code
            && let Some(i) = self.whole_divisions.iter().rposition(|w| w.at == b.0)
        {
            found.push(i);
            return;
        }
        match code.unspan() {
            Value::If(_, yes, no) => {
                self.divisions_answered(yes, found);
                self.divisions_answered(no, found);
            }
            Value::Block(b) => {
                // A discharge keeps the value it tests in a name of the compiler's.
                if matches!(b.name, "ncc" | "ncr")
                    && let Some(Value::Set(_, kept)) = b.operators.first().map(Value::unspan)
                {
                    self.divisions_answered(kept, found);
                }
                if let Some(last) = b.operators.last() {
                    self.divisions_answered(last, found);
                }
            }
            Value::Insert(items) => {
                if let Some(last) = items.last() {
                    self.divisions_answered(last, found);
                }
            }
            _ => {}
        }
    }

    /// `@FR-C-Num` (loft#3676) — warn at each of `found`: the fraction is gone before the
    /// number became a float.
    pub(super) fn tell_whole_divisions(&mut self, found: Vec<(usize, &'static str)>) {
        for (i, to) in found {
            let d = &mut self.whole_divisions[i];
            if std::mem::replace(&mut d.told, true) {
                continue;
            }
            let (sign, nullable) = (d.sign, d.nullable);
            let (keep, whole) = match &d.sides {
                Some((l, r)) => (
                    format!("`{l} as {to} / {r}`"),
                    format!("`({l} / {r}) as {to}{}`", if nullable { "?" } else { "" }),
                ),
                None => (
                    format!("`as {to}` before the `/`"),
                    format!("the division in parentheses and `as {to}` behind it"),
                ),
            };
            diagnostic_at!(
                self.lexer,
                &sign,
                Level::Warning,
                code = "fraction-lost",
                "This `/` divides whole numbers and its answer becomes a {to}, so the fraction is gone — write {keep} to keep it, or {whole} when the whole number is meant"
            );
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: format!("write {keep}"),
                condition: Some("the fraction belongs to the answer".to_string()),
                edit: None,
                concept: "operators",
                concept_ref: "@F37",
            });
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: format!("write {whole}"),
                condition: Some("the whole number is the answer".to_string()),
                edit: None,
                concept: "operators",
                concept_ref: "@F37",
            });
        }
    }

    /// `@FR-E-Eq` (loft#3675) — a value compared with itself has one answer, whatever the value
    /// is: a null equals a null, and a NaN is one.  `code` is the comparison as it became: one that
    /// calls an operator of the program's own is the program's to answer.
    pub(super) fn warn_compared_with_itself(&mut self, operator: &str, code: &Value) {
        let Some((name, at)) = self.compared_twice.take().filter(|_| told_of_itself()) else {
            return;
        };
        if code.any_node(&mut |n| match n {
            Value::Call(d, _) => self.data.def(*d).source != crate::data::STD_SOURCE,
            Value::CallRef(..) => true,
            _ => false,
        }) {
            return;
        }
        let equality = matches!(operator, "==" | "!=");
        let hint = if equality {
            format!(" — write `{name} != null` to test that a value is there")
        } else {
            String::new()
        };
        diagnostic_at!(
            self.lexer,
            &at,
            Level::Warning,
            code = "self-compare",
            "`{name}` is compared with itself, so the answer is always the same{hint}"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: if equality {
                format!("write `{name} != null`")
            } else {
                "name the other value".to_string()
            },
            condition: Some(if equality {
                "the test was meant to ask whether a value is there".to_string()
            } else {
                "only you know which value was meant".to_string()
            }),
            edit: None,
            concept: "nullable values",
            concept_ref: "@F1",
        });
    }

    /// `@FR-E-Asgn` (loft#3675) — the right side, from `at` to the cursor, is the place it is
    /// written to.
    pub(super) fn warn_self_assign(&mut self, at: &crate::lexer::Position) {
        let Some(name) = self.lexer.text_between(at, self.lexer.peek_pos()) else {
            return;
        };
        // A record written out is built in the place itself, so its value IS the place; and a
        // write with an `else` arm asks whether it can take.
        if name.contains('{') || self.lexer.peek_token("else") || !told_of_itself() {
            return;
        }
        diagnostic_at!(
            self.lexer,
            at,
            Level::Warning,
            code = "self-assign",
            "`{name}` is assigned to itself, which changes nothing"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: "delete the statement, or name the other value".to_string(),
            condition: Some("only you know which value was meant".to_string()),
            edit: None,
            concept: "assignment",
            concept_ref: "@F15",
        });
    }

    /// The write a statement from `at` to the cursor was meant as: the place and the write, where
    /// it is `place == value` or `place + value`.
    fn write_meant(&self, at: &crate::lexer::Position) -> Option<(String, String)> {
        let (op, sign, left) = self.last_operator?;
        let write = match op {
            "==" => "=",
            "+" => "+=",
            _ => return None,
        };
        if left != *at {
            return None;
        }
        let place = self.lexer.text_between(at, &sign)?;
        let mut value_at = sign;
        value_at.pos += u32::try_from(op.len()).ok()?;
        let value = self.lexer.text_between(&value_at, self.lexer.peek_pos())?;
        let root: String = place
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        let written = place
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '[' | ']' | '!'));
        let known = self.vars.var(crate::variables::VarName::written(&root)) != u16::MAX;
        (written && known && !value.is_empty()).then(|| {
            let write = format!("{place} {write} {value}");
            (place, write)
        })
    }

    /// Does the code of a statement only work a value out: no call of a routine, and no write but to
    /// the variables of its own and the stores it makes?  Anything not known to be so answers `false`.
    ///
    /// `tp` is the value's type: one whose release runs an `OpDrop` hook is made to be released, and a
    /// statement that is refused already has none.
    pub(super) fn has_no_effect(&self, code: &Value, tp: &Type) -> bool {
        if tp.is_unknown() || self.data.type_owns_droppable_anywhere(tp) {
            return false;
        }
        let own = |v: u16| {
            !self.vars.label(v).is_empty()
                || self.vars.written_name(v).contains('#')
                || self.vars.was_loop_var(v)
        };
        let made = self.made_within(code);
        !code.any_node(&mut |n| match n {
            Value::Set(v, _) => !own(*v),
            Value::Call(d, args) => {
                let def = self.data.def(*d);
                let made_here = args
                    .first()
                    .and_then(|a| self.named_first(a))
                    .is_some_and(|v| made.contains(&v));
                !def.name().starts_with("Op")
                    || def.source != crate::data::STD_SOURCE
                    || !(crate::pure_reuse::reads_only(def.name()) || made_here)
            }
            Value::CallRef(..)
            | Value::Yield(_)
            | Value::Parallel(_)
            | Value::Return(_)
            | Value::TuplePut(..)
            | Value::RawExpr(_) => true,
            _ => false,
        })
    }

    /// The compiler's variables that hold a store `code` makes, a place in one, or a text: never a
    /// place of the program's, as the name a `match` or a walk gives one does.
    fn made_within(&self, code: &Value) -> crate::fxhash::FxHashSet<u16> {
        let mut made = crate::fxhash::FxHashSet::default();
        let mut elsewhere = crate::fxhash::FxHashSet::default();
        code.walk(&mut |n| match n {
            Value::Call(d, args) if self.data.def(*d).name() == "OpDatabase" => {
                made.extend(args.first().and_then(|a| self.named_first(a)));
            }
            Value::Set(v, to) => {
                let holds = matches!(self.vars.tp(*v).base(), Type::Text(_))
                    || matches!(to.unspan(), Value::Null)
                    || self
                        .named_first(to)
                        .is_some_and(|from| made.contains(&from));
                if holds {
                    made.insert(*v);
                } else {
                    elsewhere.insert(*v);
                }
            }
            _ => {}
        });
        made.retain(|v| !self.vars.label(*v).is_empty() && !elsewhere.contains(v));
        made
    }

    /// The variable an operand starts from, through the first operand of each operator.
    fn named_first(&self, v: &Value) -> Option<u16> {
        match v.unspan() {
            Value::Var(v) => Some(*v),
            Value::Call(d, args) if self.data.def(*d).name().starts_with("Op") => {
                args.first().and_then(|a| self.named_first(a))
            }
            _ => None,
        }
    }

    /// `@FR-F-Ends` (@C199) — a loop with no end of its own says what ends it: a `while`, a
    /// `for` over an open range, over the program's own iterator or its own generator, with
    /// none of `#ends`, `#bound`, `#endless` on the line above, is warned (`loop-without-end`).
    /// `kind` is the census's name for the loop ([`crate::cs_census`]); `at` the loop's
    /// keyword, which is where its marker is kept.  Also notes the site for the census.
    pub(super) fn check_loop_end(&mut self, kind: &'static str, at: &crate::lexer::Position) {
        if self.first_pass || self.default || self.context == u32::MAX {
            return;
        }
        let detail = self.loop_mark_detail(at);
        let marked = !detail.is_empty();
        if crate::cs_census::on() {
            crate::cs_census::note(&mut self.data, kind, self.context, at.line, detail);
        }
        if !marked {
            self.warn_loop_without_end(kind, at);
        }
    }

    /// `@FR-F-Counted` — a `while` the compiler proves ends (`sandbox::while_is_bounded`: one
    /// counter stepped toward a fixed bound by a constant every round) needs no marker, and one
    /// over it is warned stale.
    pub(super) fn check_counted_loop(&mut self, at: &crate::lexer::Position) {
        if self.default || self.context == u32::MAX || self.loop_mark_detail(at).is_empty() {
            return;
        }
        self.warn_stale_loop_mark(
            at,
            "while",
            "a counter stepped toward a fixed bound every round",
        );
    }

    /// `loop-without-end` (`@FR-F-Ends`) at `at`, for a loop of `kind` that carries no marker.
    fn warn_loop_without_end(&mut self, kind: &'static str, at: &crate::lexer::Position) {
        if !crate::cs_census::loop_without_end_warned()
            || !crate::cs_census::package_meets_standard(at.file.as_str())
        {
            return;
        }
        let what = match kind {
            "for-open-range" => "this `for` over an open range",
            "for-iterator" => "this `for` over the program's own iterator",
            "for-generator" => "this `for` over the program's own generator",
            "for-grown" => "this `for` over a collection its body adds to",
            _ => "this `while`",
        };
        diagnostic_at!(
            self.lexer,
            at,
            Level::Warning,
            code = "loop-without-end",
            "{what} has no end of its own and does not say what ends it"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: "write on the line above it `#decreases <a measure that falls every round>`, \
                    `#ends \"<what ends it>\"`, `#bound <most rounds>` or `#endless \"<why it \
                    runs on>\"`"
                .to_string(),
            condition: Some(
                "a reason a reader can check: the variable that reaches its limit, the input \
                 that runs out"
                    .to_string(),
            ),
            edit: None,
            concept: "loops",
            concept_ref: "@F16",
        });
    }

    /// `stale-loop-mark` (`@FR-F-Ends`): a marker on a `for` that ends of its own, `why` saying
    /// what ends it.  A `while` is never stale.
    pub(super) fn warn_stale_loop_mark_at(&mut self, at: &crate::lexer::Position, why: &str) {
        self.warn_stale_loop_mark(at, "for", why);
    }

    fn warn_stale_loop_mark(&mut self, at: &crate::lexer::Position, keyword: &str, why: &str) {
        if !crate::cs_census::loop_without_end_warned()
            || !crate::cs_census::package_meets_standard(at.file.as_str())
        {
            return;
        }
        diagnostic_at!(
            self.lexer,
            at,
            Level::Warning,
            code = "stale-loop-mark",
            "this `{keyword}` ends of its own ({why}) and still says what ends it"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Mechanical,
            title: "remove the loop marker on the line above the loop".to_string(),
            condition: None,
            edit: None,
            concept: "loops",
            concept_ref: "@F16",
        });
    }

    /// `@FR-F-Ends` — a `for` the 3b kinds do not name: one that ends of its own, or a walk over
    /// a collection whose end depends on what its body adds.  A marked loop that ends of its own
    /// is warned stale here; a collection walk is answered with its place, marker and all, for
    /// `check_collection_walk` once the body exists.  A standard-library cursor is neither:
    /// nothing says whether its source ends.
    pub(super) fn classify_ending_for(
        &mut self,
        source: &Value,
        in_type: &Type,
        range_open: Option<bool>,
        at: &crate::lexer::Position,
    ) -> Option<((u16, u32), u8, bool)> {
        if self.first_pass || self.default || self.context == u32::MAX {
            return None;
        }
        let marked = !self.loop_mark_detail(at).is_empty();
        // A slice or a key range arrives as an iterator over the collection it ranges over,
        // which ends or not as that collection does.
        if let Some(subject) = Self::range_subject(source, &self.data)
            && let Some((place, depth)) = crate::scopes::walk_place(&subject, &self.data)
        {
            return Some((place, depth, marked));
        }
        let why = if self.fields_of != u32::MAX {
            "`#fields` is unrolled at compile time"
        } else if range_open == Some(false) {
            "a closed range"
        } else {
            match in_type.base() {
                Type::Vector(..) | Type::Sorted(..) | Type::Index(..) => {
                    if let Some((place, depth)) = crate::scopes::walk_place(source, &self.data) {
                        return Some((place, depth, marked));
                    }
                    "its body cannot reach the collection it walks"
                }
                Type::Hash(..) | Type::Radix(..) | Type::Trie(..) => "it walks a snapshot",
                Type::Text(_) => "a text",
                _ => return None,
            }
        };
        if marked {
            self.warn_stale_loop_mark(at, "for", why);
        }
        None
    }

    /// The collection a slice (`v[a..b]`) or a key range (`c[lo..hi]`) walks: the first argument
    /// of the read that steps it — `OpGetVectorNullable` / `OpVectorRefNullable` for a vector's
    /// elements, `OpIterate` / `OpStep` for a keyed collection's records.  `None` for a range
    /// over no subject.
    fn range_subject(source: &Value, data: &crate::data::Data) -> Option<Value> {
        let Value::Iter(..) = source.unspan() else {
            return None;
        };
        let mut found = None;
        source.walk(&mut |n| {
            if found.is_none()
                && let Value::Call(d, args) = n
                && matches!(
                    data.def(*d).name(),
                    "OpGetVectorNullable" | "OpVectorRefNullable" | "OpIterate" | "OpStep"
                )
                && let Some(first) = args.first()
            {
                found = Some(first.clone());
            }
        });
        found
    }

    /// `@FR-F-Ends` — a collection walk once its body is parsed: a body that adds to the
    /// collection itself is decided here, one that adds nothing and hands it to no call too;
    /// one that hands it to a call waits for every body (`decide_loop_walks`).
    pub(super) fn check_collection_walk(
        &mut self,
        walk: ((u16, u32), u8, bool),
        body: &Value,
        at: &crate::lexer::Position,
    ) {
        let (place, depth, marked) = walk;
        let replaced = crate::scopes::walked_body(body, &self.data, place);
        let body = replaced.as_ref().unwrap_or(body);
        if crate::scopes::body_grows(
            body,
            &self.data,
            &self.vars,
            Some(&self.database),
            place,
            depth,
        ) {
            self.grown_walk(self.context, at, marked);
        } else if crate::scopes::body_hands_place(body, &self.data, place) {
            self.loop_walks.push(super::LoopWalk {
                d_nr: self.context,
                at: *at,
                place,
                depth,
                body: body.clone(),
                marked,
            });
        } else if marked {
            self.warn_stale_loop_mark(
                at,
                "for",
                "its body adds nothing to the collection it walks",
            );
        }
    }

    /// A collection walk its body adds to: counted, and warned when it carries no marker.
    fn grown_walk(&mut self, d_nr: u32, at: &crate::lexer::Position, marked: bool) {
        if crate::cs_census::on() {
            let detail = if marked { "marked" } else { "" }.to_string();
            crate::cs_census::note(&mut self.data, "for-grown", d_nr, at.line, detail);
        }
        if !marked {
            self.warn_loop_without_end("for-grown", at);
        }
    }

    /// `@FR-F-Ends` — the collection walks that hand their collection to a call, decided once
    /// every body exists: the callee map is built only when there is one to decide, and before
    /// any promotion renumbers a call's arguments, so a recorded body and its callees agree.
    pub(crate) fn decide_loop_walks(&mut self) {
        let walks = std::mem::take(&mut self.loop_walks);
        if walks.is_empty() {
            return;
        }
        let disturbed = crate::scopes::disturbed_params_map(&self.data, Some(&self.database));
        for w in walks {
            if crate::scopes::calls_grow(&w.body, &self.data, &disturbed, w.place, w.depth) {
                self.grown_walk(w.d_nr, &w.at, w.marked);
            } else if w.marked {
                self.warn_stale_loop_mark(
                    &w.at,
                    "for",
                    "its body adds nothing to the collection it walks",
                );
            }
        }
    }

    /// The coding standard's bar on a routine's length (`@FR-F-Long`, @C199): one over
    /// [`crate::cs_census::LONG_ROUTINE`] lines says why it is one routine with `#long`, and a
    /// `#long` on one within the bar says what does not hold.  Both are warnings, as the
    /// decision rules: a missing or a stale marker is what the deny-warnings rule gates.
    /// `lines` runs from the `fn` line to the line of the `}` that ends the body.  Also notes
    /// the routine for the census (`LOFT_CS_CENSUS`).
    pub(super) fn check_routine_length(&mut self, lines: u32, fn_line: u32) {
        let bar = crate::cs_census::LONG_ROUTINE;
        let marked = self
            .data
            .def(self.context)
            .marks
            .iter()
            .any(|m| matches!(m, crate::data::RoutineMark::Long(_)));
        if lines > bar && crate::cs_census::on() {
            let detail = format!("{lines} lines{}", if marked { " marked" } else { "" });
            crate::cs_census::note(&mut self.data, "long", self.context, fn_line, detail);
        }
        if (lines > bar) == marked || !crate::cs_census::long_routine_warned() {
            return;
        }
        let at_pos = self.name_position(self.context);
        if !crate::cs_census::package_meets_standard(at_pos.file.as_str()) {
            return;
        }
        let name = self.data.def(self.context).original_name().clone();
        let size = format!("{lines} line{}", if lines == 1 { "" } else { "s" });
        if marked {
            diagnostic_at!(
                self.lexer,
                &at_pos,
                Level::Warning,
                code = "stale-long-mark",
                "`{name}` is {size}, within the {bar}-line bar for a routine, and still \
                 says `#long`"
            );
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Mechanical,
                title: "remove the `#long` line above the routine".to_string(),
                condition: None,
                edit: None,
                concept: "functions",
                concept_ref: "@F16",
            });
        } else {
            diagnostic_at!(
                self.lexer,
                &at_pos,
                Level::Warning,
                code = "long-routine",
                "`{name}` is {size}, over the {bar}-line bar for a routine, and does not \
                 say why it is one"
            );
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: format!(
                    "split it into routines of at most {bar} lines, or write `#long \"<why it is \
                     one routine>\"` on the line above it"
                ),
                condition: Some(
                    "a reason a reader can check against the code: one arm per opcode, one table"
                        .to_string(),
                ),
                edit: None,
                concept: "functions",
                concept_ref: "@F16",
            });
        }
    }

    /// Advice: this function asks its callers for too many separate things.
    ///
    /// Counts only REQUIRED parameters — a defaulted one costs the caller nothing, and
    /// hidden ones (`__retbuf`, work buffers) were injected by the compiler, not written.
    /// Kept separate from the complexity nudge because the burdens differ: parameters are
    /// what a caller carries and the fix is a struct; nesting is what a reader carries and
    /// the fix is an extracted function. A function can be trivial to read and still hard to
    /// call — `th_subdiv` takes 12 with a complexity of 2 — which is exactly the case a
    /// combined score misses.
    pub(super) fn warn_parameter_count(&mut self) {
        if self.first_pass || self.default || !crate::keys::param_count_lint_enabled() {
            return;
        }
        let def = self.data.def(self.context);
        // Skip `#c` bindings: their parameter list mirrors the C function's signature,
        // where records cannot cross the ABI boundary (`c_signature::shape_of` refuses
        // structs because stores may relocate them) and default arguments do not reduce
        // the declared C arity.
        if !def.c_sig.is_empty() {
            return;
        }
        let required = def
            .attributes()
            .iter()
            .filter(|a| !a.hidden && matches!(a.value, Value::Null))
            .count() as u32;
        if required < crate::keys::PARAM_ADVICE_AT {
            return;
        }
        let name = def.original_name().clone();
        let at = crate::keys::PARAM_ADVICE_AT;
        // Emitted after the body is parsed — see `warn_function_complexity`.
        let at_pos = self.name_position(self.context);
        diagnostic_at!(
            self.lexer,
            &at_pos,
            Level::Advice,
            code = "too-many-parameters",
            "`{name}` takes {required} required parameters (nudge at {at}) — every caller \
             has to get all {required} right, in order"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: "group the parameters that travel together into a struct".to_string(),
            condition: Some("some of them are one thing the caller already has".to_string()),
            edit: None,
            concept: "struct records",
            concept_ref: "@F12",
        });
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: "give the optional ones defaults so callers can leave them out".to_string(),
            condition: Some("some have a value that is right most of the time".to_string()),
            edit: None,
            concept: "default parameters",
            concept_ref: "@F17",
        });
    }

    /// Advice: these trailing boolean parameters want defaults.
    ///
    /// Fires only on a CLUSTER — two or more trailing booleans, none defaulted. One trailing
    /// flag is ordinary; two is where a call site turns into `f(x, true, false)` and stops
    /// saying anything at the point a reader meets it.
    ///
    /// This advertises a feature rather than reporting a fault, which is why it must stay
    /// quiet: the shape is rare (96.9% of real loft has none), and a nudge that fired on the
    /// common case would be suppressed — taking the thing it was advertising with it.
    ///
    /// Adopting it costs nothing under the compatibility promise, and the message says so,
    /// because that is the part people do not know: giving an existing parameter a default is
    /// additive, so every call that passes it today keeps working unchanged.
    pub(super) fn warn_boolean_flag_cluster(&mut self) {
        if self.first_pass || self.default || !crate::keys::default_params_lint_enabled() {
            return;
        }
        let def = self.data.def(self.context);
        let mut trailing = 0u32;
        for a in def.attributes().iter().rev() {
            if a.hidden {
                continue;
            }
            if matches!(a.typedef.base(), Type::Boolean) && matches!(a.value, Value::Null) {
                trailing += 1;
            } else {
                break;
            }
        }
        if trailing < crate::keys::BOOL_FLAG_ADVICE_AT {
            return;
        }
        let name = def.original_name().clone();
        // Emitted after the body is parsed — see `warn_function_complexity`.
        let at_pos = self.name_position(self.context);
        diagnostic_at!(
            self.lexer,
            &at_pos,
            Level::Advice,
            code = "trailing-boolean-parameters",
            "`{name}` ends with {trailing} boolean parameters — a call reading \
             `{name}(…, true, false)` says nothing about which flag is which"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Mechanical,
            title:
                "give them defaults (`loud: boolean = false`) so callers pass only what they change"
                    .to_string(),
            condition: None,
            edit: None,
            concept: "default parameters",
            concept_ref: "@F17",
        });
    }
}
