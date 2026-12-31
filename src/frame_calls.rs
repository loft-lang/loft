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
            let callee_body = data.body(*d);
            let name = callee.name();
            if is_store_entry(name) {
                return false;
            }
            // A free overload member (`f_…`) is a free function in all but its key.
            name.starts_with("n_")
                || callee.is_free_overload()
                || ((name.starts_with("t_") || callee.is_instance())
                    && (*callee_body.code() != Value::Null || data.bodied_elsewhere.contains(d)))
        }
        Value::CallRef(..) | Value::Parallel(..) | Value::Yield(..) => true,
        _ => false,
    })
}

/// The strongly connected components of a whole graph of nodes `0..n` (`edges` names a node's
/// edges; an edge past `n` leads nowhere), callees first: every node a component reaches
/// outside itself is in an earlier one.  Each component's members are in increasing order.
/// One walk over every root: a node an earlier root reached is indexed and off the stack, so
/// it is neither entered nor listed again.
pub fn sccs_of_all<'a>(n: u32, edges: &dyn Fn(u32) -> &'a [u32]) -> Groups {
    // Tarjan's walk as in [`Components`], but over the dense numbers `0..n`: its state is
    // indexed by node, an edge list is borrowed, and the components share one member list —
    // a compile asks this of every definition, and a component is nearly always one function.
    const UNSEEN: u32 = u32::MAX;
    let len = n as usize;
    let mut index = vec![UNSEEN; len];
    let mut low = vec![0u32; len];
    let mut on_stack = vec![false; len];
    let mut stack: Vec<u32> = Vec::new();
    let mut work: Vec<(u32, usize)> = Vec::new();
    let mut groups = Groups {
        members: Vec::with_capacity(len),
        ends: Vec::new(),
    };
    let mut next = 0u32;
    macro_rules! enter {
        ($v:expr) => {{
            let v: u32 = $v;
            index[v as usize] = next;
            low[v as usize] = next;
            next += 1;
            stack.push(v);
            on_stack[v as usize] = true;
            work.push((v, 0));
        }};
    }
    for root in 0..n {
        if index[root as usize] != UNSEEN {
            continue;
        }
        enter!(root);
        while let Some(top) = work.last_mut() {
            let v = top.0 as usize;
            let out = edges(top.0);
            if top.1 < out.len() {
                let w = out[top.1];
                top.1 += 1;
                if w >= n {
                    continue;
                }
                if index[w as usize] == UNSEEN {
                    enter!(w);
                } else if on_stack[w as usize] {
                    low[v] = low[v].min(index[w as usize]);
                }
                continue;
            }
            work.pop();
            if let Some(&(parent, _)) = work.last() {
                let parent = parent as usize;
                low[parent] = low[parent].min(low[v]);
            }
            if low[v] == index[v] {
                let start = groups.members.len();
                while let Some(w) = stack.pop() {
                    on_stack[w as usize] = false;
                    groups.members.push(w);
                    if w as usize == v {
                        break;
                    }
                }
                groups.members[start..].sort_unstable();
                groups.ends.push(groups.members.len() as u32);
            }
        }
    }
    groups
}

/// The components [`sccs_of_all`] answers, callees first, read as slices of one member list.
pub struct Groups {
    members: Vec<u32>,
    /// Where each component's members end in `members`.
    ends: Vec<u32>,
}

impl Groups {
    /// Each component's members, in increasing order; components callees first.
    pub fn iter(&self) -> impl Iterator<Item = &[u32]> {
        let mut start = 0usize;
        self.ends.iter().map(move |&end| {
            let group = &self.members[start..end as usize];
            start = end as usize;
            group
        })
    }

    /// Hand each component's members to `f`, which may reorder them in place.
    pub fn each_mut(&mut self, mut f: impl FnMut(&mut [u32])) {
        let mut start = 0usize;
        for &end in &self.ends {
            f(&mut self.members[start..end as usize]);
            start = end as usize;
        }
    }

    /// Every member, component after component.
    #[must_use]
    pub fn into_members(self) -> Vec<u32> {
        self.members
    }
}

/// The strongly connected components of the call graph reachable from `root` (`callees` names a
/// function's edges), in reverse topological order — every component after the ones it calls.
/// A function `known` answers already is a leaf: neither entered nor listed.
pub(crate) fn call_sccs(
    root: u32,
    callees: &dyn Fn(u32) -> Vec<u32>,
    known: &dyn Fn(u32) -> bool,
) -> Vec<Vec<u32>> {
    let mut walk = Components::default();
    walk.from(root, callees, known);
    walk.out
}

/// Tarjan's algorithm, iterative, so a deep call chain needs no deep Rust stack.  Its state
/// outlives one root, so a walk over many allocates once.
#[derive(Default)]
struct Components {
    index: HashMap<u32, usize>,
    low: HashMap<u32, usize>,
    on_stack: HashSet<u32>,
    stack: Vec<u32>,
    /// A node being walked, its edges, and the next edge to follow.
    work: Vec<(u32, Vec<u32>, usize)>,
    out: Vec<Vec<u32>>,
}

impl Components {
    fn enter(&mut self, v: u32, edges: Vec<u32>) {
        let n = self.index.len();
        self.index.insert(v, n);
        self.low.insert(v, n);
        self.stack.push(v);
        self.on_stack.insert(v);
        self.work.push((v, edges, 0));
    }

    /// Add the components reachable from `root` that no earlier root reached.
    fn from(&mut self, root: u32, callees: &dyn Fn(u32) -> Vec<u32>, known: &dyn Fn(u32) -> bool) {
        if known(root) || self.index.contains_key(&root) {
            return;
        }
        self.enter(root, callees(root));
        while let Some(top) = self.work.last_mut() {
            let v = top.0;
            if top.2 < top.1.len() {
                let w = top.1[top.2];
                top.2 += 1;
                if known(w) {
                    continue;
                }
                if let Some(&wi) = self.index.get(&w) {
                    if self.on_stack.contains(&w) {
                        let lv = self.low[&v].min(wi);
                        self.low.insert(v, lv);
                    }
                } else {
                    self.enter(w, callees(w));
                }
                continue;
            }
            self.work.pop();
            if let Some(parent) = self.work.last() {
                let lp = self.low[&parent.0].min(self.low[&v]);
                self.low.insert(parent.0, lp);
            }
            if self.low[&v] == self.index[&v] {
                let mut scc = Vec::new();
                while let Some(w) = self.stack.pop() {
                    self.on_stack.remove(&w);
                    scc.push(w);
                    if w == v {
                        break;
                    }
                }
                self.out.push(scc);
            }
        }
    }
}
