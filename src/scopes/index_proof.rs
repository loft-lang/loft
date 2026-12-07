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
    /// @PLN241 P3 — each move a walk FOLLOWS with its loop variable (the parser's
    /// `walk_follow::LoopVar`): an insert or a removal of the walked vector, or `e#remove`,
    /// beside which the variable is aimed at its element again or at the walk's home.  By
    /// address, with the walk index; no proof of position is needed, so the walked-vector
    /// check of [`Self::spared_by`] does not apply.
    /// A move nested walks of one vector each follow carries each walk's index.
    followed: HashMap<*const Value, Vec<u16>>,
}

/// The vector variable `tail` reads the element at index `ix` of (`OpGetVectorNullable(v, _,
/// ix)`, under a scalar read of it or not).
fn plain_read_vector(tail: Option<&Value>, ix: u16, data: &Data) -> Option<u16> {
    let mut found = None;
    tail?.walk(&mut |n| {
        if found.is_none()
            && let Value::Call(d, args) = n
            && matches!(data.def(*d).name(), "OpGetVectorNullable" | "OpGetVector")
            && matches!(args.get(2).map(Value::unspan), Some(Value::Var(i)) if *i == ix)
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
        let no_proof = crate::env_once!(std::env::var_os("LOFT_NO_INDEX_PROOF").is_some());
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
                Value::Call(d, args)
                    if matches!(data.def(*d).name(), "OpGetVectorNullable" | "OpGetVector") =>
                {
                    if let Some(Value::Var(ix)) = args.get(2).map(Value::unspan) {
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
        followed_moves(code, data, &mut out.followed);
        if no_proof {
            return out;
        }
        let ixs: HashSet<u16> = out.walked.keys().copied().collect();
        let mut live = Vec::new();
        Prover {
            data,
            ixs: &ixs,
            at: &mut out.at,
        }
        .walk(code, &mut live);
        out
    }

    /// The loop variables `stmt`'s removals do not move: every removal in it is proved against
    /// one walk index, on the vector that walk walks.  `None` where any is not.
    pub(super) fn spared_by(&self, stmt: &Value, data: &Data) -> Option<Vec<u16>> {
        if self.at.is_empty() && self.followed.is_empty() {
            return None;
        }
        let mut ix: Option<u16> = None;
        let mut followed: Vec<u16> = Vec::new();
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
                    | "OpKeepVectorRange"
                    | "OpPrependVector"
                    | "OpHashRemove"
                    | "OpClearVector"
                    | "OpInsertVector"
            ) {
                return;
            }
            if let Some(walks) = self.followed.get(&std::ptr::from_ref(n)) {
                for i in walks {
                    if !followed.contains(i) {
                        followed.push(*i);
                    }
                }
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
        // A statement whose moves are all followed spares the variables of every walk that
        // follows them; one that mixes in a proved removal spares only where both agree.
        let walks: Vec<u16> = match ix {
            Some(i) if followed.is_empty() || followed.contains(&i) => vec![i],
            Some(_) => return None,
            None => followed,
        };
        let views: Vec<u16> = walks
            .iter()
            .filter_map(|i| self.loop_views.get(i))
            .flatten()
            .copied()
            .collect();
        (!views.is_empty()).then_some(views)
    }
}

/// @C192 (@PLN241 P3) — the moves a walk follows with its loop variable, each with its walk index
/// (`followed`): the removal inside a `walk variable follows remove` block (`OpRemoveVector`,
/// its index read off the re-aim beside it, or `e#remove`'s `OpRemove`, whose first argument
/// is the index), and an insert whose statement is followed, within the next two of its
/// block, by the re-aim `if !at_home { var = v[ix] }`.  A move shaped otherwise is not
/// followed, and the loop variable keeps `(I-Item)`'s copy there.
fn followed_moves(code: &Value, data: &Data, out: &mut HashMap<*const Value, Vec<u16>>) {
    use crate::parser::walk_follow::{FOLLOWS, FOLLOWS_REMOVE};
    // The walk index a re-aim reads: `if !at_home { var = v[ix] }`, the `else` of a removal's
    // `if own { … } else …` or the statement beside an insert.
    let reaim_index = |n: &Value| -> Option<u16> {
        let Value::If(_, t, _) = n.unspan() else {
            return None;
        };
        let Value::Block(b) = t.unspan() else {
            return None;
        };
        if b.name != FOLLOWS {
            return None;
        }
        b.operators.iter().find_map(|o| match o.unspan() {
            Value::Set(_, rhs) => match rhs.unspan() {
                Value::Call(d, a)
                    if matches!(data.def(*d).name(), "OpGetVector" | "OpGetVectorNullable") =>
                {
                    match a.get(2).map(Value::unspan) {
                        Some(Value::Var(i)) => Some(*i),
                        _ => None,
                    }
                }
                _ => None,
            },
            _ => None,
        })
    };
    // A removal block's own walk index, read off its top-level statements only: a nested
    // walk's block inside it names its own.
    let own_index = |ops: &[Value]| -> Option<u16> {
        ops.iter().find_map(|o| match o.unspan() {
            Value::If(_, _, e) => reaim_index(e),
            Value::Call(d, a) if data.def(*d).name() == "OpRemove" => {
                match a.first().map(Value::unspan) {
                    Some(Value::Var(i)) => Some(*i),
                    _ => None,
                }
            }
            _ => None,
        })
    };
    code.walk(&mut |n| {
        let ops = match n {
            Value::Block(b) if b.name == FOLLOWS_REMOVE => {
                let mut removal = None;
                n.walk(&mut |c| {
                    if removal.is_none()
                        && let Value::Call(d, _) = c
                        && matches!(data.def(*d).name(), "OpRemove" | "OpRemoveVector")
                    {
                        removal = Some(std::ptr::from_ref(c));
                    }
                });
                if let Some(at) = removal
                    && let Some(ix) = own_index(&b.operators)
                {
                    out.entry(at).or_default().push(ix);
                }
                return;
            }
            Value::Block(b) => &b.operators,
            Value::Insert(ops) => ops,
            _ => return,
        };
        for (i, stmt) in ops.iter().enumerate() {
            let Some(call) = insert_call(stmt, data) else {
                continue;
            };
            if let Some(ix) = ops.iter().skip(i + 1).take(2).find_map(|o| reaim_index(o)) {
                out.entry(std::ptr::from_ref(call)).or_default().push(ix);
            }
        }
    });
}

/// The `OpInsertVector` call a statement makes: `x = OpInsertVector(…)`, or the same inside
/// the `Insert` another walk's follow put around it (nested walks of one vector).
fn insert_call<'a>(stmt: &'a Value, data: &Data) -> Option<&'a Value> {
    match stmt.unspan() {
        Value::Set(_, rhs) => {
            let call = rhs.unspan();
            matches!(call, Value::Call(d, _) if data.def(*d).name() == "OpInsertVector")
                .then_some(call)
        }
        Value::Insert(ops) => ops.iter().find_map(|o| insert_call(o, data)),
        _ => None,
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
