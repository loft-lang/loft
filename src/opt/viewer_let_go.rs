// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps): a guard whose answer the compiler knows
//! A lift viewer's let-go ahead of a rebind that frees nothing it displaces (@PLN239 P3 S5).
//!
//! A local that names a hoisted lift's store on some path (`Scopes::lift_viewers`) lets go of
//! it before a rebind: `if OpDistinctStore(v, l) null else v = null`, one per lift, so the code
//! generator's displaced free at the `Set` finds the null sentinel where `v` named the lift's
//! store, and the lift releases that store once (`@FR-H-FreeTwice`, the scope pass's rebind
//! arm).  The test runs on every rebind (`RUNTIME_LIFETIME.md` M3).
//!
//! Where the `Set` right after it takes NO displaced free, the let-go guards nothing: the `Set`
//! overwrites `v` without reading what it held.  That is `bind_lowering::re_bind`'s answer —
//! the one the bytecode writer, the C writer and the store records read — asked here on the
//! closed program, so every fact it reads is final: per `Set`, since one local can own at one
//! rebind and view at another.  The arm must leave the old slot unread as well: a plain bind
//! (R3) or a copy that resets the slot first (R2c), with no exchange into the store `v` holds,
//! no move of it into the callee, no call writing into `v` itself, and `v` no argument.  Any
//! other answer keeps the guard, which is always sound.
//!
//! `LOFT_NO_VIEWER_LET_GO_CUT=1` keeps every let-go.

use crate::bind_lowering::{DisplacedFree, ReArm};
use crate::data::{Data, DefType, Value};
use crate::variables::Function;

/// `OpDistinctStore(a, b)` of two locals: does `a` hold another store than `b`?
pub(super) fn stores_compared(cond: &Value, data: &Data) -> Option<(u16, u16)> {
    let Value::Call(d, args) = cond.unspan() else {
        return None;
    };
    if data.def(*d).name() != "OpDistinctStore" {
        return None;
    }
    match args.as_slice() {
        [a, b] => match (a.unspan(), b.unspan()) {
            (Value::Var(a), Value::Var(b)) => Some((*a, *b)),
            _ => None,
        },
        _ => None,
    }
}

/// `if OpDistinctStore(v, l) null else v = null` — the let-go of one lift `l` by `v`.
fn let_go_of(op: &Value, data: &Data) -> Option<u16> {
    let Value::If(cond, then, other) = op.unspan() else {
        return None;
    };
    if !matches!(then.unspan(), Value::Null) {
        return None;
    }
    let (v, _) = stores_compared(cond, data)?;
    match other.unspan() {
        Value::Set(x, null) if *x == v && matches!(null.unspan(), Value::Null) => Some(v),
        _ => None,
    }
}

/// The local every let-go in `op` releases: one let-go, or an `Insert` of them for one local.
fn let_goes_of(op: &Value, data: &Data) -> Option<u16> {
    match op.unspan() {
        Value::Insert(ops) if !ops.is_empty() => {
            let v = let_go_of(&ops[0], data)?;
            ops.iter()
                .all(|o| let_go_of(o, data) == Some(v))
                .then_some(v)
        }
        other => let_go_of(other, data),
    }
}

/// The value `op` binds `v` to, when `op` is that rebind (or an `Insert` that starts with it).
fn rebind_value(op: &Value, v: u16) -> Option<&Value> {
    match op.unspan() {
        Value::Set(x, value) if *x == v => Some(value),
        Value::Insert(ops) => ops.first().and_then(|o| rebind_value(o, v)),
        _ => None,
    }
}

/// Does the rebind `v = value` leave the store `v` held unread and unreleased?
fn frees_nothing(data: &Data, d_nr: u32, function: &Function, v: u16, value: &Value) -> bool {
    if function.is_argument(v) {
        return false;
    }
    let rb = crate::bind_lowering::re_bind(data, d_nr, function, v, value);
    rb.free == DisplacedFree::None
        && !rb.exchange
        && !rb.moved_in
        && !rb.s1_substituted
        && matches!(rb.arm, ReArm::Plain | ReArm::VarCopy { .. })
}

/// Remove, in one statement list, the let-goes ahead of a rebind that frees nothing; answers how
/// many guards went.
fn patch(list: &mut Vec<Value>, data: &Data, d_nr: u32, function: &Function) -> usize {
    let mut removed = 0usize;
    let mut i = 0usize;
    while i + 1 < list.len() {
        if let Some(v) = let_goes_of(&list[i], data)
            && let Some(value) = rebind_value(&list[i + 1], v)
            && frees_nothing(data, d_nr, function, v, value)
        {
            removed += match list[i].unspan() {
                Value::Insert(ops) => ops.len(),
                _ => 1,
            };
            list.remove(i);
            continue;
        }
        i += 1;
    }
    removed
}

fn patch_lists(v: &mut Value, data: &Data, d_nr: u32, function: &Function, removed: &mut usize) {
    v.for_each_child_mut(&mut |c| patch_lists(c, data, d_nr, function, removed));
    match v {
        Value::Block(bl) | Value::Loop(bl) => {
            *removed += patch(&mut bl.operators, data, d_nr, function);
        }
        Value::Insert(ops) => *removed += patch(ops, data, d_nr, function),
        // The node a span wraps was patched as its child above.
        Value::Span(_) => {}
        _ => {}
    }
}

/// Remove every lift viewer's let-go ahead of a rebind that frees nothing it displaces; answers
/// how many.
pub fn rewrite_program(data: &mut Data) -> usize {
    if crate::keys::env_set("LOFT_NO_VIEWER_LET_GO_CUT") {
        return 0;
    }
    let mut total = 0usize;
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if def.def_type != DefType::Function
            || matches!(def_body.code(), Value::Null)
            || def.is_operator()
            || !def.rust().is_empty()
            || !def.native().is_empty()
        {
            continue;
        }
        // `re_bind` walks the body it is asked about, so the original stays in place while a
        // copy is patched; only a body that holds a let-go is copied.
        let mut found = false;
        def_body
            .code()
            .walk(&mut |n| found |= let_go_of(n, data).is_some());
        if !found {
            continue;
        }
        let mut code = def_body.code().clone();
        let mut removed = 0usize;
        patch_lists(&mut code, data, d, def_body.variables(), &mut removed);
        if removed > 0 {
            data.bodies[d as usize].code = code;
        }
        total += removed;
    }
    total
}
