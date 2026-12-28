// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapOwn`, `@FR-B-Copy` — a captured view whose bind names one of several stores is a copy
//! (loft#3198).
//!
//! `c = w[i] ?? d(9); f = fn() -> integer { c.x }`: a closure releases the store its capture names,
//! so for a view of one place the frame leaves that container to the closure.  Which store a join
//! names is a fact of the run, and the container was released twice, or by nobody where the value
//! was absent.  The copy is the closure's on every path, and the container stays the frame's.
//!
//! `LOFT_NO_JOINED_VIEW_CAPTURE=1` leaves such a bind a view.

use crate::data::{Data, Type, Value};
use crate::fxhash::FxHashSet as HashSet;
use crate::variables::Function;

/// The captured views `code` binds to a `??`, an `if` or a `match` that views a container on one
/// path and holds a record of its own, another container's or none on the other.
pub(super) fn joined_view_captures(
    code: &Value,
    function: &Function,
    data: &Data,
    out: &mut HashSet<u16>,
) {
    let views = |v: u16| {
        v < function.count() && function.is_captured(v) && !function.tp(v).depend().is_empty()
    };
    if !(0..function.count()).any(views) {
        return;
    }
    code.walk(&mut |n| {
        if let Value::Set(v, rhs) = n.unspan()
            && views(*v)
            && (matches!(function.tp(*v), Type::Optional(_)) || names_a_join(rhs, data))
        {
            out.insert(*v);
        }
    });
}

/// Is the place `value` answers in one of several stores?  A branch says so where it is the
/// value, the subject a `!` tests (`(if c { a } else { b })!`, held in a temp of its own), or what
/// a projection reads out of (`b.t?.v`).  A tuple's member behind such a temp counts as well: the
/// tuple releases it whatever captured it.
fn names_a_join(value: &Value, data: &Data) -> bool {
    let mut tails: Vec<&Value> = Vec::new();
    super::witness::value_tails(value, &mut tails);
    let [tail] = tails[..] else {
        return tails.len() > 1;
    };
    match tail {
        Value::Var(t) => {
            let mut bound: Option<&Value> = None;
            value.walk(&mut |n| {
                if let Value::Set(x, rhs) = n.unspan()
                    && x == t
                {
                    bound = Some(rhs);
                }
            });
            bound
                .is_some_and(|b| matches!(b.unspan(), Value::TupleGet(..)) || names_a_join(b, data))
        }
        Value::Call(d, args) if crate::use_analysis::names_a_place(data, *d) => {
            args.first().is_some_and(|a| names_a_join(a, data))
        }
        _ => false,
    }
}
