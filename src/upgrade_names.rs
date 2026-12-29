// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I70 — Database subsystem: the names of what a store upgrade runs

//! The calls that load a whole store, and the names of the functions the compiler makes for them:
//! what fills a field with the default the program computes, and what calls an `upgrade` routine.
//! The parser makes the functions; the sandbox reads what a load may run by the same names.

use crate::data::{Data, DefType, Definition};

/// @PLN196 — the functions that load a store image, by key: a call of one is wrapped in the
/// upgrade drain (`Parser::synth_upgrade_drain`).  By name in every source: `swap_world` is
/// declared by the `engine_host` library, which `def_nr` (this source and the stdlib) does not
/// search.
pub(crate) const STORE_LOADS: [&str; 6] = [
    "n_store_load",
    "n_store_load_url",
    "n_store_load_url_trusted",
    "n_swap_world",
    TEXT_READS[0],
    TEXT_READS[1],
];

/// `text as T` and `T.parse(…)`, where the text can leave out a field whose default the program
/// computes: they take the type read as their second argument.
pub(crate) const TEXT_READS: [&str; 2] = ["n_store_parse_ahead", "n_store_parse_ahead_json"];

/// Is `def` one of [`STORE_LOADS`]: the standard library's, or a library's native of the name?  A
/// program may name a function of its own `store_parse_ahead`, and that one loads nothing.
#[must_use]
pub(crate) fn is_loader(def: &Definition) -> bool {
    STORE_LOADS.contains(&def.name())
        && (def.source == crate::data::STD_SOURCE || !def.native().is_empty())
}

/// @PLN196 — the name of the function that fills field `a_nr` of `d_nr` with its default, for a
/// store upgrade: `__fill_<Struct>__<field>`, `__fill_<Enum>_<Variant>__<field>`, called by name
/// through the host API (`n_` is the key every plain function is registered under).
#[must_use]
pub fn fill_name(data: &Data, d_nr: u32, a_nr: usize) -> String {
    let clean = |s: &str| -> String {
        s.chars()
            .map(|c| if c.is_alphanumeric() { c } else { '_' })
            .collect()
    };
    let def = data.def(d_nr);
    let owner = if def.def_type() == DefType::EnumValue {
        format!("{}_", clean(data.def(def.parent).name()))
    } else {
        String::new()
    };
    format!(
        "__fill_{owner}{}__{}",
        clean(def.name()),
        clean(&def.attributes()[a_nr].name)
    )
}

/// The function an `upgrade` routine for struct `item` is called through:
/// `__upgrade_<Struct>`, by name through the host API as a fill function is.
#[must_use]
pub fn routine_name(data: &Data, item: u32) -> String {
    let clean: String = data
        .def(item)
        .name()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect();
    format!("__upgrade_{clean}")
}

/// Is `def` one of the two functions the compiler puts around a load?  They name what every load
/// of the program may run.
#[must_use]
pub fn is_drain(def: &Definition) -> bool {
    ["n___upgrade_drain", "n___upgrade_register"].contains(&def.label())
}
