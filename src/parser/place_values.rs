// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! The place a FUNCTION VALUE returns (`@FR-B-RefType-Return`, `@FR-L-OutOfLine`): one form
//! for every function of one type, chosen at compile time when the value is taken.

use super::{Parser, Type, Value, v_block};

impl Parser {
    /// The definition a function VALUE of `d_nr` calls (`g = rkid`, a function passed by name).
    ///
    /// A call by name of a place return that names an OUT-OF-LINE child (`fn rkid(t: Tree) ->
    /// &Tree? { t.right }`) hands back the child's SLOT, and the caller takes the step to the
    /// record (`OpRefFromChildRec`, `calls.rs`) because it reads the callee's definition
    /// (`returned_ref_ool`).  A call through a function value has no definition to read, and
    /// another function of the same type hands back the record itself, so it read the slot as
    /// the record: `12884901901` for `6`, writes outside the child (@PLN236 P2-D6).  The kind
    /// may not enter the type (`(L-OutOfLine)`: only the bytes differ), and is not carried at
    /// run time (C18), so the value is given a TWIN that takes the step itself — `__pv_rkid(t)
    /// = OpRefFromChildRec(rkid(t))` — and every function value of the type returns the record.
    ///
    /// Answers `d_nr` itself for every other function, in the first pass, for a function with
    /// a `&` parameter (the twin's call would hand it on unlowered), and under
    /// `LOFT_NO_PLACE_VALUE_TWIN=1`.
    pub(crate) fn fn_value_def(&mut self, d_nr: u32) -> u32 {
        let def = self.data.def(d_nr);
        if self.first_pass
            || !def.returned_ref
            || !def.returned_ref_ool
            || def
                .attributes
                .iter()
                .any(|a| matches!(a.typedef.base(), Type::RefVar(_)))
            || crate::env_once!(std::env::var_os("LOFT_NO_PLACE_VALUE_TWIN").is_some())
        {
            return d_nr;
        }
        let name = format!("__pv_{}", def.name);
        let known = self.data.def_nr(&name);
        if known != u32::MAX {
            return known;
        }
        let pos = *self.lexer.pos();
        let returned = def.returned().clone();
        let param = def.returned_ref_param;
        let params: Vec<(String, Type, bool)> = def
            .attributes
            .iter()
            .map(|a| (a.name.clone(), a.typedef.clone(), a.hidden))
            .collect();
        let t_nr = self
            .data
            .add_def(&name, &pos, crate::data::DefType::Function);
        let mut tvars = crate::variables::Function::new(&name, pos.file.as_str());
        let mut args = Vec::with_capacity(params.len());
        for (pname, ptype, hidden) in &params {
            let a = self
                .data
                .add_attribute(&mut self.lexer, t_nr, pname, ptype.clone());
            if *hidden {
                self.data.definitions[t_nr as usize].attributes[a].hidden = true;
            }
            let v = tvars.add_variable(pname, ptype, &mut self.lexer);
            tvars.become_argument(v);
            tvars.defined(v);
            args.push(Value::Var(v));
        }
        self.data.set_returned(t_nr, returned.clone());
        let twin = &mut self.data.definitions[t_nr as usize];
        twin.returned_ref = true;
        twin.returned_ref_param = param;
        twin.synthetic = Some("place_value_twin");
        let step = self.cl("OpRefFromChildRec", &[Value::Call(d_nr, args)]);
        let body = v_block(
            vec![Value::Return(Box::new(step))],
            returned,
            "place_value_twin",
        );
        self.data.definitions[t_nr as usize].code = body;
        self.data.definitions[t_nr as usize].variables = tvars;
        self.data.def_used(t_nr);
        self.data.def_used(d_nr);
        t_nr
    }
}
