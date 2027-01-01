// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! Which values the arms of a `match` leave out (`@FR-M-Total`), and which arm none can reach
//! (`@FR-M-Match`).
//! Each unguarded pattern is a row, each position (an element, a field, one deeper too) a column; a
//! position over an enum or a boolean has a finite domain, so arms that together name all of it
//! leave nothing out: `(A, _)` and `(B, _)` cover an `(E, integer)`.
//! A part of the match subject split out of `control.rs`; the others are listed there (`@F29`).

use super::{DefType, Level, Parser, Type, Value, diagnostic_format};
use crate::data::Deps;
use crate::diagnostics::{Fix, FixKind};
use crate::lexer::Position;

/// What one sub-pattern takes at its position.
#[derive(Clone)]
pub(super) enum Cover {
    /// Every value.
    Every,
    /// Some values, and which is not known here (a constant, a slice's length): it covers nothing.
    Part,
    /// The whole numbers from the first to the last, or the characters where the flag is set.
    Span(bool, i64, i64),
    /// The decimals from the first to the last, the last one too where the flag is set.
    Decimals(f64, f64, bool),
    /// One text.
    Text(String),
    /// The value the position's domain has under this name, with what its fields take.
    Named(String, StructRow),
    /// A tuple, with what each element takes.
    Tuple(Vec<Cover>),
    /// What any of these takes (`A | B`).
    Any(Vec<Cover>),
}

impl Cover {
    pub(super) fn named(name: &str) -> Self {
        Cover::Named(name.to_string(), Vec::new())
    }

    /// The patterns an alternation lists, each a row of its own.
    fn alternatives(self) -> Vec<Cover> {
        match self {
            Cover::Any(of) => of.into_iter().flat_map(Cover::alternatives).collect(),
            one => vec![one],
        }
    }

    /// What this takes, near enough to how the source spells it for a reader to know the pattern.
    fn shown(&self) -> String {
        let to = |lo: String, hi: String, last: bool| {
            if lo == hi {
                lo
            } else {
                format!("{lo}..{}{hi}", if last { "=" } else { "" })
            }
        };
        let one = |chars: bool, n: i64| {
            if !chars {
                return n.to_string();
            }
            let c = u32::try_from(n).ok().and_then(char::from_u32);
            format!("'{}'", c.unwrap_or('?'))
        };
        let all = |of: &[Cover], sep: &str| {
            let of: Vec<String> = of.iter().map(Cover::shown).collect();
            of.join(sep)
        };
        match self {
            Cover::Every => "_".to_string(),
            Cover::Part => "…".to_string(),
            Cover::Span(chars, LEAST, hi) => format!("..={}", one(*chars, *hi)),
            Cover::Span(chars, lo, MOST) => format!("{}..", one(*chars, *lo)),
            Cover::Decimals(f64::MIN, hi, last) => {
                format!("..{}{hi}", if *last { "=" } else { "" })
            }
            Cover::Decimals(lo, f64::MAX, _) => format!("{lo}.."),
            Cover::Span(chars, lo, hi) => to(one(*chars, *lo), one(*chars, *hi), true),
            Cover::Decimals(lo, hi, last) => to(lo.to_string(), hi.to_string(), *last),
            Cover::Text(s) => format!("\"{s}\""),
            Cover::Any(of) => all(of, " | "),
            Cover::Tuple(cells) => format!("({})", all(cells, ", ")),
            Cover::Named(name, fields) => {
                let of: Vec<String> = fields
                    .iter()
                    .map(|(field, cover)| match cover {
                        Cover::Every => field.clone(),
                        test => format!("{field}: {}", test.shown()),
                    })
                    .collect();
                match (name.as_str(), of.is_empty()) {
                    ("_", _) => format!("{{ {} }}", of.join(", ")),
                    (_, true) => name.clone(),
                    _ => format!("{name} {{ {} }}", of.join(", ")),
                }
            }
        }
    }

    /// Does this take every value `other` takes?  Answered pattern against pattern: what this and a
    /// third take only together is no.
    fn takes(&self, other: &Cover) -> bool {
        match (self, other) {
            (_, Cover::Any(of)) => of.iter().all(|one| self.takes(one)),
            (Cover::Any(of), _) => of.iter().any(|one| one.takes(other)),
            (Cover::Every, _) => true,
            (Cover::Span(a, lo, hi), Cover::Span(b, from, to)) => a == b && lo <= from && to <= hi,
            (Cover::Decimals(lo, hi, last), Cover::Decimals(from, to, with)) => {
                lo <= from && (to < hi || (to <= hi && (*last || !with)))
            }
            (Cover::Text(a), Cover::Text(b)) => a == b,
            (Cover::Named(a, fields), Cover::Named(b, named)) => {
                a == b
                    && fields.iter().all(|(field, cover)| {
                        let last = named.iter().rev().find(|(name, _)| name == field);
                        cover.takes(last.map_or(&Cover::Every, |(_, there)| there))
                    })
            }
            (Cover::Tuple(cells), Cover::Tuple(others)) => {
                cells.len() == others.len() && cells.iter().zip(others).all(|(a, b)| a.takes(b))
            }
            _ => false,
        }
    }
}

/// The ends of a range pattern that leaves one open (`@FR-P-Range`): `i64::MIN` is the null, which
/// no range takes.
const LEAST: i64 = i64::MIN + 1;
const MOST: i64 = i64::MAX;

/// The fields a record's pattern names, with what each takes.
pub(super) type StructRow = Vec<(String, Cover)>;

/// One row of the walk: what a pattern takes at each position still to look at.
type CoverRow = Vec<Cover>;

impl Parser {
    /// The names that together are every value of `tp`; empty where a pattern cannot list them.  A
    /// nullable position adds `null`; `_` is any value that is present, of a type with no names of
    /// its own.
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
        } else if matches!(tp.peel_link(), Type::Enum(nr, _, _)
                if self.nullable_payload_struct(*nr).is_some())
        {
            return vec!["_".to_string(), "null".to_string()];
        } else if nullable
            || matches!(tp.peel_link(), Type::Tuple(_))
            || self.cover_record(tp, "_") != u32::MAX
        {
            names.push("_".to_string());
        }
        if nullable {
            names.push("null".to_string());
        }
        names
    }

    /// The record whose fields a pattern over the value `name` of `tp` names, `u32::MAX` where there
    /// is none.
    fn cover_record(&self, tp: &Type, name: &str) -> u32 {
        if let Some((e_nr, _)) = self.pattern_variant_enum(tp) {
            return self.data.variant_of(e_nr, name);
        }
        match tp.peel_link() {
            Type::Reference(d_nr, _) => *d_nr,
            Type::Enum(nr, _, _) => self.nullable_payload_struct(*nr).unwrap_or(u32::MAX),
            _ => u32::MAX,
        }
    }

    /// What the pattern of an arm over the scalar `tp` takes, the cursor at its start and put back.
    pub(super) fn peek_scalar_cover(&mut self, tp: &Type) -> Cover {
        let at = self.lexer.link();
        let cover = self.read_cover(tp);
        self.lexer.revert(at);
        cover
    }

    /// The row of the tuple pattern at the cursor, which stands just past its `(`.  Looks ahead and
    /// puts the cursor back: the pattern itself is read by the one that builds its tests.
    pub(super) fn peek_tuple_row(&mut self, elems: &[Type]) -> Cover {
        let at = self.lexer.link();
        let row = self.read_tuple_row(elems);
        self.lexer.revert(at);
        Cover::Tuple(row)
    }

    /// What the pattern at the cursor, just past its `(`, takes at each element.
    fn read_tuple_row(&mut self, elems: &[Type]) -> CoverRow {
        let mut row = Vec::with_capacity(elems.len());
        for tp in elems {
            row.push(self.read_cover(tp));
            self.lexer.has_token(",");
        }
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
                let tp = self.cover_field(d_nr, &name);
                self.read_cover(&tp)
            } else {
                Cover::Every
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
        let mut covers = vec![self.read_one_cover(tp)];
        while self.lexer.has_token("|") {
            covers.push(self.read_one_cover(tp));
        }
        // Anything else before the pattern's end (an operator, a call) is a test.
        if [",", ")", "}", "=>", "if"]
            .iter()
            .any(|t| self.lexer.peek_token(t))
        {
            return if covers.len() == 1 {
                covers.remove(0)
            } else {
                Cover::Any(covers)
            };
        }
        self.lexer.recover_to(&[",", ")", "}", "=>"]);
        Cover::Part
    }

    fn read_one_cover(&mut self, tp: &Type) -> Cover {
        if self.lexer.has_token("(") {
            let cover = if let Type::Tuple(elems) = tp.peel_link() {
                Cover::Tuple(self.read_tuple_row(&elems.clone()))
            } else {
                self.read_cover(tp)
            };
            self.lexer.has_token(")");
            return cover;
        }
        // A slice pattern of nothing but its rest takes every vector that is there; any other one
        // asks for a length.
        if self.lexer.has_token("[") {
            let mut every = !self.peek_open_start() && self.lexer.has_token("..");
            if every {
                self.lexer.has_identifier();
                every = self.lexer.peek_token("]");
            }
            self.skip_rest_of_slice();
            return if every && !matches!(tp, Type::Optional(_)) {
                Cover::Every
            } else {
                Cover::Part
            };
        }
        for value in ["true", "false", "null"] {
            if self.lexer.has_token(value) {
                return Cover::named(value);
            }
        }
        if let Some(literal) = self.read_literal_cover() {
            return literal;
        }
        let constant = self.peek_constant_pattern(tp);
        let Some(mut name) = self.lexer.has_identifier() else {
            self.lexer.recover_to(&["|", ",", ")", "}", "=>"]);
            return Cover::Part;
        };
        if name == "_" {
            return Cover::Every;
        }
        if self.lexer.has_token("::") {
            name = self.lexer.has_identifier().unwrap_or(name);
        } else if constant {
            return Cover::Part;
        } else if Self::is_binding_name(&name) {
            return if self.lexer.has_token(":") || self.lexer.has_token("@") {
                self.read_cover(tp)
            } else {
                Cover::Every
            };
        }
        let names = self.cover_domain(tp);
        let known = names.contains(&name);
        let fields = self.read_field_covers(self.cover_record(tp, if known { &name } else { "_" }));
        if known {
            Cover::Named(name, fields)
        } else if names.iter().any(|n| n == "_") {
            // What is left is the position's own struct: its pattern takes the values present.
            Cover::Named("_".to_string(), fields)
        } else {
            Cover::Part
        }
    }

    /// What the literal at the cursor takes, or the range it opens; `None` where no literal stands.
    fn read_literal_cover(&mut self) -> Option<Cover> {
        if self.lexer.has_token("..") {
            let last_too = self.lexer.has_token("=");
            return Some(match self.read_literal_value() {
                Some(Cover::Span(a, hi, _)) => {
                    Cover::Span(a, LEAST, if last_too { hi } else { hi.saturating_sub(1) })
                }
                Some(Cover::Decimals(hi, _, _)) => Cover::Decimals(f64::MIN, hi, last_too),
                _ => Cover::Part,
            });
        }
        let first = self.read_literal_value()?;
        if !self.lexer.has_token("..") {
            return Some(first);
        }
        let last_too = self.lexer.has_token("=");
        if self.at_range_end() {
            return Some(match first {
                Cover::Span(a, lo, _) => Cover::Span(a, lo, MOST),
                Cover::Decimals(lo, _, _) => Cover::Decimals(lo, f64::MAX, true),
                _ => Cover::Part,
            });
        }
        Some(match (first, self.read_literal_value()) {
            (Cover::Span(a, lo, _), Some(Cover::Span(b, hi, _))) if a == b => {
                let last = if last_too { hi } else { hi.saturating_sub(1) };
                if lo <= last {
                    Cover::Span(a, lo, last)
                } else {
                    Cover::Part
                }
            }
            (Cover::Decimals(lo, _, _), Some(Cover::Decimals(hi, _, _)))
                if lo < hi || (last_too && lo <= hi) =>
            {
                Cover::Decimals(lo, hi, last_too)
            }
            _ => Cover::Part,
        })
    }

    /// The one value the literal at the cursor takes, as the pattern's own reader takes it.
    fn read_literal_value(&mut self) -> Option<Cover> {
        let negate = self.lexer.has_token("-");
        if let Some(n) = self.lexer.has_long() {
            let n = n as i64;
            let n = if negate { n.wrapping_neg() } else { n };
            return Some(Cover::Span(false, n, n));
        }
        let decimal = match self.pattern_decimal(negate) {
            Some((Value::Float(n), _)) => Some(n),
            Some((Value::Single(n), _)) => Some(f64::from(n)),
            _ => None,
        };
        if let Some(n) = decimal {
            return Some(Cover::Decimals(n, n, true));
        }
        if negate {
            return Some(Cover::Part);
        }
        if let Some(c) = self.lexer.has_char() {
            return Some(Cover::Span(true, i64::from(c), i64::from(c)));
        }
        self.lexer.has_cstring().map(Cover::Text)
    }

    /// `warn_unreachable` for the arm of a plain struct, whose rows name no variant.
    pub(super) fn warn_unreachable_rows(
        &mut self,
        earlier: &[StructRow],
        arm: &[StructRow],
        at: Option<&Position>,
    ) {
        let whole = |row: &StructRow| Cover::Named("_".to_string(), row.clone());
        if let Some(at) = at {
            let earlier: Vec<Cover> = earlier.iter().map(whole).collect();
            let arm: Vec<Cover> = arm.iter().map(whole).collect();
            self.warn_unreachable(&earlier, &arm, at);
        }
    }

    /// `@FR-M-Match` — selection takes the first arm that matches, so an arm whose every pattern
    /// (`arm`) a pattern of an `earlier` arm takes whole is never selected.  The earlier ones are
    /// the unguarded ones: a guard can say no.  One that takes every value has its own error.
    pub(super) fn warn_unreachable(&mut self, earlier: &[Cover], arm: &[Cover], at: &Position) {
        if self.first_pass || arm.is_empty() {
            return;
        }
        let arm: Vec<Cover> = arm.iter().cloned().flat_map(Cover::alternatives).collect();
        let taken = |one: &Cover| {
            !matches!(one, Cover::Every)
                && earlier
                    .iter()
                    .any(|e| !matches!(e, Cover::Every) && e.takes(one))
        };
        if !arm.iter().all(taken) {
            return;
        }
        let what = match arm.as_slice() {
            [Cover::Named(name, fields)]
                if name != "_" && fields.iter().all(|(_, c)| matches!(c, Cover::Every)) =>
            {
                format!("{name} already matched")
            }
            of => {
                let of: Vec<String> = of.iter().map(Cover::shown).collect();
                format!("an earlier arm already takes `{}`", of.join(" | "))
            }
        };
        diagnostic_at!(
            self.lexer,
            at,
            Level::Warning,
            code = "unreachable-match-arm",
            "unreachable arm: {what}"
        );
        self.lexer.fix_last(Fix {
            kind: FixKind::Mechanical,
            title: "delete the arm — an earlier one already matches".to_string(),
            condition: None,
            edit: None,
            concept: "pattern matching",
            concept_ref: "@F29",
        });
    }

    /// `@FR-M-Total` — a value no row is sure to take, a name for each column (`_` where any value
    /// will do), or `None` when the rows take every value.
    fn left_out(&self, rows: Vec<CoverRow>, types: &[Type]) -> Option<Vec<String>> {
        if rows.is_empty() {
            return Some(vec!["_".to_string(); types.len()]);
        }
        let (tp, rest) = types.split_first()?;
        let rows: Vec<CoverRow> = rows
            .into_iter()
            .flat_map(|mut row| {
                let first = row.remove(0);
                let alternatives = first.alternatives().into_iter();
                alternatives.map(move |one| [vec![one], row.clone()].concat())
            })
            .collect();
        let names = self.cover_domain(tp);
        // No name lists the values, or no row asks for one: the rows that take every value are left.
        if names.is_empty() || rows.iter().all(|r| matches!(r[0], Cover::Every)) {
            let every = rows
                .into_iter()
                .filter(|r| matches!(r[0], Cover::Every))
                .map(|r| r[1..].to_vec())
                .collect();
            let mut value = self.left_out(every, rest)?;
            value.insert(0, "_".to_string());
            return Some(value);
        }
        names
            .iter()
            .find_map(|name| self.left_out_of(name, tp, self.cover_record(tp, name), &rows, rest))
    }

    /// The value left out whose first column is the value `name` of `tp`: its elements or the fields
    /// of its `record` the rows name stand in the place of that column.
    fn left_out_of(
        &self,
        name: &str,
        tp: &Type,
        record: u32,
        rows: &[CoverRow],
        rest: &[Type],
    ) -> Option<Vec<String>> {
        let elems = match tp.peel_link() {
            Type::Tuple(elems) if name == "_" => elems.as_slice(),
            _ => &[],
        };
        let mut fields: Vec<&str> = Vec::new();
        for row in rows {
            if let Cover::Named(of, named) = &row[0]
                && of == name
            {
                for (field, _) in named {
                    if !fields.contains(&field.as_str()) {
                        fields.push(field);
                    }
                }
            }
        }
        let mut types: Vec<Type> = elems.to_vec();
        types.extend(fields.iter().map(|f| self.cover_field(record, f)));
        let width = types.len();
        types.extend_from_slice(rest);
        let taking = rows
            .iter()
            .filter_map(|row| {
                let mut taken = match &row[0] {
                    Cover::Every => vec![Cover::Every; width],
                    Cover::Tuple(covers) if width == covers.len() && name == "_" => covers.clone(),
                    Cover::Named(of, named) if of == name => fields
                        .iter()
                        .map(|f| {
                            let last = named.iter().rev().find(|(field, _)| field == f);
                            last.map_or(Cover::Every, |(_, cover)| cover.clone())
                        })
                        .collect(),
                    _ => return None,
                };
                taken.extend_from_slice(&row[1..]);
                Some(taken)
            })
            .collect();
        let mut value = self.left_out(taking, &types)?;
        let after = value.split_off(width);
        let shown = if !elems.is_empty() {
            format!("({})", value.join(", "))
        } else if fields.is_empty() {
            name.to_string()
        } else {
            let of: Vec<String> = fields
                .iter()
                .zip(&value)
                .map(|(f, v)| format!("{f}: {v}"))
                .collect();
            format!("{} {{ {} }}", self.data.def(record).name(), of.join(", "))
        };
        Some([vec![shown], after].concat())
    }

    /// The type of the field `name` of the record `d_nr`, void where there is none.
    fn cover_field(&self, d_nr: u32, name: &str) -> Type {
        if d_nr == u32::MAX {
            return Type::Void;
        }
        match self.data.attr(d_nr, name) {
            usize::MAX => Type::Void,
            attr => self.data.attr_type(d_nr, attr),
        }
    }

    /// The value of `tp` the unguarded patterns of a match leave out, as the source spells it.
    pub(super) fn subject_hole(&self, rows: Vec<Cover>, tp: &Type) -> Option<String> {
        if let Type::Tuple(elems) = tp.peel_link()
            && elems.iter().any(|t| t.base().is_unknown())
        {
            return None; // the first pass has not read the declaration yet
        }
        let rows = rows.into_iter().map(|cover| vec![cover]).collect();
        self.left_out(rows, std::slice::from_ref(tp))?.pop()
    }

    /// The value the unguarded patterns over a plain struct, or over one variant, leave out, naming
    /// the fields the patterns name.
    pub(super) fn struct_hole(&self, rows: &[StructRow], d_nr: u32) -> Option<String> {
        let mut fields = rows.iter().flatten();
        if fields.any(|(f, _)| self.cover_field(d_nr, f).base().is_unknown()) {
            return None;
        }
        let name = self.data.def(d_nr).name().to_string();
        let rows: Vec<CoverRow> = rows
            .iter()
            .map(|row| vec![Cover::Named("_".to_string(), row.clone())])
            .collect();
        if rows.is_empty() {
            return Some(name);
        }
        let tp = Type::Reference(d_nr, Deps::none());
        let shown = self.left_out_of("_", &tp, d_nr, &rows, &[])?.pop()?;
        Some(if shown == "_" { name } else { shown })
    }

    /// `@FR-M-Total` — a value no arm is sure to take is refused, with what to write for it.
    pub(super) fn refuse_hole(
        &mut self,
        match_pos: &Position,
        subject: &Type,
        value: &str,
        result: &Type,
    ) {
        if self.first_pass {
            return;
        }
        let catch_all = if matches!(result.base(), Type::Void | Type::Null | Type::Never) {
            "`_ => {}` where nothing is done for it"
        } else {
            "`_ => null` where the answer may be absent"
        };
        let missing = if value == "_" {
            "any value the arms do not name; add a `_ =>` arm".to_string()
        } else {
            format!("{value}; add an arm for it")
        };
        let msg = format!(
            "match on {} is not exhaustive — missing: {missing}, or {catch_all}",
            subject.source_name(&self.data)
        );
        self.lexer.pos_diagnostic(Level::Error, match_pos, &msg);
    }

    /// Say at a `match` over a plain struct which value its arms leave out.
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
