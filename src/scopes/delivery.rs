// Copyright (c) 2025-2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-H-Drop`'s reassignment clause at a `return` — a vector local that IS the return buffer
//! still holds its elements when the function answers another vector, and the delivery empties
//! the buffer before it copies the answer in.  Emptying runs no hook (`@FR-H-Drop-Not`), so the
//! delivery releases them first, by name.
//!
//! The answer is complete at that point and stands in another store, so nothing is kept aside
//! for later.  Which deliveries qualify is read from the body: one whose answer may be the buffer
//! itself, or a view into it, displaces nothing that can be told here, and is left alone.

use crate::data::{Data, Type, Value, v_if};
use crate::variables::Function;
use std::cell::Cell;

struct Delivery<'a> {
    data: &'a Data,
    function: &'a Function,
    buffer: u16,
    /// The cascade over the buffer's elements.
    cascade: u32,
    /// The locals bound, somewhere in the body, to a value that may be the buffer.
    may_be_buffer: Vec<u16>,
    /// Can the function have written the buffer where the walk stands?  Before its first write the
    /// buffer holds what the caller left in it, elements the caller handed on: the write that
    /// empties it runs no hook over them, and neither does an exit ahead of it (loft#3133).
    written: Cell<bool>,
}

/// Release what each delivery in `code` displaces from the promoted return buffer.
/// `LOFT_NO_DELIVERY_RELEASE=1` leaves them out.
pub(super) fn release_displaced(d_nr: u32, code: &mut Value, function: &Function, data: &Data) {
    if !crate::keys::delivery_release() {
        return;
    }
    let promoted = (0..function.count()).find_map(|v| {
        let Type::Vector(elem, _) = function.tp(v).base() else {
            return None;
        };
        if !function.is_argument(v) || !super::handoff::promoted_ret_buffer(data, d_nr, function, v)
        {
            return None;
        }
        let cascade = data.drop_cascade_nr(data.collection_def_nr(elem));
        (cascade != u32::MAX).then_some((v, cascade))
    });
    let Some((buffer, cascade)) = promoted else {
        return;
    };
    let mut may_be_buffer = Vec::new();
    code.walk(&mut |n| {
        if let Value::Set(v, rhs) = n
            && *v != buffer
            && rhs.reads_var(buffer)
            && !answers_another_buffer(rhs, buffer, data)
        {
            may_be_buffer.push(*v);
        }
    });
    let delivery = Delivery {
        data,
        function,
        buffer,
        cascade,
        may_be_buffer,
        written: Cell::new(false),
    };
    delivery.visit(code, true);
}

/// A call that only reads the buffer and answers a store it was handed for its result.
fn answers_another_buffer(rhs: &Value, buffer: u16, data: &Data) -> bool {
    let Value::Call(d, args) = rhs.unspan() else {
        return false;
    };
    let def = data.def(*d);
    let Some(at) = def.hidden_return_buffer_attr() else {
        return false;
    };
    let attributes = def.attributes();
    !matches!(args.get(at).map(Value::unspan), Some(Value::Var(b)) if *b == buffer)
        && def.returned().depend().iter().all(|&a| {
            attributes
                .get(a as usize)
                .is_some_and(|attribute| attribute.hidden)
        })
}

impl Delivery<'_> {
    /// `answers`: the value of `node` is the function's answer.
    fn visit(&self, node: &mut Value, answers: bool) {
        // A pass of a loop stands after the passes before it.
        if matches!(node, Value::Loop(_)) && self.names_buffer(node) {
            self.written.set(true);
        }
        match node {
            Value::Span(b) => self.visit(&mut b.1, answers),
            // Null leaves the elements behind in a buffer the caller is told is absent.
            Value::Return(value) if self.is_null(value) => self.release_before(node),
            _ if answers && self.is_null(node) => self.release_before(node),
            Value::Return(value) => self.visit(value, true),
            Value::Block(bl) => self.visit_list(&mut bl.operators, answers),
            Value::Insert(ops) => self.visit_list(ops, answers),
            Value::If(test, then, other) => {
                self.visit(test, false);
                let before = self.written.get();
                self.visit(then, answers);
                let after = self.written.replace(before);
                self.visit(other, answers);
                self.written.set(self.written.get() || after);
            }
            other => {
                other.for_each_child_mut(&mut |child| self.visit(child, false));
                if other.var_named_here() == Some(self.buffer) {
                    self.written.set(true);
                }
            }
        }
    }

    fn names_buffer(&self, node: &Value) -> bool {
        let mut found = false;
        node.walk(&mut |n| found |= n.var_named_here() == Some(self.buffer));
        found
    }

    fn visit_list(&self, ops: &mut Vec<Value>, answers: bool) {
        let Some(last) = ops.len().checked_sub(1) else {
            return;
        };
        for (i, op) in ops.iter_mut().enumerate() {
            self.visit(op, answers && i == last);
        }
        let delivered = match ops[last].unspan() {
            Value::Return(value) => self.is_buffer(value),
            value => answers && self.is_buffer(value),
        };
        if !delivered {
            return;
        }
        let mut end = last;
        while end > 0 && self.call_args(&ops[end - 1], "OpFreeRef").is_some() {
            end -= 1;
        }
        let Some(start) = self.delivery_start(&ops[..end]) else {
            return;
        };
        // One statement: the clear inside is no refill whose elements are still owed.
        let mut group = vec![self.release()];
        group.extend(ops.drain(start..end));
        ops.insert(start, Value::Insert(group));
    }

    fn release(&self) -> Value {
        v_if(
            Value::Call(
                self.data.def_nr("OpConvBoolFromRef"),
                vec![Value::Var(self.buffer)],
            ),
            Value::Call(self.cascade, vec![Value::Var(self.buffer)]),
            Value::Null,
        )
    }

    fn release_before(&self, node: &mut Value) {
        if !self.written.get() {
            return;
        }
        let exit = std::mem::replace(node, Value::Null);
        *node = Value::Insert(vec![self.release(), exit]);
    }

    fn is_null(&self, value: &Value) -> bool {
        matches!(value.unspan(), Value::Null)
            || self.call_args(value, "OpNullRefSentinel").is_some()
    }

    /// Where the statements that empty the buffer and copy another store's elements into it
    /// start, when `ops` ends in them.
    fn delivery_start(&self, ops: &[Value]) -> Option<usize> {
        let copy = ops.len().checked_sub(1)?;
        let (args, start) = if let Some(args) = self.call_args(&ops[copy], "OpReplaceVector") {
            (args, copy)
        } else {
            let args = self
                .call_args(&ops[copy], "OpAppendVector")
                .or_else(|| self.call_args(&ops[copy], "OpAdoptVector"))?;
            let clear = copy.checked_sub(1)?;
            // The author's `d.clear()` runs no hook (`@FR-H-Drop-Not`); it carries its place in
            // the source, and the one a delivery makes carries none.
            if matches!(ops[clear], Value::Span(_)) {
                return None;
            }
            let cleared = self.call_args(&ops[clear], "OpClearVector")?;
            if !self.is_buffer(cleared.first()?) {
                return None;
            }
            (args, clear)
        };
        (self.is_buffer(args.first()?) && !self.may_view_buffer(args.get(1)?)).then_some(start)
    }

    fn call_args<'v>(&self, op: &'v Value, name: &str) -> Option<&'v [Value]> {
        match op.unspan() {
            Value::Call(d, args) if self.data.def(*d).name() == name => Some(args),
            _ => None,
        }
    }

    fn is_buffer(&self, value: &Value) -> bool {
        matches!(value.unspan(), Value::Var(v) if *v == self.buffer)
    }

    /// May `value` be the buffer, or stand inside it?
    fn may_view_buffer(&self, value: &Value) -> bool {
        let mut work: Vec<u16> = Vec::new();
        value.walk(&mut |n| {
            if let Some(v) = n.var_named_here() {
                work.push(v);
            }
        });
        let mut next = 0;
        while next < work.len() {
            let v = work[next];
            next += 1;
            if v == self.buffer || self.may_be_buffer.contains(&v) {
                return true;
            }
            for d in self.function.tp(v).depend() {
                if d < self.function.count() && !work.contains(&d) {
                    work.push(d);
                }
            }
        }
        false
    }
}
