// Copyright (c) 2027 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @F29 — Pattern matching: the fields an `is` tests

//! `@FR-E-Is` — between the braces of `e is V { f, g: p }` a name alone binds its field and
//! `field: pattern` tests it, with the patterns an arm of a `match` takes at that position
//! (`@FR-P-Position`).  What a pattern below the field would bind is refused: the one name an `is`
//! gives a field is the field's own.

use super::{Level, LexItem, Parser, Type, Value, diagnostic_format, v_block, v_if, v_set};
use crate::variables::VarName;

/// The subject of an `is`: the place its tests read, and the bind that holds it where a second
/// read would run it again (`@FR-E-Once`).
pub(super) struct IsSubject {
    pub(super) place: Value,
    pub(super) tp: Type,
    pub(super) held: Vec<Value>,
}

impl Parser {
    /// Hold the subject in a local of its own, unless it is held already or a place that may be
    /// read twice.
    pub(super) fn hold_is_subject(&mut self, subject: &mut IsSubject) {
        if !subject.held.is_empty() || Self::is_repeatable_place(&self.data, &subject.place) {
            return;
        }
        let tmp = self.create_unique("is_subj", &subject.tp);
        let value = std::mem::replace(&mut subject.place, Value::Var(tmp));
        if tmp != u16::MAX {
            self.vars.defined(tmp);
            subject.held.push(v_set(tmp, value));
        }
    }

    /// Do the braces at the cursor list fields of which at least one is tested?  Answers the names
    /// that stand alone, and reads nothing.  A block that starts with a declaration,
    /// `{ n: integer = 3; … }`, is no list: a `=` or a `;` ends the scan, but for the `=` of `..=`.
    pub(super) fn peek_tested_fields(&mut self) -> Option<Vec<String>> {
        if !self.lexer.peek_token("{") {
            return None;
        }
        let link = self.lexer.link();
        self.lexer.token("{");
        let mut alone = Vec::new();
        let mut tested = false;
        let listed = loop {
            let Some(field) = self.lexer.has_identifier() else {
                break self.lexer.peek_token("}");
            };
            if self.lexer.has_token(":") {
                if !self.peek_plain_rename() {
                    tested = true;
                }
                if !self.skip_field_pattern() {
                    break false;
                }
            } else {
                alone.push(field);
            }
            if !self.lexer.has_token(",") {
                break self.lexer.peek_token("}");
            }
        };
        self.lexer.revert(link);
        (listed && tested).then_some(alone)
    }

    /// Is the pattern at the cursor a plain name, which would give the field another name?
    fn peek_plain_rename(&mut self) -> bool {
        let link = self.lexer.link();
        let rename = self.field_pattern_rename().is_some();
        self.lexer.revert(link);
        rename
    }

    /// Step over one field's pattern, up to the `,` or `}` behind it; false at a token no pattern
    /// holds.
    fn skip_field_pattern(&mut self) -> bool {
        let mut depth = 0u32;
        let mut after_range = false;
        loop {
            let at_range = after_range;
            after_range = false;
            if depth == 0 && (self.lexer.peek_token(",") || self.lexer.peek_token("}")) {
                return true;
            }
            if ["(", "[", "{"].iter().any(|t| self.lexer.peek_token(t)) {
                depth += 1;
            } else if [")", "]", "}"].iter().any(|t| self.lexer.peek_token(t)) {
                let Some(outer) = depth.checked_sub(1) else {
                    return false;
                };
                depth = outer;
            } else if self.lexer.peek_token("..") {
                after_range = true;
            } else if self.lexer.peek_token(";")
                || self.lexer.peek_token("<")
                || (self.lexer.peek_token("=") && !at_range)
                || self.lexer.peek().has == LexItem::None
            {
                return false;
            }
            self.lexer.cont();
        }
    }

    /// The pattern behind `field:` in the braces of an `is`, read as an arm of a `match` reads it
    /// ([`Self::parse_field_sub_pattern`]) and answered as its test; `None` where it always holds.
    pub(super) fn is_field_test(
        &mut self,
        variant_def_nr: u32,
        attr: usize,
        field: &str,
        subject: &mut IsSubject,
    ) -> Option<Value> {
        self.hold_is_subject(subject);
        let field_type = self.data.def(variant_def_nr).attributes()[attr]
            .typedef
            .clone();
        self.sandbox_read_member(variant_def_nr, field, &subject.place);
        let read = self.get_field(variant_def_nr, attr, subject.place.clone());
        let mut stmts = Vec::new();
        let mut conds = Vec::new();
        let mut names = Vec::new();
        let first = self.pattern_binds_pending.len();
        // The names of an arm whose guard this `is` stands in are that arm's own.
        let arm_names = std::mem::take(&mut self.pattern_names);
        if let Some(name) = self.pattern_capture_name(&field_type) {
            self.refuse_is_name(variant_def_nr, field, &name);
        }
        let own =
            self.parse_field_sub_pattern(read, &field_type, &mut stmts, &mut conds, &mut names);
        conds.extend(own);
        names.extend(self.pattern_binds_pending.drain(first..));
        self.pattern_names = arm_names;
        for (name, old) in names.into_iter().rev() {
            self.refuse_is_name(variant_def_nr, field, &name);
            if let Some(old) = old {
                self.vars.set_name(VarName::written(&name), old);
            } else {
                self.vars.remove_name(VarName::written(&name));
            }
        }
        let test = conds
            .into_iter()
            .reduce(|a, b| v_if(a, b, Value::Boolean(false)))?;
        if stmts.is_empty() {
            return Some(test);
        }
        stmts.push(test);
        Some(v_block(stmts, Type::Boolean, "is_field"))
    }

    fn refuse_is_name(&mut self, variant_def_nr: u32, field: &str, name: &str) {
        if self.first_pass {
            return;
        }
        let variant = self.data.def(variant_def_nr).name().to_string();
        diagnostic!(
            self.lexer,
            Level::Error,
            "an `is` tests a field and binds none of what is inside it: `{name}` is a name in the \
             pattern of `{field}` — write `_` for it, or use `match`: \
             `{variant} {{ {field}: … }} => …`"
        );
    }
}
