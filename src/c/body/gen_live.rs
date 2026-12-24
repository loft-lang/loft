// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! @I84, `@FR-R-GenFrame` — what a generator's `yield` must write to its frame.
//!
//! A frame field needs writing at a `yield` only where the local differs from the field and
//! something reads the field later.  Two facts of the body decide it, both found in one
//! backward walk:
//!
//! - a plain local (a number, a boolean, a character, a plain enum) is read after a resume
//!   only where it is LIVE after some `yield`: read on a path from there before it is set;
//! - a cursor or function parameter the body only steps, tests, calls and releases keeps the
//!   value the frame was made with, unless a `yield` can follow its release.
//!
//! The walk is the classic one over structured code: a set kills, a mention reads, an `if`
//! joins its arms, a loop runs to a fixed point, a jump takes the set of its target.  A node
//! it does not know reads every variable it names and sets none, which can only keep a save.
//! One order is the writer's and not the tree's: an operand that suspends is written ahead of
//! its call, so the operands before it are read after its `yield`.

use crate::data::{Data, Value};
use std::collections::HashSet;

/// The marker of "a `yield` is reachable from here", carried in the live set.
const YIELD: u16 = u16::MAX;

pub(super) struct GenLive {
    /// The locals read after some `yield` before they are set.
    pub(super) across: HashSet<u16>,
    /// The variables named anywhere but as a cursor stepped or tested, a function called, or a
    /// release no `yield` can follow.
    pub(super) loud: HashSet<u16>,
    /// A `yield` sits inside a node the walk cannot order: every local is saved.
    pub(super) every: bool,
}

struct Walk {
    next: u32,
    exhausted: u32,
    free_ref: u32,
    /// Per enclosing loop: the set after it, and the set at its head.
    loops: Vec<(HashSet<u16>, HashSet<u16>)>,
    out: GenLive,
}

pub(super) fn of(data: &Data, code: &Value) -> GenLive {
    let mut w = Walk {
        next: data.def_nr("OpCoroutineNext"),
        exhausted: data.def_nr("OpCoroutineExhausted"),
        free_ref: data.def_nr("OpFreeRef"),
        loops: Vec::new(),
        out: GenLive {
            across: HashSet::new(),
            loud: HashSet::new(),
            every: false,
        },
    };
    w.live(code, HashSet::new());
    w.out.across.remove(&YIELD);
    w.out
}

impl Walk {
    fn read(&mut self, x: u16, mut after: HashSet<u16>) -> HashSet<u16> {
        self.out.loud.insert(x);
        after.insert(x);
        after
    }

    /// Every variable `v` names, read: for a node whose order of work is not known here.
    fn all(&mut self, v: &Value, mut after: HashSet<u16>) -> HashSet<u16> {
        let mut named = Vec::new();
        v.walk(&mut |n| match n {
            Value::Var(y)
            | Value::Set(y, _)
            | Value::TupleGet(y, _)
            | Value::TuplePut(y, _, _)
            | Value::FnRefDnr(y)
            | Value::CallRef(y, _)
            | Value::Iter(y, _, _, _)
            | Value::FnRef(_, y, _) => named.push(*y),
            Value::Yield(_) => self.out.every = true,
            _ => {}
        });
        for y in named {
            self.out.loud.insert(y);
            after.insert(y);
        }
        after
    }

    /// Every variable `v` names, live: an operand the writer reads after the operand that
    /// follows it has run.
    fn named(v: &Value, after: &mut HashSet<u16>) {
        v.walk(&mut |n| match n {
            Value::Var(y)
            | Value::Set(y, _)
            | Value::TupleGet(y, _)
            | Value::TuplePut(y, _, _)
            | Value::FnRefDnr(y)
            | Value::CallRef(y, _)
            | Value::Iter(y, _, _, _)
            | Value::FnRef(_, y, _) => {
                after.insert(*y);
            }
            _ => {}
        });
    }

    fn suspends(v: &Value) -> bool {
        v.any_node(&mut |n| matches!(n, Value::Yield(_)))
    }

    fn list(&mut self, ops: &[Value], mut after: HashSet<u16>) -> HashSet<u16> {
        for o in ops.iter().rev() {
            after = self.live(o, after);
        }
        after
    }

    /// The variables live before `v`, given those live after it.
    fn live(&mut self, v: &Value, after: HashSet<u16>) -> HashSet<u16> {
        match v {
            Value::Span(b) => self.live(&b.1, after),
            Value::Null
            | Value::Line(_)
            | Value::Int(_)
            | Value::Enum(..)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Long(_)
            | Value::Single(_)
            | Value::Text(_) => after,
            Value::Var(x) => self.read(*x, after),
            Value::Set(x, e) => {
                self.out.loud.insert(*x);
                let mut before = after;
                before.remove(x);
                self.live(e, before)
            }
            Value::Block(b) => self.list(&b.operators, after),
            Value::Insert(ops) => self.list(ops, after),
            // A tuple's members are operands, as a call's are.
            Value::Tuple(ops) => {
                let mut l = after;
                for (i, a) in ops.iter().enumerate().rev() {
                    if i > 0 && Self::suspends(a) {
                        for earlier in &ops[..i] {
                            Self::named(earlier, &mut l);
                        }
                    }
                    l = self.live(a, l);
                }
                l
            }
            Value::Drop(e) => self.live(e, after),
            Value::If(test, then, other) => {
                let mut arms = self.live(then, after.clone());
                arms.extend(self.live(other, after));
                self.live(test, arms)
            }
            Value::Loop(b) => {
                self.loops.push((after, HashSet::new()));
                loop {
                    let head = self.loops.last().expect("the loop just pushed").1.clone();
                    let top = self.list(&b.operators, head.clone());
                    if top.is_subset(&head) {
                        break;
                    }
                    self.loops
                        .last_mut()
                        .expect("the loop just pushed")
                        .1
                        .extend(top);
                }
                self.loops.pop().expect("the loop just pushed").1
            }
            Value::Break(n) => self.target(*n).map_or(after, |t| t.0.clone()),
            Value::Continue(n) => self.target(*n).map_or(after, |t| t.1.clone()),
            // The body's end reads no plain local, and a parameter's release there is the
            // writer's own.
            Value::Return(e) => self.live(e, HashSet::new()),
            Value::Yield(e) => {
                self.out.across.extend(after.iter().copied());
                let mut l = after;
                l.insert(YIELD);
                self.live(e, l)
            }
            Value::Call(op, args) => {
                let quiet = *op == self.next || *op == self.exhausted || *op == self.free_ref;
                let mut l = after;
                // An operand that holds a `yield` is computed before the call reads the others
                // (`x = x + { yield i; 5 }` reads `x` after the resume), so those are walked
                // first, nearest the call, and the yielding operands after them.
                let order: Vec<usize> = (0..args.len())
                    .rev()
                    .filter(|&i| !holds_yield(&args[i]))
                    .chain((0..args.len()).rev().filter(|&i| holds_yield(&args[i])))
                    .collect();
                for i in order {
                    let a = &args[i];
                    if quiet
                        && i == 0
                        && let Value::Var(x) = a.unspan()
                    {
                        // A release a `yield` can follow leaves the frame's field stale.
                        if *op == self.free_ref && l.contains(&YIELD) {
                            self.out.loud.insert(*x);
                        }
                        l.insert(*x);
                    } else {
                        // An operand that suspends is written as statements ahead of the
                        // call, and the operands before it are read where the call is: after
                        // its `yield` (`x += { yield i; 5 }` reads `x` on the resume).
                        if i > 0 && Self::suspends(a) {
                            for earlier in &args[..i] {
                                Self::named(earlier, &mut l);
                            }
                        }
                        l = self.live(a, l);
                    }
                }
                l
            }
            Value::CallRef(x, args) => {
                let (yielding, plain): (Vec<Value>, Vec<Value>) =
                    args.iter().cloned().partition(holds_yield);
                let mut l = self.list(&plain, after);
                l.insert(*x);
                self.list(&yielding, l)
            }
            Value::TupleGet(x, _) | Value::FnRefDnr(x) | Value::FnRef(_, x, _) => {
                self.read(*x, after)
            }
            Value::TuplePut(x, _, e) => {
                let l = self.read(*x, after);
                self.live(e, l)
            }
            _ => self.all(v, after),
        }
    }

    fn target(&self, n: u16) -> Option<&(HashSet<u16>, HashSet<u16>)> {
        self.loops
            .len()
            .checked_sub(1 + n as usize)
            .and_then(|i| self.loops.get(i))
    }
}

/// Does `v` hold a `yield` anywhere: an operand the C writer computes before the call that
/// takes it reads its other operands.
fn holds_yield(v: &Value) -> bool {
    let mut found = false;
    v.walk(&mut |n| {
        if matches!(n, Value::Yield(_)) {
            found = true;
        }
    });
    found
}
