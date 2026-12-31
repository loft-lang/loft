// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps): a guard whose answer the compiler knows
//! A call rebind hands the local as the call's return buffer (@PLN239 P3 S5, `@FR-O-Buffer`).
//!
//! `d = mk(i)` where `d` already holds a store is lowered with a hoisted buffer:
//! `FreeRefIfDistinct(d, __ref_N); d = n_mk(i, __ref_N)`.  On the first run of the statement the
//! free releases `d`'s store and the callee mints into the empty buffer; on every later run `d`
//! holds the buffer's store and the callee rewrites it in place, so the identity test runs on
//! every pass to tell the two apart.
//!
//! Handing `d` itself as the buffer (`d = n_mk(i, d)`) makes the first run do what the later ones
//! already do: the callee rewrites the store `d` holds, or mints into its null.  That is the S1
//! shape the parser writes at a return (`nrvo_collapse_tail_set`), and `bind_lowering::re_bind`
//! reads it: no free goes first (`s1_substituted`), and a callee that answers its buffer on every
//! exit leaves no stashed free (`use_analysis::answers_its_buffer`).
//!
//! The substitution is sound exactly where `re_bind` already lets the buffer witness `d`'s
//! displaced free: a `Pre` free whose witness is the call's hidden return buffer.  `re_bind`
//! answers that only for a value that reads neither `d` nor a view of it, is no new record, and a
//! `d` that is no nullable, no witnessed (never-free) local and no argument — so the callee never
//! reads the record it rewrites.  A nullable `d` whose stash `re_bind` takes for its null alone
//! (`ReBind::stash_for_null_only`: the value reads neither `d` nor a view of it, such as a lift
//! of `d ?? x`, and is no new record), that may not name `d`'s store and is no witnessed local,
//! is handed as well: the null-guarded clear covers that null
//! (`LOFT_NO_REBIND_NULLABLE_AS_BUFFER=1` keeps its buffer).  Two facts are asked on top: the buffer is named nowhere but this
//! call (a pooled buffer is minted and serves other sites; its releases and identity tests read
//! a null that stays null), and `re_bind`'s answer for the
//! substituted bind is no free at all on a plain arm.  Any other answer keeps the hoisted buffer,
//! which is always sound.  It runs on the closed program, so every fact `re_bind` reads is final,
//! and ahead of `viewer_let_go`, which reads the answer this changes.
//!
//! `LOFT_NO_REBIND_AS_BUFFER=1` keeps the hoisted buffer.

use std::collections::{HashMap, HashSet};

use crate::bind_lowering::{DisplacedFree, ReArm};
use crate::data::{Data, DefType, Value};
use crate::variables::Function;

/// The hidden return buffer `value` is handed, when it is a call given a variable there.
fn buffer_arg(data: &Data, value: &Value) -> Option<(usize, u16)> {
    let Value::Call(fn_nr, args) = value.unspan() else {
        return None;
    };
    let at = data.def(*fn_nr).hidden_return_buffer_attr()?;
    match args.get(at).map(Value::unspan) {
        Some(Value::Var(w)) => Some((at, *w)),
        _ => None,
    }
}

/// `value` with the argument at `at` replaced by `Var(v)`.
fn substituted(value: &Value, at: usize, v: u16) -> Value {
    let mut out = value.clone();
    if let Value::Call(_, args) = out.unspan_mut() {
        args[at] = Value::Var(v);
    }
    out
}

/// For every variable, how many nodes of `n` name it by any spelling (`Value::var_named_here`),
/// outside its null-init and outside an op that only releases a store or compares its identity
/// (`scopes::free_ops`).  A buffer the caller never writes stays null: the callee fills its own
/// copy of the reference.  Those ops then free nothing and answer "distinct" whether or not this
/// call is handed the buffer, so only a mention that could write or read it counts — a pooled
/// buffer's mint (`OpDatabase`), another call, any other spelling.  One walk answers every
/// buffer of the function.
fn uses_outside_free(n: &Value, frees: &[u32], uses: &mut HashMap<u16, usize>) {
    match n.unspan() {
        Value::Call(d, _) if frees.contains(d) => {}
        Value::Set(_, val) if matches!(val.unspan(), Value::Null) => {}
        other => {
            if let Some(x) = other.var_named_here() {
                *uses.entry(x).or_default() += 1;
            }
            other.for_each_child(&mut |c| uses_outside_free(c, frees, uses));
        }
    }
}

/// The rebinds of `code` to hand their local as the buffer, by the `Set` node's number in a
/// pre-order walk (`Value::walk`, a span transparent), the order in which the writers meet a
/// variable's first `Set` (that one is a first bind, the slot unset; every later one a
/// reassignment).  `patch` numbers the `Set` nodes of a copy the same way.
fn chosen(code: &Value, data: &Data, d_nr: u32, function: &Function) -> HashSet<usize> {
    let mut seen = HashSet::new();
    let mut out = HashSet::new();
    let mut at_set = 0usize;
    let frees = crate::scopes::free_ops(data);
    let mut uses: Option<HashMap<u16, usize>> = None;
    code.walk(&mut |n| {
        let Value::Set(v, value) = n else { return };
        let number = at_set;
        at_set += 1;
        if seen.insert(*v) || function.is_argument(*v) {
            return;
        }
        let Some((at, w)) = buffer_arg(data, value) else {
            return;
        };
        let why = |reason: &str| {
            if crate::keys::env_set("LOFT_TRACE_REBIND_BUFFER") {
                crate::loft_eprintln!(
                    "[rebind_buffer] {} {} via {}: {reason}",
                    data.def(d_nr).name(),
                    function.name(*v),
                    function.name(w)
                );
            }
        };
        if w == *v || !function.label(w).starts_with("__ref_") {
            return why("not a call's hidden buffer");
        }
        let uses = uses.get_or_insert_with(|| {
            let mut uses = HashMap::new();
            uses_outside_free(code, &frees, &mut uses);
            uses
        });
        if uses.get(&w) != Some(&1) {
            return why("the buffer is named elsewhere");
        }
        let rb = crate::bind_lowering::re_bind(data, d_nr, function, *v, value);
        // A nullable local is stashed for its null alone where nothing else asks for the stash:
        // the value reads neither it nor a view of it, may not name its store, and no witness
        // or interior record is involved.  The handed bind's clear is guarded by the null.
        // `re_bind`'s own verdict, which also refuses a value reading a view of the local
        // (@FR-H-FreeTwice: `x = f(x ?? d, …)` reads `x` only through the hoisted `??` temp, and
        // clearing `x` in place clears what it reads).  Asked, never rebuilt from its fields.
        let null_only_stash = rb.free == DisplacedFree::Stash
            && rb.stash_for_null_only
            && !rb.rhs_may_alias_v
            && !rb.witnessed
            && !crate::keys::env_set("LOFT_NO_REBIND_NULLABLE_AS_BUFFER");
        let first = matches!(rb.free, DisplacedFree::Pre { .. }) || null_only_stash;
        if !first || rb.buffer_witness != Some(w) {
            let facts: Vec<&str> = [
                (rb.rhs_reads_v, "reads"),
                (rb.nullable_local, "nullable"),
                (rb.nullable_local && !rb.stash_for_null_only, "reads-a-view"),
                (rb.rhs_may_alias_v, "may-alias"),
                (rb.witnessed, "witnessed"),
                (rb.rhs_is_new_record, "new-record"),
                (rb.buffer_witness == Some(w), "buffer-witness"),
            ]
            .into_iter()
            .filter_map(|(on, name)| on.then_some(name))
            .collect();
            return why(&format!(
                "no free first witnessed by the buffer ({}; {})",
                match rb.free {
                    DisplacedFree::None => "none",
                    DisplacedFree::Stash => "stash",
                    DisplacedFree::Pre { .. } => "pre",
                },
                facts.join(" ")
            ));
        }
        let after = substituted(value, at, *v);
        let rb2 = crate::bind_lowering::re_bind(data, d_nr, function, *v, &after);
        if rb2.free == DisplacedFree::None && rb2.arm == ReArm::Plain {
            why("handed");
            out.insert(number);
        } else {
            why(&format!(
                "the handed bind frees ({:?}, {:?})",
                rb2.free, rb2.arm
            ));
        }
    });
    out
}

/// Substitute the local as the buffer at every chosen `Set`, numbered as `chosen` numbers them
/// (`at_set` counts the `Set` nodes met so far); answers how many.
fn patch(
    n: &mut Value,
    data: &Data,
    at_sets: &HashSet<usize>,
    function: &Function,
    at_set: &mut usize,
) -> usize {
    let number = if matches!(n, Value::Set(..)) {
        *at_set += 1;
        Some(*at_set - 1)
    } else {
        None
    };
    let mut done = 0;
    n.for_each_child_mut(&mut |c| done += patch(c, data, at_sets, function, at_set));
    if number.is_some_and(|k| at_sets.contains(&k))
        && let Value::Set(v, value) = n
        && let Some((at, _)) = buffer_arg(data, value)
    {
        let v = *v;
        if let Value::Call(_, args) = value.unspan_mut() {
            args[at] = Value::Var(v);
            done += 1;
        }
        // `@FR-H-ClearRelease`'s record clause: what the record owns is released before the
        // callee refills it, as the pool does on reuse.
        if let Some(td) = function.tp(v).base().heap_def_nr() {
            let known = data.def(td).known_type();
            let clear = Value::Call(
                data.def_nr("OpClear"),
                vec![Value::Var(v), Value::Int(i32::from(known))],
            );
            let test = Value::Call(data.def_nr("OpRefIsNull"), vec![Value::Var(v)]);
            let guard = Value::If(Box::new(test), Box::new(Value::Null), Box::new(clear));
            let set = std::mem::replace(n, Value::Null);
            *n = Value::Insert(vec![guard, set]);
        }
    }
    done
}

/// Hand the local as the buffer at every call rebind that can take it; answers how many.
pub fn rewrite_program(data: &mut Data) -> usize {
    if crate::keys::env_set("LOFT_NO_REBIND_AS_BUFFER") {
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
        // `re_bind` asks about the body `data` holds, so the decisions are made on it, with the
        // function's ownership facts walked once for all of them (the memo spans hold while the
        // body is borrowed unchanged), and the patch applied to a copy.
        let at_sets = {
            let _own = crate::use_analysis::ownership_memo_scope(data);
            let _defs = crate::use_analysis::defs_memo_scope(data, d);
            chosen(def_body.code(), data, d, def_body.variables())
        };
        if at_sets.is_empty() {
            continue;
        }
        let mut code = def_body.code().clone();
        let n = patch(&mut code, data, &at_sets, def_body.variables(), &mut 0);
        if n > 0 {
            data.bodies[d as usize].code = code;
        }
        total += n;
    }
    total
}
