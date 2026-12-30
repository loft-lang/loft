// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-E-Place` — a place the parser holds in a name of its own while something moves it.
//!
//! `e.defs[1]!.list += [grow(e)]` binds `__place_1` to the element once
//! (`@FR-E-Asgn-Compound`), then runs `grow`, then writes through the name.  Where `grow` moves
//! `e.defs`, the name still points at the old record and the write is lost.  Such a place is
//! taken apart: its indices are evaluated once, where the name was bound, and each use of the name
//! becomes the path again, so the address is taken where it is used.  `scan_args` orders the
//! operands of each such use (`lift_moved_places`).  Without `LOFT_MOVED_PLACE_LIFT=1` the name stays.

use super::DisturbedParams;
use super::args::{lies_in_a_list, lift_indices, may_move_a_list, path_repeats};
use crate::data::{Data, Value};
use crate::variables::Function;

pub(super) fn address_where_used(
    code: &mut Value,
    vars: &mut Function,
    data: &Data,
    disturbed: Option<&DisturbedParams>,
) {
    if !crate::keys::moved_place_lift_enabled()
        || !(0..vars.next_var()).any(|v| holds_a_place(vars, v))
    {
        return;
    }
    let mut reads = vec![0usize; usize::from(vars.next_var())];
    code.walk(&mut |n| {
        if let Value::Var(v) = n
            && let Some(r) = reads.get_mut(usize::from(*v))
        {
            *r += 1;
        }
    });
    code.map_nodes(&mut |n| {
        let ops = match n {
            Value::Block(b) | Value::Loop(b) => &mut b.operators,
            Value::Insert(ops) => ops,
            _ => return,
        };
        let mut at = 0;
        while at < ops.len() {
            if let Some((held, path)) = held_place(&ops[at], vars, data)
                && moved_before_its_last_use(&ops[at + 1..], held, &path, data, disturbed, &reads)
            {
                let mut path = path;
                let mut indices = Vec::new();
                lift_indices(&mut path, &mut indices, vars, data, true, &mut |f, tp| {
                    let nr = f.next_var();
                    f.add_temp_var(&format!("__at_{nr}"), tp)
                });
                for op in &mut ops[at + 1..] {
                    op.map_nodes(&mut |u| {
                        if matches!(u, Value::Var(v) if *v == held) {
                            *u = path.clone();
                        }
                    });
                }
                let taken = indices.len();
                ops.splice(at..=at, indices);
                at += taken;
            } else {
                at += 1;
            }
        }
    });
}

/// A name the parser holds a write place in: a `__place_N`, or the `__vplace_N` a list that a
/// `-> &T` call answers is written through.
fn holds_a_place(vars: &Function, v: u16) -> bool {
    vars.is_place_temp(v) || vars.is_compiler_generated(v) && vars.label(v).starts_with("__vplace_")
}

/// The place name a statement binds and the path through a list it binds it to.  A path with a call
/// in it that does more than answer a place keeps its name: the call runs once (`@FR-E-Place`).
fn held_place(op: &Value, vars: &Function, data: &Data) -> Option<(u16, Value)> {
    let Value::Set(v, path) = op.unspan() else {
        return None;
    };
    (holds_a_place(vars, *v) && lies_in_a_list(path, data) && path_repeats(path, vars, data))
        .then(|| (*v, path.as_ref().clone()))
}

/// Is `held` used only in `rest`, with something that may move a list up to its last use, and
/// nothing there that gives a variable of `path` another value?
fn moved_before_its_last_use(
    rest: &[Value],
    held: u16,
    path: &Value,
    data: &Data,
    disturbed: Option<&DisturbedParams>,
    reads: &[usize],
) -> bool {
    let uses = |op: &Value| {
        let mut n = 0;
        op.walk(&mut |u| n += usize::from(matches!(u, Value::Var(v) if *v == held)));
        n
    };
    let Some(last) = rest.iter().rposition(|op| uses(op) > 0) else {
        return false;
    };
    let span = &rest[..=last];
    span.iter().map(uses).sum::<usize>() == reads[usize::from(held)]
        && span.iter().any(|op| may_move_a_list(op, data, disturbed))
        && !span.iter().any(|op| {
            op.any_node(
                &mut |n| matches!(n, Value::Set(v, _) if *v == held || is_heap_root(path, *v)),
            )
        })
}

/// Is `v` the variable `path` starts at?  Its indices are evaluated before, so only the root's
/// value still matters.
fn is_heap_root(path: &Value, v: u16) -> bool {
    match path.unspan() {
        Value::Var(x) => *x == v,
        Value::Call(_, args) => args.first().is_some_and(|b| is_heap_root(b, v)),
        Value::Block(b) => matches!(
            b.operators.first().map(Value::unspan),
            Some(Value::Set(_, held)) if is_heap_root(held, v)
        ),
        _ => false,
    }
}
