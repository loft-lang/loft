// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-H-RefHome` — an answer that a stored reference reaches into outlives the copy made of it.
//!
//! `o.b = lit(1)` copies the answer, and a reference in the copy names a record in the answer's
//! store.  That store may not end with the copy, nor with the block the copy stands in: a local of
//! the whole body takes the answer first (`a = lit(1); o.b = a`).  A part of an answer (`o.h =
//! lit(1).h`, `h = lit(1).h`) and an answer a block ends with are taken the same way.  Where the
//! value is a choice (`o.b = opt() ?? lit(2)`), each arm's buffer lasts as long as the body instead:
//! no one local can own what the arms answer.

use crate::data::{Data, Deps, Type, Value};
use crate::keys::COPY_FREE_SOURCE;
use crate::variables::Function;

/// What lasts as long as the body from here on.
pub struct Kept {
    /// The types of the locals made for it, in the order of their numbers.
    pub answers: Vec<Type>,
    /// The buffers that were there.
    pub lasting: Vec<u16>,
}

/// Lets a local of the body take each answer in `code` that reaches a copy, or a bind of a part,
/// and that one of the buffers `named` is offered to.  The nulls of everything in the answer stand at
/// the head of `code`.
pub fn keep_answers(
    data: &Data,
    function: &Function,
    code: &mut Value,
    named: &[u16],
    first: u16,
) -> Kept {
    let mut keeper = Keeper {
        data,
        function,
        named,
        copy: data.def_nr("OpCopyRecord"),
        field: data.def_nr("OpGetField"),
        first,
        taken: Vec::new(),
        lasting: Vec::new(),
    };
    keeper.visit(code);
    let nulls = (first..).zip(&keeper.taken);
    let nulls: Vec<Value> = nulls
        .map(|(v, _)| v)
        .chain(keeper.lasting.iter().copied())
        .map(|v| Value::Set(v, Box::new(Value::Null)))
        .collect();
    if let Value::Block(b) = code.unspan_mut() {
        b.operators.splice(0..0, nulls);
    }
    Kept {
        answers: keeper.taken,
        lasting: keeper.lasting,
    }
}

struct Keeper<'a> {
    data: &'a Data,
    function: &'a Function,
    named: &'a [u16],
    copy: u32,
    field: u32,
    first: u16,
    taken: Vec<Type>,
    /// The buffers of the arms of a copied choice.
    lasting: Vec<u16>,
}

/// What became of the value a statement begins with.
enum Taken {
    No,
    /// The local reads in its place, and this bind goes in front of the statement.
    Ahead(Value),
    /// The bind stands in the block that ends with the value.
    Inside,
}

impl Keeper<'_> {
    fn visit(&mut self, n: &mut Value) {
        n.for_each_child_mut(&mut |c| self.visit(c));
        let taken = match n.unspan_mut() {
            Value::Call(op, args) if *op == self.copy => {
                let [source, _, tp] = args.as_mut_slice() else {
                    return;
                };
                let Value::Int(tp) = tp.unspan_mut() else {
                    return;
                };
                let releases = *tp & i32::from(COPY_FREE_SOURCE) != 0;
                let taken = self.take(source, releases, true);
                if !matches!(taken, Taken::No) {
                    *tp &= !i32::from(COPY_FREE_SOURCE);
                }
                taken
            }
            Value::Set(_, value) => self.take(value, false, false),
            _ => Taken::No,
        };
        if let Taken::Ahead(bind) = taken {
            let statement = std::mem::replace(n, Value::Null);
            *n = Value::Insert(vec![bind, statement]);
        }
    }

    /// Takes the answer `n` begins with.  `releases` says that the copy would release it, and
    /// `copied` that `n` is copied: a bind takes a whole answer over by itself.
    fn take(&mut self, n: &mut Value, releases: bool, copied: bool) -> Taken {
        match n.unspan_mut() {
            Value::Call(op, args) if *op == self.field => match args.first_mut() {
                Some(of) => self.take(of, false, true),
                None => Taken::No,
            },
            Value::Block(b) => self.take_last(&mut b.operators, releases, copied),
            Value::Insert(ops) => self.take_last(ops, releases, copied),
            Value::If(_, yes, no) if copied => {
                self.keep_arm(yes);
                self.keep_arm(no);
                Taken::No
            }
            Value::Call(callee, args) => {
                let offered = args
                    .iter()
                    .any(|a| matches!(a.unspan(), Value::Var(v) if self.named.contains(v)));
                let Type::Reference(record, _) = self.data.def(*callee).returned().base() else {
                    return Taken::No;
                };
                let record = *record;
                if copied {
                    self.keep_arguments(*callee, args);
                }
                if !copied
                    || !offered
                    || (!releases && self.data.def(*callee).name().starts_with("Op"))
                    || self.data.owns_droppable(record)
                {
                    return Taken::No;
                }
                let answer = self.first + self.taken.len() as u16;
                self.taken.push(Type::Reference(record, Deps::none()));
                let call = std::mem::replace(n, Value::Var(answer));
                Taken::Ahead(Value::Set(answer, Box::new(call)))
            }
            _ => Taken::No,
        }
    }

    /// An answer handed to a callee that may answer it (`o.b = id(lit(1))`) is what gets copied:
    /// a local takes it over where it stands.
    fn keep_arguments(&mut self, callee: u32, args: &mut [Value]) {
        if self.data.def(callee).name().starts_with("Op") {
            return;
        }
        for at in self.data.def(callee).returned().depend() {
            if let Some(a) = args.get_mut(usize::from(at)) {
                self.keep_here(a);
            }
        }
    }

    fn take_last(&mut self, ops: &mut Vec<Value>, releases: bool, copied: bool) -> Taken {
        let Some(last) = ops.last_mut() else {
            return Taken::No;
        };
        let taken = self.take(last, releases, copied);
        if let Taken::Ahead(bind) = taken {
            ops.insert(ops.len() - 1, bind);
            return Taken::Inside;
        }
        taken
    }

    /// Lets what an arm of a copied choice answers last as long as the body: the buffer it has
    /// for that, or a local that takes a call's answer over.
    fn keep_arm(&mut self, arm: &mut Value) {
        match arm.unspan_mut() {
            Value::Block(b) => {
                if let Some(last) = b.operators.last_mut() {
                    self.keep_arm(last);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    self.keep_arm(last);
                }
            }
            Value::If(_, yes, no) => {
                self.keep_arm(yes);
                self.keep_arm(no);
            }
            Value::Var(v) => {
                let Type::Reference(record, _) = self.function.tp(*v).base() else {
                    return;
                };
                if self.named.contains(v)
                    && self.function.label(*v).starts_with("__ref")
                    && !self.function.is_argument(*v)
                    && !self.data.owns_droppable(*record)
                    && !self.lasting.contains(v)
                {
                    self.lasting.push(*v);
                }
            }
            Value::Call(..) => self.keep_here(arm),
            _ => {}
        }
    }

    /// A local takes the answer `n` over where it stands.
    fn keep_here(&mut self, n: &mut Value) {
        if let Taken::Ahead(bind) = self.take(n, false, true) {
            let value = std::mem::replace(n, Value::Null);
            *n = Value::Insert(vec![bind, value]);
        }
    }
}
