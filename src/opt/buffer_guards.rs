// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps): a guard whose answer the compiler knows
//! The call-buffer guard over a buffer that is null on every run (@PLN239 P1 S5).
//!
//! A call that may build its answer in the caller's hidden buffer `buf` is bound
//! `res = f(…, buf)`, and the scope pass guards the release on each run:
//! `OpFreeRefIfDistinct(buf, res)` frees the buffer unless it is the answer, and
//! `OpFreeRefIfDistinct(res, buf)` frees the answer unless it is the buffer (`@FR-O-Buffer`,
//! `RUNTIME_LIFETIME.md` M3).  The buffer is handed BY VALUE: a callee that mints, mints into
//! its own parameter, and the caller's variable keeps what the caller put there.  So a buffer
//! the caller never puts a store in is null at every guard, and both tests have one answer —
//! the first frees null, which is nothing (`@FR-H-FreeNull`), the second is the plain free of
//! the answer.
//!
//! "Never puts a store in" is read as a whitelist, so a writer this pass does not know about
//! — a mint, a raw slot write, an `&` pass, a placement, a capture, a call through a function
//! value whose buffer the C writer parks (`@FR-R-FnRefBuffer`), a lazy buffer — keeps the
//! guard: the buffer is mentioned only by its null inits, the buffer argument of ONE named
//! call, its guards and its own free.  An answer local the interpreter never frees by name
//! (`skip_free`) keeps its guard too: a plain `OpFreeRef` of it is dropped (`generate_call`).
//!
//! `LOFT_BUFFER_GUARDS=report` lists each decided guard without changing it; `LOFT_NO_BUFFER_GUARDS=1`
//! keeps every guard.

use crate::data::{Data, DefType, Value};

/// Is `buf` null on every run of `code`: mentioned only by `Set(buf, null)`, the last argument
/// of exactly one named call, the guards and its own free?
fn always_null(code: &Value, buf: u16, data: &Data) -> bool {
    let is_buf = |v: &Value| matches!(v.unspan(), Value::Var(b) if *b == buf);
    let mut vars = 0usize;
    let mut allowed = 0usize;
    let mut calls = 0usize;
    let mut other = false;
    code.any_node(&mut |n| {
        match n {
            Value::Var(v) if *v == buf => vars += 1,
            Value::Set(v, x) if *v == buf => {
                let null = matches!(x.unspan(), Value::Null)
                    || matches!(x.unspan(), Value::Call(d, a) if a.is_empty()
                        && data.def(*d).name() == "OpNullRefSentinel");
                if !null {
                    other = true;
                }
            }
            Value::CallRef(v, _)
            | Value::Iter(v, _, _, _)
            | Value::TupleGet(v, _)
            | Value::TuplePut(v, _, _)
            | Value::FnRef(_, v, _)
            | Value::FnRefDnr(v)
                if *v == buf =>
            {
                other = true;
            }
            Value::CallRef(_, args) if args.iter().any(is_buf) => other = true,
            Value::Call(d, args) => {
                let name = data.def(*d).name();
                if name == "OpFreeRefIfDistinct" || name == "OpFreeRef" {
                    allowed += args.iter().filter(|a| is_buf(a)).count();
                } else if !name.starts_with("Op") && args.last().is_some_and(is_buf) {
                    calls += 1;
                    allowed += 1;
                }
            }
            _ => {}
        }
        other
    });
    !other && calls == 1 && vars == allowed
}

/// Remove (or, in report mode, list) every call-buffer guard over an always-null buffer;
/// answers how many.
pub fn rewrite_program(data: &mut Data) -> usize {
    if crate::keys::env_set("LOFT_NO_BUFFER_GUARDS") {
        return 0;
    }
    let report = std::env::var("LOFT_BUFFER_GUARDS").as_deref() == Ok("report");
    let guarded = data.def_nr("OpFreeRefIfDistinct");
    let plain = data.def_nr("OpFreeRef");
    let mut total = 0usize;
    for d in 0..data.definitions() {
        let def = data.def(d);
        if def.def_type != DefType::Function
            || matches!(def.code(), Value::Null)
            || def.is_operator()
            || !def.rust().is_empty()
            || !def.native().is_empty()
        {
            continue;
        }
        let vars = def.variables();
        let mut pairs: Vec<(u16, u16)> = Vec::new();
        def.code().any_node(&mut |n| {
            if let Value::Call(g, args) = n
                && *g == guarded
                && let [x, y] = args.as_slice()
                && let (Value::Var(x), Value::Var(y)) = (x.unspan(), y.unspan())
                && x != y
            {
                pairs.push((*x, *y));
            }
            false
        });
        // `(x, y)` → `None`: the guard goes; `Some(res)`: it is `OpFreeRef(res)`.
        let mut decided: Vec<((u16, u16), Option<u16>)> = Vec::new();
        for (x, y) in pairs {
            let buffer = |b: u16| {
                vars.is_caller_hidden_buf(b)
                    && !vars.is_argument(b)
                    && !vars.is_captured(b)
                    && !vars.is_lazy_buffer(b)
                    && always_null(def.code(), b, data)
            };
            let verdict = if buffer(x) {
                Some(None)
            } else if buffer(y) && !vars.is_skip_free(x) {
                Some(Some(x))
            } else {
                None
            };
            if let Some(v) = verdict
                && !decided.iter().any(|(p, _)| *p == (x, y))
            {
                if report {
                    eprintln!(
                        "buffer-guard\t{}\t{}\t{}\t{}",
                        def.name(),
                        vars.name(x),
                        vars.name(y),
                        if v.is_none() { "nothing" } else { "plain free" }
                    );
                }
                decided.push(((x, y), v));
            }
        }
        if decided.is_empty() {
            continue;
        }
        total += decided.len();
        if report {
            continue;
        }
        let mut code = std::mem::replace(&mut data.definitions[d as usize].code, Value::Null);
        code.map_nodes(&mut |n| {
            if let Value::Call(g, args) = n
                && *g == guarded
                && let [x, y] = args.as_slice()
                && let (Value::Var(x), Value::Var(y)) = (x.unspan(), y.unspan())
                && let Some((_, v)) = decided.iter().find(|(p, _)| *p == (*x, *y))
            {
                *n = match v {
                    None => Value::Null,
                    Some(res) => Value::Call(plain, vec![Value::Var(*res)]),
                };
            }
        });
        data.definitions[d as usize].code = code;
    }
    total
}
