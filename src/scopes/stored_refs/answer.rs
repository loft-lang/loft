// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-H-RefHome` — what a function ANSWERS carries the references of its value wherever the
//! caller puts it, so every road out of a function is judged as a write into its return buffer:
//! a local or a temporary returned in its own store, an arm of a choice, a call's answer.  And a
//! call through a FUNCTION VALUE answers what the function it holds answers: where one definition
//! is all it can hold that definition's summary says it, its captures included; where it may hold
//! any, the answer is taken to name every record it was handed that such a reference can name.

use super::{Hold, Life, Walk};
use crate::data::{Data, Definition, Type, Value};
use crate::fxhash::FxHashSet as HashSet;
use crate::use_analysis::collect_yielded;

/// The function values of one body: what each can hold, and what the closures it was given
/// captured.
#[derive(Default)]
pub(super) struct FnValues {
    targets: crate::fxhash::FxHashMap<u16, u32>,
    captures: crate::fxhash::FxHashMap<u16, Vec<u16>>,
}

/// The variables of the hidden parameters that are work buffers.
pub(super) fn work_buffers(def: &Definition) -> HashSet<u16> {
    let arguments = def.variables.arguments();
    let marked = def.attributes().iter().zip(arguments);
    marked
        .filter(|(a, _)| a.hidden && a.work_buffer)
        .map(|(_, v)| v)
        .collect()
}

/// The records a `reference<T>` inside a value of type `from` can name, each with its field.
fn reference_targets(data: &Data, from: &Type) -> Vec<(String, Type)> {
    let mut out = Vec::new();
    let mut seen: Vec<u32> = Vec::new();
    let mut work = std::collections::VecDeque::from([(String::new(), from)]);
    while let Some((name, t)) = work.pop_front() {
        if let Type::RefVar(b) | Type::Rewritten(b) | Type::Optional(b) = t {
            work.push_back((name, b));
            continue;
        }
        // The field's type carries the share marker (`u16::MAX`) that selects its layout.
        if matches!(t.base(), Type::Reference(_, _)) && t.depend().contains(&u16::MAX) {
            out.push((name, t.clone()));
            continue;
        }
        match t.base() {
            Type::Vector(e, _) => work.push_back((name, e)),
            Type::Tuple(ms) => work.extend(ms.iter().map(|m| (name.clone(), m))),
            Type::Reference(d, _)
            | Type::Enum(d, true, _)
            | Type::Sorted(d, _, _)
            | Type::Index(d, _, _)
            | Type::Hash(d, _, _)
            | Type::Radix(d, _, _)
            | Type::Trie(d, _, _)
                if !seen.contains(d) =>
            {
                seen.push(*d);
                for r in std::iter::once(*d).chain(data.children_of(*d)) {
                    let fields = &data.def(r).attributes;
                    work.extend(fields.iter().map(|a| (a.name.clone(), &a.typedef)));
                }
            }
            _ => {}
        }
    }
    out
}

/// The values `value` may be, one per path; itself when it is no choice.
pub(super) fn arms(value: &Value) -> Vec<&Value> {
    let mut out = Vec::new();
    collect_yielded(value, &mut out);
    if out.len() < 2 { vec![value] } else { out }
}

/// The function value and the arguments of the call a value is, or is read out of (`f(d).h`).
fn function_value_call(value: &Value, data: &Data) -> Option<(u16, Vec<Value>)> {
    match value.unspan() {
        Value::CallRef(f, args) => Some((*f, args.clone())),
        Value::Call(d, args)
            if matches!(
                data.def(*d).name(),
                "OpGetField"
                    | "OpVectorRef"
                    | "OpGetVector"
                    | "OpGetVectorNullable"
                    | "OpGetRecord"
            ) =>
        {
            function_value_call(args.first()?, data)
        }
        Value::Block(b) => function_value_call(b.operators.last()?, data),
        Value::Insert(ops) => function_value_call(ops.last()?, data),
        _ => None,
    }
}

impl Walk<'_> {
    /// `value` leaves the function as (an arm of) its answer.
    pub(super) fn answer(&mut self, value: &Value, line: u32) {
        let Some(slot) = self.data.def(self.d_nr).hidden_return_buffer_attr() else {
            return;
        };
        let Some(&buffer) = self.function.arguments().get(slot) else {
            return;
        };
        if !crate::data::type_holds_stored_ref(self.data, &self.data.def(self.d_nr).returned) {
            return;
        }
        let mut yielded = Vec::new();
        collect_yielded(value, &mut yielded);
        for one in yielded {
            for v in self.answers(one) {
                let mut holds = self.function_value_holds(&v);
                for a in self.answered_args(&v) {
                    if let Some(s) = self.source(a) {
                        holds.extend(self.leaving_with(s));
                    }
                }
                if let Some(s) = self.source(&v) {
                    holds.extend(self.leaving_with(s));
                }
                for hold in &mut holds {
                    hold.at = None;
                }
                self.carry(buffer, &Life::Caller(buffer), holds, "", false, None, line);
            }
        }
    }

    /// The references a local `s` takes out of the function.  A parameter's are its caller's, who
    /// reads them off the dependencies of the answer; and a record that lies in what leaves
    /// (`t.first = t.items[0]`, `t` answered), or is kept in its store, goes with it.
    fn leaving_with(&self, s: u16) -> Vec<Hold> {
        let Ok(vars) = self.chain(s) else {
            return Vec::new();
        };
        self.holds_of(s)
            .into_iter()
            .filter(|h| {
                let inside = |v: u16| {
                    self.chain(v)
                        .is_ok_and(|home| home.iter().any(|o| vars.contains(o)))
                };
                !inside(h.home) && !h.kept_in.is_some_and(inside)
            })
            .collect()
    }

    /// The function values of this body, read once.
    fn fn_values(&self) -> &FnValues {
        self.fn_values.get_or_init(|| {
            let function = self.function;
            if !(0..function.count())
                .any(|v| matches!(function.tp(v).peel_link().base(), Type::Function(..)))
            {
                return FnValues::default();
            }
            let code = self.data.def(self.d_nr).code();
            let mut out = FnValues {
                targets: crate::scopes::phase::collect_fnref_targets(code, function),
                ..FnValues::default()
            };
            code.walk(&mut |n| {
                if let Value::Set(v, rhs) = n
                    && matches!(function.tp(*v).base(), Type::Function(..))
                {
                    let taken = self.captured_by(rhs);
                    out.captures.entry(*v).or_default().extend(taken);
                }
            });
            out
        })
    }

    /// The variables whose records the closures built in `value` captured.
    fn captured_by(&self, value: &Value) -> Vec<u16> {
        let mut out = Vec::new();
        value.walk(&mut |n| {
            if let Value::Call(d, args) = n
                && self.data.def(*d).name() == "OpSetDbRef"
                && let [closure, _, Value::Var(captured)] = args.as_slice()
                && self
                    .root(closure)
                    .is_some_and(|c| self.function.label(c).starts_with("___clos"))
                && !out.contains(captured)
            {
                out.push(*captured);
            }
        });
        out
    }

    /// The references of the function value `value`: the records its closure captured, or what
    /// the caller's closure did when it is a parameter.
    pub(super) fn closure_holds(&self, value: &Value) -> Vec<Hold> {
        let mut captured = self.captured_by(value);
        let mut out = Vec::new();
        for one in arms(value) {
            if let Value::Var(v) = one.unspan() {
                if self.function.is_argument(*v) {
                    out.extend(self.holds_of(*v));
                }
                captured.extend(self.fn_values().captures.get(v).into_iter().flatten());
            }
        }
        for c in captured {
            out.extend(self.whole_record(c, String::new()));
            out.extend(self.holds_of(c));
        }
        out
    }

    /// A reference to the record of `home` itself, which a refill of `home` writes over.
    fn whole_record(&self, home: u16, field: String) -> Option<Hold> {
        let mut hold = self.hold_for(home, field)?;
        hold.root = true;
        Some(hold)
    }

    /// The one definition the function value `f` can hold.
    fn target_of(&self, f: u16) -> Option<u32> {
        self.fn_values()
            .targets
            .get(&f)
            .copied()
            .filter(|&d| d != u32::MAX)
    }

    /// The references a call through a function value answers with, `value` being that call or
    /// a part read out of its answer.
    pub(super) fn function_value_holds(&self, value: &Value) -> Vec<Hold> {
        let Some((f, args)) = function_value_call(value, self.data) else {
            return Vec::new();
        };
        let Some(d) = self.target_of(f) else {
            let Type::Function(_, answer, ..) = self.function.tp(f).peel_link().base() else {
                return Vec::new();
            };
            let named = reference_targets(self.data, answer);
            if named.is_empty() {
                return Vec::new();
            }
            let mut out = self.closure_holds(&Value::Var(f));
            for a in &args {
                out.extend(self.handed(a, &named));
            }
            return out;
        };
        let Some(slot) = self.data.def(d).hidden_return_buffer_attr() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for link in self.pairs.get(&d).into_iter().flatten() {
            if usize::from(link.holder) != slot {
                continue;
            }
            let Some(a) = args.get(usize::from(link.home)) else {
                // The closure's record is no argument of the call.
                out.extend(self.closure_holds(&Value::Var(f)));
                continue;
            };
            for home in self.answers(a).iter().filter_map(|m| self.home(m)) {
                if link.carried {
                    out.extend(self.holds_of(home));
                } else if let Some(mut hold) = self.hold_for(home, link.field.clone()) {
                    hold.root = link.root;
                    out.push(hold);
                }
            }
        }
        out
    }

    /// What a function nobody can name may keep of argument `a`: a reference to its record where
    /// one of the `named` types can lie in it, and the references it carries.
    fn handed(&self, a: &Value, named: &[(String, Type)]) -> Vec<Hold> {
        let mut out = Vec::new();
        for home in self.answers(a).iter().filter_map(|m| self.home(m)) {
            let tp = self.function.tp(home);
            if matches!(tp.peel_link().base(), Type::Function(..)) {
                continue;
            }
            let field = named
                .iter()
                .find(|(_, t)| crate::data::type_may_hold(self.data, tp, std::slice::from_ref(t)));
            if let Some((field, _)) = field {
                out.extend(self.whole_record(home, field.clone()));
            }
            if crate::data::type_holds_stored_ref(self.data, tp) {
                out.extend(self.holds_of(home));
            }
        }
        out
    }

    /// `f(h, d)` through a function value: what it may store in one argument of another.
    pub(super) fn function_value_stores(&mut self, f: u16, args: &[Value], line: u32) {
        if let Some(d) = self.target_of(f) {
            self.call(d, args, line);
            return;
        }
        for (i, holder) in args.iter().enumerate() {
            let Some(h) = self.root(holder) else {
                continue;
            };
            let named = reference_targets(self.data, self.function.tp(h));
            if named.is_empty() {
                continue;
            }
            let Some(lasts) = self.holder_life(h) else {
                continue;
            };
            let mut holds = Vec::new();
            for (j, a) in args.iter().enumerate() {
                if i != j {
                    holds.extend(self.handed(a, &named));
                }
            }
            let via = format!(
                " (`{}` may hold a function that stores it there)",
                self.function.name(f)
            );
            let before = self.out.refusals.len();
            self.carry(h, &lasts, holds, &via, false, None, line);
            if self.out.refusals.len() > before {
                return;
            }
        }
    }
}
