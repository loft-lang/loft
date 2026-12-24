// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! Which locals can hold the same store: an UPPER BOUND, per function, read at a return.
//!
//! A record local's free at a record return is guarded by store identity against the value
//! returned (`OpFreeRefIfDistinct(w, ret)`), because `w` may hold the very store handed out.
//! It can only when a reference reached both.  Each variable is the source of its own store;
//! a bind hands its target what its value yields (a block's last value, each arm of a branch);
//! the operands of one call hand each other theirs, which covers a field or element write and a
//! later read, a `&` argument and a closure's capture.  Two variables whose sources do not meet
//! never hold one store: `w`'s release is decided statically (`@FR-O-Derived`: it does not
//! transfer its store out, so it is freed at its scope end).  A function that calls itself has
//! none apart: `@FR-R-HostStore` may build every answer and every result of its self-calls in the
//! caller's one store, and admits it only while their frees stay guarded.  `LOFT_NO_STORE_FLOW=1`
//! guards every one.
//!
//! A `return` sees only the binds before it and those in a loop around it, whose next round
//! reaches it: a bind after the return reaches no path through it ([`StoreFlow::at_return`]).
//! The scan meets the returns in the order this walk does, and the `k`-th it meets is matched
//! to the walk's `k`-th only when the returned values are equal — a rewrite that rebuilt or
//! added a return before the scan leaves the function's whole flow to answer.

use super::phase::var_mentions_in;
use crate::data::Value;

/// Per variable below `count`, the variables whose store it may hold, as a bit set.  A variable
/// made after this scan has none, and [`StoreFlow::apart`] answers no for it.
#[derive(Default)]
pub(crate) struct StoreFlow {
    sources: Vec<Vec<u64>>,
    /// `(from, to, at)`: `to` may hold whatever `from` holds, from walk position `at` on (the
    /// start of the outermost loop around the bind, whose next round reaches anything in it).
    edges: Vec<(u16, u16, u32)>,
    /// The walk position: one step per bind and per loop entered.
    pos: u32,
    /// Where the outermost loop around the walk began.
    loop_start: Option<u32>,
    /// Each `return`'s value, in walk order, and the position after it.
    returns: Vec<(Value, u32)>,
}

impl StoreFlow {
    pub(crate) fn of(code: &Value, count: u16, d_nr: u32) -> StoreFlow {
        let mut flow = StoreFlow::default();
        if crate::env_once!(std::env::var_os("LOFT_NO_STORE_FLOW").is_some())
            || code.any_node(&mut |n| matches!(n.unspan(), Value::Call(d, _) if *d == d_nr))
        {
            return flow;
        }
        flow.build(code, count);
        flow
    }

    fn build(&mut self, code: &Value, count: u16) {
        self.sources = vec![Vec::new(); count as usize];
        self.statement(code);
        self.sources = self.reach(u32::MAX);
    }

    /// The sources over the binds a point at walk position `before` sees: each variable starts
    /// as the source of its own store.
    fn reach(&self, before: u32) -> Vec<Vec<u64>> {
        let count = self.sources.len();
        let words = count.div_ceil(64);
        let mut sources: Vec<Vec<u64>> = (0..count)
            .map(|v| {
                let mut set = vec![0u64; words];
                set[v / 64] |= 1 << (v % 64);
                set
            })
            .collect();
        let mut changed = true;
        while changed {
            changed = false;
            for &(from, to, at) in &self.edges {
                if from == to || at >= before {
                    continue;
                }
                for i in 0..words {
                    let add = sources[from as usize][i] & !sources[to as usize][i];
                    if add != 0 {
                        sources[to as usize][i] |= add;
                        changed = true;
                    }
                }
            }
        }
        sources
    }

    /// The flow at the `k`-th `return` the scan meets, whose value is `val`: only the binds
    /// before it, or in a loop around it, reach it.  `None` where the walk's `k`-th return has
    /// another value or there is none, and the whole function's flow answers instead.
    pub(crate) fn at_return(&self, k: usize, val: &Value) -> Option<StoreFlow> {
        let (walked, before) = self.returns.get(k)?;
        if walked != val {
            return None;
        }
        Some(StoreFlow {
            sources: self.reach(*before),
            ..StoreFlow::default()
        })
    }

    fn statement(&mut self, node: &Value) {
        match node.unspan() {
            Value::Block(bl) => {
                for op in &bl.operators {
                    self.statement(op);
                }
            }
            Value::Loop(bl) => {
                let outer = self.loop_start;
                if outer.is_none() {
                    self.loop_start = Some(self.pos);
                }
                self.pos += 1;
                for op in &bl.operators {
                    self.statement(op);
                }
                self.loop_start = outer;
            }
            Value::Insert(ops) => {
                for op in ops {
                    self.statement(op);
                }
            }
            Value::If(cond, then, other) => {
                self.statement(cond);
                self.statement(then);
                self.statement(other);
            }
            Value::Set(x, val) | Value::TuplePut(x, _, val) => {
                for y in self.value(val) {
                    self.flow(y, *x);
                }
            }
            _ => {
                self.value(node);
            }
        }
    }

    /// The variables whose store `node` can yield.  A block yields its last value that is not a
    /// line marker, after its statements; a branch yields either arm; a `return`, `break`,
    /// `continue` or loop yields nothing here (a return's value leaves the function).  A call's
    /// operands hand each other what they yield, and the call yields all of it.  Any other node
    /// yields every variable it names, and they hand each other theirs.
    fn value(&mut self, node: &Value) -> Vec<u16> {
        match node.unspan() {
            Value::Block(bl) => self.list_value(&bl.operators),
            Value::Insert(ops) => self.list_value(ops),
            Value::If(cond, then, other) => {
                self.statement(cond);
                let mut out = self.value(then);
                out.extend(self.value(other));
                out
            }
            Value::Var(v) => vec![*v],
            Value::Return(val) => {
                let at = self.returns.len();
                self.returns.push(((**val).clone(), 0));
                self.value(val);
                self.returns[at].1 = self.pos;
                Vec::new()
            }
            Value::Loop(_) | Value::Set(..) | Value::TuplePut(..) => {
                self.statement(node);
                Vec::new()
            }
            Value::Break(_) | Value::Continue(_) => Vec::new(),
            Value::Call(_, args) => {
                let mut out = Vec::new();
                for a in args {
                    out.extend(self.value(a));
                }
                self.merge(&out);
                out
            }
            Value::CallRef(c, args) => {
                let mut out = vec![*c];
                for a in args {
                    out.extend(self.value(a));
                }
                self.merge(&out);
                out
            }
            _ => {
                let out: Vec<u16> = var_mentions_in(node).into_keys().collect();
                self.merge(&out);
                out
            }
        }
    }

    fn list_value(&mut self, ops: &[Value]) -> Vec<u16> {
        let last = ops
            .iter()
            .rposition(|op| !matches!(op.unspan(), Value::Line(_)));
        for (i, op) in ops.iter().enumerate() {
            if Some(i) != last {
                self.statement(op);
            }
        }
        last.map_or_else(Vec::new, |i| self.value(&ops[i]))
    }

    fn flow(&mut self, from: u16, to: u16) {
        if (from as usize) < self.sources.len() && (to as usize) < self.sources.len() {
            let at = self.loop_start.unwrap_or(self.pos);
            self.edges.push((from, to, at));
            self.pos += 1;
        }
    }

    fn merge(&mut self, named: &[u16]) {
        for w in named.windows(2) {
            self.flow(w[0], w[1]);
            self.flow(w[1], w[0]);
        }
    }

    /// No store can reach both `w` and the value `node` hands up: `w` is apart from every
    /// variable it can yield (see [`StoreFlow::value`]; a call yields every operand, since it may
    /// answer one).  How a hoisted `__ret_N`, made after the scan, is asked about.
    pub(crate) fn apart_from(&self, w: u16, node: &Value) -> bool {
        fn yields(node: &Value, out: &mut Vec<u16>) {
            match node.unspan() {
                Value::Block(bl) => {
                    if let Some(last) = bl
                        .operators
                        .iter()
                        .rev()
                        .find(|op| !matches!(op.unspan(), Value::Line(_)))
                    {
                        yields(last, out);
                    }
                }
                Value::Insert(ops) => {
                    if let Some(last) = ops
                        .iter()
                        .rev()
                        .find(|op| !matches!(op.unspan(), Value::Line(_)))
                    {
                        yields(last, out);
                    }
                }
                Value::If(_, then, other) => {
                    yields(then, out);
                    yields(other, out);
                }
                Value::Var(v) => out.push(*v),
                Value::Return(_) | Value::Break(_) | Value::Continue(_) | Value::Loop(_) => {}
                Value::Set(..) | Value::TuplePut(..) => {}
                Value::Call(_, args) => {
                    for a in args {
                        yields(a, out);
                    }
                }
                _ => out.extend(var_mentions_in(node).into_keys()),
            }
        }
        let mut out = Vec::new();
        yields(node, &mut out);
        out.iter().all(|&v| self.apart(w, v))
    }

    /// No store can reach both `a` and `b`.  No for a variable the scan did not see — a
    /// temporary the scope pass made may hold either.
    pub(crate) fn apart(&self, a: u16, b: u16) -> bool {
        let (Some(sa), Some(sb)) = (self.sources.get(a as usize), self.sources.get(b as usize))
        else {
            return false;
        };
        sa.iter().zip(sb).all(|(x, y)| x & y == 0)
    }
}
