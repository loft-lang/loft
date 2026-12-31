// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps): whether a callee answers the buffer its caller handed it
//! The reuse summary: does every exit of a function answer the store its caller handed it as
//! its hidden buffer, whenever that store is live at the call?  The scope pass, the program unit
//! built from headers and the call-buffer guards (`opt::buffer_guards`) all ask it, so it sits
//! below all three.

use crate::data::{Data, DefType, Value};
use crate::use_analysis::writes_slot_here;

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
    live_buffer_verdict(data, d, active, false).is_ok()
}

/// The buffer a call of `f` is handed for its ANSWER: the variable at `f`'s hidden return
/// buffer, where that is the call's last argument.  The work buffers a call is handed
/// (`@FR-R-WorkBuffer`) stand after the return buffer and never hold the answer, so of a call
/// given one this answers nothing: read as the answer's store, a work buffer lost the one
/// release its caller owes it (`@FR-O-Complete`, loft#3250).
pub(crate) fn answer_buffer(data: &Data, f: u32, args: &[Value]) -> Option<u16> {
    let at = data.def(f).hidden_return_buffer_attr()?;
    match args.last().map(Value::unspan) {
        Some(Value::Var(b)) if at + 1 == args.len() => Some(*b),
        _ => None,
    }
}

/// [`answers_live_buffer`], where an exit may also answer null.
pub(crate) fn answers_live_buffer_or_null(data: &Data, d: u32) -> bool {
    live_buffer_verdict(data, d, &mut Vec::new(), true).is_ok()
}

/// [`live_buffer_verdict`] of a function placed from its header, which answers from it
/// (`headers::Header::buffers`); any other function with no body answers no.
fn placed_verdict(data: &Data, d: u32, nullable: bool) -> Result<(), &'static str> {
    let bit = if nullable {
        crate::headers::BUFFER_LIVE_OR_NULL
    } else {
        crate::headers::BUFFER_LIVE
    };
    match data.buffers_elsewhere.get(&d) {
        Some(bits) if bits & bit != 0 => Ok(()),
        _ => Err("no body"),
    }
}

/// [`answers_live_buffer`] with the reason it answers no: `cycle`, `no body`, `no buffer`,
/// `written`, `freed`, `unguarded mint`, `no exit`, `rebound` or `an exit answers another
/// store`.
pub(crate) fn live_buffer_reason(data: &Data, d: u32) -> Result<(), &'static str> {
    live_buffer_verdict(data, d, &mut Vec::new(), false)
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
///
/// `nullable` also admits an exit that answers null: the summary is then "answers its live
/// buffer or null", which decides the guard `OpFreeRefIfDistinct(v, b)` — `v` names `b`'s store
/// and the guard declines, or `v` is null and its free is nothing (`@FR-H-FreeNull`) — but not
/// `OpFreeRefIfDistinct(b, v)`, which over a null `v` frees the buffer.
pub(crate) fn live_buffer_verdict(
    data: &Data,
    d: u32,
    active: &mut Vec<u32>,
    nullable: bool,
) -> Result<(), &'static str> {
    if active.contains(&d) {
        return Err("cycle");
    }
    let def = data.def(d);
    let def_body = data.body(d);
    if def.def_type != DefType::Function {
        return Err("no body");
    }
    if matches!(def_body.code(), Value::Null) {
        return placed_verdict(data, d, nullable);
    }
    let vars = def_body.variables();
    let Some(buf) = def
        .hidden_return_buffer_attr()
        .and_then(|i| def.attributes().get(i))
        .map(|a| vars.var(a.var_name()))
        .filter(|&v| v != u16::MAX)
    else {
        return Err("no buffer");
    };
    let code = def_body.code();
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
    if mints != guarded_mints && !remint_keeps_store(code, buf, data, def_body.variables()) {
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
        .all(|val| exit_answers(data, buf, &assigns, &mut seen, active, val, false));
    let all = kept
        && exits
            .iter()
            .all(|e| exit_answers(data, buf, &assigns, &mut seen, active, e, nullable));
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

/// Does a mint into `buf` without the null guard keep the store a live `buf` names?  A mint
/// over a live store makes it again in place on both backends (`alloc_record_at`,
/// `loft_database`), so the callee still answers its caller's store — unless a live generator
/// frame holds that store, which then mints into a fresh one (`@FR-G-Arg-Rebind`).  A frame
/// holds the stores of the arguments it is handed, so this asks that neither `buf` nor any heap
/// local assigned from it (the closure: the entry witness, the answer local) is handed to a
/// call — but `buf` itself as a chain call's buffer, its last argument, which [`exit_answers`]
/// judges — to a function value, or to an iterator.
/// `LOFT_NO_REMINT_BUFFER_GUARDS=1` refuses every unguarded mint, as before.
fn remint_keeps_store(
    code: &Value,
    buf: u16,
    data: &Data,
    vars: &crate::variables::Function,
) -> bool {
    if crate::env_once!(std::env::var_os("LOFT_NO_REMINT_BUFFER_GUARDS").is_some()) {
        return false;
    }
    let mut names = vec![buf];
    loop {
        let mut grew = false;
        code.any_node(&mut |n| {
            if let Value::Set(y, val) = n
                && !names.contains(y)
                && vars.tp(*y).base().heap_def_nr().is_some()
                && names.iter().any(|&x| val.reads_var(x))
            {
                names.push(*y);
                grew = true;
            }
            false
        });
        if !grew {
            break;
        }
    }
    let reads = |a: &Value| names.iter().any(|&x| a.reads_var(x));
    let is_buf = |a: &Value| matches!(a.unspan(), Value::Var(x) if *x == buf);
    !code.any_node(&mut |n| match n {
        Value::Call(f, args) if !data.def(*f).name().starts_with("Op") => args
            .iter()
            .enumerate()
            .any(|(i, a)| reads(a) && !(i + 1 == args.len() && is_buf(a))),
        Value::CallRef(_, args) => args.iter().any(&reads),
        Value::Iter(..) | Value::FnRef(..) | Value::TuplePut(..) => reads(n),
        _ => false,
    })
}

/// Is `v` a null reference, in either spelling (`null`, `OpNullRefSentinel()`)?
pub(crate) fn is_null(v: &Value, data: &Data) -> bool {
    match v.unspan() {
        Value::Null => true,
        Value::Call(f, args) => args.is_empty() && data.def(*f).name() == "OpNullRefSentinel",
        _ => false,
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
    nullable: bool,
) -> bool {
    match v.unspan() {
        Value::Var(x) if *x == buf => true,
        _ if is_null(v, data) => nullable,
        Value::Var(x) => {
            if seen.contains(x) {
                return false;
            }
            let Some(vals) = assigns.get(x) else {
                return false;
            };
            seen.push(*x);
            // A local's `null` is its init, which a later mint into the slot (`OpDatabase(x, …)`,
            // not a `Set`) may follow: the null an exit may answer is the exit's own value, never
            // a local's init.
            let all = vals.iter().all(|val| {
                !is_null(val, data) && exit_answers(data, buf, assigns, seen, active, val, nullable)
            });
            seen.pop();
            all
        }
        Value::Return(e) => exit_answers(data, buf, assigns, seen, active, e, nullable),
        Value::Block(b) => b
            .operators
            .last()
            .is_some_and(|last| exit_answers(data, buf, assigns, seen, active, last, nullable)),
        Value::Insert(ls) => ls
            .last()
            .is_some_and(|last| exit_answers(data, buf, assigns, seen, active, last, nullable)),
        Value::If(_, then, other) => {
            exit_answers(data, buf, assigns, seen, active, then, nullable)
                && exit_answers(data, buf, assigns, seen, active, other, nullable)
        }
        Value::Call(f, args) => {
            let def = data.def(*f);
            if def.name() == "OpGetField" {
                matches!(args.get(1).map(Value::unspan), Some(Value::Int(0)))
                    && args.first().is_some_and(|a| {
                        exit_answers(data, buf, assigns, seen, active, a, nullable)
                    })
            } else {
                def.name().starts_with("n_")
                    && answer_buffer(data, *f, args) == Some(buf)
                    && !args[..args.len() - 1].iter().any(|a| a.reads_var(buf))
                    && live_buffer_verdict(data, *f, active, nullable).is_ok()
            }
        }
        _ => false,
    }
}

/// Is `n` the null-guarded mint into `buf` — `if if OpRefIsNull(buf) false else
/// OpConvBoolFromRef(buf) null else OpDatabase(buf, …)` — which over a live store does nothing?
pub(crate) fn buffer_mint_if_absent(n: &Value, buf: u16, mint: u32) -> bool {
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
