// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapOwn` (loft#3137) — in a loop, a captured local lives as long as what holds the closure.
//!
//! A closure held by a local of the pass ends with the pass, so its record borrows what it captured.
//! A captured local of a deeper block ends with that block, ahead of the closure:
//!
//! `for … { k = f0; if c { q = D { … }; k = fn() { q.n }; } k() }` reads a released `q`.
//!
//! So `q` is declared where `k` is: both end with the pass, and `q` is still filled in the block.
//! Where a loop lies between the two, the closure's record owns, and nothing is moved.

use super::loop_names::mentioned;
use crate::data::{Data, Type, Value};
use crate::fxhash::FxHashMap as HashMap;
use crate::variables::Function;

/// Declare each captured local of a loop's inner block where the local that holds the closure is,
/// in the bodies `fresh` names.
pub(super) fn declare_with_holder(data: &mut Data, fresh: &[u32]) {
    if !crate::keys::capture_span() {
        return;
    }
    for &d in fresh {
        let vars = &data.def(d).variables;
        if !(0..vars.count()).any(|v| vars.is_captured(v))
            || !captures_in_loop(data.def(d).code(), false, data.def_nr("OpSetDbRef"))
        {
            continue;
        }
        let mut code = std::mem::replace(&mut data.definitions[d as usize].code, Value::Null);
        let vars = &data.def(d).variables;
        // A closure may hold another: each round moves what one of them holds a step out.
        let mut moved = true;
        while moved {
            let all = mentions(&code);
            moved = declare(&mut code, None, &all, vars, data);
        }
        data.definitions[d as usize].code = code;
    }
}

/// Does a loop of `n` hand a store to a closure's record?
fn captures_in_loop(n: &Value, in_loop: bool, into: u32) -> bool {
    let n = n.unspan();
    if in_loop && matches!(n, Value::Call(d, _) if *d == into) {
        return true;
    }
    let in_loop = in_loop || matches!(n, Value::Loop(_));
    let mut found = false;
    n.for_each_child(&mut |c| found = found || captures_in_loop(c, in_loop, into));
    found
}

/// How often `n` names each local.
fn mentions(n: &Value) -> HashMap<u16, usize> {
    let mut out = HashMap::default();
    n.walk(&mut |c| {
        if let Some(v) = mentioned(c.unspan()) {
            *out.entry(v).or_insert(0) += 1;
        }
    });
    out
}

/// Declare the first local that must live longer, in the innermost list of `n` that can: `true`
/// where one was.  `all` counts the whole body's mentions, `pass` the innermost loop's.
fn declare(
    n: &mut Value,
    pass: Option<&HashMap<u16, usize>>,
    all: &HashMap<u16, usize>,
    vars: &Function,
    data: &Data,
) -> bool {
    let n = n.unspan_mut();
    let own = matches!(n, Value::Loop(_)).then(|| mentions(n));
    let pass = own.as_ref().or(pass);
    let mut done = false;
    n.for_each_child_mut(&mut |c| done = done || declare(c, pass, all, vars, data));
    let Some(pass) = pass.filter(|_| !done) else {
        return done;
    };
    let (Value::Block(bl) | Value::Loop(bl)) = n else {
        return false;
    };
    let ops = &mut bl.operators;
    let list: Vec<HashMap<u16, usize>> = ops.iter().map(mentions).collect();
    let found = (0..ops.len()).find_map(|i| {
        // A holder of the pass that another statement of this list names.
        let outlives = |k: u16| {
            pass.get(&k) == all.get(&k)
                && list
                    .iter()
                    .enumerate()
                    .any(|(j, m)| j != i && m.contains_key(&k))
        };
        outlived(&ops[i], &list[i], all, &outlives, vars, data).map(|q| (i, q))
    });
    if let Some((i, q)) = found {
        // A record literal starts with the null that declares it: that one moves.
        undeclare(&mut ops[i], q);
        ops.insert(i, Value::Set(q, Box::new(Value::Null)));
    }
    found.is_some()
}

/// Take the null that declares `q` out of the list in `n` whose first mention of `q` it is: `true`
/// once the first mention is found, whatever it was.
fn undeclare(n: &mut Value, q: u16) -> bool {
    let n = n.unspan_mut();
    let list = match n {
        Value::Block(bl) => Some(&mut bl.operators),
        Value::Insert(ops) => Some(ops),
        _ => None,
    };
    if let Some(ops) = list
        && let Some(i) = ops.iter().position(|op| mentions(op).contains_key(&q))
        && let Value::Set(v, value) = ops[i].unspan()
        && *v == q
        && matches!(value.unspan(), Value::Null)
    {
        ops.remove(i);
        return true;
    }
    if mentioned(n) == Some(q) {
        return true;
    }
    let mut found = false;
    n.for_each_child_mut(&mut |c| found = found || undeclare(c, q));
    found
}

/// The local that only statement `op` names, in a list below it, where a closure over it is bound
/// to a local that `outlives` that list.  `here` counts the mentions in `op`.
fn outlived(
    op: &Value,
    here: &HashMap<u16, usize>,
    all: &HashMap<u16, usize>,
    outlives: &impl Fn(u16) -> bool,
    vars: &Function,
    data: &Data,
) -> Option<u16> {
    let only_here = |v: u16| here.get(&v) == all.get(&v);
    let mut held = Vec::new();
    below(op, true, &mut |holder, value| {
        if outlives(holder) {
            held_by(value, vars, data, &mut held);
        }
    });
    held.into_iter()
        .find(|&q| only_here(q) && !vars.is_argument(q) && !vars.is_compiler_generated(q))
}

/// Each bind of a local in a list below statement `n`, up to the next loop: that one ends what its
/// own pass declares.
fn below(n: &Value, top: bool, found: &mut impl FnMut(u16, &Value)) {
    let n = n.unspan();
    if matches!(n, Value::Loop(_)) {
        return;
    }
    if let Value::Set(holder, value) = n
        && !top
    {
        found(*holder, value);
    }
    n.for_each_child(&mut |c| below(c, false, found));
}

/// The locals whose store the closure `value` answers may read: what a record built in it
/// captures, and each function value it names.
fn held_by(value: &Value, vars: &Function, data: &Data, out: &mut Vec<u16>) {
    let into = data.def_nr("OpSetDbRef");
    let is_fn = |v: u16| matches!(vars.tp(v).base(), Type::Function(..));
    value.walk(&mut |n| match n.unspan() {
        Value::Call(d, args) if *d == into => {
            if let Some(Value::Var(q)) = args.get(2).map(Value::unspan)
                && owns_a_store(vars.tp(*q), data)
            {
                out.push(*q);
            }
        }
        Value::Var(v) | Value::FnRefDnr(v) if is_fn(*v) => out.push(*v),
        _ => {}
    });
}

/// Is a local of type `tp` released where its block ends?  The backing of a vector whose elements
/// run no hook is the function's.
fn owns_a_store(tp: &Type, data: &Data) -> bool {
    !matches!(tp.base(), Type::Vector(..)) || data.type_owns_droppable_anywhere(tp)
}
