// Copyright (c) 2022-2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! @C190 (`@FR-I-Item`, `@FR-B-Disturb`) — a removal PROVED to lie after a walk's current
//! element.
//!
//! A removal renumbers the positions after the one it removes (`(B-Disturb)`), so the element
//! a walk gave last is not moved by a removal at a later position: its loop variable stays a
//! view of it, and a write through it lands.  The index of a removal is a run-time value, so
//! the walk copies the loop variable at any removal (`(I-Item)`) — unless the compiler can see
//! the removal lies after it: a removal `v.remove(k)` that runs only where a condition
//! `x#index < k` held, neither `k` nor `x#index` written since (`while k > e#index { …
//! v.remove(k) … k -= 1 }`).  Everything else keeps the copy: no state is kept or tested at
//! run time.

use crate::data::{Data, Value};
use crate::scopes::places::named_place_depth;
use std::collections::{HashMap, HashSet};

/// The removals of one function proved to lie after a walk's current element.
#[derive(Default)]
pub(super) struct ProvenRemovals {
    /// Each proved `OpRemoveVector` node (by address: the walk reads the same tree), with the
    /// walk index `ix` its proof compares against.
    at: HashMap<*const Value, u16>,
    /// A walk index `ix` → the expression its walk walks (`_vector_1 = v` gives `v`).
    walked: HashMap<u16, Value>,
    /// A walk index `ix` → the loop variables that hold the element read at it.
    loop_views: HashMap<u16, Vec<u16>>,
    /// The calls of `walk follow call` blocks, each with the walk indices moved beside it.
    calls: HashMap<*const Value, Vec<u16>>,
}

/// The vector variable `tail` reads the element at index `ix` of (`OpGetVectorNullable(v, _,
/// ix)`, under a scalar read of it or not).
/// The argument position of the index in a read of a vector's element, in either spelling: in
/// line (`OpGetVector…(v, size, i)`, the index third) or a LINKED record type, stored by pointer
/// (`OpVectorRef…(v, i)`, the index second).  `None` for any other operator.
fn element_read_index_at(data: &Data, d: u32) -> Option<usize> {
    match data.def(d).name() {
        "OpGetVectorNullable" | "OpGetVector" => Some(2),
        "OpVectorRefNullable" | "OpVectorRef" => Some(1),
        _ => None,
    }
}

fn plain_read_vector(tail: Option<&Value>, ix: u16, data: &Data) -> Option<u16> {
    let mut found = None;
    tail?.walk(&mut |n| {
        if found.is_none()
            && let Value::Call(d, args) = n
            && let Some(at) = element_read_index_at(data, *d)
            && matches!(args.get(at).map(Value::unspan), Some(Value::Var(i)) if *i == ix)
            && let Some(Value::Var(v)) = args.first().map(Value::unspan)
        {
            found = Some(*v);
        }
    });
    found
}

impl ProvenRemovals {
    /// Read `code` once.  Empty — and free — for a function without a walk.
    pub(super) fn of(code: &Value, data: &Data) -> Self {
        let mut out = ProvenRemovals::default();
        if crate::env_once!(std::env::var_os("LOFT_NO_INDEX_PROOF").is_some()) {
            return out;
        }
        let mut sources: HashMap<u16, Value> = HashMap::new();
        let mut steps: Vec<(u16, u16)> = Vec::new();
        let mut cursors: Vec<(u16, u16)> = Vec::new();
        let mut copies: Vec<(u16, u16)> = Vec::new();
        code.walk(&mut |n| {
            // @PLN241 P1b step b — a plain walk that follows its moves without the table steps
            // its index in its `iter next` header and reads the element at it there.
            if let Value::Block(bl) = n
                && bl.name == "iter next"
                && let Some(Value::Set(ix, _)) = bl.operators.first().map(Value::unspan)
                && let Some(vec) = plain_read_vector(bl.operators.last(), *ix, data)
            {
                steps.push((*ix, vec));
                return;
            }
            let Value::Set(v, rhs) = n else { return };
            match rhs.tail().unspan() {
                Value::Call(d, args) if data.def(*d).name() == "OpWalkStep" => {
                    if let Some(Value::Var(vec)) = args.first().map(Value::unspan) {
                        steps.push((*v, *vec));
                    }
                }
                // The cursor's read, in either spelling (`element_read_index_at`).
                Value::Call(d, args) if let Some(at) = element_read_index_at(data, *d) => {
                    if let Some(Value::Var(ix)) = args.get(at).map(Value::unspan) {
                        cursors.push((*v, *ix));
                    }
                }
                Value::Var(src) => {
                    copies.push((*v, *src));
                    sources.insert(*v, Value::Var(*src));
                }
                other => {
                    sources.insert(*v, other.clone());
                }
            }
        });
        if steps.is_empty() {
            return out;
        }
        for (ix, vec) in steps {
            if let Some(src) = sources.get(&vec) {
                out.walked.insert(ix, src.clone());
            }
        }
        for (cur, ix) in cursors {
            if !out.walked.contains_key(&ix) {
                continue;
            }
            let views = out.loop_views.entry(ix).or_default();
            views.push(cur);
            views.extend(copies.iter().filter(|(_, s)| *s == cur).map(|(v, _)| *v));
        }
        if out.loop_views.is_empty() {
            return out;
        }
        let ixs: HashSet<u16> = out.walked.keys().copied().collect();
        followed_moves(code, data, &ixs, &mut out.at);
        followed_calls(code, &ixs, &mut out.calls);
        let mut live = Vec::new();
        Prover {
            data,
            ixs: &ixs,
            at: &mut out.at,
        }
        .walk(code, &mut live);
        out
    }

    /// `@FR-I-Item` — the loop variables the calls in `stmt` leave naming their element: every
    /// call that `moves` admits is one the parser followed for them (`walk_call_follow`), and
    /// the loop variable is read again behind it.
    pub(super) fn spared_by_calls(&self, stmt: &Value, moves: &dyn Fn(&Value) -> bool) -> Vec<u16> {
        if self.calls.is_empty() {
            return Vec::new();
        }
        let mut kept: Option<Vec<u16>> = None;
        stmt.walk(&mut |n| {
            if moves(n) {
                let of = self.calls.get(&std::ptr::from_ref(n));
                let of = of.map_or(&[][..], Vec::as_slice);
                match kept.as_mut() {
                    Some(k) => k.retain(|i| of.contains(i)),
                    None => kept = Some(of.to_vec()),
                }
            }
        });
        let kept = kept.unwrap_or_default();
        let views = kept.iter().filter_map(|i| self.loop_views.get(i));
        views.flatten().copied().collect()
    }

    /// The loop variables `stmt`'s removals do not move: every removal in it is proved against
    /// one walk index, on the vector that walk walks.  `None` where any is not.
    pub(super) fn spared_by(&self, stmt: &Value, data: &Data) -> Option<&[u16]> {
        if self.at.is_empty() {
            return None;
        }
        let mut ix: Option<u16> = None;
        let mut all = true;
        stmt.walk(&mut |n| {
            if !all {
                return;
            }
            let Value::Call(d, args) = n else { return };
            let name = data.def(*d).name();
            if !matches!(
                name,
                "OpRemove"
                    | "OpRemoveVector"
                    | "OpInsertVector"
                    | "OpKeepVectorRange"
                    | "OpPrependVector"
                    | "OpHashRemove"
                    | "OpClearVector"
            ) {
                return;
            }
            let proved = self.at.get(&std::ptr::from_ref(n)).copied().filter(|i| {
                ix.is_none_or(|j| j == *i)
                    && args
                        .first()
                        .zip(self.walked.get(i))
                        .is_some_and(|(vec, src)| {
                            let here = named_place_depth(vec, data);
                            here.is_some_and(|(_, d)| d == 0)
                                && here == named_place_depth(src, data)
                        })
            });
            match proved {
                Some(i) => ix = Some(i),
                None => all = false,
            }
        });
        if !all {
            return None;
        }
        ix.and_then(|i| self.loop_views.get(&i)).map(Vec::as_slice)
    }
}

/// The fact walk: which `ix < k` hold where, in source order.
struct Prover<'a> {
    data: &'a Data,
    ixs: &'a HashSet<u16>,
    at: &'a mut HashMap<*const Value, u16>,
}

impl Prover<'_> {
    /// The facts `ix < k` a condition proves where it holds: a comparison, or each side of
    /// `a && b` (`if a { b } else { false }`).
    fn facts(&self, cond: &Value) -> Vec<(u16, u16)> {
        if let Value::If(a, b, f) = cond.unspan()
            && matches!(f.unspan(), Value::Boolean(false))
        {
            let mut out = self.facts(a);
            out.extend(self.facts(b));
            return out;
        }
        self.fact(cond).into_iter().collect()
    }

    /// `ix < k` (`OpLtInt(ix, k)`, or `k > ix` as `OpGtInt(k, ix)`), `ix` a walk index.
    fn fact(&self, cond: &Value) -> Option<(u16, u16)> {
        let Value::Call(d, args) = cond.unspan() else {
            return None;
        };
        let pair = match (
            args.first().map(Value::unspan),
            args.get(1).map(Value::unspan),
        ) {
            (Some(Value::Var(a)), Some(Value::Var(b))) => (*a, *b),
            _ => return None,
        };
        let (ix, k) = match self.data.def(*d).name() {
            "OpLtInt" => pair,
            "OpGtInt" => (pair.1, pair.0),
            _ => return None,
        };
        (self.ixs.contains(&ix) && ix != k).then_some((ix, k))
    }

    /// A loop's head test `if !(ix < k) { break }`: what holds on the rest of its body.
    fn head_facts(&self, ops: &[Value]) -> Vec<(u16, u16)> {
        let Some(head) = ops.iter().find(|o| !matches!(o.unspan(), Value::Line(_))) else {
            return Vec::new();
        };
        let Value::If(c, t, _) = head.unspan() else {
            return Vec::new();
        };
        let Value::Call(d, args) = c.unspan() else {
            return Vec::new();
        };
        if self.data.def(*d).name() != "OpNot" || !breaks(t) {
            return Vec::new();
        }
        args.first().map(|a| self.facts(a)).unwrap_or_default()
    }

    fn walk(&mut self, n: &Value, live: &mut Vec<(u16, u16)>) {
        match n.unspan() {
            Value::Block(b) => self.walk_all(&b.operators, live),
            Value::Insert(ops) => self.walk_all(ops, live),
            Value::Loop(b) => {
                // Its body runs again: what it writes anywhere ends a fact from outside — but
                // a walk index lowered by one keeps every `ix < k`.
                let written = self.written_but_lowered(n);
                live.retain(|(ix, k)| !written.contains(ix) && !written.contains(k));
                let mut inner = live.clone();
                inner.extend(self.head_facts(&b.operators));
                self.walk_all(&b.operators, &mut inner);
            }
            Value::If(c, t, e) => {
                self.walk(c, live);
                let mut then = live.clone();
                then.extend(self.facts(c));
                self.walk(t, &mut then);
                let mut other = live.clone();
                self.walk(e, &mut other);
                live.retain(|f| then.contains(f) && other.contains(f));
            }
            Value::Set(v, rhs) => {
                self.walk(rhs, live);
                // `ix -= 1` (a walk's index followed past a removal before it, P3-D15) keeps
                // every `ix < k`; any other write of `ix` or `k` ends the fact.
                let lowered = self.lowers(*v, rhs);
                live.retain(|(ix, k)| (ix != v || lowered) && k != v);
            }
            Value::Call(d, args) => {
                for a in args {
                    self.walk(a, live);
                }
                if self.data.def(*d).name() == "OpRemoveVector"
                    && let Some(Value::Var(k)) = args.get(2).map(Value::unspan)
                    && let Some(&(ix, _)) = live.iter().find(|(_, kk)| kk == k)
                {
                    self.at.insert(std::ptr::from_ref(n.unspan()), ix);
                }
                // A variable handed by reference may be written by the callee.
                let mut referenced = HashSet::new();
                for a in args {
                    by_reference(a, self.data, &mut referenced);
                }
                live.retain(|(ix, k)| !referenced.contains(ix) && !referenced.contains(k));
            }
            other => other.for_each_child(&mut |c| self.walk(c, live)),
        }
    }

    /// `written_vars`, less a walk index whose every write is `ix - 1` (the fix-up beside a
    /// removal before the element, P3-D15).
    fn written_but_lowered(&self, n: &Value) -> HashSet<u16> {
        let mut out = written_vars(n, self.data);
        let mut other = HashSet::new();
        n.walk(&mut |c| match c {
            Value::Set(v, rhs) if !self.lowers(*v, rhs) => {
                other.insert(*v);
            }
            Value::Call(_, args) => {
                for a in args {
                    by_reference(a, self.data, &mut other);
                }
            }
            _ => {}
        });
        out.retain(|v| !self.ixs.contains(v) || other.contains(v));
        out
    }

    /// Is `rhs` `v - 1`?
    fn lowers(&self, v: u16, rhs: &Value) -> bool {
        matches!(rhs.unspan(), Value::Call(d, a)
            if self.data.def(*d).name() == "OpMinInt"
                && matches!(a.first().map(Value::unspan), Some(Value::Var(x)) if *x == v)
                && matches!(a.get(1).map(Value::unspan), Some(Value::Int(1))))
    }

    fn walk_all(&mut self, ops: &[Value], live: &mut Vec<(u16, u16)>) {
        for o in ops {
            self.walk(o, live);
        }
    }
}

/// C13 step 4 (`@FR-I-Item`, `@FR-I-Index`) — a move the parser FOLLOWED: a removal inside its
/// `walk follow remove` block, an insert whose next statement is its `walk follow insert`
/// fix-up.  The parser re-aimed the walk's loop variables beside it (and kept the element a
/// removal of it takes, C14), so it moves nothing they name.  Recognised by the builder's block
/// names, not by shape; keyed to the walk index the fix-up writes.
fn followed_moves(
    code: &Value,
    data: &Data,
    ixs: &HashSet<u16>,
    at: &mut HashMap<*const Value, u16>,
) {
    // The walk a re-aim serves: the index its element read takes (`e = v[ix]`, either
    // spelling, `element_read_index_at`), read off the `walk follow reaim` block that is a DIRECT statement of `ops`.
    // Not the first index written inside the move: with nested walks of one vector, the
    // outer walk's own fix-up sits inside the inner walk's block and writes its index first,
    // and the outer loop variable — which nothing re-aims — was then spared as if followed.
    let reaim_ix = |ops: &[Value]| -> Option<u16> {
        let reaim = ops
            .iter()
            .find(|o| matches!(o.unspan(), Value::Block(b) if b.name == "walk follow reaim"))?;
        let mut ix = None;
        reaim.walk(&mut |c| {
            if ix.is_none()
                && let Value::Set(_, rhs) = c
                && let Value::Call(d, args) = rhs.unspan()
                && let Some(at) = element_read_index_at(data, *d)
                && let Some(Value::Var(i)) = args.get(at).map(Value::unspan)
                && ixs.contains(i)
            {
                ix = Some(*i);
            }
        });
        ix
    };
    let mut lists: Vec<&[Value]> = Vec::new();
    code.walk(&mut |n| match n {
        Value::Block(b) => {
            if b.name == "walk follow remove"
                && let Some(ix) = reaim_ix(&b.operators)
            {
                n.walk(&mut |c| {
                    if let Value::Call(d, _) = c
                        && data.def(*d).name() == "OpRemoveVector"
                    {
                        at.insert(std::ptr::from_ref(c), ix);
                    }
                });
            }
            lists.push(&b.operators);
        }
        Value::Insert(ops) => lists.push(ops),
        Value::Loop(b) => lists.push(&b.operators),
        _ => {}
    });
    for ops in lists {
        for pair in ops.windows(2) {
            if let Value::Set(_, rhs) = pair[0].unspan()
                && let Value::Call(d, _) = rhs.unspan()
                && data.def(*d).name() == "OpInsertVector"
                && let Value::If(_, then, _) = pair[1].unspan()
                && let Value::Block(b) = then.unspan()
                && b.name == "walk follow insert"
                && let Some(ix) = reaim_ix(&b.operators)
            {
                at.insert(std::ptr::from_ref(rhs.unspan()), ix);
            }
        }
    }
}

/// The calls whose walk reads its loop variable again behind them (`walk_call_follow`): each
/// stands in a `walk follow call` block whose first statement copies the walk's index, one block
/// in the other where several walks follow it.  Where the block has no `walk follow reaim` the
/// loop variable is left to the copy.
fn followed_calls(code: &Value, ixs: &HashSet<u16>, calls: &mut HashMap<*const Value, Vec<u16>>) {
    code.walk(&mut |n| {
        if let Value::Block(b) = n
            && b.name == MARK
            && b.operators.iter().any(reads_again)
            && let Some(Value::Set(_, index)) = b.operators.first().map(Value::unspan)
            && let Value::Var(i) = index.unspan()
            && ixs.contains(i)
        {
            n.walk(&mut |c| {
                if matches!(c, Value::Call(..) | Value::CallRef(..)) {
                    calls.entry(std::ptr::from_ref(c)).or_default().push(*i);
                }
            });
        }
    });
}

/// The block a followed call stands in.
const MARK: &str = "walk follow call";

/// Does `n` read the loop variable of its own walk again, a walk inside it left out?
fn reads_again(n: &Value) -> bool {
    match n.unspan() {
        Value::Block(b) if b.name == MARK => false,
        Value::Block(b) => b.name == "walk follow reaim" || b.operators.iter().any(reads_again),
        Value::If(_, a, b) => reads_again(a) || reads_again(b),
        _ => false,
    }
}

/// Does `t` leave its loop: a `break`, alone or in a block?
fn breaks(t: &Value) -> bool {
    match t.unspan() {
        Value::Break(_) => true,
        Value::Block(b) => b
            .operators
            .iter()
            .any(|o| matches!(o.unspan(), Value::Break(_))),
        _ => false,
    }
}

/// Every variable `n` may write: a `Set` target, or a variable handed by reference.
pub(super) fn written_vars(n: &Value, data: &Data) -> HashSet<u16> {
    let mut out = HashSet::new();
    n.walk(&mut |c| match c {
        Value::Set(v, _) => {
            out.insert(*v);
        }
        Value::Call(_, args) => {
            for a in args {
                by_reference(a, data, &mut out);
            }
        }
        _ => {}
    });
    out
}

/// `OpCreateStack(Var(x))` / `OpVarRef(Var(x))`: `x` is handed by reference.
fn by_reference(arg: &Value, data: &Data, out: &mut HashSet<u16>) {
    if let Value::Call(d, inner) = arg.unspan()
        && matches!(data.def(*d).name(), "OpCreateStack" | "OpVarRef")
        && let Some(Value::Var(x)) = inner.first().map(Value::unspan)
    {
        out.insert(*x);
    }
}
