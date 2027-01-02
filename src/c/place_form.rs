// Copyright (c) 2027 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! @F21 — References `&T`: a `&` parameter of a plain value, handed over between files.
//!
//! Such a parameter is a C pointer to the caller's variable, and a field or an element is no
//! such address: its store may move while the callee runs.  A function handed one is written a
//! second time, with a store place for that parameter (`spell_twin`'s `_pl`).  Within a file
//! each call asks for the form it needs.  A file built apart does not see the callee's body, so
//! between files there is ONE such form: every `&` parameter of a plain value is a store place.
//! The file the function stands in writes it, whether or not a call is known there.  A caller
//! that hands a variable beside a field puts that variable in a record of its own for the call
//! (`Cx::spill`), and releases that record itself, always.

use super::{CType, Cx, SPLIT_COPY, split_file};
use crate::data::{Data, NarrowSlot, Type};
use crate::twins::TwinKey;

/// The C statements around a call that hands variables over as store places.
pub(crate) struct Spill {
    pub before: Vec<String>,
    pub after: Vec<String>,
}

/// One variable of a call to hand over as a store place.
pub(crate) struct Spilled<'t> {
    /// The address of the variable: `&v1_x`, or a link the caller holds.
    pub address: String,
    pub tp: &'t Type,
    /// The C variable the place goes to.
    pub place: String,
}

/// The C functions that read and write a place of type `tp`, and the `min` a biased one takes:
/// what `FnWriter::link_access` reads and writes a link through.
fn place_ops(tp: &Type, c: CType) -> Option<(&'static str, &'static str, Option<i64>)> {
    if let Some(n) = NarrowSlot::of_type(tp) {
        let min = Some(i64::from(n.min));
        return Some(match n.get_op() {
            "OpGetByte" => ("loft_get_byte", "loft_set_byte_v", min),
            "OpGetByteNullable" => ("loft_get_byte_nullable", "loft_set_byte_nullable", min),
            "OpGetShort" => ("loft_get_short", "loft_set_short", min),
            "OpGetShortRaw" | "OpGetShortFull" => {
                ("loft_get_short_raw", "loft_set_short_raw", min)
            }
            "OpGetInt4" if c == CType::Int32 => ("loft_get_int4_32", "loft_set_int4_32", None),
            "OpGetInt4" => ("loft_get_int4", "loft_set_int4", None),
            "OpGetInt4Raw" => ("loft_get_int4_raw", "loft_set_int4_raw", None),
            "OpGetInt4Full" => ("loft_get_int4_full", "loft_set_int4_raw", None),
            _ => return None,
        });
    }
    Some(match tp.base() {
        Type::Integer(_) => ("loft_get_int", "loft_set_int", None),
        Type::Character => ("loft_get_char", "loft_set_char", None),
        Type::Single => ("loft_get_single", "loft_set_single", None),
        Type::Float => ("loft_get_float", "loft_set_float", None),
        Type::Boolean => ("loft_get_bool", "loft_set_byte", None),
        Type::Enum(_, false, _) => ("loft_get_enum", "loft_set_byte", None),
        _ => return None,
    })
}

/// The parameters of `d` that are store places in the form other files call, as a mask: each `&` of
/// a plain value.  A `&text` place has an instance of its own (`parser/store_text.rs`).
fn place_params(data: &Data, d: u32) -> u64 {
    let attrs = data.def(d).attributes();
    if attrs.len() > 63 || !data.per_file || matches!(split_file(data, d), None | Some(SPLIT_COPY)) {
        return 0;
    }
    attrs
        .iter()
        .enumerate()
        .filter(|(_, a)| matches!(a.typedef.base(), Type::RefVar(t) if place_ops(t, CType::Int).is_some()))
        .fold(0, |m, (i, _)| m | (1 << i))
}

/// The C name of the form of `d` its file writes for the others, where there is one.
pub(crate) fn name(data: &Data, d: u32) -> Option<String> {
    let places = place_params(data, d);
    (places != 0).then(|| super::spell_twin(data, &TwinKey::from_places(d, places)))
}

impl Cx<'_> {
    /// The parameters that are store places in the form of `d` its file writes for the others, as a
    /// mask, or 0 for no such form.
    pub(crate) fn place_form(&self, d: u32) -> u64 {
        if self.split_units.get() {
            place_params(self.data, d)
        } else {
            0
        }
    }

    /// What stands around a call that hands `vars` over as store places: a record of the call's
    /// own (`rec`), each variable written to its slot before it and read back after it.  Two
    /// links to one variable share a slot, as they share the variable.
    pub(crate) fn spill(&self, rec: &str, vars: &[(Spilled, CType)]) -> Result<Spill, String> {
        let mut before = vec![
            format!("{rec} = loft_ref_null(cx);"),
            format!("loft_database(cx, &{rec}, {});", 8 * vars.len()),
        ];
        let mut after = Vec::new();
        for (i, (v, c)) in vars.iter().enumerate() {
            let (get, set, min) = place_ops(v.tp, *c).ok_or("a variable of no place kind")?;
            let mut at = format!("loft_field(cx, {rec}, {})", 8 * i);
            for (o, oc) in vars[..i].iter().rev() {
                let apart = v.address.starts_with('&') && o.address.starts_with('&');
                if v.address == o.address {
                    at.clone_from(&o.place);
                } else if c == oc && !apart {
                    at = format!("{} == {} ? {} : {at}", v.address, o.address, o.place);
                }
            }
            let (p, a) = (&v.place, &v.address);
            let min = min.map_or(String::new(), |m| format!(", {}", super::body::c_long(m)));
            before.push(format!("{p} = {at};"));
            before.push(format!("{set}(cx, {p}, 0{min}, *({a}));"));
            after.push(format!("*({a}) = {get}(cx, {p}, 0{min});"));
        }
        after.push(format!("loft_free_ref(cx, {rec});"));
        Ok(Spill { before, after })
    }
}
