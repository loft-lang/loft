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
//! Runs on the scan's own output, so a release the scan placed is seen as what it is: it reads
//! the local, and this pass leaves that assignment alone.

use super::closure_keep::value_may_carry_fnref;
use crate::data::{Data, DefType, Type, Value, v_set};
use crate::variables::Function;

/// What a fn local holds at a point of the body.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Held {
    /// Something this pass cannot vouch for: another name may hold it, or none was given yet.
    Unknown,
    /// No closure at all: null, or a function that captured nothing.
    Nothing,
    /// A closure a call answered, which this local alone names.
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
    let mut code = std::mem::replace(&mut data.definitions[d_nr as usize].code, Value::Null);
    let mut vars = data.def(d_nr).variables().clone();
    let mut temps = 0;
    for v in locals {
        let mut walk = Walk {
            data,
            vars: &mut vars,
            v,
            now: Held::Unknown,
            low: Held::Unknown,
            high: Held::Unknown,
            write: true,
            temps: &mut temps,
        };
        walk.visit(&mut code);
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
    let def = data.def(*f);
    matches!(def.def_type, DefType::Function)
        && !def.is_operator()
        && matches!(def.returned().base(), Type::Function(..))
        && !args.iter().enumerate().any(|(i, a)| {
            !takes_closure(data, *f, i) && value_may_carry_fnref(a, vars, data)
        })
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

struct Walk<'a> {
    data: &'a Data,
    vars: &'a mut Function,
    v: u16,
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

    fn visit(&mut self, node: &mut Value) {
        match node.unspan_mut() {
            Value::Var(x) | Value::FnRefDnr(x) if *x == self.v => self.hold(Held::Unknown),
            Value::Set(x, rhs) if *x == self.v => {
                self.visit(rhs);
                let displaced = self.now;
                let held = self.answers(rhs);
                self.hold(held);
                if displaced == Held::Sole && self.write {
                    let stmt = std::mem::replace(node, Value::Null);
                    *node = self.released(stmt);
                }
            }
            Value::If(test, then, other) => {
                self.visit(test);
                let before = self.now;
                self.visit(then);
                let after_then = self.now;
                self.now = before;
                self.visit(other);
                // An arm that leaves does not reach what follows the branch.
                self.now = match (leaves(then), leaves(other)) {
                    (true, _) => self.now,
                    (_, true) => after_then,
                    _ => self.now.join(after_then),
                };
            }
            Value::Loop(body) => {
                let (low, high, write) = (self.low, self.high, self.write);
                (self.low, self.high) = (self.now, self.now);
                self.write = false;
                for op in &mut body.operators {
                    self.visit(op);
                }
                // A pass begins, and the loop ends, with what any point of a pass may leave:
                // a `break` and a `continue` are such points.
                let any = if self.low == Held::Unknown {
                    Held::Unknown
                } else {
                    self.high
                };
                self.write = write;
                if write {
                    self.now = any;
                    for op in &mut body.operators {
                        self.visit(op);
                    }
                }
                self.now = any;
                self.low = self.low.min(low).min(any);
                self.high = self.high.max(high).max(any);
            }
            // Bodies that run apart from the text around them.
            Value::Iter(..) | Value::Parallel(..) => {
                if node.any_node(&mut |n| {
                    matches!(n, Value::Set(x, _) | Value::Var(x) | Value::FnRefDnr(x) if *x == self.v)
                }) {
                    self.hold(Held::Unknown);
                }
            }
            other => other.for_each_child_mut(&mut |c| self.visit(c)),
        }
    }

    /// What the local holds once it is given `rhs`.
    fn answers(&self, rhs: &Value) -> Held {
        match rhs.unspan() {
            Value::Null => Held::Nothing,
            Value::FnRef(_, u16::MAX, _) => Held::Nothing,
            Value::Call(..) if answers_own_closure(rhs, self.vars, self.data) => Held::Sole,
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
