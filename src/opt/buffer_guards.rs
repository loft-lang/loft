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
//! Two more guards have one answer the IR states (@PLN239 P4 S1, the XS step):
//!
//! - **The answer IS the buffer.**  `v = {…; buf}` (a construction into a reuse buffer, minted
//!   only while null) followed in the same statement list by `OpFreeRefIfDistinct(v, buf)`,
//!   with neither slot written in between: `v` names `buf`'s store at the guard, which never
//!   frees, and goes.
//! - **The answer is minted, the witness never holds it.**  `OpFreeRefIfDistinct(v, w)` where
//!   every write of `v`'s slot is a null or a mint (`OpDatabase(v, …)`) and every write of `w`'s
//!   is a mint, `w` a by-value parameter or a local of the same kind: two slots that only ever
//!   receive stores minted into them never name the same live store, so the guard always frees
//!   and is the plain free of `v`.
//!
//! "A write of the slot" counts every spelling, not only `Set` ([`writes_slot`]).
//!
//! `LOFT_BUFFER_GUARDS=report` lists each decided guard without changing it; `LOFT_NO_BUFFER_GUARDS=1`
//! keeps every guard.

use crate::data::{Data, DefType, Type, Value};

/// May evaluating `code` write variable `v`'s SLOT — not a field or element through it?  A
/// `Set` (unless `fresh`: then only one of a non-null value); an operator taking the slot as its
/// destination (an init, a clear, an append, `OpPutRef`, the `&` of it, `OpCreateStack`, and —
/// unless `fresh` — a mint or a free); a call through a function value; a call handing `v` to a
/// `&` parameter; an iterator, tuple or function-value use of it.  `fresh` asks whether the slot
/// ever receives a store that was not minted into it: a null, a mint (`OpDatabase(v, …)`) and a
/// release leave it holding nothing or its own mint.
fn writes_slot(code: &Value, v: u16, data: &Data, fresh: bool) -> bool {
    let is_v = |a: &Value| matches!(a.unspan(), Value::Var(x) if *x == v);
    code.any_node(&mut |n| match n {
        Value::Set(x, val) => {
            *x == v
                && !(fresh
                    && (matches!(val.unspan(), Value::Null)
                        || matches!(val.unspan(), Value::Call(d, a) if a.is_empty()
                            && data.def(*d).name() == "OpNullRefSentinel")))
        }
        Value::CallRef(..) => true,
        Value::Iter(x, _, _, _)
        | Value::TupleGet(x, _)
        | Value::TuplePut(x, _, _)
        | Value::FnRef(_, x, _)
        | Value::FnRefDnr(x) => *x == v,
        Value::Call(d, args) if args.iter().any(is_v) => {
            let def = data.def(*d);
            let name = def.name();
            if name.starts_with("Op") {
                is_v(&args[0])
                    && (name.starts_with("OpInit")
                        || name.starts_with("OpClear")
                        || name.starts_with("OpAppend")
                        || name.starts_with("OpCreate")
                        || name.starts_with("OpPut")
                        || (!fresh
                            && (name.starts_with("OpDatabase") || name.starts_with("OpFree"))))
            } else {
                args.iter().enumerate().any(|(k, a)| {
                    is_v(a)
                        && def
                            .attributes
                            .get(k)
                            .is_none_or(|p| matches!(p.typedef.base(), Type::RefVar(_)))
                })
            }
        }
        _ => false,
    })
}

/// The value an expression answers: through spans and the tails of blocks.
fn tail(v: &Value) -> &Value {
    match v.unspan() {
        Value::Block(bl) => bl.operators.last().map_or(&Value::Null, tail),
        other => other,
    }
}

/// The answer-is-the-buffer guards: in every statement list, `Set(v, {…; buf})` followed by
/// `OpFreeRefIfDistinct(v, buf)` with no write of either slot between.  Each such guard is
/// replaced by `null` (or, in report mode, listed); answers how many.
fn drop_never_free(code: &mut Value, guarded: u32, data: &Data, report: Option<&str>) -> usize {
    let mut total = 0;
    code.map_nodes(&mut |n| {
        let (Value::Block(bl) | Value::Loop(bl)) = n else {
            return;
        };
        let ops = &mut bl.operators;
        let mut gone: Vec<usize> = Vec::new();
        for i in 0..ops.len() {
            let Value::Set(x, val) = ops[i].unspan() else {
                continue;
            };
            let Value::Var(b) = tail(val) else {
                continue;
            };
            let (x, b) = (*x, *b);
            if x == b {
                continue;
            }
            for (j, op) in ops.iter().enumerate().skip(i + 1) {
                if is_guard(op, guarded, x, b) {
                    if let Some(f) = report {
                        eprintln!("buffer-guard\t{f}\tvar {x}\tvar {b}\tnever frees");
                    } else {
                        gone.push(j);
                    }
                    total += 1;
                    break;
                }
                if writes_slot(op, x, data, false) || writes_slot(op, b, data, false) {
                    break;
                }
            }
        }
        remove_statements(ops, &gone);
    });
    total
}

/// Is `op` the guard `OpFreeRefIfDistinct(x, y)`?
fn is_guard(op: &Value, guarded: u32, x: u16, y: u16) -> bool {
    matches!(op.unspan(), Value::Call(g, a) if *g == guarded
        && matches!(a.as_slice(), [p, q]
            if matches!(p.unspan(), Value::Var(p) if *p == x)
            && matches!(q.unspan(), Value::Var(q) if *q == y)))
}

/// A decided guard that goes is REMOVED from its statement list, never replaced by `null`: the
/// guard can be the last statement of a block whose value is the statement before it
/// (`{v = …; OpEqInt(…); guard}`), and a `null` there becomes the block's value on the C backend.
fn remove_statements(ops: &mut Vec<Value>, gone: &[usize]) {
    let mut k = 0;
    ops.retain(|_| {
        k += 1;
        !gone.contains(&(k - 1))
    });
}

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
    // @PLN239 P4 S1: the answer-is-the-buffer and the minted-pair guards.
    let answers = !crate::keys::env_set("LOFT_NO_ANSWER_GUARDS");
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
        if answers {
            let mut code = std::mem::replace(&mut data.definitions[d as usize].code, Value::Null);
            let name = data.def(d).name().to_string();
            total += drop_never_free(&mut code, guarded, data, report.then_some(&name));
            data.definitions[d as usize].code = code;
        }
        let def = data.def(d);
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
            // The minted pair: `x` a local, `y` a by-value parameter or a local, each slot
            // receiving only nulls and its own mints.
            let minted = || {
                answers
                    && !vars.is_argument(x)
                    && !vars.is_captured(x)
                    && !vars.is_lazy_buffer(x)
                    && !vars.is_skip_free(x)
                    && !vars.is_captured(y)
                    && !matches!(vars.tp(y).base(), Type::RefVar(_))
                    && !writes_slot(def.code(), x, data, true)
                    && !writes_slot(def.code(), y, data, true)
            };
            let verdict = if buffer(x) {
                Some(None)
            } else if (buffer(y) && !vars.is_skip_free(x)) || minted() {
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
        apply(&mut code, &decided, guarded, plain);
        data.definitions[d as usize].code = code;
    }
    total
}

/// Rewrite every guard over a decided pair: `None` goes, `Some(res)` is `OpFreeRef(res)`.
fn apply(code: &mut Value, decided: &[((u16, u16), Option<u16>)], guarded: u32, plain: u32) {
    code.map_nodes(&mut |n| {
        // A guard that goes, standing as a statement: removed (`remove_statements`).
        if let Value::Block(bl) | Value::Loop(bl) = n {
            let gone: Vec<usize> = (0..bl.operators.len())
                .filter(|&j| {
                    decided.iter().any(|((x, y), v)| {
                        v.is_none() && is_guard(&bl.operators[j], guarded, *x, *y)
                    })
                })
                .collect();
            remove_statements(&mut bl.operators, &gone);
        }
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
}
