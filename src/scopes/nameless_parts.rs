// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! loft#3055, `@FR-L-CapOwn` — a captured local that views a part of a value nothing names
//! (`v = made(i).items`).
//!
//! A closure owns what it captured, and what it captured here is a place inside a value: the
//! record would release the whole value through the part, without the hooks of the rest, or hold a
//! store the statement fills again on the next pass.

use crate::data::{Data, Type, Value};
use crate::database::Stores;
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::use_analysis::{is_projection_op, projected_source};

/// What a closure does with a captured local that views a part of a value nothing names.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Nameless {
    /// A call's answer: a closure built once takes the value over whole.
    Answer,
    /// Any other value the statement makes, whose store the frame may fill again or release: the
    /// closure takes a copy of the part.
    Made,
    /// Releasing the value runs a `drop` the closure would not run.
    Drops,
}

/// The locals bound to a part of a value nothing names: `v = made(i).items`,
/// `v = O { items: … }.items`, `v = (a(i) ?? made(i)).items`.
pub(super) fn parts_of_nameless(
    code: &Value,
    data: &Data,
    stores: &Stores,
) -> HashMap<u16, Nameless> {
    let mut out: HashMap<u16, Nameless> = HashMap::default();
    code.walk(&mut |n| {
        if let Value::Set(v, rhs) = n
            && let Some(source) = projected_source(data, rhs, true)
            && let Some(whole) = made_here(source, rhs, data, &mut HashSet::default())
        {
            let answer = answered(source, data);
            let drops = match rest_drops(rhs, whole, data, stores) {
                (drops, _) if answer => drops,
                _ => data.type_owns_droppable_anywhere(whole),
            };
            let kind = match (drops, answer) {
                (true, _) => Nameless::Drops,
                (_, true) => Nameless::Answer,
                _ => Nameless::Made,
            };
            let held = out.entry(*v).or_insert(kind);
            *held = kind.max(*held);
        }
    });
    out
}

/// Is `source` a call, as it stands or bound to a temporary of the frame's for the read?
fn answered(source: &Value, data: &Data) -> bool {
    let value = match source.unspan() {
        Value::Block(bl) => match bl.operators.as_slice() {
            [bind, held] => match (bind.unspan(), held.unspan()) {
                (Value::Set(t, rhs), Value::Var(h)) if t == h => rhs.unspan(),
                _ => return false,
            },
            _ => return false,
        },
        other => other,
    };
    matches!(value, Value::Call(d, _) if !data.def(*d).is_operator())
}

/// The type of the value `n` makes in statement `whole`, on some path; `None` where every path
/// reads one that has a name or is the caller's.
/// Fallback (`None`): any other node is no value of the statement's own, and the bind stays as
/// the rules for a named one leave it.
fn made_here<'a>(
    n: &'a Value,
    whole: &'a Value,
    data: &'a Data,
    seen: &mut HashSet<u16>,
) -> Option<&'a Type> {
    match n.unspan() {
        Value::Block(bl) if matches!(bl.name, "Object" | "Vector") => Some(&bl.result),
        Value::Block(bl) => made_here(bl.operators.last()?, whole, data, seen),
        Value::If(_, a, b) => {
            made_here(a, whole, data, seen).or_else(|| made_here(b, whole, data, seen))
        }
        // A temporary of the statement's: what it was bound to in it.
        Value::Var(t) if seen.insert(*t) => {
            let mut binds = Vec::new();
            whole.walk(&mut |n| {
                if let Value::Set(v, rhs) = n
                    && v == t
                {
                    binds.push(&**rhs);
                }
            });
            binds
                .into_iter()
                .find_map(|rhs| made_here(rhs, whole, data, seen))
        }
        n @ Value::Call(d, _) => {
            if let Some(source) = projected_source(data, n, true) {
                return made_here(source, whole, data, seen);
            }
            let def = data.def(*d);
            (!def.is_operator() && data.loft_defined(*d) && !def.returns_borrowed_view())
                .then(|| def.returned())
        }
        _ => None,
    }
}

/// Does releasing a value of type `whole` run a `drop` outside the part `place` reads of it?
/// Answers the type of the part as well.
/// Fallback: a step that names no field reads one of several elements, and the others run theirs.
fn rest_drops(place: &Value, whole: &Type, data: &Data, stores: &Stores) -> (bool, Type) {
    let Value::Call(d, args) = place.unspan() else {
        return (false, whole.clone());
    };
    if !is_projection_op(data, *d) {
        return (false, whole.clone());
    }
    let (above, held) = rest_drops(&args[0], whole, data, stores);
    if let Type::Reference(s, _) = held.base()
        && data.def(*d).name() == "OpGetField"
        && let Some(Value::Int(at)) = args.get(1).map(Value::unspan)
    {
        let def = data.def(*s);
        let mut part = None;
        let mut drops = above || data.drop_hook_nr(*s) != u32::MAX;
        for (a, attr) in def.attributes().iter().enumerate() {
            if i32::from(stores.position(def.known_type(), &data.attr_name(*s, a))) == *at {
                part = Some(attr.typedef.clone());
            } else {
                drops |= data.type_owns_droppable_anywhere(&attr.typedef);
            }
        }
        if let Some(part) = part {
            return (drops, part);
        }
    }
    let one = held.base().content();
    (above || data.type_owns_droppable_anywhere(&held), one)
}
