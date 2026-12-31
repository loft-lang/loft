// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps): a guard whose answer the compiler knows
//! A witness release where the witness holds nothing on every path (@PLN239 P3 S5).
//!
//! An owner witness `__own_x` (`@FR-O-Witness`) holds the store its local owns, and the scope
//! pass releases it at a rebind and at the scope's end: `if OpDistinctStore(__own_x, x) { hook,
//! OpFreeRef(__own_x), __own_x = OpNullRefSentinel() }`, or the same release unguarded.  Where
//! the witness is the null sentinel on every path that reaches the release — set so by the
//! prologue or an earlier release, and written by nothing since — each part does nothing: the
//! hook is guarded by the witness's presence, a free of the sentinel frees nothing, and it is
//! set to what it holds.  So the statement goes, with its store test.
//!
//! The fact is forward and path-wise over the structured IR: a `Set` of the sentinel makes it,
//! any other write of the slot (`use_analysis::slots_written_here`, every spelling; a free
//! leaves the sentinel as it is) ends it, an `if` keeps what both arms keep, and a loop ends it
//! for every witness its body writes.  One write is not in the IR: the C writer's deferred copy
//! (`c/body/deferred.rs`) sets `__own_x` at a copy point after a whole-local bind `x = y`, so
//! from such a bind on the path the witness is never known null again.
//!
//! `LOFT_NO_WITNESS_NULL=1` keeps every release.

use crate::data::{Data, DefType, Value};
use crate::variables::Function;
use std::collections::{HashMap, HashSet};

struct Ctx<'a> {
    data: &'a Data,
    /// Witness → its owner local.
    owner: HashMap<u16, u16>,
    /// Owner local → its witness.
    witness: HashMap<u16, u16>,
    sentinel: u32,
    distinct: u32,
    present: u32,
    removed: usize,
    changed: bool,
}

#[derive(Clone, Default)]
struct Facts {
    /// Witnesses that hold the null sentinel here, on every path.
    null: HashSet<u16>,
    /// Witnesses a deferred copy may have written on some path here.
    tainted: HashSet<u16>,
}

impl Facts {
    fn meet(mut self, other: &Facts) -> Facts {
        self.null.retain(|w| other.null.contains(w));
        self.tainted.extend(other.tainted.iter().copied());
        self
    }
}

impl Ctx<'_> {
    fn is_sentinel(&self, v: &Value) -> bool {
        matches!(v.unspan(), Value::Call(d, a) if *d == self.sentinel && a.is_empty())
    }

    /// Does `stmt` do nothing when `witness` holds the null sentinel?
    fn noop(&self, stmt: &Value, witness: u16) -> bool {
        match stmt.unspan() {
            Value::Null => true,
            Value::Call(op, args) => {
                self.data.def(*op).name() == "OpFreeRef" && only_var(args, witness)
            }
            Value::Set(target, value) => *target == witness && self.is_sentinel(value),
            Value::If(cond, then, other) => match cond.unspan() {
                // The presence test of the witness: its true arm never runs.
                Value::Call(op, args) if *op == self.present && only_var(args, witness) => {
                    self.noop(other, witness)
                }
                // A store test of the witness, or a flag: reads only.
                Value::Call(op, args) if *op == self.distinct && var_pair_from(args, witness) => {
                    self.noop(then, witness) && self.noop(other, witness)
                }
                Value::Var(_) => self.noop(then, witness) && self.noop(other, witness),
                _ => false,
            },
            Value::Insert(ops) => ops.iter().all(|op| self.noop(op, witness)),
            Value::Block(bl) => bl.operators.iter().all(|op| self.noop(op, witness)),
            _ => false,
        }
    }

    /// The null witness `stmt` releases, when `stmt` is a release that does nothing here.
    fn dead_release(&self, stmt: &Value, facts: &Facts) -> Option<u16> {
        let witness = match stmt.unspan() {
            Value::If(cond, _, _) => match cond.unspan() {
                Value::Call(op, args) if *op == self.distinct => {
                    match args.first().map(Value::unspan) {
                        Some(Value::Var(first)) => *first,
                        _ => return None,
                    }
                }
                _ => return None,
            },
            Value::Insert(ops) => ops.iter().find_map(|op| match op.unspan() {
                Value::Set(target, value) if self.is_sentinel(value) => Some(*target),
                _ => None,
            })?,
            _ => return None,
        };
        (self.owner.contains_key(&witness)
            && facts.null.contains(&witness)
            && self.noop(stmt, witness))
        .then_some(witness)
    }

    /// Kill every fact a write by this one node ends.
    fn effect(&self, n: &Value, facts: &mut Facts) {
        if let Value::Set(x, v) = n {
            if self.owner.contains_key(x) {
                if self.is_sentinel(v) && !facts.tainted.contains(x) {
                    facts.null.insert(*x);
                } else {
                    facts.null.remove(x);
                }
            }
            // A whole-local bind of an owner may be a deferred copy: the C writer then sets its
            // witness at a copy point the IR does not show.
            if let Some(w) = self.witness.get(x)
                && matches!(v.unspan(), Value::Var(_))
            {
                facts.null.remove(w);
                facts.tainted.insert(*w);
            }
            return;
        }
        if let Value::Call(d, _) = n
            && self.data.def(*d).name().starts_with("OpFree")
        {
            return;
        }
        crate::use_analysis::slots_written_here(n, self.data, false, &mut |w| match w {
            Some(x) => {
                facts.null.remove(&x);
            }
            None => facts.null.clear(),
        });
    }

    /// Every slot any node under `n` may write.
    fn writes_under(&self, n: &Value, facts: &mut Facts) {
        n.any_node(&mut |c| {
            let before = facts.null.clone();
            self.effect(c, facts);
            // A `Set` of the sentinel inside a loop does not make the fact at the loop's head.
            if let Value::Set(x, _) = c
                && !before.contains(x)
            {
                facts.null.remove(x);
            }
            false
        });
    }

    fn list(&mut self, ops: &mut Vec<Value>, facts: &mut Facts, keep_last: bool) {
        let mut i = 0;
        while i < ops.len() {
            let last = i + 1 == ops.len();
            if !(keep_last && last)
                && let Some(_) = self.dead_release(&ops[i], facts)
            {
                ops[i].any_node(&mut |n| {
                    if matches!(n, Value::Call(d, _) if *d == self.distinct) {
                        self.removed += 1;
                    }
                    false
                });
                ops.remove(i);
                self.changed = true;
                continue;
            }
            self.walk(&mut ops[i], facts);
            i += 1;
        }
    }

    fn walk(&mut self, n: &mut Value, facts: &mut Facts) {
        match n {
            Value::Block(bl) => {
                let keep = !matches!(bl.result.base(), crate::data::Type::Void);
                self.list(&mut bl.operators, facts, keep);
            }
            Value::Insert(ops) => self.list(ops, facts, true),
            Value::Loop(_) => {
                // The head is reached from before the loop and from the end of every pass.
                self.writes_under(n, facts);
                let Value::Loop(bl) = n else { unreachable!() };
                let mut inner = facts.clone();
                self.list(&mut bl.operators, &mut inner, false);
                facts.tainted.extend(inner.tainted);
            }
            Value::If(c, t, f) => {
                self.walk(c, facts);
                let mut tf = facts.clone();
                self.walk(t, &mut tf);
                self.walk(f, facts);
                *facts = std::mem::take(facts).meet(&tf);
            }
            Value::Set(_, v) => {
                self.walk(v, facts);
                self.effect(n, facts);
            }
            // The node a span wraps is walked as its child, where the arms above see it.
            Value::Span(_) => n.for_each_child_mut(&mut |c| self.walk(c, facts)),
            _ => {
                n.for_each_child_mut(&mut |c| self.walk(c, facts));
                self.effect(n, facts);
            }
        }
    }
}

/// Is `args` the one variable `v`?
fn only_var(args: &[Value], v: u16) -> bool {
    matches!(args, [arg] if matches!(arg.unspan(), Value::Var(x) if *x == v))
}

/// Is `args` the pair `(v, <a variable>)`?
fn var_pair_from(args: &[Value], v: u16) -> bool {
    matches!(args, [first, second] if matches!(first.unspan(), Value::Var(x) if *x == v)
        && matches!(second.unspan(), Value::Var(_)))
}

fn witnesses(vars: &Function) -> (HashMap<u16, u16>, HashMap<u16, u16>) {
    let mut owner = HashMap::new();
    let mut witness = HashMap::new();
    for x in 0..vars.count() {
        if let Some(w) = vars.owner_witness(x)
            && !vars.is_argument(w)
            && !vars.is_captured(w)
        {
            owner.insert(w, x);
            witness.insert(x, w);
        }
    }
    (owner, witness)
}

/// Remove every witness release that does nothing because the witness holds no store on any
/// path to it; answers how many store tests went.
pub fn rewrite_program(data: &mut Data) -> usize {
    if crate::keys::env_set("LOFT_NO_WITNESS_NULL") {
        return 0;
    }
    let mut total = 0usize;
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if def.def_type != DefType::Function
            || matches!(def_body.code(), Value::Null)
            || def.is_operator()
            || !def.rust().is_empty()
            || !def.native().is_empty()
        {
            continue;
        }
        let (owner, witness) = witnesses(def_body.variables());
        if owner.is_empty() {
            continue;
        }
        let mut cx = Ctx {
            data,
            owner,
            witness,
            sentinel: data.def_nr("OpNullRefSentinel"),
            distinct: data.def_nr("OpDistinctStore"),
            present: data.def_nr("OpConvBoolFromRef"),
            removed: 0,
            changed: false,
        };
        let mut code = def_body.code().clone();
        cx.walk(&mut code, &mut Facts::default());
        if cx.changed {
            total += cx.removed;
            data.bodies[d as usize].code = code;
        }
    }
    total
}
