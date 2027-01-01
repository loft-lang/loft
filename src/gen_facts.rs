// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I84 — Coroutine runtime / yield codec: a generator's frame facts, for the interpreter and the run image

//! What a generator's definition says about its frame, read once here for both readers: the
//! interpreter's coroutine operators (`State::coroutine_create` … `free_coroutine`) and the run
//! image, which carries the same facts so the loft runner can run a generator without the
//! definitions (@PLN91, `ir_store::save_run_image`).
//!
//! Every offset is a byte offset into the frame: the argument region first (each argument at
//! its `Context::Argument` size stepped to the stack's unit, as the call pushed it), then the
//! locals at their stack slots.

use crate::data::{Context, Definition, Type};
use crate::variables::size as var_size;

/// Where each argument starts in the argument region, with its type — the walk
/// `serialise_text_args` and `hold_arg_stores` both make.
fn arg_offsets(def: &Definition) -> Vec<(u32, &Type)> {
    let mut out = Vec::new();
    let mut byte_offset: u32 = 0;
    for attr in def.attributes() {
        out.push((byte_offset, &attr.typedef));
        // @FR-G-Arg-Share — the stepped width: a 12-byte reference takes 16 on the stack, so
        // what follows it starts 4 bytes later than its size says.
        byte_offset += crate::variables::aligned_stack_step(u32::from(var_size(
            &attr.typedef,
            &Context::Argument,
        )));
    }
    out
}

/// The text arguments (a `Str` view each), which a created frame copies into texts of its own:
/// the caller's text may be gone before the generator first runs.
#[must_use]
pub fn text_arg_offsets(def: &Definition) -> Vec<u32> {
    arg_offsets(def)
        .into_iter()
        .filter(|(_, tp)| matches!(tp.base(), Type::Text(_)))
        .map(|(off, _)| off)
        .collect()
}

/// The reference arguments, whose stores the frame holds for its life (`@FR-G-Arg-Rebind`).
#[must_use]
pub fn ref_arg_offsets(def: &Definition) -> Vec<u32> {
    arg_offsets(def)
        .into_iter()
        .filter(|(_, tp)| crate::data::is_dbref(tp.base()))
        .map(|(off, _)| off)
        .collect()
}

/// The size of the locals region — past the arguments and the return slot, each at its
/// stepped width as `scopes.rs` lays them — which the first resume zeroes, so a local never
/// written reads back empty when an abandoned frame is released.
#[must_use]
pub fn zone2_size(def_body: &crate::data::Body) -> usize {
    let vars = &def_body.variables();
    let step = |s: u16| crate::variables::aligned_stack_step(u32::from(s)) as u16;
    let local_start: u16 = vars
        .arguments()
        .iter()
        .map(|&a| step(var_size(vars.tp(a), &Context::Argument)))
        .sum::<u16>()
        .saturating_add(step(4));
    let mut top: u16 = local_start;
    for v in 0..vars.count() {
        if vars.is_argument(v) {
            continue;
        }
        let slot = vars.stack(v);
        if slot == u16::MAX {
            continue;
        }
        let sz = vars.size(v, &Context::Variable);
        top = top.max(slot.saturating_add(sz));
    }
    top.saturating_sub(local_start) as usize
}

/// The slots of the texts an abandoned suspended frame releases: the text locals, and the text
/// members of a tuple local that owns them (`@FR-T-Record`), in nested tuples too.
#[must_use]
pub fn text_local_slots(def_body: &crate::data::Body) -> Vec<u16> {
    let vars = &def_body.variables();
    let mut out: Vec<u16> = Vec::new();
    for v in (0..vars.count()).filter(|&v| !vars.is_argument(v) && vars.stack(v) != u16::MAX) {
        match vars.tp(v).base() {
            Type::Text(_) => out.push(vars.stack(v)),
            Type::Tuple(elems) if vars.tuple_owns_text(v) && !stop_own_slot_off() => {
                member_texts(elems, vars.stack(v), &mut out);
            }
            _ => {}
        }
    }
    out
}

/// The slots of the texts of a tuple at `at` that owns them.
fn member_texts(elems: &[Type], at: u16, out: &mut Vec<u16>) {
    let offsets = crate::data::element_stack_offsets_in(elems, true);
    for (e, off) in elems.iter().zip(offsets) {
        let slot = at + off as u16;
        match e.base() {
            Type::Text(_) => out.push(slot),
            Type::Tuple(inner) => member_texts(inner, slot, out),
            _ => {}
        }
    }
}

/// Is `def` a generator: a function whose frame a consumer may stop before its end?
#[must_use]
pub fn is_generator(def: &Definition) -> bool {
    matches!(def.returned().base(), Type::Iterator(..))
}

/// `LOFT_NO_STOP_OWN_SLOT=1`: the locals a stop releases share their slots as any other's.
#[must_use]
pub fn stop_own_slot_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_STOP_OWN_SLOT").is_some())
}

/// `@FR-G-Hold`, `@FR-H-FreeTwice` — the locals of a generator whose slot is theirs for the whole
/// frame: those a stop reads to release a store, a closure or a tuple's text.  The stop does not
/// know which blocks have ended, so a slot that served two locals would be read as the wrong one.
#[must_use]
pub fn stopped_slots(data: &crate::data::Data, d: u32) -> Vec<u16> {
    if !is_generator(data.def(d)) || stop_own_slot_off() {
        return Vec::new();
    }
    let def_body = data.body(d);
    let vars = &def_body.variables();
    let mut out = owned_store_locals(data, def_body);
    out.extend(stopped_members(data, def_body).into_iter().map(|(v, _)| v));
    out.extend(stopped_fn_locals(data, def_body));
    out.extend((0..vars.count()).filter(|&v| {
        let mut texts = Vec::new();
        if let Type::Tuple(elems) = vars.tp(v).base()
            && vars.tuple_owns_text(v)
        {
            member_texts(elems, 0, &mut texts);
        }
        !texts.is_empty()
    }));
    out.sort_unstable();
    out.dedup();
    out
}

/// The locals whose stores an abandoned suspended frame frees: a heap local or an iterator that
/// owns its store.  An argument is the caller's — except a generator handle, which the frame
/// holds (`@FR-G-Hold`, loft#1708); a local a closure record adopted is the record's to release
/// (`@FR-L-CapOwn`, loft#1676).  And a local the body's own end frees (`OpFreeRef(v)`) is the
/// frame's whatever its flags say: a captured one a closure built in a loop only borrows, a
/// `__lift_N` holding the store a call minted when its buffer was null.  A stopped frame that
/// left them out left them allocated (P17-D8).
///
/// `@FR-H-FreeTwice` — a local whose block holds no `yield` has ended wherever the frame can
/// stop: its scope's end released it, or handed its store on (`x = g#next ?? break` reads the
/// step into a `_ncr_N` and hands it to `x`), and what its slot still names is another's or
/// gone.  `LOFT_NO_STOP_ENDED_LOCALS=1` releases such a local too.
#[must_use]
pub fn owned_store_locals(data: &crate::data::Data, def_body: &crate::data::Body) -> Vec<u16> {
    use crate::data::Value;
    let vars = &def_body.variables();
    let by_body = !crate::env_once!(std::env::var_os("LOFT_NO_STOPPED_FRAME_CASCADE").is_some());
    let free_ref = data.def_nr("OpFreeRef");
    // What the body releases each local with: `Some(true)` a plain `OpFreeRef`, `Some(false)`
    // only a guarded one (`OpFreeRefIfDistinct`, `…OrHandUp`, …), `None` nothing.
    let mut released: std::collections::HashMap<u16, bool> = std::collections::HashMap::new();
    def_body.code().walk(&mut |n| {
        if let Value::Call(d, args) = n
            && let Some(Value::Var(x)) = args.first().map(Value::unspan)
            && data.def(*d).name().starts_with("OpFreeRef")
        {
            let plain = *d == free_ref && args.len() == 1;
            let e = released.entry(*x).or_insert(false);
            *e = *e || plain;
        }
    });
    let by_scope = !crate::env_once!(std::env::var_os("LOFT_NO_STOP_ENDED_LOCALS").is_some());
    let mut stops: std::collections::HashMap<u16, bool> = std::collections::HashMap::new();
    if by_scope {
        yields_by_scope(def_body.code(), &mut stops);
    }
    let handed = handed_to_members(data, def_body);
    (0..vars.count())
        .filter(|&v| {
            if (!vars.is_argument(v) && stops.get(&vars.scope(v)) == Some(&false))
                || handed.contains(&v)
            {
                return false;
            }
            let tp = vars.tp(v);
            // `@FR-N-Shape` — a `τ?` local holds its store as a `τ` one does.
            let heap = crate::data::is_dbref(tp.base()) || matches!(tp.base(), Type::Iterator(..));
            let flagged = vars.owns_store(v) && !vars.is_captured(v);
            if vars.is_argument(v) {
                return matches!(tp.base(), Type::Iterator(..)) && heap && flagged;
            }
            heap && if by_body {
                // The frame's end releases it: a store a closure record adopted is that
                // record's cascade's, which `stopped_cascade` runs.
                match released.get(&v) {
                    Some(true) => true,
                    Some(false) => flagged,
                    None => false,
                }
            } else {
                flagged
            }
        })
        .collect()
}

/// `(H-Drop)` at a stopped frame — the drop routine a local of [`owned_store_locals`] runs
/// before its store is freed: the one the body itself runs on it (a type's hook or its
/// `OpDropAll` cascade, called with the local alone), as its scope's end would.  A closure
/// record's cascade releases the captures it adopted (`@FR-L-CapOwn`), which
/// [`owned_store_locals`] leaves out for that reason; freeing the record's store alone left
/// them allocated (P17-D8).  Read from the body, not from the type: a return buffer's end is
/// a plain free, its value's hook run where that value was discarded or bound.  `None` where
/// the body runs none on it — the skip-capable `OpDropAllExcept` included, whose skip only
/// its own site knows.  `LOFT_NO_STOPPED_FRAME_CASCADE=1` answers `None` throughout.
#[must_use]
pub fn stopped_cascade(
    data: &crate::data::Data,
    def_body: &crate::data::Body,
    v: u16,
) -> Option<u32> {
    cascade_on(data, def_body, v, None)
}

/// [`stopped_cascade`] of a member of a tuple local ([`stopped_members`]).
#[must_use]
pub fn stopped_member_cascade(
    data: &crate::data::Data,
    def_body: &crate::data::Body,
    (v, member): (u16, u16),
) -> Option<u32> {
    cascade_on(data, def_body, v, Some(member))
}

fn cascade_on(
    data: &crate::data::Data,
    def_body: &crate::data::Body,
    v: u16,
    member: Option<u16>,
) -> Option<u32> {
    use crate::data::Value;
    let named = match member {
        Some(i) => Value::TupleGet(v, i),
        None => Value::Var(v),
    };
    if crate::env_once!(std::env::var_os("LOFT_NO_STOPPED_FRAME_CASCADE").is_some()) {
        return None;
    }
    // What the stop reads is null where the local has ended, its drop run, before the stop, and
    // the local's slot is its own ([`stopped_slots`]), so the routine runs on what is still held.
    let scope = def_body.variables().scope(v);
    if stop_own_slot_off() && !every_yield_inside(def_body.code(), scope, false) {
        return None;
    }
    let mut found = None;
    def_body.code().walk(&mut |n| {
        if found.is_none()
            && let Value::Call(d, args) = n
            && let [a] = args.as_slice()
            && *a.unspan() == named
            && data.is_drop_function(*d)
            && !data.def(*d).name().ends_with("_OpDropAllExcept")
        {
            found = Some(*d);
        }
    });
    found
}

/// `@FR-G-Hold`, `@FR-T-Record` — the members of tuple locals whose stores an abandoned
/// suspended frame frees, as (local, member): those the body's own end releases plainly
/// (`OpFreeRef(t.0)`), by the same reading as [`owned_store_locals`].  One it releases only after
/// asking for a witness is left out: a stopped frame cannot ask.  So is one whose type names
/// what it may view: bound from a call's buffer on one line and a literal on another, it is
/// released by the reference that holds the store.  `LOFT_NO_STOP_TUPLE_MEMBERS=1`
/// answers none.
#[must_use]
pub fn stopped_members(data: &crate::data::Data, def_body: &crate::data::Body) -> Vec<(u16, u16)> {
    use crate::data::Value;
    let vars = &def_body.variables();
    // @FR-O-Proxy asks free
    let owns = |v: u16, i: u16| {
        !vars.is_argument(v)
            && matches!(vars.tp(v).base(), Type::Tuple(elems)
                if elems.get(usize::from(i)).is_some_and(|e| e.depend().is_empty()))
    };
    let tuple = |v: u16| matches!(vars.tp(v).base(), Type::Tuple(_));
    if crate::env_once!(std::env::var_os("LOFT_NO_STOP_TUPLE_MEMBERS").is_some())
        || !(0..vars.count()).any(tuple)
    {
        return Vec::new();
    }
    let free_ref = data.def_nr("OpFreeRef");
    let mut stops: std::collections::HashMap<u16, bool> = std::collections::HashMap::new();
    yields_by_scope(def_body.code(), &mut stops);
    let mut out: Vec<(u16, u16)> = Vec::new();
    def_body.code().walk(&mut |n| {
        if let Value::Call(d, args) = n
            && *d == free_ref
            && let [a] = args.as_slice()
            && let Value::TupleGet(v, i) = a.unspan()
            && owns(*v, *i)
            && stops.get(&vars.scope(*v)) != Some(&false)
            && !out.contains(&(*v, *i))
        {
            out.push((*v, *i));
        }
    });
    out.sort_unstable();
    out
}

/// `@FR-H-Move` — the work references whose store a tuple's member took over: `t = (R { … }, 3)`
/// builds the record in a reference of its own, and the member is its owner from the bind on
/// (the body releases `t.0` and nulls the reference beside it).  Released at a stop by both
/// names, the store ended twice.
fn handed_to_members(data: &crate::data::Data, def_body: &crate::data::Body) -> Vec<u16> {
    use crate::data::Value;
    let members = stopped_members(data, def_body);
    let mut out: Vec<u16> = Vec::new();
    if members.is_empty() {
        return out;
    }
    def_body.code().walk(&mut |n| {
        if let Value::Set(v, val) = n
            && let Value::Tuple(items) = val.tail().unspan()
        {
            for (i, item) in (0u16..).zip(items) {
                if members.contains(&(*v, i))
                    && let Value::Var(w) = item.tail().unspan()
                    && !out.contains(w)
                {
                    out.push(*w);
                }
            }
        }
    });
    out
}

/// `@FR-G-Call` — the fn locals whose closure an abandoned suspended frame releases: those the
/// body's own end releases plainly (`OpDropFnRef(f); OpFreeRef(f)`), by the same reading as
/// [`owned_store_locals`].  One the body releases only after asking whether another name holds
/// its closure is left out: a stopped frame cannot ask, and the closure stays allocated.  A rebind
/// that compares the closure it displaces with the new one (`__fkeep_N = f; f = …`) asks about `f`
/// alone: the kept one is null again wherever the frame stops, and `f` stays in.
/// `LOFT_NO_STOP_FN_LOCALS=1` answers none, `LOFT_NO_STOP_REBOUND_FN=1` leaves such a local out.
#[must_use]
pub fn stopped_fn_locals(data: &crate::data::Data, def_body: &crate::data::Body) -> Vec<u16> {
    use crate::data::Value;
    let vars = &def_body.variables();
    let is_fn = |v: u16| !vars.is_argument(v) && matches!(vars.tp(v).base(), Type::Function(..));
    if crate::env_once!(std::env::var_os("LOFT_NO_STOP_FN_LOCALS").is_some())
        || !(0..vars.count()).any(is_fn)
    {
        return Vec::new();
    }
    let free_ref = data.def_nr("OpFreeRef");
    let distinct = data.def_nr("OpDistinctStore");
    let detach = data.def_nr("OpFnRefDetachShared");
    let mut released: Vec<u16> = Vec::new();
    let mut asked: Vec<u16> = Vec::new();
    // What each rebind's displaced closure was the closure of.
    let mut displaced: std::collections::HashMap<u16, u16> = std::collections::HashMap::new();
    if !crate::env_once!(std::env::var_os("LOFT_NO_STOP_REBOUND_FN").is_some()) {
        def_body.code().walk(&mut |n| {
            if let Value::Set(k, v) = n
                && let Value::Var(v) = v.unspan()
                && vars.is_compiler_generated(*k)
                && vars.name(*k).starts_with("__fkeep_")
            {
                displaced.insert(*k, *v);
            }
        });
    }
    def_body.code().walk(&mut |n| {
        let Value::Call(d, args) = n else { return };
        if *d == free_ref {
            if let Some(Value::Var(v)) = args.first().map(Value::unspan) {
                released.push(*v);
            }
        } else if *d == distinct || *d == detach {
            let mut of: Vec<u16> = Vec::new();
            for a in args {
                a.walk(&mut |m| {
                    if let Value::Var(v) = m {
                        of.push(displaced.get(v).copied().unwrap_or(*v));
                    }
                });
            }
            let itself = of.len() == 2 && of[0] == of[1];
            if !itself {
                asked.append(&mut of);
            }
        }
    });
    let mut stops: std::collections::HashMap<u16, bool> = std::collections::HashMap::new();
    yields_by_scope(def_body.code(), &mut stops);
    (0..vars.count())
        .filter(|&v| {
            is_fn(v)
                && released.contains(&v)
                && !asked.contains(&v)
                && stops.get(&vars.scope(v)) != Some(&false)
        })
        .collect()
}

/// Per block scope under `code`, whether a `yield` lies inside it; answers the same for `code`.
/// A scope no block carries (one flattened into its parent) is not in the map.
fn yields_by_scope(
    code: &crate::data::Value,
    out: &mut std::collections::HashMap<u16, bool>,
) -> bool {
    use crate::data::Value;
    let code = code.unspan();
    let mut any = matches!(code, Value::Yield(_));
    match code {
        Value::Block(bl) | Value::Loop(bl) => {
            for op in &bl.operators {
                any |= yields_by_scope(op, out);
            }
            *out.entry(bl.scope).or_insert(false) |= any;
        }
        _ => code.for_each_child(&mut |c| any |= yields_by_scope(c, out)),
    }
    any
}

/// Does every `yield` under `code` lie inside a block of scope `scope` (`inside`: already
/// within one)?  A yield is a node with no scope of its own; any other node passes its
/// children the same answer, so a yield none of whose enclosing blocks is `scope` is found.
fn every_yield_inside(code: &crate::data::Value, scope: u16, inside: bool) -> bool {
    use crate::data::Value;
    let code = code.unspan();
    match code {
        Value::Yield(_) if !inside => false,
        Value::Block(bl) | Value::Loop(bl) => {
            let inside = inside || bl.scope == scope;
            bl.operators
                .iter()
                .all(|op| every_yield_inside(op, scope, inside))
        }
        _ => {
            let mut all = true;
            code.for_each_child(&mut |c| all = all && every_yield_inside(c, scope, inside));
            all
        }
    }
}

/// The slots of [`stopped_stores`]: what the interpreter reads out of a suspended frame.
#[must_use]
pub fn owned_store_local_slots(data: &crate::data::Data, def_body: &crate::data::Body) -> Vec<u16> {
    stopped_stores(data, def_body)
        .into_iter()
        .map(|(slot, _)| slot)
        .collect()
}

/// Each store a suspended frame owns, as its slot and the drop routine that runs ahead of its
/// free: the locals of [`owned_store_locals`], then the tuple members of [`stopped_members`].
#[must_use]
pub fn stopped_stores(
    data: &crate::data::Data,
    def_body: &crate::data::Body,
) -> Vec<(u16, Option<u32>)> {
    let vars = &def_body.variables();
    let mut out: Vec<(u16, Option<u32>)> = owned_store_local_vars(data, def_body)
        .into_iter()
        .map(|(v, slot)| (slot, stopped_cascade(data, def_body, v)))
        .collect();
    for (v, i) in stopped_members(data, def_body) {
        if let Type::Tuple(elems) = vars.tp(v).base()
            && vars.stack(v) != u16::MAX
        {
            let offsets = crate::data::element_stack_offsets_in(elems, vars.tuple_owns_text(v));
            let at = vars.stack(v) + offsets[usize::from(i)] as u16;
            out.push((at, stopped_member_cascade(data, def_body, (v, i))));
        }
    }
    out
}

/// [`owned_store_locals`] with each one's slot.
fn owned_store_local_vars(
    data: &crate::data::Data,
    def_body: &crate::data::Body,
) -> Vec<(u16, u16)> {
    let vars = &def_body.variables();
    owned_store_locals(data, def_body)
        .into_iter()
        .map(|v| (v, vars.stack(v)))
        .filter(|&(_, slot)| slot != u16::MAX)
        .collect()
}

/// `@FR-H-FreeTwice` — what a generator frame stopped before its end releases, in order: each
/// of [`owned_store_locals`], as `(v, Some(w))` where `v` may name its witness `w`'s store
/// (freed only where it names another), else `(v, None)` (freed plainly).  The pairs come
/// first, before the witness's own release nulls it.
///
/// `v` may name `w`'s store where the body says so: a guard `OpFreeRefIfDistinct(v, w)`, or a
/// bind that can hand `v` the store `w` holds — `v = f(…, w)`, a call building its answer in
/// the buffer it is handed last, or `v = {…; w}`, a construction into a reuse buffer.  Read
/// from the binds and not from the guards alone: `opt::buffer_guards` removes the guard where
/// `v` IS the buffer (@PLN239 P4 S1), and a release that then freed `v` plainly freed `w`'s
/// store twice (1586's `built1586` left after one value).  A pair whose two never share a store
/// costs one comparison.  The one answer the C writer's release (`c::body::generator`) and the
/// store records' stop at a yield (`store_records`) both read; `LOFT_C_PLAIN_ABANDON_FREE=1`
/// frees each plainly, the cure off.
#[must_use]
pub fn stopped_frame_release(data: &crate::data::Data, d: u32) -> Vec<(u16, Option<u16>)> {
    use crate::data::Value;
    let def_body = data.body(d);
    let owned = owned_store_locals(data, def_body);
    let mut pairs: Vec<(u16, u16)> = Vec::new();
    if !crate::env_once!(std::env::var_os("LOFT_C_PLAIN_ABANDON_FREE").is_some()) {
        let if_distinct = data.def_nr("OpFreeRefIfDistinct");
        let mut add = |v: u16, w: u16| {
            if v != w && owned.contains(&v) && owned.contains(&w) && !pairs.contains(&(v, w)) {
                pairs.push((v, w));
            }
        };
        def_body.code().walk(&mut |n| match n {
            Value::Call(op, args) if *op == if_distinct => {
                if let [a, w] = args.as_slice()
                    && let (Value::Var(a), Value::Var(w)) = (a.unspan(), w.unspan())
                {
                    add(*a, *w);
                }
            }
            Value::Set(v, val) => match val.tail().unspan() {
                Value::Var(w) => add(*v, *w),
                Value::Call(_, args) => {
                    if let Some(Value::Var(w)) = args.last().map(Value::unspan) {
                        add(*v, *w);
                    }
                }
                _ => {}
            },
            _ => {}
        });
    }
    let mut out: Vec<(u16, Option<u16>)> = Vec::new();
    for &(a, w) in &pairs {
        if !out.iter().any(|(v, _)| *v == a) {
            out.push((a, Some(w)));
        }
    }
    for v in owned {
        if !out.iter().any(|(x, _)| *x == v) {
            out.push((v, None));
        }
    }
    out
}

/// The tuple a generator yields, when one of its elements is a reference: those elements are
/// nulled in the null value an exhausted generator answers.
#[must_use]
pub fn yield_tuple(def: &Definition) -> Option<Vec<Type>> {
    match def.returned().base() {
        Type::Iterator(inner, ..) => match inner.base() {
            Type::Tuple(elems)
                if elems.iter().any(|e| {
                    crate::data::holds_dbref(e) || crate::data::is_dbref_slot(e.base())
                }) =>
            {
                Some(elems.clone())
            }
            _ => None,
        },
        _ => None,
    }
}

/// The offsets, from the value's start, of the reference elements of a yielded tuple, nested
/// tuples included — where `State::coroutine_return` writes the null reference.
#[must_use]
pub fn tuple_ref_offsets(elems: &[Type]) -> Vec<u32> {
    let mut out = Vec::new();
    tuple_refs_at(elems, 0, &mut out);
    out
}

fn tuple_refs_at(elems: &[Type], base: u32, out: &mut Vec<u32>) {
    let offsets = crate::data::element_stack_offsets(elems);
    for (elm, off) in elems.iter().zip(offsets) {
        let at = base + off as u32;
        match elm.base() {
            Type::Tuple(inner) => tuple_refs_at(inner, at, out),
            t if crate::data::is_dbref_slot(t) => out.push(at),
            _ => {}
        }
    }
}
