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
use crate::variables::Function;

/// The function values of one body: what each can hold, and what the closures it was given
/// captured.
#[derive(Default)]
pub(super) struct FnValues {
    targets: crate::fxhash::FxHashMap<u16, u32>,
    captures: crate::fxhash::FxHashMap<u16, Vec<u16>>,
}

/// The buffer the call `value` delivers its own answer in.
pub(super) fn delivered_in(data: &Data, function: &Function, value: &Value) -> Option<u16> {
    let Value::Call(d, args) = value.unspan() else {
        return None;
    };
    let slot = data.def(*d).hidden_return_buffer_attr()?;
    match args.get(slot)?.unspan() {
        Value::Var(w) if function.label(*w).starts_with("__ref") => Some(*w),
        _ => None,
    }
}

/// Every local of `def` a call delivers its answer in.
pub(super) fn own_buffers(data: &Data, def_body: &crate::data::Body) -> HashSet<u16> {
    let mut out = HashSet::default();
    def_body.code().walk(&mut |n| {
        if let Some(w) = delivered_in(data, &def_body.variables, n)
            && !def_body.variables.is_argument(w)
        {
            out.insert(w);
        }
    });
    out
}

/// The variables of the hidden parameters that are work buffers.
pub(super) fn work_buffers(def: &Definition, def_body: &crate::data::Body) -> HashSet<u16> {
    let arguments = def_body.variables.arguments();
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
        let t = t.peel_link().base();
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
        let Some(buffer) = self.answer_buffer() else {
            return;
        };
        if !crate::data::type_holds_stored_ref(self.data, &self.data.def(self.d_nr).returned) {
            return;
        }
        let mut yielded = Vec::new();
        collect_yielded(value, &mut yielded);
        for one in yielded {
            for v in self.answers(one) {
                let own = self.function_value_own(&v);
                if !self.keep_own(buffer, &Life::Caller(buffer), &v, true, own, line) {
                    continue;
                }
                let mut holds = self.function_value_holds(&v);
                for a in self.answered_args(&v) {
                    if let Some(s) = self.source(a) {
                        holds.extend(self.leaving_with(s, buffer, line));
                    }
                }
                if let Some(s) = self.source(&v) {
                    holds.extend(self.leaving_with(s, buffer, line));
                }
                for hold in &mut holds {
                    hold.at = None;
                }
                self.carry(buffer, &Life::Caller(buffer), holds, "", false, None, line);
            }
        }
    }

    /// The variable of the hidden buffer the function's answer is delivered in.
    pub(super) fn answer_buffer(&self) -> Option<u16> {
        let slot = self.data.def(self.d_nr).hidden_return_buffer_attr()?;
        self.function.arguments().get(slot).copied()
    }

    /// The references a local `s` takes out of the function.  A parameter's are its caller's, who
    /// reads them off the dependencies of the answer; and a record that lies in what leaves
    /// (`t.first = t.items[0]`, `t` answered), or is kept in its store, goes with it: the
    /// answer then holds a reference into itself, which the caller is told.  A record that only
    /// ends beside `s` (`Bag { doc: Doc { .. } }`) is built in the store of `s`, to go with it too.
    fn leaving_with(&mut self, s: u16, buffer: u16, line: u32) -> Vec<Hold> {
        let Ok(vars) = self.chain(s) else {
            return Vec::new();
        };
        let inside = |v: u16| {
            self.chain(v)
                .is_ok_and(|home| home.iter().any(|o| vars.contains(o)))
        };
        let (within, out): (Vec<Hold>, Vec<Hold>) = self
            .holds_of(s)
            .into_iter()
            .partition(|h| inside(h.home) || h.kept_in.is_some_and(inside));
        for h in within {
            self.holds_itself(buffer, &h.field, h.root && h.home == s);
        }
        // Every one noted, not only what `s` names last: the arms of a choice fill one temporary.
        let built = self.beside.entry(s).or_default();
        for (field, place) in std::mem::take(built) {
            self.placed.insert((s, place.home));
            self.out.places.push(place);
            self.holds_itself(buffer, &field, false);
        }
        let mut left = Vec::new();
        for mut h in out {
            if self.placed.contains(&(s, h.home)) {
                continue;
            }
            if h.param == Some(buffer) && s != buffer && self.owned_record(s) {
                // The buffer is a local's own record here, and ends where `s` is answered instead.
                h.param = None;
                h.home_path = vec![0];
            }
            if let Some(mut ev) = self.evacuate(s, &h, true) {
                let message = self.message(buffer, &h, &Life::Caller(buffer), "", false);
                ev.refusal = Some(self.refusal_at(line, message));
                self.out.evacuations.push(ev);
                self.holds_itself(buffer, &h.field, false);
                continue;
            }
            left.push(h);
        }
        left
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
            let code = self.data.body(self.d_nr).code();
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
    /// the caller's closure did when it is a parameter.  `field` is the one they are written to.
    pub(super) fn closure_holds(&self, value: &Value, field: &str) -> Vec<Hold> {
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
            out.extend(self.whole_record(c, field.to_string()));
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
            let mut out = self.closure_holds(&Value::Var(f), &named[0].0);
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
            if usize::from(link.holder) != slot || link.home == link.holder {
                continue;
            }
            let Some(a) = args.get(usize::from(link.home)) else {
                // The closure's record is no argument of the call.
                out.extend(self.closure_holds(&Value::Var(f), &link.field));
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

    /// The references the answer of a call through a function value holds to records in itself,
    /// `value` as for [`Self::function_value_holds`]: the fields.
    pub(super) fn function_value_own(&self, value: &Value) -> Vec<String> {
        function_value_call(value, self.data)
            .map_or_else(Vec::new, |(f, _)| self.own_of(&Value::Var(f)))
    }

    /// [`Self::function_value_own`] of the function value `f`; one nobody can name may answer
    /// a reference into its answer wherever the type has one.
    fn own_of(&self, f: &Value) -> Vec<String> {
        let known = match f.unspan() {
            Value::Var(v) => self.target_of(*v).ok_or(*v),
            // A function named where its value goes is its number.
            Value::Int(n) | Value::FnRef(n, ..) => u32::try_from(*n).map_err(|_| u16::MAX),
            _ => return Vec::new(),
        };
        let d = match known {
            Ok(d) => d,
            Err(u16::MAX) => return Vec::new(),
            Err(v) => {
                let Type::Function(_, answer, ..) = self.function.tp(v).peel_link().base() else {
                    return Vec::new();
                };
                return reference_targets(self.data, answer)
                    .into_iter()
                    .take(1)
                    .map(|(field, _)| field)
                    .collect();
            }
        };
        let Some(slot) = self.data.def(d).hidden_return_buffer_attr() else {
            return Vec::new();
        };
        self.pairs
            .get(&d)
            .into_iter()
            .flatten()
            .filter(|p| usize::from(p.holder) == slot && p.home == p.holder)
            .map(|p| p.field.clone())
            .collect()
    }

    /// The function `value` is handed to a callee that answers what it answers, and copies it:
    /// a reference that answer holds into itself would name the original.  Refused here, where
    /// the function is known; a parameter's is judged by the caller.
    pub(super) fn handed_own(&mut self, h: u16, lasts: &Life, value: &Value, line: u32) -> bool {
        for one in arms(value) {
            let is_param = matches!(one.unspan(), Value::Var(v) if self.function.is_argument(*v));
            if !is_param && let Some(field) = self.own_of(one).first() {
                let msg = self.ends_here(h, field, lasts);
                self.refuse(line, msg);
                return false;
            }
        }
        true
    }

    /// What the function parameter `f` answers is put where a reference into itself (`field`) would
    /// outlive its record.  Only the caller knows the function, so it is told and judges it
    /// ([`Walk::answer_fits`]): the parameter paired with itself.
    pub(super) fn asked_of_caller(&mut self, f: u16, field: &str) {
        self.holds_itself(f, field, true);
    }

    /// May the function `value` be handed to `callee`, which puts its answer where a reference into
    /// itself would outlive its record ([`Walk::asked_of_caller`])?
    pub(super) fn answer_fits(&mut self, callee: u32, value: &Value, line: u32) -> bool {
        for one in arms(value) {
            let Some(field) = self.own_of(one).into_iter().next() else {
                continue;
            };
            if let Value::Var(v) = one.unspan()
                && self.function.is_argument(*v)
            {
                self.asked_of_caller(*v, &field);
                continue;
            }
            self.refuse(
                line,
                format!(
                    "the `{field}` field would outlive the record it names: that record lies in \
                     what the function handed to `{}` answers, and that answer is copied; give \
                     the field the record type itself so it holds its own copy",
                    self.callee_name(callee)
                ),
            );
            return false;
        }
        true
    }

    /// `h` takes `value`, an answer (or a part of one) that holds the references `own` into
    /// itself.  The answer lies in a temporary of the call: a variable takes the whole of it
    /// over (`bound`), while a part, an answer copied into a field or an element, and one copied
    /// on to the caller, name a record that ends with this block: kept where nothing reads it after that
    /// ([`Walk::read_once_ended`]).  Answers whether `h` may keep it.
    pub(super) fn keep_own(
        &mut self,
        h: u16,
        lasts: &Life,
        value: &Value,
        bound: bool,
        own: Vec<String>,
        line: u32,
    ) -> bool {
        let whole =
            (bound || !crate::keys::answer_home()) && matches!(value.unspan(), Value::CallRef(..));
        let by_param = function_value_call(value, self.data)
            .map(|(f, _)| f)
            .filter(|&f| self.function.is_argument(f));
        for field in own {
            if let Life::Caller(_) = lasts {
                // The caller names the function: `handed_own`.
                if by_param.is_some() {
                    continue;
                }
                let msg = self.ends_here(h, &field, lasts);
                self.refuse(line, msg);
                return false;
            }
            let Some(mut hold) = self.hold_for(h, field) else {
                continue;
            };
            hold.root = true;
            let passes = !whole && Self::outlives(lasts, &self.path);
            if passes && self.read_once_ended(h, None, Some(&self.path)) {
                if let Some(f) = by_param {
                    self.asked_of_caller(f, &hold.field);
                    continue;
                }
                let msg = self.ends_here(h, &hold.field, lasts);
                self.refuse(line, msg);
                return false;
            }
            hold.own = true;
            hold.answered_by = by_param;
            if passes {
                // Another name for it lasts as long as this pass.
                hold.home_path.clone_from(&self.path);
            } else {
                hold.home_path.push(u32::MAX);
            }
            self.remember(h, &[hold]);
        }
        true
    }

    /// The refusal of a reference into a temporary that ends with the block walked now.
    fn ends_here(&self, h: u16, field: &str, lasts: &Life) -> String {
        let hold = Hold {
            home: h,
            home_path: self.path.clone(),
            param: None,
            field: field.to_string(),
            root: true,
            at: None,
            target: u16::MAX,
            evacuated_from: None,
            kept_in: None,
            own: false,
            answered_by: None,
            carried: false,
        };
        self.message(h, &hold, lasts, "", false)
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
