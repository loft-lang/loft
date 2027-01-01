// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I84 — Coroutine runtime / yield codec

//! Layout-driven yield codec — the single source both ends of a native
//! coroutine's value channel derive from.
//!
//! A composite yield value (a tuple) is transported through the unified
//! `next_into(stores, &mut [i64])` channel as `T`'s slots flattened into
//! *transport* form: each scalar slot inline as one `i64`; each reference
//! slot as its full absolute `DbRef` packed across two `i64`s.  The producer
//! derives the flatten-walk from `T` directly; the consumer receives the same
//! kind list as extra `OpCoroutineNext` args (the interpreter ignores them — it reads only
//! `gen` + `value_size`).  Because *both* lists come from [`tuple_kinds`] over
//! the *same* `T`, the two ends agree by construction — no runtime shape tag,
//! no per-shape codec template.
//!
//! A text element rides as an owned `String` handed over in one slot ([`YieldSlot::Text`]),
//! which only the lazy channel can do: the eager loop-body buffer would hold strings nobody
//! releases if the generator is dropped undrained, so it refuses one.  A tuple with an
//! element that classifies into no slot (a nested tuple) returns `None` from [`tuple_kinds`],
//! and the legacy per-type channel cannot carry it either: that channel ends in an `as i64`
//! cast.  [`channel_tag`] answers [`CHANNEL_NONE`] for such a type so both ends refuse it
//! instead of emitting a cast rustc rejects (loft#1132).

use crate::data::{Block, Data, Type, Value};

/// One flattened transport slot of a yielded composite value.  Each variant
/// knows its transport width and is mapped to/from a small integer code so the
/// kind list can ride as `OpCoroutineNext` integer args.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum YieldSlot {
    /// 64-bit integer (every loft `integer`/`long` in arg/var context is `i64`).
    Int,
    /// `character` — native repr is `i32`.
    CharI32,
    /// `boolean` — native repr is `bool`.
    Bool,
    /// `float` — native repr is `f64`, transported as its `to_bits()` image.
    F64,
    /// `single` — native repr is `f32`, transported as its `to_bits()` image.
    F32,
    /// `routine` — native repr is `u32`.
    Routine,
    /// Any `DbRef`-repr type (reference / vector / sorted / hash / index /
    /// boxed-enum / iterator).  Two slots: the full absolute `DbRef`.
    Ref,
    /// `text` — the producer hands an owned `String` over as a boxed raw pointer, and the
    /// consumer takes it back exactly once (it reads each slot once per advance); `0` is
    /// the exhausted advance, which wrote nothing.  One slot.
    Text,
}

impl YieldSlot {
    /// Classify a yield-element type into its transport slot, or `None` for a
    /// kind the unified tuple buffer does not carry (`function`, nested tuple).
    /// `None` on any element causes [`tuple_kinds`] to return `None`.
    #[must_use]
    pub fn classify(tp: &Type) -> Option<YieldSlot> {
        match tp {
            Type::Integer(_) => Some(YieldSlot::Int),
            Type::Character | Type::Null => Some(YieldSlot::CharI32),
            Type::Boolean => Some(YieldSlot::Bool),
            Type::Float => Some(YieldSlot::F64),
            Type::Single => Some(YieldSlot::F32),
            Type::Routine(_) => Some(YieldSlot::Routine),
            Type::Text(_) => Some(YieldSlot::Text),
            // An iterator handle is not in the DbRef set — it is a coroutine state handle,
            // not a store handle — but it travels the same slot, so it stays named here.
            Type::Iterator(..) => Some(YieldSlot::Ref),
            // Every type carried as a `DbRef` takes the Ref slot.  Asked through
            // `data::is_dbref`, the declared home for @FR-Col-Store's store-backed set,
            // rather than restated — a short list routes a store handle down the scalar
            // path or refuses a valid tuple member (loft#1132).
            //
            // `parser/collections.rs` asks the same `is_dbref`.
            _ if crate::data::is_dbref(tp) => Some(YieldSlot::Ref),
            // A function is a (u32, DbRef) pair still served by the dedicated fn-ref
            // channel; a nested tuple would need recursion the walk does not yet do.
            _ => None,
        }
    }

    /// Number of `i64` transport slots this kind occupies.
    #[must_use]
    pub fn width(self) -> usize {
        match self {
            YieldSlot::Ref => 2,
            _ => 1,
        }
    }

    /// Small integer code for transmission as an `OpCoroutineNext` arg.
    #[must_use]
    pub fn code(self) -> i32 {
        match self {
            YieldSlot::Int => 0,
            YieldSlot::CharI32 => 1,
            YieldSlot::Bool => 2,
            YieldSlot::F64 => 3,
            YieldSlot::F32 => 4,
            YieldSlot::Routine => 5,
            YieldSlot::Ref => 6,
            YieldSlot::Text => 7,
        }
    }

    /// Inverse of [`code`](Self::code) — decode a transmitted arg back to its
    /// kind.  Unknown codes default to [`YieldSlot::Int`] (a plain `i64`
    /// passthrough) so a stale/garbled arg degrades to the identity slot
    /// rather than panicking codegen.
    #[must_use]
    pub fn from_code(code: i32) -> YieldSlot {
        match code {
            1 => YieldSlot::CharI32,
            2 => YieldSlot::Bool,
            3 => YieldSlot::F64,
            4 => YieldSlot::F32,
            5 => YieldSlot::Routine,
            6 => YieldSlot::Ref,
            7 => YieldSlot::Text,
            _ => YieldSlot::Int,
        }
    }
}

/// The flatten-walk for a yielded tuple, or `None` when `tp` is not a tuple or
/// contains an element [`YieldSlot::classify`] cannot transport.
///
/// Single values use dedicated per-type channels (`next_i64` / `next_dbref` /
/// `next_text`) and fn-refs use channel 2 (`(u32, DbRef)`).  Returning `Some`
/// here is the single decision shared by the producer's `is_tuple_into` and
/// the consumer's channel-1 selection, so they never diverge.
#[must_use]
pub fn tuple_kinds(tp: &Type) -> Option<Vec<YieldSlot>> {
    let Type::Tuple(elems) = tp else {
        return None;
    };
    if elems.is_empty() {
        return None;
    }
    elems.iter().map(YieldSlot::classify).collect()
}

/// The native value-transport channel tag for a coroutine yield of `tp`.
///
/// ONE home for this decision: every coroutine *consumer* — the for-loop
/// (`parser/collections.rs`), manual `next()` (`parser/control.rs`) — and the
/// native producer/consumer emitters dispatch on it, so they never diverge
/// (loft#401).  Packed into `value_size` as `(channel_tag << 8) | byte_size`;
/// the interpreter masks the tag off, native reads both bytes.
///   - `0` — default per-byte-size channel (`i64` / `i32` / `bool` / `text` / `DbRef`)
///   - `1` — unified `next_into` (tuple)        - `2` — unified `next_into` (fn-ref)
///   - `3` — `f64::from_bits` (float)           - `4` — `f32::from_bits` (single)
///   - `5` — enum-as-`u{8·byte_size}` (NON-nullable only; a nullable enum is a
///     DbRef, so it stays on channel 0 → `next_dbref`)
///
/// 3/4/5 exist because these types' Rust value differs from the i64 transport,
/// which `byte_size` alone cannot distinguish (8 = i64 or f64, 4 = i32 or f32,
/// 1 = bool or u8 enum).
#[must_use]
pub fn channel_tag(tp: &Type) -> i32 {
    if tuple_kinds(tp).is_some() {
        1
    } else if matches!(tp, Type::Function(..)) {
        2
    } else if matches!(tp, Type::Float) {
        3
    } else if matches!(tp, Type::Single) {
        4
    } else if matches!(tp, Type::Enum(_, false, _)) {
        // Non-nullable enum = the variant index as uN.  A NULLABLE enum is a
        // DbRef (same null repr as Reference), so it must NOT come here — it
        // falls through to channel 0 / next_dbref.
        5
    } else if channel_0_carries(tp) {
        0
    } else {
        CHANNEL_NONE
    }
}

/// [`channel_tag`] for a yield type `--native` has no transport for at all.
///
/// Distinct from the other tags because it is not a channel: it is the answer both ends
/// dispatch on to REFUSE — the producer emits `compile_error!` naming the type and
/// the alternative, while the consumer emits a diverging expression so only one diagnostic
/// surfaces.  The interpreter never sees it: it masks the tag off `value_size` and reads
/// only the byte size.
pub const CHANNEL_NONE: i32 = 6;

/// Does the default per-byte-size channel (tag `0`) carry a yield of `tp`?
///
/// Its arms are `text`, a `DbRef`-carried handle, and a SCALAR — everything else reaches
/// an `as i64` cast that requires a scalar-shaped value.  So the test is `data::is_scalar`
/// ([formal/types.md](../doc/claude/formal/types.md)'s scalar/heap split,
/// [formal/IMPLEMENTATIONS.md](../doc/claude/formal/IMPLEMENTATIONS.md) checklist #1)
/// widened by the two handle shapes.
///
/// A tuple [`tuple_kinds`] cannot classify (such as a nested tuple) must return `false`
/// here so `--native` refuses it cleanly rather than emitting an invalid `as i64` cast
/// (loft#1132).
fn channel_0_carries(tp: &Type) -> bool {
    // `@FR-N-Shape` — all three tests peel `base()` so `τ?` answers consistently across arms.
    matches!(tp.base(), Type::Text(_))
        || crate::data::is_dbref(tp.base())
        || crate::data::is_scalar(tp.base())
}

/// The transport slots an EAGER for-body buffer can hold for a yield of `tp`, or `None`
/// when it cannot hold one.
///
/// The eager collector runs the whole loop up front and reads the buffer afterwards, so it
/// may only hold values carried BY VALUE.  A store handle pushed once per iteration aliases
/// the work record the next iteration overwrites — the unsoundness of a struct or vector
/// carried in the loop body.  A tuple asks the same question
/// one level in: `(integer, integer)` packs into flat slots and is sound, while
/// `(integer, P)` carries a [`YieldSlot::Ref`] and is not.
#[must_use]
pub fn eager_tuple_kinds(tp: &Type) -> Option<Vec<YieldSlot>> {
    // A yielded fn-ref rides the eager buffer as the two `i64` images the lazy `next_into`
    // path already writes (`d_nr | store_nr << 32`, then `rec | pos << 32`), so the consumer's
    // channel-2 rebuild reads both paths alike.  Buffering the closure HANDLE is sound because
    // each yield builds a record of its own and hands it over (`@FR-G-Own`, loft#1676): no later
    // iteration rewrites a record an earlier slot names.
    if matches!(tp.base(), Type::Function(..)) {
        return Some(vec![YieldSlot::Int, YieldSlot::Int]);
    }
    // A text member is an owned string handed over once: buffered, the strings of a
    // generator dropped before it is drained would have nobody to release them.
    let kinds = tuple_kinds(tp)?;
    kinds
        .iter()
        .all(|k| !matches!(k, YieldSlot::Ref | YieldSlot::Text))
        .then_some(kinds)
}

/// The `OpCoroutineNext` operands for a yield type: the packed `value_size`
/// (channel tag in the high byte, byte size in the low) and the per-slot kind
/// codes a tuple channel carries as extra arguments.
///
/// One home, because the decision is made TWICE: once where a `for` over a
/// generator is lowered, and again per MONOMORPH, where a generic's
/// `iterator<T>` finally learns what `T` is (loft#1032).  A template bakes
/// these against the type VARIABLE — 12 bytes on the DbRef channel — and
/// substitution rewrites the loop variable's type without revisiting the
/// accessor it was paired with, so a scalar `T` read a 12-byte DbRef out of an
/// 8-byte slot and walked off the end of the store.  Deriving both ends from
/// this one function is what keeps the size and the channel from drifting apart
/// the way the producer and consumer lists already must not.
#[must_use]
pub fn next_operands(yield_tp: &Type) -> (i32, Vec<i32>) {
    let byte_size = i32::from(crate::variables::size(
        yield_tp,
        &crate::data::Context::Argument,
    ));
    let value_size = (channel_tag(yield_tp) << 8) | byte_size;
    let kinds = tuple_kinds(yield_tp)
        .map(|ks| ks.iter().map(|k| k.code()).collect())
        .unwrap_or_default();
    (value_size, kinds)
}

/// Total `i64` transport slots a kind list occupies (the `[i64; N]` buffer
/// size both ends allocate / write).
#[must_use]
pub fn slot_count(kinds: &[YieldSlot]) -> usize {
    kinds.iter().map(|k| k.width()).sum()
}

/// The static type of `v` where a handle is held: a variable, a field of a record (an
/// `OpGetDbRef` at a field's position) or an element of a vector (`OpGetVector`, whose
/// type is the element's) — `(G-Hold)`: a handle is a value in any of them.
#[must_use]
pub fn held_type(
    data: &Data,
    vars: &crate::variables::Function,
    stores: &crate::database::Stores,
    v: &Value,
) -> Option<Type> {
    let peel = |t: Type| match t {
        Type::RefVar(inner) | Type::Optional(inner) => *inner,
        t => t,
    };
    match v.unspan() {
        Value::Var(x) => Some(peel(vars.tp(*x).clone())),
        Value::TupleGet(x, i) => match vars.tp(*x).base() {
            Type::Tuple(elems) => elems.get(*i as usize).cloned(),
            _ => None,
        },
        Value::Call(d, args) => match (data.def(*d).name(), &args[..]) {
            ("OpGetVector", [vec, ..]) => match held_type(data, vars, stores, vec)?.base() {
                Type::Vector(elem, _) => Some((**elem).clone()),
                _ => None,
            },
            // A keyed lookup: the collection's record.
            ("OpGetRecord", [coll, ..]) => match held_type(data, vars, stores, coll)?.base() {
                Type::Hash(r, ..)
                | Type::Sorted(r, ..)
                | Type::Index(r, ..)
                | Type::Radix(r, ..)
                | Type::Trie(r, ..) => Some(Type::Reference(*r, crate::data::Deps::default())),
                _ => None,
            },
            ("OpGetDbRef" | "OpGetField", [rec, pos, ..]) => {
                let Value::Int(pos) = pos.unspan() else {
                    return None;
                };
                let tp = held_type(data, vars, stores, rec)?;
                match tp.base() {
                    Type::Reference(r, _) => {
                        let def = data.def(*r);
                        let known = def.known_type();
                        def.attributes()
                            .iter()
                            .find(|a| i32::from(stores.position(known, &a.name)) == *pos)
                            .map(|a| peel(a.typedef.clone()))
                    }
                    // A stored tuple: the member at that offset of its `__tuple<…>` record.
                    Type::Tuple(elems) => {
                        let at = crate::data::stored_tuple_offsets(data, stores, elems)?;
                        at.iter()
                            .position(|o| i32::from(*o) == *pos)
                            .map(|i| elems[i].clone())
                    }
                    // An element that is no record is the value at its start.
                    _ if *pos == 0 => Some(tp),
                    _ => None,
                }
            }
            _ => None,
        },
        _ => None,
    }
}

/// The item type a generator step (`g#next`, `OpCoroutineNext`) hands its consumer when that
/// is one store the consumer owns (`@FR-G-Own`): a record, a struct-enum or a vector.  The
/// step carries no type, so the item's is read from the place its cursor is held in.
#[must_use]
pub fn step_hands_over(
    data: &Data,
    vars: &crate::variables::Function,
    stores: &crate::database::Stores,
    v: &Value,
) -> Option<Type> {
    let Value::Call(d, args) = v.unspan() else {
        return None;
    };
    if (*d as usize) >= data.definitions.len() || data.def(*d).name() != "OpCoroutineNext" {
        return None;
    }
    let cursor = held_type(data, vars, stores, args.first()?)?;
    let Type::Iterator(item, ..) = cursor.base() else {
        return None;
    };
    (yield_handed_over(item) && !matches!(item.base(), Type::Tuple(_))).then(|| (**item).clone())
}

/// Is a yield of `tp` HANDED to the consumer (`@FR-G-Own`) —
/// a record, a struct-enum or a vector, which the generator yields in a store of its own, or a
/// tuple whose reference members are all such values?  A consumer that binds such a value OWNS
/// it.  A keyed collection is not handed over — it lives inline in its parent and has no store
/// of its own to hand — and neither is a tuple holding a tuple of references: the tuple literal
/// already copies a nested member itself, and a consumer's release walks top-level members
/// only, so a second copy here would be one nobody releases.  Their consumer binding stays a
/// borrow of the generator.
#[must_use]
pub fn yield_handed_over(tp: &Type) -> bool {
    let member = |e: &Type| {
        matches!(
            e.base(),
            Type::Reference(_, _) | Type::Enum(_, true, _) | Type::Vector(_, _)
        )
    };
    match tp.base() {
        Type::Tuple(elems) => {
            elems.iter().any(crate::data::holds_dbref)
                && elems
                    .iter()
                    .all(|e| !crate::data::holds_dbref(e) || member(e))
        }
        _ => member(tp),
    }
}

/// The compiler temps a `yield` of `val` HANDS to the consumer — `@FR-G-Own`.  What an advance produces is the consumer's, so the generator forgets
/// every temp that holds it, before it suspends: neither the generator's tail nor its
/// abandonment may then release what the consumer owns.
///
/// A yielded record reaches a temp two ways: a record built in place — a literal, or the copy
/// the parser makes of an existing value — ends in that temp, and a call fills the temp handed
/// to its hidden return buffer (`Definition::hidden_return_buffer_attr`).  Any other temp argument of that call is the
/// generator's own and stays with it.  A tuple hands over what each of its members does, and a
/// temp that views another temp's store hands over that owner too.  One home, asked by the interpreter's bytecode compiler
/// and by the native state machine, so the two cannot forget different temps.
#[must_use]
pub fn yield_handed_temps(data: &Data, def_nr: u32, val: &Value) -> Vec<u16> {
    let def = data.def(def_nr);
    let def_body = data.body(def_nr);
    // A yielded LAMBDA hands over its closure record too (loft#1676): the record holds the
    // copies of its captures (`Parser::yield_owned_closure`), so it is the consumer's from the
    // yield on, and a generator abandoned after it must not release it.  Asked here and not of
    // `yield_handed_over`, which gates the VALUE copy a fn-ref does not take.
    if !matches!(def.returned().base(), Type::Iterator(inner, ..)
        if yield_handed_over(inner) || matches!(inner.base(), Type::Function(..)))
    {
        return Vec::new();
    }
    let vars = def_body.variables();
    // A fn-ref temp holds a closure record in its handle half, so it is handed over too — the
    // `yield from` item a delegated lambda arrives in (loft#1676).  Each forgetting site writes
    // the null into that HALF (`Output::handed_place`, the interpreter's `+ 8`).
    let temp = |v: u16| {
        v < vars.count()
            && !vars.is_argument(v)
            && vars.is_compiler_generated(v)
            && (crate::data::is_dbref(vars.tp(v).base())
                || matches!(vars.tp(v).base(), Type::Function(..)))
    };
    let mut out = Vec::new();
    handed_temps(data, val, &temp, &mut out);
    // A temp can be a VIEW of the temp that owns the store — a vector's handle is a field of
    // its `__vdb_N` record — and handing the view over leaves the owner holding the store.
    let mut i = 0;
    while i < out.len() {
        for d in vars.tp(out[i]).depend() {
            if temp(d) && !out.contains(&d) {
                out.push(d);
            }
        }
        i += 1;
    }
    out
}

/// The members a `tuple_unbox` block yields.  In a loop the scope pass puts the release of the
/// record the temp held before around the bind and behind the tuple, so the tuple need not be the
/// block's last statement, nor the bind its first.
fn unboxed_members(bl: &Block) -> Option<&Vec<Value>> {
    bl.operators.iter().rev().find_map(|op| match op.unspan() {
        Value::Tuple(items) => Some(items),
        _ => None,
    })
}

/// The temp of a `tuple_unbox` block that holds the record a call answered, and how many members
/// take that record's store along: the views of the record (`OpGetField`) among the yielded
/// members.  One that was moved into a store of its own (`Parser::yield_members_apart`) takes
/// nothing along, so a record with no viewing member stays the generator's.
fn unboxed_answer(data: &Data, bl: &Block) -> Option<(u16, usize)> {
    fn reads(v: &Value, w: u16) -> bool {
        v.any_node(&mut |n| matches!(n, Value::Var(v) if *v == w))
    }
    fn views(data: &Data, items: &[Value], w: u16) -> usize {
        items
            .iter()
            .map(|i| match i.unspan() {
                Value::Tuple(inner) => views(data, inner, w),
                Value::Call(d, args) => usize::from(
                    data.def(*d).name() == "OpGetField"
                        && args.first().is_some_and(|a| reads(a, w)),
                ),
                _ => 0,
            })
            .sum()
    }
    let items = unboxed_members(bl)?;
    bl.operators.iter().find_map(|op| match op.unspan() {
        Value::Set(w, rhs)
            if matches!(rhs.unspan(), Value::Call(..) | Value::CallRef(..))
                && items.iter().any(|i| reads(i, *w)) =>
        {
            Some((*w, views(data, items, *w)))
        }
        _ => None,
    })
}

/// The record that two or more members of a yielded tuple take along.  The consumer releases each
/// member by itself (`@FR-G-Own`), so that record would be released once for each of them
/// (`@FR-H-FreeTwice`).  The store records ask this; the parser leaves one such member.
#[must_use]
pub fn shared_by_members(data: &Data, val: &Value) -> Option<u16> {
    match val.unspan() {
        Value::Block(bl) if bl.name == "tuple_unbox" => {
            unboxed_answer(data, bl).and_then(|(w, views)| (views > 1).then_some(w))
        }
        _ => None,
    }
}

/// The record a `yield` of `val` leaves with the generator after every member with a store moved
/// out of it: its members' hooks are the consumer's to run (`@FR-H-DropOnce`), and the generator
/// releases the store alone.
#[must_use]
pub fn emptied_by_yield(data: &Data, val: &Value) -> Option<u16> {
    let Value::Block(bl) = val.unspan() else {
        return None;
    };
    if bl.name != "tuple_unbox" {
        return None;
    }
    unboxed_answer(data, bl).and_then(|(w, views)| (views == 0).then_some(w))
}

/// The walk behind [`yield_handed_temps`]: the value's tail, and each member of a tuple.
fn handed_temps(data: &Data, val: &Value, temp: &impl Fn(u16) -> bool, out: &mut Vec<u16>) {
    // A yielded lambda's closure build: the record hands over the copies it adopted as well
    // (loft#1676) — each `OpSetDbRef(record, pos, copy)` fill, whose own store the dependency
    // pass in `yield_handed_temps` then adds.  Abandoning the generator released them
    // otherwise, and a kept lambda read a store the next allocation reused.
    if let Value::Block(bl) = val.unspan()
        && bl.name == "fn_ref_with_closure"
        && let Some(Value::FnRef(_, w, _)) = bl.operators.last().map(Value::unspan)
    {
        let set_dbref = data.def_nr("OpSetDbRef");
        for op in &bl.operators {
            if let Value::Call(d, args) = op.unspan()
                && *d == set_dbref
                && matches!(args.first().map(Value::unspan), Some(Value::Var(r)) if r == w)
                && let Some(Value::Var(c)) = args.get(2).map(Value::unspan)
                && temp(*c)
                && !out.contains(c)
            {
                out.push(*c);
            }
        }
    }
    // A tuple UNBOXED from a call's record (`{#tuple_unbox __ref_N = mk(…); (__ref_N.0, …)}`):
    // the members are reads of that record, and the consumer's copy of a record member frees
    // the record's store — the work-ref's.  Left with the generator, the work-ref released it
    // again at the end, by then another store's slot (`@FR-H-FreeTwice`).
    // `LOFT_NO_UNBOX_YIELD_HANDOVER=1` keeps it.
    if let Value::Block(bl) = val.unspan()
        && bl.name == "tuple_unbox"
        && let Some((w, 1..)) = unboxed_answer(data, bl)
        && temp(w)
        && !out.contains(&w)
        && !crate::keys::unbox_yield_handover_off()
    {
        out.push(w);
    }
    if let Value::Block(bl) = val.unspan()
        && bl.name == "tuple_unbox"
        && let Some(items) = unboxed_members(bl)
    {
        for item in items {
            handed_temps(data, item, temp, out);
        }
        return;
    }
    let mut tail = val.unspan();
    while let Value::Block(bl) = tail {
        let Some(last) = bl.operators.last() else {
            return;
        };
        tail = last.unspan();
    }
    match tail {
        Value::Var(v) if temp(*v) => out.push(*v),
        // The fn-ref spelling: its second field is the closure record's work var.
        Value::FnRef(_, w, _) if *w != u16::MAX && temp(*w) => out.push(*w),
        // By position, not by name: a function that builds a list names the buffer after it.
        // `LOFT_NO_YIELD_LIST_BUFFER=1` hands over the buffers called `__retbuf` alone.
        Value::Call(d, args) => {
            let def = data.def(*d);
            if let Some(at) = def.hidden_return_buffer_attr()
                && let Some(Value::Var(v)) = args.get(at).map(Value::unspan)
                && temp(*v)
                && (def.attributes()[at].label().starts_with("__retbuf")
                    || !crate::env_once!(std::env::var_os("LOFT_NO_YIELD_LIST_BUFFER").is_some()))
            {
                out.push(*v);
            }
        }
        Value::Tuple(items) => {
            for item in items {
                handed_temps(data, item, temp, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_tag_distinguishes_float_kinds_from_same_size_scalars() {
        // #401 — float/single get their own native channels (`from_bits`); the
        // other scalars must stay on channel 0.  This is exactly the distinction
        // `byte_size` alone cannot make (8 = i64 or f64, 1 = bool or u8 enum).
        assert_eq!(channel_tag(&Type::Float), 3);
        assert_eq!(channel_tag(&Type::Single), 4);
        assert_eq!(channel_tag(&Type::Boolean), 0);
        assert_eq!(channel_tag(&Type::Character), 0);
    }
}
