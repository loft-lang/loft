// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps): which locals can share a store
//! The may-share partition of a function's record locals (@PLN239 P2 S2): two locals in
//! different classes never name one store on any run.  Read by the scope pass's per-arm
//! releases (`free_vars`) and by `opt::alias_guards`, which drops a guard between two classes.

use crate::data::{Data, Type, Value};
use crate::variables::Function;

/// A variable that can hold a store's identity: anything but a scalar or a text.
pub(crate) fn holds_store(vars: &Function, v: u16) -> bool {
    type_holds_store(vars.tp(v))
}

/// [`holds_store`] of a type: anything but a scalar or a text.
pub(crate) fn type_holds_store(tp: &Type) -> bool {
    !matches!(
        tp.base(),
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
pub(crate) fn partition(codes: &[&Value], vars: &Function, data: &Data) -> Partition {
    partition_but(codes, vars, data, None)
}

/// [`partition`], where a call of `copies` hands no name on: it copies what it is given.
#[expect(
    clippy::many_single_char_names,
    reason = "IR walk in the plan's notation: f holder, g closure, o owner, c capture, v value"
)]
pub(super) fn partition_but(
    codes: &[&Value],
    vars: &Function,
    data: &Data,
    copies: Option<u32>,
) -> Partition {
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
                Value::Call(d, args)
                    if copies != Some(*d) && !moves_no_identity(data.def(*d).name()) =>
                {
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
