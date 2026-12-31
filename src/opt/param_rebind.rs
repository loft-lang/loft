// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps): a guard whose answer the compiler knows
//! A rebound buffer parameter's store, owned by a slot of its own (@PLN239 P4 S2,
//! `@FR-O-Buffer`).
//!
//! A hidden buffer parameter `c` rebound in the body holds the caller's store until its first
//! rebind and a store of its own after it; a visible parameter is never rebound
//! (`@FR-F-ParamNoAssign`).  The scope pass records the caller's store at entry,
//! `OpPutRef(w, c)`, and guards every release of `c` against it: `OpFreeRefIfDistinct(c, w)`
//! before each rebind (the store the previous rebind made) and at each exit.  The guard asks at
//! run time whether `c` was rebound.
//!
//! Where every rebind makes a store the caller does not hold, `w` can OWN that store instead:
//! null at entry, `OpPutRef(w, c)` after each rebind, and each guard the plain `OpFreeRef(w)`.
//! The witness stops being `skip_free` (it was, so as never to free the caller's store).
//! At every guard `w` then holds exactly the store the guard would free, and the sentinel where
//! it would free nothing (a free of the sentinel is a no-op on both backends,
//! `@FR-H-FreeNull`).  So the release is decided at compile time and nothing is told apart at
//! run time.
//!
//! A rebind makes a store the caller does not hold when it is a mint into `c`
//! (`OpInitRefSentinel(c); OpDatabase(c, …)`) or a call `c = f(…, buf)` whose callee answers
//! its buffer on every exit ([`answers_live_buffer`]) and whose `buf` is a local that only
//! callees write.  Anything else keeps the guards: a rebind to another parameter or to a call
//! that may answer an argument (`c = pick(c, d)`), `c` written any other way, or `w` named
//! anywhere but its init, the entry put and the guards — which is how a returned parameter
//! (`if OpDistinctStore(c, w) …` at the exit) stays as it is.
//!
//! `LOFT_NO_PARAM_REBIND_OWNER=1` keeps every guard; `LOFT_PARAM_REBIND=report` lists the
//! parameters it rewrites, `LOFT_PARAM_REBIND=misses` the ones it keeps and why.
//!
//! **A parameter never rebound** ([`fold_kept_params`]).  The entry witness is taken for every
//! heap parameter a release may name — a promoted return buffer handed on to a call
//! (`fn chain(i) -> V { make(i) }`) among them — and each release asks
//! `if OpDistinctStore(c, w) …`.  Where nothing in the body can make `c` name another store,
//! `c` and `w` name the caller's store at every compare after the entry put: the compare is
//! false, and the guarded release is the empty `else`.  "Can make `c` name another store" is
//! [`rebinds_slot`] over the body with those releases taken out — a `Set`, a mint, a free, an
//! `&` pass, a call through a function value — so a writer it does not know keeps the guard.
//! `LOFT_NO_KEPT_PARAM_GUARDS=1` keeps them; `LOFT_PARAM_REBIND=report` lists them too.

use crate::data::{Data, DefType, Type, Value};
use crate::live_buffer::{answer_buffer, answers_live_buffer};
use crate::use_analysis::writes_slot_here;

struct Ops {
    field: u32,
    guarded: u32,
    put: u32,
    free: u32,
    sentinel: u32,
    mint: u32,
    null_ref: u32,
    alias: u32,
    distinct: u32,
}

fn var_is(v: &Value, x: u16) -> bool {
    matches!(v.unspan(), Value::Var(y) if *y == x)
}

fn call_is(v: &Value, op: u32, args: &[u16]) -> bool {
    matches!(v.unspan(), Value::Call(g, a) if *g == op && a.len() == args.len()
        && a.iter().zip(args).all(|(p, q)| var_is(p, *q)))
}

/// The heap parameters a function records at entry: `OpPutRef(w, c)`, `c` a by-value
/// argument, `w` a local.
fn entry_witnesses(code: &Value, data: &Data, ops: &Ops, d: u32) -> Vec<(u16, u16)> {
    let vars = data.body(d).variables();
    let mut found = Vec::new();
    code.any_node(&mut |n| {
        if let Value::Call(g, a) = n
            && *g == ops.put
            && let [w, c] = a.as_slice()
            && let (Value::Var(w), Value::Var(c)) = (w.unspan(), c.unspan())
            && vars.is_argument(*c)
            && !vars.is_argument(*w)
            && !vars.is_captured(*c)
            && !vars.is_captured(*w)
            && !matches!(vars.tp(*c).base(), Type::RefVar(_))
        {
            found.push((*c, *w));
        }
        false
    });
    found
}

/// A local `buf` that only a call writes: its init, its frees and the call arguments are all it
/// is named in, so its store is one a callee minted and never the caller's.
fn fresh_buffer(code: &Value, buf: u16, data: &Data, d: u32, free: u32) -> bool {
    let vars = data.body(d).variables();
    if vars.is_argument(buf) || vars.is_captured(buf) {
        return false;
    }
    let mut ok = true;
    code.any_node(&mut |n| {
        match n {
            Value::Set(x, val) if *x == buf => {
                ok &= matches!(val.unspan(), Value::Null);
            }
            // A free of the buffer (on a path the call did not run, where it is null) puts no
            // store into it.
            Value::Call(g, a) if *g == free && a.len() == 1 && var_is(&a[0], buf) => {}
            Value::Call(g, a) if a.iter().any(|x| var_is(x, buf)) => {
                // Only as a user callee's last argument, its buffer.
                ok &= !data.def(*g).name().starts_with("Op")
                    && a.iter().filter(|x| var_is(x, buf)).count() == 1
                    && a.last().is_some_and(|x| var_is(x, buf));
            }
            Value::Iter(x, ..)
            | Value::TupleGet(x, _)
            | Value::TuplePut(x, _, _)
            | Value::FnRef(_, x, _)
            | Value::FnRefDnr(x) => ok &= *x != buf,
            _ => {}
        }
        false
    });
    ok
}

/// The statements of a statement list: a block's, a loop's or an `Insert`'s, through a `Span`.
fn list(n: &Value) -> Option<&[Value]> {
    match n.unspan() {
        Value::Block(bl) | Value::Loop(bl) => Some(&bl.operators),
        Value::Insert(ops) => Some(ops),
        _ => None,
    }
}

/// [`list`] for the rewrite, which runs under `map_nodes`.  A `Span` answers none: `map_nodes`
/// visits the list it wraps next, so peeling it here would rewrite that list twice.
fn list_mut(n: &mut Value) -> Option<&mut Vec<Value>> {
    match n {
        Value::Block(bl) | Value::Loop(bl) => Some(&mut bl.operators),
        Value::Insert(ops) => Some(ops),
        Value::Span(_) => None,
        _ => None,
    }
}

/// A rebind of `c` in a statement list, found at its guard.
#[derive(Clone, Copy)]
struct Rebind {
    /// The statement after which `c` names its new store.
    value: usize,
    /// The writes of `c`'s slot the sequence makes (the guard not counted).
    writes: usize,
    /// Its store is one the caller does not hold.
    fresh: bool,
}

/// The rebind that starts with the guard `stmts[at]`, if it is not an exit's guard:
/// `OpInitRefSentinel(c)` then a mint into `c` or `c = f(…, buf)`; or a vector's
/// `OpDatabase(x, …)` then `c = OpGetField(x, 0, …)`.
fn rebind_at(stmts: &[Value], at: usize, param: u16, wit: u16, cx: &Cx) -> Option<Rebind> {
    let ops = cx.ops;
    let next = stmts.get(at + 1)?;
    let value = stmts.get(at + 2);
    if call_is(next, ops.sentinel, &[param]) {
        let fresh = value.is_some_and(|v| fresh_rebind(v, param, wit, cx));
        return Some(Rebind {
            value: at + 2,
            writes: 2,
            fresh,
        });
    }
    if let Value::Call(op, args) = next.unspan()
        && *op == ops.mint
        && let Some(Value::Var(db)) = args.first().map(Value::unspan)
        && *db != param
        && let Some(Value::Set(target, val)) = value.map(Value::unspan)
        && *target == param
        && matches!(val.unspan(), Value::Call(get, get_args) if *get == ops.field
            && get_args.first().is_some_and(|v| var_is(v, *db)))
    {
        let fresh = minted_only(cx.code, *db, cx);
        return Some(Rebind {
            value: at + 2,
            writes: 1,
            fresh,
        });
    }
    None
}

/// The rebind that ends with the DEFERRED release `stmts[at]`: `keep` takes the store `c` held,
/// `c` is detached and given its value, and the release then reads the keep —
/// `OpPutRef(k, c); OpInitRefSentinel(c); c = …; OpFreeRefIfDistinct(k, w)` — the order a value
/// that reads `c`'s store needs (`@FR-O-Detach`).  The keep is named
/// nowhere else but its null init.  `c` names its new store after the release.
fn deferred_at(stmts: &[Value], at: usize, param: u16, wit: u16, cx: &Cx) -> Option<(Rebind, u16)> {
    let Value::Call(g, a) = stmts.get(at)?.unspan() else {
        return None;
    };
    let [Value::Var(keep), Value::Var(x)] = [a.first()?.unspan(), a.get(1)?.unspan()] else {
        return None;
    };
    if *g != cx.ops.guarded || a.len() != 2 || *x != wit || *keep == param || *keep == wit || at < 3
    {
        return None;
    }
    let value = &stmts[at - 1];
    if !call_is(&stmts[at - 3], cx.ops.put, &[*keep, param])
        || !call_is(&stmts[at - 2], cx.ops.sentinel, &[param])
        || !matches!(value.unspan(), Value::Set(t, _) if *t == param)
    {
        return None;
    }
    let mut named = 0usize;
    let mut other = false;
    cx.code.any_node(&mut |n| {
        match n {
            Value::Var(y) if y == keep => named += 1,
            Value::Set(y, val) if y == keep => other |= !matches!(val.unspan(), Value::Null),
            Value::Iter(y, ..)
            | Value::TupleGet(y, _)
            | Value::TuplePut(y, _, _)
            | Value::FnRef(_, y, _)
            | Value::FnRefDnr(y) => other |= y == keep,
            _ => {}
        }
        false
    });
    if other || named != 2 {
        return None;
    }
    let rebind = Rebind {
        value: at,
        writes: 2,
        fresh: fresh_rebind(value, param, wit, cx),
    };
    Some((rebind, *keep))
}

/// A local that only ever holds null or a store minted into it.
fn minted_only(code: &Value, x: u16, cx: &Cx) -> bool {
    let vars = cx.data.body(cx.d).variables();
    if vars.is_argument(x) || vars.is_captured(x) {
        return false;
    }
    !code.any_node(&mut |n| match n {
        Value::Set(y, val) => *y == x && !matches!(val.unspan(), Value::Null),
        Value::Call(g, a) => {
            *g != cx.ops.mint
                && a.first().is_some_and(|v| var_is(v, x))
                && writes_slot_here(n, x, cx.data, true)
        }
        _ => false,
    })
}

/// Is `op` the value of a rebind that makes a store the caller does not hold?  It runs after
/// `OpInitRefSentinel(c)`, so `c`'s slot is null while the value is built.  Fresh are:
/// - a mint into `c`;
/// - a call answering a fresh buffer of this frame's;
/// - `null`: no store, or for a keyed or vector local one minted into the null slot
///   (`gen_keyed_null`);
/// - another variable bound as the copy `bind_lowering::re_bind` answers (`ReArm::VarCopy`, the
///   one decision both backends emit: `OpBindOrCopy` with the source as its own witness,
///   `loft_bind_copy`), which is a fresh store or null (`@C181`, `@FR-B-Copy`);
/// - a construction block whose result is a local only ever minted into (an enum variant's
///   literal).
///
/// Anything else may be a store the caller holds, and keeps its guards.
fn fresh_rebind(op: &Value, param: u16, wit: u16, cx: &Cx) -> bool {
    match op.unspan() {
        Value::Call(mint, args) => {
            *mint == cx.ops.mint && args.first().is_some_and(|arg| var_is(arg, param))
        }
        Value::Set(target, val) if *target == param => match val.unspan() {
            Value::Null => true,
            Value::Call(callee, args) if args.is_empty() && *callee == cx.ops.null_ref => true,
            Value::Var(src) => {
                *src != wit
                    && matches!(
                        crate::bind_lowering::re_bind(
                            cx.data,
                            cx.d,
                            cx.data.body(cx.d).variables(),
                            param,
                            val
                        )
                        .arm,
                        crate::bind_lowering::ReArm::VarCopy { .. }
                    )
            }
            Value::Block(bl) => matches!(bl.operators.last().map(Value::unspan),
                Some(Value::Var(x)) if *x != param && *x != wit && minted_only(cx.code, *x, cx)),
            Value::Call(callee, args) => {
                let Some(buf) = answer_buffer(cx.data, *callee, args) else {
                    return false;
                };
                buf != param
                    && buf != wit
                    && !args[..args.len() - 1].iter().any(|arg| var_is(arg, buf))
                    && cx.data.def(*callee).def_type == DefType::Function
                    && answers_live_buffer(cx.data, *callee, &mut Vec::new())
                    && fresh_buffer(cx.code, buf, cx.data, cx.d, cx.ops.free)
            }
            _ => false,
        },
        _ => false,
    }
}

/// A write that can change which store `c` names: `writes_slot_here`, less the operations
/// that only change the contents of the store it names (`OpClear*`, `OpAppend*`).
fn rebinds_slot(n: &Value, c: u16, data: &Data) -> bool {
    writes_slot_here(n, c, data, false)
        && !matches!(n, Value::Call(g, a) if a.first().is_some_and(|x| var_is(x, c))
            && { let name = data.def(*g).name(); name.starts_with("OpClear") || name.starts_with("OpAppend") })
}

/// Is a guard that rebinds nothing the frame's last word on `c`?  After it the list holds only
/// other releases and then a `return`, or the body's own end.  The guard frees `c`'s store
/// and, on the interpreter, resets `c`; the plain free of `w` frees the store and leaves `c`
/// naming it, so nothing may read `c` after it: a tail self-jump (`@FR-R-TailSelf`) that
/// continues the body does.
fn exit_release(rest: &[Value], c: u16, top: bool, cx: &Cx) -> bool {
    let reads_c = |v: &Value| v.any_node(&mut |n| matches!(n, Value::Var(x) if *x == c));
    for (k, op) in rest.iter().enumerate() {
        match op.unspan() {
            Value::Return(e) => return !reads_c(e),
            Value::Call(g, a)
                if cx.data.def(*g).name().starts_with("OpFree") && !a.iter().any(reads_c) => {}
            Value::Var(x) if top && k + 1 == rest.len() => return *x != c,
            _ => return false,
        }
    }
    top
}

/// What the checks read: the function, its body, the operators.
struct Cx<'a> {
    data: &'a Data,
    d: u32,
    code: &'a Value,
    ops: &'a Ops,
}

/// Why the pair `(c, w)` keeps its guards, or `Ok` with the number of rebinds.
fn verdict(c: u16, w: u16, cx: &Cx) -> Result<usize, &'static str> {
    let (code, ops) = (cx.code, cx.ops);
    // `w`: its null init, the entry put, and the guards — every `Var(w)` one of those.
    let mut uses = 0usize;
    let mut allowed = 0usize;
    let mut bad_init = false;
    let mut puts = 0usize;
    let mut releases = 0usize;
    code.any_node(&mut |n| {
        match n {
            Value::Var(x) if *x == w => uses += 1,
            Value::Set(x, val) if *x == w => bad_init |= !matches!(val.unspan(), Value::Null),
            Value::Iter(x, ..)
            | Value::TupleGet(x, _)
            | Value::TuplePut(x, _, _)
            | Value::FnRef(_, x, _)
            | Value::FnRefDnr(x) => bad_init |= *x == w,
            _ if call_is(n, ops.guarded, &[c, w]) => allowed += 1,
            // A deferred release `OpFreeRefIfDistinct(keep, w)`; each must be one
            // (`deferred_at`), counted below.
            Value::Call(g, a)
                if *g == ops.guarded
                    && a.len() == 2
                    && var_is(&a[1], w)
                    && matches!(a[0].unspan(), Value::Var(k) if *k != c && *k != w) =>
            {
                allowed += 1;
                releases += 1;
            }
            _ if call_is(n, ops.put, &[w, c]) => {
                allowed += 1;
                puts += 1;
            }
            _ => {}
        }
        false
    });
    // The entry put is a statement of its own, so the rewrite can take it out.
    let mut put_statements = 0usize;
    code.any_node(&mut |n| {
        if let Some(o) = list(n) {
            put_statements += o.iter().filter(|s| call_is(s, ops.put, &[w, c])).count();
        }
        false
    });
    if bad_init || uses != allowed || puts != 1 || put_statements != 1 {
        return Err("witness used");
    }
    let mut writes = 0usize;
    code.any_node(&mut |n| {
        writes += usize::from(rebinds_slot(n, c, cx.data));
        false
    });
    let top = list(code).map_or(std::ptr::null(), <[Value]>::as_ptr);
    let (mut rebinds, mut guards, mut expected, mut fresh, mut last) =
        (0usize, 0usize, 0usize, true, true);
    let mut deferred = 0usize;
    code.any_node(&mut |n| {
        if let Some(o) = list(n) {
            for i in 0..o.len() {
                if let Some((r, _)) = deferred_at(o, i, c, w, cx) {
                    deferred += 1;
                    rebinds += 1;
                    expected += r.writes;
                    fresh &= r.fresh;
                    continue;
                }
                if !call_is(&o[i], ops.guarded, &[c, w]) {
                    continue;
                }
                guards += 1;
                if let Some(r) = rebind_at(o, i, c, w, cx) {
                    rebinds += 1;
                    expected += r.writes;
                    fresh &= r.fresh;
                } else {
                    last &= exit_release(&o[i + 1..], c, std::ptr::eq(o.as_ptr(), top), cx);
                }
            }
        }
        false
    });
    if deferred != releases {
        return Err("witness used");
    }
    if !fresh {
        return Err("rebind to a store the caller may hold");
    }
    if !last {
        return Err("read after its release");
    }
    if rebinds == 0 {
        return Err("no rebind");
    }
    // Each guard and each rebind's own writes; nothing else may change what `c` names.
    if writes != guards + expected {
        return Err("written");
    }
    Ok(rebinds)
}

/// A statement the witness's save may move past: it does not name `w`, nothing in it leaves
/// the list (a `return`, `break`, `continue` or `yield` would reach a release of `w` without the
/// save), and it does not change which store `c` names — a later rebind's detach, met where a
/// rebind's release is deferred past its value: the save moved past it saved the sentinel.
fn put_may_pass(s: &Value, w: u16, c: u16, data: &Data) -> bool {
    !s.any_node(&mut |n| {
        matches!(
            n,
            Value::Return(_) | Value::Break(_) | Value::Continue(_) | Value::Yield(_)
        ) || matches!(n, Value::Var(x) | Value::Set(x, _) if *x == w)
            || rebinds_slot(n, c, data)
    })
}

/// The rewrite of one accepted pair, over every statement list.
fn apply(code: &mut Value, param: u16, wit: u16, cx_ops: &Ops, data: &Data, def_nr: u32) {
    // The rebind positions are read on a copy, so the checks see the body as it was.
    let snapshot = code.clone();
    let cx = Cx {
        data,
        d: def_nr,
        code: &snapshot,
        ops: cx_ops,
    };
    code.map_nodes(&mut |node| {
        // A block with a value ends in it: the save stays before that statement.
        let has_value = matches!(node, Value::Block(bl) if !matches!(bl.result.base(), Type::Void));
        let Some(stmts) = list_mut(node) else {
            return;
        };
        // The save goes after the rebind's value and the statements after it that it may pass
        // (`put_may_pass`), up to the next that names `w` — a release — and never past a
        // value block's last statement, which is its value.  The C writer reads the
        // statements around a rebind as one run (a record's field inits after its mint, a
        // literal's pushes and the appends after it), which a save between them would break.
        let end = stmts.len().saturating_sub(usize::from(has_value));
        let deferred: Vec<(usize, u16)> = (0..stmts.len())
            .filter_map(|at| deferred_at(stmts, at, param, wit, &cx).map(|(_, k)| (at, k)))
            .collect();
        // A deferred rebind's save goes right after its release: the value is complete there,
        // and the statements after it are the next rebind's.
        let saves: Vec<usize> = (0..stmts.len())
            .filter_map(|at| {
                if deferred.iter().any(|(d, _)| *d == at) {
                    return Some(at);
                }
                if !call_is(&stmts[at], cx.ops.guarded, &[param, wit]) {
                    return None;
                }
                rebind_at(stmts, at, param, wit, &cx).map(|r| {
                    let mut pos = r.value;
                    while pos + 1 < end && put_may_pass(&stmts[pos + 1], wit, param, data) {
                        pos += 1;
                    }
                    pos
                })
            })
            .collect();
        let old = std::mem::take(stmts);
        for (idx, mut op) in old.into_iter().enumerate() {
            if call_is(&op, cx.ops.put, &[wit, param])
                || deferred
                    .iter()
                    .any(|(_, k)| call_is(&op, cx.ops.put, &[*k, param]))
            {
                // A save that moved up to a dropped statement stays in its place.
                if saves.contains(&idx) {
                    stmts.push(Value::Call(
                        cx.ops.put,
                        vec![Value::Var(wit), Value::Var(param)],
                    ));
                }
                continue;
            }
            if call_is(&op, cx.ops.guarded, &[param, wit])
                || deferred.iter().any(|(d, _)| *d == idx)
            {
                *op.unspan_mut() = Value::Call(cx.ops.free, vec![Value::Var(wit)]);
            }
            stmts.push(op);
            if saves.contains(&idx) {
                stmts.push(Value::Call(
                    cx.ops.put,
                    vec![Value::Var(wit), Value::Var(param)],
                ));
            }
        }
    });
}

/// The `(parameter, witness)` an entry statement records: `w = OpRefAlias(c)` or
/// `OpPutRef(w, c)`.
fn entry_pair(op: &Value, ops: &Ops) -> Option<(u16, u16)> {
    let var = |v: &Value| match v.unspan() {
        Value::Var(x) => Some(*x),
        _ => None,
    };
    match op.unspan() {
        Value::Set(witness, val) => match val.unspan() {
            Value::Call(alias, args) if *alias == ops.alias && args.len() == 1 => {
                Some((var(&args[0])?, *witness))
            }
            _ => None,
        },
        Value::Call(put, args) if *put == ops.put && args.len() == 2 => {
            Some((var(&args[1])?, var(&args[0])?))
        }
        _ => None,
    }
}

/// The entry witness of each by-value heap parameter in the top statement list, with the
/// index of the statement that takes it ([`entry_pair`]).
fn entry_puts(top: &[Value], data: &Data, d: u32, ops: &Ops) -> Vec<(u16, u16, usize)> {
    let vars = data.body(d).variables();
    top.iter()
        .enumerate()
        .filter_map(|(at, op)| {
            let (param, witness) = entry_pair(op, ops)?;
            (param != witness
                && vars.is_argument(param)
                && !vars.is_argument(witness)
                && !vars.is_captured(param)
                && !vars.is_captured(witness)
                && !matches!(vars.tp(param).base(), Type::RefVar(_)))
            .then_some((param, witness, at))
        })
        .collect()
}

/// Is `n` the compare `OpDistinctStore(c, w)`, either way round?
fn is_compare(n: &Value, c: u16, w: u16, ops: &Ops) -> bool {
    call_is(n, ops.distinct, &[c, w]) || call_is(n, ops.distinct, &[w, c])
}

/// `code` with every compare of `c` against `w` answered false: an `if` on it becomes its
/// `else` (a statement that leaves only `null` goes), any other use the constant.
fn fold_compares(code: &mut Value, c: u16, w: u16, ops: &Ops) {
    code.map_nodes(&mut |n| {
        if let Some(stmts) = list_mut(n) {
            stmts.retain(|s| {
                !matches!(s.unspan(), Value::If(cond, _, other)
                    if is_compare(cond, c, w, ops) && matches!(other.unspan(), Value::Null))
            });
        }
        if let Value::If(cond, _, other) = n
            && is_compare(cond, c, w, ops)
        {
            *n = std::mem::replace(other.as_mut(), Value::Null);
        } else if is_compare(n, c, w, ops) {
            *n = Value::Boolean(false);
        }
    });
}

/// [`fold_kept_params`] for one function: the parameters whose compares it folded.
fn fold_function(code: &mut Value, data: &Data, d: u32, ops: &Ops) -> Vec<u16> {
    let Some(top) = list(code) else {
        return Vec::new();
    };
    let candidates = entry_puts(top, data, d, ops);
    let mut folded = Vec::new();
    for (c, w, put_at) in candidates {
        let Some(top) = list(code) else {
            break;
        };
        // Every compare after the put, in a later top statement: before it `w` is null.
        let mut compares_before = false;
        for (at, op) in top.iter().enumerate() {
            let here = op.any_node(&mut |n| is_compare(n, c, w, ops));
            compares_before |= here && at <= put_at;
        }
        // `w` is written by the put and by null inits ahead of it, nothing else.
        let null_init = |op: &Value| matches!(op.unspan(), Value::Set(x, v) if *x == w && matches!(v.unspan(), Value::Null));
        let witness_moves = top.iter().enumerate().any(|(at, op)| {
            at != put_at
                && op.any_node(&mut |n| writes_slot_here(n, w, data, false))
                && !(at < put_at && null_init(op))
        });
        if compares_before || witness_moves {
            continue;
        }
        let mut trial = code.clone();
        fold_compares(&mut trial, c, w, ops);
        if trial == *code || trial.any_node(&mut |n| rebinds_slot(n, c, data)) {
            continue;
        }
        *code = trial;
        folded.push(c);
    }
    folded
}

/// A parameter never rebound: its compares against its entry witness are false (module doc;
/// `@FR-O-Buffer`, the callee that never rebinds its buffer).
fn fold_kept_params(data: &mut Data, ops: &Ops, report: bool) -> usize {
    if crate::keys::env_set("LOFT_NO_KEPT_PARAM_GUARDS") {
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
            || matches!(def.returned.base(), Type::Iterator(..))
        {
            continue;
        }
        let mut code = std::mem::replace(&mut data.bodies[d as usize].code, Value::Null);
        let folded = fold_function(&mut code, data, d, ops);
        data.bodies[d as usize].code = code;
        if report {
            for c in &folded {
                eprintln!(
                    "param-kept\t{}\t{}",
                    data.def(d).name(),
                    data.body(d).variables().name(*c)
                );
            }
        }
        total += folded.len();
    }
    total
}

/// The rewrite over every function: the number of parameters whose guards it decided.
pub fn rewrite_program(data: &mut Data) -> usize {
    if crate::keys::env_set("LOFT_NO_PARAM_REBIND_OWNER") {
        return 0;
    }
    let mode = std::env::var("LOFT_PARAM_REBIND").unwrap_or_default();
    let ops = Ops {
        field: data.def_nr("OpGetField"),
        guarded: data.def_nr("OpFreeRefIfDistinct"),
        put: data.def_nr("OpPutRef"),
        free: data.def_nr("OpFreeRef"),
        sentinel: data.def_nr("OpInitRefSentinel"),
        mint: data.def_nr("OpDatabase"),
        null_ref: data.def_nr("OpNullRefSentinel"),
        alias: data.def_nr("OpRefAlias"),
        distinct: data.def_nr("OpDistinctStore"),
    };
    let mut total = fold_kept_params(data, &ops, mode == "report");
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if def.def_type != DefType::Function
            || matches!(def_body.code(), Value::Null)
            || def.is_operator()
            || !def.rust().is_empty()
            || !def.native().is_empty()
            || matches!(def.returned.base(), Type::Iterator(..))
        {
            continue;
        }
        let pairs = entry_witnesses(def_body.code(), data, &ops, d);
        let mut accepted = Vec::new();
        for (c, w) in pairs {
            let vars = data.body(d).variables();
            let cx = Cx {
                data,
                d,
                code: data.body(d).code(),
                ops: &ops,
            };
            match verdict(c, w, &cx) {
                Ok(n) => {
                    if mode == "report" {
                        eprintln!(
                            "param-rebind\t{}\t{}\t{n} rebind(s)",
                            data.def(d).name(),
                            vars.name(c)
                        );
                    }
                    accepted.push((c, w));
                }
                Err(why) => {
                    if mode == "misses" {
                        eprintln!(
                            "param-rebind-miss\t{}\t{}\t{why}",
                            data.def(d).name(),
                            vars.name(c)
                        );
                    }
                }
            }
        }
        // A report lists the decisions of the build it runs in: the rewrite runs in every mode.
        total += accepted.len();
        if accepted.is_empty() {
            continue;
        }
        let mut code = std::mem::replace(&mut data.bodies[d as usize].code, Value::Null);
        for (c, w) in accepted {
            apply(&mut code, c, w, &ops, data, d);
            // The witness was `skip_free` because it named the caller's store; now it owns
            // what the body made, and the interpreter drops a `skip_free` slot's free.
            data.bodies[d as usize].variables.clear_skip_free(w);
        }
        data.bodies[d as usize].code = code;
    }
    total
}
