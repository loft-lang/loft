// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)
//! `@FR-R-InPlaceLiteral` for an EMBEDDED enum place (loft#2832): a value built where it will
//! live starts as `OpDatabase` leaves a fresh record.
//!
//! A struct-enum field or element (`h.e`, `v[i]`) holds ONE variant, and each variant lays
//! its fields over the same bytes.  A variant built straight into the place — a literal
//! written in it (`h.e = Add { … }`), or a local's literal moved into it at its last use
//! (`t = Add { … }; h.e = t`, `scopes::move_elide`) — writes the slots of its own fields, and
//! some of those writes READ the slot first: an out-of-line field's `OpChildRecInPlace` takes a
//! non-zero slot as the child to reuse, a text write releases the text the slot names.  Over
//! another variant those slots hold that variant's bytes (`Num.v` where `Add.r` is), read as a
//! record number or a text.  The copy the build replaces released the old value by its own
//! variant and wrote every byte (`OpCopyRecord`), so the place is reset the same way first.
use crate::data::{Data, Value};
use crate::database::{Parts, Stores};

/// The reset of `place`, a place of the enum type `kt`, before a value is built in it: the old
/// value's heap released by the variant it is (`OpClear`, `Stores::remove_claims`), then every
/// byte zeroed.  Empty for a `kt` that is no enum: a struct's fields keep their slots, and
/// each field write releases what its own slot held.
pub fn reset(data: &Data, stores: &Stores, place: &Value, kt: u16) -> Vec<Value> {
    if !matches!(
        stores.types.get(kt as usize).map(|t| &t.parts),
        Some(Parts::Enum(_))
    ) {
        return Vec::new();
    }
    let call = |op: &str, args: Vec<Value>| Value::Call(data.def_nr(op), args);
    let size = stores.enum_parent_size(kt);
    let mut ops = vec![call(
        "OpClear",
        vec![place.clone(), Value::Int(i32::from(kt))],
    )];
    let mut at = 0u16;
    while at + 4 <= size {
        ops.push(call(
            "OpSetInt4",
            vec![place.clone(), Value::Int(i32::from(at)), Value::Int(0)],
        ));
        at += 4;
    }
    while at < size {
        ops.push(call(
            "OpSetByte",
            vec![
                place.clone(),
                Value::Int(i32::from(at)),
                Value::Int(0),
                Value::Int(0),
            ],
        ));
        at += 1;
    }
    ops
}
