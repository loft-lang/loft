// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I64 — Bytecode compiler (IR to bytecode): the analyses every backend asks

//! Which IR makes a FRAME: the call-site line a compiled target records asks it.  Here, in
//! `opt`, beside the analyses every backend reads, with the call graph's strongly connected
//! components the per-file build and the work-buffer analysis read.

use std::collections::{HashMap, HashSet};

use crate::data::{Data, Value};

/// `@FR-R-KeyedEntry`'s probe (`keyed_entry_ints` / `_text`), the IR's form of a keyed
/// insert: a store call that finds or files one entry and calls no loft code — no FRAME, as
/// the claim and file it replaces were none.
#[must_use]
pub fn is_store_entry(name: &str) -> bool {
    matches!(name, "n_keyed_entry_ints" | "n_keyed_entry_text")
}

/// Does `code` make a call that can enter a frame — a user function, a method or free
/// overload with a loft body, a fn-ref, `parallel` or a `yield`?
///
/// A statement that makes one first records the line it calls from (`loft_frame_site`,
/// loft#1753).
#[must_use]
pub fn calls_a_frame(data: &Data, code: &Value) -> bool {
    code.any_node(&mut |v| match v {
        Value::Call(d, _) => {
            let callee = data.def(*d);
            let name = callee.name();
            if is_store_entry(name) {
                return false;
            }
            // A free overload member (`f_…`) is a free function in all but its key.
            name.starts_with("n_")
                || callee.is_free_overload()
                || ((name.starts_with("t_") || callee.is_instance())
                    && (*callee.code() != Value::Null || data.bodied_elsewhere.contains(d)))
        }
        Value::CallRef(..) | Value::Parallel(..) | Value::Yield(..) => true,
        _ => false,
    })
}

/// The strongly connected components of a whole graph of nodes `0..n` (`edges` names a node's
/// edges; an edge past `n` leads nowhere), callees first: every node a component reaches
/// outside itself is in an earlier one.  Each component's members are in increasing order.
/// [`call_sccs`] from each node no earlier component holds.
pub fn sccs_of_all(n: u32, edges: &dyn Fn(u32) -> Vec<u32>) -> Vec<Vec<u32>> {
    let listed = std::cell::RefCell::new(vec![false; n as usize]);
    let mut out = Vec::new();
    for root in 0..n {
        if listed.borrow()[root as usize] {
            continue;
        }
        let found = call_sccs(root, edges, &|d| d >= n || listed.borrow()[d as usize]);
        for mut group in found {
            for &m in &group {
                listed.borrow_mut()[m as usize] = true;
            }
            group.sort_unstable();
            out.push(group);
        }
    }
    out
}

/// The strongly connected components of the call graph reachable from `root` (`callees` names a
/// function's edges), in reverse topological order — every component after the ones it calls.
/// A function `known` answers already is a leaf: neither entered nor listed.  Tarjan's
/// algorithm, iterative, so a deep call chain needs no deep Rust stack.
pub(crate) fn call_sccs(
    root: u32,
    callees: &dyn Fn(u32) -> Vec<u32>,
    known: &dyn Fn(u32) -> bool,
) -> Vec<Vec<u32>> {
    let mut out: Vec<Vec<u32>> = Vec::new();
    if known(root) {
        return out;
    }
    let mut index: HashMap<u32, usize> = HashMap::new();
    let mut low: HashMap<u32, usize> = HashMap::new();
    let mut on_stack: HashSet<u32> = HashSet::new();
    let mut stack: Vec<u32> = Vec::new();
    let mut work: Vec<(u32, Vec<u32>, usize)> = Vec::new();
    let enter = |v: u32,
                 index: &mut HashMap<u32, usize>,
                 low: &mut HashMap<u32, usize>,
                 stack: &mut Vec<u32>,
                 on_stack: &mut HashSet<u32>,
                 work: &mut Vec<(u32, Vec<u32>, usize)>| {
        let n = index.len();
        index.insert(v, n);
        low.insert(v, n);
        stack.push(v);
        on_stack.insert(v);
        work.push((v, callees(v), 0));
    };
    enter(
        root,
        &mut index,
        &mut low,
        &mut stack,
        &mut on_stack,
        &mut work,
    );
    while let Some(top) = work.last_mut() {
        let v = top.0;
        if top.2 < top.1.len() {
            let w = top.1[top.2];
            top.2 += 1;
            if known(w) {
                continue;
            }
            if let Some(&wi) = index.get(&w) {
                if on_stack.contains(&w) {
                    let lv = low[&v].min(wi);
                    low.insert(v, lv);
                }
            } else {
                enter(
                    w,
                    &mut index,
                    &mut low,
                    &mut stack,
                    &mut on_stack,
                    &mut work,
                );
            }
            continue;
        }
        work.pop();
        if let Some(parent) = work.last() {
            let lp = low[&parent.0].min(low[&v]);
            low.insert(parent.0, lp);
        }
        if low[&v] == index[&v] {
            let mut scc = Vec::new();
            while let Some(w) = stack.pop() {
                on_stack.remove(&w);
                scc.push(w);
                if w == v {
                    break;
                }
            }
            out.push(scc);
        }
    }
    out
}
