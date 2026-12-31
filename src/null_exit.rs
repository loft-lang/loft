// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)
//! `@FR-N-Road`'s null-arm clause — a `-> vector<T>?` function answers its return buffer on
//! every exit, a `null` exit included: the buffer is marked ABSENT and answered.
//!
//! The caller owns the buffer it hands in, and with every exit answering it the owner of the
//! answer is the same whichever arm ran.  A `null` exit answering the null handle instead
//! left the buffer unanswered: a direct call frees the buffer it minted anyway, but a call
//! through a function value owns the ANSWER (@PLN239 P4 S7), so the buffer the call minted
//! had no owner on the null path.
//!
//! The absent form is the one `return r` already takes for a null local `r`:
//! `OpReplaceVector(buffer, null, elem)` releases what the buffer held and writes the absent
//! marker into its slot (`Stores::vector_replace`), and the buffer then reads `null` to
//! `== null`, `??`, a `for` and a copy alike (`vectors::is_absent_collection`).
//!
//! Admission: a loft-defined function whose return type is `vector<T>?` with a hidden return
//! buffer its signature names (every other exit delivers into it).  Each `OpNullRefSentinel()` in return position — the
//! operand of a `return`, or the function's tail through blocks, inserts and both arms of an
//! `if`, or the value assigned to a local only those exits read — becomes the absent form.  `LOFT_NO_NULL_EXIT_BUFFER=1` is the switch.
use crate::data::{Data, Type, Value};
use crate::database::Stores;
use std::collections::HashMap;

fn off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_NULL_EXIT_BUFFER").is_some())
}

struct Cx {
    buffer: u16,
    elem: i32,
    sentinel: u32,
    replace: u32,
    /// Each local an exit answers, once per exit.
    returned: Vec<u16>,
    /// The locals read by their exits alone, whose assignments are return positions too.
    temps: Vec<u16>,
}

impl Cx {
    fn is_null(&self, v: &Value) -> bool {
        matches!(v.unspan(), Value::Call(d, a) if *d == self.sentinel && a.is_empty())
    }

    /// The buffer marked absent, ahead of `answer` (the buffer, or a `return` of it).
    fn absent_then(&self, answer: Value) -> Value {
        Value::Insert(vec![
            Value::Call(
                self.replace,
                vec![
                    Value::Var(self.buffer),
                    Value::Call(self.sentinel, Vec::new()),
                    Value::Int(self.elem),
                ],
            ),
            answer,
        ])
    }

    /// Rewrite every null exit under `node`; `tail` says whether `node`'s value is the
    /// function's answer.  Answers how many exits changed.
    fn walk(&mut self, node: &mut Value, tail: bool) -> usize {
        if tail && self.is_null(node) {
            *node = self.absent_then(Value::Var(self.buffer));
            return 1;
        }
        match node {
            Value::Var(v) if tail && *v != self.buffer => {
                self.returned.push(*v);
                0
            }
            Value::Span(b) => self.walk(&mut b.1, tail),
            Value::Return(inner) => {
                if self.is_null(inner) {
                    *node = self.absent_then(Value::Return(Box::new(Value::Var(self.buffer))));
                    1
                } else {
                    self.walk(inner, true)
                }
            }
            Value::If(cond, then, other) => {
                self.walk(cond, false) + self.walk(then, tail) + self.walk(other, tail)
            }
            Value::Block(bl) => {
                let n = bl.operators.len();
                let mut fired = 0;
                for (i, op) in bl.operators.iter_mut().enumerate() {
                    fired += self.walk(op, tail && i + 1 == n);
                }
                fired
            }
            Value::Insert(ops) => {
                let n = ops.len();
                let mut fired = 0;
                for (i, op) in ops.iter_mut().enumerate() {
                    fired += self.walk(op, tail && i + 1 == n);
                }
                fired
            }
            Value::Loop(bl) => {
                let mut n = 0;
                for op in &mut bl.operators {
                    n += self.walk(op, false);
                }
                n
            }
            Value::Set(t, v) => {
                let answers = self.temps.contains(t);
                self.walk(v, answers)
            }
            Value::Drop(v) => self.walk(v, false),
            Value::Call(_, args) => {
                let mut n = 0;
                for a in args {
                    n += self.walk(a, false);
                }
                n
            }
            _ => 0,
        }
    }
}

/// Mark every null exit of function `d_nr` as its absent buffer; a no-op under the switch and
/// for a function that answers no nullable vector through a buffer.
pub fn rewrite(data: &mut Data, database: &mut Stores, d_nr: u32) {
    if off() {
        return;
    }
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    if !def.is_loft_defined(def_body) || !matches!(def.returned(), Type::Optional(_)) {
        return;
    }
    let Type::Vector(content, _) = def.returned().ret_promo_base() else {
        return;
    };
    let Some(buffer) = crate::exit_vector::own_return_buffer(data, d_nr) else {
        return;
    };
    // Only where the signature names the buffer: its other exits deliver into it.  A function
    // whose other exit answers a store of its own (a native's, a forwarded call's) names no
    // buffer, and its caller frees the answer and then the buffer: an absent buffer answered
    // there is freed twice.  Its null exit stays the null handle.
    let names_buffer = data.def(d_nr).hidden_return_buffer_attr().is_some_and(|a| {
        u16::try_from(a).is_ok_and(|a| {
            data.def(d_nr)
                .returned()
                .ret_promo_base()
                .depend()
                .contains(&a)
        })
    });
    if !names_buffer {
        return;
    }
    // The element type the buffer's own copies name (`Parser::append_elem_tp`).
    let Some(elem) = data.vector_element_type(&content.clone(), database) else {
        return;
    };
    let elem = i32::from(elem);
    let mut cx = Cx {
        buffer,
        elem,
        sentinel: data.def_nr("OpNullRefSentinel"),
        replace: data.def_nr("OpReplaceVector"),
        returned: Vec::new(),
        temps: Vec::new(),
    };
    if cx.sentinel == u32::MAX || cx.replace == u32::MAX {
        return;
    }
    let mut code = std::mem::replace(&mut data.bodies[d_nr as usize].code, Value::Null);
    cx.walk(&mut code, true);
    // A local the answer is bound to (`__ret_N = if … { null } else { … }; return __ret_N`)
    // answers through its assignments, when its exits are all that read it: a local read
    // anywhere else could carry the buffer to a write the exit then copies over.
    let mut reads: HashMap<u16, usize> = HashMap::new();
    code.any_node(&mut |n| {
        if let Value::Var(v) = n {
            *reads.entry(*v).or_default() += 1;
        }
        false
    });
    let mut exits: HashMap<u16, usize> = HashMap::new();
    for v in std::mem::take(&mut cx.returned) {
        *exits.entry(v).or_default() += 1;
    }
    cx.temps = exits
        .into_iter()
        .filter(|(v, n)| reads.get(v) == Some(n))
        .map(|(v, _)| v)
        .collect();
    if !cx.temps.is_empty() {
        cx.walk(&mut code, true);
    }
    data.bodies[d_nr as usize].code = code;
}
