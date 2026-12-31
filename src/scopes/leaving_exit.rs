// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! loft#2960, `@FR-L-CapOwn` — a `return` inside a loop is the frame's end on that path: the
//! closure it answers takes along the stores its record captured, so the frame's releases ahead
//! of it name none of them.
//!
//! Decided here, never at run time: a forward walk knows which backing each captured local names
//! and which record captured it, and a release on the way out of a store the leaving record
//! holds on EVERY path to it is dropped.  A path on which the backing names nothing agrees with
//! any other: its release does nothing there.  Where the walk cannot say, the release stands as
//! the scope pass placed it.

use super::rebound_captures::{Slot, built_backing, cascade_frees_slot, released_local};
use crate::data::{Data, DefType, Value};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

/// What is known of a backing local wherever the walk stands.
#[derive(Clone, PartialEq)]
enum Backing {
    /// It names no store.
    Empty,
    /// Where it names a store, every one of these holds of that store.
    Is {
        /// The collection or record locals that name it.
        locals: HashSet<u16>,
        /// The slots of closure records that captured it and still name it, `(record, offset)`.
        slots: HashSet<(u16, i32)>,
    },
}

/// What holds on every path to the point the walk has reached.
#[derive(Clone, Default, PartialEq)]
struct Held {
    /// What is known of each backing; one not listed is unknown.
    backings: HashMap<u16, Backing>,
    /// The record local whose closure a fn-ref local holds.
    closure: HashMap<u16, u16>,
}

impl Held {
    /// `v` names another store from here on.
    fn forget(&mut self, v: u16) {
        self.closure.retain(|g, r| *g != v && *r != v);
        self.backings.remove(&v);
        for b in self.backings.values_mut() {
            if let Backing::Is { locals, slots } = b {
                locals.remove(&v);
                slots.retain(|(r, _)| *r != v);
            }
        }
    }

    /// The slot `off` of the record `r` (every slot, where the offset is not known) names nothing
    /// it captured from here on.
    fn let_go(&mut self, r: u16, off: Option<i32>) {
        for b in self.backings.values_mut() {
            if let Backing::Is { slots, .. } = b {
                slots.retain(|(s, o)| *s != r || off.is_some_and(|off| off != *o));
            }
        }
    }

    /// The local `x` names the store of the backing `b`.
    fn bind(&mut self, x: u16, b: u16) {
        self.backings.insert(
            b,
            Backing::Is {
                locals: HashSet::from_iter([x]),
                slots: HashSet::default(),
            },
        );
    }

    /// The slot `at` of a record captured the store the local `x` names.
    fn capture(&mut self, at: (u16, i32), x: u16) {
        for b in self.backings.values_mut() {
            if let Backing::Is { locals, slots } = b
                && locals.contains(&x)
            {
                slots.insert(at);
            }
        }
    }

    fn holds(&self, r: u16, b: u16) -> bool {
        matches!(self.backings.get(&b), Some(Backing::Is { slots, .. }) if slots.iter().any(|(s, _)| *s == r))
    }

    fn holds_at(&self, at: (u16, i32), b: u16) -> bool {
        matches!(self.backings.get(&b), Some(Backing::Is { slots, .. }) if slots.contains(&at))
    }

    /// The record `r` names no store here, so neither does a backing it would hold.
    fn without(&mut self, r: u16) {
        for b in self.backings.values_mut() {
            if matches!(b, Backing::Is { slots, .. } if slots.iter().any(|(s, _)| *s == r)) {
                *b = Backing::Empty;
            }
        }
    }

    /// Keep what `other` holds too.
    fn meet(&mut self, other: &Held) {
        self.closure.retain(|g, r| other.closure.get(g) == Some(r));
        self.backings.retain(|b, mine| {
            match (&mut *mine, other.backings.get(b)) {
                (_, None) => return false,
                (_, Some(Backing::Empty)) => {}
                (Backing::Empty, Some(theirs)) => *mine = theirs.clone(),
                (
                    Backing::Is { locals, slots },
                    Some(Backing::Is {
                        locals: l,
                        slots: r,
                    }),
                ) => {
                    locals.retain(|x| l.contains(x));
                    slots.retain(|x| r.contains(x));
                }
            }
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
    /// Only following the body, to learn what holds at a loop's head: no release is dropped.
    learning: bool,
    /// What holds at each `continue` of the loops being followed.
    continues: Vec<Held>,
}

/// Drop the releases a `return` inside a loop would make of what the returned closure holds.
pub(super) fn keep_captures_at_loop_returns(data: &mut Data, fresh: &[u32]) {
    if !crate::keys::loop_return_keeps_captures() {
        return;
    }
    for &d_nr in fresh {
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        if !matches!(def.def_type, DefType::Function) || !returns_in_a_loop(def_body.code(), false)
        {
            continue;
        }
        let mut exits = Exits {
            data,
            vars: def_body.variables(),
            database: data.def_nr("OpDatabase"),
            set_dbref: data.def_nr("OpSetDbRef"),
            get_field: data.def_nr("OpGetField"),
            changed: false,
            learning: false,
            continues: Vec::new(),
        };
        let mut code = def_body.code.clone();
        exits.walk(&mut code, &mut Held::default(), false);
        let changed = exits.changed;
        if changed {
            data.bodies[d_nr as usize].code = code;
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
                let mut pass = self.at_the_head(&mut bl.operators, held);
                self.list(&mut bl.operators, &mut pass, true);
                // A `break` leaves from anywhere, so after the loop what it touches is unknown.
                for op in &bl.operators {
                    self.forget_touched(op, held);
                }
            }
            Value::Block(bl) => self.list(&mut bl.operators, held, in_loop),
            Value::Insert(ops) => self.list(ops, held, in_loop),
            Value::Continue(_) => self.continues.push(held.clone()),
            Value::If(cond, then, alt) => {
                self.walk(cond, held, in_loop);
                let mut other = held.clone();
                self.read_test(cond, held, &mut other);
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
                    held.bind(v, b);
                } else if self.is_nothing(rhs) {
                    held.backings.insert(v, Backing::Empty);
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
                    let off = match args.get(1).map(Value::unspan) {
                        Some(Value::Int(off)) => Some(*off),
                        _ => None,
                    };
                    held.let_go(*at, off);
                    // A record that only borrows the capture leaves it to the frame.
                    if let Some(off) = off
                        && let Some(Value::Var(x)) = args.get(2).map(Value::unspan)
                        && cascade_frees_slot(self.data, self.vars, Slot { record: *at, off })
                    {
                        held.capture((*at, off), *x);
                    }
                } else if let Some(x) = released_local(n, self.data) {
                    held.forget(x);
                }
            }
            other => other.for_each_child_mut(&mut |c| self.walk(c, held, in_loop)),
        }
    }

    fn is_nothing(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::Null => true,
            Value::Call(d, _) => self.data.def(*d).name() == "OpNullRefSentinel",
            _ => false,
        }
    }

    /// What a test the scope pass writes says in each arm: a record that is not there holds
    /// nothing, and a backing apart from the slot of the record that would hold it names nothing.
    fn read_test(&self, cond: &Value, then: &mut Held, alt: &mut Held) {
        let Value::Call(d, args) = cond.unspan() else {
            return;
        };
        let Some(Value::Var(v)) = args.first().map(Value::unspan) else {
            return;
        };
        match self.data.def(*d).name() {
            "OpConvBoolFromRef" => alt.without(*v),
            "OpDistinctStore" => {
                if let Some(Value::Call(get, of)) = args.get(1).map(Value::unspan)
                    && self.data.def(*get).name() == "OpGetDbRef"
                    && let [r, off] = of.as_slice()
                    && let (Value::Var(r), Value::Int(off)) = (r.unspan(), off.unspan())
                    && then.holds_at((*r, *off), *v)
                {
                    then.backings.insert(*v, Backing::Empty);
                }
            }
            _ => {}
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
                && let Some(&r) = held.closure.get(&g)
                && held.holds(r, x)
            {
                if !self.learning {
                    *op = Value::Null;
                    self.changed = true;
                }
                continue;
            }
            self.walk(op, held, in_loop);
        }
    }

    /// What holds at the head of a loop on EVERY pass: what holds before it, less what a pass
    /// does not leave as it found it.  Each round only takes facts away, so it settles; where
    /// it has not within a few rounds, everything the body touches is unknown.
    fn at_the_head(&mut self, body: &mut [Value], before: &Held) -> Held {
        let learning = std::mem::replace(&mut self.learning, true);
        let outer = std::mem::take(&mut self.continues);
        let mut head = before.clone();
        let mut settled = false;
        for _ in 0..4 {
            let mut end = head.clone();
            self.continues.clear();
            self.list(body, &mut end, true);
            let mut next = head.clone();
            if !body.iter().any(leaves) {
                next.meet(&end);
            }
            for at in std::mem::take(&mut self.continues) {
                next.meet(&at);
            }
            settled = next == head;
            if settled {
                break;
            }
            head = next;
        }
        self.learning = learning;
        self.continues = outer;
        if !settled {
            for op in body.iter() {
                self.forget_touched(op, &mut head);
            }
        }
        head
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
