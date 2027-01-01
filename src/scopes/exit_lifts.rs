// Copyright (c) 2027 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-O-Complete` — a temp a call takes for one of its operands after all of them were scanned
//! (`t += if stop { return 7 } else { f(t) }` holds the old `t`) is released on every way out of
//! the operands that run after it: the `return`, `break` or `continue` was written out before the
//! temp was made, so its releases do not name it (loft#3324).

use super::Scopes;
use super::free_vars::Delivered;
use crate::data::{Data, Type, Value};
use crate::variables::Function;

impl Scopes<'_> {
    /// Release the temps `var_order` holds from `from` on at each exit of the operands that run
    /// after the bind of the temp, in `preamble` and in `ls`.  `LOFT_NO_EXIT_LIFT_RELEASE=1`
    /// leaves every exit as it is.
    pub(super) fn release_lifts_on_exits(
        &mut self,
        from: usize,
        preamble: &mut [Value],
        ls: &mut [Value],
        function: &mut Function,
        data: &Data,
    ) {
        if from >= self.var_order.len()
            || !crate::keys::exit_lift_release_enabled()
            || !preamble.iter().chain(ls.iter()).any(|op| leaves(op, 0))
        {
            return;
        }
        for at in from..self.var_order.len() {
            let lift = self.var_order[at];
            if self.var_scope.get(&lift) != Some(&self.scope) {
                continue;
            }
            let Some(bound) = preamble.iter().position(|op| op.reads_var(lift)) else {
                continue;
            };
            // The sweep of the scope the temp lives in, asked of this temp alone.
            let order = std::mem::replace(&mut self.var_order, vec![lift]);
            let frees = self.get_free_vars(
                function,
                data,
                self.scope,
                &Type::Void,
                u16::MAX,
                &Delivered::default(),
            );
            self.var_order = order;
            if frees.is_empty() {
                continue;
            }
            for op in preamble[bound + 1..].iter_mut().chain(ls.iter_mut()) {
                release_ahead_of_exits(op, &frees, 0);
            }
        }
    }
}

/// Is `op` itself an exit of the operand it stands in, `depth` loops into it?
fn is_exit(op: &Value, depth: u16) -> bool {
    match op.unspan() {
        Value::Return(_) => true,
        Value::Break(out) | Value::Continue(out) => *out >= depth,
        _ => false,
    }
}

/// Does `op` hold an exit that leaves it?
fn leaves(op: &Value, depth: u16) -> bool {
    if is_exit(op, depth) {
        return true;
    }
    let inner = depth + u16::from(matches!(op.unspan(), Value::Loop(_)));
    let mut found = false;
    op.for_each_child(&mut |c| found = found || leaves(c, inner));
    found
}

/// Put `frees` ahead of each exit of `op`.  The value of a `return` was scanned before the temp
/// was made, so it never reads it, and nothing in it runs ahead of the releases.
fn release_ahead_of_exits(op: &mut Value, frees: &[Value], depth: u16) {
    if is_exit(op, depth) {
        let exit = std::mem::replace(op, Value::Null);
        let mut ops = frees.to_vec();
        ops.push(exit);
        *op = Value::Insert(ops);
        return;
    }
    let inner = depth + u16::from(matches!(op.unspan(), Value::Loop(_)));
    match op.unspan_mut() {
        Value::Block(bl) | Value::Loop(bl) => in_list(&mut bl.operators, frees, inner),
        Value::Insert(ops) => in_list(ops, frees, inner),
        plain => plain.for_each_child_mut(&mut |c| release_ahead_of_exits(c, frees, inner)),
    }
}

fn in_list(ops: &mut Vec<Value>, frees: &[Value], depth: u16) {
    let mut at = 0;
    while at < ops.len() {
        if is_exit(&ops[at], depth) {
            ops.splice(at..at, frees.iter().cloned());
            at += frees.len();
        } else {
            release_ahead_of_exits(&mut ops[at], frees, depth);
        }
        at += 1;
    }
}
