// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I70 — Database subsystem: the functions a stored function value may name

//! `@FR-D-Function` — which functions a text, a `JsonValue` or a store file can name where a
//! record holds a function: the program's own, and the `pub` ones of its libraries, whose type is
//! exactly the one declared there.  The set is fixed when the program is compiled, as the names of
//! an enum are.

use crate::data::{Data, DefType, Deps, KeyKind, MAIN_SOURCE, STD_SOURCE, Type};
use crate::database::NamedFunction;
use crate::parser::Parser;

impl Parser {
    /// Give every slot of a function value the functions a text can name there
    /// ([`crate::database::Type::functions`]).
    pub(crate) fn name_functions(&mut self) {
        for signature in crate::per_file::seeded_function_types() {
            self.database.function(&signature);
        }
        if !self
            .database
            .types
            .iter()
            .any(crate::database::Type::is_function)
        {
            return;
        }
        for row in &mut self.database.types {
            row.functions.clear();
        }
        self.data.functions_by_type.clear();
        for d_nr in 0..self.data.definitions() {
            let Some(name) = self.text_name(d_nr) else {
                continue;
            };
            let signature = self.data.function_slot_name(&self.named_fn_type(d_nr));
            let Some(&tp) = self.database.names.get(&signature) else {
                continue;
            };
            // What a slot holds of the function is the number of its value.
            let nr = self.fn_value_def(d_nr);
            self.data.functions_by_type.push((signature, d_nr));
            self.database.types[tp as usize]
                .functions
                .push(NamedFunction { nr, name });
        }
    }

    /// The type of the value the function `d_nr` is when it is named without a call.
    fn named_fn_type(&self, d_nr: u32) -> Type {
        let result = self.data.def(d_nr).returned().clone();
        Type::Function(
            self.fn_ref_arg_types(d_nr),
            Box::new(self.published_ret_type(d_nr, result)),
            Deps::none(),
            self.fn_ref_consts(d_nr),
        )
    }

    /// The name a text knows function `d_nr` by: `save` in the program's own file,
    /// `buttons::save` in another.  `None` for what a text cannot name: a lambda or another
    /// function the compiler wrote, a method, a template, a function of the standard library,
    /// and one a library keeps to itself.
    fn text_name(&self, d_nr: u32) -> Option<String> {
        let def = self.data.def(d_nr);
        if !matches!(def.def_type, DefType::Function) || def.made || def.source == STD_SOURCE {
            return None;
        }
        let key = def.name();
        let free = key.starts_with("n_")
            || Data::split_key(key).is_some_and(|k| k.kind == KeyKind::FreeOverload);
        let name = def.source_name();
        // `@`: an instance made for one store or one owner of its argument.
        if !free || name.starts_with("__") || key.contains('@') {
            return None;
        }
        if def.source == MAIN_SOURCE {
            return Some(name.to_string());
        }
        def.pub_visible
            .then(|| format!("{}::{name}", self.data.source_label(def.source)))
    }
}
