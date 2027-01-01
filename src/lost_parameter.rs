// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I64 — the analyses every backend asks

//! `@FR-F-ParamText`, `@FR-F-ParamTuple` (loft#3677) — a write into a `text` or a tuple parameter
//! that nothing in the function reads is lost, for the parameter is the argument's value.
//!
//! A text that is written has an entry copy (`__tp_<name>`), and so has a tuple with a text in it;
//! any other tuple is written where the caller laid it.  The question is asked of the name the
//! body writes.  A read that only feeds the same write (`t.0 += 1`) is no read.

use crate::data::{Data, Type, Value};
use crate::variables::Function;

/// The `text` and tuple parameters of a function that are written and never read, each with the
/// word a message calls it by.
pub(crate) fn lost_writes(body: &Value, func: &Function, data: &Data) -> Vec<(u16, &'static str)> {
    let mut lost = Vec::new();
    for param in (0..func.count()).filter(|&v| func.is_argument(v)) {
        let kind = match func.tp(param).base() {
            Type::Text(_) => "text",
            Type::Tuple(_) => "tuple",
            _ => continue,
        };
        // C23-R12 — a `_` name is unused on purpose.
        if func.name(param).starts_with('_') {
            continue;
        }
        let holder = (0..func.count())
            .find(|&v| func.promoted_from(v) == param)
            .unwrap_or(param);
        let mut uses = Uses {
            data,
            holder,
            param,
            read: false,
            written: false,
        };
        uses.visit(body, None);
        if uses.written && !uses.read {
            lost.push((param, kind));
        }
    }
    lost
}

struct Uses<'a> {
    data: &'a Data,
    /// The name the body uses: the entry copy, or the parameter itself.
    holder: u16,
    param: u16,
    read: bool,
    written: bool,
}

impl Uses<'_> {
    fn is_holder(&self, code: &Value) -> bool {
        matches!(code.unspan(), Value::Var(v) if *v == self.holder)
    }

    /// The member of the holder that `code` reads.
    fn member(&self, code: &Value) -> Option<u16> {
        match code.unspan() {
            Value::TupleGet(v, i) if *v == self.holder => Some(*i),
            _ => None,
        }
    }

    /// The arguments of a call of a standard operator whose name `asked` accepts.
    fn operator<'v>(&self, code: &'v Value, asked: impl Fn(&str) -> bool) -> Option<&'v [Value]> {
        match code.unspan() {
            Value::Call(d, args) if asked(self.data.def(*d).name()) => Some(args),
            _ => None,
        }
    }

    /// Note how `code` uses the holder.  `member` is the one being given a new value made by
    /// operators alone: reading it there only feeds that write.
    fn visit(&mut self, code: &Value, member: Option<u16>) {
        if self.read {
            return;
        }
        match code.unspan() {
            Value::Var(v) if *v == self.holder => self.read = true,
            Value::TupleGet(v, i) if *v == self.holder => self.read |= member != Some(*i),
            // The entry copy takes the argument; no program assigns a parameter (F-ParamNoAssign).
            Value::Set(v, _) if *v == self.holder => self.read |= self.holder == self.param,
            Value::TuplePut(v, i, value) if *v == self.holder => {
                self.written = true;
                self.visit(value, Some(*i));
            }
            // `out += c`: a null text stays null, so the append asks for it first.
            Value::If(asked, yes, no)
                if matches!(**no, Value::Null)
                    && self
                        .operator(asked, |n| n == "OpConvBoolFromText")
                        .is_some_and(|a| self.is_holder(&a[0])) =>
            {
                self.visit(yes, None);
            }
            Value::Call(..) => self.visit_call(code.unspan(), member),
            Value::Block(b) => self.visit_steps(&b.operators),
            Value::Insert(items) => self.visit_steps(items),
            other => other.for_each_child(&mut |c| self.visit(c, None)),
        }
    }

    fn visit_call(&mut self, code: &Value, member: Option<u16>) {
        let Value::Call(d, args) = code else { return };
        let name = self.data.def(*d).name();
        let released = name.starts_with("OpFree")
            && args
                .first()
                .is_some_and(|a| self.is_holder(a) || self.member(a).is_some());
        if released {
            return;
        }
        // A text grows in place, and a record a tuple holds is written through its member.
        let written = args.first().is_some_and(|a| {
            writes_text(name) && self.is_holder(a)
                || crate::op_sets::is_first_arg_write_name(name) && self.member(a).is_some()
        });
        let rest = if written {
            self.written = true;
            &args[1..]
        } else {
            args.as_slice()
        };
        let member = member.filter(|_| name.starts_with("Op"));
        for a in rest {
            self.visit(a, member);
        }
    }

    /// Statements in their order: a member that is taken out, changed and put back is written.
    fn visit_steps(&mut self, steps: &[Value]) {
        for (at, step) in steps.iter().enumerate() {
            // A tuple in a tuple: `inner = t.1; inner.0 = …; t.1 = inner`.
            if let Value::Set(held, from) = step.unspan()
                && let Some(i) = self.member(from)
                && self.put_back(&steps[at + 1..], *held, i)
            {
                continue;
            }
            // A text in a tuple: `work = ""; work += t.1; work += …; t.1 = work`.
            if let Some([held, from]) = self.operator(step, |n| n == "OpAppendText")
                && let Value::Var(held) = held.unspan()
                && let Some(i) = self.member(from)
                && self.put_back(&steps[at + 1..], *held, i)
            {
                continue;
            }
            self.visit(step, None);
        }
    }

    /// Do `steps` only write `held` until it is put in member `i` of the holder?
    fn put_back(&self, steps: &[Value], held: u16, i: u16) -> bool {
        let names_it = |code: &Value| {
            code.any_node(&mut |n| match n {
                Value::Var(v) | Value::TupleGet(v, _) | Value::TuplePut(v, _, _) => *v == held,
                _ => false,
            })
        };
        for step in steps {
            match step.unspan() {
                Value::TuplePut(v, m, value) if *v == self.holder && *m == i => {
                    return matches!(value.unspan(), Value::Var(w) if *w == held);
                }
                Value::TuplePut(v, _, value) if *v == held && !names_it(value) => {}
                _ => {
                    let appends = self.operator(step, writes_text).is_some_and(|a| {
                        matches!(a[0].unspan(), Value::Var(w) if *w == held)
                            && !a[1..].iter().any(names_it)
                    });
                    if !appends && names_it(step) {
                        return false;
                    }
                }
            }
        }
        false
    }
}

fn writes_text(name: &str) -> bool {
    name.starts_with("OpAppend") || name.starts_with("OpFormat") || name == "OpClearText"
}
