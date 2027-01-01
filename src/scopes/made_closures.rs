// Copyright (c) 2027 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapOwn`, `@FR-H-FreeTwice` — a local that is given a closure of the caller on one path
//! and a made one on another (`n = f; if c { n = made(2); }`).
//!
//! No release of such a name is right on both paths: the caller releases its own closure, and the
//! made one has nobody else.  So each closure the function makes for the name is given an owner of
//! its own (`__madefn_N = made(2); n = __madefn_N`), which lives as long as the name and releases
//! it, and the name is a view of the parameter and of the owners: it releases nothing.  A member
//! of a tuple local is such a name too (`t = (f, 1); if c { t = (made(2), 1); }`).
//!
//! Left as it is: a name whose closure may leave it (answered, captured, stored, handed to a call
//! that keeps it), and names that share one where a loop makes it anew, as a second name may then
//! hold what the pass before it made.
//!
//! `LOFT_NO_MADE_OWNER=1` leaves every name as the parser built it.

use super::tuple_fn_mirror::{Member, holds_fn_member, lender, sources};
use crate::data::{Data, Deps, Type, Value, v_block, v_set};
use crate::variables::Function;

const OWNER_PREFIX: &str = "__madefn_";

/// Is `v` the owner of a closure made for a name that may hold the caller's?
/// The parser gives one to an arm of a choice that makes its closure (`arm closure n:1:0`).
pub(super) fn is_owner(function: &Function, v: u16) -> bool {
    v < function.count()
        && !function.is_argument(v)
        && (function.label(v).starts_with(OWNER_PREFIX)
            || function
                .name(v)
                .strip_prefix("arm closure ")
                .is_some_and(|of| !of.starts_with("of ") && !of.starts_with("first ")))
}

/// Is `v` a name that only views its closure: it borrows from such an owner, or from a fn parameter
/// and the record of a lambda written in place, which is that closure's owner already?
pub(super) fn views_an_owner(function: &Function, v: u16) -> bool {
    let of = function.tp(v).depend();
    !is_owner(function, v)
        && (of.iter().any(|&d| is_owner(function, d))
            || (of.iter().any(|&d| is_given(function, d))
                && of
                    .iter()
                    .any(|&d| super::capture_builds::is_record_local(function, d))))
}

fn is_given(function: &Function, v: u16) -> bool {
    v < function.count()
        && function.is_argument(v)
        && matches!(function.tp(v).base(), Type::Function(..))
}

/// Names that give each other closures, and what else they are given.
struct Shared {
    names: Vec<Member>,
    lenders: Vec<u16>,
    made: bool,
}

impl Shared {
    fn holds(&self, v: u16) -> bool {
        self.names.iter().any(|(t, _)| *t == v)
    }

    /// The locals of the program that may hold a closure while the next one is made for the names.
    /// The backing a tuple literal's member is handed in through is none, and neither is a name
    /// that only looks at the closure ([`Shared::passes_by`]).
    fn keepers(&self, code: &Value, function: &Function) -> Vec<u16> {
        let mut out: Vec<u16> = Vec::new();
        for (t, _) in &self.names {
            let backing = function
                .label(*t)
                .trim_start_matches('_')
                .starts_with("tuple_fn_");
            if !out.contains(t) && !backing && !self.passes_by(code, *t) {
                out.push(*t);
            }
        }
        out
    }

    /// Is `v` given its closure by a statement of the list that holds every use of it, with no
    /// closure made for the names from there to its last use?
    fn passes_by(&self, code: &Value, v: u16) -> bool {
        let alone = Shared {
            names: vec![(v, Vec::new())],
            lenders: Vec::new(),
            made: false,
        };
        let Some((ops, first)) = home_list(code, &alone) else {
            return false;
        };
        let last = ops.iter().rposition(|op| mentions(op, &alone));
        matches!(ops[first].unspan(), Value::Set(x, _) if *x == v)
            && !ops[first..=last.unwrap_or(first)]
                .iter()
                .any(|op| self.makes(op))
    }

    /// Is a closure made for one of the names under `node`?
    fn makes(&self, node: &Value) -> bool {
        node.any_node(&mut |n| match n {
            Value::Set(t, value) | Value::TuplePut(t, _, value) if self.holds(*t) => value
                .any_node(&mut |b| match b {
                    Value::Call(..) | Value::CallRef(..) => true,
                    Value::Block(bl) => bl.name == "fn_ref_with_closure",
                    _ => false,
                }),
            _ => false,
        })
    }
}

/// A name, and the ones it views its closure of.
pub(super) type View = (Member, Vec<u16>);

/// Give each closure made for a name that may hold the caller's an owner of its own.  Answers the
/// members of tuple locals that are views from here on, for their mirrors.
pub(super) fn own_the_made(code: &mut Value, function: &mut Function, data: &Data) -> Vec<View> {
    let mut views = Vec::new();
    let given = (0..function.count())
        .any(|v| function.is_argument(v) && matches!(function.tp(v).base(), Type::Function(..)));
    if !given || crate::env_once!(std::env::var_os("LOFT_NO_MADE_OWNER").is_some()) {
        return views;
    }
    for shared in groups(code, function, data) {
        if !shared.made || shared.lenders.iter().all(|&l| is_owner(function, l)) {
            continue;
        }
        let Some((ops, _)) = home_list(code, &shared) else {
            continue;
        };
        let again = ops.iter().any(|op| makes_in_loop(op, &shared, false));
        if (again && shared.keepers(code, function).len() > 1)
            || leaves(code, &shared, function, data)
        {
            continue;
        }
        let mut owners = Vec::new();
        give_owners(code, &shared, function, data, &mut owners);
        let mut of = shared.lenders.clone();
        of.extend(&owners);
        let made: Vec<u16> = of
            .iter()
            .copied()
            .filter(|&o| is_owner(function, o))
            .collect();
        forget_resets(code, &made);
        declare(code, &shared, &made);
        for (v, path) in shared.names {
            if !path.is_empty() {
                views.push(((v, path), of.clone()));
            } else if !owners.contains(&v) {
                let tp = function.tp(v).with_deps(&Deps::frame(of.clone()));
                function.set_type(v, tp);
            }
        }
    }
    views
}

/// Names that hold on to a closure while a loop makes the next one for them, one of them the
/// caller's.
pub(crate) struct HeldOn {
    /// The fn parameter that stands for the caller's.
    pub(crate) given: u16,
    /// The program's locals that hold them.
    pub(crate) names: Vec<u16>,
    /// The line a closure is made on.
    pub(crate) line: u32,
}

/// The names [`own_the_made`] has no owner for: which of them may still hold the last closure when
/// the loop makes the next is a fact of the run.  The parser refuses them.
pub(crate) fn held_on_in_a_loop(code: &Value, function: &Function, data: &Data) -> Option<HeldOn> {
    if !(0..function.count()).any(|v| is_given(function, v)) {
        return None;
    }
    groups(code, function, data).into_iter().find_map(|shared| {
        let given = *shared.lenders.iter().find(|&&l| is_given(function, l))?;
        let (ops, _) = home_list(code, &shared)?;
        let again = shared.made && ops.iter().any(|op| makes_in_loop(op, &shared, false));
        let mut names = shared.keepers(code, function);
        if !again || names.len() < 2 || leaves(code, &shared, function, data) {
            return None;
        }
        names.retain(|&v| !function.name(v).starts_with('_') && !function.name(v).contains(' '));
        let (mut line, mut at) = (0, 0);
        line_made(code, &shared, false, &mut at, &mut line);
        Some(HeldOn { given, names, line })
    })
}

/// The line of the first write in a loop that makes a closure for the names.
fn line_made(node: &Value, shared: &Shared, looped: bool, at: &mut u32, line: &mut u32) {
    match node {
        Value::Line(l) => *at = *l,
        Value::Span(s) => *at = s.0.line,
        _ => {}
    }
    if looped
        && *line == 0
        && matches!(node, Value::Set(..) | Value::TuplePut(..))
        && shared.makes(node)
    {
        *line = *at;
    }
    let looped = looped || matches!(node, Value::Loop(_));
    node.for_each_child(&mut |c| line_made(c, shared, looped, at, line));
}

/// A temp a call through a member reads it by (`t.0()`): it lives for the call alone.
fn is_call_temp(function: &Function, v: u16) -> bool {
    function.is_compiler_generated(v) && function.label(v).starts_with("___fn_ref_tmp_")
}

/// Every fn local and every fn member of a tuple local, grouped by who gives whom a closure.
fn groups(code: &Value, function: &Function, data: &Data) -> Vec<Shared> {
    let mut todo: Vec<Member> = Vec::new();
    for v in 0..function.count() {
        if function.is_argument(v) || is_call_temp(function, v) || is_owner(function, v) {
            continue;
        }
        match function.tp(v).base() {
            Type::Function(..) => todo.push((v, Vec::new())),
            Type::Tuple(ms) if holds_fn_member(function.tp(v)) => {
                for (i, m) in (0u16..).zip(ms) {
                    if matches!(m.base(), Type::Function(..)) {
                        todo.push((v, vec![i]));
                    }
                }
            }
            _ => {}
        }
    }
    let mut out: Vec<Shared> = Vec::new();
    let mut at = 0;
    while let Some(name) = todo.get(at).cloned() {
        at += 1;
        let from = sources(function, code, &name);
        let mut group = Shared {
            names: vec![name],
            lenders: Vec::new(),
            made: false,
        };
        for value in from.values {
            match lender(function, data, value) {
                Some(l) if group.lenders.contains(&l) => {}
                Some(l) => group.lenders.push(l),
                None => {
                    group.made |= !matches!(value.tail().unspan(), Value::FnRef(_, u16::MAX, _))
                }
            }
        }
        for n in from.names {
            if is_owner(function, n.0) {
                group.made = true;
                if !group.lenders.contains(&n.0) {
                    group.lenders.push(n.0);
                }
                continue;
            }
            if !todo.contains(&n) {
                todo.push(n.clone());
            }
            group.names.push(n);
        }
        // Joined with every group it shares a name with.
        let (with, rest): (Vec<Shared>, Vec<Shared>) = out
            .into_iter()
            .partition(|g| g.names.iter().any(|n| group.names.contains(n)));
        out = rest;
        for g in with {
            group.made |= g.made;
            for n in g.names {
                if !group.names.contains(&n) {
                    group.names.push(n);
                }
            }
            for l in g.lenders {
                if !group.lenders.contains(&l) {
                    group.lenders.push(l);
                }
            }
        }
        out.push(group);
    }
    out
}

fn mentions(node: &Value, shared: &Shared) -> bool {
    node.any_node(&mut |n| match n {
        Value::Var(v)
        | Value::Set(v, _)
        | Value::TupleGet(v, _)
        | Value::TuplePut(v, _, _)
        | Value::CallRef(v, _) => shared.holds(*v),
        _ => false,
    })
}

/// The innermost statement list that holds every use of the names, and the index of the first
/// statement that uses one.  `None` where no list does.
fn home_list<'a>(node: &'a Value, shared: &Shared) -> Option<(&'a [Value], usize)> {
    if let Value::Block(bl) | Value::Loop(bl) = node.unspan() {
        let using: Vec<usize> = (0..bl.operators.len())
            .filter(|&i| mentions(&bl.operators[i], shared))
            .collect();
        let first = *using.first()?;
        if let [only] = using.as_slice()
            && let Some(inner) = home_list(&bl.operators[*only], shared)
        {
            return Some(inner);
        }
        return Some((&bl.operators, first));
    }
    let mut under: Vec<&Value> = Vec::new();
    node.unspan().for_each_child(&mut |c| {
        if mentions(c, shared) {
            under.push(c);
        }
    });
    let own = matches!(node.unspan(),
        Value::Set(v, _) | Value::TuplePut(v, _, _) | Value::CallRef(v, _) if shared.holds(*v));
    match under.as_slice() {
        [only] if !own => home_list(only, shared),
        _ => None,
    }
}

/// Is one of the names written by a loop under `node`?
fn makes_in_loop(node: &Value, shared: &Shared, looped: bool) -> bool {
    let looped = looped || matches!(node.unspan(), Value::Loop(_));
    if looped
        && let Value::Set(v, _) | Value::TuplePut(v, _, _) = node.unspan()
        && shared.holds(*v)
    {
        return true;
    }
    let mut found = false;
    node.unspan()
        .for_each_child(&mut |c| found = found || makes_in_loop(c, shared, looped));
    found
}

/// May a closure of the names go where their block's end does not see it?
fn leaves(node: &Value, shared: &Shared, function: &Function, data: &Data) -> bool {
    let read = |v: &Value| match v.unspan() {
        Value::Var(v) => shared.holds(*v),
        Value::TupleGet(v, i) => {
            shared.holds(*v)
                && matches!(function.tp(*v).base(), Type::Tuple(ms)
                    if ms.get(usize::from(*i)).is_some_and(|m| matches!(m.base(), Type::Function(..) | Type::Tuple(_))))
        }
        _ => false,
    };
    match node.unspan() {
        v if read(v) => true,
        Value::Set(v, value) if shared.holds(*v) || is_call_temp(function, *v) => {
            bound_leaves(value, &read, &mut |n| leaves(n, shared, function, data))
        }
        Value::TuplePut(v, _, value) if shared.holds(*v) => {
            bound_leaves(value, &read, &mut |n| leaves(n, shared, function, data))
        }
        Value::Call(d, args) => args.iter().enumerate().any(|(i, a)| {
            if read(a.tail()) && a.tail().unspan() == a.unspan() {
                !super::closure_keep::only_calls_argument(data, *d, i)
            } else {
                leaves(a, shared, function, data)
            }
        }),
        other => {
            let mut found = false;
            other.for_each_child(&mut |c| found = found || leaves(c, shared, function, data));
            found
        }
    }
}

/// [`leaves`] of a value bound to one of the names: what it ends in stays among them.
fn bound_leaves(
    value: &Value,
    read: &dyn Fn(&Value) -> bool,
    leaves: &mut dyn FnMut(&Value) -> bool,
) -> bool {
    match value.unspan() {
        v if read(v) => false,
        Value::Block(bl) => list_leaves(&bl.operators, read, leaves),
        Value::Insert(ops) => list_leaves(ops, read, leaves),
        Value::If(c, a, b) => {
            leaves(c) || bound_leaves(a, read, leaves) || bound_leaves(b, read, leaves)
        }
        Value::Tuple(ms) => ms.iter().any(|m| bound_leaves(m, read, leaves)),
        other => leaves(other),
    }
}

fn list_leaves(
    ops: &[Value],
    read: &dyn Fn(&Value) -> bool,
    leaves: &mut dyn FnMut(&Value) -> bool,
) -> bool {
    ops.split_last().is_some_and(|(last, before)| {
        before.iter().any(&mut *leaves) || bound_leaves(last, read, leaves)
    })
}

/// Bind every closure made for the names to an owner of its own first.
fn give_owners(
    node: &mut Value,
    shared: &Shared,
    function: &mut Function,
    data: &Data,
    owners: &mut Vec<u16>,
) {
    let (v, at) = match node.unspan() {
        Value::Set(v, _) => (*v, None),
        Value::TuplePut(v, i, _) => (*v, Some(*i)),
        _ => (u16::MAX, None),
    };
    let paths: Vec<Vec<u16>> = shared
        .names
        .iter()
        .filter(|(t, _)| *t == v)
        .filter_map(|(_, p)| match at {
            None => Some(p.clone()),
            Some(i) => (p.last() == Some(&i)).then(|| p[..p.len() - 1].to_vec()),
        })
        .collect();
    if let Value::Set(_, value) | Value::TuplePut(_, _, value) = node.unspan_mut() {
        let whole = match (at, function.tp(v.min(function.count() - 1)).base()) {
            (Some(i), Type::Tuple(ms)) => ms[usize::from(i)].without_deps(),
            (_, tp) => tp.without_deps(),
        };
        for p in &paths {
            own_leaf(value, p, &whole, function, data, owners);
        }
    }
    node.unspan_mut()
        .for_each_child_mut(&mut |c| give_owners(c, shared, function, data, owners));
}

fn own_leaf(
    value: &mut Value,
    path: &[u16],
    tp: &Type,
    function: &mut Function,
    data: &Data,
    owners: &mut Vec<u16>,
) {
    if lender(function, data, value).is_some() {
        return;
    }
    match value.unspan_mut() {
        Value::Null | Value::Var(_) | Value::TupleGet(..) | Value::FnRef(_, u16::MAX, _) => {}
        // The record of a lambda written in place is a local of the frame, which lets go of it.
        Value::Block(bl) if bl.name == "fn_ref_with_closure" => {
            if let Some(Value::FnRef(_, record, _)) = bl.operators.last().map(Value::unspan)
                && !owners.contains(record)
            {
                owners.push(*record);
            }
        }
        Value::Block(bl) => {
            if let Some(last) = bl.operators.last_mut() {
                own_leaf(last, path, tp, function, data, owners);
            }
        }
        Value::Insert(ops) => {
            if let Some(last) = ops.last_mut() {
                own_leaf(last, path, tp, function, data, owners);
            }
        }
        Value::If(_, a, b) => {
            own_leaf(a, path, tp, function, data, owners);
            own_leaf(b, path, tp, function, data, owners);
        }
        Value::Tuple(ms) => {
            if let (Some((i, rest)), Type::Tuple(tps)) = (path.split_last(), tp.base())
                && let (Some(m), Some(mt)) = (ms.get_mut(usize::from(*i)), tps.get(usize::from(*i)))
            {
                own_leaf(m, rest, mt, function, data, owners);
            }
        }
        made => {
            let owner = function.add_temp_var(&format!("{OWNER_PREFIX}{}", function.count()), tp);
            owners.push(owner);
            let build = std::mem::replace(made, Value::Null);
            *made = v_block(
                vec![v_set(owner, build), Value::Var(owner)],
                tp.clone(),
                "made_closure",
            );
        }
    }
}

/// The parser sets the owner of an arm to null ahead of each choice, which would lose the closure
/// of the pass before it: the owner starts at null once ([`declare`]), and its next closure
/// displaces the last.
fn forget_resets(node: &mut Value, owners: &[u16]) {
    let reset = |op: &Value| {
        matches!(op.unspan(), Value::Set(o, v)
            if owners.contains(o) && matches!(v.unspan(), Value::Null))
    };
    match node.unspan_mut() {
        Value::Block(bl) | Value::Loop(bl) => bl.operators.retain(|op| !reset(op)),
        Value::Insert(ops) => ops.retain(|op| !reset(op)),
        _ => {}
    }
    node.unspan_mut()
        .for_each_child_mut(&mut |c| forget_resets(c, owners));
}

/// Start each owner at null where the names' block begins to use them, so it ends where they do.
fn declare(code: &mut Value, shared: &Shared, owners: &[u16]) {
    let Some((ops, at)) = home_list(code, shared) else {
        return;
    };
    let list = ops.as_ptr();
    fn insert(node: &mut Value, list: *const Value, at: usize, owners: &[u16]) -> bool {
        if let Value::Block(bl) | Value::Loop(bl) = node.unspan_mut()
            && std::ptr::eq(bl.operators.as_ptr(), list)
        {
            for &o in owners.iter().rev() {
                bl.operators.insert(at, v_set(o, Value::Null));
            }
            return true;
        }
        let mut done = false;
        node.unspan_mut().for_each_child_mut(&mut |c| {
            done = done || insert(c, list, at, owners);
        });
        done
    }
    insert(code, list, at, owners);
}
