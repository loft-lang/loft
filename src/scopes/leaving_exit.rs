// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! loft#2960, `@FR-L-CapOwn` — a `return` inside a loop is the frame's end on that path: the
//! closure it answers takes along the stores its record captured, so the frame's releases ahead
//! of it name none of them.
//!
//! Decided here, never at run time: a forward walk knows which backing each captured local names
//! and which record captured it, and a release on the way out of a store the leaving record
//! holds on EVERY path to it is dropped.  Where the walk cannot say, the release stands as the
//! scope pass placed it.

use super::rebound_captures::{Slot, built_backing, cascade_frees_slot, released_local};
use crate::data::{Data, DefType, Value};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

/// What holds on every path to the point the walk has reached.
#[derive(Clone, Default)]
struct Held {
    /// The backing local whose store a collection or record local names.
    backing: HashMap<u16, u16>,
    /// The backings whose store a closure record captured and that still name it.
    stores: HashMap<u16, HashSet<u16>>,
    /// The record local whose closure a fn-ref local holds.
    closure: HashMap<u16, u16>,
}

impl Held {
    /// `v` names another store from here on.
    fn forget(&mut self, v: u16) {
        self.backing.retain(|x, b| *x != v && *b != v);
        self.closure.retain(|g, r| *g != v && *r != v);
        self.stores.remove(&v);
        for bs in self.stores.values_mut() {
            bs.remove(&v);
        }
    }

    /// Keep what `other` holds too.
    fn meet(&mut self, other: &Held) {
        self.backing.retain(|x, b| other.backing.get(x) == Some(b));
        self.closure.retain(|g, r| other.closure.get(g) == Some(r));
        self.stores.retain(|r, bs| {
            let Some(o) = other.stores.get(r) else {
                return false;
            };
            bs.retain(|b| o.contains(b));
            true
        });
    }
}

struct Exits<'a> {
    data: &'a Data,
    vars: &'a Function,
    database: u32,
    set_dbref: u32,
    get_field: u32,
    changed: bool,
}

/// Drop the releases a `return` inside a loop would make of what the returned closure holds.
pub(super) fn keep_captures_at_loop_returns(data: &mut Data, fresh: &[u32]) {
    if !crate::keys::loop_return_keeps_captures() {
        return;
    }
    for &d_nr in fresh {
        let def = data.def(d_nr);
        if !matches!(def.def_type, DefType::Function) || !returns_in_a_loop(def.code(), false) {
            continue;
        }
        let mut exits = Exits {
            data,
            vars: def.variables(),
            database: data.def_nr("OpDatabase"),
            set_dbref: data.def_nr("OpSetDbRef"),
            get_field: data.def_nr("OpGetField"),
            changed: false,
        };
        let mut code = def.code.clone();
        exits.walk(&mut code, &mut Held::default(), false);
        let changed = exits.changed;
        if changed {
            data.definitions[d_nr as usize].code = code;
        }
    }
}

fn returns_in_a_loop(n: &Value, in_loop: bool) -> bool {
    if in_loop && matches!(n.unspan(), Value::Return(_)) {
        return true;
    }
    let inner = in_loop || matches!(n.unspan(), Value::Loop(_));
    let mut found = false;
    n.unspan()
        .for_each_child(&mut |c| found = found || returns_in_a_loop(c, inner));
    found
}

/// The record local of the closure `v` builds as its value.
fn built_closure(v: &Value) -> Option<u16> {
    match v.unspan() {
        Value::FnRef(_, r, _) if *r != u16::MAX => Some(*r),
        Value::Block(bl) => bl.operators.last().and_then(built_closure),
        Value::Insert(ops) => ops.last().and_then(built_closure),
        _ => None,
    }
}

/// Does control never reach the statement after `v`?
fn leaves(v: &Value) -> bool {
    match v.unspan() {
        Value::Return(_) | Value::Break(_) | Value::Continue(_) => true,
        Value::Block(bl) => bl.operators.iter().any(leaves),
        Value::Insert(ops) => ops.iter().any(leaves),
        Value::If(_, t, f) => leaves(t) && leaves(f),
        _ => false,
    }
}

impl Exits<'_> {
    fn walk(&mut self, n: &mut Value, held: &mut Held, in_loop: bool) {
        match n.unspan_mut() {
            Value::Loop(bl) => {
                // What the body touches is not known at its head, on any pass.
                for op in &bl.operators {
                    self.forget_touched(op, held);
                }
                let mut pass = held.clone();
                self.list(&mut bl.operators, &mut pass, true);
            }
            Value::Block(bl) => self.list(&mut bl.operators, held, in_loop),
            Value::Insert(ops) => self.list(ops, held, in_loop),
            Value::If(cond, then, alt) => {
                self.walk(cond, held, in_loop);
                let mut other = held.clone();
                self.walk(then, held, in_loop);
                self.walk(alt, &mut other, in_loop);
                if leaves(then) {
                    *held = other;
                } else if !leaves(alt) {
                    held.meet(&other);
                }
            }
            Value::Set(v, rhs) => {
                let v = *v;
                self.walk(rhs, held, in_loop);
                let backing = built_backing(rhs, self.database, self.get_field);
                let closure = built_closure(rhs).or_else(|| match rhs.unspan() {
                    Value::Var(g) => held.closure.get(g).copied(),
                    _ => None,
                });
                held.forget(v);
                if let Some(b) = backing
                    && b != v
                {
                    held.backing.insert(v, b);
                }
                if let Some(r) = closure {
                    held.closure.insert(v, r);
                }
            }
            Value::Call(d, args) => {
                let d = *d;
                for a in args.iter_mut() {
                    self.walk(a, held, in_loop);
                }
                let Some(Value::Var(at)) = args.first().map(Value::unspan) else {
                    return;
                };
                if d == self.database {
                    held.forget(*at);
                } else if d == self.set_dbref {
                    match args.get(2).map(Value::unspan) {
                        Some(Value::Var(x)) => {
                            // A record that only borrows the capture leaves it to the frame.
                            let owns = matches!(args.get(1).map(Value::unspan), Some(Value::Int(off))
                                if cascade_frees_slot(self.data, self.vars, Slot { record: *at, off: *off }));
                            if owns && let Some(&b) = held.backing.get(x) {
                                held.stores.entry(*at).or_default().insert(b);
                            }
                        }
                        _ => {
                            held.stores.remove(at);
                        }
                    }
                } else if let Some(x) = released_local(n, self.data) {
                    held.forget(x);
                }
            }
            other => other.for_each_child_mut(&mut |c| self.walk(c, held, in_loop)),
        }
    }

    fn list(&mut self, ops: &mut [Value], held: &mut Held, in_loop: bool) {
        let answered = ops.iter().find_map(|op| match op.unspan() {
            Value::Return(v) if in_loop => match v.unspan() {
                Value::Var(g) => Some(*g),
                _ => None,
            },
            _ => None,
        });
        for op in ops {
            if let Some(g) = answered
                && let Some(x) = released_local(op, self.data)
                && let Some(r) = held.closure.get(&g)
                && held.stores.get(r).is_some_and(|bs| bs.contains(&x))
            {
                *op = Value::Null;
                self.changed = true;
                continue;
            }
            self.walk(op, held, in_loop);
        }
    }

    fn forget_touched(&self, n: &Value, held: &mut Held) {
        n.walk(&mut |m| match m.unspan() {
            Value::Set(v, _) => held.forget(*v),
            Value::Call(d, args) if *d == self.database || *d == self.set_dbref => {
                if let Some(Value::Var(v)) = args.first().map(Value::unspan) {
                    held.forget(*v);
                }
            }
            _ => {}
        });
    }
}
