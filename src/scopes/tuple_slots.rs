// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-E-Once`, `@FR-E-Place` — what the write of a tuple comes apart in.
//!
//! `v.ts[i]! = (a, b)` is a block with a write per member, and each holds its own copy of the
//! place: as an operand (`OpSetInt(<place>, 0, a)`), once per step of a member that may be absent
//! (`if …present… { clear; tag; copy } else { clear; tag }`), or behind a name the block binds.
//! All of them are one place, which is found once (`place_turn`) and followed once
//! (`parser::place_follow`).

use crate::data::{Block, Data, Value};

/// A part of a member's write.
enum Part<'v> {
    /// The place, or a field of it.
    Slot(&'v mut Value),
    /// What is put there, or asked on the way.
    Value(&'v mut Value),
}

/// Is `b` the write of a tuple, member by member?
pub(crate) fn is_tuple_write(b: &Block) -> bool {
    matches!(
        b.name,
        "tuple_elem_index_set" | "tuple_field_set_via_assign"
    )
}

/// Which operand of a member's write is the place?
fn slot_at(name: &str, operands: usize) -> Option<usize> {
    let at = match name {
        "OpCopyRecord" | "OpReplaceKeyed" => 1,
        "OpReplaceVector" | "OpClearKeyed" | "OpClearVector" | "OpAppendVector" => 0,
        _ if name.starts_with("OpSet") => 0,
        _ => return None,
    };
    (at < operands).then_some(at)
}

/// Gives `each` the parts of `op` in the order they stand, `names` being the block's names for the
/// place; `false` for an `op` that is no write.
fn parts_of(op: &mut Value, names: &[u16], data: &Data, each: &mut dyn FnMut(Part)) -> bool {
    match op.unspan_mut() {
        Value::Null => true,
        Value::Set(x, value) => {
            each(if names.contains(x) {
                Part::Slot(value)
            } else {
                Part::Value(value)
            });
            true
        }
        Value::Call(d, args) => {
            let Some(slot) = slot_at(data.def(*d).name(), args.len()) else {
                return false;
            };
            for (i, a) in args.iter_mut().enumerate() {
                if i != slot {
                    each(Part::Value(a));
                } else if root_of(a, data).is_none_or(|v| !names.contains(&v)) {
                    each(Part::Slot(a));
                }
            }
            true
        }
        Value::If(test, then, other) => {
            each(Part::Value(test));
            parts_of(then, names, data, each) && parts_of(other, names, data, each)
        }
        Value::Insert(ops) => ops.iter_mut().all(|op| parts_of(op, names, data, each)),
        Value::Block(b) if matches!(b.name, "fn_number_write" | "nullable_elem_set_null") => b
            .operators
            .iter_mut()
            .all(|op| parts_of(op, names, data, each)),
        _ => false,
    }
}

/// The name `slot` is, or is a field of.  `None` for a path with an index or a call in it: that one
/// has a turn of its own.
fn root_of(slot: &Value, data: &Data) -> Option<u16> {
    match slot.unspan() {
        Value::Var(v) => Some(*v),
        Value::Call(d, args) if data.def(*d).name() == "OpGetField" => {
            args.first().and_then(|a| root_of(a, data))
        }
        _ => None,
    }
}

/// The names of the place the writes in `ops` go through: a slot that is a variable `ops`
/// binds, or a field of one.
fn place_names(ops: &[Value], data: &Data) -> Vec<u16> {
    fn bound(op: &Value, out: &mut Vec<u16>) {
        match op.unspan() {
            Value::Set(x, _) => out.push(*x),
            Value::Insert(ops) => ops.iter().for_each(|op| bound(op, out)),
            _ => {}
        }
    }
    let mut names = Vec::new();
    for op in ops {
        bound(op, &mut names);
    }
    if names.is_empty() {
        return names;
    }
    let mut read = Vec::new();
    for op in ops {
        parts_of(&mut op.clone(), &[], data, &mut |p| {
            if let Part::Slot(s) = p
                && let Some(v) = root_of(s, data)
            {
                read.push(v);
            }
        });
    }
    names.retain(|v| read.contains(v));
    names
}

/// The first statement of a tuple's write that holds the place; `None` where a statement behind it
/// is of another shape, so that a place may stand in it unseen.
pub(crate) fn first_write(ops: &[Value], data: &Data) -> Option<usize> {
    let names = place_names(ops, data);
    let mut first = None;
    for (i, op) in ops.iter().enumerate() {
        let other = matches!(op.unspan(), Value::Set(x, _) if !names.contains(x));
        if other {
            continue;
        }
        if parts_of(&mut op.clone(), &names, data, &mut |_| {}) {
            first = first.or(Some(i));
        } else if first.is_some() {
            return None;
        }
    }
    first
}

/// Gives `each` the parts of the tuple's write `ops`, in the order they stand.
fn each_part(ops: &mut [Value], data: &Data, each: &mut dyn FnMut(Part)) {
    let names = place_names(ops, data);
    for op in ops {
        parts_of(op, &names, data, each);
    }
}

/// Takes the values out of the tuple's write `ops`, in the order they stand ([`put_values`]).
pub(crate) fn take_values(ops: &mut [Value], data: &Data) -> Vec<Value> {
    let mut out = Vec::new();
    each_part(ops, data, &mut |p| {
        if let Part::Value(v) = p {
            out.push(std::mem::replace(v, Value::Null));
        }
    });
    out
}

/// Puts `values` back where [`take_values`] took them.
pub(crate) fn put_values(ops: &mut [Value], data: &Data, values: Vec<Value>) {
    let mut values = values.into_iter();
    each_part(ops, data, &mut |p| {
        if let Part::Value(v) = p
            && let Some(new) = values.next()
        {
            *v = new;
        }
    });
}

/// Gives `each` the places in the tuple's write `ops`.
pub(crate) fn each_slot(ops: &mut [Value], data: &Data, each: &mut dyn FnMut(&mut Value)) {
    each_part(ops, data, &mut |p| {
        if let Part::Slot(s) = p {
            each(s);
        }
    });
}

/// The places in the tuple's write `ops`, in the order they stand.
pub(crate) fn slots(ops: &[Value], data: &Data) -> Vec<Value> {
    let mut out = Vec::new();
    each_slot(&mut ops.to_vec(), data, &mut |s| out.push(s.clone()));
    out
}

/// The parser names the last index of a slot ahead of the block's writes (`Parser::hoist_index_arg`),
/// so ahead of the indices before it too.  Puts it back where each write reads the name, for the
/// indices to run in the order they stand; answers how many binds went.
pub(crate) fn index_in_place(ops: &mut Vec<Value>, first: usize, data: &Data) -> usize {
    let Some(Value::Set(name, index)) = ops.first().map(Value::unspan) else {
        return 0;
    };
    let (name, index) = (*name, index.as_ref().clone());
    let named = slots(&ops[first..], data)
        .first()
        .is_some_and(|s| s.any_node(&mut |n| matches!(n, Value::Var(v) if *v == name)));
    if first == 0 || !named {
        return 0;
    }
    each_slot(&mut ops[first..], data, &mut |s| {
        super::args::replace_name(s, name, &index, &mut false);
    });
    ops.remove(0);
    1
}
