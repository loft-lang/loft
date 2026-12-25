// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapOwn` at an assignment that displaces a call's closure.
//!
//! `f = made(1); f = made(2)` drops the last name of the first closure, whatever becomes of the
//! second.  The scan releases it where `f` stays in the frame (`Scopes::fnref_call_rebind`) and
//! declines where `f` is captured or returned ANYWHERE, though a capture or a return that comes
//! after the assignment holds the new value.  Here the question is asked of the assignment: on
//! every path to it, is what `f` holds a closure a call answered that nothing else was given?
//! Then it is released there.  The text decides; nothing is compared at run time.
//!
//! A pass of a loop lends such a closure to names that let go of it by the next one: a closure
//! that captures `f` and is only called in the pass, and a local that is only called
//! (`a = if c { fw } else { f = made(i); f }`), which lets go where it is assigned again.  The
//! closure built in the pass lets go sooner where nothing calls it any more
//! (`g = fn() { f() }; g(); f = made(i)`).
//!
//! Runs on the scan's own output, so a release the scan placed is seen as what it is: it reads
//! the local, and this pass leaves that assignment alone.

use super::closure_keep::{
    dead_after_each, only_calls_argument, type_may_carry_fnref, value_may_carry_fnref,
};
use crate::data::{Data, DefType, Type, Value, v_set};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;
use std::collections::BTreeSet;

/// What a fn local holds at a point of the body.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Held {
    /// Something this pass cannot vouch for: another name may hold it, or none was given yet.
    Unknown,
    /// No closure at all: null, or a function that captured nothing.
    Nothing,
    /// A closure a call answered, which this local alone names, with those it is lent to
    /// ([`Walk::lent`]).
    Sole,
}

impl Held {
    fn join(self, other: Held) -> Held {
        if self == Held::Unknown || other == Held::Unknown {
            Held::Unknown
        } else {
            self.max(other)
        }
    }
}

/// Release every closure an assignment of `d_nr` displaces and nothing else names.
pub(super) fn release_displaced(data: &mut Data, d_nr: u32) {
    if crate::keys::displaced_closure_release_off() {
        return;
    }
    let def = data.def(d_nr);
    if !matches!(def.def_type, DefType::Function) {
        return;
    }
    let vars = def.variables();
    let mut assigned = vec![0u32; vars.count() as usize];
    def.code.walk(&mut |n| {
        if let Value::Set(v, _) = n
            && let Some(times) = assigned.get_mut(*v as usize)
        {
            *times += 1;
        }
    });
    let locals: Vec<u16> = (0..vars.count())
        .filter(|&v| {
            assigned[v as usize] > 1
                && !vars.is_argument(v)
                && !vars.is_compiler_generated(v)
                && matches!(vars.tp(v).base(), Type::Function(..))
        })
        .collect();
    if locals.is_empty() {
        return;
    }
    let borrowers = Borrowers::of(data, vars, def.code());
    let mut code = std::mem::replace(&mut data.definitions[d_nr as usize].code, Value::Null);
    let mut vars = data.def(d_nr).variables().clone();
    let mut temps = 0;
    for v in locals {
        let ended = borrowers.ended_at(&code, v);
        let mut walk = Walk {
            data,
            vars: &mut vars,
            v,
            borrowers: &borrowers,
            ended: &ended,
            lent: BTreeSet::new(),
            seen: BTreeSet::new(),
            now: Held::Unknown,
            low: Held::Unknown,
            high: Held::Unknown,
            write: true,
            temps: &mut temps,
        };
        walk.visit(&mut code, None);
    }
    let def = &mut data.definitions[d_nr as usize];
    def.code = code;
    if temps > 0 {
        def.variables = vars;
    }
}

/// `@FR-L-CapOwn` — is `call` a call of a function that answers a function value, handed no
/// argument that can carry one but at a parameter it owns (a moved variant's)?  Then the closure it
/// answers, if any, is the caller's: it was made in the callee or below, or handed over to it, and
/// no other name for it outlives the call.
pub(crate) fn answers_own_closure(call: &Value, vars: &Function, data: &Data) -> bool {
    let Value::Call(f, args) = call.unspan() else {
        return false;
    };
    if crate::closure_copy::is_copier(data, *f) {
        return true;
    }
    let def = data.def(*f);
    matches!(def.def_type, DefType::Function)
        && !def.is_operator()
        && matches!(def.returned().base(), Type::Function(..))
        && !args
            .iter()
            .enumerate()
            .any(|(i, a)| !takes_closure(data, *f, i) && value_may_carry_fnref(a, vars, data))
}

/// [`answers_own_closure`], with the callees' bodies read: a parameter the callee only calls is
/// lent for the call, and the answer is not it.  The parser cannot ask this, a callee below its
/// caller having no body yet; the store records ask it of the settled bodies.
pub(crate) fn answer_is_the_callers(call: &Value, vars: &Function, data: &Data) -> bool {
    if answers_own_closure(call, vars, data) {
        return true;
    }
    let Value::Call(f, args) = call.unspan() else {
        return false;
    };
    if crate::closure_copy::is_copier(data, *f) {
        return true;
    }
    let def = data.def(*f);
    matches!(def.def_type, DefType::Function)
        && !def.is_operator()
        && matches!(def.returned().base(), Type::Function(..))
        && args.iter().enumerate().all(|(i, a)| {
            takes_closure(data, *f, i)
                || !value_may_carry_fnref(a, vars, data)
                || only_calls_argument(data, *f, i)
        })
}

/// Does this frame release the closure `call` answers?  `LOFT_NO_CALLED_ARGUMENT_ANSWER=1` reads no
/// callee's body for it.
pub(crate) fn released_here(call: &Value, vars: &Function, data: &Data) -> bool {
    if crate::env_once!(std::env::var_os("LOFT_NO_CALLED_ARGUMENT_ANSWER").is_some()) {
        return answers_own_closure(call, vars, data);
    }
    answer_is_the_callers(call, vars, data)
}

/// `@FR-L-CapOwn` — `either(c, f)()`: the closure a call answers has no name but the block's own,
/// which the parser marked as one that may be the closure `f` holds.  Where the bodies say it is
/// the caller's, the block releases it; where they leave both open, [`own_what_was_not_lent`].
pub(super) fn release_unnamed_answers(data: &mut Data, fresh: &[u32]) {
    // Off as well where no callee's body is read: the two answer one question.
    let own_off = crate::env_once!(
        std::env::var_os("LOFT_NO_CALLED_ANSWER_OWNER").is_some()
            || std::env::var_os("LOFT_NO_CALLED_ARGUMENT_ANSWER").is_some()
    );
    for &d_nr in fresh {
        let def = data.def(d_nr);
        let vars = def.variables();
        let mut found = Vec::new();
        let mut open = Vec::new();
        def.code().walk(&mut |n| {
            if let Value::Block(b) = n
                && b.name == "fn_call_tmp"
                && let Some(Value::Set(v, call)) = b.operators.first().map(bound_last)
            {
                if released_here(call, vars, data) {
                    if vars.is_skip_free(*v) {
                        found.push(*v);
                    }
                } else if !own_off && lends_only_names(call, vars, data) {
                    open.push(*v);
                }
            }
        });
        for v in found {
            data.definitions[d_nr as usize].variables.clear_skip_free(v);
        }
        if open.is_empty() {
            continue;
        }
        let def = &mut data.definitions[d_nr as usize];
        let mut code = std::mem::replace(&mut def.code, Value::Null);
        let mut vars = def.variables.clone();
        own_what_was_not_lent(&mut code, &open, &mut vars, data);
        let def = &mut data.definitions[d_nr as usize];
        def.code = code;
        def.variables = vars;
    }
}

/// `{ t = either(c, f); t() }` as `{ t = either(c, f); own = t; <own lets go where it is f's>; t() }`.
///
/// Every closure the call was lent has a name here, so what the answer is, is asked of those names:
/// one of them, and that name releases it; none, and it was made for this block, whose end releases
/// `own`.  A return out of the block releases it the same way.
fn own_what_was_not_lent(n: &mut Value, open: &[u16], vars: &mut Function, data: &Data) {
    n.for_each_child_mut(&mut |c| own_what_was_not_lent(c, open, vars, data));
    let Value::Block(b) = n else {
        return;
    };
    if b.name != "fn_call_tmp" {
        return;
    }
    let v = match b.operators.first().map(bound_last) {
        Some(Value::Set(v, _)) if open.contains(v) => *v,
        _ => return,
    };
    let mut before = Vec::new();
    let mut lent = Vec::new();
    if let Some(Value::Set(_, call)) = b.operators.first_mut().map(bound_last_mut) {
        name_lent(call, vars, data, &mut before);
        if let Value::Call(f, args) = call.unspan() {
            for (i, a) in args.iter().enumerate() {
                if !takes_closure(data, *f, i) {
                    names_only(a, vars, data, &mut lent);
                }
            }
        }
    }
    let own = vars.add_temp_var(
        &format!("__fnown_{}", vars.count()),
        &vars.tp(v).without_deps(),
    );
    vars.set_skip_free(v);
    let detach = data.def_nr("OpFnRefDetachShared");
    let mut after = vec![v_set(own, Value::Var(v))];
    after.extend(
        lent.into_iter()
            .map(|x| Value::Call(detach, vec![Value::Var(own), Value::Var(x)])),
    );
    b.operators.splice(1..1, after);
    b.operators.splice(0..0, before);
}

/// Is `tp` a function whose own calls hand out no closure?  One that does (`called(h)()`, `h` a
/// `fn() -> fn() -> integer`) may give the callee a closure it captured, which has no name here.
fn hands_out_no_closure(tp: &Type, data: &Data) -> bool {
    matches!(tp.base(), Type::Function(params, ret, ..)
        if !params
            .iter()
            .chain([ret.as_ref()])
            .any(|t| type_may_carry_fnref(t, data, &mut HashSet::default())))
}

/// Can every closure `call` is lent be given a name here?  Not one inside a struct or behind a
/// link, nor one the called function value captured itself.
fn lends_only_names(call: &Value, vars: &Function, data: &Data) -> bool {
    let Value::Call(f, args) = call.unspan() else {
        return false;
    };
    let def = data.def(*f);
    if !matches!(def.def_type, DefType::Function)
        || def.is_operator()
        || !matches!(def.returned().base(), Type::Function(..))
    {
        return false;
    }
    // An argument that runs code and gets no name would run after the ones that do.
    let mut stays = false;
    args.iter().enumerate().all(|(i, a)| {
        let Some(p) = def.attributes().get(i) else {
            return false;
        };
        let (makes, borrows) = (makes_closure(a, vars, data), borrows(a, vars, data));
        let lent = !takes_closure(data, *f, i) && value_may_carry_fnref(a, vars, data);
        let ok = !lent
            || hands_out_no_closure(&p.typedef, data)
                && (names_only(a, vars, data, &mut Vec::new()) || (makes || borrows) && !stays);
        stays |= !(lent && (makes || borrows))
            && !super::held_answer::is_scalar(&p.typedef)
            && runs_code(a, data);
        ok
    })
}

fn runs_code(a: &Value, data: &Data) -> bool {
    a.any_node(&mut |n| {
        matches!(n, Value::Set(..) | Value::CallRef(..))
            || matches!(n, Value::Call(g, _) if !data.def(*g).is_operator())
    })
}

/// Is `a` a call that answers a function value (`held_answer::name_args` gives it a name)?
fn makes_closure(a: &Value, vars: &Function, data: &Data) -> bool {
    match a.unspan() {
        Value::Call(f, _) => {
            !data.def(*f).is_operator()
                && matches!(data.def(*f).returned().base(), Type::Function(..))
        }
        Value::CallRef(p, _) => matches!(vars.tp(*p).base(), Type::Function(_, r, ..)
            if matches!(r.base(), Type::Function(..))),
        _ => false,
    }
}

/// Is `a` a function value something else owns: a closure written there, whose record is a local
/// of the frame, or one read off a place (a closure's capture, a field, an element)?
fn borrows(a: &Value, vars: &Function, data: &Data) -> bool {
    match a.unspan() {
        Value::FnRef(..) => true,
        Value::Block(b) => {
            b.name == "fn_ref_with_closure"
                || b.name.starts_with("fn_ref_field")
                || only_value(b).is_some_and(|v| borrows(v, vars, data))
        }
        Value::Call(f, _) => data.def(*f).is_operator(),
        Value::If(_, t, e) => [t, e]
            .into_iter()
            .all(|v| borrows(v, vars, data) || names_only(v, vars, data, &mut Vec::new())),
        _ => false,
    }
}

/// The value of a block that does nothing else.  A local of any other block has ended where the
/// block has.
fn only_value(b: &crate::data::Block) -> Option<&Value> {
    let mut said = b
        .operators
        .iter()
        .filter(|o| !matches!(o.unspan(), Value::Line(_)));
    let first = said.next()?;
    said.next().is_none().then_some(first)
}

/// Give each closure `call` is lent a name, in `ops`: one a call makes a name that owns it, any
/// other that has none a name that only borrows it.  What ran before one of them still does.
fn name_lent(call: &mut Value, vars: &mut Function, data: &Data, ops: &mut Vec<Value>) {
    let Value::Call(f, args) = call.unspan_mut() else {
        return;
    };
    let f = *f;
    let lent: Vec<Option<bool>> = args
        .iter()
        .enumerate()
        .map(|(i, a)| {
            if takes_closure(data, f, i) || !value_may_carry_fnref(a, vars, data) {
                None
            } else if makes_closure(a, vars, data) {
                Some(true)
            } else {
                (!names_only(a, vars, data, &mut Vec::new())).then_some(false)
            }
        })
        .collect();
    let last = lent
        .iter()
        .rposition(Option::is_some)
        .map_or(0, |at| at + 1);
    for (i, a) in args.iter_mut().enumerate().take(last) {
        let tp = data.def(f).attributes()[i].typedef.without_deps();
        let x = match lent[i] {
            Some(false) => {
                let x = vars.add_temp_var(&format!("__fnlent_{}", vars.count()), &tp);
                vars.set_skip_free(x);
                ops.push(v_set(x, std::mem::replace(a, Value::Null)));
                x
            }
            None if !super::held_answer::is_scalar(&tp) || !runs_code(a, data) => continue,
            _ => {
                let value = std::mem::replace(a, Value::Null);
                super::held_answer::name_answer(value, &tp, vars, data, ops)
            }
        };
        *a = Value::Var(x);
    }
}

/// The fn locals `a` may be, in `out`; false where it may be a closure that is none of them.
fn names_only(a: &Value, vars: &Function, data: &Data, out: &mut Vec<u16>) -> bool {
    match a.unspan() {
        Value::Var(x) if matches!(vars.tp(*x).base(), Type::Function(..)) => {
            out.push(*x);
            true
        }
        Value::If(_, t, e) => {
            let then = names_only(t, vars, data, out);
            names_only(e, vars, data, out) && then
        }
        Value::Block(b) if only_value(b).is_some() => {
            only_value(b).is_some_and(|v| names_only(v, vars, data, out))
        }
        n => !value_may_carry_fnref(n, vars, data),
    }
}

/// The bind of the answer in the block's first statement: the last of a list, where the closures a
/// call made for it were given names ahead of it (`held_answer`).
fn bound_last(n: &Value) -> &Value {
    match n.unspan() {
        Value::Insert(ops) => ops.last().map_or(n, bound_last),
        n => n,
    }
}

/// [`bound_last`], to write.
fn bound_last_mut(n: &mut Value) -> &mut Value {
    let n = n.unspan_mut();
    if !matches!(n, Value::Insert(ops) if !ops.is_empty()) {
        return n;
    }
    match n {
        Value::Insert(ops) => bound_last_mut(ops.last_mut().expect("not empty")),
        _ => unreachable!("an insert"),
    }
}

/// `@FR-L-CapOwn` — is parameter `i` of `f` a function value the callee owns (a moved variant's,
/// `crate::variants`)?  The caller then holds no name for the closure it hands over there.
pub(super) fn takes_closure(data: &Data, f: u32, i: usize) -> bool {
    if i >= 64 || f as usize >= data.definitions.len() {
        return false;
    }
    let def = data.def(f);
    def.moved_params() & (1u64 << i) != 0
        && def
            .attributes()
            .get(i)
            .is_some_and(|a| matches!(a.typedef.base(), Type::Function(..)))
}

/// The names a closure may be lent to: none of them releases it, and the text says where each
/// lets go of it.
struct Borrowers {
    /// The records of closures built in a loop and only called in that pass.
    records: HashSet<u16>,
    /// The fn locals that are called, captured by such a closure, and read no other way.
    called: HashSet<u16>,
    /// Per record of `records` that only fn locals hold which are called and read no other way:
    /// those locals.
    holders: HashMap<u16, Vec<u16>>,
}

impl Borrowers {
    fn of(data: &Data, vars: &Function, code: &Value) -> Borrowers {
        let confined = super::closure_keep::pass_confined_records(data, vars, code);
        let records: HashSet<u16> = (0..vars.count())
            .filter(|&v| matches!(vars.tp(v).base(), Type::Reference(r, _) if confined.contains(r)))
            .collect();
        let mut called: HashSet<u16> = (0..vars.count())
            .filter(|&v| !vars.is_argument(v) && matches!(vars.tp(v).base(), Type::Function(..)))
            .collect();
        let ends = ["OpFnRefDetachShared", "OpDropFnRef", "OpFreeRef"].map(|n| data.def_nr(n));
        let tests = ["OpDistinctStore", "OpFnRefClosure"].map(|n| data.def_nr(n));
        strike_read(code, &records, &ends, tests, &mut called);
        let holders = holders_of(code, &records);
        Borrowers {
            records,
            called,
            holders,
        }
    }

    /// Per assignment of `v`, by its address: the records nothing calls from there on.
    fn ended_at(&self, code: &Value, v: u16) -> HashMap<usize, Vec<u16>> {
        let mut out: HashMap<usize, Vec<u16>> = HashMap::default();
        if self.holders.is_empty() {
            return out;
        }
        code.walk(&mut |n| {
            if !matches!(n, Value::Set(x, _) if *x == v) {
                return;
            }
            let here = |m: &Value| std::ptr::eq(m.unspan(), n);
            let ended = self
                .holders
                .iter()
                .filter(|(_, by)| by.iter().all(|h| dead_after_each(code, &[*h], &here)))
                .map(|(record, _)| *record)
                .collect();
            out.insert(std::ptr::from_ref(n) as usize, ended);
        });
        out
    }
}

/// [`Borrowers::holders`]: a record built anywhere but as the value of a fn local has none, and
/// neither has one whose local is read as a value.
fn holders_of(code: &Value, records: &HashSet<u16>) -> HashMap<u16, Vec<u16>> {
    let mut holders: HashMap<u16, Vec<u16>> = HashMap::default();
    let mut builds: HashMap<u16, usize> = HashMap::default();
    let mut read: HashSet<u16> = HashSet::default();
    code.walk(&mut |n| match n {
        Value::Set(h, rhs) => {
            if let Some(r) = record_built(rhs).filter(|r| records.contains(r)) {
                holders.entry(r).or_default().push(*h);
            }
        }
        Value::Block(_) => {
            if let Some(r) = record_built(n) {
                *builds.entry(r).or_default() += 1;
            }
        }
        Value::Var(x) | Value::FnRefDnr(x) => {
            read.insert(*x);
        }
        _ => {}
    });
    holders
        .retain(|r, by| builds.get(r) == Some(&by.len()) && !by.iter().any(|h| read.contains(h)));
    holders
}

/// Take out of `called` each fn local `n` reads as a value: anywhere but in the build of one of
/// `records`, a release (`ends`) and the store test before one (`tests`).
fn strike_read(
    n: &Value,
    records: &HashSet<u16>,
    ends: &[u32; 3],
    tests: [u32; 2],
    called: &mut HashSet<u16>,
) {
    match n.unspan() {
        Value::Var(x) | Value::FnRefDnr(x) => {
            called.remove(x);
        }
        Value::Block(_) if record_built(n).is_some_and(|r| records.contains(&r)) => {}
        Value::Call(d, args) if ends.contains(d) || *d == tests[0] => {
            for a in args {
                let of = match a.unspan() {
                    Value::Call(c, inner) if *c == tests[1] && inner.len() == 1 => &inner[0],
                    _ => a,
                };
                if !matches!(of.unspan(), Value::Var(_)) {
                    strike_read(of, records, ends, tests, called);
                }
            }
        }
        other => other.for_each_child(&mut |c| strike_read(c, records, ends, tests, called)),
    }
}

/// The record local of the closure build `n`.
fn record_built(n: &Value) -> Option<u16> {
    super::capture_copy::built(n)
        .map(|(_, w)| w)
        .filter(|&w| w != u16::MAX)
}

struct Walk<'a> {
    data: &'a Data,
    vars: &'a mut Function,
    v: u16,
    borrowers: &'a Borrowers,
    /// [`Borrowers::ended_at`] each assignment of `v`.
    ended: &'a HashMap<usize, Vec<u16>>,
    /// The [`Borrowers`] that may name the closure `v` holds now.
    lent: BTreeSet<u16>,
    /// Those it was lent to since the innermost loop was entered.
    seen: BTreeSet<u16>,
    now: Held,
    /// The least and the most `now` has been since the innermost loop was entered.
    low: Held,
    high: Held,
    /// False on the reading pass over a loop's body, which only finds what a pass may leave.
    write: bool,
    temps: &'a mut u32,
}

impl Walk<'_> {
    fn hold(&mut self, held: Held) {
        self.now = held;
        self.low = self.low.min(held);
        self.high = self.high.max(held);
    }

    fn lend(&mut self, to: u16) {
        self.lent.insert(to);
        self.seen.insert(to);
    }

    /// Follow `node`, whose value is given to fn local `to` where one is named.
    fn visit(&mut self, node: &mut Value, to: Option<u16>) {
        let here = std::ptr::from_ref(node.unspan()) as usize;
        if let Some(record) = record_built(node)
            && self.borrowers.records.contains(&record)
        {
            if node.any_node(&mut |n| {
                matches!(n, Value::Var(x) | Value::FnRefDnr(x)
                    if *x == self.v || self.lent.contains(x))
            }) {
                self.lend(record);
            }
            return;
        }
        // A test of which store a local names, and a name that lets go of what it shares with
        // this one, hand it to nobody.
        if let Value::Call(d, args) = node.unspan_mut()
            && let [first, _] = args.as_mut_slice()
        {
            if *d == self.data.def_nr("OpDistinctStore") {
                return;
            }
            if *d == self.data.def_nr("OpFnRefDetachShared") {
                self.visit(first, None);
                return;
            }
        }
        match node.unspan_mut() {
            Value::Var(x) if *x == self.v && to.is_some_and(|a| self.borrowers.called.contains(&a)) => {
                self.lend(to.expect("a borrower"));
            }
            Value::Var(x) | Value::FnRefDnr(x) if *x == self.v => self.hold(Held::Unknown),
            Value::Set(x, rhs) if *x == self.v => {
                self.visit(rhs, None);
                for record in self.ended.get(&here).into_iter().flatten() {
                    self.lent.remove(record);
                }
                let displaced = self.now == Held::Sole && self.lent.is_empty();
                let held = self.answers(rhs);
                self.hold(held);
                self.lent.clear();
                if displaced && self.write {
                    let stmt = std::mem::replace(node, Value::Null);
                    *node = self.released(stmt);
                }
            }
            Value::Set(x, rhs) => {
                let x = *x;
                // It lets go of what it named: nothing reads that before the new value is there.
                if self.lent.contains(&x) && !rhs.any_node(&mut |n| reads_or_exits(n, x)) {
                    self.lent.remove(&x);
                }
                self.visit(rhs, Some(x));
            }
            Value::If(test, then, other) => {
                self.visit(test, None);
                let before = (self.now, self.lent.clone());
                self.visit(then, to);
                let after_then = std::mem::replace(&mut self.now, before.0);
                let mut lent_then = std::mem::replace(&mut self.lent, before.1);
                self.visit(other, to);
                // An arm that leaves does not reach what follows the branch.
                match (leaves(then), leaves(other)) {
                    (true, _) => {}
                    (_, true) => (self.now, self.lent) = (after_then, lent_then),
                    _ => {
                        self.now = self.now.join(after_then);
                        self.lent.append(&mut lent_then);
                    }
                }
            }
            Value::Loop(body) => self.passes(&mut body.operators),
            // Bodies that run apart from the text around them.
            Value::Iter(..) | Value::Parallel(..) => {
                if node.any_node(&mut |n| {
                    matches!(n, Value::Set(x, _) | Value::Var(x) | Value::FnRefDnr(x) if *x == self.v)
                }) {
                    self.hold(Held::Unknown);
                }
            }
            Value::Block(body) => self.list(&mut body.operators, to),
            Value::Insert(ops) => self.list(ops, to),
            other => other.for_each_child_mut(&mut |c| self.visit(c, None)),
        }
    }

    /// Follow a loop's `body`: once to find what a pass may leave, and again from there.
    fn passes(&mut self, body: &mut [Value]) {
        let (low, high, write) = (self.low, self.high, self.write);
        let seen = std::mem::replace(&mut self.seen, self.lent.clone());
        let outside = self.lent.clone();
        (self.low, self.high) = (self.now, self.now);
        self.write = false;
        for op in body.iter_mut() {
            self.visit(op, None);
        }
        // A pass begins, and the loop ends, with what any point of a pass may leave:
        // a `break` and a `continue` are such points.
        let any = if self.low == Held::Unknown {
            Held::Unknown
        } else {
            self.high
        };
        self.write = write;
        // A closure built in a pass is gone with it; a local may name one until it is
        // assigned again.
        let mut lent = self.seen.clone();
        lent.retain(|x| outside.contains(x) || !self.borrowers.records.contains(x));
        if write {
            (self.now, self.lent) = (any, lent.clone());
            for op in body.iter_mut() {
                self.visit(op, None);
            }
        }
        (self.now, self.lent) = (any, lent);
        self.seen.extend(seen);
        self.low = self.low.min(low).min(any);
        self.high = self.high.max(high).max(any);
    }

    /// Follow statements whose last one is the value given to `to`.
    fn list(&mut self, ops: &mut [Value], to: Option<u16>) {
        let last = ops.len().saturating_sub(1);
        for (i, op) in ops.iter_mut().enumerate() {
            self.visit(op, to.filter(|_| i == last));
        }
    }

    /// What the local holds once it is given `rhs`.
    fn answers(&self, rhs: &Value) -> Held {
        match rhs.unspan() {
            // A function's number alone is one that captured nothing.
            Value::Null | Value::Int(_) => Held::Nothing,
            Value::FnRef(_, u16::MAX, _) => Held::Nothing,
            Value::Call(..) if released_here(rhs, self.vars, self.data) => Held::Sole,
            Value::If(_, t, f) => self.answers(t).join(self.answers(f)),
            Value::Block(b) => b
                .operators
                .last()
                .map_or(Held::Unknown, |l| self.answers(l)),
            Value::Insert(ops) => ops.last().map_or(Held::Unknown, |l| self.answers(l)),
            _ => Held::Unknown,
        }
    }

    /// `stmt`, with the closure it displaces copied aside before it and released after it.
    fn released(&mut self, stmt: Value) -> Value {
        *self.temps += 1;
        let tp = self.vars.tp(self.v).clone();
        let tmp = self
            .vars
            .add_temp_var(&format!("__fdisp_s{}", self.temps), &tp);
        self.vars.set_scope(tmp, self.vars.scope(self.v));
        let of_tmp = |op: &str| Value::Call(self.data.def_nr(op), vec![Value::Var(tmp)]);
        let mut ops = vec![v_set(tmp, Value::Var(self.v)), stmt];
        if self.data.any_closure_drop() {
            ops.push(of_tmp("OpDropFnRef"));
        }
        ops.push(of_tmp("OpFreeRef"));
        ops.push(v_set(tmp, Value::Null));
        Value::Insert(ops)
    }
}

/// Does `n` read fn local `x`, or leave the statement it stands in?
fn reads_or_exits(n: &Value, x: u16) -> bool {
    match n.unspan() {
        Value::Var(y) | Value::FnRefDnr(y) | Value::CallRef(y, _) => *y == x,
        Value::Return(_) | Value::Break(_) | Value::Continue(_) => true,
        _ => false,
    }
}

/// Does control never pass the end of `n`?
fn leaves(n: &Value) -> bool {
    match n.unspan() {
        Value::Return(_) | Value::Break(_) | Value::Continue(_) => true,
        Value::Block(b) => b.operators.iter().any(leaves),
        Value::Insert(ops) => ops.iter().any(leaves),
        Value::If(_, t, f) => leaves(t) && leaves(f),
        _ => false,
    }
}
