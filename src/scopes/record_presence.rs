// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapOwn` — a release that asks whether a closure record was built is decided here, where
//! the text says it was or was not.
//!
//! The frame keeps the release of a captured value on the paths that skip the build, and writes
//! it as a test of the record local (`free_unless_record_built`).  At most exits the answer is no
//! fact of the run: ahead of the build and after a loop whose passes let go of their record it is
//! not there, and in the arm that built it, it is.  Such a test is replaced by the arm it takes,
//! so no program pays for it (RUNTIME_LIFETIME.md).  A test two paths answer differently stays.

use super::capture_builds::is_record_local;
use crate::data::{Data, DefType, Value};
use crate::fxhash::FxHashMap as HashMap;
use crate::variables::Function;

/// Whether each record local names a record, on every path to a point; one not listed is unknown.
type Known = HashMap<u16, bool>;

/// What holds at a point, `None` where control does not get there.
type At = Option<Known>;

fn meet(a: At, b: At) -> At {
    match (a, b) {
        (None, x) | (x, None) => x,
        (Some(mut a), Some(b)) => {
            a.retain(|r, built| b.get(r) == Some(built));
            Some(a)
        }
    }
}

/// The exits of a loop being followed: what holds at each `break` and `continue` that leaves it.
#[derive(Default)]
struct Exits {
    breaks: At,
    continues: At,
}

struct Presence<'a> {
    data: &'a Data,
    vars: &'a Function,
    loops: Vec<Exits>,
    /// Only following a loop's body to learn what holds at its head: nothing is replaced.
    learning: bool,
    changed: bool,
}

/// Replace every test of a closure record the text answers, in the functions of `fresh`.
pub(super) fn decide_record_tests(data: &mut Data, fresh: &[u32]) {
    if !crate::keys::record_tests_decided() {
        return;
    }
    for &d_nr in fresh {
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        if !matches!(def.def_type, DefType::Function) {
            continue;
        }
        let vars = def_body.variables();
        if !(0..vars.next_var()).any(|v| is_record_local(vars, v)) {
            continue;
        }
        let mut code = def_body.code.clone();
        let mut walk = Presence {
            data,
            vars,
            loops: Vec::new(),
            learning: false,
            changed: false,
        };
        walk.follow(&mut code, Some(Known::default()));
        if walk.changed {
            data.bodies[d_nr as usize].code = code;
        }
    }
}

impl Presence<'_> {
    /// What holds after `n`, given what holds before it.
    fn follow(&mut self, n: &mut Value, at: At) -> At {
        if let Value::If(cond, then, alt) = n.unspan_mut() {
            let at = self.follow(cond, at);
            let answer = at.as_ref().and_then(|k| self.answer(cond, k));
            let Some(taken) = answer else {
                let after = self.follow(then, at.clone());
                let other = self.follow(alt, at);
                return meet(after, other);
            };
            let arm = if taken { then } else { alt };
            let after = self.follow(arm, at);
            if !self.learning {
                let arm = std::mem::replace(&mut **arm, Value::Null);
                *n = arm;
                self.changed = true;
            }
            return after;
        }
        match n.unspan_mut() {
            Value::Loop(bl) => self.follow_loop(&mut bl.operators, &at),
            Value::Break(lv) => self.leave(*lv, at, true),
            Value::Continue(lv) => self.leave(*lv, at, false),
            Value::Return(v) => {
                self.follow(v, at);
                None
            }
            Value::Set(v, rhs) => {
                let v = *v;
                let mut at = self.follow(rhs, at);
                if let Some(k) = &mut at
                    && is_record_local(self.vars, v)
                {
                    match self.names_a_record(rhs) {
                        Some(built) => k.insert(v, built),
                        None => k.remove(&v),
                    };
                }
                at
            }
            Value::Call(d, args) => {
                let d = *d;
                let mut at = at;
                for a in args.iter_mut() {
                    at = self.follow(a, at);
                }
                if let Some(k) = &mut at {
                    self.call(d, args, k);
                }
                at
            }
            other => {
                let mut at = at;
                other.for_each_child_mut(&mut |c| at = self.follow(c, at.take()));
                at
            }
        }
    }

    /// Every pass starts with what holds before the loop and after each earlier pass.
    fn follow_loop(&mut self, body: &mut [Value], before: &At) -> At {
        let learning = std::mem::replace(&mut self.learning, true);
        let mut head = before.clone();
        // Each round only takes a record out, so it settles.
        loop {
            let (end, _) = self.pass(body, head.clone());
            let next = meet(before.clone(), end);
            if next == head {
                break;
            }
            head = next;
        }
        self.learning = learning;
        self.pass(body, head).1
    }

    /// What holds where a pass goes on to the next, and where the loop is left.
    fn pass(&mut self, body: &mut [Value], head: At) -> (At, At) {
        self.loops.push(Exits::default());
        let mut at = head;
        for op in body {
            at = self.follow(op, at);
        }
        let exits = self.loops.pop().unwrap_or_default();
        (meet(at, exits.continues), exits.breaks)
    }

    fn leave(&mut self, level: u16, at: At, breaks: bool) -> At {
        let depth = self.loops.len();
        if let Some(l) = depth
            .checked_sub(level as usize + 1)
            .and_then(|i| self.loops.get_mut(i))
        {
            let exit = if breaks {
                &mut l.breaks
            } else {
                &mut l.continues
            };
            *exit = meet(exit.take(), at);
        }
        None
    }

    /// Does a record local assigned `rhs` name a record?  `None` where the text does not say.
    fn names_a_record(&self, rhs: &Value) -> Option<bool> {
        match rhs.unspan() {
            Value::Null => Some(false),
            Value::Call(d, _) => match self.data.def(*d).name() {
                "OpNullRefSentinel" => Some(false),
                "OpChildRec" => Some(true),
                _ => None,
            },
            _ => None,
        }
    }

    /// An operator that takes a record local by name may leave it naming nothing, or something
    /// else, unless it is listed as one that reads or fills the record.
    fn call(&self, d: u32, args: &[Value], known: &mut Known) {
        let def = self.data.def(d);
        for a in args {
            let Value::Var(v) = a.unspan() else {
                continue;
            };
            if !is_record_local(self.vars, *v) {
                continue;
            }
            match def.name() {
                "OpDatabase" => {
                    known.insert(*v, true);
                }
                "OpRefIsNull" | "OpConvBoolFromRef" | "OpStoreLive" | "OpDistinctStore"
                | "OpCopyRecord" => {}
                name if name.starts_with("OpSet") || name.starts_with("OpGet") => {}
                _ if !def.is_operator() => {}
                // A release of a record that is not there leaves it so.
                _ if self.data.op_sets().frees.contains(&d) && known.get(v) == Some(&false) => {}
                _ => {
                    known.remove(v);
                }
            }
        }
    }

    /// What the test `cond` of record locals answers, where the text says.
    fn answer(&self, cond: &Value, known: &Known) -> Option<bool> {
        match cond.unspan() {
            Value::Boolean(b) => Some(*b),
            Value::Call(d, args) if self.data.def(*d).name() == "OpConvBoolFromRef" => {
                record_in(args, known)
            }
            // `a && b` and `a || b` of such tests, as the guard writes them.
            Value::If(first, then, alt) => {
                if let Value::Call(d, args) = first.unspan()
                    && self.data.def(*d).name() == "OpRefIsNull"
                    && matches!(then.unspan(), Value::Boolean(false))
                {
                    return match record_in(args, known) {
                        Some(false) => Some(false),
                        _ => self.answer(alt, known),
                    };
                }
                match self.answer(first, known) {
                    Some(true) => self.answer(then, known),
                    Some(false) => self.answer(alt, known),
                    None => {
                        let then = self.answer(then, known)?;
                        (self.answer(alt, known)? == then).then_some(then)
                    }
                }
            }
            _ => None,
        }
    }
}

/// Whether the record local a test's one argument names is known to name a record.
fn record_in(args: &[Value], known: &Known) -> Option<bool> {
    match args {
        [a] => match a.unspan() {
            Value::Var(v) => known.get(v).copied(),
            _ => None,
        },
        _ => None,
    }
}
