// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `ap(mv)` where `ap` takes a `fn(integer, integer) -> integer` and `mv` has a third
//! parameter with a default (`@FR-F-Default-Fit`, loft#3242): the name stands for the small
//! function `fn(a: integer, b: integer) -> integer { mv(a, b) }`, which is made here.

use super::{Argument, Function, Parser, Type, Value};
use crate::data::{Deps, v_block};
use crate::variables::VarName;

impl Parser {
    /// The value and the type of named function `d_nr` where a value is read: the function
    /// itself, or the small function that leaves its last parameters to their defaults when
    /// the function type written here names fewer.
    pub(super) fn named_function(&mut self, code: &mut Value, d_nr: u32) -> Type {
        self.refuse_breaking_fn_value(d_nr);
        self.record_sandbox_fn_ref(d_nr);
        let mut d_nr = d_nr;
        if let Some(named) = self.fits_by_defaults(d_nr) {
            self.data.def_used(d_nr);
            if self.first_pass {
                // The small function is made on pass 2, once every signature is known; the
                // name has its type from here on.
                *code = self.named_fn_value(d_nr);
                self.fitted_names += 1;
                return self.lambda_hint().without_deps();
            }
            d_nr = self.fitted_function(d_nr, named);
        }
        let d_nr = self.fn_value_def(d_nr);
        *code = self.named_fn_value(d_nr);
        self.data.def_used(d_nr);
        Type::Function(
            self.fn_ref_arg_types(d_nr),
            Box::new(self.fn_value_return(d_nr)),
            Deps::none(),
            self.fn_ref_consts(d_nr),
        )
    }

    /// How many parameters the function type written here names, where that is fewer than
    /// `d_nr` has, they are its first ones, the answer is the same and a direct call may omit
    /// every one after them.  A part the type leaves open constrains nothing.
    pub(super) fn fits_by_defaults(&self, d_nr: u32) -> Option<usize> {
        let hint = self.lambda_hint();
        let Type::Function(want, ret, _, consts) = hint.base() else {
            return None;
        };
        if consts.is_from_sibling() {
            return None;
        }
        let have = self.fn_ref_visible_args(d_nr);
        let def = self.data.def(d_nr);
        let fits = |have: &Type, want: &Type| {
            want.base().is_unknown() || self.first_pass && have.is_unknown() || have.is_equal(want)
        };
        let named = want.len();
        (have.len() > named
            && !def.returned_ref
            && !consts.ret_ref()
            && have
                .iter()
                .zip(want)
                .all(|(&a, w)| fits(&def.attributes()[a].typedef, w))
            && fits(def.returned(), ret)
            && have[named..].iter().all(|&a| {
                let a = &def.attributes()[a];
                !matches!(a.value, Value::Null) || a.typedef.is_optional()
            }))
        .then_some(named)
    }

    /// What an assignment of type `f_type` to local `var_nr` expects of its value.  The first
    /// one to a local with no written type has its type from pass 1's reading of that same
    /// value, which is no written type.
    pub(super) fn assignment_expects(&self, f_type: &Type, var_nr: u16) -> Type {
        match f_type.function_consts() {
            Some(consts)
                if var_nr != u16::MAX
                    && !self.vars.is_argument(var_nr)
                    && !self.vars.is_annotated(var_nr)
                    && self.vars.fn_sources(var_nr).is_none() =>
            {
                f_type.with_function_consts(consts.from_sibling())
            }
            _ => f_type.clone(),
        }
    }

    /// `sibling`, the function type of an arm or element before this one, as the expectation of
    /// the next: marked where no written type stands behind both, so that a choice reads the
    /// same whichever function comes first.
    pub(super) fn sibling_function(&self, sibling: &Type) -> Type {
        let written = self
            .lambda_hint()
            .function_consts()
            .is_some_and(|c| !c.is_from_sibling());
        match sibling.function_consts() {
            Some(consts) if !written => sibling.with_function_consts(consts.from_sibling()),
            _ => sibling.clone(),
        }
    }

    /// `fn(p0, …) -> R { d_nr(p0, …) }` over the first `named` parameters of `d_nr`: one per
    /// function and count, its body made again by each final parse, which reads the return
    /// `d_nr` has by then.
    fn fitted_function(&mut self, d_nr: u32, named: usize) -> u32 {
        let known = self.fitted.get(&(d_nr, named)).copied();
        if let Some(t_nr) = known
            && (!self.pass2_repeating || self.body_order.contains(&t_nr))
        {
            return t_nr;
        }
        let params: Vec<Argument> = self.fn_ref_visible_args(d_nr)[..named]
            .iter()
            .enumerate()
            .map(|(i, &a)| {
                let a = &self.data.def(d_nr).attributes()[a];
                Argument {
                    name: format!("p{i}"),
                    typedef: a.typedef.without_deps(),
                    default: Value::Null,
                    constant: a.value_const,
                    ref_pos: (0, 0),
                    const_pos: (0, 0),
                    name_made: false,
                }
            })
            .collect();
        let mut fn_name = format!("__fit{named}_{}", self.data.def(d_nr).original_name());
        let t_nr = known.unwrap_or_else(|| {
            while self.data.made_nr(&format!("n_{fn_name}")) != u32::MAX {
                fn_name.push('_');
            }
            self.data.add_made_fn(&mut self.lexer, &fn_name, &params)
        });
        let outer_vars = std::mem::replace(
            &mut self.vars,
            Function::new(&fn_name, self.lexer.pos().file.as_str()),
        );
        let outer_context = std::mem::replace(&mut self.context, t_nr);
        let outer_loop = std::mem::replace(&mut self.in_loop, false);
        let outer_captures = std::mem::take(&mut self.capture_context);
        let outer_expected = std::mem::replace(&mut self.expected, Type::Unknown(0));
        if known.is_none() {
            self.fitted.insert((d_nr, named), t_nr);
            let returned = self.data.def(d_nr).returned().without_deps();
            self.data.definitions[t_nr as usize].synthetic = Some("fitted_function");
            self.data.set_returned(t_nr, returned.clone());
            for p in &params {
                let v = self.create_var(p.var_name(), &p.typedef);
                self.vars.become_argument(v);
                self.vars.mark_used(v);
                self.vars.defined(v);
            }
            if returned.takes_ret_buffer() {
                // As the signature of a written function reserves it.
                let buffer = returned.ret_promo_base().clone();
                let a = self
                    .data
                    .add_attribute(&mut self.lexer, t_nr, "__retbuf", buffer.clone());
                self.data.definitions[t_nr as usize].attributes[a].hidden = true;
                self.data.definitions[t_nr as usize].attributes[a].name_made = true;
                let v = self.create_var(VarName::made("__retbuf"), &buffer);
                self.vars.become_argument(v);
                self.var_usages(v, false);
                self.vars.mark_used(v);
            }
            let built = std::mem::replace(
                &mut self.vars,
                Function::new(&fn_name, self.lexer.pos().file.as_str()),
            );
            self.data.definitions[t_nr as usize].variables = built;
        }
        self.begin_final_body(t_nr);
        self.vars
            .append(&mut self.data.definitions[t_nr as usize].variables);
        let args: Vec<Value> = (0..named).map(|v| Value::Var(v as u16)).collect();
        let types: Vec<Type> = (0..named).map(|v| self.vars.tp(v as u16).clone()).collect();
        let pos = *self.lexer.pos();
        let mut call = Value::Null;
        let tp = self.call_nr(&mut call, d_nr, &args, &types, true, &[], None);
        let result = self.data.def(t_nr).returned().clone();
        let mut ops = vec![call];
        let tail = if matches!(result.base(), Type::Void) {
            Type::Void
        } else {
            self.convert(&mut ops[0], &tp, &result);
            self.block_result("return from block", &result, &tp, &mut ops, &pos)
        };
        self.finish_body(v_block(ops, tail, "block"), Type::Void);
        self.body_end(t_nr);
        self.data.definitions[t_nr as usize]
            .variables
            .append(&mut self.vars);
        self.expected = outer_expected;
        self.capture_context = outer_captures;
        self.in_loop = outer_loop;
        self.context = outer_context;
        self.vars = outer_vars;
        self.data.def_used(t_nr);
        t_nr
    }
}
