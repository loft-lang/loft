// Copyright (c) 2027 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-H-Move` — a rebind whose value, or an arm of it, ends in the local itself:
//! `v = { v = mk(2); v }`, `l = if c { l } else { mk(3) }`.
//!
//! On such a path the local holds what the block left in it, so the bind moves nothing, displaces
//! nothing and releases nothing.  It is written as the block's own statements, ahead of every
//! analysis: each of them reads a `Set` as a value that replaces another one.

use super::arm_lift::copied_arm_value;
use crate::data::{Data, Type, Value, is_dbref, v_block};
use crate::variables::Function;

/// Every such rebind of `code` as its statements.  Only a local that an earlier statement around
/// it bound: a first bind is the block's, and has the block's scope.
/// `LOFT_NO_OWN_TAIL_STATEMENTS=1` keeps the binds.
pub(super) fn as_statements(code: &mut Value, function: &Function, data: &Data) {
    if !kept_as_binds() {
        write_out(code, &mut Vec::new(), function, data);
    }
}

/// Is the dep `d` of list `v` the list itself?  A choice with an arm that leaves `v` as it was
/// (`v = if c { v } else { mk(3) }`) names `v` among what the value reads, and no other store.
pub(super) fn names_itself(d: u16, v: u16) -> bool {
    d == v && !kept_as_binds()
}

fn kept_as_binds() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_OWN_TAIL_STATEMENTS").is_some())
}

/// [`as_statements`] for `node`, where `bound` holds the locals that are bound ahead of it.
fn write_out(node: &mut Value, bound: &mut Vec<u16>, function: &Function, data: &Data) {
    let around = bound.len();
    let scoped = matches!(node, Value::Block(_) | Value::Loop(_));
    node.for_each_child_mut(&mut |child| {
        write_out(child, bound, function, data);
        if let Value::Set(v, _) = child.unspan() {
            bound.push(*v);
        }
    });
    if scoped {
        bound.truncate(around);
    }
    if let Value::Set(v, value) = node
        && bound.contains(v)
        && holds_a_store(function.tp(*v))
        && let Some(stmts) = statements(*v, value, function, data)
    {
        *node = stmts;
    }
}

fn holds_a_store(tp: &Type) -> bool {
    is_dbref(tp.base()) || matches!(tp.base(), Type::Tuple(_))
}

/// The statements of `v = value`, or `None` where no path of `value` ends in `v`.  An arm that ends
/// elsewhere is a bind of its own.  A choice that answers a record stays one value here: the scan
/// writes it out per arm ([`super::Scopes::sink_set_into_arms`]).
fn statements(v: u16, value: &Value, function: &Function, data: &Data) -> Option<Value> {
    match copied_arm_value(value, data).unwrap_or(value).unspan() {
        Value::Var(x) => (*x == v).then(|| Value::Insert(Vec::new())),
        Value::Block(bl) if matches!(bl.name, "block" | "match" | "scalar_match") => {
            let mut stmts = (**bl).clone();
            let tail = stmts.operators.last_mut()?;
            *tail = statements(v, tail, function, data)?;
            stmts.result = Type::Void;
            Some(Value::Block(Box::new(stmts)))
        }
        Value::If(test, yes, no) if matches!(function.tp(v).base(), Type::Vector(..)) => {
            let own = [yes, no].map(|arm| statements(v, arm, function, data));
            if own.iter().all(Option::is_none) {
                return None;
            }
            let [yes, no] = [(yes, &own[0]), (no, &own[1])].map(|(arm, own)| {
                let stmt = own
                    .clone()
                    .unwrap_or_else(|| Value::Set(v, Box::new((**arm).clone())));
                v_block(vec![stmt], Type::Void, "sunk arm")
            });
            Some(Value::If(test.clone(), Box::new(yes), Box::new(no)))
        }
        _ => None,
    }
}
