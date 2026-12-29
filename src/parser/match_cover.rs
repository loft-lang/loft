// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! Which values the arms of a `match` over a tuple, a plain struct or a variant's fields leave out
//! (`@FR-M-Total`).
//! Each unguarded pattern is a row, each position (an element, a field) a column; a position over
//! an enum or a boolean has a finite domain, so arms that together name all of it leave nothing
//! out: `(A, _)` and `(B, _)` cover an `(E, integer)`.
//! A part of the match subject split out of `control.rs`; the others are listed there (`@F29`).

use super::{DefType, Level, Parser, Type, diagnostic_format};
use crate::diagnostics::{Fix, FixKind};
use crate::lexer::Position;

/// What one sub-pattern takes at its position: every value, or the named ones whole.  Neither says
/// that it takes some values and which is not known here (a literal, a range, a variant whose own
/// fields are tested), which covers nothing.
#[derive(Clone, Default)]
pub(super) struct Cover {
    every: bool,
    names: Vec<String>,
}

impl Cover {
    pub(super) fn every() -> Self {
        Cover {
            every: true,
            names: Vec::new(),
        }
    }

    fn named(name: &str) -> Self {
        Cover {
            every: false,
            names: vec![name.to_string()],
        }
    }

    fn takes(&self, name: &str) -> bool {
        self.every || self.names.iter().any(|n| n == name)
    }
}

/// The fields a plain struct's pattern names, with what each takes.
pub(super) type StructRow = Vec<(String, Cover)>;

impl Parser {
    /// The names that together are every value of `tp`; empty where a pattern cannot list them.  A
    /// nullable position adds `null`; `_` is then any value that is present.
    fn cover_domain(&self, tp: &Type) -> Vec<String> {
        let nullable = tp.link_nullable();
        let mut names: Vec<String> = Vec::new();
        if let Some((e_nr, _)) = self.pattern_variant_enum(tp) {
            names.extend(
                self.data
                    .children_of(e_nr)
                    .filter(|c| self.data.def_type(*c) == DefType::EnumValue)
                    .map(|c| self.data.def(c).name().to_string()),
            );
        } else if matches!(tp.peel_link(), Type::Boolean) {
            names = vec!["true".to_string(), "false".to_string()];
        } else if nullable
            || matches!(tp.peel_link(), Type::Enum(nr, _, _)
                if self.nullable_payload_struct(*nr).is_some())
        {
            return vec!["_".to_string(), "null".to_string()];
        }
        if nullable {
            names.push("null".to_string());
        }
        names
    }

    /// The row of the tuple pattern at the cursor, which stands just past its `(`.  Looks ahead and
    /// puts the cursor back: the pattern itself is read by the one that builds its tests.
    pub(super) fn peek_tuple_row(&mut self, elems: &[Type]) -> Vec<Cover> {
        let at = self.lexer.link();
        let mut row = Vec::with_capacity(elems.len());
        for tp in elems {
            row.push(self.read_cover(tp));
            self.lexer.has_token(",");
        }
        self.lexer.revert(at);
        row
    }

    /// The row of the plain-struct or variant pattern at the cursor, which stands at its `{` if it has one.
    pub(super) fn peek_struct_row(&mut self, d_nr: u32) -> StructRow {
        let at = self.lexer.link();
        let row = self.read_field_covers(d_nr);
        self.lexer.revert(at);
        row
    }

    /// The `{ field: pattern, … }` at the cursor, read past its `}`.
    fn read_field_covers(&mut self, d_nr: u32) -> StructRow {
        let mut row = StructRow::new();
        if !self.lexer.has_token("{") {
            return row;
        }
        while let Some(name) = self.lexer.has_identifier() {
            let cover = if self.lexer.has_token(":") {
                let attr = if d_nr == u32::MAX {
                    usize::MAX
                } else {
                    self.data.attr(d_nr, &name)
                };
                let tp = if attr == usize::MAX {
                    Type::Void
                } else {
                    self.data.attr_type(d_nr, attr)
                };
                self.read_cover(&tp)
            } else {
                Cover::every()
            };
            row.push((name, cover));
            if !self.lexer.has_token(",") {
                break;
            }
        }
        self.lexer.has_token("}");
        row
    }

    /// What the sub-pattern at the cursor takes at a position of type `tp`, read past its end.
    fn read_cover(&mut self, tp: &Type) -> Cover {
        let mut cover = self.read_one_cover(tp);
        while self.lexer.has_token("|") {
            let more = self.read_one_cover(tp);
            cover.every |= more.every;
            cover.names.extend(more.names);
        }
        // Anything else before the pattern's end (a range's second bound, a call) is a test.
        if [",", ")", "}", "=>"]
            .iter()
            .any(|t| self.lexer.peek_token(t))
        {
            return cover;
        }
        self.lexer.recover_to(&[",", ")", "}", "=>"]);
        Cover::default()
    }

    fn read_one_cover(&mut self, tp: &Type) -> Cover {
        if self.lexer.has_token("(") {
            let cover = if let Type::Tuple(elems) = tp.peel_link() {
                // Every element is read before the answer: the cursor has to reach the `)`.
                let mut every = true;
                for elem in elems.clone() {
                    every &= self.read_cover(&elem).every;
                    self.lexer.has_token(",");
                }
                Cover {
                    every,
                    names: Vec::new(),
                }
            } else {
                self.read_cover(tp)
            };
            self.lexer.has_token(")");
            return cover;
        }
        // A slice pattern of nothing but its rest takes every vector that is there; any other one
        // asks for a length.
        if self.lexer.has_token("[") {
            let mut every = self.lexer.has_token("..");
            if every {
                self.lexer.has_identifier();
                every = self.lexer.peek_token("]");
            }
            self.skip_rest_of_slice();
            return if every && !matches!(tp, Type::Optional(_)) {
                Cover::every()
            } else {
                Cover::default()
            };
        }
        for value in ["true", "false", "null"] {
            if self.lexer.has_token(value) {
                return Cover::named(value);
            }
        }
        let constant = self.peek_constant_pattern(tp);
        let Some(mut name) = self.lexer.has_identifier() else {
            self.lexer.recover_to(&["|", ",", ")", "}", "=>"]);
            return Cover::default();
        };
        if name == "_" {
            return Cover::every();
        }
        if self.lexer.has_token("::") {
            name = self.lexer.has_identifier().unwrap_or(name);
        } else if constant {
            return Cover::default();
        } else if Self::is_binding_name(&name) {
            return if self.lexer.has_token(":") || self.lexer.has_token("@") {
                self.read_cover(tp)
            } else {
                Cover::every()
            };
        }
        let names = self.cover_domain(tp);
        let record = match self.pattern_variant_enum(tp) {
            Some((e_nr, _)) => self.data.variant_of(e_nr, &name),
            None => match tp.peel_link() {
                Type::Reference(d_nr, _) => *d_nr,
                Type::Enum(nr, _, _) => self.nullable_payload_struct(*nr).unwrap_or(u32::MAX),
                _ => u32::MAX,
            },
        };
        let total = self
            .read_field_covers(record)
            .iter()
            .all(|(_, field)| field.every);
        if !total {
            Cover::default()
        } else if names.contains(&name) {
            Cover::named(&name)
        } else if names.iter().any(|n| n == "_") {
            // What is left is the position's own struct: its pattern takes every value present.
            Cover::named("_")
        } else if names.is_empty() {
            Cover::every()
        } else {
            Cover::default()
        }
    }

    /// `@FR-M-Total` — a value no row is sure to take, a name for each column (`_` where any value
    /// will do), or `None` when the rows take every value.
    fn left_out(&self, rows: &[&[Cover]], types: &[Type]) -> Option<Vec<String>> {
        if rows.is_empty() {
            return Some(vec!["_".to_string(); types.len()]);
        }
        let (tp, rest) = types.split_first()?;
        let names = self.cover_domain(tp);
        let of = |name: &str| -> Vec<&[Cover]> {
            rows.iter()
                .filter(|r| r[0].takes(name))
                .map(|r| &r[1..])
                .collect()
        };
        // `_` as a name asks for the rows that take every value: no row names it in a domain
        // that has none.
        if names.is_empty() || rows.iter().all(|r| r[0].every) {
            let mut value = self.left_out(&of("_"), rest)?;
            value.insert(0, "_".to_string());
            return Some(value);
        }
        names.iter().find_map(|name| {
            let mut value = self.left_out(&of(name), rest)?;
            value.insert(0, name.clone());
            Some(value)
        })
    }

    /// The value the unguarded patterns of a tuple match leave out, as the source spells it.
    pub(super) fn tuple_hole(&self, rows: &[Vec<Cover>], types: &[Type]) -> Option<String> {
        if types.iter().any(|t| t.base().is_unknown()) {
            return None; // the first pass has not read the declaration yet
        }
        let rows: Vec<&[Cover]> = rows.iter().map(Vec::as_slice).collect();
        let value = self.left_out(&rows, types)?;
        Some(format!("({})", value.join(", ")))
    }

    /// The value the unguarded patterns over a plain struct, or over one variant, leave out, naming
    /// the fields the patterns name.
    pub(super) fn struct_hole(&self, rows: &[StructRow], d_nr: u32) -> Option<String> {
        let mut fields: Vec<&str> = Vec::new();
        for (name, _) in rows.iter().flatten() {
            if !fields.contains(&name.as_str()) {
                fields.push(name);
            }
        }
        let types: Vec<Type> = fields
            .iter()
            .map(|f| match self.data.attr(d_nr, f) {
                usize::MAX => Type::Void,
                attr => self.data.attr_type(d_nr, attr),
            })
            .collect();
        if types.iter().any(|t| t.base().is_unknown()) {
            return None;
        }
        let full: Vec<Vec<Cover>> = rows
            .iter()
            .map(|row| {
                fields
                    .iter()
                    .map(|f| {
                        row.iter()
                            .rev()
                            .find(|(name, _)| name == f)
                            .map_or_else(Cover::every, |(_, c)| c.clone())
                    })
                    .collect()
            })
            .collect();
        let rows: Vec<&[Cover]> = full.iter().map(Vec::as_slice).collect();
        let value = self.left_out(&rows, &types)?;
        let name = self.data.def(d_nr).name();
        if fields.is_empty() {
            return Some(name.to_string());
        }
        let shown: Vec<String> = fields
            .iter()
            .zip(&value)
            .map(|(f, v)| format!("{f}: {v}"))
            .collect();
        Some(format!("{name} {{ {} }}", shown.join(", ")))
    }

    /// Say at the `match` which value its arms leave out, as the scalar hole is said.
    pub(super) fn advise_hole(&mut self, match_pos: &Position, value: &str, result: &Type) {
        if self.first_pass || !crate::keys::scalar_hole_lint_enabled() {
            return;
        }
        let what = if matches!(result.base(), Type::Void | Type::Null | Type::Never) {
            "the statement does nothing".to_string()
        } else {
            format!(
                "the match answers null (its type is `{}?`)",
                result.base().source_name(&self.data)
            )
        };
        diagnostic_at!(
            self.lexer,
            match_pos,
            Level::Advice,
            code = "match-scalar-hole",
            "no arm of this `match` is sure to take `{value}`, and it has no `_` arm — a value no \
             arm takes selects none, and {what}"
        );
        self.advise_catch_all();
    }

    /// The cure both holes share: a `_ =>` arm.
    pub(super) fn advise_catch_all(&mut self) {
        self.lexer.fix_last(Fix {
            kind: FixKind::Conditional,
            title: "add a `_ =>` arm for the values the arms do not name".to_string(),
            condition: Some(
                "every value the arms do not name should take that arm's answer".to_string(),
            ),
            edit: None,
            concept: "pattern matching",
            concept_ref: "@F29",
        });
    }
}
