// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! loft#2961, `@FR-L-CapOwn` — a closure returned from inside a loop takes what it captured along.
//!
//! `g = if c { made(i) } else { fn() { x } }; return g` leaves the frame with the closure's record
//! on one path and without it on the other, so the frame's release of `x` at that `return` may not
//! name the local `x` is made under.  It names `__out_own_N` instead: the store as it is made, and
//! nothing once an arm built the closure that takes it.  The arm that ran decides, and nothing is
//! compared.
//!
//! This holds where every closure that captures the store is built as the value of a bind of the
//! local the `return` answers.  The last bind before it is what goes out; a closure bound earlier in
//! the pass is released with what it took, as the bind displaces it.

use super::pass_handover::{Names, Owner, backing_of};
use crate::data::{Data, DefType, Type, Value};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

#[derive(Default)]
struct Found {
    /// The records the binds of each function local build.
    binds: HashMap<u16, Vec<u16>>,
    /// The captured local and record of every build.
    captures: Vec<(u16, u16)>,
    /// The backings of each vector local in the order they are filled; `None` for one bound any
    /// other way as well.
    backings: HashMap<u16, Option<Vec<u16>>>,
    /// The innermost loop around each fill of a backing (0: none).
    fills: HashMap<u16, Vec<u32>>,
    loops: u32,
    /// The locals a `return` inside a loop answers.
    returned: HashSet<u16>,
}

impl Found {
    fn walk(&mut self, n: &Value, vars: &Function, data: &Data, in_loop: u32) {
        let n = n.unspan();
        match n {
            Value::Set(v, rhs) if !matches!(rhs.unspan(), Value::Null) => {
                if matches!(vars.tp(*v).base(), Type::Function(..)) {
                    built_as_value(rhs, self.binds.entry(*v).or_default());
                }
                let b = backing_of(*v, rhs, vars, data);
                if let Some(b) = b {
                    self.fills.entry(b).or_default().push(in_loop);
                }
                let all = self.backings.entry(*v).or_insert_with(|| Some(Vec::new()));
                match (b, all.as_mut()) {
                    (Some(b), Some(all)) if !all.contains(&b) => all.push(b),
                    (None, _) => *all = None,
                    _ => {}
                }
            }
            Value::Call(op, args) if data.def(*op).name() == "OpSetDbRef" => {
                if let [record, _, held] = args.as_slice()
                    && let (Value::Var(r), Value::Var(x)) = (record.unspan(), held.unspan())
                {
                    self.captures.push((*x, *r));
                }
            }
            Value::Return(v) if in_loop > 0 => {
                if let Value::Var(g) = v.unspan() {
                    self.returned.insert(*g);
                }
            }
            _ => {}
        }
        let inside = if matches!(n, Value::Loop(_)) {
            self.loops += 1;
            self.loops
        } else {
            in_loop
        };
        n.for_each_child(&mut |c| self.walk(c, vars, data, inside));
    }
}

/// The closure records that are the value of `n` on some path through its arms.
fn built_as_value(n: &Value, records: &mut Vec<u16>) {
    match n.unspan() {
        Value::If(_, a, b) => {
            built_as_value(a, records);
            built_as_value(b, records);
        }
        Value::Block(bl) => {
            if let Some(last) = bl.operators.last() {
                built_as_value(last, records);
            }
        }
        Value::Insert(ops) => {
            if let Some(last) = ops.last() {
                built_as_value(last, records);
            }
        }
        Value::FnRef(_, record, _) => records.push(*record),
        _ => {}
    }
}

/// A store a returned closure may take: the local a `return` answers, the builds that take it (the
/// captured local and the record), and the loop whose passes make it.
struct Taken {
    owner: Owner,
    returned: u16,
    builds: Vec<(u16, u16)>,
    at: u32,
}

struct Out {
    taken: Vec<Taken>,
    names: Names,
    set_ref: u32,
    free_if: u32,
}

/// Release at a `return` inside a loop only what the closure it answers did not take.
pub(super) fn keep_what_goes_out(data: &mut Data, d_nr: u32) {
    if crate::keys::pass_handover_off() {
        return;
    }
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    if !matches!(def.def_type, DefType::Function)
        || !matches!(def.returned().base(), Type::Function(..))
    {
        return;
    }
    let vars = def_body.variables();
    let mut found = Found::default();
    found.walk(def_body.code(), vars, data, 0);
    let mut returned: Vec<u16> = found.returned.iter().copied().collect();
    returned.sort_unstable();
    let mut taken: Vec<Taken> = Vec::new();
    for g in returned {
        let Some(records) = found.binds.get(&g) else {
            continue;
        };
        for r in records {
            for (x, _) in found.captures.iter().filter(|(_, by)| by == r) {
                let Some(Some(made)) = found.backings.get(x) else {
                    continue;
                };
                if taken
                    .iter()
                    .any(|t| t.owner.made.iter().any(|b| made.contains(b)))
                {
                    continue;
                }
                let shares = |y: &u16| {
                    matches!(found.backings.get(y), Some(Some(of))
                        if of.iter().any(|b| made.contains(b)))
                };
                let builds: Vec<(u16, u16)> = found
                    .captures
                    .iter()
                    .filter(|(y, _)| shares(y))
                    .copied()
                    .collect();
                let at = found.fills[&made[0]][0];
                // Several literals are one local's, each filled once a pass.
                let one_name = made.len() == 1
                    || at > 0
                        && made.iter().all(|b| found.fills[b] == [at])
                        && found.backings.keys().filter(|y| shares(y)).count() == 1;
                if one_name && builds.iter().all(|(_, by)| records.contains(by)) {
                    taken.push(Taken {
                        owner: Owner::new(made),
                        returned: g,
                        builds,
                        at,
                    });
                }
            }
        }
    }
    if taken.is_empty() {
        return;
    }
    let mut out = Out {
        taken,
        names: Names::new(data),
        set_ref: data.def_nr("OpSetDbRef"),
        free_if: data.def_nr("OpFreeRefIfDistinct"),
    };
    let mut code = std::mem::replace(&mut data.bodies[d_nr as usize].code, Value::Null);
    let free = (out.names.free, out.free_if);
    out.taken.retain(|t| released_at_return(&code, t, free));
    if !out.taken.is_empty() {
        let vars = &mut data.bodies[d_nr as usize].variables;
        for (i, t) in out.taken.iter_mut().enumerate() {
            t.owner.declare(&mut out.names, vars, "out", i + 1);
        }
        let first = std::mem::take(&mut out.names.first);
        out.place(&mut code, &mut 0, data, data.body(d_nr).variables());
        if let Value::Block(bl) = code.unspan_mut() {
            bl.operators.splice(0..0, first);
        }
    }
    data.bodies[d_nr as usize].code = code;
}

/// Where statement list `ops` releases `t`'s store and then answers the closure that may hold it:
/// each statement, with the local of `made` it names.
fn releases_of(ops: &[Value], t: &Taken, free: (u32, u32)) -> Vec<(usize, usize)> {
    let Some(Value::Return(v)) = ops.last().map(Value::unspan) else {
        return Vec::new();
    };
    if !matches!(v.unspan(), Value::Var(g) if *g == t.returned) {
        return Vec::new();
    }
    let made = |b: u16| t.owner.made.iter().position(|m| *m == b);
    let at = ops.iter().enumerate();
    at.filter_map(|(i, op)| Some((i, made(freed(op, free)?)?)))
        .collect()
}

/// The local statement `op` releases, `free` being `OpFreeRef` and `OpFreeRefIfDistinct`: as it
/// stands, or asking a closure's slot first whether it holds the store (loft#3125).  The slot names
/// one store, and a pass that built no closure left it to an earlier pass's.
fn freed(op: &Value, free: (u32, u32)) -> Option<u16> {
    match op.unspan() {
        Value::Call(d, args) if *d == free.0 => match args.first()?.unspan() {
            Value::Var(b) => Some(*b),
            _ => None,
        },
        Value::If(_, held, plain) => {
            let b = freed(plain, free)?;
            matches!(held.unspan(), Value::Call(d, args)
                if *d == free.1 && matches!(args.first().map(Value::unspan), Some(Value::Var(v)) if *v == b))
            .then_some(b)
        }
        _ => None,
    }
}

fn released_at_return(n: &Value, t: &Taken, free: (u32, u32)) -> bool {
    let n = n.unspan();
    let here = match n {
        Value::Block(b) | Value::Loop(b) => !releases_of(&b.operators, t, free).is_empty(),
        Value::Insert(ops) => !releases_of(ops, t, free).is_empty(),
        _ => false,
    };
    let mut any = here;
    n.for_each_child(&mut |c| any = any || released_at_return(c, t, free));
    any
}

impl Out {
    fn place(&self, n: &mut Value, loops: &mut u32, data: &Data, vars: &Function) {
        let n = n.unspan_mut();
        let mut out = Vec::new();
        if matches!(n, Value::Loop(_)) {
            *loops += 1;
            for t in &self.taken {
                if t.at == *loops && t.owner.made.len() > 1 {
                    out.extend(t.owner.begin_afresh(&self.names));
                }
            }
        }
        n.for_each_child_mut(&mut |c| self.place(c, loops, data, vars));
        let ops = match n {
            Value::Block(b) | Value::Loop(b) => &mut b.operators,
            Value::Insert(ops) => ops,
            _ => return,
        };
        for t in &self.taken {
            for (at, k) in releases_of(ops, t, (self.names.free, self.free_if)) {
                ops[at] = Value::Call(self.names.free, vec![Value::Var(t.owner.owns(k))]);
            }
        }
        for op in std::mem::take(ops) {
            let after = self.after(&op, data, vars);
            out.push(op);
            out.extend(after);
        }
        *ops = out;
    }

    /// The moves that follow statement `op`: a store made is the frame's, and one captured goes to
    /// the closure.
    fn after(&self, op: &Value, data: &Data, vars: &Function) -> Vec<Value> {
        let made = |b: u16, at_start: bool| {
            let owners = self.taken.iter().map(|t| &t.owner);
            owners
                .flat_map(|o| o.follow(b, at_start, &self.names))
                .collect()
        };
        match op.unspan() {
            Value::Set(b, rhs) if matches!(rhs.unspan(), Value::Null) => made(*b, true),
            Value::Set(x, rhs) => {
                backing_of(*x, rhs, vars, data).map_or_else(Vec::new, |b| made(b, false))
            }
            Value::Call(d, args) if *d == self.set_ref => match args.as_slice() {
                [record, _, held] => match (record.unspan(), held.unspan()) {
                    (Value::Var(r), Value::Var(x)) => self
                        .taken
                        .iter()
                        .filter(|t| t.builds.contains(&(*x, *r)))
                        .map(|t| self.names.null(t.owner.own))
                        .collect(),
                    _ => Vec::new(),
                },
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    }
}
