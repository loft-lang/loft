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
pub(super) enum Held {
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
    let def_body = data.body(d_nr);
    if !matches!(def.def_type, DefType::Function) {
        return;
    }
    let vars = def_body.variables();
    let mut assigned = vec![0u32; vars.count() as usize];
    def_body.code.walk(&mut |n| {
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
    // The closures the caller hands over with a `&` parameter ([`super::written_releases`]).
    let released: Vec<u16> = (0..def.attributes().len())
        .filter(|&i| def.releases_param(i))
        .map(|i| vars.var(def.attributes()[i].var_name()))
        .collect();
    if locals.is_empty() && released.is_empty() {
        return;
    }
    let owned = released.into_iter().map(|v| (v, Held::Sole, true));
    let locals = locals.into_iter().map(|v| (v, Held::Unknown, false));
    let borrowers = Borrowers::of(data, vars, def_body.code());
    let mut code = std::mem::replace(&mut data.bodies[d_nr as usize].code, Value::Null);
    let mut vars = data.body(d_nr).variables().clone();
    let mut temps = 0;
    for (v, start, through) in owned.chain(locals) {
        let ended = borrowers.ended_at(&code, v);
        let mut walk = Walk {
            data,
            vars: &mut vars,
            v,
            borrowers: &borrowers,
            ended: &ended,
            lent: BTreeSet::new(),
            seen: BTreeSet::new(),
            now: start,
            low: start,
            high: start,
            write: true,
            temps: Some(&mut temps),
            able: &|g, i| data.def(g).releases_param(i),
            found: Vec::new(),
            through,
            refused: false,
            looped: false,
            ties: HashSet::default(),
            tied: false,
        };
        walk.visit(&mut code, None);
    }
    let def_body = &mut data.bodies[d_nr as usize];
    def_body.code = code;
    if temps > 0 {
        def_body.variables = vars;
    }
}

/// `@FR-L-CapOwn` — is `call` a call of a function that answers a function value, handed no
/// argument that can carry one but at a parameter it owns (a moved variant's)?  Then the closure it
/// answers, if any, is the caller's: it was made in the callee or below, or handed over to it, and
/// no other name for it outlives the call.
///
/// A call through a function value answers no closure the value was handed or holds: such a function
/// is refused as a value (`Parser::check_given_answers`).
pub(crate) fn answers_own_closure(call: &Value, vars: &Function, data: &Data) -> bool {
    if let Some(f) = call.value_call() {
        return !crate::keys::given_answer_refusal_off()
            && f < vars.count()
            && matches!(vars.tp(f).base(), Type::Function(_, answer, ..)
                if matches!(answer.base(), Type::Function(..)));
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
/// the caller's, the block releases it.
pub(super) fn release_unnamed_answers(data: &mut Data, fresh: &[u32]) {
    for &d_nr in fresh {
        let def_body = data.body(d_nr);
        let vars = def_body.variables();
        let mut found = Vec::new();
        def_body.code().walk(&mut |n| {
            if let Value::Block(b) = n
                && b.name == "fn_call_tmp"
                && let Some(Value::Set(v, call)) = b.operators.first().map(bound_last)
                && vars.is_skip_free(*v)
                && released_here(answered_last(call), vars, data)
            {
                found.push(*v);
            }
        });
        for v in found {
            data.bodies[d_nr as usize].variables.clear_skip_free(v);
        }
    }
}

/// The bind of the answer in the block's first statement: the last of a list, where the closures a
/// call made for it were given names ahead of it (`held_answer`).
/// What a block answers, where that is the value of its tail or of the local its tail names:
/// `{ g(); mk() }` and `{ m = mk(); g(); m }` answer what `mk()` does.  A local that stands anywhere
/// else in the block as well may have a second holder, and the block itself is answered.
fn answered_last(n: &Value) -> &Value {
    let Value::Block(b) = n.unspan() else {
        return n;
    };
    let Some(tail) = b.operators.last() else {
        return n;
    };
    let Value::Var(m) = tail.unspan() else {
        return answered_last(tail);
    };
    let mut named = b
        .operators
        .iter()
        .filter(|op| op.any_node(&mut |n| crate::ir_shape::names_var(n, *m)));
    match (named.next().map(Value::unspan), named.next(), named.next()) {
        (Some(Value::Set(v, made)), Some(_), None) if v == m => answered_last(made),
        _ => n,
    }
}

fn bound_last(n: &Value) -> &Value {
    match n.unspan() {
        Value::Insert(ops) => ops.last().map_or(n, bound_last),
        n => n,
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
#[derive(Default)]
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

#[expect(
    clippy::struct_excessive_bools,
    reason = "each says one thing of the walk, and none excludes another"
)]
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
    /// The releases placed so far; none are ahead of the scan, which places its own.
    temps: Option<&'a mut u32>,
    /// Does the call of this function release what this `&` parameter holds at each write to it?
    able: &'a dyn Fn(u32, usize) -> bool,
    /// Those calls that `v` is lent to, by their address, with the place of the parameter.
    found: Vec<(usize, u32, usize)>,
    /// `v` is the function's own `&` parameter: a build written to it goes out whole.
    through: bool,
    /// A write replaces a closure nothing vouches for.
    refused: bool,
    /// The walk is inside a loop of the body.
    looped: bool,
    /// The builds that share what they captured with the text after them ([`tied_builds`]), by
    /// the address of their write.
    ties: HashSet<usize>,
    /// `v` may hold one of those here: no later write may release it.
    tied: bool,
}

/// What [`follow`] found.
pub(super) struct Followed {
    /// [`Walk::found`].
    pub(super) found: Vec<(usize, u32, usize)>,
    /// `v` held a closure it alone names, or none, at every point and at every write.
    pub(super) sole: bool,
}

/// Follow `v`, which holds `now`, through a body ahead of the scan: nothing is placed.  `through`:
/// it is the function's own `&` parameter.
pub(super) fn follow(
    data: &Data,
    code: &mut Value,
    d_nr: u32,
    (v, now, through): (u16, Held, bool),
    able: &dyn Fn(u32, usize) -> bool,
) -> Followed {
    let mut walk = Walk {
        data,
        vars: &mut data.body(d_nr).variables().clone(),
        v,
        borrowers: &Borrowers::default(),
        ended: &HashMap::default(),
        lent: BTreeSet::new(),
        seen: BTreeSet::new(),
        now,
        low: now,
        high: now,
        write: true,
        temps: None,
        able,
        found: Vec::new(),
        through,
        refused: false,
        looped: false,
        ties: if through {
            tied_builds(data.body(d_nr).variables(), code, v)
        } else {
            HashSet::default()
        },
        tied: false,
    };
    walk.visit(code, None);
    Followed {
        sole: walk.low != Held::Unknown && !walk.refused,
        found: walk.found,
    }
}

/// The writes of `code` that give `v` a closure built there over a local the text still names after
/// it: `out = fn() { d.a }; out = fn() { d.a + 1 }`, or a later read of `d`.  Its record takes the
/// local's store with it, so a later write that released the record would end what is still read.
fn tied_builds(vars: &Function, code: &Value, v: u16) -> HashSet<usize> {
    let mut at = 0usize;
    let mut last: HashMap<u16, usize> = HashMap::default();
    let mut builds: Vec<(usize, usize, Vec<u16>)> = Vec::new();
    code.walk(&mut |n| {
        at += 1;
        if let Value::Var(x) | Value::Set(x, _) | Value::TupleGet(x, _) = n {
            last.insert(*x, at);
        }
        if let Value::Set(x, rhs) = n
            && *x == v
            && record_built(rhs).is_some()
        {
            let (mut size, mut over) = (0, Vec::new());
            rhs.walk(&mut |c| {
                size += 1;
                if let Value::Var(c) = c
                    && !vars.is_compiler_generated(*c)
                    && crate::data::is_dbref(vars.tp(*c).base())
                {
                    over.push(*c);
                }
            });
            builds.push((std::ptr::from_ref(n) as usize, at + size, over));
        }
    });
    builds.retain(|(_, end, over)| over.iter().any(|c| last[c] > *end));
    builds.into_iter().map(|(here, ..)| here).collect()
}

impl Walk<'_> {
    /// A call that is lent `v` at a `&` parameter it lets go of at each write: `v` alone names
    /// what it holds after the call too.
    fn replaced_by(&mut self, node: &mut Value) -> bool {
        let here = std::ptr::from_ref(node.unspan()) as usize;
        let stack = self.data.def_nr("OpCreateStack");
        let v = self.v;
        let lends = |a: &Value| match a.unspan() {
            Value::Call(op, of) if *op == stack => {
                matches!(of.first().map(Value::unspan), Some(Value::Var(x)) if *x == v)
            }
            Value::Var(x) => *x == v,
            _ => false,
        };
        let Value::Call(g, args) = node.unspan_mut() else {
            return false;
        };
        let g = *g;
        let Some(at) = args.iter().position(lends) else {
            return false;
        };
        if !(self.able)(g, at) {
            return false;
        }
        for (i, a) in args.iter_mut().enumerate() {
            if i != at {
                self.visit(a, None);
            }
        }
        if self.now == Held::Unknown || !self.lent.is_empty() || self.tied {
            self.hold(Held::Unknown);
            return true;
        }
        self.hold(Held::Sole);
        if self.write {
            self.found.push((here, g, at));
        }
        true
    }

    /// Is `list` a call of the closure `v` holds, by a name of the call's own?  It is lent for the
    /// call alone.
    fn only_calls(&self, list: &[Value]) -> bool {
        let Some((first, rest)) = list.split_first() else {
            return false;
        };
        let Value::Set(t, of) = first.unspan() else {
            return false;
        };
        self.through
            && matches!(of.unspan(), Value::Var(x) if *x == self.v)
            && self.vars.is_compiler_generated(*t)
            && !rest.iter().any(|o| {
                o.any_node(&mut |n| {
                    matches!(n, Value::Var(x) | Value::FnRefDnr(x) | Value::Set(x, _) if x == t)
                })
            })
    }

    /// Does `rhs` build a closure whose record goes out with it, and that holds no other closure?
    fn builds_apart(&self, rhs: &Value) -> bool {
        record_built(rhs).is_some()
            && !rhs.any_node(&mut |n| {
                matches!(n, Value::Var(x) | Value::FnRefDnr(x) | Value::CallRef(x, _)
                    if holds_a_closure(self.vars.tp(*x)))
            })
    }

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
        if self.replaced_by(node) {
            return;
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
                let unsure = self.now == Held::Unknown || !self.lent.is_empty() || self.tied;
                self.tied = self.ties.contains(&here);
                // The record of a build in a loop is the frame's to use again.
                let held = if self.through && !self.looped && self.builds_apart(rhs) {
                    Held::Sole
                } else {
                    self.answers(rhs)
                };
                self.hold(held);
                self.lent.clear();
                self.refused |= unsure;
                if displaced && self.write && self.temps.is_some() {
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
                let before = (self.now, self.lent.clone(), self.tied);
                self.visit(then, to);
                let after_then = std::mem::replace(&mut self.now, before.0);
                let mut lent_then = std::mem::replace(&mut self.lent, before.1);
                let tied_then = std::mem::replace(&mut self.tied, before.2);
                self.visit(other, to);
                // An arm that leaves does not reach what follows the branch.
                match (leaves(then, &[]), leaves(other, &[])) {
                    (true, _) => {}
                    (_, true) => {
                        (self.now, self.lent, self.tied) = (after_then, lent_then, tied_then);
                    }
                    _ => {
                        self.tied |= tied_then;
                        self.now = self.now.join(after_then);
                        self.lent.append(&mut lent_then);
                    }
                }
            }
            Value::Loop(body) => {
                let looped = std::mem::replace(&mut self.looped, true);
                self.passes(&mut body.operators);
                self.looped = looped;
            }
            Value::Block(body) if self.only_calls(&body.operators) => {
                self.list(&mut body.operators[1..], None);
            }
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
            Value::Call(..) | Value::CallRef(..) if released_here(rhs, self.vars, self.data) => {
                Held::Sole
            }
            // A closure lent to a parameter the call only replaces is not what it answers, and one
            // called for a plain argument is not handed over.
            Value::Call(g, args) => {
                let def = self.data.def(*g);
                let plain = |i: usize| {
                    self.through
                        && def.attributes().get(i).is_some_and(|a| {
                            !type_may_carry_fnref(&a.typedef, self.data, &mut HashSet::default())
                        })
                };
                let kept = |(i, a): (usize, &Value)| {
                    if plain(i) || (self.able)(*g, i) {
                        Value::Null
                    } else {
                        a.clone()
                    }
                };
                let call = Value::Call(*g, args.iter().enumerate().map(kept).collect());
                if released_here(&call, self.vars, self.data) {
                    Held::Sole
                } else {
                    Held::Unknown
                }
            }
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
        let nr = self.temps.as_mut().map_or(0, |t| {
            **t += 1;
            **t
        });
        let tp = match self.vars.tp(self.v).base() {
            Type::RefVar(inner) => inner.without_deps(),
            _ => self.vars.tp(self.v).clone(),
        };
        let tmp = self.vars.add_temp_var(&format!("__fdisp_s{nr}"), &tp);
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

/// Is a value of this type a closure, or a link to one?
fn holds_a_closure(t: &Type) -> bool {
    match t.base() {
        Type::Function(..) => true,
        Type::RefVar(inner) => holds_a_closure(inner),
        _ => false,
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
/// `halts` are the calls the asker reads as ending the program.
pub(crate) fn leaves(n: &Value, halts: &[u32]) -> bool {
    match n.unspan() {
        Value::Return(_) | Value::Break(_) | Value::Continue(_) => true,
        Value::Call(d, _) => halts.contains(d),
        Value::Block(b) => b.operators.iter().any(|o| leaves(o, halts)),
        Value::Insert(ops) => ops.iter().any(|o| leaves(o, halts)),
        Value::If(_, t, f) => leaves(t, halts) && leaves(f, halts),
        _ => false,
    }
}
