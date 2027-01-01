// Copyright (c) 2027 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-H-Removed`, `@FR-R-Reuse` — a store that a loop refills, and the references in it.
//!
//! A store made again in place keeps the position of every record a stored reference named, so
//! that a reference from outside it reads null.  Where no variable of the function but the
//! store's own can hold such a reference, all of them end with what the store held, and nothing
//! can read a kept position: the store is released and a new one minted, which keeps none.
//! Kept all the same they were one more list for each pass of the loop, walked at every refill.
//!
//! The question is asked of the types: the record types that lie in the store, against those a
//! `reference<T>` field of another variable points to.  A view of the store is no other variable;
//! a closure, a generator, or an unknown type may hold anything.
//!
//! Runs on the settled body: the buffers are paired and the frees placed.

use crate::data::{Data, Type, Value, holds_dbref, v_if};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

/// The operations the rewrite reads and writes.
struct Ops {
    clear: u32,
    database: u32,
    free: u32,
    is_null: u32,
    copy_record: u32,
    set_ref: u32,
    clear_vector: u32,
    get_field: u32,
    set_length: u32,
    /// The locals that are the vector of a store of their own, by [`roots`].
    roots: HashMap<u16, Root>,
}

/// The store a vector local stands in, and the statements that mint it.
struct Root {
    store: u16,
    mint: Vec<Value>,
}

/// The record types that lie in a value of a type, and those its stored references point to.
/// `open` when it may hold what its type does not say.
#[derive(Default)]
struct Shape {
    holds: HashSet<u32>,
    names: HashSet<u32>,
    open: bool,
}

/// Refills that keep the marks of a store nothing outside names become a release and a mint.
pub(super) fn mint_anew(data: &mut Data, d_nr: u32) {
    if crate::keys::ref_home_disabled() {
        return;
    }
    let mut ops = Ops {
        clear: data.def_nr("OpClear"),
        database: data.def_nr("OpDatabase"),
        free: data.def_nr("OpFreeRef"),
        is_null: data.def_nr("OpRefIsNull"),
        copy_record: data.def_nr("OpCopyRecord"),
        set_ref: data.def_nr("OpSetDbRef"),
        clear_vector: data.def_nr("OpClearVector"),
        get_field: data.def_nr("OpGetField"),
        set_length: data.def_nr("OpSetInt4"),
        roots: HashMap::default(),
    };
    let body = data.body(d_nr);
    ops.roots = roots(&body.code, &ops);
    let mut refilled = Vec::new();
    refills(&body.code, false, &ops, &mut refilled);
    refilled.sort_unstable();
    refilled.dedup();
    refilled.retain(|&v| {
        let f = &body.variables;
        let own = shape(data, f.tp(v));
        !f.is_argument(v)
            && !f.is_skip_free(v)
            // A closure's record links what it captured, and lives as long as the closure does.
            && !f.label(v).starts_with("___clos_")
            && f.tp(v).depend().is_empty() // @FR-O-Proxy asks free — a borrowed store is not released here
            && own.names.iter().any(|n| own.holds.contains(n))
    });
    if refilled.is_empty()
        || body
            .code
            .any_node(&mut |n| matches!(n, Value::Parallel(..) | Value::Yield(_)))
    {
        return;
    }
    let uses = uses(data, &body.variables, &body.code, &ops);
    refilled.retain(|&v| !named_outside(data, &body.variables, v, &uses));
    if !refilled.is_empty() {
        rewrite(&mut data.bodies[d_nr as usize].code, false, &refilled, &ops);
    }
}

/// The variable `node` refills in place on a later pass of a loop.
fn refilled_by(node: &Value, looped: bool, ops: &Ops) -> Option<u16> {
    match node {
        Value::Call(d, args) if *d == ops.clear => match (args.first()?.unspan(), args.get(1)?) {
            (Value::Var(v), Value::Int(tp)) if *tp & i32::from(crate::keys::POOL_RESET) != 0 => {
                Some(*v)
            }
            _ => None,
        },
        Value::Call(d, args) if looped && *d == ops.database => match args.first()?.unspan() {
            Value::Var(v) => Some(*v),
            _ => None,
        },
        // `v = []`: the vector's own store is refilled.
        Value::Call(d, args) if looped && *d == ops.clear_vector => {
            Some(ops.roots.get(&var_of(args.first()?)?)?.store)
        }
        Value::If(..) => minted_once(node, ops),
        _ => None,
    }
}

/// The locals `v` bound once, to the vector of a store minted for it: `OpDatabase(s)`,
/// `v = OpGetField(s, 0)`, its length set to 0.
fn roots(code: &Value, ops: &Ops) -> HashMap<u16, Root> {
    let mut found = HashMap::default();
    let mut binds: HashMap<u16, u32> = HashMap::default();
    code.walk(&mut |n| {
        let list = match n {
            Value::Set(v, rhs) if !matches!(rhs.unspan(), Value::Null) => {
                *binds.entry(*v).or_default() += 1;
                return;
            }
            Value::Block(b) | Value::Loop(b) => &b.operators,
            Value::Insert(items) => items,
            _ => return,
        };
        for mint in list.windows(3) {
            if let Some((v, store)) = root_mint(mint, ops) {
                let mint = mint.to_vec();
                found.insert(v, Root { store, mint });
            }
        }
    });
    found.retain(|v, _| binds.get(v) == Some(&1));
    found
}

/// The vector local and the store that the three statements `mint` make.
fn root_mint(mint: &[Value], ops: &Ops) -> Option<(u16, u16)> {
    let of = |n: &Value, d: u32| match n.unspan() {
        Value::Call(c, args) if *c == d => args.first().and_then(var_of),
        _ => None,
    };
    let zero_at = |n: &Value, i: usize| match n.unspan() {
        Value::Call(_, args) => matches!(args.get(i).map(Value::unspan), Some(Value::Int(0))),
        _ => false,
    };
    let Value::Set(v, field) = mint[1].unspan() else {
        return None;
    };
    let store = of(&mint[0], ops.database)?;
    (of(field, ops.get_field) == Some(store)
        && zero_at(field, 1)
        && of(&mint[2], ops.set_length) == Some(store)
        && zero_at(&mint[2], 1)
        && zero_at(&mint[2], 2))
    .then_some((*v, store))
}

/// The list buffer a call fills, in `if OpRefIsNull(b) { b = null }`: its callee empties it.
fn minted_once(node: &Value, ops: &Ops) -> Option<u16> {
    let Value::If(test, mint, other) = node else {
        return None;
    };
    let (Value::Call(d, args), Value::Insert(mint)) = (test.unspan(), mint.unspan()) else {
        return None;
    };
    let (Some(v), [set]) = (args.first().and_then(var_of), mint.as_slice()) else {
        return None;
    };
    let Value::Set(w, null) = set.unspan() else {
        return None;
    };
    (*d == ops.is_null
        && v == *w
        && matches!(null.unspan(), Value::Null)
        && matches!(other.unspan(), Value::Null))
    .then_some(v)
}

/// The mint of a buffer on the first pass: it takes a fresh store.
fn first_mint(node: &Value, ops: &Ops) -> bool {
    matches!(node, Value::If(test, _, _)
        if matches!(test.unspan(), Value::Call(d, _) if *d == ops.is_null))
}

fn refills(node: &Value, looped: bool, ops: &Ops, out: &mut Vec<u16>) {
    out.extend(refilled_by(node, looped, ops));
    if first_mint(node, ops) {
        if let Value::If(_, _, other) = node {
            refills(other, looped, ops, out);
        }
        return;
    }
    let looped = looped || matches!(node, Value::Loop(_));
    node.for_each_child(&mut |c| refills(c, looped, ops, out));
}

fn rewrite(node: &mut Value, looped: bool, refilled: &[u16], ops: &Ops) {
    if let Some(v) = refilled_by(node, looped, ops).filter(|v| refilled.contains(v)) {
        let release = Value::Call(ops.free, vec![Value::Var(v)]);
        match node {
            Value::If(test, mint, _) => {
                let again = Value::Insert(vec![release, (**mint).clone()]);
                *node = v_if((**test).clone(), (**mint).clone(), again);
            }
            Value::Call(d, args) if *d == ops.clear_vector => {
                let root = var_of(&args[0]).and_then(|v| ops.roots.get(&v));
                let mint = root.map_or(&[][..], |r| &r.mint);
                *node = Value::Insert(
                    std::iter::once(release)
                        .chain(mint.iter().cloned())
                        .collect(),
                );
            }
            Value::Call(d, args) => {
                let tp = match &args[1] {
                    Value::Int(tp) if *d == ops.clear => {
                        Value::Int(tp & !i32::from(crate::keys::POOL_RESET))
                    }
                    other => other.clone(),
                };
                let mint = Value::Call(ops.database, vec![Value::Var(v), tp]);
                *node = Value::Insert(vec![release, mint]);
            }
            _ => {}
        }
        return;
    }
    if first_mint(node, ops) {
        if let Value::If(_, _, other) = node {
            rewrite(other, looped, refilled, ops);
        }
        return;
    }
    let looped = looped || matches!(node, Value::Loop(_));
    node.for_each_child_mut(&mut |c| rewrite(c, looped, refilled, ops));
}

fn var_of(n: &Value) -> Option<u16> {
    match n.unspan() {
        Value::Var(v) => Some(*v),
        _ => None,
    }
}

/// What the body does with its variables.
#[derive(Default)]
struct Uses {
    /// Those with a store of their own: released, minted or copied into as a whole.
    owners: HashSet<u16>,
    /// Those that may take a value of another: bound to one, or handed to a call that may put a
    /// reference in it.
    given: HashSet<u16>,
    /// A variable with the ones that every call bound to it was handed.
    answers: HashMap<u16, HashSet<u16>>,
}

fn uses(data: &Data, f: &Function, code: &Value, ops: &Ops) -> Uses {
    let frees = super::buffers::free_ops(data);
    let mut out = Uses::default();
    code.walk(&mut |n| match n {
        Value::Call(d, args) => {
            let whole = if *d == ops.free || *d == ops.database {
                args.first()
            } else if *d == ops.copy_record {
                args.get(1)
            } else {
                None
            };
            out.owners.extend(whole.and_then(var_of));
            if !frees.contains(d) && *d != ops.is_null && may_hand_on(data, *d, args, ops) {
                for a in args {
                    out.give(a);
                }
            }
        }
        Value::Set(v, rhs) if !matches!(rhs.unspan(), Value::Null) => {
            out.given.insert(*v);
            if holds_dbref(f.tp(*v)) {
                out.give(rhs);
            }
            let handed: HashSet<u16> = match rhs.unspan() {
                Value::Call(_, args) => args.iter().filter_map(var_of).collect(),
                _ => HashSet::default(),
            };
            out.answers
                .entry(*v)
                .and_modify(|all| all.retain(|a| handed.contains(a)))
                .or_insert(handed);
        }
        Value::CallRef(_, args) => {
            for a in args {
                out.give(a);
            }
        }
        _ => {}
    });
    out
}

impl Uses {
    fn give(&mut self, n: &Value) {
        n.walk(&mut |x| {
            if let Value::Var(v) = x {
                self.given.insert(*v);
            }
        });
    }
}

/// Can the call put a reference into a store it is handed?  Not an operation on one store, which
/// has no other to take it from, and not a null written into a reference field.
fn may_hand_on(data: &Data, d: u32, args: &[Value], ops: &Ops) -> bool {
    let def = data.def(d);
    if d == ops.set_ref {
        return !matches!(args.get(2).map(Value::unspan), Some(Value::Null));
    }
    let stores = |t: &Type| matches!(t.base(), Type::RefVar(_)) || holds_dbref(t);
    !def.name.starts_with("Op") || def.attributes.iter().filter(|a| stores(&a.typedef)).count() > 1
}

/// Can a variable of the function beside `v` and its views hold a stored reference to a record
/// type that lies in `v`'s store?  A `&` link to a place in there counts too: it outlives the pass.
fn named_outside(data: &Data, f: &Function, v: u16, uses: &Uses) -> bool {
    let lies_in = shape(data, f.tp(v)).holds;
    let held = |&w: &u16| w != v && (f.is_argument(w) || uses.given.contains(&w));
    (0..f.count()).filter(held).any(|w| {
        if !uses.owners.contains(&w) && reaches(f, w, v, uses) {
            return f.is_amp_link(w) && !f.was_loop_var(w);
        }
        let other = shape(data, f.tp(w));
        other.open || other.names.iter().any(|n| lies_in.contains(n))
    })
}

/// Does `w` name what lies in `v`'s store: by its dependencies, or as the answer of calls that
/// were handed `v` to build it in?
fn reaches(f: &Function, w: u16, v: u16, uses: &Uses) -> bool {
    let mut seen = vec![w];
    let mut at = 0;
    while at < seen.len() {
        if uses.answers.get(&seen[at]).is_some_and(|a| a.contains(&v)) {
            return true;
        }
        for d in f.tp(seen[at]).depend() {
            if d == v {
                return true;
            }
            if d < f.count() && !seen.contains(&d) {
                seen.push(d);
            }
        }
        at += 1;
    }
    false
}

fn shape(data: &Data, from: &Type) -> Shape {
    let mut out = Shape::default();
    let mut work = vec![from];
    while let Some(t) = work.pop() {
        let t = match t {
            Type::RefVar(b) | Type::Rewritten(b) | Type::Optional(b) => {
                work.push(b);
                continue;
            }
            other => other,
        };
        match t.base() {
            // A stored reference: its type carries the share marker.
            Type::Reference(d, _) if t.depend().contains(&u16::MAX) => {
                out.names.insert(*d);
            }
            Type::Vector(e, _) => work.push(e),
            Type::Tuple(ms) => work.extend(ms),
            Type::Reference(d, _)
            | Type::Enum(d, true, _)
            | Type::Sorted(d, _, _)
            | Type::Index(d, _, _)
            | Type::Hash(d, _, _)
            | Type::Radix(d, _, _)
            | Type::Trie(d, _, _) => {
                if out.holds.insert(*d) {
                    for r in std::iter::once(*d).chain(data.children_of(*d)) {
                        out.holds.insert(r);
                        work.extend(data.def(r).attributes.iter().map(|a| &a.typedef));
                    }
                }
            }
            Type::Unknown(_) | Type::Function(..) | Type::Iterator(..) => out.open = true,
            _ => {}
        }
    }
    out
}
