// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapOwn`, `@FR-H-FreeTwice` — a closure of the frame that a call's closure replaces on
//! some paths: `f = fn() { r.a }; if c { f = made(2); }`, with `r` read, or given a new value,
//! after it.
//!
//! The record the frame built stays the frame's until its end where `f` was given another closure:
//! it holds `r`, which the frame may still read.  Where `f` still holds it, `f` releases it, or
//! takes it out of the function.  So on those paths the record local lets go of it, and the text
//! says where: at the end of each arm that leaves `f` as it was, and before an exit that is reached
//! with `f` unchanged.
//!
//! Taken only where the text decides every path: one build, a loop that gives `f` a value holds all
//! of `f`, and no assignment of it stands inside another expression.  Any other body keeps the lowering it had.  `LOFT_NO_REPLACED_BUILD_LET_GO=1` takes none.

use super::closure_keep::{closure_build, closure_keep_set, only_calls_argument, record_built};
use super::displaced_closure::answers_own_closure;
use super::mixed_names::{names_a_closure, releases_its_closure};
use crate::data::{Block, Data, Type, Value, v_set};
use crate::variables::Function;

/// What the text says `f` holds at a point.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Holds {
    /// Not the closure, or one the record local let go of: whatever `f` holds is `f`'s.
    Not,
    /// The closure the frame built.
    It,
    /// The path ended.
    Ended,
}

/// Let each such record go to its name on the paths that leave the name as it was.
pub(super) fn let_go_where_kept(code: &mut Value, vars: &Function, data: &Data) {
    if !(0..vars.count()).any(|v| super::capture_builds::is_record_local(vars, v))
        || crate::env_once!(crate::keys::env_set("LOFT_NO_REPLACED_BUILD_LET_GO"))
    {
        return;
    }
    let taken: Vec<(u16, u16)> = (0..vars.count())
        .filter(|&f| names_a_closure(vars, f) && releases_its_closure(vars, f))
        .filter_map(|f| replaced(f, code, vars, data).map(|record| (f, record)))
        .collect();
    if taken.is_empty() {
        return;
    }
    let keep = closure_keep_set(data, vars, code);
    if keep.one_name {
        return;
    }
    for (f, record) in taken {
        if keep.record_moved(record) {
            continue;
        }
        let mut place = Place {
            f,
            record,
            data,
            inside: None,
            known: true,
        };
        let mut out = code.clone();
        if let Value::Block(b) = out.unspan_mut() {
            place.body(b);
        }
        if place.known {
            *code = out;
        }
    }
}

/// Is `r = value` a record local that lets go of its record, rather than one given another?
pub(super) fn lets_go(r: u16, value: &Value, vars: &Function, data: &Data) -> bool {
    matches!(value.unspan(), Value::Call(d, args)
        if args.is_empty() && data.def(*d).name() == "OpNullRefSentinel")
        && super::capture_builds::is_record_local(vars, r)
}

/// The record local of the one closure the frame builds for `f`, where `f` is given a call's
/// closure as well and no other use of `f` gives its closure a second name.
fn replaced(f: u16, code: &Value, vars: &Function, data: &Data) -> Option<u16> {
    let (mut built, mut answered) = (Vec::new(), false);
    let (mut reads, mut known) = (0usize, 0usize);
    let mut fine = true;
    let is_f = |n: &Value| matches!(n.unspan(), Value::Var(x) if *x == f);
    code.walk(&mut |n| match n {
        Value::Var(x) if *x == f => reads += 1,
        Value::FnRef(_, x, _) | Value::FnRefDnr(x) if *x == f => fine = false,
        // A loop that gives `f` a value holds all of it: `f` is a name of one pass.
        Value::Loop(b) => {
            let sets = |n: &Value| n.any_node(&mut |m| matches!(m, Value::Set(x, _) if *x == f));
            if b.operators.iter().any(sets) {
                fine &= !named_beside(code, n, f);
            }
        }
        Value::Set(x, rhs) if *x == f => {
            if let Some((_, build)) = closure_build(n) {
                match record_built(build, data) {
                    Some(record) => built.push(record),
                    None => fine = false,
                }
            } else if answers_own_closure(rhs, vars, data) {
                answered = true;
            } else {
                fine &= matches!(rhs.unspan(), Value::Null);
            }
        }
        Value::Return(v) if is_f(v) => known += 1,
        Value::CallRef(x, args) if *x == f => {
            // A closure's own record is handed to its body beside the arguments.
            known += args
                .iter()
                .filter(|a| {
                    matches!(a.unspan(), Value::Call(d, of)
                    if data.def(*d).name() == "OpFnRefClosure" && of.first().is_some_and(is_f))
                })
                .count();
        }
        Value::Call(d, args) => {
            known += args
                .iter()
                .enumerate()
                .filter(|(i, a)| is_f(a) && only_calls_argument(data, *d, *i))
                .count();
        }
        _ => {}
    });
    if let Value::Block(b) = code.unspan()
        && b.operators.last().is_some_and(is_f)
    {
        known += 1;
    }
    match built[..] {
        [record] if fine && answered && reads == known => Some(record),
        _ => None,
    }
}

/// Is `f` named anywhere in `code` outside the loop `whole`?
fn named_beside(code: &Value, whole: &Value, f: u16) -> bool {
    let names = |n: &Value| {
        let mut count = 0usize;
        n.walk(&mut |m| match m {
            Value::Var(x) | Value::Set(x, _) | Value::CallRef(x, _) if *x == f => count += 1,
            _ => {}
        });
        count
    };
    names(code) != names(whole)
}

struct Place<'a> {
    f: u16,
    record: u16,
    data: &'a Data,
    /// How many loops around this point, counted from the one whose pass `f` lives in.
    inside: Option<u16>,
    /// Did the text decide every path so far?
    known: bool,
}

impl Place<'_> {
    fn let_go(&self) -> Value {
        let nothing = Value::Call(self.data.def_nr("OpNullRefSentinel"), Vec::new());
        v_set(self.record, nothing)
    }

    fn sets(&self, n: &Value) -> bool {
        n.any_node(&mut |m| matches!(m, Value::Set(x, _) if *x == self.f))
    }

    fn exits(n: &Value) -> bool {
        n.any_node(&mut |m| matches!(m, Value::Return(_) | Value::Break(_) | Value::Continue(_)))
    }

    /// The function's body: what it ends in is an exit as a `return` is.
    fn body(&mut self, b: &mut Block) {
        if self.list(&mut b.operators, Holds::Not) == Holds::It {
            self.end_list(&mut b.operators, matches!(b.result.base(), Type::Void));
        }
    }

    /// The record local lets go at the end of `ops`: ahead of the value the list ends in.
    fn end_list(&mut self, ops: &mut Vec<Value>, void: bool) {
        if void {
            ops.push(self.let_go());
        } else if ops.last().is_some_and(|last| !self.sets(last)) {
            ops.insert(ops.len() - 1, self.let_go());
        } else {
            self.known = false;
        }
    }

    /// Does jump `n` end the life of `f`?  A `break` or `continue` of a loop inside its pass does not.
    fn leaves(&self, n: &Value) -> bool {
        match n.unspan() {
            Value::Return(_) => true,
            Value::Break(k) | Value::Continue(k) => self.inside.is_some_and(|loops| *k >= loops),
            _ => false,
        }
    }

    fn list(&mut self, ops: &mut Vec<Value>, mut now: Holds) -> Holds {
        let mut at = 0;
        while at < ops.len() && self.known && now != Holds::Ended {
            let before = now;
            now = self.step(&mut ops[at], before);
            if now == Holds::Ended && before == Holds::It && self.leaves(&ops[at]) {
                ops.insert(at, self.let_go());
                at += 1;
            }
            at += 1;
        }
        now
    }

    fn step(&mut self, n: &mut Value, now: Holds) -> Holds {
        match n.unspan_mut() {
            Value::Set(x, rhs) if *x == self.f => {
                let build =
                    matches!(rhs.unspan(), Value::Block(b) if b.name == "fn_ref_with_closure");
                if build { Holds::It } else { Holds::Not }
            }
            Value::Return(v) => {
                self.known &= !self.sets(v);
                Holds::Ended
            }
            Value::Break(_) | Value::Continue(_) => Holds::Ended,
            Value::Block(b) => self.list(&mut b.operators, now),
            Value::Insert(ops) => self.list(ops, now),
            Value::If(test, yes, no) => {
                self.known &= !self.sets(test) && !Self::exits(test);
                let (a, b) = (self.step(yes, now), self.step(no, now));
                match (a, b) {
                    (Holds::Ended, other) | (other, Holds::Ended) => other,
                    (a, b) if a == b => a,
                    (a, b) => {
                        for (arm, held) in [(yes, a), (no, b)] {
                            if held == Holds::It {
                                self.end_with_let_go(arm);
                            }
                        }
                        Holds::Not
                    }
                }
            }
            // A loop that gives `f` a value holds all of it (`replaced`), so each pass starts and
            // ends without the closure; any other leaves `f` as it is.
            Value::Loop(b) => {
                let own = b.operators.iter().any(|op| self.sets(op));
                let around = self.inside;
                self.inside = if own { Some(0) } else { around.map(|k| k + 1) };
                if self.list(&mut b.operators, now) == Holds::It && own {
                    self.end_list(&mut b.operators, true);
                }
                self.inside = around;
                now
            }
            Value::Set(_, rhs) => self.step(rhs, now),
            // An exit in the middle of anything else is not placed here.
            other => {
                self.known &= !self.sets(other) && (now != Holds::It || !Self::exits(other));
                now
            }
        }
    }

    /// The arm `n` of a statement leaves `f` as it was: the record local lets go at its end.
    fn end_with_let_go(&mut self, n: &mut Value) {
        match n.unspan_mut() {
            Value::Block(b) => {
                let void = matches!(b.result.base(), Type::Void);
                self.end_list(&mut b.operators, void);
            }
            Value::Insert(ops) => ops.push(self.let_go()),
            other if matches!(other, Value::Null) => *other = self.let_go(),
            // An `else if` that gives `f` nothing: its record local may let go ahead of it.
            other if matches!(other, Value::If(..)) && !self.sets(other) => {
                let held = std::mem::replace(other, Value::Null);
                *other = Value::Insert(vec![self.let_go(), held]);
            }
            _ => self.known = false,
        }
    }
}
