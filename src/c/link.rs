// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! @PLN249 B9 — the link unit of a per-file build.  Each file's unit is written by its own
//! build, which numbers types and function values for itself; the unit names them by constants
//! (`loft_tp_<ident>`, `loft_fnid_<name>`) that one unit, the link unit, defines.  The build that
//! writes the link unit is the program file's, with every other file placed from its header, so
//! it reaches only what the program's own file names.  It is handed what the other units name
//! (`LOFT_C_LINK_SEED`, a file holding their `extern const` lines) and defines those too, with
//! the dispatcher arms their function values need: a constant no unit of the link defines fails
//! the link, loudly, never as a wrong number.

use super::{Cx, c_name};
use crate::data::{Data, DefType};
use std::collections::HashMap;

/// What the other units of the link name: the idents of the types and the C names of the
/// functions used as values.
#[derive(Default)]
pub(crate) struct Seed {
    pub(crate) types: Vec<String>,
    pub(crate) fns: Vec<String>,
}

/// The `extern const` lines of `text`, sorted into the types and the function values they name.
#[must_use]
pub(crate) fn seed_of(text: &str) -> Seed {
    let mut seed = Seed::default();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("extern const uint32_t loft_tp_") {
            seed.types.push(rest.trim_end_matches(';').to_string());
        } else if let Some(rest) = line.strip_prefix("extern const int64_t loft_fnid_") {
            seed.fns.push(rest.trim_end_matches(';').to_string());
        }
    }
    seed.types.sort();
    seed.types.dedup();
    seed.fns.sort();
    seed.fns.dedup();
    seed
}

/// The seed this build was handed, read once.
fn seed() -> &'static Seed {
    crate::env_once!(@value Seed, {
        crate::per_file::config()
            .map(|c| c.seed.clone())
            .or_else(|| {
                std::env::var("LOFT_C_LINK_SEED")
                    .ok()
                    .and_then(|p| crate::file_access::read_to_string(p.as_str()).ok())
            })
            .map(|t| seed_of(&t))
            .unwrap_or_default()
    })
}

/// The functions the seed names as values, by definition number: roots of the link build, so
/// each is declared where its dispatcher arm calls it.
#[must_use]
pub(crate) fn seeded_functions(data: &Data) -> Vec<u32> {
    let s = seed();
    if s.fns.is_empty() {
        return Vec::new();
    }
    let by_name: HashMap<String, u32> = (0..data.definitions())
        .filter(|&d| matches!(data.def(d).def_type(), DefType::Function))
        .map(|d| (c_name(data, d), d))
        .collect();
    s.fns
        .iter()
        .filter_map(|n| by_name.get(n).copied())
        .collect()
}

/// Define in this unit what the seed names: each type's constant and each function value's
/// number and dispatcher arm.  A name this build does not know is left out; the link then
/// fails on it, naming it.
pub(crate) fn seed_link(cx: &Cx) {
    let s = seed();
    if s.types.is_empty() && s.fns.is_empty() {
        return;
    }
    let types = u16::try_from(cx.stores.types.len()).unwrap_or(u16::MAX);
    let by_ident: HashMap<String, u16> = (0..types).map(|tp| (cx.type_ident(tp), tp)).collect();
    for ident in &s.types {
        if let Some(&tp) = by_ident.get(ident) {
            cx.type_number(tp);
        }
    }
    for d in seeded_functions(cx.data) {
        cx.fn_value(d);
    }
}
