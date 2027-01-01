// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-O-Owner`, `@FR-H-DropOnce` (loft#2982) — a vector whose elements run a drop hook, bound to
//! a branch of fresh values, is bound in the arms: `q = if c { f(1) } else { g(1) }` is written
//! `q = null; if c { q = f(1) } else { q = g(1) }`, the spelling the parser gives a branch with a
//! local as an arm.
//!
//! Each arm fills a producer of its own: the buffer it hands its call, or its literal's backing.
//! Bound as one value, `q` answers for all of them at once, and a release that asks `q` ran the
//! hooks once per producer, or never where the producers outlive `q`.  Bound in the arm, each
//! bind names the one it filled, and every release already asks the producers.
//!
//! A call through a function value is handed no buffer, so its bind gets a producer here
//! (loft#2984): `q = a(1)` is written `q = { __ref_p2_N = a(1); __ref_p2_N }`, the shape the parser
//! gives such a bind of a local that borrows elsewhere.  So does a generator's step (loft#3705).  Bound bare, `q` owned the store and its
//! elements' hooks were run by nobody.

//!
//! `@FR-H-Move` (loft#3097) — an append of such a branch, `k += r ?? []`, is written in the arms too: the arm
//! that names a local moves it, and on every other path the local keeps its elements.  Appended
//! as one value, nothing said that `r` had moved, and both `k` and `r` ran the hooks.

use super::backings::{call_buffer_of, literal_backing_of};
use crate::data::{Block, Data, Deps, Type, Value};
use crate::fxhash::FxHashSet as HashSet;
use crate::variables::Function;

/// Bind each droppable vector's branch in its arms, in the bodies `fresh` names.
pub(super) fn bind_in_arms(data: &mut Data, fresh: &[u32]) {
    if !crate::keys::binds_in_arms() {
        return;
    }
    for &d in fresh {
        let vars = &data.body(d).variables;
        let asked: Vec<bool> = (0..vars.count())
            .map(|v| {
                matches!(vars.tp(v).base(), Type::Vector(_, _))
                    && !vars.is_argument(v)
                    && (!vars.is_compiler_generated(v) || vars.holds_answer(v))
                    // A closure's record takes the store over: its release is `@FR-L-CapOwn`'s.
                    && !vars.is_captured(v)
                    && data.type_owns_droppable_anywhere(vars.tp(v))
            })
            .collect();
        // A literal of droppables an arm appends has no local but its own temporary.
        if !asked.contains(&true)
            && !(0..vars.count()).any(|v| {
                matches!(vars.tp(v).base(), Type::Vector(_, _))
                    && data.type_owns_droppable_anywhere(vars.tp(v))
            })
        {
            continue;
        }
        let mut code = std::mem::replace(&mut data.bodies[d as usize].code, Value::Null);
        let mut owned_by_parser = HashSet::default();
        if owned_lists() {
            code.walk(&mut |n| {
                if let Value::Set(q, value) = n
                    && super::backings::value_call_owner(value).is_some()
                {
                    owned_by_parser.insert(*q);
                }
            });
        }
        let mut arms = Arms {
            vars: data.bodies[d as usize].variables.clone(),
            data,
            append: data.def_nr("OpAppendVector"),
            replace: data.def_nr("OpReplaceVector"),
            copy: data.def_nr("OpCopyRecord"),
            asked,
            owned_by_parser,
            named: HashSet::default(),
            minted: Vec::new(),
        };
        arms.walk(&mut code);
        if let Value::Block(bl) = code.unspan_mut() {
            for &w in arms.minted.iter().rev() {
                bl.operators.insert(0, Value::Set(w, Box::new(Value::Null)));
            }
        }
        let vars = arms.vars;
        data.bodies[d as usize].variables = vars;
        data.bodies[d as usize].code = code;
    }
}

/// One value bound to a local in the arms that make it: the statement, the producers it fills and
/// the ones made here for calls through a function value.
pub(super) struct Bound {
    pub(super) stmt: Value,
    pub(super) producers: Vec<u16>,
    pub(super) minted: Vec<u16>,
}

/// `value` bound to `q` where it is made; `None` where an arm hands on what is not fresh.
pub(super) fn bind_value(value: &Value, q: u16, vars: &mut Function, data: &Data) -> Option<Bound> {
    let mut stmt = value.clone();
    let mut sink = Sink {
        q,
        vars,
        data,
        producers: Vec::new(),
        minted: Vec::new(),
        calls: false,
    };
    sink.arm(&mut stmt).then_some(())?;
    let (producers, minted) = (sink.producers, sink.minted);
    Some(Bound {
        stmt,
        producers,
        minted,
    })
}

/// `q`'s type names the producers its binds fill, not the holder a `??` had.
pub(super) fn views(vars: &mut Function, q: u16, producers: Vec<u16>) {
    let mut deps = vars.tp(q).depend();
    let kept = |d: &u16| !vars.is_compiler_generated(*d) || is_producer(vars, *d);
    deps.retain(kept);
    for b in producers {
        if !deps.contains(&b) {
            deps.push(b);
        }
    }
    let tp = vars.tp(q).with_deps(&Deps::frame(deps));
    vars.set_type(q, tp);
}

struct Arms<'a> {
    vars: Function,
    data: &'a Data,
    append: u32,
    replace: u32,
    copy: u32,
    /// The locals a branch is asked of.
    asked: Vec<bool>,
    /// The locals bound to a call the parser gave an owner, typed by their other binds alone.
    owned_by_parser: HashSet<u16>,
    /// The locals an earlier statement names: a bind of any other declares it.
    named: HashSet<u16>,
    /// The producers made for calls through a function value, declared at the body's head.
    minted: Vec<u16>,
}

impl Arms<'_> {
    fn walk(&mut self, n: &mut Value) {
        let n = n.unspan_mut();
        if let Value::Set(q, value) = n
            && self.asks(*q)
            && let Some((branch, producers)) = self.in_arms(*q, value)
        {
            let q = *q;
            let declares = !self.named.contains(&q);
            views(&mut self.vars, q, producers);
            let mut ops = vec![branch];
            if declares {
                ops.insert(0, Value::Set(q, Box::new(Value::Null)));
            }
            *n = Value::Insert(ops);
        }
        if let Value::Set(q, value) = n
            && self.asks(*q)
            && makes_own_list(self.data, value)
        {
            let w = owned_value_call(&mut self.vars, *q, value);
            self.minted.push(w);
            views(&mut self.vars, *q, vec![w]);
        } else if let Value::Set(q, value) = n
            && self.asks(*q)
            && self.owned_by_parser.contains(q)
            && let Some(w) = super::backings::value_call_owner(value)
        {
            views(&mut self.vars, *q, vec![w]);
        }
        if let Value::Call(d, args) = n
            && (*d == self.append || *d == self.replace)
            && let [dst, value, elem] = args.as_slice()
            // A nullable member is replaced whole: an arm that is a bare null has no write.
            && (*d == self.append || !has_null_arm(value))
            && is_place(dst)
            && !matches!(value.unspan(), Value::Var(_))
            && (self.hands_on(value) || self.makes_in_an_arm(value))
        {
            *n = in_arms_of(value, &|n| {
                Value::Call(*d, vec![dst.clone(), n.clone(), elem.clone()])
            });
        }
        // A vector held in an element or a member is written by a copy of the same shape.
        if let Value::Call(d, args) = n
            && *d == self.copy
            && let [value, dst, tp] = args.as_slice()
            && is_place(dst)
            && self.makes_in_an_arm(value)
            && !has_null_arm(value)
        {
            *n = in_arms_of(value, &|n| {
                Value::Call(self.copy, vec![n.clone(), dst.clone(), tp.clone()])
            });
        }
        if let Value::Var(v) | Value::Set(v, _) = n {
            self.named.insert(*v);
        }
        n.for_each_child_mut(&mut |c| self.walk(c));
    }

    /// A producer minted here is past the end of `asked`, and is never asked itself.
    fn asks(&self, q: u16) -> bool {
        self.asked.get(q as usize).is_some_and(|a| *a)
    }

    /// Does an arm of `n` answer a droppable vector this function owns by name?
    fn hands_on(&self, n: &Value) -> bool {
        match n.unspan() {
            Value::Var(v) => self.asks(*v),
            Value::If(_, t, f) => self.hands_on(t) || self.hands_on(f),
            Value::Block(bl) => {
                !is_literal_block(bl) && bl.operators.last().is_some_and(|l| self.hands_on(l))
            }
            Value::Insert(ops) => ops.last().is_some_and(|l| self.hands_on(l)),
            _ => false,
        }
    }

    /// Is `n` a branch with an arm that is a literal of droppables?  Appended there, the literal's
    /// backing is the append's own and hands its elements on; appended as one value, the backing
    /// ran the hooks the destination runs too (loft#3133).
    fn makes_in_an_arm(&self, n: &Value) -> bool {
        super::witness::is_value_branch(n) && self.has_literal_arm(n)
    }

    fn has_literal_arm(&self, n: &Value) -> bool {
        match n.unspan() {
            Value::If(_, t, f) => self.has_literal_arm(t) || self.has_literal_arm(f),
            Value::Block(bl) if is_literal_block(bl) => {
                self.data.type_owns_droppable_anywhere(&bl.result)
            }
            Value::Block(bl) => bl.operators.last().is_some_and(|l| self.has_literal_arm(l)),
            Value::Insert(ops) => ops.last().is_some_and(|l| self.has_literal_arm(l)),
            _ => false,
        }
    }

    /// `value` with each arm binding `q` itself, and the producers the arms fill; `None` where
    /// it is no branch, one literal's backing is all it fills, or an arm hands on what is not
    /// fresh.  Two literals fill a backing each, and both hand their elements on where `q` moves.
    fn in_arms(&mut self, q: u16, value: &Value) -> Option<(Value, Vec<u16>)> {
        // A branch the parser wrote out binds its literal as one value: beside a call's owner the
        // literal's backing is a producer too, so it is bound where it is made.
        let literal = self.owned_by_parser.contains(&q)
            && matches!(value.unspan(), Value::Block(bl) if is_literal_block(bl));
        if !literal && !super::witness::is_value_branch(value) {
            return None;
        }
        let mut out = value.clone();
        let mut sink = Sink {
            q,
            vars: &mut self.vars,
            data: self.data,
            producers: Vec::new(),
            minted: Vec::new(),
            calls: false,
        };
        if !sink.arm(&mut out) || !literal && !sink.calls && sink.producers.len() < 2 {
            return None;
        }
        let (producers, minted) = (sink.producers, sink.minted);
        self.minted.extend(minted);
        Some((out, producers))
    }
}

/// A local, or a field of one: a place that reads the same in every arm.
fn is_place(n: &Value) -> bool {
    match n.unspan() {
        Value::Var(_) | Value::Int(_) => true,
        Value::Call(_, args) => !args.is_empty() && args.iter().all(is_place),
        _ => false,
    }
}

/// A block whose value is appended whole: a literal or a comprehension, whose backing the append
/// itself names.
fn is_literal_block(bl: &Block) -> bool {
    matches!(bl.name, "Vector" | "Vector comprehension")
}

/// Is an arm of `n` the literal `null`?
fn has_null_arm(n: &Value) -> bool {
    match n.unspan() {
        Value::Null => true,
        Value::If(_, t, f) => has_null_arm(t) || has_null_arm(f),
        Value::Block(bl) => bl.operators.last().is_some_and(has_null_arm),
        Value::Insert(ops) => ops.last().is_some_and(has_null_arm),
        _ => false,
    }
}

/// The write of `n` (`dst += n`) made where each arm of `n` makes its value.
fn in_arms_of(n: &Value, write: &dyn Fn(&Value) -> Value) -> Value {
    let arm = |n: &Value| in_arms_of(n, write);
    let last_in = |ops: &[Value]| {
        let mut ops = ops.to_vec();
        if let Some(last) = ops.last_mut() {
            *last = arm(last);
        }
        ops
    };
    match n.unspan() {
        Value::Null => Value::Insert(Vec::new()),
        u @ (Value::Break(..) | Value::Continue(_) | Value::Return(_)) => u.clone(),
        Value::If(c, t, f) => {
            let (mut t, mut f) = (arm(t), arm(f));
            in_block(&mut t);
            in_block(&mut f);
            Value::If(c.clone(), Box::new(t), Box::new(f))
        }
        u @ Value::Block(bl) if matches!(bl.result.base(), Type::Never) => u.clone(),
        Value::Block(bl) if !is_literal_block(bl) && !bl.operators.is_empty() => {
            let mut out = bl.clone();
            out.operators = last_in(&bl.operators);
            out.result = Type::Void;
            Value::Block(out)
        }
        Value::Insert(ops) if !ops.is_empty() => Value::Insert(last_in(ops)),
        _ => write(n),
    }
}

/// Is `b` a store a vector's elements are made in: a call's buffer or a literal's backing?
fn is_producer(vars: &Function, b: u16) -> bool {
    let n = vars.label(b);
    n.starts_with("__ref_") || n.starts_with("__vdb_")
}

struct Sink<'a> {
    q: u16,
    vars: &'a mut Function,
    data: &'a Data,
    producers: Vec<u16>,
    minted: Vec<u16>,
    calls: bool,
}

impl Sink<'_> {
    /// Write `n`, the value of an arm, as the statement that binds it.
    fn arm(&mut self, n: &mut Value) -> bool {
        let n = n.unspan_mut();
        let value_call = makes_own_list(self.data, n);
        match n {
            // What a `??` already bound, or `q` itself: the arm keeps it.
            Value::Var(v) if *v == self.q => *n = Value::Insert(Vec::new()),
            Value::Null => *n = Value::Set(self.q, Box::new(Value::Null)),
            Value::Call(..) if !value_call => {
                let Some(b) = call_buffer_of(n, self.vars) else {
                    return false;
                };
                self.calls = true;
                self.binds(b);
                let call = std::mem::replace(n, Value::Null);
                *n = Value::Set(self.q, Box::new(call));
            }
            _ if value_call => {
                let w = owned_value_call(self.vars, self.q, n);
                self.calls = true;
                self.minted.push(w);
                self.binds(w);
                let call = std::mem::replace(n, Value::Null);
                *n = Value::Set(self.q, Box::new(call));
            }
            Value::If(_, t, f) => {
                if !self.arm(t) || !self.arm(f) {
                    return false;
                }
                in_block(t);
                in_block(f);
            }
            Value::Block(bl) if matches!(bl.result.base(), Type::Never) => {}
            // An arm's list the parser gave an owner (`{ __ref_p2_N = g(1); __ref_p2_N }`): that owner
            // is the producer (loft#3554).
            Value::Block(bl) if let Some(w) = self.owned_arm(bl) => {
                self.calls = true;
                self.binds(w);
                bl.name = "owned_fresh_bind";
                let own = std::mem::replace(n, Value::Null);
                *n = Value::Set(self.q, Box::new(own));
            }
            Value::Block(bl) => {
                if bl.name == "ncc" && !self.holds(bl) {
                    return false;
                }
                if !self.tail(&mut bl.operators) {
                    return false;
                }
                bl.result = Type::Void;
            }
            Value::Insert(ops) => return self.tail(ops),
            Value::Break(..) | Value::Continue(_) | Value::Return(_) => {}
            _ => return false,
        }
        true
    }

    /// The owner `bl` holds a list in that no buffer named ([`Data::answers_unnamed_list`]).
    fn owned_arm(&self, bl: &Block) -> Option<u16> {
        match &bl.operators[..] {
            [first, last] if bl.name == crate::parser::Parser::JOIN_ARM_OWNER => {
                match (first.unspan(), last.unspan()) {
                    (Value::Set(w, call), Value::Var(t))
                        if w == t && makes_own_list(self.data, call) =>
                    {
                        Some(*w)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The last of `ops` is the arm's value.
    fn tail(&mut self, ops: &mut [Value]) -> bool {
        let Some((last, before)) = ops.split_last_mut() else {
            return false;
        };
        // A literal is built in a temporary that views its backing: `q` views the backing too.
        if let Value::Var(t) = last.unspan()
            && *t != self.q
        {
            let t = *t;
            let bound = before.iter().rev().find_map(|op| match op.unspan() {
                Value::Set(x, rhs) if *x == t => Some(rhs.as_ref()),
                _ => None,
            });
            let Some((rhs, b)) = bound.and_then(|rhs| {
                literal_backing_of(rhs, self.vars, self.data).map(|b| (rhs.clone(), b))
            }) else {
                return false;
            };
            self.binds(b);
            *last = Value::Set(self.q, Box::new(rhs));
            return true;
        }
        self.arm(last)
    }

    /// A `??` holds its subject in a temporary of its own: `q` is that holder, unless the
    /// chain reads the `q` it is about to replace.
    fn holds(&mut self, bl: &mut Block) -> bool {
        let Some(Value::Set(t, _)) = bl.operators.first().map(Value::unspan) else {
            return false;
        };
        let t = *t;
        let reads_q = bl.operators.iter().any(|op| names(op, self.q));
        if reads_q || !self.vars.is_compiler_generated(t) {
            return false;
        }
        for op in &mut bl.operators {
            rename(op, t, self.q);
        }
        // The subject's call fills a producer as an arm's does (loft#3133): uncounted, a literal
        // default was the only one, and the branch was left bound as one value.
        if let Some(Value::Set(_, subject)) = bl.operators.first_mut().map(Value::unspan_mut) {
            if makes_own_list(self.data, subject) {
                let w = owned_value_call(self.vars, self.q, subject);
                self.minted.push(w);
                self.calls = true;
                self.binds(w);
            } else if matches!(subject.unspan(), Value::Call(..))
                && let Some(b) = call_buffer_of(subject, self.vars)
            {
                self.calls = true;
                self.binds(b);
            }
        }
        true
    }

    fn binds(&mut self, producer: u16) {
        if !self.producers.contains(&producer) {
            self.producers.push(producer);
        }
    }
}

/// [`Data::answers_own_list`] for the value of a local that holds a list: a generator's step hands
/// one over too (`@FR-G-Own`), in a store that no buffer names.
fn makes_own_list(data: &Data, n: &Value) -> bool {
    data.answers_own_list(n)
        || matches!(n.unspan(), Value::Call(d, _) if *d == data.def_nr("OpCoroutineNext"))
            && !step_list_hook_off()
}

/// `LOFT_NO_STEP_LIST_HOOK=1`: a list a generator hands over is bound bare, and its items' hooks
/// are run by nobody.
pub(super) fn step_list_hook_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_STEP_LIST_HOOK").is_some())
}

/// `LOFT_NO_OWNED_LIST=1` ([`Data::answers_unnamed_list`]) switches the element's half off too.
pub(super) fn owned_lists() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_OWNED_LIST").is_some())
}

/// Give the vector a function value answers a producer of its own, the bind's value after it;
/// answers that producer.
fn owned_value_call(vars: &mut Function, q: u16, value: &mut Value) -> u16 {
    let tp = vars.tp(q).base().without_deps();
    owned_list(vars, &tp, value)
}

/// [`owned_value_call`] for a list of type `tp` that no local names.
pub(super) fn owned_list(vars: &mut Function, tp: &Type, value: &mut Value) -> u16 {
    let w = vars.value_call_buffer(tp);
    let call = std::mem::replace(value, Value::Null);
    *value = Value::Block(Box::new(Block {
        name: "owned_fresh_bind",
        operators: vec![Value::Set(w, Box::new(call)), Value::Var(w)],
        result: tp.with_deps(&Deps::frame1(w)),
        scope: 0,
        var_size: 0,
    }));
    w
}

/// An arm that binds runs in a scope of its own: what the bind displaces is released there, on
/// that path alone.
fn in_block(arm: &mut Value) {
    if matches!(arm.unspan(), Value::Block(_) | Value::If(..)) {
        return;
    }
    let inner = std::mem::replace(arm, Value::Null);
    *arm = Value::Block(Box::new(Block {
        name: "sunk arm",
        operators: vec![inner],
        result: Type::Void,
        scope: 0,
        var_size: 0,
    }));
}

fn names(n: &Value, x: u16) -> bool {
    let mut hit = false;
    n.walk(&mut |c| hit |= matches!(c, Value::Var(v) | Value::Set(v, _) if *v == x));
    hit
}

fn rename(n: &mut Value, from: u16, to: u16) {
    let n = n.unspan_mut();
    if let Value::Var(v) | Value::Set(v, _) = n
        && *v == from
    {
        *v = to;
    }
    n.for_each_child_mut(&mut |c| rename(c, from, to));
}
