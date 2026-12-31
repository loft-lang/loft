// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps): a guard whose answer the compiler knows
//! A closure build's displaced-capture release where no capture can be displaced (@PLN239
//! P1c S4).
//!
//! A build into a record local `w` that already holds a record releases what that record
//! captured before it mints the new one: `if <w holds a store> OpFreeRefIfDistinct(OpGetDbRef(w,
//! off), fill)` (`emit_lambda_code_in`, `@FR-L-CapOwn`), one per capture, a test on each run
//! (`RUNTIME_LIFETIME.md` M3).  Where `w` is minted at ONE site, outside every loop, and written
//! nowhere else but by its null inits, `w` holds no store when that site runs on any run: the
//! body reaches the site once per frame — a recursion is a new frame, a generator resumes
//! rather than re-running what it ran — so there is nothing to release, and the guard goes.
//! This runs after `tail_self`, whose jump re-runs a body: the build is then inside its loop.
//!
//! `LOFT_NO_PREBUILD_GUARDS=1` keeps every guard.

use crate::data::{Data, DefType, Value};

/// Does `code` mint `w` exactly once, outside every loop, and write it otherwise only with a
/// null?
fn built_once(code: &Value, w: u16, data: &Data) -> bool {
    let mut mints = 0usize;
    let mut bad = false;
    #[expect(
        clippy::many_single_char_names,
        reason = "IR walk in the plan's notation: f holder, g closure, o owner, c capture, v value"
    )]
    fn walk(n: &Value, w: u16, data: &Data, in_loop: bool, mints: &mut usize, bad: &mut bool) {
        let in_loop = in_loop || matches!(n, Value::Loop(_));
        match n {
            Value::Call(d, args)
                if matches!(data.def(*d).name(), "OpDatabase" | "OpDatabaseNP")
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == w) =>
            {
                *mints += 1;
                if in_loop {
                    *bad = true;
                }
            }
            Value::Set(x, v) if *x == w => {
                let null = matches!(v.unspan(), Value::Null)
                    || matches!(v.unspan(), Value::Call(d, a) if a.is_empty()
                        && data.def(*d).name() == "OpNullRefSentinel");
                if !null {
                    *bad = true;
                }
            }
            _ => {}
        }
        n.for_each_child(&mut |c| walk(c, w, data, in_loop, mints, bad));
    }
    walk(code, w, data, false, &mut mints, &mut bad);
    !bad && mints == 1
}

/// `if <test of w> OpFreeRefIfDistinct(OpGetDbRef(w, _), _)` — the guard `emit_lambda_code_in`
/// writes ahead of a build into `w`.
fn prebuild_guard_of(op: &Value, data: &Data) -> Option<u16> {
    let Value::If(_, then, other) = op.unspan() else {
        return None;
    };
    if !matches!(other.unspan(), Value::Null) {
        return None;
    }
    let Value::Call(d, args) = then.unspan() else {
        return None;
    };
    // `OpFreeRef` where the build takes a copy of its own (`scopes::loop_captures`).
    if !matches!(data.def(*d).name(), "OpFreeRef" | "OpFreeRefIfDistinct") {
        return None;
    }
    let Some(Value::Call(g, gargs)) = args.first().map(Value::unspan) else {
        return None;
    };
    if data.def(*g).name() != "OpGetDbRef" {
        return None;
    }
    match gargs.first().map(Value::unspan) {
        Some(Value::Var(w)) => Some(*w),
        _ => None,
    }
}

/// Is `op` the mint of `w`?
fn mints(op: &Value, w: u16, data: &Data) -> bool {
    matches!(op.unspan(), Value::Call(d, args)
        if matches!(data.def(*d).name(), "OpDatabase" | "OpDatabaseNP")
            && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == w))
}

/// Remove, in one statement list, the guards that precede the one mint of a record local built
/// once; answers how many.
fn patch(list: &mut Vec<Value>, once: &[u16], data: &Data) -> usize {
    let mut removed = 0usize;
    let mut i = 0usize;
    while i < list.len() {
        if let Some(w) = prebuild_guard_of(&list[i], data)
            && once.contains(&w)
        {
            // The guards of one build stand together, one per capture, right before its mint.
            let mut j = i;
            while j < list.len() && prebuild_guard_of(&list[j], data) == Some(w) {
                j += 1;
            }
            if j < list.len() && mints(&list[j], w, data) {
                removed += j - i;
                list.drain(i..j);
                continue;
            }
        }
        i += 1;
    }
    removed
}

fn patch_lists(v: &mut Value, once: &[u16], data: &Data, removed: &mut usize) {
    v.for_each_child_mut(&mut |c| patch_lists(c, once, data, removed));
    match v {
        Value::Block(bl) | Value::Loop(bl) => *removed += patch(&mut bl.operators, once, data),
        Value::Insert(ops) => *removed += patch(ops, once, data),
        _ => {}
    }
}

/// Remove every displaced-capture guard ahead of a build that runs once per frame; answers how
/// many.
pub fn rewrite_program(data: &mut Data) -> usize {
    if crate::keys::env_set("LOFT_NO_PREBUILD_GUARDS") {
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
        let vars = def_body.variables();
        let once: Vec<u16> = (0..vars.count())
            .filter(|&w| vars.label(w).starts_with("___clos_") && !vars.is_argument(w))
            .filter(|&w| built_once(def_body.code(), w, data))
            .collect();
        if once.is_empty() {
            continue;
        }
        let mut code = std::mem::replace(&mut data.bodies[d as usize].code, Value::Null);
        let mut removed = 0usize;
        patch_lists(&mut code, &once, data, &mut removed);
        data.bodies[d as usize].code = code;
        total += removed;
    }
    total
}
