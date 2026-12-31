// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)
//! `@FR-R-SelfReplace` — a vector delivered into the buffer it already is costs nothing.
//!
//! A function that builds its result in its buffer names the vector as a view of it:
//! `runs = OpGetField(B, 0)`, the same reference as `B`.  Every return then delivers that
//! local into the buffer, `OpReplaceVector(B, runs)`, because the parser emits the delivery
//! wherever a local leaves.  When the two name the same slot the replace does nothing —
//! `Stores::vector_replace` answers the identity case without a change — but only after it
//! has asked about parse errors and read both slots.  This pass drops the replace when the
//! IR proves the two are the same reference: the view is bound once, in the body's own
//! statement list (so exactly once per call, and before every replace it can reach), and
//! after that binding neither the view nor `B` is assigned, re-pointed by an operator that writes a variable's slot, or freed.
//! One IR rewrite on the closed program, so both backends get it; `LOFT_NO_SELF_REPLACE=1`
//! is the switch, `LOFT_TRACE_SELF_REPLACE=1` names each function that drops one.
use crate::data::{Data, DefType, Value};

fn off() -> bool {
    crate::env_once!(std::env::var("LOFT_NO_SELF_REPLACE").is_ok_and(|v| v != "0"))
}

fn trace() -> bool {
    crate::env_once!(std::env::var("LOFT_TRACE_SELF_REPLACE").is_ok_and(|v| v != "0"))
}

/// May the call `op(args)` change which record `Var(v)` names?  A variable handed to an
/// operator's `const` parameter is its SLOT (`OpDatabase(pos, tp)` writes it); a free
/// releases what its first argument names (the others are witnesses it only compares).  A
/// parameter list shorter than the call answers yes.
fn repoints(data: &Data, op: u32, args: &[Value], v: u16) -> bool {
    let def = data.def(op);
    let attrs = def.attributes();
    args.iter().enumerate().any(|(i, a)| {
        matches!(a.unspan(), Value::Var(n) if *n == v)
            && ((i == 0 && def.name().starts_with("OpFreeRef"))
                || attrs.get(i).is_none_or(|at| at.constant))
    })
}

/// Is `v` assigned, re-pointed or freed anywhere in `code`?
fn disturbed(data: &Data, code: &[Value], v: u16) -> bool {
    code.iter().any(|s| {
        s.any_node(&mut |n| match n {
            Value::Set(x, _) | Value::TuplePut(x, _, _) | Value::Iter(x, _, _, _) => *x == v,
            Value::Call(op, args) => repoints(data, *op, args, v),
            _ => false,
        })
    })
}

/// Does a statement of `code` replace the buffer `b` with its view `x`?
fn replaces(code: &[Value], replace: u32, b: u16, x: u16) -> bool {
    code.iter().any(|s| {
        s.any_node(&mut |n| {
            matches!(n, Value::Call(op, args) if *op == replace
                && matches!(args.first().map(Value::unspan), Some(Value::Var(d)) if *d == b)
                && matches!(args.get(1).map(Value::unspan), Some(Value::Var(s)) if *s == x))
        })
    })
}

/// Drop the self-replaces of one body's statement list; answers how many.
fn drop_in(data: &Data, d: u32, ops: &mut [Value], replace: u32, field: u32) -> usize {
    let mut views: Vec<(usize, u16, u16)> = Vec::new();
    for (k, s) in ops.iter().enumerate() {
        if let Value::Set(x, val) = s.unspan()
            && let Value::Call(f, args) = val.unspan()
            && *f == field
            && let [base, at, ..] = args.as_slice()
            && let Value::Var(b) = base.unspan()
            && matches!(at.unspan(), Value::Int(0))
        {
            views.push((k, *x, *b));
        }
    }
    let mut dropped = 0;
    for (k, x, b) in views {
        let after = &ops[k + 1..];
        if x == b {
            continue;
        }
        let why = if disturbed(data, after, x) {
            Some("the view is assigned, re-pointed or freed after its bind")
        } else if disturbed(data, after, b) {
            Some("the buffer is assigned, re-pointed or freed after the bind")
        } else {
            None
        };
        if let Some(why) = why {
            // A view no statement replaces its buffer with is not this rule's pattern.
            if crate::rewrite_census::declines_wanted() && replaces(after, replace, b, x) {
                let def = data.def(d);
                let def_body = data.body(d);
                crate::rewrite_census::declined_in(
                    "R-SelfReplace",
                    def.name(),
                    def_body.variables().name(x),
                    why,
                );
            }
            continue;
        }
        for s in &mut ops[k + 1..] {
            s.map_nodes(&mut |n| {
                if let Value::Call(op, args) = n.unspan()
                    && *op == replace
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(d)) if *d == b)
                    && matches!(args.get(1).map(Value::unspan), Some(Value::Var(s)) if *s == x)
                {
                    *n = Value::Insert(Vec::new());
                    dropped += 1;
                }
            });
        }
    }
    dropped
}

/// Drop every proven self-replace of the program; a no-op under the switch.
pub fn rewrite_program(data: &mut Data) {
    if off() {
        return;
    }
    let (replace, field) = (data.def_nr("OpReplaceVector"), data.def_nr("OpGetField"));
    if replace == u32::MAX || field == u32::MAX {
        return;
    }
    let mut fired = 0usize;
    for d_nr in 0..data.definitions.len() {
        let d = d_nr as u32;
        if data.def_type(d) != DefType::Function || !data.def(d).is_loft_defined(data.body(d)) {
            continue;
        }
        let mut code = std::mem::replace(&mut data.bodies[d_nr].code, Value::Null);
        if let Value::Block(b) = code.unspan_mut() {
            let n = drop_in(data, d, &mut b.operators, replace, field);
            if n > 0 && trace() {
                eprintln!("self-replace: {} drops {n}", data.def(d).name());
            }
            fired += n;
        }
        data.bodies[d_nr].code = code;
    }
    // @decline-owed: a view bound outside the body's own statement list; one whose view or
    //   buffer is disturbed after the bind reports
    crate::rewrite_census::fired("R-SelfReplace", fired);
}
