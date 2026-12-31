// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I64 — Bytecode compiler (IR to bytecode): the analyses every backend asks

//! What a function's attributes say about its calling convention.

use crate::data::Data;

pub use crate::ir_shape::ret_buffer_attr;

/// The variable of `def_nr`'s hidden return buffer, when it has one.
pub fn retbuf_var(data: &Data, def_nr: u32) -> Option<u16> {
    let def = data.def(def_nr);
    let def_body = data.body(def_nr);
    let attr = def.hidden_return_buffer_attr()?;
    let v = def_body.variables().var(def.attributes()[attr].var_name());
    (v != u16::MAX).then_some(v)
}
