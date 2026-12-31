// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I64 — Bytecode compiler (IR to bytecode): the analyses every backend asks

//! `@FR-F-ParamValue` (@C198) — a value-struct parameter's entry copy is dropped where the view
//! is the same value.
//!
//! Every plain value-struct parameter is the callee's own value: the parser gives it a shadow
//! local (`__tp_<name>`, `Parser::value_param_seed`) seeded with a copy at entry, and renames
//! the body's uses to it.  Once the whole program is parsed, a function no call of which can write a store — not
//! its body, not a callee at any depth ([`call_writes_store`], the judge `@FR-F-ParamText`'s
//! drop asks) — cannot change the argument's place while it runs, so the view it was handed is
//! the value, and the copy is dropped: the entry goes, the copy's releases go, and its uses
//! name the parameter again.  A copy is KEPT wherever dropping it could change an answer: the
//! body writes it (a field, a whole rebind, a mint into it), a closure captures it, or the
//! entry is not the three statements the scope pass wrote.  Each of those is conservative —
//! one copy too many is a cost, never a wrong value.
//!
//! `LOFT_KEEP_PARAM_VALUE_COPY=1` keeps every copy (the falsifier of the drop);
//! `LOFT_TRACE_PARAM_VALUE_COPY=1` names each function's verdict and the parameters its body
//! writes.

use crate::data::{Data, DefType, Value};
use crate::fxhash::FxHashSet as HashSet;
use crate::opt::writes::call_writes_store;

/// The ops an entry copy and its release are spelled in.
struct Ops {
    database: u32,
    copy_record: u32,
    free_ref: u32,
    free_if_distinct: u32,
    present: u32,
}

/// `v` as a bare variable read.
fn is_var(v: &Value, n: u16) -> bool {
    matches!(v.unspan(), Value::Var(x) if *x == n)
}

/// The mint and copy of a seed: `OpDatabase(own, kt); OpCopyRecord(param, own, kt)`.
fn is_fill(mint: &Value, copy: &Value, own: u16, param: u16, ops: &Ops) -> bool {
    matches!(mint.unspan(), Value::Call(op, a) if *op == ops.database && a.len() == 2 && is_var(&a[0], own))
        && matches!(copy.unspan(), Value::Call(op, a) if *op == ops.copy_record && a.len() == 3 && is_var(&a[0], param) && is_var(&a[1], own))
}

/// The `V?` seed's fill: `if OpConvBoolFromRef(param) { mint; copy } else null`.
fn is_guarded_fill(n: &Value, own: u16, param: u16, ops: &Ops) -> bool {
    let Value::If(test, t, f) = n.unspan() else {
        return false;
    };
    let fill = match t.unspan() {
        Value::Insert(l) => l.as_slice(),
        Value::Block(b) => b.operators.as_slice(),
        _ => return false,
    };
    matches!(test.unspan(), Value::Call(op, a) if *op == ops.present && a.len() == 1 && is_var(&a[0], param))
        && matches!(f.unspan(), Value::Null)
        && fill.len() == 2
        && is_fill(&fill[0], &fill[1], own, param, ops)
}

/// Remove the entry `own = null; OpDatabase(own, kt); OpCopyRecord(param, own, kt)` — or a
/// `V?` parameter's `own = null; if present(param) { … }` — from the head of the body; `false`
/// (nothing removed) where the head is neither.
fn strip_entry(code: &mut Value, own: u16, param: u16, ops: &Ops) -> bool {
    let list = match code {
        Value::Block(b) => &mut b.operators,
        Value::Insert(list) => list,
        _ => return false,
    };
    let Some(at) = list
        .iter()
        .position(|o| matches!(o.unspan(), Value::Set(v, inner) if *v == own && matches!(inner.unspan(), Value::Null)))
    else {
        return false;
    };
    let len = if list.len() >= at + 3 && is_fill(&list[at + 1], &list[at + 2], own, param, ops) {
        3
    } else if list.len() >= at + 2 && is_guarded_fill(&list[at + 1], own, param, ops) {
        2
    } else {
        return false;
    };
    list.drain(at..at + len);
    true
}

/// Remove every release of `own`: `OpFreeRef(own)`, and `OpFreeRefIfDistinct(own, r)` (the
/// release a return of `r` guards).  A view the frame never owned has neither.
fn strip_frees(code: &mut Value, own: u16, ops: &Ops) {
    let is_free = |o: &Value| {
        matches!(o.unspan(), Value::Call(op, a)
            if (*op == ops.free_ref || *op == ops.free_if_distinct) && a.first().is_some_and(|x| is_var(x, own)))
    };
    match code {
        Value::Block(b) | Value::Loop(b) => b.operators.retain(|o| !is_free(o)),
        Value::Insert(list) => list.retain(|o| !is_free(o)),
        _ => {}
    }
    code.for_each_child_mut(&mut |c| strip_frees(c, own, ops));
}

/// The first site of the body, entry and releases aside, that names `own` anywhere but as a
/// read — the target of a `Set`, the first argument of a call that writes or mints through it,
/// the destination of a record copy, or a release — spelled for the trace; `None` where every
/// mention reads.  Every such site keeps the copy.
fn own_written(code: &Value, own: u16, data: &Data) -> Option<String> {
    let mut written = HashSet::default();
    crate::parser::find_field_written_vars(code, data, &mut written);
    if written.contains(&own) {
        return Some("a field write".to_string());
    }
    let mut site = None;
    code.any_node(&mut |n| {
        let hit = match n.unspan() {
            Value::Set(v, _) => (*v == own).then(|| "a whole write".to_string()),
            Value::Call(op, a) => {
                let name = data.def(*op).name();
                let first = a.first().is_some_and(|x| is_var(x, own));
                let second = a.get(1).is_some_and(|x| is_var(x, own));
                ((first
                    && (name.starts_with("OpSet")
                        || name.starts_with("OpFree")
                        || name.starts_with("OpInitRef")
                        || name == "OpDatabase"
                        || name == "OpPutRef"
                        || name.starts_with("OpAppend")
                        || name.starts_with("OpClear")))
                    || (second && name == "OpCopyRecord"))
                    .then(|| name.to_string())
            }
            _ => None,
        };
        let found = hit.is_some();
        if found {
            site = hit;
        }
        found
    });
    site
}

/// The first site that hands `own`'s store on, spelled for the trace; `None` where every
/// mention of `own` is an argument of a call that reads through it.  A bare mention — a tail,
/// an `if` arm, the value of a `Set`, a `return` — delivers the store itself: the scope pass
/// moved the copy out there (a generic instance's `__ret_1 = if … { __tp_b } else { __tp_a }`)
/// and added no copy of its own, so with the copy gone the parameter's record would leave as
/// the result and be released twice.  A reference stored by an `OpSet…`, `OpPut…`, `OpAppend…`
/// or `OpInsert…` past its first argument hands the store on the same way.  An `if` arm and the
/// last operator of a value block stand where the expression around them stands, so a shadow
/// chosen by `if present(p) { p } else { … }` as a read's base reads.  The fallback names
/// every other shape an escape: one copy too many is a cost, never a wrong value.
fn own_escapes(code: &Value, own: u16, data: &Data) -> Option<String> {
    fn walk(v: &Value, own: u16, data: &Data, arg_ok: bool) -> Option<String> {
        if let Value::Var(x) = v.unspan() {
            return (*x == own && !arg_ok).then(|| "it is handed on".to_string());
        }
        if let Value::Call(op, args) = v.unspan() {
            let name = data.def(*op).name();
            let stores = ["OpSet", "OpPut", "OpAppend", "OpInsert"]
                .iter()
                .any(|p| name.starts_with(p));
            return args.iter().enumerate().find_map(|(i, a)| {
                walk(a, own, data, !(stores && i > 0)).map(|_| {
                    if stores && i > 0 {
                        format!("{name} stores it")
                    } else {
                        "it is handed on".to_string()
                    }
                })
            });
        }
        match v.unspan() {
            Value::If(test, t, f) => {
                return walk(test, own, data, false)
                    .or_else(|| walk(t, own, data, arg_ok))
                    .or_else(|| walk(f, own, data, arg_ok));
            }
            Value::Block(bl) if !matches!(bl.result.base(), crate::data::Type::Void) => {
                let last = bl.operators.len().saturating_sub(1);
                return bl
                    .operators
                    .iter()
                    .enumerate()
                    .find_map(|(i, o)| walk(o, own, data, arg_ok && i == last));
            }
            _ => {}
        }
        let mut site = None;
        v.for_each_child(&mut |c| {
            if site.is_none() {
                site = walk(c, own, data, false);
            }
        });
        site
    }
    walk(code, own, data, false)
}

/// Drop the value-struct parameter copies no store write can need (`@FR-F-ParamValue`).
pub fn rewrite_program(data: &mut Data) {
    let keep_all = std::env::var("LOFT_KEEP_PARAM_VALUE_COPY").is_ok_and(|v| v != "0");
    let trace = std::env::var_os("LOFT_TRACE_PARAM_VALUE_COPY").is_some();
    let ops = Ops {
        database: data.def_nr("OpDatabase"),
        copy_record: data.def_nr("OpCopyRecord"),
        free_ref: data.def_nr("OpFreeRef"),
        free_if_distinct: data.def_nr("OpFreeRefIfDistinct"),
        present: data.def_nr("OpConvBoolFromRef"),
    };
    // Every copy that may go is undone first, and the verdicts are asked of that program: the
    // seed's mint and copy and the copy's release are writes the judge sees, so asked of the
    // copied body every function would keep its copy.  A function judged a writer gets its
    // copied body back; its copy form writes too, so no other verdict depended on the undo.
    let mut undone: Vec<(u32, Value, Vec<(u16, u16)>)> = Vec::new();
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if !matches!(def.def_type, DefType::Function) {
            continue;
        }
        let copies: Vec<(u16, u16)> = (0..def_body.variables.count())
            .filter_map(|own| {
                def_body
                    .variables
                    .param_copy_of(own, data)
                    .map(|p| (own, p))
            })
            .collect();
        if copies.is_empty() {
            continue;
        }
        let mut code = def_body.code().clone();
        let mut dropped = Vec::new();
        let mut verdicts = Vec::new();
        for (own, param) in copies {
            let name = def_body.variables.name(param).to_string();
            let captured = def_body.variables.is_captured(own);
            let mut trial = code.clone();
            let shaped = strip_entry(&mut trial, own, param, &ops);
            if shaped {
                strip_frees(&mut trial, own, &ops);
            }
            let writer = if shaped {
                own_written(&trial, own, data).or_else(|| own_escapes(&trial, own, data))
            } else {
                None
            };
            let body_writes = !shaped || writer.is_some();
            if keep_all || captured || body_writes {
                let why = if keep_all {
                    "every copy kept"
                } else if captured {
                    "a closure captures it"
                } else if let Some(site) = &writer {
                    &format!("the body writes it ({site})")
                } else {
                    "its entry is not the seed"
                };
                verdicts.push(format!("{name} copied: {why}"));
                continue;
            }
            trial.renumber_frame_var(own, param);
            code = trial;
            dropped.push((own, param));
        }
        if trace && !verdicts.is_empty() && dropped.is_empty() {
            crate::loft_eprintln!(
                "param_value_copy: {} {} — {}",
                def.position.file,
                def.name(),
                verdicts.join("; ")
            );
        }
        if !dropped.is_empty() {
            let original = std::mem::replace(&mut data.bodies[d as usize].code, code);
            undone.push((d, original, dropped));
        }
    }
    settle_undone(data, undone, trace);
}

/// The second half of [`rewrite_program`]: each function whose copies were undone is asked
/// whether a call of it can write a store.  One that can gets its copied body back; the rest
/// keep the body without the copies, and their frame types and parameter names follow.
fn settle_undone(data: &mut Data, undone: Vec<(u32, Value, Vec<(u16, u16)>)>, trace: bool) {
    let mut fx = crate::opt::facts::Facts::fresh();
    for (d, original, dropped) in undone {
        fx.set_home(data, d);
        let writes = fx.fresh_guard(|fx| call_writes_store(d, data, fx, None));
        let def = data.def(d);
        let def_body = data.body(d);
        let names: Vec<String> = dropped
            .iter()
            .map(|(_, p)| def_body.variables.name(*p).to_string())
            .collect();
        if trace {
            crate::loft_eprintln!(
                "param_value_copy: {} {} — {} {}",
                def.position.file,
                def.name(),
                names.join(", "),
                if writes {
                    "copied: the call can write a store"
                } else {
                    "views"
                }
            );
        }
        if writes {
            data.bodies[d as usize].code = original;
            continue;
        }
        let vars = &mut data.bodies[d as usize].variables;
        for (own, param) in dropped {
            for x in 0..vars.count() {
                let mut tp = vars.tp(x).clone();
                tp.renumber_frame_deps(own, param);
                vars.set_type(x, tp);
            }
            // The parameter's name, remapped to the shadow while the body was parsed, names the
            // parameter again: a pass that finds a parameter by its name (the value-record
            // planner's `vars.var(a.var_name())`) meets the variable the body now reads.
            vars.rebind_param_name(param);
        }
    }
}
