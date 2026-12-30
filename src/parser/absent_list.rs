// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! A list that may be absent and is written in place: the home a local or a tuple's member that
//! holds `null` gets before an append (`@FR-Col-Insert-Absent`), and which store a tuple's
//! member names once a list is assigned to it (`@FR-O-Owner`).

use super::expressions::{NestedTupleLhs, build_nested_tuple_assign, extract_nested_tuple_lhs};
use super::{Parser, Type, Value};
use crate::data::{Deps, v_if};

impl Parser {
    /// `@FR-Col-Insert-Absent` — what has to run before `to += …` where `to` is a list that may be
    /// absent and has no store: it is given one, whose slot says absent, and the append then
    /// builds the list there as it does in a record's field.  An append of nothing leaves it
    /// absent.  `appended` is the statement's own code.
    ///
    /// `None` for every other target: a field has a slot already, a link and a parameter use the
    /// one they name, and a literal appended to a local brings its own (`absent_append_mint`).
    pub(crate) fn absent_list_home(
        &mut self,
        to: &Value,
        f_type: &Type,
        appended: &Value,
    ) -> Option<Value> {
        if self.first_pass {
            return None;
        }
        let (Type::Vector(elm, _), true) = f_type.peel_optional() else {
            return None;
        };
        let elm = (**elm).clone();
        #[allow(clippy::cast_possible_wrap)]
        let absent = crate::keys::DbRef::ABSENT_REC as i32;
        if let Value::Var(v) = to.unspan() {
            let v = *v;
            if self.vars.is_argument(v) || !self.appends_a_whole_list(appended, v) {
                return None;
            }
            // @FR-O-Proxy asks alloc  — does the local name a store yet; authorises no free
            let fresh = self.vars.tp(v).depend().is_empty();
            let ops = self.vector_db_init(&elm, v, absent, true);
            // A local that names no store may hold one a call handed it, which it releases: it
            // keeps doing so, and releases this one the same way (loft#1486).
            if fresh && let Some(&home) = self.vars.tp(v).depend().last() {
                self.vars.set_skip_free(home);
            }
            return ops.into_iter().next();
        }
        let lhs = extract_nested_tuple_lhs(to)?;
        if self.vars.is_argument(lhs.root) {
            return None;
        }
        let wrapper = self.data.vector_def(&mut self.lexer, &elm);
        let home = self
            .vars
            .work_vec_db(&Type::Reference(wrapper, Deps::none()), &mut self.lexer);
        self.vars.mark_inline_ref(home);
        let known = i32::from(self.vector_wrapper_known_type(wrapper));
        let slot = self.get_field(wrapper, 0, Value::Var(home));
        let ops = vec![
            self.cl("OpDatabase", &[Value::Var(home), Value::Int(known)]),
            self.set_field(wrapper, 0, 0, Value::Var(home), Value::Int(absent)),
            build_nested_tuple_assign(to, &lhs, slot),
        ];
        let mut deps = self.member_deps(&lhs);
        deps.push(home);
        self.set_member_deps(&lhs, &deps);
        let test = self.cl("OpRefIsNull", std::slice::from_ref(to));
        Some(v_if(test, Value::Insert(ops), Value::Null))
    }

    /// Does the statement `code` append a list held elsewhere to the local `v` (`v += w`)?
    fn appends_a_whole_list(&self, code: &Value, v: u16) -> bool {
        match code.unspan() {
            Value::Call(d, args) => {
                self.data.def(*d).name() == "OpAppendVector"
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(at)) if *at == v)
            }
            Value::Insert(ops) => ops
                .last()
                .is_some_and(|last| self.appends_a_whole_list(last, v)),
            _ => false,
        }
    }

    /// `@FR-O-Owner` — a list assigned to a tuple's member lives in a buffer of this function,
    /// which releases it.  A member bound to `null` names no store, so its tuple released the list
    /// a second time: from here on the member names the buffer (`rhs`, of the type `rhs_tp`).
    pub(super) fn member_names_its_list(
        &mut self,
        lhs: &NestedTupleLhs,
        rhs: &Value,
        rhs_tp: &Type,
    ) {
        if self.first_pass || !matches!(rhs_tp.base(), Type::Vector(..)) {
            return;
        }
        let from = match rhs.unspan() {
            Value::Block(held) if matches!(held.result.base(), Type::Vector(..)) => {
                held.result.depend()
            }
            _ => rhs_tp.depend(),
        };
        if !from.is_empty() && self.member_deps(lhs).is_empty() {
            self.set_member_deps(lhs, &from);
        }
    }

    /// The stores the member `lhs` names is said to live in.
    fn member_deps(&self, lhs: &NestedTupleLhs) -> Vec<u16> {
        let mut at = self.vars.tp(lhs.root);
        for i in lhs.chain.iter().map(|(_, i)| *i).chain([lhs.leaf_idx]) {
            match at.base() {
                Type::Tuple(members) if usize::from(i) < members.len() => {
                    at = &members[usize::from(i)];
                }
                _ => return Vec::new(),
            }
        }
        at.depend()
    }

    /// Writes `deps` as the stores of the member `lhs` names, in the type of the tuple and of
    /// every copy of an inner one the statement goes through.
    pub(super) fn set_member_deps(&mut self, lhs: &NestedTupleLhs, deps: &[u16]) {
        fn at_path(tp: &Type, path: &[u16], deps: &[u16]) -> Type {
            let Some((i, rest)) = path.split_first() else {
                return tp.with_deps(&Deps::frame(deps.to_vec()));
            };
            let Type::Tuple(members) = tp.base() else {
                return tp.clone();
            };
            let mut members = members.clone();
            if let Some(m) = members.get_mut(usize::from(*i)) {
                *m = at_path(m, rest, deps);
            }
            let out = Type::Tuple(members);
            if matches!(tp, Type::Optional(_)) {
                Type::optional(out)
            } else {
                out
            }
        }
        let mut path: Vec<u16> = lhs.chain.iter().map(|(_, i)| *i).collect();
        path.push(lhs.leaf_idx);
        let holders: Vec<u16> = std::iter::once(lhs.root)
            .chain(lhs.chain.iter().map(|(w, _)| *w))
            .collect();
        for (depth, v) in holders.into_iter().enumerate() {
            let tp = at_path(self.vars.tp(v), &path[depth..], deps);
            self.vars.set_type(v, tp);
        }
    }
}
