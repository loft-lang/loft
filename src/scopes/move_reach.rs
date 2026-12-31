// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! Does the store of a local always run once its build has begun?  A move builds the local in
//! the place its last use stores it in, so the place is written where the build stands: a store
//! under an `if` that is not taken, or behind a `break`, `continue` or `return`, would be made
//! all the same (`@FR-R-MoveLast`, `@FR-E-Asgn`).  One question for every move rewrite.
//!
//! The same walk asks `move_seen` whether anything reads the place between the two.

use super::move_seen::Places;
use crate::data::Value;
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};

/// The operator that mints a record, the copy that ends a source's life, and which argument of
/// that copy is the source.
#[derive(Clone, Copy)]
pub(super) struct Store {
    pub(super) mint: u32,
    pub(super) op: u32,
    pub(super) src_arg: usize,
}

/// What a walk of one function's code found about the sources asked for.
#[derive(Default)]
pub(super) struct Reach {
    /// The store stands in another arm or loop than the build.
    pub(super) apart: HashSet<u16>,
    /// A `break` or `continue` stands between the build and the store.
    pub(super) jumped: HashSet<u16>,
    /// A `return` stands between them.
    pub(super) returned: HashSet<u16>,
    /// Something reads the place between them.
    seen: HashSet<u16>,
}

/// A source whose build has begun and whose store has not run yet.
struct Open {
    src: u16,
    /// The loops around the build.
    loops: usize,
    /// The arms and loops around the build.
    regions: usize,
}

struct Walk<'a> {
    sources: &'a HashSet<u16>,
    store: Store,
    places: Option<&'a Places<'a>>,
    /// The loops around the node at hand, and all regions: a loop, an arm, a part that may run
    /// any number of times.
    loops: usize,
    regions: usize,
    open: Vec<Open>,
    found: Reach,
}

/// Walk `code` in the order it runs, for the sources whose life `store` ends.
pub(super) fn reach(code: &[Value], sources: &HashSet<u16>, store: Store) -> Reach {
    walk(code, sources, store, None)
}

fn walk(code: &[Value], sources: &HashSet<u16>, store: Store, places: Option<&Places>) -> Reach {
    let mut walk = Walk {
        sources,
        store,
        places,
        loops: 0,
        regions: 0,
        open: Vec::new(),
        found: Reach::default(),
    };
    if !sources.is_empty() {
        for n in code {
            walk.node(n);
        }
        walk.close_to(None);
    }
    walk.found
}

/// [`reach`] for a source stored in a place that others see: any way out counts.
pub(super) fn not_always_stored(
    code: &[Value],
    sources: &HashSet<u16>,
    store: Store,
) -> HashSet<u16> {
    always(walk(code, sources, store, None))
}

/// The sources that may not be built in their place: the store does not always run once the
/// build has begun, or something reads the place in between.
pub(super) fn not_built_in_place(
    code: &Value,
    sources: &HashSet<u16>,
    store: Store,
    places: &Places,
) -> HashSet<u16> {
    always(walk(
        std::slice::from_ref(code),
        sources,
        store,
        Some(places),
    ))
}

fn always(mut found: Reach) -> HashSet<u16> {
    found.apart.extend(found.jumped);
    found.apart.extend(found.returned);
    found.apart.extend(found.seen);
    found.apart
}

/// How often each variable is named in `node`, an empty bind (`v = null`) aside.
pub(super) fn count_names(node: &Value, out: &mut HashMap<u16, usize>) {
    match node.unspan() {
        Value::Set(_, to) if matches!(to.unspan(), Value::Null) => return,
        Value::Var(v)
        | Value::Set(v, _)
        | Value::CallRef(v, _)
        | Value::TupleGet(v, _)
        | Value::TuplePut(v, _, _)
        | Value::FnRef(_, v, _) => *out.entry(*v).or_default() += 1,
        _ => {}
    }
    node.unspan().for_each_child(&mut |c| count_names(c, out));
}

impl Walk<'_> {
    fn node(&mut self, node: &Value) {
        let node = node.unspan();
        if self.reads(node) {
            return;
        }
        match node {
            Value::If(when, yes, no) => {
                self.node(when);
                for arm in [yes, no] {
                    self.region(|w| w.node(arm));
                }
            }
            Value::Loop(b) => {
                self.loops += 1;
                self.region(|w| b.operators.iter().for_each(|o| w.node(o)));
                self.loops -= 1;
            }
            Value::Parallel(_) | Value::Iter(..) => {
                self.region(|w| node.for_each_child(&mut |c| w.node(c)));
            }
            Value::Return(_) => {
                node.for_each_child(&mut |c| self.node(c));
                let open = self.open.iter().map(|o| o.src);
                self.found.returned.extend(open);
            }
            Value::Break(level) | Value::Continue(level) => {
                let ends = self.loops.saturating_sub(usize::from(*level));
                let open = self.open.iter().filter(|o| ends <= o.loops).map(|o| o.src);
                self.found.jumped.extend(open);
            }
            Value::Set(v, to) => {
                self.node(to);
                if !matches!(to.unspan(), Value::Null) {
                    self.begin(*v);
                }
            }
            Value::Call(op, args) => self.call(*op, args),
            _ => node.for_each_child(&mut |c| self.node(c)),
        }
    }

    /// Note the sources whose place `node` reads.  `true` where `node` is a place, all of it
    /// walked.
    fn reads(&mut self, node: &Value) -> bool {
        let Some(places) = self.places.filter(|_| !self.open.is_empty()) else {
            return false;
        };
        let open = self.open.iter().map(|o| o.src);
        let Some((root, steps, side)) = places.read(node) else {
            self.found
                .seen
                .extend(open.filter(|s| places.reaches(*s, node)));
            return false;
        };
        self.found
            .seen
            .extend(open.filter(|s| places.shows(*s, root, &steps)));
        for n in side {
            self.node(n);
        }
        true
    }

    /// The mint of a source begins its build, its store ends it.
    fn call(&mut self, op: u32, args: &[Value]) {
        let var = |at: usize| match args.get(at).map(Value::unspan) {
            Some(Value::Var(v)) => Some(*v),
            _ => None,
        };
        let stored = (op == self.store.op)
            .then(|| var(self.store.src_arg))
            .flatten();
        if op == self.store.mint
            && let Some(v) = var(0)
        {
            self.begin(v);
        }
        // (The store names the place itself, and reads nothing of it.)
        if let Some(src) = stored
            && let Some(at) = self.open.iter().position(|o| o.src == src)
        {
            let open = self.open.remove(at);
            if open.regions != self.regions {
                self.found.apart.insert(src);
            }
        }
        for a in args {
            self.node(a);
        }
    }

    fn begin(&mut self, src: u16) {
        if self.sources.contains(&src) {
            self.open.retain(|o| o.src != src);
            self.open.push(Open {
                src,
                loops: self.loops,
                regions: self.regions,
            });
        }
    }

    /// A part of the code that does not run exactly once with what stands around it: a source
    /// begun in it and not stored in it is stored somewhere else, if at all.
    fn region(&mut self, inside: impl FnOnce(&mut Self)) {
        let around = self.regions;
        self.regions += 1;
        inside(self);
        self.regions = around;
        self.close_to(Some(around));
    }

    fn close_to(&mut self, around: Option<usize>) {
        let apart = &mut self.found.apart;
        self.open.retain(|o| {
            let ended = around.is_none_or(|depth| o.regions > depth);
            if ended {
                apart.insert(o.src);
            }
            !ended
        });
    }
}
