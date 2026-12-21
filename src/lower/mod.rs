// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native Rust generator: a compiled target's decisions, as data

//! The `lower` layer (@PLN200 B3, `@C153`): what a COMPILED target decides about a program
//! before any text is written — which functions twin, which records travel apart, which views
//! decode in place — held as plain data that every emitter reads.  The
//! Rust writer (`generation`) spells these decisions; a second emitter reads the same ones.
//! Nothing here writes target text, names the Rust writer, or names the interpreter.
pub use crate::opt::apart_records;
pub mod apart_value;
pub use crate::opt::apart_vector;
pub mod decode_structure;
pub mod decode_structure_scan;
pub mod decode_view;
pub mod destination;
pub mod file_hold;
pub mod hand_over;
pub use crate::opt::keyed_place;
pub mod switches;

/// The header facts the layers above the scope pass answer (`scopes::FactHooks`), for the
/// driver to hand to a header's write.
#[must_use]
pub fn fact_hooks() -> crate::scopes::FactHooks {
    crate::scopes::FactHooks {
        returns_non_sentinel: crate::opt::non_sentinel::callee_returns_non_sentinel,
        tuple_reads: tuple_read_facts,
        native_refusal: crate::c::native_refusal,
    }
}

/// `scopes::FACT_TUPLE_READS` of every function with a body here: what `c::Cx::vr_ptr_params`
/// answers for it in an open program, where no value record is planned — the tuples its body
/// only reads (`value_record::tuple_read_params`), none for a function `@FR-R-Apart` instance
/// 2 twins, whose call site writes its own arguments.  Before the scope pass no plan is made:
/// the bodies are not final, and no reader asks then.
fn tuple_read_facts(
    data: &crate::data::Data,
    stores: &crate::database::Stores,
) -> std::collections::HashMap<u32, String> {
    let twins = if data.scoped {
        apart_value::plan(data, stores, &crate::fxhash::FxHashSet::default()).twins
    } else {
        std::collections::HashMap::default()
    };
    let mut out = std::collections::HashMap::new();
    for d in 0..data.definitions() {
        if !data.has_loft_body(d) || twins.contains_key(&d) {
            continue;
        }
        let ps: Vec<String> = crate::value_record::tuple_read_params(data, d)
            .iter()
            .map(usize::to_string)
            .collect();
        if !ps.is_empty() {
            out.insert(d, ps.join(" "));
        }
    }
    out
}
