// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps): a guard whose answer the compiler knows
//! A store guard between two names that can never share a store (@PLN239 P2 S2).
//!
//! At a return, the scope pass guards EVERY record free of the sweep against the value
//! returned — `OpFreeRefIfDistinct(w, ret)`, and the hook ahead of it under
//! `OpDistinctStore(w, ret)` (`Scopes::free_vars`, `hooks_follow_returned_frees`) — because a
//! local may have been aliased into the returned store (`best = cand` onto the return buffer,
//! a call that answers its argument).  The guard is right for a local that can reach the
//! returned store and dead weight for one that cannot: it always frees.
//!
//! "Can reach" is read off the function's final IR as a may-alias partition, flow-insensitive
//! and closed under every route a store's identity can travel by:
//! - `Set(x, e)` joins `x` with every name `e` may evaluate to (a call that answers a store
//!   may answer any of its arguments, so it evaluates to all of them);
//! - a call or `CallRef` that names two or more store-holding locals joins them (a write
//!   through a link, an `&` argument the callee rebinds, a field set to a reference) — except
//!   the releases, the store comparisons and a record's content copy, which move no identity;
//! - a local joins its type's dependencies (a view lives in the store it views);
//! - every argument and every captured local is one class: a caller can hand one store
//!   twice, or a buffer placed in another argument's store (`@FR-R-HostStore`).
//!
//! A guard whose two names fall in different classes has one answer — distinct — and is
//! lowered to what it does on that answer: the free plain, the hook unguarded.  A free the
//! backends treat apart (`skip_free`, a function value's closure half) and a free of an
//! argument or a captured local keep their guard.
//!
//! `LOFT_ALIAS_GUARDS=report` lists each decided guard without changing it;
//! `LOFT_NO_ALIAS_GUARDS=1` keeps every guard.

use crate::data::{Data, DefType, Value};
use crate::variables::Function;

use crate::scopes::alias_partition::{Partition, partition};

/// May the guard `(w, r)` be lowered to its distinct answer?
fn decidable(vars: &Function, p: &mut Partition, w: u16, r: u16) -> bool {
    let n = vars.count() as usize;
    (w as usize) < n
        && (r as usize) < n
        && w != r
        && !vars.is_argument(w)
        && !vars.is_captured(w)
        && !vars.is_skip_free(w)
        && crate::data::is_dbref(vars.tp(w).base())
        && p.find(w) != p.find(r)
}

fn var_pair(args: &[Value]) -> Option<(u16, u16)> {
    match args {
        [a, b] => match (a.unspan(), b.unspan()) {
            (Value::Var(a), Value::Var(b)) => Some((*a, *b)),
            _ => None,
        },
        _ => None,
    }
}

/// The store identity test the guards of `x` against `y` run under, read by the passes that
/// decide such a guard at compile time and take it out.
pub(super) fn identity_test(data: &Data) -> u32 {
    data.def_nr("OpDistinctStore")
}

/// Lower (or, in report mode, list) every store guard between two names in different
/// classes; answers how many.
pub fn rewrite_program(data: &mut Data) -> usize {
    if crate::keys::env_set("LOFT_NO_ALIAS_GUARDS") {
        return 0;
    }
    let report = std::env::var("LOFT_ALIAS_GUARDS").as_deref() == Ok("report");
    let guarded = data.def_nr("OpFreeRefIfDistinct");
    let distinct = identity_test(data);
    let present = data.def_nr("OpConvBoolFromRef");
    let plain = data.def_nr("OpFreeRef");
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
        let mut guards: Vec<(u16, u16)> = Vec::new();
        def_body.code().any_node(&mut |n| {
            match n {
                Value::Call(g, args) if *g == guarded => {
                    if let Some(pair) = var_pair(args) {
                        guards.push(pair);
                    }
                }
                Value::If(c, t, f)
                    if matches!(f.unspan(), Value::Null)
                        && let Value::Call(g, args) = c.unspan()
                        && *g == distinct
                        && let Some((w, r)) = var_pair(args)
                        && hook_tests_presence(t, w, present) =>
                {
                    guards.push((w, r));
                }
                _ => {}
            }
            false
        });
        if guards.is_empty() {
            continue;
        }
        let mut p = partition(&[def_body.code()], vars, data);
        guards.sort_unstable();
        guards.dedup();
        guards.retain(|&(w, r)| decidable(vars, &mut p, w, r));
        if guards.is_empty() {
            continue;
        }
        total += guards.len();
        if report {
            for &(w, r) in &guards {
                eprintln!(
                    "alias-guard\t{}\t{}\t{}",
                    def.name(),
                    vars.name(w),
                    vars.name(r)
                );
            }
            continue;
        }
        let mut code = std::mem::replace(&mut data.bodies[d as usize].code, Value::Null);
        code.map_nodes(&mut |n| {
            let lowered = match &*n {
                Value::Call(g, args) if *g == guarded => var_pair(args)
                    .filter(|p| guards.contains(p))
                    .map(|(w, _)| Value::Call(plain, vec![Value::Var(w)])),
                Value::If(c, t, f)
                    if matches!(f.unspan(), Value::Null)
                        && let Value::Call(g, args) = c.unspan()
                        && *g == distinct
                        && let Some(pair) = var_pair(args)
                        && guards.contains(&pair)
                        && hook_tests_presence(t, pair.0, present) =>
                {
                    Some((**t).clone())
                }
                _ => None,
            };
            if let Some(l) = lowered {
                *n = l;
            }
        });
        data.bodies[d as usize].code = code;
    }
    total
}

/// The hook a return guards: `if OpConvBoolFromRef(w) <hook> else null` — a release that
/// itself tests `w` for a store, so on a null `w` the lowered form does what the guard did.
fn hook_tests_presence(t: &Value, w: u16, present: u32) -> bool {
    matches!(t.unspan(), Value::If(c, _, f)
        if matches!(f.unspan(), Value::Null)
            && matches!(c.unspan(), Value::Call(g, a) if *g == present
                && matches!(a.as_slice(), [x] if matches!(x.unspan(), Value::Var(x) if *x == w))))
}
