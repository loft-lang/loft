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

use crate::data::{Data, DefType, Type, Value};
use crate::variables::Function;

/// A variable that can hold a store's identity: anything but a scalar or a text.
fn holds_store(vars: &Function, v: u16) -> bool {
    !matches!(
        vars.tp(v).base(),
        Type::Integer(..)
            | Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Text(_)
            | Type::Null
            | Type::Void
            | Type::Enum(_, false, _)
    )
}

/// The may-share-a-store classes of a function's locals ([`partition`]).
pub(crate) struct Partition {
    parent: Vec<u16>,
}

impl Partition {
    pub(crate) fn find(&mut self, v: u16) -> u16 {
        let mut r = v;
        while self.parent[r as usize] != r {
            r = self.parent[r as usize];
        }
        let mut c = v;
        while self.parent[c as usize] != r {
            let n = self.parent[c as usize];
            self.parent[c as usize] = r;
            c = n;
        }
        r
    }

    fn join(&mut self, a: u16, b: u16) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb {
            self.parent[ra.max(rb) as usize] = ra.min(rb);
        }
    }
}

/// The ops whose operands share no identity through the call.
fn moves_no_identity(name: &str) -> bool {
    name.starts_with("OpFreeRef")
        || matches!(
            name,
            "OpDistinctStore" | "OpCopyRecord" | "OpEqRef" | "OpNeRef" | "OpConvBoolFromRef"
        )
}

/// The names `e` may evaluate to, store holders only.
fn value_names(e: &Value, vars: &Function, data: &Data, out: &mut Vec<u16>) {
    match e.unspan() {
        Value::Var(v) => {
            if (*v as usize) < vars.count() as usize && holds_store(vars, *v) {
                out.push(*v);
            }
        }
        // A block's value is not always its last operator: a scope-exit free can follow it
        // (`{ …; __ref_p2_1; OpFreeRef(__lift_1) }`).  Every operator is read — a statement
        // or a void call names nothing, so this costs nearly no precision.
        Value::Block(bl) => {
            for op in &bl.operators {
                value_names(op, vars, data, out);
            }
        }
        Value::Insert(ops) => {
            for op in ops {
                value_names(op, vars, data, out);
            }
        }
        Value::If(_, t, f) => {
            value_names(t, vars, data, out);
            value_names(f, vars, data, out);
        }
        Value::Call(d, args) => {
            let def = data.def(*d);
            let scalar = matches!(
                def.returned().base(),
                Type::Integer(..)
                    | Type::Boolean
                    | Type::Float
                    | Type::Single
                    | Type::Character
                    | Type::Text(_)
                    | Type::Null
                    | Type::Void
                    | Type::Enum(_, false, _)
            );
            if !scalar {
                for a in args {
                    value_names(a, vars, data, out);
                }
            }
        }
        Value::CallRef(f, args) => {
            out.push(*f);
            for a in args {
                value_names(a, vars, data, out);
            }
        }
        Value::Return(x) | Value::Drop(x) | Value::Yield(x) => value_names(x, vars, data, out),
        Value::Tuple(xs) | Value::Parallel(xs) => {
            for x in xs {
                value_names(x, vars, data, out);
            }
        }
        Value::TupleGet(v, _) | Value::FnRef(_, v, _) | Value::FnRefDnr(v) => {
            if (*v as usize) < vars.count() as usize {
                out.push(*v);
            }
        }
        Value::Loop(bl) => {
            // A loop's value comes out of a `break` somewhere inside: every name in it.
            Value::Block(bl.clone()).any_node(&mut |n| {
                if let Value::Var(v) = n
                    && (*v as usize) < vars.count() as usize
                    && holds_store(vars, *v)
                {
                    out.push(*v);
                }
                false
            });
        }
        _ => {}
    }
}

/// The classes over `codes` (a body, or a body and the expression a pass is rewriting): two
/// locals in different classes can never name one store.
#[expect(
    clippy::many_single_char_names,
    reason = "IR walk in the plan's notation: f holder, g closure, o owner, c capture, v value"
)]
pub(crate) fn partition(codes: &[&Value], vars: &Function, data: &Data) -> Partition {
    let n = vars.count() as usize;
    let mut p = Partition {
        parent: (0..n as u16).collect(),
    };
    let mut external: Option<u16> = None;
    for v in 0..n as u16 {
        if vars.is_argument(v) || vars.is_captured(v) {
            match external {
                Some(e) => p.join(e, v),
                None => external = Some(v),
            }
        }
        for d in vars.tp(v).depend() {
            if (d as usize) < n {
                p.join(v, d);
            }
        }
    }
    let mut names: Vec<u16> = Vec::new();
    for code in codes {
        code.any_node(&mut |node| {
            match node {
                Value::Set(x, e) | Value::TuplePut(x, _, e) if (*x as usize) < n => {
                    names.clear();
                    value_names(e, vars, data, &mut names);
                    for &y in &names {
                        p.join(*x, y);
                    }
                }
                Value::Call(d, args) if !moves_no_identity(data.def(*d).name()) => {
                    names.clear();
                    for a in args {
                        value_names(a, vars, data, &mut names);
                    }
                    for w in names.windows(2) {
                        p.join(w[0], w[1]);
                    }
                }
                Value::CallRef(f, args) => {
                    names.clear();
                    names.push(*f);
                    for a in args {
                        value_names(a, vars, data, &mut names);
                    }
                    for w in names.windows(2) {
                        p.join(w[0], w[1]);
                    }
                }
                Value::Iter(v, a, b, c) if (*v as usize) < n => {
                    names.clear();
                    for x in [a, b, c] {
                        value_names(x, vars, data, &mut names);
                    }
                    for &y in &names {
                        p.join(*v, y);
                    }
                }
                _ => {}
            }
            false
        });
    }
    p
}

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

/// Lower (or, in report mode, list) every store guard between two names in different
/// classes; answers how many.
pub fn rewrite_program(data: &mut Data) -> usize {
    if crate::keys::env_set("LOFT_NO_ALIAS_GUARDS") {
        return 0;
    }
    let report = std::env::var("LOFT_ALIAS_GUARDS").as_deref() == Ok("report");
    let guarded = data.def_nr("OpFreeRefIfDistinct");
    let distinct = data.def_nr("OpDistinctStore");
    let present = data.def_nr("OpConvBoolFromRef");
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
        let mut guards: Vec<(u16, u16)> = Vec::new();
        def.code().any_node(&mut |n| {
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
        let mut p = partition(&[def.code()], vars, data);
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
        let mut code = std::mem::replace(&mut data.definitions[d as usize].code, Value::Null);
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
        data.definitions[d as usize].code = code;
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
