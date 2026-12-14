// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native Rust generator
//! The dispatch ARMS of a fn-ref call: which definitions a call through a `fn(…) -> τ`
//! value can reach.  ONE home, read by two askers — the emitter, to build the `match` a
//! `CallRef` becomes (every arm shares that one argument list and one return type), and
//! the value-record gate (`hoist::value_records`), to decline every arm, because an arm
//! whose ABI changes breaks that join.  Asked a second way the two drift: the gate once
//! tested "returns the same record as a `FnRef`'d function" and missed a lambda that
//! reached a dispatch through a typed variable alone (@PLN157 § V-ah stage 1).
use crate::data::Context;
use crate::data::{Data, DefType, Type};
use crate::rust_spelling::rust_type;
use std::collections::HashSet;

/// One arm of a fn-ref dispatch.
pub struct Arm {
    /// The definition the arm calls.
    pub d_nr: u32,
    /// Its name, as the definition spells it.
    pub name: String,
    /// The last attribute is the synthetic `__closure`, injected at the call site.
    pub has_closure: bool,
}

/// The arms a call through a value of `fn_type` with `n_args` call-site arguments can
/// dispatch to: every definition whose USER-VISIBLE signature matches — the same count of
/// visible parameters, the same Rust type per parameter, the same Rust result type.
/// `reachable` empty means every definition; otherwise only those in it.  `None` when
/// `fn_type` is not a function type.
///
/// The count compared is the fn-ref TYPE's, not the call's: a text-returning fn-ref
/// call site appends one OR MORE `&text` work buffers to its arguments
/// (`Data::fnref_text_buffers`, loft#1116), so subtracting a fixed one from `n_args`
/// matched no candidate once a call appended two — the arm collapsed to
/// `_ => unreachable!()` and rustc answered E0282 rather than naming anything about
/// loft.  Through `base()`, because the `?` does not change how a text return is
/// DELIVERED: `Parser::text_return` peels `Optional` before it converts the body, so a
/// `-> text?` site appends exactly the same hidden buffers, and reading the raw type
/// here asked for an arity that counted them (P227).
#[must_use]
pub fn dispatch_arms(
    data: &Data,
    reachable: &HashSet<u32>,
    fn_type: &Type,
    n_args: usize,
) -> Option<Vec<Arm>> {
    let Type::Function(param_types, ret_type, ..) = fn_type else {
        return None;
    };
    let user_arg_match = if matches!(ret_type.base(), Type::Text(_)) && n_args > param_types.len() {
        param_types.len()
    } else {
        n_args
    };
    // Only native-callable functions (`n_` / `t_` prefix) are arms; bytecode ops (`Op*`)
    // are never callable via fn-refs in native mode.
    let n_defs = data.definitions();
    let mut candidates: Vec<Arm> = Vec::new();
    for d in 0..n_defs {
        if !reachable.is_empty() && !reachable.contains(&d) {
            continue;
        }
        let def = data.def(d);
        if !matches!(def.def_type(), DefType::Function) {
            continue;
        }
        // A placeholder instance is not emitted, so it is no arm (@FR-G-Mono).
        if def.name().starts_with("Op")
            || def.is_store_text_instance()
            || data.is_placeholder_instance(d)
        {
            continue;
        }
        // A closure-capturing lambda has a hidden `__closure` param as its last
        // attribute.  The closure is injected explicitly at the call site, so the total
        // arg count must equal the full attribute count.
        let has_closure = def
            .attributes()
            .last()
            .is_some_and(|a| a.label() == "__closure");
        // P227: hidden-attribute detection is TYPE-based, not name-based.  Text-return
        // work buffers ride as `Type::RefVar(Type::Text(_))` attributes that the parser
        // names after the user-visible variable they shadow (e.g. `a` for
        // `a = "first: {n}"; a`) — a name-prefix check would miss these and reject
        // otherwise matching candidates.  Closure records stay detected by the exact
        // `__closure` name (its typedef is plain `DbRef`).
        // A user's own `&text` parameter is VISIBLE: the rule that tells it from a text-return
        // work buffer is POSITION, since the buffers are appended after every user parameter
        // (and flagged `hidden` — `Definition::text_work_buffers`).  Dropping every
        // `RefVar(Text)` attribute made a `fn(&text)` value match no function at all, and its
        // dispatch was an empty `match` on `--native` (loft#1656).
        let visible_attrs = visible_fnref_attrs(def, user_arg_match);
        if visible_attrs.len() != user_arg_match {
            continue;
        }
        let params_match = visible_attrs
            .iter()
            .zip(param_types.iter())
            .all(|(a, expected)| {
                rust_type(&a.typedef, &Context::Argument) == rust_type(expected, &Context::Argument)
            });
        if !params_match {
            continue;
        }
        if rust_type(def.returned(), &Context::Result) != rust_type(ret_type, &Context::Result) {
            continue;
        }
        // Every record is a `DbRef` to Rust, so the test above admits a `fn(integer) -> Row`
        // into the dispatch of a `fn(integer) -> Style` — an arm no value can select, since
        // the type checker refuses that function in that slot (as an argument and as a
        // bind).  It is not harmless: an arm returning another record keeps the whole
        // dispatch off the tuple road (`@FR-R-FnRefValue`), so two record types are two
        // signatures.
        if let (Type::Reference(want, _), Type::Reference(got, _)) =
            (ret_type.base(), def.returned().base())
            && want != got
        {
            continue;
        }
        candidates.push(Arm {
            d_nr: d,
            name: def.name().to_string(),
            has_closure,
        });
    }
    Some(candidates)
}

/// The attributes of `def` that a fn-ref call's `user_args` visible arguments bind, in
/// order: not hidden, not the `__closure` record, and — for a `&text` attribute — only while
/// user positions remain, so a trailing text-return work buffer is not taken for a parameter.
#[must_use]
pub fn visible_fnref_attrs(
    def: &crate::data::Definition,
    user_args: usize,
) -> Vec<&crate::data::Attribute> {
    let mut out: Vec<&crate::data::Attribute> = Vec::new();
    for a in &def.attributes {
        if a.hidden || a.label() == "__closure" {
            continue;
        }
        let text_link = matches!(a.typedef.base(), Type::RefVar(inner) if matches!(inner.base(), Type::Text(_)));
        if text_link && out.len() >= user_args {
            continue;
        }
        out.push(a);
    }
    out
}

/// Where a PARALLEL op carries its worker: `(index, minimum argument count)` of the
/// argument holding the worker's definition number as an integer literal, for the ops
/// that spell a dispatch that way — the third spelling of "this function is reached by a
/// dispatch", beside a `FnRef` node and a `CallRef`'s typed variable, and one no walk over
/// calls can see.  ONE table, read by native reachability (`collect_calls`, which must
/// emit the worker) and by the value-record gate (which must decline it: the parallel
/// emitter spells its own buffered call to the worker).
#[must_use]
pub fn parallel_worker_arg(op_name: &str) -> Option<(usize, usize)> {
    match op_name {
        "n_parallel_for"
        | "n_parallel_for_light"
        | "n_parallel_queue"
        | "n_parallel_queue_text"
        | "n_parallel_queue_ref"
        | "n_parallel_queue_narrow"
        | "n_parallel_queue_fn"
        | "n_parallel_discard" => Some((4, 5)),
        // ARC.md A5b — `par_fold` lays its arguments out as input + init + worker.
        "n_parallel_fold" => Some((2, 4)),
        _ => None,
    }
}

/// @PLN199 C2 — can a call through a value of `fn_type` made in a compiled LIBRARY reach a
/// callee the library does not carry, by calling back into the interpreter that loaded it
/// (`HostTable::call_ref`, `State::call_back`)?  The call back marshals each visible
/// parameter in one `LibArg` and answers in one: a full-width integer, a float, a boolean, a
/// text or a store reference in; a full-width integer, a float, a boolean, a text, a record,
/// a vector, a data enum or nothing out.  The hidden buffers such a callee takes — a text
/// result's work buffers, a heap result's return buffer — the call back provides.
#[must_use]
pub fn upcall_carries(fn_type: &Type) -> bool {
    let Type::Function(params, ret, ..) = fn_type.base() else {
        return false;
    };
    // `τ?` rides τ's layout (@FR-N-Shape): each type is read through `base()`.
    let scalar = |t: &Type| match t.base() {
        Type::Integer(s) => s.forced_size.is_none(),
        Type::Float | Type::Boolean => true,
        _ => false,
    };
    params
        .iter()
        .all(|p| scalar(p) || matches!(p.base(), Type::Text(_)) || crate::data::is_dbref(p.base()))
        && (matches!(
            ret.base(),
            Type::Void
                | Type::Null
                | Type::Text(_)
                | Type::Reference(_, _)
                | Type::Vector(_, _)
                | Type::Enum(_, true, _)
        ) || scalar(ret.base()))
}
