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
//! And one the callee's summary states (@PLN239 P4 S1, the reuse summary):
//!
//! - **The answer is the live buffer.**  `b` made live in a statement list (`if OpRefIsNull(b)
//!   { OpDatabase(b, …) } else OpClear(b, …)`, the pooled buffer, or a plain mint), then
//!   `v = f(…, b)` where `f` answers its buffer on every exit ([`answers_live_buffer`]), then
//!   `OpFreeRefIfDistinct(v, b)` or `(b, v)`, with neither slot written between: `v` names
//!   `b`'s store at the guard, which never frees, and goes.
//!
//! `LOFT_BUFFER_GUARDS=report` lists each decided guard without changing it; `LOFT_NO_BUFFER_GUARDS=1`
//! keeps every guard, `LOFT_NO_LIVE_BUFFER_GUARDS=1` the live-buffer ones; `LOFT_BUFFER_GUARDS=trace`
//! lists the live-buffer guards as it removes them, `LOFT_LIVE_BUFFER_MISSES=1` the ones it keeps
//! and why.

use crate::data::{Data, DefType, Type, Value};

/// May evaluating `code` write variable `v`'s SLOT — not a field or element through it?  A
/// `Set` (unless `fresh`: then only one of a non-null value); an operator taking the slot as its
/// destination (an init, a clear, an append, `OpPutRef`, the `&` of it, `OpCreateStack`, and —
/// unless `fresh` — a mint or a free); a call through a function value; a call handing `v` to a
/// `&` parameter; an iterator, tuple or function-value use of it.  `fresh` asks whether the slot
/// ever receives a store that was not minted into it: a null, a mint (`OpDatabase(v, …)`) and a
/// release leave it holding nothing or its own mint.
fn writes_slot(code: &Value, v: u16, data: &Data, fresh: bool) -> bool {
    code.any_node(&mut |n| writes_slot_here(n, v, data, fresh))
}

/// [`writes_slot`] for the node itself, not its children.
pub(crate) fn writes_slot_here(node: &Value, slot: u16, data: &Data, fresh: bool) -> bool {
    let is_v = |arg: &Value| matches!(arg.unspan(), Value::Var(x) if *x == slot);
    match node {
        Value::Set(target, val) => {
            *target == slot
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
        | Value::FnRefDnr(x) => *x == slot,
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
    }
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

/// @PLN239 P4 S1, the reuse summary — does every exit of `d` answer the store its caller handed
/// it as its hidden buffer, whenever that store is live at the call?  So a call `v = d(…, b)`
/// over a live `b` binds `v` to `b`'s store.
///
/// The buffer's slot is never rebound, freed, or handed to a `&` parameter or a function
/// value, and is minted into only in the null-guarded form (`buffer_mint_if_absent`), which
/// over a live store does nothing — so the store at every exit is the store handed in.  An
/// exit answers the buffer as the buffer variable, a local every assignment of which answers
/// it, the field view `OpGetField(buf, 0, …)`, a block or both arms of an `if` that do, or a
/// chain call handed the buffer (as its last argument only) to a callee this summary holds
/// for.  Anything else answers `false`, and so does a cycle of chain calls: a `false` keeps
/// the guard, which frees exactly as before.
pub(crate) fn answers_live_buffer(data: &Data, d: u32, active: &mut Vec<u32>) -> bool {
    live_buffer_verdict(data, d, active).is_ok()
}

/// The frees of `buf` under `if OpDistinctStore(buf, w)`, `w = OpRefAlias(buf)` bound once:
/// the rebound-parameter release, which runs only once the buffer names another store — over
/// a live buffer [`live_buffer_verdict`] rules that out, so these frees never run there.
fn witnessed_frees(
    code: &Value,
    buf: u16,
    assigns: &std::collections::HashMap<u16, Vec<&Value>>,
    data: &Data,
) -> usize {
    let is_buf = |a: &Value| matches!(a.unspan(), Value::Var(x) if *x == buf);
    let Some(witness) = assigns.iter().find_map(|(w, vals)| {
        matches!(vals.as_slice(), [val] if matches!(val.unspan(), Value::Call(f, a)
            if data.def(*f).name() == "OpRefAlias" && matches!(a.as_slice(), [x] if is_buf(x))))
        .then_some(*w)
    }) else {
        return 0;
    };
    let mut frees = 0usize;
    code.any_node(&mut |n| {
        if let Value::If(c, then, _) = n
            && matches!(c.unspan(), Value::Call(f, a) if data.def(*f).name() == "OpDistinctStore"
                && matches!(a.as_slice(), [x, y] if is_buf(x)
                    && matches!(y.unspan(), Value::Var(y) if *y == witness)))
        {
            then.any_node(&mut |m| {
                if matches!(m, Value::Call(f, a) if data.def(*f).name().starts_with("OpFree")
                    && a.first().is_some_and(is_buf))
                {
                    frees += 1;
                }
                false
            });
        }
        false
    });
    frees
}

/// [`answers_live_buffer`], with the reason for a `false` (the report mode's census).
fn live_buffer_verdict(data: &Data, d: u32, active: &mut Vec<u32>) -> Result<(), &'static str> {
    if active.contains(&d) {
        return Err("cycle");
    }
    let def = data.def(d);
    if def.def_type != DefType::Function || matches!(def.code(), Value::Null) {
        return Err("no body");
    }
    let vars = def.variables();
    let Some(buf) = def
        .hidden_return_buffer_attr()
        .and_then(|i| def.attributes().get(i))
        .map(|a| vars.var(&a.name))
        .filter(|&v| v != u16::MAX)
    else {
        return Err("no buffer");
    };
    let code = def.code();
    let mint = data.def_nr("OpDatabase");
    let is_buf = |a: &Value| matches!(a.unspan(), Value::Var(x) if *x == buf);
    // Every write of the slot: none but the null-guarded mint.
    let mut guarded_mints = 0usize;
    code.any_node(&mut |n| {
        if buffer_mint_if_absent(n, buf, mint) {
            guarded_mints += 1;
        }
        false
    });
    let mut assigns: std::collections::HashMap<u16, Vec<&Value>> = std::collections::HashMap::new();
    let mut exits: Vec<&Value> = Vec::new();
    code.any_node(&mut |n| {
        match n {
            Value::Set(v, val) => assigns.entry(*v).or_default().push(val),
            Value::Return(e) => exits.push(e),
            _ => {}
        }
        false
    });
    let witnessed_frees = witnessed_frees(code, buf, &assigns, data);
    let mut mints = 0usize;
    let mut frees = 0usize;
    let mut rebinds: Vec<&Value> = Vec::new();
    let written = code.any_node(&mut |n| match n {
        Value::Set(x, val) if *x == buf => {
            rebinds.push(val);
            false
        }
        Value::Call(f, a)
            if a.first().is_some_and(is_buf) && data.def(*f).name().starts_with("OpFree") =>
        {
            frees += 1;
            false
        }
        Value::Call(f, a) if *f == mint && a.first().is_some_and(is_buf) => {
            mints += 1;
            false
        }
        _ => writes_slot_here(n, buf, data, true),
    });
    if written {
        return Err("written");
    }
    if frees != witnessed_frees {
        return Err("freed");
    }
    if mints != guarded_mints {
        return Err("unguarded mint");
    }
    let Value::Block(body) = code.unspan() else {
        return Err("no body");
    };
    if let Some(last) = body.operators.last()
        && !matches!(last.unspan(), Value::Return(_))
    {
        exits.push(last);
    }
    if exits.is_empty() {
        return Err("no exit");
    }
    active.push(d);
    let mut seen = Vec::new();
    // A rebind of the buffer to a value that answers it (`cv = lit(t)` over `cv`'s own
    // buffer) leaves the slot naming the same store.
    let kept = rebinds
        .iter()
        .all(|val| exit_answers(data, buf, &assigns, &mut seen, active, val));
    let all = kept
        && exits
            .iter()
            .all(|e| exit_answers(data, buf, &assigns, &mut seen, active, e));
    active.pop();
    if !kept {
        return Err("rebound");
    }
    if all {
        Ok(())
    } else {
        Err("an exit answers another store")
    }
}

/// The exit walk of [`answers_live_buffer`].
fn exit_answers(
    data: &Data,
    buf: u16,
    assigns: &std::collections::HashMap<u16, Vec<&Value>>,
    seen: &mut Vec<u16>,
    active: &mut Vec<u32>,
    v: &Value,
) -> bool {
    match v.unspan() {
        Value::Var(x) if *x == buf => true,
        Value::Var(x) => {
            if seen.contains(x) {
                return false;
            }
            let Some(vals) = assigns.get(x) else {
                return false;
            };
            seen.push(*x);
            let all = vals
                .iter()
                .all(|val| exit_answers(data, buf, assigns, seen, active, val));
            seen.pop();
            all
        }
        Value::Return(e) => exit_answers(data, buf, assigns, seen, active, e),
        Value::Block(b) => b
            .operators
            .last()
            .is_some_and(|last| exit_answers(data, buf, assigns, seen, active, last)),
        Value::Insert(ls) => ls
            .last()
            .is_some_and(|last| exit_answers(data, buf, assigns, seen, active, last)),
        Value::If(_, then, other) => {
            exit_answers(data, buf, assigns, seen, active, then)
                && exit_answers(data, buf, assigns, seen, active, other)
        }
        Value::Call(f, args) => {
            let def = data.def(*f);
            if def.name() == "OpGetField" {
                matches!(args.get(1).map(Value::unspan), Some(Value::Int(0)))
                    && args
                        .first()
                        .is_some_and(|a| exit_answers(data, buf, assigns, seen, active, a))
            } else if def.name().starts_with("n_") {
                let Some((last, rest)) = args.split_last() else {
                    return false;
                };
                matches!(last.unspan(), Value::Var(x) if *x == buf)
                    && !rest.iter().any(|a| a.reads_var(buf))
                    && answers_live_buffer(data, *f, active)
            } else {
                false
            }
        }
        _ => false,
    }
}

/// Is `n` the null-guarded mint into `buf` — `if if OpRefIsNull(buf) false else
/// OpConvBoolFromRef(buf) null else OpDatabase(buf, …)` — which over a live store does nothing?
fn buffer_mint_if_absent(n: &Value, buf: u16, mint: u32) -> bool {
    let Value::If(cond, then, other) = n else {
        return false;
    };
    let is_buf = |a: &Value| matches!(a.unspan(), Value::Var(x) if *x == buf);
    let mints =
        matches!(other.unspan(), Value::Call(f, a) if *f == mint && a.first().is_some_and(is_buf));
    let present_test = matches!(cond.unspan(), Value::If(c, t, e)
        if matches!(c.unspan(), Value::Call(_, a) if a.len() == 1 && is_buf(&a[0]))
        && matches!(t.unspan(), Value::Boolean(false))
        && matches!(e.unspan(), Value::Call(_, a) if a.len() == 1 && is_buf(&a[0])));
    mints && present_test && matches!(then.unspan(), Value::Null)
}

/// Does statement `op` leave `b` naming a live store: the pooled buffer's `if
/// OpRefIsNull(b) { OpDatabase(b, …) } else OpClear…(b, …)`, or a plain `OpDatabase(b, …)`?
fn makes_live(op: &Value, b: u16, data: &Data) -> bool {
    let is_b = |a: &Value| matches!(a.unspan(), Value::Var(x) if *x == b);
    // A mint arm is a block or an `Insert` of statements: its last one mints.
    let last = |v: &Value| -> Value {
        match v.unspan() {
            Value::Insert(ls) => ls.last().map_or(Value::Null, |l| tail(l).clone()),
            other => tail(other).clone(),
        }
    };
    let mint = |v: &Value| {
        matches!(last(v), Value::Call(f, a) if data.def(f).name() == "OpDatabase"
            && a.first().is_some_and(is_b))
    };
    match op.unspan() {
        Value::If(cond, then, other) => {
            matches!(cond.unspan(), Value::Call(f, a)
                if data.def(*f).name() == "OpRefIsNull" && a.len() == 1 && is_b(&a[0]))
                && mint(then)
                && matches!(last(other), Value::Call(f, a)
                    if data.def(f).name().starts_with("OpClear") && a.first().is_some_and(is_b))
        }
        _ => mint(op),
    }
}

/// The live-buffer guards: in every statement list, `b` made live ([`makes_live`]), then
/// `Set(v, f(…, b))` with `f` answering its buffer ([`answers_live_buffer`]), then the guard
/// `OpFreeRefIfDistinct(v, b)` or `(b, v)`, with neither slot written between.  Each such guard
/// is removed (or, in report mode, listed); answers how many.
fn drop_live_buffer(code: &mut Value, guarded: u32, data: &Data, name: &str, mode: Live) -> usize {
    let mut total = 0;
    code.map_nodes(&mut |n| {
        let (Value::Block(bl) | Value::Loop(bl)) = n else {
            return;
        };
        let ops = &mut bl.operators;
        let mut gone: Vec<usize> = Vec::new();
        for i in 0..ops.len() {
            let Value::Set(v, val) = ops[i].unspan() else {
                continue;
            };
            let Value::Call(f, args) = tail(val) else {
                continue;
            };
            let Some(Value::Var(b)) = args.last().map(Value::unspan) else {
                continue;
            };
            let (v, b, f) = (*v, *b, *f);
            if v == b || args[..args.len() - 1].iter().any(|a| a.reads_var(b)) {
                continue;
            }
            // `b` live at the call: made live earlier in this list, untouched since.
            let live = ops[..i]
                .iter()
                .rposition(|op| makes_live(op, b, data))
                .is_some_and(|k| {
                    !ops[k + 1..i]
                        .iter()
                        .any(|op| writes_slot(op, b, data, false))
                });
            let verdict = live_buffer_verdict(data, f, &mut Vec::new());
            if !live || verdict.is_err() {
                if mode == Live::Misses
                    && ops[i + 1..]
                        .iter()
                        .any(|op| is_guard(op, guarded, v, b) || is_guard(op, guarded, b, v))
                {
                    let why = if live {
                        verdict.err().unwrap_or("")
                    } else {
                        "not live"
                    };
                    eprintln!(
                        "live-buffer-miss\t{name}\t{}\tvar {v}\tvar {b}\t{why}",
                        data.def(f).name()
                    );
                }
                continue;
            }
            for (j, op) in ops.iter().enumerate().skip(i + 1) {
                if is_guard(op, guarded, v, b) || is_guard(op, guarded, b, v) {
                    if matches!(mode, Live::Report | Live::Trace) {
                        eprintln!("buffer-guard\t{name}\tvar {v}\tvar {b}\tthe live buffer");
                    }
                    if matches!(mode, Live::Rewrite | Live::Trace) {
                        gone.push(j);
                    }
                    total += 1;
                    continue;
                }
                if writes_slot(op, v, data, false) || writes_slot(op, b, data, false) {
                    break;
                }
            }
        }
        remove_statements(ops, &gone);
    });
    total
}

/// What [`drop_live_buffer`] does with a guard it decides: remove it, list it, both
/// (`LOFT_BUFFER_GUARDS=trace`), or list only the guards it keeps, with the reason
/// (`LOFT_LIVE_BUFFER_MISSES=1`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Live {
    Rewrite,
    Report,
    Trace,
    Misses,
}

impl Live {
    /// The rewrite, or the listing `LOFT_BUFFER_GUARDS=report|trace` asks for.
    fn from_env() -> Live {
        match std::env::var("LOFT_BUFFER_GUARDS").as_deref() {
            Ok("report") => Live::Report,
            Ok("trace") => Live::Trace,
            _ => Live::Rewrite,
        }
    }
}

/// `LOFT_LIVE_BUFFER_MISSES=1`: every guard left over a call's buffer, with the reason the
/// live-buffer rule keeps it — read after every rule here has run, and changing nothing.
fn live_buffer_misses(data: &Data, guarded: u32) {
    for d in 0..data.definitions() {
        if data.def(d).def_type != DefType::Function {
            continue;
        }
        let mut code = data.def(d).code().clone();
        let name = data.def(d).name().to_string();
        drop_live_buffer(&mut code, guarded, data, &name, Live::Misses);
    }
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
            if !crate::keys::env_set("LOFT_NO_LIVE_BUFFER_GUARDS") {
                total += drop_live_buffer(&mut code, guarded, data, &name, Live::from_env());
            }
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
    if crate::keys::env_set("LOFT_LIVE_BUFFER_MISSES") {
        live_buffer_misses(data, guarded);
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
