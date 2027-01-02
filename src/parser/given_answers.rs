// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@C219`, `@FR-L-CapOwn` — whose closure a function answers is read off its text.
//!
//! A function answers a closure it was given (`fn back(f: fn() -> integer) -> fn() -> integer
//! { f }`) or one of its own.  Its caller releases the second and not the first, so a function that
//! answers one on this run and the other on the next is refused where it is written.  A call
//! through a function value names no function to read, so there every answer is the callee's own:
//! a function that hands a given closure back is no value, and a lambda answers neither a closure
//! it captured nor one it was given.  The way out is the same for all three: a closure that calls
//! it, `fn() -> integer { f() }`.
//!
//! The same holds for one that keeps what it is given (`fn keep(f: fn() -> integer) { h = H { h: f }; … }`): a
//! place in a store holds a plain function, and a call through a value cannot tell whether the
//! function it hands over captures (`check_closure_keeps` refuses the call by name).

use crate::closure_copy::{Gives, arms, gives, value_gives};
use crate::data::{DefType, Type, Value};
use crate::diagnostics::{Level, diagnostic_format};
use crate::fxhash::FxHashSet as HashSet;
use crate::lexer::Position;
use crate::parser::Parser;
use crate::parser::closure_flow::closure_keeps;
use crate::scopes::made_closures::held_on_in_a_loop;

/// A function used as a value on pass 2.
pub(crate) struct FunctionValue {
    of: u32,
    at: Position,
}

/// The values the exits of `n` answer, each with its line.
fn exits<'a>(n: &'a Value, line: &mut u32, tail: bool, out: &mut Vec<(&'a Value, u32)>) {
    let answer = |v: &'a Value, line: u32, out: &mut Vec<(&'a Value, u32)>| {
        let mut leaves = Vec::new();
        arms(v, &mut leaves);
        out.extend(leaves.into_iter().map(|l| (l, line)));
    };
    match n {
        Value::Line(l) => *line = *l,
        Value::Span(s) => {
            *line = s.0.line;
            exits(&s.1, line, tail, out);
        }
        Value::Return(v) => answer(v, *line, out),
        Value::If(c, t, e) => {
            exits(c, line, false, out);
            exits(t, line, tail, out);
            exits(e, line, tail, out);
        }
        Value::Block(b)
            if b.name != "fn_ref_with_closure" && b.name != crate::closure_copy::FIELD_READ =>
        {
            let last = b.operators.len().saturating_sub(1);
            for (i, op) in b.operators.iter().enumerate() {
                exits(op, line, tail && i == last, out);
            }
        }
        n if tail => answer(n, *line, out),
        n => n.for_each_child(&mut |c| exits(c, line, false, out)),
    }
}

impl Parser {
    /// Function `d` is used as a value here.
    pub(super) fn note_function_value(&mut self, d: u32) {
        let def = self.data.def(d);
        let given = |a: &crate::data::Attribute| {
            !a.hidden && matches!(a.typedef.base(), Type::Function(..))
        };
        if !self.first_pass
            && (matches!(def.returned().base(), Type::Function(..))
                || def.attributes().iter().any(given))
        {
            let at = *self.lexer.pos();
            self.function_values.push(FunctionValue { of: d, at });
        }
    }

    /// `fn(a: integer) -> integer { f(a) }`: a closure over the one named `f`, of type `tp`.
    fn calls_it(&self, f: &str, tp: &Type) -> String {
        let Type::Function(params, result, ..) = tp.base() else {
            return format!("fn() {{ {f}() }}");
        };
        let mut names = Vec::new();
        let mut written = Vec::new();
        for (i, p) in params.iter().enumerate() {
            let name = format!("{}{}", (b'a' + (i % 26) as u8) as char, "a".repeat(i / 26));
            written.push(format!("{name}: {}", self.data.written_type_name(p)));
            names.push(name);
        }
        let result = if matches!(result.base(), Type::Void) {
            String::new()
        } else {
            format!(" -> {}", self.data.written_type_name(result))
        };
        format!(
            "`fn({}){result} {{ {f}({}) }}`",
            written.join(", "),
            names.join(", ")
        )
    }

    /// The closure `of` names as given to `d`: how a message says it, and the way out.
    fn given_name(&self, d: u32, of: &Gives) -> (String, String) {
        let def = self.data.def(d);
        let def_body = self.data.body(d);
        if let Some(&p) = of.params.first() {
            let name = def_body.variables.name(p).to_string();
            let tp = def_body.variables.tp(p).clone();
            return (
                format!("a closure it was given (`{name}`)"),
                self.calls_it(&name, &tp),
            );
        }
        let captured = def
            .attributes()
            .iter()
            .find(|a| a.label() == "__closure")
            .and_then(|a| match a.typedef.base() {
                Type::Reference(r, _) => Some(*r),
                _ => None,
            })
            .map(|r| {
                (0..self.data.attributes(r))
                    .filter(|&a| matches!(self.data.attr_type(r, a).base(), Type::Function(..)))
                    .map(|a| (self.data.attr_name(r, a), self.data.attr_type(r, a)))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        match &captured[..] {
            [(name, tp)] => (
                format!("a closure it captured (`{name}`)"),
                self.calls_it(name, tp),
            ),
            _ => (
                "a closure it captured".to_string(),
                "a closure that calls it".to_string(),
            ),
        }
    }

    /// Refuse each function whose answer does not say whose closure it is.
    /// `LOFT_NO_GIVEN_ANSWER_REFUSAL=1` accepts them.
    pub(super) fn check_given_answers(&mut self) {
        let values = std::mem::take(&mut self.function_values);
        if crate::keys::given_answer_refusal_off() {
            return;
        }
        let mut refused: HashSet<u32> = HashSet::default();
        let mut found = self.kept_by_values(&values);
        self.held_on_in_loops(&mut found);
        for d in 0..self.data.definitions() {
            let def = self.data.def(d);
            let def_body = self.data.body(d);
            if !matches!(def.def_type, DefType::Function)
                || def_body.variables.done
                || !matches!(def.returned().base(), Type::Function(..))
            {
                continue;
            }
            let of = gives(&self.data, d, &mut HashSet::default());
            if !of.own || (of.params.is_empty() && !of.captured) {
                continue;
            }
            refused.insert(d);
            found.push((def.position, self.mixed_answer(d, &of)));
        }
        for v in values {
            if refused.contains(&v.of)
                || !matches!(self.data.def(v.of).returned().base(), Type::Function(..))
            {
                continue;
            }
            let of = gives(&self.data, v.of, &mut HashSet::default());
            if of.params.is_empty() && !of.captured {
                continue;
            }
            let (given, way_out) = self.given_name(v.of, &of);
            let def = self.data.def(v.of);
            let lambda = def.name().contains("__lambda");
            found.push(if lambda {
                refused.insert(v.of);
                (
                    def.position,
                    format!(
                        "this closure answers {given}, and its caller cannot tell whose that is. \
                         Answer {way_out} instead"
                    ),
                )
            } else {
                (
                    v.at,
                    format!(
                        "`{}` cannot be used as a value: it answers {given}, and a call through a \
                         function value cannot tell whose that is. Call it by its name, or let it \
                         answer {way_out}",
                        crate::data::Data::form_of_key(&def.original_name())
                    ),
                )
            });
        }
        for (at, text) in found {
            diagnostic_at!(self.lexer, &at, Level::Error, "{text}");
        }
    }

    /// The functions whose names hold on to a closure of the caller's or to one a loop makes, while
    /// the loop makes the next: neither the text nor the type says when to release it.
    fn held_on_in_loops(&self, found: &mut Vec<(Position, String)>) {
        for d in 0..self.data.definitions() {
            let def = self.data.def(d);
            let def_body = self.data.body(d);
            let vars = &def_body.variables;
            if !matches!(def.def_type, DefType::Function) || vars.done {
                continue;
            }
            let Some(held) = held_on_in_a_loop(def_body.code(), vars, &self.data) else {
                continue;
            };
            let names: Vec<String> = held
                .names
                .iter()
                .map(|&v| format!("`{}`", vars.name(v)))
                .collect();
            let (who, verb) = match &names[..] {
                [] => ("a name".to_string(), "holds"),
                [one] => (one.clone(), "holds"),
                [first @ .., last] => (format!("{} and {last}", first.join(", ")), "hold"),
            };
            let made = if held.line == 0 {
                "one this function makes".to_string()
            } else {
                format!("one that line {} makes", held.line)
            };
            let given = vars.name(held.given);
            let way_out = self.calls_it(given, vars.tp(held.given));
            found.push((
                def.position,
                format!(
                    "{who} {verb} on to the closure in `{given}` or to {made}, while a loop gives \
                     them the next: no text says when to release it. In place of `{given}`, use what a \
                     function `own({given})` answers: {way_out}"
                ),
            ));
        }
    }

    /// The refusal of each function in `values` that keeps a function it is given.
    fn kept_by_values(&self, values: &[FunctionValue]) -> Vec<(Position, String)> {
        let (kept, _) = closure_keeps(&self.data, values.iter().map(|v| v.of).collect());
        let mut found = Vec::new();
        let mut told: HashSet<u32> = HashSet::default();
        for v in values {
            let Some(&p) = kept.get(&v.of).and_then(|k| k.iter().min()) else {
                continue;
            };
            let def = self.data.def(v.of);
            let Some(param) = def.attributes().get(usize::from(p)) else {
                continue;
            };
            let calls = self.calls_it(&param.name, &param.typedef);
            let keeps = format!(
                "keeps the function it is given (`{}`) in a collection, a struct field or a stored \
                 tuple, which holds a plain function, and a call through a function value cannot \
                 tell whether that one captures",
                param.name
            );
            if def.name().contains("__lambda") {
                if told.insert(v.of) {
                    found.push((
                        def.position,
                        format!("this closure {keeps}. Store {calls} in a struct field instead"),
                    ));
                }
            } else {
                found.push((
                    v.at,
                    format!(
                        "`{}` cannot be used as a value: it {keeps}. Call it by its name, or let it \
                         store {calls} in a struct field",
                        crate::data::Data::form_of_key(&def.original_name())
                    ),
                ));
            }
        }
        found
    }

    /// The refusal of `d`, which answers a given closure at one exit and its own at another.
    fn mixed_answer(&self, d: u32, of: &Gives) -> String {
        let def = self.data.def(d);
        let def_body = self.data.body(d);
        let mut leaves = Vec::new();
        let mut line = def.position.line;
        exits(def_body.code(), &mut line, true, &mut leaves);
        let (mut given, mut own) = (None, None);
        for (leaf, line) in leaves {
            let mut one = Gives::default();
            value_gives(
                &self.data,
                &def_body.variables,
                def_body.code(),
                leaf,
                &mut HashSet::default(),
                &mut HashSet::default(),
                &mut one,
            );
            if one.own {
                own = own.or(Some(line));
            }
            if one.captured || !one.params.is_empty() {
                given = given.or(Some(line));
            }
        }
        let (what, way_out) = self.given_name(d, of);
        let name = if def.name().contains("__lambda") {
            "this closure".to_string()
        } else {
            format!("`{}`", crate::data::Data::form_of_key(&def.original_name()))
        };
        let (given, own) = (given.unwrap_or(line), own.unwrap_or(line));
        let where_ = if given == own {
            format!("{what} or one it makes (line {given})")
        } else {
            format!("{what} on line {given} and one it makes on line {own}")
        };
        format!(
            "{name} answers {where_}: its caller cannot tell which of them to release. Answer \
             {way_out} in place of the given one"
        )
    }
}
