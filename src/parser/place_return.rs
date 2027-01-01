// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! Returning a place (`-> &T`): which parameter the returned place is rooted at, the checks on every
//! exit, and the slot and out-of-line forms of the returned expression.

use super::{Level, Parser, Type, Value};
use crate::data::Deps;

#[derive(Clone, Copy)]
enum PlaceRoot {
    Param(u16),
    Local(u16),
    NotAPlace,
}

impl Parser {
    /// `@FR-B-RefType-Return` — rewrite a `-> &(A, B)` return expression whose type is `Tuple(_)`
    /// back to its stored `__tuple<A, B>` `DbRef` place (`stored_tuple_dest`), refusing non-place
    /// tuple literals.
    /// `@FR-L-Null-Which` — a return is not a slot, so a tagged `S?` (an inline record or
    /// struct-enum slot) leaving through one is read through its tag there: absent is the
    /// pointer's null, as a local's bind reads it.  Left in the slot's spelling, a dense
    /// return took the payload unconditionally — an empty slot came back as a record of
    /// zeroes, and `(N-Store)`, which asks only the pointer spelling, said nothing.  A
    /// `-> &τ?` place return hands back the slot itself (binding.md `(B-RefType-Return)`),
    /// spelled `Optional` or, for an inline record, the slot's own `__nullable<S>`.
    pub(crate) fn return_leaves_its_slot(&self, result: &Type) -> bool {
        self.context != u32::MAX
            && !(self.data.def(self.context).returned_ref
                && (matches!(result, Type::Optional(_)) || self.data.is_nullable_wrapper(result)))
    }

    pub(crate) fn prepare_place_return_expr(
        &mut self,
        expr: &mut Value,
        t: &Type,
        expected: &Type,
    ) -> Option<Type> {
        if let Type::Reference(d, _) = expected.base()
            && self.data.def(*d).name().starts_with("__tuple<")
            && matches!(t.base(), Type::Tuple(_))
        {
            let mut ok = true;
            Self::unbox_tuple_place_leaves(expr, expected.base(), &self.data, &mut ok);
            if !ok && !self.first_pass {
                self.refuse_tuple_value_link();
            }
            let out = if matches!(t, Type::Optional(_)) {
                Type::optional(expected.base().clone())
            } else {
                expected.clone()
            };
            return Some(out);
        }
        // @FR-B-RefType-Return — Phase C: scalar (`-> &integer`, …) and text (`-> &text`)
        // place-returning functions lower every place leaf to its raw `DbRef` / link pointer.
        if matches!(expected.base(), Type::RefVar(_)) {
            self.lower_refvar_return_leaves(expr, expected.base());
            return Some(expected.clone());
        }
        None
    }

    fn lower_refvar_return_leaves(&mut self, expr: &mut Value, expected: &Type) {
        match expr {
            Value::Span(b) => self.lower_refvar_return_leaves(&mut b.1, expected),
            Value::If(_, t, e) => {
                self.lower_refvar_return_leaves(t, expected);
                self.lower_refvar_return_leaves(e, expected);
            }
            Value::Block(bl) if bl.name == "place_ref_call" => {
                let n = bl.operators.len();
                if n >= 2
                    && let Value::Set(tmp, _) = &bl.operators[n - 2]
                {
                    let t_nr = *tmp;
                    bl.operators[n - 1] = self.cl("OpVarRef", &[Value::Var(t_nr)]);
                    bl.result = self.vars.tp(t_nr).clone();
                    bl.name = "place_ref_ret";
                }
            }
            Value::Block(bl) if bl.name == "ncr" => self.lower_asserted_return(bl, expected),
            Value::Block(bl) => {
                let mut lowered_tail = false;
                if let Some(last) = bl
                    .operators
                    .iter_mut()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                    && !matches!(last.unspan(), Value::Return(_))
                {
                    self.lower_refvar_return_leaves(last, expected);
                    lowered_tail = true;
                }
                if lowered_tail && !matches!(bl.result.base(), Type::Void | Type::Never) {
                    bl.result = expected.clone();
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops
                    .iter_mut()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                {
                    self.lower_refvar_return_leaves(last, expected);
                }
            }
            Value::Null => {
                *expr = self.cl("OpNullRefSentinel", &[]);
            }
            Value::Var(v) if matches!(self.vars.tp(*v).base(), Type::RefVar(_)) => {
                let v_nr = *v;
                *expr = self.cl("OpVarRef", &[Value::Var(v_nr)]);
            }
            leaf => {
                if Self::is_amp_receiver(leaf, &self.data)
                    && let Some(place) = self.scalar_place_ref(leaf)
                {
                    *leaf = place;
                }
            }
        }
    }

    /// `@FR-B-RefType-Return`, `@FR-N-Present` — `h.l[i]!` answered as a place: the value is read
    /// and tested first, as in any other position, and then the place it was read from is the
    /// answer.  Answering the tested value handed its number back as an address.
    ///
    /// The place is found twice, so an index or key that may answer otherwise the second time
    /// (a call) is read once, into a name of its own.
    fn lower_asserted_return(&mut self, bl: &mut crate::data::Block, expected: &Type) {
        let Some(at) = bl
            .operators
            .iter()
            .position(|o| matches!(o.unspan(), Value::Set(..)))
        else {
            // A link asserted present (`r!`) is tested and answered as itself.
            if let Some(last) = bl.operators.last_mut() {
                self.lower_refvar_return_leaves(last, expected);
                bl.result = expected.clone();
            }
            return;
        };
        let Value::Set(tmp, read) = bl.operators[at].unspan() else {
            return;
        };
        let tmp = *tmp;
        if !matches!(bl.operators.last().map(Value::unspan), Some(Value::Var(v)) if *v == tmp) {
            return;
        }
        let mut read = (**read).clone();
        let mut held = Vec::new();
        let place = if let Some((setup, _, tail)) = Self::peel_place_ref_call(&read)
            && let Some(Value::Set(link, _)) = setup.last().map(Value::unspan)
        {
            let link = *link;
            held = setup;
            read = tail;
            self.cl("OpVarRef", &[Value::Var(link)])
        } else {
            if !Self::is_amp_receiver(&read, &self.data) {
                return;
            }
            self.hold_picks(&mut read, &mut held);
            let mut place = read.clone();
            self.lower_refvar_return_leaves(&mut place, expected);
            place
        };
        held.push(crate::data::v_set(tmp, read));
        if let Some(last) = bl.operators.last_mut() {
            *last = place;
        }
        bl.operators.splice(at..=at, held);
        bl.result = expected.clone();
    }

    /// Hold each argument of the steps of `place` that a second reading could answer otherwise in
    /// a name set in `held`; the receiver chain itself stays in place.
    fn hold_picks(&mut self, place: &mut Value, held: &mut Vec<Value>) {
        let Value::Call(_, args) = place.unspan_mut() else {
            return;
        };
        if let Some((base, picks)) = args.split_first_mut() {
            // A record asserted present on the way (`h.r[i]!.o!`) is held as it is.
            if let Value::Block(bl) = base.unspan_mut()
                && bl.name == "ncr"
                && let Some(tail) = bl.operators.pop()
            {
                held.append(&mut bl.operators);
                *base = tail;
            }
            self.hold_picks(base, held);
            for pick in picks {
                if !self.address_repeatable(pick) {
                    let tp = self.value_type(pick);
                    let t = self.create_unique("__place_ix", &tp);
                    held.push(crate::data::v_set(
                        t,
                        std::mem::replace(pick, Value::Var(t)),
                    ));
                }
            }
        }
    }

    fn unbox_tuple_place_leaves(
        expr: &mut Value,
        expected: &Type,
        data: &crate::data::Data,
        ok: &mut bool,
    ) {
        if let Some(place) = Self::stored_tuple_dest(expr)
            && place.is_place_read(data)
        {
            *expr = place;
            return;
        }
        match expr {
            Value::Span(b) => Self::unbox_tuple_place_leaves(&mut b.1, expected, data, ok),
            Value::If(_, t, e) => {
                Self::unbox_tuple_place_leaves(t, expected, data, ok);
                Self::unbox_tuple_place_leaves(e, expected, data, ok);
            }
            Value::Block(bl) => {
                let mut lowered_tail = false;
                if let Some(last) = bl
                    .operators
                    .iter_mut()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                    && !matches!(last.unspan(), Value::Return(_))
                {
                    Self::unbox_tuple_place_leaves(last, expected, data, ok);
                    lowered_tail = true;
                }
                if lowered_tail && !matches!(bl.result.base(), Type::Void | Type::Never) {
                    bl.result = expected.clone();
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops
                    .iter_mut()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                {
                    Self::unbox_tuple_place_leaves(last, expected, data, ok);
                }
            }
            Value::Null => {}
            // A variable is left to the root check, which names why it is no place a caller
            // can hold — a local's frame is freed, a by-value parameter is a copy — where the
            // tuple refusal would call it a literal (@PLN236 P2-G3).
            Value::Var(_) => {}
            _ => *ok = false,
        }
    }

    /// `@FR-B-RefType-Return` — validate all exit expressions of a `-> &T` function body, enforce
    /// the single-parameter place invariant (`|D| = 1`) and `@FR-Const-Value`, mark local view
    /// aliases with `set_amp_link`, strip outer `OpRefFromChildRec` when returning out-of-line
    /// fields, and publish `Deps::attrs(vec![param_idx])` on `def.returned`.
    #[expect(
        clippy::too_many_lines,
        reason = "validates all exits, single-parameter rule, and OOL stripping together"
    )]
    pub(crate) fn finalize_place_return_body(
        &mut self,
        l: &mut [Value],
        tail_tp: &Type,
        tail_pos: &crate::lexer::Position,
    ) {
        let mut env: Vec<(u16, Value)> = Vec::new();
        for op in l.iter() {
            if let Value::Set(v, rhs) = op.unspan() {
                env.push((*v, (**rhs).clone()));
            }
        }
        let mut param_roots: Vec<u16> = Vec::new();
        let mut has_ool_leaf = false;
        let mut has_non_ool_leaf = false;
        let mut had_error = false;
        let mut has_any_exit = false;

        // Walk explicit `return` statements inside `l`.
        let mut explicit_returns: Vec<(Value, Option<crate::lexer::Position>)> = Vec::new();
        for op in l.iter() {
            let default_pos = op.span_pos().copied();
            op.walk(&mut |n| {
                if let Value::Return(inner) = n {
                    let pos = inner.span_pos().copied().or(default_pos);
                    explicit_returns.push(((**inner).clone(), pos));
                }
            });
        }
        for (ret_val, pos) in &explicit_returns {
            has_any_exit = true;
            let at = pos.unwrap_or(*tail_pos);
            self.check_place_return_value(
                ret_val,
                &env,
                &at,
                0,
                &mut param_roots,
                &mut has_ool_leaf,
                &mut has_non_ool_leaf,
                &mut had_error,
            );
        }

        // Walk implicit tail if present and not already a `Value::Return`.
        if !matches!(tail_tp.base(), Type::Void | Type::Never)
            && let Some(last) = l
                .iter()
                .rev()
                .find(|o| !matches!(o.unspan(), Value::Line(_)))
            && !matches!(last.unspan(), Value::Return(_))
        {
            has_any_exit = true;
            let at = last.span_pos().copied().unwrap_or(*tail_pos);
            self.check_place_return_value(
                last,
                &env,
                &at,
                0,
                &mut param_roots,
                &mut has_ool_leaf,
                &mut has_non_ool_leaf,
                &mut had_error,
            );
        }

        let fn_name = self.data.def(self.context).original_name();
        let ret_disp = self
            .data
            .display_type_name(self.data.def(self.context).returned());

        if !self.first_pass && !had_error {
            if param_roots.len() > 1 {
                let names: Vec<String> = param_roots
                    .iter()
                    .filter_map(|&idx| {
                        self.data
                            .def(self.context)
                            .attributes()
                            .get(idx as usize)
                            .map(|a| format!("'{}'", a.name))
                    })
                    .collect();
                self.lexer.pos_diagnostic(
                    Level::Error,
                    tail_pos,
                    &format!(
                        "'{fn_name}' returns a place from more than one parameter ({}) — a \
                         `-> &{ret_disp}` function must borrow from a single parameter so callers \
                         can track its container",
                        names.join(", ")
                    ),
                );
                had_error = true;
            } else if param_roots.is_empty() && has_any_exit {
                // Only `null` returned across all exits: allowed iff there is exactly one
                // place-capable parameter to tie the nullable signature to; refused when zero.
                let cand: Vec<u16> = self
                    .data
                    .def(self.context)
                    .attributes()
                    .iter()
                    .enumerate()
                    .filter(|(_, a)| {
                        !a.hidden
                            && !a.label().starts_with("__")
                            && Self::param_can_root_place(&a.typedef)
                    })
                    .map(|(i, _)| i as u16)
                    .collect();
                if cand.len() == 1 {
                    param_roots.push(cand[0]);
                } else {
                    self.lexer.pos_diagnostic(
                        Level::Error,
                        tail_pos,
                        &format!(
                            "'{fn_name}' is declared `-> &{ret_disp}` and must borrow a place from \
                             one parameter"
                        ),
                    );
                    had_error = true;
                }
            }
        }

        if let Some(&p_attr) = param_roots.first()
            && !had_error
        {
            self.data.definitions[self.context as usize].returned_ref_param = p_attr;
            let cur_ret = self.data.def(self.context).returned().clone();
            let updated_ret = cur_ret.rewrap_deps(&Deps::attrs(vec![p_attr]));
            self.data.definitions[self.context as usize].returned = updated_ret;
        }

        // A tagged slot place return (`-> &S?` of a struct off every size cycle) hands back the
        // tagged record as it is.
        let tagged_slot_return = self.data.def(self.context).returned_ref
            && self
                .data
                .is_nullable_wrapper(self.data.def(self.context).returned());
        if self.data.is_slot_place_return(self.context) && !had_error {
            let expected = self.data.def(self.context).returned().clone();
            for op in l.iter_mut() {
                self.lower_slot_in_returns(op, &expected);
            }
            if !matches!(tail_tp.base(), Type::Void | Type::Never)
                && let Some(last) = l
                    .iter_mut()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                && !matches!(last.unspan(), Value::Return(_))
            {
                self.lower_slot_return_leaf(last, &expected);
            }
        } else if has_ool_leaf && !has_non_ool_leaf && !had_error && !tagged_slot_return {
            self.data.definitions[self.context as usize].returned_ref_ool = true;
            let null_sentinel = self.cl("OpNullRefSentinel", &[]);
            for op in l.iter_mut() {
                Self::strip_ool_in_returns(op, &self.data, &null_sentinel);
            }
            if !matches!(tail_tp.base(), Type::Void | Type::Never)
                && let Some(last) = l
                    .iter_mut()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                && !matches!(last.unspan(), Value::Return(_))
            {
                Self::strip_ool_leaf(last, &self.data, &null_sentinel);
            }
        }
    }

    /// The local a place-return message names for root `v`: its own name, or for a local the
    /// compiler made (`v = w.items` copies into `__vdb_1`) the program's local that borrows it.
    fn place_root_shown(&self, v: u16) -> String {
        if self.vars.is_compiler_generated(v) {
            for u in 0..self.vars.next_var() {
                if u != v
                    && !self.vars.is_compiler_generated(u)
                    && !self.vars.is_argument(u)
                    && self.vars.tp(u).depend().contains(&v)
                {
                    return self.vars.written_name(u).to_string();
                }
            }
        }
        self.vars.written_name(v).to_string()
    }

    fn param_can_root_place(tp: &Type) -> bool {
        if matches!(tp.base(), Type::RefVar(_)) {
            return true;
        }
        matches!(
            tp.base(),
            Type::Reference(_, _)
                | Type::Enum(_, true, _)
                | Type::Vector(_, _)
                | Type::Sorted(_, _, _)
                | Type::Hash(_, _, _)
                | Type::Index(_, _, _)
                | Type::Radix(_, _, _)
                | Type::Trie(_, _, _)
        )
    }

    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "accumulates and diagnoses place-return leaf shapes in one walk"
    )]
    fn check_place_return_value(
        &mut self,
        val: &Value,
        env: &[(u16, Value)],
        at: &crate::lexer::Position,
        depth: u8,
        param_roots: &mut Vec<u16>,
        has_ool_leaf: &mut bool,
        has_non_ool_leaf: &mut bool,
        had_error: &mut bool,
    ) {
        if depth > 16 {
            return;
        }
        match val.unspan() {
            Value::Null => {}
            Value::Call(d, args)
                if args.is_empty()
                    && (self.data.def(*d).name() == "OpNullRefSentinel"
                        || self.data.def(*d).name().starts_with("OpConv")
                            && self.data.def(*d).name().ends_with("FromNull")) => {}
            Value::If(_, t, e) => {
                self.check_place_return_value(
                    t,
                    env,
                    at,
                    depth + 1,
                    param_roots,
                    has_ool_leaf,
                    has_non_ool_leaf,
                    had_error,
                );
                self.check_place_return_value(
                    e,
                    env,
                    at,
                    depth + 1,
                    param_roots,
                    has_ool_leaf,
                    has_non_ool_leaf,
                    had_error,
                );
            }
            Value::Block(bl)
                if !matches!(
                    bl.name,
                    "Object" | "Vector" | "EnumUnitLit" | "Formatted string"
                ) =>
            {
                let mut inner_env = env.to_vec();
                for op in &bl.operators {
                    if let Value::Set(v, rhs) = op.unspan() {
                        inner_env.push((*v, (**rhs).clone()));
                    }
                }
                if let Some(inner) = Value::place_ref_call_inner(val) {
                    self.check_place_return_value(
                        inner,
                        &inner_env,
                        at,
                        depth + 1,
                        param_roots,
                        has_ool_leaf,
                        has_non_ool_leaf,
                        had_error,
                    );
                } else if let Some(tail) = bl
                    .operators
                    .iter()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                {
                    self.check_place_return_value(
                        tail,
                        &inner_env,
                        at,
                        depth + 1,
                        param_roots,
                        has_ool_leaf,
                        has_non_ool_leaf,
                        had_error,
                    );
                }
            }
            Value::Insert(ops) => {
                let mut inner_env = env.to_vec();
                for op in ops {
                    if let Value::Set(v, rhs) = op.unspan() {
                        inner_env.push((*v, (**rhs).clone()));
                    }
                }
                if let Some(tail) = ops
                    .iter()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                {
                    self.check_place_return_value(
                        tail,
                        &inner_env,
                        at,
                        depth + 1,
                        param_roots,
                        has_ool_leaf,
                        has_non_ool_leaf,
                        had_error,
                    );
                }
            }
            Value::Var(v) if !self.vars.is_argument(*v) => {
                // `@FR-B-Ref-Source` — a loop variable or a capture returned whole as a place.
                if self.refuse_binder_link(*v, &crate::parser::binder_assign::LinkOf::Return, at) {
                    *had_error = true;
                    return;
                }
                // @FR-O-Proxy asks oracle — distinguishes an owned local from a view alias for the place-return check.
                let user_owned_local = !self.vars.is_compiler_generated(*v)
                    && !matches!(self.vars.tp(*v).base(), Type::RefVar(_))
                    && self.vars.tp(*v).depend().is_empty()
                    && !env.iter().rev().any(|(x, rhs)| {
                        x == v
                            && matches!(
                                rhs.unspan(),
                                Value::Call(d, _)
                                    if (*d as usize) < self.data.definitions.len()
                                        && self.data.def(*d).returned_ref
                            )
                    });
                let bound_rhs = (!user_owned_local)
                    .then(|| {
                        env.iter()
                            .rev()
                            .find(|(x, rhs)| x == v && !matches!(rhs.unspan(), Value::Null))
                    })
                    .flatten();
                if let Some((_, rhs)) = bound_rhs {
                    // Local view/link returned: mark it `set_amp_link` so reshape refusals guard
                    // it, and trace its bound RHS to verify it aliases a parameter place.
                    self.vars.set_amp_link(*v);
                    if self.first_pass {
                        self.slot_links
                            .note(self.context, *v, self.vars.name(*v))
                            .passed = true;
                    }
                    self.check_place_return_value(
                        rhs,
                        env,
                        at,
                        depth + 1,
                        param_roots,
                        has_ool_leaf,
                        has_non_ool_leaf,
                        had_error,
                    );
                } else if !self.first_pass {
                    let fn_name = self.data.def(self.context).original_name();
                    let vname = self.place_root_shown(*v);
                    self.lexer.pos_diagnostic(
                        Level::Error,
                        at,
                        &format!(
                            "'{fn_name}' cannot return a place rooted in local '{vname}' — its \
                             frame is freed when '{fn_name}' returns"
                        ),
                    );
                    *had_error = true;
                }
            }
            leaf => {
                // `@FR-B-Ref-Source` — a binder returned whole as a place.  A parameter no
                // place can root (a scalar, a text) is told below, as a copy in the frame.
                if let Value::Var(p) = leaf.unspan()
                    && Self::param_can_root_place(self.vars.tp(*p))
                    && self.refuse_binder_link(
                        *p,
                        &crate::parser::binder_assign::LinkOf::Return,
                        at,
                    )
                {
                    *had_error = true;
                    return;
                }
                // @PLN236 value-or-place census: a place return of a whole binder.
                if !self.first_pass
                    && crate::vp_census::on()
                    && let Value::Var(p) = leaf.unspan()
                    && let Some(binder) = self.vp_binder(*p)
                    && binder != "linkparam"
                {
                    self.vp_report_at(&format!("link-of:{binder}"), *p, at, "return");
                }
                if let Some((what, why)) = self.missing_place_exit(leaf, env) {
                    let fn_name = self.data.def(self.context).original_name();
                    let ret = self.fn_value_return(self.context);
                    let tau = self.data.display_type_name(ret.base());
                    self.lexer.pos_diagnostic(
                        Level::Error,
                        at,
                        &format!(
                            "'{fn_name}' returns {what} as a writable `&{tau}?` — the `?` of a \
                             writable place return is what the place holds{}",
                            why.replace('τ', &tau)
                        ),
                    );
                    *had_error = true;
                }
                if self.out_of_line_place(leaf).is_some() {
                    *has_ool_leaf = true;
                } else {
                    *has_non_ool_leaf = true;
                }
                match self.resolve_place_leaf_root(leaf, env, 0) {
                    PlaceRoot::Param(p_var) => {
                        let attr_idx = self
                            .vars
                            .arguments()
                            .iter()
                            .position(|&x| x == p_var)
                            .unwrap_or(p_var as usize);
                        let p_name = self.vars.written_name(p_var).to_string();
                        let attr_tp = self
                            .data
                            .def(self.context)
                            .attributes()
                            .get(attr_idx)
                            .map_or_else(|| self.vars.tp(p_var).clone(), |a| a.typedef.clone());
                        let is_const_param = self
                            .data
                            .def(self.context)
                            .attributes()
                            .get(attr_idx)
                            .is_some_and(|a| a.value_const)
                            || self.vars.is_value_const(p_var);
                        let is_val_struct = matches!(attr_tp.base(), Type::Reference(d, _)
                            if self.data.is_value_struct(*d));
                        if (!Self::param_can_root_place(&attr_tp) || is_val_struct)
                            && !self.first_pass
                        {
                            let fn_name = self.data.def(self.context).original_name();
                            self.lexer.pos_diagnostic(
                                Level::Error,
                                at,
                                &format!(
                                    "'{fn_name}' cannot return a place from by-value parameter \
                                     '{p_name}' — it is a copy in '{fn_name}'s frame; declare \
                                     `{p_name}: &…` or return by value"
                                ),
                            );
                            *had_error = true;
                        } else if is_const_param
                            && !self.data.def(self.context).returned_const
                            && !self.first_pass
                        {
                            let fn_name = self.data.def(self.context).original_name();
                            let ret_disp = self
                                .data
                                .display_type_name(self.data.def(self.context).returned());
                            self.lexer.pos_diagnostic(
                                Level::Error,
                                at,
                                &format!(
                                    "'{fn_name}' returns a writable `&{ret_disp}` place from \
                                     `const` parameter '{p_name}' — declare `-> const &{ret_disp}`, \
                                     remove `const` on '{p_name}', or return by value"
                                ),
                            );
                            *had_error = true;
                        } else if !param_roots.contains(&(attr_idx as u16)) {
                            param_roots.push(attr_idx as u16);
                        }
                    }
                    PlaceRoot::Local(v) => {
                        if !self.first_pass {
                            let fn_name = self.data.def(self.context).original_name();
                            let vname = self.place_root_shown(v);
                            let is_cap = v == self.closure_param
                                || self.vars.label(v) == "__closure"
                                || self.captured_names.iter().any(|(n, _)| n == &vname);
                            if is_cap {
                                self.lexer.pos_diagnostic(
                                    Level::Error,
                                    at,
                                    &format!(
                                        "'{fn_name}' cannot return a place rooted in a captured \
                                         closure variable — pass the container as a parameter \
                                         instead"
                                    ),
                                );
                            } else {
                                self.lexer.pos_diagnostic(
                                    Level::Error,
                                    at,
                                    &format!(
                                        "'{fn_name}' cannot return a place rooted in local \
                                         '{vname}' — its frame is freed when '{fn_name}' returns"
                                    ),
                                );
                            }
                            *had_error = true;
                        }
                    }
                    PlaceRoot::NotAPlace => {
                        if !self.first_pass {
                            let fn_name = self.data.def(self.context).original_name();
                            let ret_disp = self
                                .data
                                .display_type_name(self.data.def(self.context).returned());
                            self.lexer.pos_diagnostic(
                                Level::Error,
                                at,
                                &format!(
                                    "'{fn_name}' is declared `-> &{ret_disp}`, which must return \
                                     an addressable place in one parameter, not a temporary or \
                                     computed value"
                                ),
                            );
                            *had_error = true;
                        }
                    }
                }
            }
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "traces place roots across vars, calls, fn-refs, and blocks"
    )]
    fn resolve_place_leaf_root(
        &mut self,
        leaf: &Value,
        env: &[(u16, Value)],
        depth: u8,
    ) -> PlaceRoot {
        if depth > 16 {
            return PlaceRoot::NotAPlace;
        }
        match leaf.unspan() {
            Value::Var(v) => {
                // @FR-O-Proxy asks oracle — distinguishes an owned local from a view alias for the place-return check.
                let user_owned_local = !self.vars.is_argument(*v)
                    && !self.vars.is_compiler_generated(*v)
                    && !matches!(self.vars.tp(*v).base(), Type::RefVar(_))
                    && self.vars.tp(*v).depend().is_empty()
                    && !env.iter().rev().any(|(x, rhs)| {
                        x == v
                            && matches!(
                                rhs.unspan(),
                                Value::Call(d, _)
                                    if (*d as usize) < self.data.definitions.len()
                                        && self.data.def(*d).returned_ref
                            )
                    });
                if self.vars.is_argument(*v) && !self.vars.label(*v).starts_with("__") {
                    PlaceRoot::Param(*v)
                } else if !user_owned_local
                    && let Some((_, rhs)) = env
                        .iter()
                        .rev()
                        .find(|(x, rhs)| x == v && !matches!(rhs.unspan(), Value::Null))
                {
                    self.vars.set_amp_link(*v);
                    self.resolve_place_leaf_root(rhs, env, depth + 1)
                } else {
                    PlaceRoot::Local(*v)
                }
            }
            Value::Call(d_nr, args) => {
                let def = self.data.def(*d_nr);
                if def.returned_ref {
                    let p = if def.returned_ref_param == u16::MAX {
                        0
                    } else {
                        def.returned_ref_param as usize
                    };
                    return match args.get(p) {
                        Some(arg) => self.resolve_place_leaf_root(arg, env, depth + 1),
                        None => PlaceRoot::NotAPlace,
                    };
                }
                let name = def.name();
                let is_proj = name.starts_with("OpGet")
                    || matches!(
                        name,
                        "OpVectorRef"
                            | "OpVectorRefNullable"
                            | "OpRefFromChildRec"
                            | "OpSlotTag"
                            | "OpVarRef"
                            | "OpCreateStack"
                    );
                if is_proj && let Some(first) = args.first() {
                    self.resolve_place_leaf_root(first, env, depth + 1)
                } else {
                    PlaceRoot::NotAPlace
                }
            }
            Value::CallRef(fv, args)
                if self
                    .vars
                    .tp(*fv)
                    .function_consts()
                    .is_some_and(crate::data::ConstParams::ret_ref) =>
            {
                let cands: Vec<usize> = self
                    .vars
                    .tp(*fv)
                    .base()
                    .fn_return_deps_attrs()
                    .unwrap_or_else(|| vec![0]);
                if cands.len() == 1
                    && let Some(arg) = args.get(cands[0])
                {
                    self.resolve_place_leaf_root(arg, env, depth + 1)
                } else {
                    PlaceRoot::NotAPlace
                }
            }
            Value::Block(bl) => {
                let mut inner_env = env.to_vec();
                for op in &bl.operators {
                    if let Value::Set(v, rhs) = op.unspan() {
                        inner_env.push((*v, (**rhs).clone()));
                    }
                }
                if let Some(inner) = Value::place_ref_call_inner(leaf) {
                    self.resolve_place_leaf_root(inner, &inner_env, depth + 1)
                } else {
                    bl.operators
                        .iter()
                        .rev()
                        .find(|o| !matches!(o.unspan(), Value::Line(_)))
                        .map_or(PlaceRoot::NotAPlace, |tail| {
                            self.resolve_place_leaf_root(tail, &inner_env, depth + 1)
                        })
                }
            }
            // A slot cell handed to a `&` parameter (`Parser::slot_cell_argument`): the cell set,
            // then its address — the place is what the cell was set to.
            Value::Insert(ops) => {
                let mut inner_env = env.to_vec();
                for op in ops {
                    if let Value::Set(v, rhs) = op.unspan() {
                        inner_env.push((*v, (**rhs).clone()));
                    }
                }
                ops.iter()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                    .map_or(PlaceRoot::NotAPlace, |tail| {
                        self.resolve_place_leaf_root(tail, &inner_env, depth + 1)
                    })
            }
            // `@FR-B-RefType-Return` — an optional field on the way (`h.one!.v`) is read as the
            // record or nothing, and the `!` has answered the nothing.
            Value::If(..) => {
                let arm = crate::use_analysis::through_null_arm(&self.data, leaf).clone();
                if matches!(arm.unspan(), Value::If(..)) {
                    PlaceRoot::NotAPlace
                } else {
                    self.resolve_place_leaf_root(&arm, env, depth + 1)
                }
            }
            _ => PlaceRoot::NotAPlace,
        }
    }

    pub(super) fn lower_slot_in_returns(&mut self, node: &mut Value, expected: &Type) {
        match node {
            Value::Return(inner) => self.lower_slot_return_leaf(inner, expected),
            Value::Span(b) => self.lower_slot_in_returns(&mut b.1, expected),
            Value::If(_, t, e) => {
                self.lower_slot_in_returns(t, expected);
                self.lower_slot_in_returns(e, expected);
            }
            Value::Loop(lp) => {
                for op in &mut lp.operators {
                    self.lower_slot_in_returns(op, expected);
                }
            }
            Value::Block(bl) => {
                for op in &mut bl.operators {
                    self.lower_slot_in_returns(op, expected);
                }
            }
            Value::Insert(ops) => {
                for op in ops {
                    self.lower_slot_in_returns(op, expected);
                }
            }
            _ => {}
        }
    }

    /// `@FR-B-RefType-Return`, `@FR-B-OutOfLine` — lower an exit expression of an
    /// `is_slot_place_return` function to the raw 12-byte slot `DbRef`: `*slot` via
    /// `OpGetStackRef(OpVarRef(slot), 0)` for a `&S?` slot link, `OpSlotTag(field)` for a direct
    /// or `slot_vars` out-of-line field, and `OpSlotTag(OpNullRefSentinel())` for `null`.
    pub(super) fn lower_slot_return_leaf(&mut self, node: &mut Value, expected: &Type) {
        match node {
            Value::Span(b) => self.lower_slot_return_leaf(&mut b.1, expected),
            Value::If(_, t, e) => {
                self.lower_slot_return_leaf(t, expected);
                self.lower_slot_return_leaf(e, expected);
            }
            Value::Block(bl) if bl.name == "place_ref_call" => {
                if let Some(Value::Var(tmp)) = bl.operators.last().map(Value::unspan).cloned() {
                    let vref = self.cl("OpVarRef", &[Value::Var(tmp)]);
                    let raw = self.cl("OpGetStackRef", &[vref, Value::Int(0)]);
                    if let Some(last) = bl.operators.last_mut() {
                        *last = raw;
                    }
                    bl.result = expected.clone();
                    bl.name = "place_ref_ret";
                }
            }
            Value::Block(bl) if bl.name != "ncr" => {
                if let Some(last) = bl
                    .operators
                    .iter_mut()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                {
                    self.lower_slot_return_leaf(last, expected);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops
                    .iter_mut()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                {
                    self.lower_slot_return_leaf(last, expected);
                }
            }
            Value::Null => {
                let null_ref = self.cl("OpNullRefSentinel", &[]);
                *node = self.cl("OpSlotTag", &[null_ref]);
            }
            Value::Call(d, args)
                if args.is_empty()
                    && matches!(
                        self.data.def(*d).name(),
                        "OpNullRefSentinel" | "OpConvRefFromNull"
                    ) =>
            {
                let null_ref = self.cl("OpNullRefSentinel", &[]);
                *node = self.cl("OpSlotTag", &[null_ref]);
            }
            Value::Var(v) if self.data.slot_link_def(self.vars.tp(*v)).is_some() => {
                let v_nr = *v;
                let vref = self.cl("OpVarRef", &[Value::Var(v_nr)]);
                *node = self.cl("OpGetStackRef", &[vref, Value::Int(0)]);
            }
            Value::Var(v) => {
                let v_nr = *v;
                if let Some(&(slot_v, _)) = self.slot_vars.get(&(self.context, v_nr)) {
                    *node = self.cl("OpSlotTag", &[Value::Var(slot_v)]);
                }
            }
            leaf => {
                if let Some((field, _)) = self.out_of_line_place(leaf) {
                    *leaf = self.cl("OpSlotTag", &[field]);
                }
            }
        }
    }

    fn strip_ool_in_returns(node: &mut Value, data: &crate::data::Data, null_sentinel: &Value) {
        match node {
            Value::Return(inner) => Self::strip_ool_leaf(inner, data, null_sentinel),
            Value::Span(b) => Self::strip_ool_in_returns(&mut b.1, data, null_sentinel),
            Value::If(_, t, e) => {
                Self::strip_ool_in_returns(t, data, null_sentinel);
                Self::strip_ool_in_returns(e, data, null_sentinel);
            }
            Value::Block(bl) => {
                for op in &mut bl.operators {
                    Self::strip_ool_in_returns(op, data, null_sentinel);
                }
            }
            Value::Insert(ops) => {
                for op in ops {
                    Self::strip_ool_in_returns(op, data, null_sentinel);
                }
            }
            _ => {}
        }
    }

    pub(super) fn strip_ool_leaf(
        node: &mut Value,
        data: &crate::data::Data,
        null_sentinel: &Value,
    ) {
        match node {
            Value::Span(b) => Self::strip_ool_leaf(&mut b.1, data, null_sentinel),
            Value::If(_, t, e) => {
                Self::strip_ool_leaf(t, data, null_sentinel);
                Self::strip_ool_leaf(e, data, null_sentinel);
            }
            Value::Block(bl) => {
                if let Some(last) = bl
                    .operators
                    .iter_mut()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                {
                    Self::strip_ool_leaf(last, data, null_sentinel);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops
                    .iter_mut()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                {
                    Self::strip_ool_leaf(last, data, null_sentinel);
                }
            }
            Value::Null => {
                *node = null_sentinel.clone();
            }
            Value::Call(d, args)
                if data.def(*d).name() == "OpRefFromChildRec" && args.len() == 1 =>
            {
                *node = args.remove(0);
            }
            _ => {}
        }
    }
}
