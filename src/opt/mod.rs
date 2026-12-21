// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I64 — Bytecode compiler (IR to bytecode): the analyses every backend asks

//! The `opt` layer (@PLN200, `@C153`): the analyses of the IR that more than one backend asks — the
//! interpreter's bytecode emitter, the IR-phase rewrites and the C generator.  An
//! optimisation the interpreter can use lives here, never in a backend's writer, so every
//! code generator reads the same answers.

pub mod alias_guards;
pub mod apart;
pub mod apart_records;
pub mod apart_vector;
pub mod append_twin;
pub mod arg_copy;
pub mod attrs;
pub mod below_len;
pub mod body_writes;
pub mod buffer_guards;
pub mod buffer_owner;
pub mod char_walk;
pub mod complete_write;
pub mod elem_first;
pub mod facts;
pub mod fill_loop;
pub mod header;
pub mod hoist;
pub mod iteration;
pub mod keyed_entry;
pub mod keyed_place;
pub mod laps;
pub mod lazy_split;
pub mod ledger_sites;
pub mod lift_reuse;
pub mod loop_buffer;
pub mod loop_record;
pub mod loop_records;
pub mod names;
pub mod native_key;
pub mod non_sentinel;
pub mod param_rebind;
pub mod param_value_copy;
pub mod prebuild_guards;
pub mod push_window;
pub mod quiet_log;
pub mod range;
pub mod ranged_call;
pub mod rebind_buffer;
pub mod ret_adopt;
pub mod store_text_borrow;
pub mod stream;
pub mod tabulate;
pub mod tail_self;
pub mod text_borrow;
pub mod value_records;
pub mod version;
pub mod viewer_let_go;
pub mod witness_null;
pub mod writes;

/// The header facts this layer answers (`scopes::FactHooks`), for the driver to hand to a
/// header's write.
#[must_use]
pub fn fact_hooks() -> crate::scopes::FactHooks {
    crate::scopes::FactHooks {
        returns_non_sentinel: non_sentinel::callee_returns_non_sentinel,
        native_refusal: crate::c::native_refusal,
    }
}

/// Forget every analysis memo: the range analysis's call memo (keyed by a definition's
/// address) and the non-null analysis's answers (keyed by its number) are facts about ONE
/// program, and the next program a process compiles names other functions by the same
/// addresses and numbers (loft#2122, loft#2142).  Called by the first pass of a program that
/// asks them, `leaf_inline::rewrite_program`.
pub(crate) fn begin_program(data: &crate::data::Data) {
    non_sentinel::begin_generation(data);
    range::begin_generation(data);
}
