// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapOwn` — a call that always hands back the closure it was given.
//!
//! `fn back(f: fn() -> integer) -> fn() -> integer { f }` makes no closure: `back(h)` is `h` again,
//! whoever holds it.  Every site that decides who releases a closure reads names, so the call is
//! run for what it does and its value is written as the name it was given.

use super::Parser;
use crate::closure_copy::gives;
use crate::data::{Type, Value, v_block, v_set};
use crate::fxhash::FxHashSet as HashSet;
use crate::same_read::pure;

impl Parser {
    /// Write the call `code` of function `d_nr` as the name whose closure it hands back; its type
    /// is then that name's.  `LOFT_NO_GIVEN_CLOSURE_NAME=1` leaves the call.
    pub(super) fn name_given_closure(
        &mut self,
        code: &mut Value,
        d_nr: u32,
        types: &[Type],
        tp: &mut Type,
    ) {
        if self.first_pass
            || !matches!(self.data.def(d_nr).returned().base(), Type::Function(..))
            || crate::env_once!(crate::keys::env_set("LOFT_NO_GIVEN_CLOSURE_NAME"))
        {
            return;
        }
        let of = gives(&self.data, d_nr, &mut HashSet::default());
        let Value::Call(_, args) = &*code else {
            return;
        };
        if of.own || of.params.is_empty() {
            return;
        }
        let mut names = Vec::new();
        for &p in &of.params {
            let (Some(name), Some(of_type)) = (
                args.get(p as usize).map(Value::unspan),
                types.get(p as usize),
            ) else {
                return;
            };
            if matches!(name, Value::FnRef(..) | Value::Int(_))
                || !(pure(&self.data, name) || captured(name))
            {
                return;
            }
            names.push((name.clone(), of_type.clone()));
        }
        let mut deps: Vec<u16> = names.iter().flat_map(|(_, t)| t.depend()).collect();
        deps.sort_unstable();
        deps.dedup();
        *tp = names[0].1.with_deps(&crate::data::Deps::frame(deps));
        if names.len() > 1 {
            return;
        }
        let name = names.swap_remove(0).0;
        // The call's own answer is a closure one of the names holds: this name for it releases
        // nothing.
        let held = format!("__given_{}", self.vars.count());
        let lent = self.vars.add_temp_var(&held, &tp.without_deps());
        self.vars.set_skip_free(lent);
        let call = std::mem::replace(code, Value::Null);
        *code = v_block(vec![v_set(lent, call), name], tp.clone(), GIVEN);
    }

    /// `f = back(h)`: a local bound to the closure of another local keeps the call.  Its type says
    /// that `f` borrows from `h`, and a closure over `f` is not one over `h`'s other name
    /// (`@FR-L-CapName` refuses `f = h` there).
    pub(super) fn bind_given_closure(&self, code: &mut Value) {
        if let Value::Set(_, value) = code.unspan_mut()
            && let Value::Block(b) = value.unspan_mut()
            && b.name == GIVEN
            && let [Value::Set(_, call), name] = &mut b.operators[..]
            && matches!(name.unspan(), Value::Var(h) if !self.vars.is_argument(*h))
        {
            let call = std::mem::replace(&mut **call, Value::Null);
            **value = call;
        }
    }
}

impl Parser {
    /// `f = if c { f } else { made(2) }` is `if c { } else { f = made(2); }`: an arm that answers
    /// `f` itself gives it nothing, and each other arm is an assignment of its own, which releases
    /// the closure `f` held (`@FR-L-CapOwn`).  Answers whether `code` was such an assignment; each
    /// of its binds is noted here.  `LOFT_NO_OWN_ARM_KEEP=1` leaves the choice as one value.
    pub(super) fn keep_in_own_arm(&mut self, code: &mut Value, var: u16) -> bool {
        if !self.keeps_in_own_arm(code, var) {
            return false;
        }
        let Value::Set(_, value) = code.unspan_mut() else {
            return false;
        };
        let value = std::mem::replace(&mut **value, Value::Null);
        *code = self.assign_by_arm(value, var);
        self.vars.make_independent(var, var);
        true
    }

    fn assign_by_arm(&mut self, value: Value, var: u16) -> Value {
        match value {
            Value::Span(s) => {
                let inner = self.assign_by_arm(s.1, var);
                Value::Span(Box::new((s.0, inner)))
            }
            Value::If(c, t, e) => {
                let (t, e) = (self.assign_by_arm(*t, var), self.assign_by_arm(*e, var));
                Value::If(c, Box::new(t), Box::new(e))
            }
            Value::Block(mut b) if yields_last(&b) => {
                if let Some(last) = b.operators.pop() {
                    b.operators.push(self.assign_by_arm(last, var));
                }
                b.result = Type::Void;
                Value::Block(b)
            }
            Value::Var(v) if v == var => Value::Null,
            Value::Return(_) => value,
            leaf => {
                let set = crate::data::v_set(var, leaf);
                self.note_assigned_closure(&set, var, true);
                set
            }
        }
    }
}

/// A block whose value is its last statement's, not one the compiler built around a closure.
fn yields_last(b: &crate::data::Block) -> bool {
    b.name != "fn_ref_with_closure" && b.name != crate::closure_copy::FIELD_READ
}

/// Does an arm of the choice `code` gives `var` answer `var` itself?
pub(super) fn has_own_arm(code: &Value, var: u16) -> bool {
    fn own(n: &Value, var: u16) -> bool {
        match n.unspan() {
            Value::Var(v) => *v == var,
            Value::If(_, t, e) => own(t, var) || own(e, var),
            Value::Block(b) if yields_last(b) => b.operators.last().is_some_and(|l| own(l, var)),
            _ => false,
        }
    }
    fn is_choice(n: &Value) -> bool {
        match n.unspan() {
            Value::If(..) => true,
            Value::Block(b) if yields_last(b) => b.operators.last().is_some_and(is_choice),
            _ => false,
        }
    }
    !crate::env_once!(crate::keys::env_set("LOFT_NO_OWN_ARM_KEEP"))
        && matches!(code.unspan(), Value::Set(v, value) if *v == var
            && is_choice(value) && own(value, var))
}

/// The block that runs such a call and yields the name.
const GIVEN: &str = "given closure";

/// Is `n` the read of a closure this lambda captured?
fn captured(n: &Value) -> bool {
    matches!(n, Value::Block(b) if b.name == crate::closure_copy::FIELD_READ)
}
