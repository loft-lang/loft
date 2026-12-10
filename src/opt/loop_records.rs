// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I64 — Bytecode compiler (IR to bytecode): the analyses every backend asks

//! `@FR-R-LoopRecord` — the record locals a loop builds afresh on every pass, which a rewrite
//! may build once and refill: asked by the IR pass `ctor_literal` and by the native generator.

use crate::data::{Data, DefType, Type, Value};
use crate::database::Stores;
use crate::ir_shape::call_named;
use std::collections::{HashMap, HashSet};

/// The scalar in-place setters (@PLN157 P4a): each writes one fixed-width value through
/// an address it is GIVEN — the `set_*` family in `Store` — and cannot resize, insert,
/// remove or re-key anything.  No record moves and no collection's length changes, so
/// every hoisted [`crate::vector::VecHeader`] stays valid across one, aliased or not: an
/// in-place write moves nothing, so there is nothing an alias could observe stale.
/// (Hoisted scalar VALUES would be a different question — offset-keyed invalidation —
/// but this pass hoists headers only.)  Deliberately scalar-only: `OpSetRef`/`OpSetDbRef`
/// hand records to owners, `OpSetText` re-allocates, `OpSetKeyed` re-keys — excluded,
/// and the allow-list doctrine holds: an op missing here costs the hoist, never
/// correctness.
/// Enforces `@FR-R-InPlace` (formal/rewrites.md): the allow-list of fixed-width scalar sets.
pub const IN_PLACE_SET_OPS: [&str; 12] = [
    "OpSetBoolean",
    "OpSetInt",
    "OpSetInt4",
    "OpSetInt4Raw",
    "OpSetCharacter",
    "OpSetSingle",
    "OpSetFloat",
    "OpSetByte",
    "OpSetByteNullable",
    "OpSetShort",
    "OpSetShortRaw",
    "OpSetEnum",
];

/// `@FR-R-InPlace` — is this call a fixed-width scalar set through an existing address: one of
/// [`IN_PLACE_SET_OPS`], except an `OpSetInt4` whose slot is no 4-byte number.  The same op
/// zeroes a COLLECTION field's header in place — a record literal primes `v: []` with
/// `OpSetInt4(<record>, <pos>, 0)` — which changes that vector's length, so a header or push
/// handle a loop holds goes stale (loft#2569: `for i in 0..3 { b.inner = Vf { v: [], n: i };
/// b.inner.v += [i] }` answered `[]` on both compiled backends).  The slot is read from the
/// receiver's record type; one this cannot type stays a writer, the allow-list's direction.
pub fn in_place_set(
    data: &Data,
    stores: Option<&Stores>,
    name: &str,
    args: &[Value],
    vars: Option<&crate::variables::Function>,
) -> bool {
    IN_PLACE_SET_OPS.contains(&name)
        && (name != "OpSetInt4"
            || int4_slot_is_number(data, stores, args, vars)
            || buffer_pool_record(args, vars))
}

/// The setter nodes of `node` whose receiver is a record an EARLIER statement of the same
/// statement list created — `v = OpNewRecord(…)` (an element minted into any collection),
/// `v = OpPlaceRecord(…)` (a record placed in a host's store) or `OpDatabase(v, …)` (a store
/// claimed for `v`, a loop buffer's mint among them) — reached as the variable or through
/// `OpGetField`.  Such a set writes a record younger than anything a loop derived in its
/// prelude, so whatever its slot holds — a literal priming `v: []` included — it stales no
/// header (`@FR-R-InPlace`).  The creation itself is judged by the gate on its own: one the
/// gate does not admit declines the loop whatever this answers.  Only siblings count: a
/// creation in one branch never vouches for a set in another, and a later `Set` of the
/// variable from anything else ends its window.
#[must_use]
pub(crate) fn sets_into_new_records(node: &Value, data: &Data) -> HashSet<*const Value> {
    let mut out = HashSet::new();
    node.any_node(&mut |n| {
        let ops: &[Value] = match n.unspan() {
            Value::Block(bl) | Value::Loop(bl) => &bl.operators,
            Value::Insert(ls) => ls,
            _ => return false,
        };
        let mut young: HashSet<u16> = HashSet::new();
        for op in ops {
            match op.unspan() {
                Value::Set(v, rhs) => {
                    if call_named(rhs, data, "OpNewRecord").is_some()
                        || call_named(rhs, data, "OpPlaceRecord").is_some()
                    {
                        young.insert(*v);
                    } else {
                        young.remove(v);
                    }
                }
                Value::Call(d, args)
                    if (*d as usize) < data.definitions.len()
                        && IN_PLACE_SET_OPS.contains(&data.def(*d).name())
                        && args.first().is_some_and(|t| {
                            crate::opt::body_writes::fresh_rooted(t, data, &young)
                        }) =>
                {
                    out.insert(std::ptr::from_ref(op.unspan()));
                }
                Value::Call(d, args)
                    if (*d as usize) < data.definitions.len()
                        && matches!(data.def(*d).name(), "OpDatabase" | "OpDatabaseNP") =>
                {
                    if let Some(Value::Var(v)) = args.first().map(Value::unspan) {
                        young.insert(*v);
                    }
                }
                _ => {}
            }
        }
        false
    });
    out
}

/// Is the set's receiver a record-buffer pool's own record (`@FR-O-LazyBuffer`)?  The pool's
/// mint only ever takes a FRESH store from the null sentinel and primes its collection field
/// right after, so that priming writes a record no header was derived from.
fn buffer_pool_record(args: &[Value], vars: Option<&crate::variables::Function>) -> bool {
    matches!(args.first().map(Value::unspan), Some(Value::Var(b))
        if vars.is_some_and(|vs| *b < vs.count() && vs.is_lazy_buffer(*b)))
}

/// Does `OpSetInt4(rec, pos, _)` write a 4-byte NUMBER field (`Parts::Int` / `IntRaw`)?
fn int4_slot_is_number(
    data: &Data,
    stores: Option<&Stores>,
    args: &[Value],
    vars: Option<&crate::variables::Function>,
) -> bool {
    let Some(st) = stores else { return false };
    let (Some(rec), Some(Value::Int(pos))) = (
        args.first().map(Value::unspan),
        args.get(1).map(Value::unspan),
    ) else {
        return false;
    };
    // An element of a vector of numbers IS the slot: `e.eg_surf[i] = v` on a `vector<i32?>`
    // writes the element's four bytes, and a number element is no collection header.
    if scalar_element(data, st, rec, vars) {
        return *pos == 0;
    }
    let Some(tp) = record_known_type(data, st, rec, vars) else {
        return false;
    };
    let fields = match st.types.get(usize::from(tp)).map(|t| &t.parts) {
        Some(crate::database::Parts::Struct(f) | crate::database::Parts::EnumValue(_, f)) => f,
        _ => return false,
    };
    fields
        .iter()
        .find(|f| i32::from(f.position) == *pos)
        .is_some_and(|f| {
            matches!(
                st.types.get(usize::from(f.content)).map(|t| &t.parts),
                Some(crate::database::Parts::Int(..) | crate::database::Parts::IntRaw(..))
            )
        })
}

/// Is `rec` an element of a vector whose elements are numbers — a `Var` vector of a scalar
/// type, or a field whose schema type is a vector of `Parts::Int` / `IntRaw`?  Any other
/// shape answers no and goes on to [`record_known_type`], which only ever declines more.
fn scalar_element(
    data: &Data,
    st: &Stores,
    rec: &Value,
    vars: Option<&crate::variables::Function>,
) -> bool {
    let Value::Call(op, ops) = rec.unspan() else {
        return false;
    };
    if (*op as usize) >= data.definitions.len()
        || !matches!(data.def(*op).name(), "OpGetVector" | "OpVectorRef")
    {
        return false;
    }
    match ops.first().map(Value::unspan) {
        Some(Value::Var(var)) => vars
            .is_some_and(|vs| matches!(vs.tp(*var).base(), Type::Vector(elm, _) if is_scalar(elm))),
        Some(Value::Call(field, field_ops))
            if (*field as usize) < data.definitions.len()
                && data.def(*field).name() == "OpGetField" =>
        {
            let Some(Value::Int(tp)) = field_ops.get(2).map(Value::unspan) else {
                return false;
            };
            let Some(crate::database::Parts::Vector(elm)) = usize::try_from(*tp)
                .ok()
                .and_then(|nr| st.types.get(nr))
                .map(|ty| &ty.parts)
            else {
                return false;
            };
            matches!(
                st.types.get(usize::from(*elm)).map(|ty| &ty.parts),
                Some(crate::database::Parts::Int(..) | crate::database::Parts::IntRaw(..))
            )
        }
        _ => false,
    }
}

/// The schema type of the record `rec` addresses: a field read names it (`OpGetField`'s
/// type operand), an element read takes its vector's element, a variable its declared type.
fn record_known_type(
    data: &Data,
    st: &Stores,
    rec: &Value,
    vars: Option<&crate::variables::Function>,
) -> Option<u16> {
    match rec.unspan() {
        Value::Var(v) => crate::opt::writes::plain_record_type(data, vars?.tp(*v)),
        Value::Call(op, ops) if (*op as usize) < data.definitions.len() => {
            match data.def(*op).name() {
                "OpGetField" => match ops.get(2).map(Value::unspan) {
                    Some(Value::Int(tp)) => u16::try_from(*tp).ok(),
                    _ => None,
                },
                "OpGetVector" | "OpVectorRef" => match ops.first()?.unspan() {
                    Value::Var(var) => {
                        let Type::Vector(elm, _) = vars?.tp(*var).base() else {
                            return None;
                        };
                        crate::opt::writes::plain_record_type(data, elm)
                    }
                    Value::Call(field, field_ops)
                        if (*field as usize) < data.definitions.len()
                            && data.def(*field).name() == "OpGetField" =>
                    {
                        let Some(Value::Int(tp)) = field_ops.get(2).map(Value::unspan) else {
                            return None;
                        };
                        match st.types.get(usize::try_from(*tp).ok()?).map(|ty| &ty.parts) {
                            Some(
                                crate::database::Parts::Vector(elm)
                                | crate::database::Parts::Array(elm),
                            ) => Some(*elm),
                            _ => None,
                        }
                    }
                    _ => None,
                },
                _ => None,
            }
        }
        _ => None,
    }
}

/// The typed field getters whose value is a plain `Copy` scalar in the emitted Rust — the
/// reads @PLN157 P4c may hoist.  Each `#rust` template answers its kind's null sentinel at
/// `rec == 0` and a typed load otherwise, and the prelude evaluates that SAME template
/// once, so the hoisted local holds exactly what a per-iteration read would; nothing here
/// needs a per-kind table.  Reference, text and field-address getters stay out — a `DbRef`
/// or a `Str` is a view, not a value.
pub const SCALAR_GETTERS: [&str; 14] = [
    "OpGetInt",
    "OpGetInt4",
    "OpGetInt4Raw",
    "OpGetInt4Full",
    "OpGetShort",
    "OpGetShortRaw",
    "OpGetShortFull",
    "OpGetByte",
    "OpGetByteNullable",
    "OpGetSingle",
    "OpGetFloat",
    "OpGetBoolean",
    "OpGetCharacter",
    "OpGetEnum",
];

/// A record type with no heap in it: [`crate::data::all_scalar_record`], kept here under its
/// old name for the callers in this layer.
pub(crate) use crate::data::all_scalar_record;

/// True for the types that cannot name a store. Anything else — a reference, a collection,
/// text, a tuple, an iterator, an unresolved type — counts as one that can.
pub(crate) fn is_scalar(tp: &Type) -> bool {
    matches!(
        tp.base(),
        Type::Integer(_)
            | Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Enum(_, false, _)
    )
}

/// `@FR-R-CompleteWrite` — do the statements FOLLOWING index `at` in `ops` cover every field
/// position of `tp` with contiguous `OpSet*`s on `target` (@PLN157 § V-y)?  Coverage is by BYTE OFFSET
/// against the schema's field list, the variant tag included (its field sits at
/// position 0 and the literal's `OpSetEnum` writes it), and by WIDTH: a write narrower than
/// its field ([`set_width`] against the field type's size) leaves the field's other bytes to
/// the prefill.  A field the run never reaches
/// — a nested struct arriving by `OpCopyRecord`, a vector field bound by an append —
/// leaves the group incomplete, and the prefill stays: the check can only DECLINE the
/// elision, never miscompile it.  A struct-ENUM element is covered where the group writes
/// every field position of every variant (`variant_union`): whichever variant the literal
/// builds, no byte a variant's field reads is left to the prefill.
#[expect(clippy::too_many_lines)]
pub(crate) fn group_covers_type(
    ops: &[Value],
    at: usize,
    target: u16,
    tp: u16,
    data: &Data,
    stores: &Stores,
    fresh: &HashMap<usize, u16>,
) -> bool {
    if (tp as usize) >= stores.types.len() {
        return false;
    }
    let union;
    let fields: &[crate::database::Field] = match &stores.types[tp as usize].parts {
        crate::database::Parts::Struct(f) | crate::database::Parts::EnumValue(_, f) => f,
        crate::database::Parts::Enum(variants) => match variant_union(stores, variants) {
            Some(u) => {
                union = u;
                &union
            }
            None => return false,
        },
        _ => return false,
    };
    if fields.is_empty() {
        return false;
    }
    // Field position → the bytes a write there stored.  A field is covered only by a write as
    // wide as the field: the parser primes an inline struct-ENUM field with a 4-byte
    // `OpSetInt4(e, pos, 0)`, and the variant's out-of-line child slot past those four bytes is
    // READ by the `OpSetChildRec` that fills it — an elided prefill handed it a garbage record
    // number to release.
    let mut written: HashMap<u16, u16> = HashMap::new();
    // An inline record field written member by member: field position → member position → the
    // bytes written there.
    let mut members: HashMap<u16, HashMap<u16, u16>> = HashMap::new();
    let mut stop: Option<&Value> = None;
    for stmt in ops.iter().skip(at) {
        match stmt.unspan() {
            Value::Line(_) => {}
            // A bind of another variable whose value never names the record — the value a
            // later set stores, `__lift = f(…)` — reads nothing the prefill would write.
            Value::Set(x, rhs)
                if *x != target
                    && !rhs.any_node(&mut |n| matches!(n, Value::Var(u) if *u == target)) => {}
            // The declaration's own bind (`v = OpGetField(target, 0, tp)`) interleaves
            // a VECTOR store's group between the OpDatabase and the length reset — a
            // member that covers nothing.  (The collection-field prefill is ONE u32
            // zero at the field position, exactly the group's `OpSetInt4`'s width, so
            // admitting the shape is width-equal, not width-blind.)
            Value::Set(_, x)
                if matches!(x.unspan(), Value::Call(d, cargs)
                    if (*d as usize) < data.definitions.len()
                        && data.def(*d).name() == "OpGetField"
                        && matches!(cargs.first().map(Value::unspan),
                            Some(Value::Var(u)) if *u == target)) => {}
            // A WHOLE-record copy into the element (`self.items += [p]`, `p` a value of the
            // element type delivered field by field) writes every field: it covers the type
            // when the element owns no heap.  A heap-owning element is covered too when the
            // copy is flagged FRESH (`keys::COPY_FRESH_DEST`) for this very type: such a copy
            // never reads its destination — no `remove_claims`, then `copy_block` over every
            // byte and fresh handles from `copy_claims`, or every byte zeroed for a null
            // source (`Stores::copy_null_into`) — so the prefill's zeroed handles are read by
            // nothing.  Unflagged, the copy releases what the destination holds, and only the
            // prefill makes that nothing.
            Value::Call(d, args)
                if (*d as usize) < data.definitions.len()
                    && data.def(*d).name() == "OpCopyRecord"
                    && matches!(args.get(1).map(Value::unspan), Some(Value::Var(w)) if *w == target) =>
            {
                return whole_copy_covers(args, tp, stores);
            }
            // `@FR-R-ValueRecord`'s copy out of a NULLABLE carrier (`value_record`, `vr_copy`):
            // `if <present> { the tuple's fields, set one by one } else <whole copy>` — the
            // present arm covers when its own statements do, the absent arm by the whole-copy
            // rule above, so either way every byte is written.  The test names no field of
            // `target`.
            Value::If(cond, then, els)
                if !cond.any_node(&mut |n| matches!(n, Value::Var(u) if *u == target))
                    && let Some(cargs) = call_named(els, data, "OpCopyRecord")
                    && matches!(cargs.get(1).map(Value::unspan), Some(Value::Var(w)) if *w == target)
                    && let Value::Block(b) = then.unspan() =>
            {
                return whole_copy_covers(cargs, tp, stores)
                    && group_covers_type(&b.operators, 0, target, tp, data, stores, fresh);
            }
            // The same `vr_copy` aimed at one of the element's FIELDS (`e.prev = p`, `p` a
            // nullable value record): `if <present> { each member set through
            // `OpGetField(target, off)` } else <copy into that field>`.  The present arm covers
            // the field when its sets write every member of the field's type; the absent arm
            // when the copy is the field-copy arm's below — FRESH, of the field's own type — so
            // either way the field is written whole and the scan goes on past it.
            Value::If(cond, then, els)
                if !cond.any_node(&mut |n| matches!(n, Value::Var(u) if *u == target))
                    && let Some(cargs) = call_named(els, data, "OpCopyRecord")
                    && let Some(f) =
                        cargs.get(1).and_then(|a| call_named(a, data, "OpGetField"))
                    && matches!(f.first().map(Value::unspan), Some(Value::Var(w)) if *w == target)
                    && let Value::Block(b) = then.unspan() =>
            {
                let Some(off) = vr_field_copy_covers(
                    &b.operators,
                    cargs,
                    f,
                    target,
                    fields,
                    data,
                    stores,
                    fresh,
                ) else {
                    stop = Some(stmt);
                    break;
                };
                note_write(&mut written, off, u16::MAX);
            }
            // A record copy into one of the element's FIELDS writes that field whole: its
            // null arm writes the field's default (`CompleteWrites::fresh_fields`, the same
            // scan's members), a present source every byte.  A field type that owns heap is
            // covered only by a FRESH copy, for the reason the whole-record arm gives.
            Value::Call(d, args)
                if (*d as usize) < data.definitions.len()
                    && data.def(*d).name() == "OpCopyRecord"
                    && let Some(f) =
                        args.get(1).and_then(|a| call_named(a, data, "OpGetField"))
                    && matches!(f.first().map(Value::unspan), Some(Value::Var(w)) if *w == target) =>
            {
                let (Some(Value::Int(off)), Some(Value::Int(n))) =
                    (f.get(1).map(Value::unspan), args.get(2).map(Value::unspan))
                else {
                    stop = Some(stmt);
                    break;
                };
                let (Ok(off), Ok(n)) = (u16::try_from(*off), u16::try_from(*n)) else {
                    stop = Some(stmt);
                    break;
                };
                let sub = n & crate::keys::COPY_TP_MASK;
                let field = fields.iter().find(|fd| fd.position == off);
                if field.is_none_or(|fd| fd.content != sub)
                    || (n & crate::keys::COPY_FRESH_DEST == 0
                        && !fresh.contains_key(&(args.as_ptr() as usize)))
                    || (stores.owns_heap(sub) && n & crate::keys::COPY_FRESH_DEST == 0)
                {
                    stop = Some(stmt);
                    break;
                }
                // The copy writes the field whole: its type is the field's.
                note_write(&mut written, off, u16::MAX);
            }
            Value::Call(d, args) if (*d as usize) < data.definitions.len() => {
                let name = data.def(*d).name();
                if name.starts_with("OpSet")
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(w)) if *w == target)
                    && let Some(Value::Int(off)) = args.get(1).map(Value::unspan)
                    && let Ok(off) = u16::try_from(*off)
                {
                    note_write(&mut written, off, set_width(name));
                } else if name.starts_with("OpSet")
                    && let Some(f) = args.first().and_then(|a| call_named(a, data, "OpGetField"))
                    && matches!(f.first().map(Value::unspan), Some(Value::Var(w)) if *w == target)
                    && let Some(Value::Int(off)) = f.get(1).map(Value::unspan)
                    && let Ok(off) = u16::try_from(*off)
                    && let Some(Value::Int(m)) = args.get(1).map(Value::unspan)
                    && let Ok(m) = u16::try_from(*m)
                {
                    note_write(members.entry(off).or_default(), m, set_width(name));
                } else {
                    stop = Some(stmt);
                    break;
                }
            }
            _ => {
                stop = Some(stmt);
                break;
            }
        }
    }
    let whole = |w: &HashMap<u16, u16>, f: &crate::database::Field| {
        w.get(&f.position)
            .is_some_and(|n| *n >= stores.size(f.content))
    };
    let covered = |f: &crate::database::Field| {
        whole(&written, f)
            || leaves_written(stores, &written, f.position, f.content)
            || members.get(&f.position).is_some_and(|m| {
                let sub = f.content as usize;
                sub < stores.types.len()
                    && matches!(&stores.types[sub].parts,
                        crate::database::Parts::Struct(sf)
                            if !sf.is_empty() && sf.iter().all(|x| whole(m, x)))
            })
    };
    let all = fields.iter().all(covered);
    // `LOFT_TRACE_COMPLETE_WRITE=1`: a group that leaves a field to the prefill names it, and
    // the statement its scan stopped at.
    if !all && std::env::var("LOFT_TRACE_COMPLETE_WRITE").is_ok_and(|v| v != "0") {
        let missing: Vec<&str> = fields
            .iter()
            .filter(|f| !covered(f))
            .map(|f| f.name.as_str())
            .collect();
        let mut at_stmt = stop.map_or_else(|| "the block's end".to_string(), |v| format!("{v:?}"));
        at_stmt.truncate(300);
        eprintln!(
            "complete-write: type {} leaves {missing:?} to the prefill; stopped at {at_stmt}",
            stores.types[tp as usize].name
        );
    }
    all
}

/// Does a whole-record copy (`OpCopyRecord(src, target, n)`) write every field of `tp`?  It
/// does for an element that owns no heap; a heap-owning one only when the copy is flagged
/// FRESH for this very type (the reason is at the whole-record arm of [`group_covers_type`]).
fn whole_copy_covers(args: &[Value], tp: u16, stores: &Stores) -> bool {
    let fresh_same_type = matches!(args.get(2).map(Value::unspan),
        Some(Value::Int(n)) if u16::try_from(*n).is_ok_and(|n|
            n & crate::keys::COPY_FRESH_DEST != 0
                && n & crate::keys::COPY_TP_MASK == tp));
    fresh_same_type || !stores.owns_heap(tp)
}

/// Is the INLINE record `tp` at byte `base` written whole by `w`'s flat writes — each of its
/// fields written at `base + position` as wide as the field, or itself an inline record whose
/// fields are?  The IR's value records spell a nested record's fields at their flat offsets
/// (`OpSetFloat(e, 8, …)` for `pos.y`), which no top-level field position names.
fn leaves_written(stores: &Stores, w: &HashMap<u16, u16>, base: u16, tp: u16) -> bool {
    let Some(crate::database::Parts::Struct(fields)) =
        stores.types.get(tp as usize).map(|t| &t.parts)
    else {
        return false;
    };
    !fields.is_empty()
        && fields.iter().all(|f| {
            let at = base.saturating_add(f.position);
            w.get(&at).is_some_and(|n| *n >= stores.size(f.content))
                || leaves_written(stores, w, at, f.content)
        })
}

/// `@FR-R-CompleteWrite`'s field arm for a `vr_copy` (`group_covers_type`): the field offset
/// when the absent arm's copy (`cargs`, into `OpGetField(target, off)` as `f` spells it) is a
/// fresh copy of the field's own type — flagged, or one the literal builds (`fresh`), and
/// flagged where the type owns heap, as for a bare field copy — and the present arm's every
/// statement sets a member of that same field, together writing every member as wide as it
/// is.  `None` for any other shape: the scan stops there and the prefill stays.
#[expect(
    clippy::too_many_arguments,
    reason = "the scan's own state, passed down rather than rebuilt"
)]
fn vr_field_copy_covers(
    present: &[Value],
    cargs: &[Value],
    f: &[Value],
    target: u16,
    fields: &[crate::database::Field],
    data: &Data,
    stores: &Stores,
    fresh: &HashMap<usize, u16>,
) -> Option<u16> {
    let off = u16::try_from(match f.get(1).map(Value::unspan) {
        Some(Value::Int(o)) => *o,
        _ => return None,
    })
    .ok()?;
    let n = u16::try_from(match cargs.get(2).map(Value::unspan) {
        Some(Value::Int(n)) => *n,
        _ => return None,
    })
    .ok()?;
    let sub = n & crate::keys::COPY_TP_MASK;
    let flagged = n & crate::keys::COPY_FRESH_DEST != 0;
    let field = fields.iter().find(|fd| fd.position == off)?;
    if field.content != sub
        || (!flagged && !fresh.contains_key(&(cargs.as_ptr() as usize)))
        || (stores.owns_heap(sub) && !flagged)
    {
        return None;
    }
    let mut members: HashMap<u16, u16> = HashMap::new();
    for stmt in present {
        if matches!(stmt.unspan(), Value::Line(_)) {
            continue;
        }
        let Value::Call(d, args) = stmt.unspan() else {
            return None;
        };
        let name = data.def(*d).name();
        let sf = args
            .first()
            .and_then(|a| call_named(a, data, "OpGetField"))?;
        if !name.starts_with("OpSet")
            || !matches!(sf.first().map(Value::unspan), Some(Value::Var(w)) if *w == target)
            || !matches!(sf.get(1).map(Value::unspan), Some(Value::Int(o)) if i64::from(*o) == i64::from(off))
        {
            return None;
        }
        let Some(Value::Int(m)) = args.get(1).map(Value::unspan) else {
            return None;
        };
        note_write(&mut members, u16::try_from(*m).ok()?, set_width(name));
    }
    let crate::database::Parts::Struct(sub_fields) = &stores.types.get(sub as usize)?.parts else {
        return None;
    };
    (!sub_fields.is_empty()
        && sub_fields.iter().all(|x| {
            members
                .get(&x.position)
                .is_some_and(|w| *w >= stores.size(x.content))
        }))
    .then_some(off)
}

/// Record a write of `width` bytes at `pos`, keeping the widest write seen there.
fn note_write(w: &mut HashMap<u16, u16>, pos: u16, width: u16) {
    let at = w.entry(pos).or_default();
    *at = (*at).max(width);
}

/// `@FR-R-CompleteWrite` — the bytes a field write `OpSet*(rec, pos, …)` stores at `pos`, as
/// each operator's `#rust` template in `default/01_code.loft` writes them.  An operator this
/// does not size answers 0: it covers no field, so the group keeps the prefill — a missing
/// row costs the elision, never correctness.
fn set_width(name: &str) -> u16 {
    match name {
        "OpSetBoolean" | "OpSetByte" | "OpSetByteNullable" | "OpSetEnum" => 1,
        "OpSetShort" | "OpSetShortRaw" => 2,
        "OpSetInt4" | "OpSetInt4Raw" | "OpSetSingle" | "OpSetCharacter" | "OpSetText"
        | "OpSetTextReplace" | "OpSetRef" => 4,
        "OpSetInt" | "OpSetFloat" => 8,
        "OpSetDbRef" => 12,
        _ => 0,
    }
}

/// `@FR-R-CompleteWrite`'s struct-enum condition: the fields of every variant of a struct-enum,
/// one per position — the positions a covering
/// group must write — or `None` where two variants put fields of different widths at one
/// position (a write of the narrower would leave bytes of the wider to the prefill).
fn variant_union(
    stores: &Stores,
    variants: &[(u16, String)],
) -> Option<Vec<crate::database::Field>> {
    let mut out: Vec<crate::database::Field> = Vec::new();
    for (vt, _) in variants {
        let Some(crate::database::Parts::EnumValue(_, fields)) =
            stores.types.get(*vt as usize).map(|t| &t.parts)
        else {
            continue;
        };
        for f in fields {
            match out.iter().find(|u| u.position == f.position) {
                Some(u) if stores.size(u.content) != stores.size(f.content) => return None,
                Some(_) => {}
                None => out.push(f.clone()),
            }
        }
    }
    Some(out)
}

pub(crate) fn refillable_plain(stores: &Stores, tp: u16) -> bool {
    let Some(t) = stores.types.get(tp as usize) else {
        return false;
    };
    let crate::database::Parts::Struct(fields) = &t.parts else {
        return false;
    };
    !fields.is_empty()
        && fields.iter().all(|f| {
            !stores.owns_heap(f.content)
                || matches!(stores.types.get(f.content as usize).map(|c| &c.parts),
                    Some(crate::database::Parts::Vector(e)) if !stores.owns_heap(*e))
        })
}

/// The type `buf`'s mint names in `def_nr` — the first `OpDatabase(buf, tp)` found.
pub fn mint_type_of(data: &Data, def_nr: u32, buf: u16) -> Option<u16> {
    let mut tp = None;
    data.def(def_nr).code().any_node(&mut |n| {
        if let Some([b, Value::Int(t)]) = call_named(n, data, "OpDatabase")
            && is_var(b, buf)
        {
            tp = u16::try_from(*t).ok();
        }
        tp.is_some()
    });
    tp
}

pub(crate) fn is_var(v: &Value, var: u16) -> bool {
    matches!(v.unspan(), Value::Var(x) if *x == var)
}

/// `@FR-B-Copy` / `@FR-O-Borrow` / `@FR-R-LoopRecord` — does `Set(dst, rhs)` bind `dst` to a
/// loft call's answer in a store of `dst`'s OWN (`FirstArm::holds_own_store`), so that even
/// when the callee's return borrows an argument `v`, the bind copies into `dst` before the
/// statement ends and leaves no live borrow of `v`?
fn call_bind_owns_store(
    data: &Data,
    def_nr: u32,
    vars: &crate::variables::Function,
    non_null_sets: &HashMap<u16, usize>,
    dst: u16,
    rhs: &Value,
) -> bool {
    let Value::Call(g, _) = rhs.unspan() else {
        return false;
    };
    if (*g as usize) >= data.definitions.len() {
        return false;
    }
    let callee = data.def(*g);
    let native = matches!(callee.code(), Value::Null) || !callee.rust().is_empty();
    !native
        && !callee.returned_ref
        && !vars.is_argument(dst)
        && !vars.is_captured(dst)
        && !vars.is_view_elided(dst)
        && vars.owner_witness(dst).is_none()
        && non_null_sets.get(&dst) == Some(&1)
        && crate::bind_lowering::first_arm(data, def_nr, vars, dst, rhs).holds_own_store()
}

/// `@FR-R-LoopRecord` — one admitted loop record: the loop that owns the reuse and the body
/// block that declares the local (whose `Set(v, null)` and end-of-body `OpFreeRef(v)` the
/// emitter drops).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoopRecord {
    /// The `Loop` block's scope: the local is declared at its prelude and freed after it.
    pub loop_scope: u16,
    /// The block whose direct `Set(v, null)` declares the local per iteration.
    pub decl_block: u16,
    /// The REFILL clause: a record whose vector fields hold no-heap elements.  Its per-pass
    /// mint keeps the store as it stands (`OpDatabaseRefill`) and each literal zero of a
    /// vector field empties that vector in place, so the vectors keep their records.
    pub refill: bool,
}

/// [`loop_records`]' answer: the admitted locals, and the literal zeros of the refill-clause
/// records' vector fields (by node address).
#[derive(Default)]
pub struct LoopRecords {
    pub recs: HashMap<u16, LoopRecord>,
    pub field_zeros: HashSet<usize>,
}

/// The byte offsets of `tp`'s vector fields.
pub(crate) fn vector_field_offsets(stores: &Stores, tp: u16) -> Vec<i32> {
    let Some(crate::database::Parts::Struct(fields)) =
        stores.types.get(tp as usize).map(|t| &t.parts)
    else {
        return Vec::new();
    };
    fields
        .iter()
        .filter(|f| {
            matches!(
                stores.types.get(f.content as usize).map(|c| &c.parts),
                Some(crate::database::Parts::Vector(_))
            )
        })
        .map(|f| i32::from(f.position))
        .collect()
}

/// The field NUMBERS of `tp`'s vector fields — what `OpNewRecord` / `OpFinishRecord` name
/// an append's target field by.
pub(crate) fn vector_field_numbers(stores: &Stores, tp: u16) -> Vec<i32> {
    let Some(crate::database::Parts::Struct(fields)) =
        stores.types.get(tp as usize).map(|t| &t.parts)
    else {
        return Vec::new();
    };
    (0i32..)
        .zip(fields.iter())
        .filter(|(_, f)| {
            matches!(
                stores.types.get(f.content as usize).map(|c| &c.parts),
                Some(crate::database::Parts::Vector(_))
            )
        })
        .map(|(nr, _)| nr)
        .collect()
}

/// The REFILL clause's group check: every mint of `v` heads a literal group that writes
/// every field of `tp` ([`group_covers_type`]), and every zero of a vector field of `v` is
/// one of those groups' — answered as the set of those zeros, or `None`.  A zero anywhere
/// else would drop a kept vector's record into the store, where the clear arm it replaces
/// reclaimed it.
pub(crate) fn loop_record_zeros(
    body: &Value,
    v: u16,
    tp: u16,
    data: &Data,
    stores: &Stores,
) -> Option<HashSet<usize>> {
    let offs = vector_field_offsets(stores, tp);
    let mut ok = true;
    let mut mints = 0usize;
    let mut zeros: HashSet<usize> = HashSet::new();
    body.any_node(&mut |n| {
        if let Value::Block(bl) = n {
            let ops = &bl.operators;
            for (i, stmt) in ops.iter().enumerate() {
                let Some(Value::Call(d, args)) = Some(stmt.unspan()) else {
                    continue;
                };
                if (*d as usize) >= data.definitions.len()
                    || !matches!(data.def(*d).name(), "OpDatabase" | "OpDatabaseNP")
                    || !matches!(args.first().map(Value::unspan), Some(Value::Var(w)) if *w == v)
                {
                    continue;
                }
                mints += 1;
                if !matches!(args.get(1).map(Value::unspan), Some(Value::Int(t)) if *t == i32::from(tp))
                    || !group_covers_type(ops, i + 1, v, tp, data, stores, &HashMap::new())
                {
                    ok = false;
                    continue;
                }
                for g in &ops[i + 1..] {
                    let Value::Call(d, args) = g.unspan() else {
                        if matches!(g.unspan(), Value::Line(_)) {
                            continue;
                        }
                        break;
                    };
                    if (*d as usize) >= data.definitions.len()
                        || !data.def(*d).name().starts_with("OpSet")
                    {
                        break;
                    }
                    if data.def(*d).name() == "OpSetInt4"
                        && let [a0, Value::Int(off), zero] = &args[..]
                        && matches!(a0.unspan(), Value::Var(w) if *w == v)
                        && matches!(zero.unspan(), Value::Int(0))
                        && offs.contains(off)
                    {
                        zeros.insert(std::ptr::from_ref(g.unspan()) as usize);
                    }
                }
            }
        }
        false
    });
    // Every vector-field zero of `v` must be one the groups own.
    body.any_node(&mut |n| {
        if let Value::Call(d, args) = n
            && (*d as usize) < data.definitions.len()
            && data.def(*d).name().starts_with("OpSet")
            && matches!(args.first().map(Value::unspan), Some(Value::Var(w)) if *w == v)
            && matches!(args.get(1).map(Value::unspan), Some(Value::Int(off)) if offs.contains(off))
            && !zeros.contains(&(std::ptr::from_ref(n) as usize))
        {
            ok = false;
        }
        false
    });
    (ok && mints > 0 && zeros.len() == mints * offs.len()).then_some(zeros)
}

/// `@FR-R-LoopRecord` (the `@FR-R-LoopBuffer` shape for a RECORD) — the loop records of
/// `def_nr`: a plain no-heap record local declared and minted by a literal INSIDE a loop
/// (`sub = Spec {…}` per iteration), keyed by variable.  Such a local's store dies with the
/// iteration today — `OpFreeRef` at the body's end, a fresh store minted next pass — where a
/// local declared OUTSIDE the loop already keeps its store (`OpDatabase` on a var that still
/// holds one clears it and claims the record again).  The emitter gives the body-declared
/// local the same life: declared at the loop's prelude, freed once after the loop, its
/// per-pass mint taking the clear arm.  Observably the same record as a fresh one — every
/// field is written by the literal or by the prefill before it is read.
///
/// Admitted where the local's every mention is its init family — the declaration
/// `Set(v, null)`, the mint `OpDatabase*(v, tp)`, a fusable scalar field read or in-place
/// write, a free — or a hand-off as an argument to a loft-bodied callee whose return borrows
/// nothing (`(O-Borrow)`: a callee can keep a caller's record only by copying it or through
/// its return's deps).  Declined: a heap-owning or nullable type, a second `Set` (a copy to
/// another local, a rebind), a `return` of it, a capture, a native op taking it otherwise, a
/// declaration outside any loop, and — as for the loop buffers — a body with `yield` or `par`.
/// The fallback is "not a loop record", which costs the reuse and never a value.
/// `@FR-R-LoopRecord`'s candidate, by what the local is: an author's dense, uncaptured
/// struct local — its struct's definition, or none.  [`loop_records`] asks it of each local a
/// loop declares; the variant pass asks it before any declaration is placed
/// (`variants::loop_kept`), so a record the loop may keep is left to it.
pub(crate) fn record_candidate(
    data: &Data,
    vars: &crate::variables::Function,
    v: u16,
) -> Option<u32> {
    if vars.name(v).starts_with("__")
        || vars.is_captured(v)
        || matches!(vars.tp(v), Type::Optional(_))
    {
        return None;
    }
    match vars.tp(v).peel_link() {
        Type::Reference(d, _) if data.def_type(*d) == DefType::Struct => Some(*d),
        _ => None,
    }
}

#[must_use]
#[expect(clippy::too_many_lines, reason = "inherited")]
pub fn loop_records(data: &Data, stores: &Stores, def_nr: u32) -> LoopRecords {
    let def = data.def(def_nr);
    let vars = def.variables();
    let body = def.code();
    let mut out = LoopRecords::default();
    if matches!(body, Value::Null)
        || body.any_node(&mut |n| matches!(n, Value::Yield(_) | Value::Parallel(_)))
    {
        return out;
    }
    let trace = std::env::var("LOFT_TRACE_LOOP_RECORD").is_ok();
    let refill_on = !std::env::var("LOFT_NO_LOOP_RECORD_REFILL").is_ok_and(|v| v != "0");
    // THE NEST CLAUSE: the record is kept across the OUTERMOST loop around its declaration,
    // not the innermost — a nest re-entering its inner loop per outer pass otherwise frees and
    // mints the record once per entry (`forms_upto`: once per `ea`, a thousand times a call).
    // Every pass of any loop in the nest reaches the declaration's mint, which takes the clear
    // arm, so the argument is the innermost one's.  `LOFT_NO_LOOP_RECORD_NEST` keeps the
    // innermost.
    let nest = !std::env::var("LOFT_NO_LOOP_RECORD_NEST").is_ok_and(|v| v != "0");
    // Where each candidate is declared: the loop that owns it and the block holding its
    // `Set(v, null)`.
    let mut decls: HashMap<u16, LoopRecord> = HashMap::new();
    fn walk(
        v: &Value,
        loop_scope: Option<u16>,
        block: Option<u16>,
        nest: bool,
        f: &mut impl FnMut(&Value, Option<u16>, Option<u16>),
    ) {
        let n = v.unspan();
        f(n, loop_scope, block);
        let (ls, bs) = match n {
            // `@FR-R-TailSelf`'s loop is the function body made a loop: it never falls through,
            // so "the one free after the loop" has no place to run, and a record declared in
            // it is declared per pass as it was — the loop is transparent here.
            Value::Loop(lp) if lp.name == "tail_self" => (loop_scope, block),
            Value::Loop(lp) if nest && loop_scope.is_some() => (loop_scope, Some(lp.scope)),
            Value::Loop(lp) => (Some(lp.scope), Some(lp.scope)),
            Value::Block(b) => (loop_scope, Some(b.scope)),
            _ => (loop_scope, block),
        };
        n.for_each_child(&mut |c| walk(c, ls, bs, nest, f));
    }
    walk(body, None, None, nest, &mut |n, ls, bs| {
        if let Value::Set(v, rhs) = n
            && matches!(rhs.unspan(), Value::Null)
            && let (Some(loop_scope), Some(decl_block)) = (ls, bs)
            && let Some(d) = record_candidate(data, vars, *v)
        {
            decls.entry(*v).or_insert(LoopRecord {
                loop_scope,
                decl_block,
                refill: !all_scalar_record(data, d),
            });
        }
    });
    let mut non_null_sets: HashMap<u16, usize> = HashMap::new();
    body.any_node(&mut |n| {
        if let Value::Set(lhs, rhs) = n
            && !matches!(rhs.unspan(), Value::Null)
        {
            *non_null_sets.entry(*lhs).or_insert(0) += 1;
        }
        false
    });
    // `call_bind_owns_store` per `Set` node: it reads the node, not the candidate, so each
    // candidate's walk below asks the cache instead of the bind lowering again.
    let owns: std::cell::RefCell<HashMap<*const Value, bool>> = std::cell::RefCell::default();
    for (v, mut rec) in decls {
        let mut minted = false;
        let mut declined: Option<&'static str> = None;
        // The REFILL clause: the store type the mints name, refillable, every mint heading a
        // complete literal group.  The vector fields' own ops are then part of the init family.
        let mut vec_offs: Vec<i32> = Vec::new();
        let mut vec_nrs: Vec<i32> = Vec::new();
        let mut rec_tp: i32 = -1;
        let mut zeros: HashSet<usize> = HashSet::new();
        if rec.refill {
            let tp = mint_type_of(data, def_nr, v);
            match tp {
                Some(tp) if refill_on && refillable_plain(stores, tp) => {
                    match loop_record_zeros(body, v, tp, data, stores) {
                        Some(z) => {
                            zeros = z;
                            vec_offs = vector_field_offsets(stores, tp);
                            vec_nrs = vector_field_numbers(stores, tp);
                            rec_tp = i32::from(tp);
                        }
                        None => declined = Some("a mint whose literal group the refill cannot see"),
                    }
                }
                _ => declined = Some("a heap-owning type"),
            }
        }
        // Every mention of `v`, judged by its parent.
        fn check(
            n: &Value,
            v: u16,
            vec: (&[i32], &[i32], i32),
            ctx: (
                &Data,
                u32,
                &crate::variables::Function,
                &HashMap<u16, usize>,
                &std::cell::RefCell<HashMap<*const Value, bool>>,
            ),
            minted: &mut bool,
            declined: &mut Option<&'static str>,
        ) {
            let (vec_offs, vec_nrs, rec_tp) = vec;
            let (data, def_nr, vars, non_null_sets, owns) = ctx;
            let n = n.unspan();
            // A MOVED parameter (`@PLN239` P4 S4/S5, `<key>@mv<mask>`) is the third way a
            // callee keeps a caller's record: it owns the store from the call on and frees it
            // or hands it up, so the record does not outlive the pass to be refilled.
            let call = match n {
                Value::Set(_, rhs) => rhs.unspan(),
                other => other,
            };
            if let Value::Call(g, args) = call
                && (*g as usize) < data.definitions.len()
                && let moved = data.def(*g).moved_params()
                && moved != 0
                && args.iter().enumerate().any(|(i, a)| {
                    i < 64
                        && moved & (1u64 << i) != 0
                        && matches!(a.unspan(), Value::Var(w) if *w == v)
                })
            {
                declined.get_or_insert("handed to a moved parameter");
                return;
            }
            match n {
                Value::Var(w) if *w == v => {
                    // A bare mention reaching here was not consumed by an accounted parent.
                    declined.get_or_insert("a mention outside its init family");
                    return;
                }
                Value::Set(w, rhs) if *w == v => {
                    if !matches!(rhs.unspan(), Value::Null) {
                        declined.get_or_insert("a second binding");
                    }
                    return;
                }
                Value::Set(_, rhs) if matches!(rhs.unspan(), Value::Var(w) if *w == v) => {
                    declined.get_or_insert("copied to another local");
                    return;
                }
                Value::Set(dst, rhs)
                    if *dst != v && {
                        let key: *const Value = n;
                        let known = owns.borrow().get(&key).copied();
                        known.unwrap_or_else(|| {
                            let o =
                                call_bind_owns_store(data, def_nr, vars, non_null_sets, *dst, rhs);
                            owns.borrow_mut().insert(key, o);
                            o
                        })
                    } =>
                {
                    if let Value::Call(_, args) = rhs.unspan() {
                        for a in args {
                            if !matches!(a.unspan(), Value::Var(w) if *w == v) {
                                check(a, v, vec, ctx, minted, declined);
                            }
                        }
                    }
                    return;
                }
                Value::Return(val) if matches!(val.unspan(), Value::Var(w) if *w == v) => {
                    declined.get_or_insert("returned");
                    return;
                }
                Value::Call(g, args) if (*g as usize) < data.definitions.len() => {
                    let name = data.def(*g).name();
                    let first =
                        matches!(args.first().map(Value::unspan), Some(Value::Var(w)) if *w == v);
                    let native = matches!(data.def(*g).code(), Value::Null)
                        || !data.def(*g).rust().is_empty();
                    // The REFILL clause: a vector field read in place as a native op's
                    // operated-on vector (`OpPushInt(OpGetField(v, off, tp), x)`, a length, an
                    // element read) names the record only for that op.
                    let on_vec_field = native
                        && name != "OpGetField"
                        && matches!(args.first().map(Value::unspan), Some(Value::Call(gf, ga))
                            if (*gf as usize) < data.definitions.len()
                                && data.def(*gf).name() == "OpGetField"
                                && matches!(ga.first().map(Value::unspan), Some(Value::Var(w)) if *w == v)
                                && matches!(ga.get(1).map(Value::unspan), Some(Value::Int(off)) if vec_offs.contains(off)));
                    if on_vec_field {
                        for a in args.iter().skip(1) {
                            check(a, v, vec, ctx, minted, declined);
                        }
                        return;
                    }
                    if first && native {
                        let fld_lit = matches!(args.get(1).map(Value::unspan), Some(Value::Int(_)));
                        let ok = match name {
                            "OpDatabase" | "OpDatabaseNP" => {
                                *minted = true;
                                true
                            }
                            "OpFreeRef" | "OpFreeRefIfDistinct" | "OpFreeRefTag" => true,
                            // The refill clause: an append to one of the record's own vector
                            // fields, named by field number (`e.v += [R {…}]`).
                            "OpNewRecord" | "OpNewRecordNP" | "OpFinishRecord" => {
                                let at = if name == "OpFinishRecord" { 2 } else { 1 };
                                matches!(args.get(at).map(Value::unspan), Some(Value::Int(t)) if *t == rec_tp)
                                    && matches!(args.get(at + 1).map(Value::unspan), Some(Value::Int(f)) if vec_nrs.contains(f))
                            }
                            _ => {
                                fld_lit
                                    && (SCALAR_GETTERS.contains(&name)
                                        || IN_PLACE_SET_OPS.contains(&name))
                            }
                        };
                        if !ok {
                            declined.get_or_insert("a native op takes it otherwise");
                            return;
                        }
                        // The other operands still walk (a value may mention `v` again).
                        for a in args.iter().skip(1) {
                            check(a, v, vec, ctx, minted, declined);
                        }
                        return;
                    }
                    if !native {
                        // A loft callee: `v` may be handed as any argument whose PARAMETER the
                        // return does not borrow (`@FR-O-Borrow`: the return type names the
                        // parameters it aliases by index — a record-returning callee names its
                        // hidden buffer there too, which is not a borrow of `v`; a call whose
                        // bind copies the answer into its own store under `@FR-B-Copy` was
                        // admitted at its `Set` above).
                        let deps = data.def(*g).returned().depend();
                        let borrowed = args.iter().enumerate().any(|(i, a)| {
                            matches!(a.unspan(), Value::Var(w) if *w == v)
                                && u16::try_from(i).is_ok_and(|p| deps.contains(&p))
                        });
                        if borrowed {
                            declined.get_or_insert("handed to a callee whose return borrows it");
                            return;
                        }
                        for a in args {
                            if !matches!(a.unspan(), Value::Var(w) if *w == v) {
                                check(a, v, vec, ctx, minted, declined);
                            }
                        }
                        return;
                    }
                }
                _ => {}
            }
            n.for_each_child(&mut |c| check(c, v, vec, ctx, minted, declined));
        }
        check(
            body,
            v,
            (&vec_offs, &vec_nrs, rec_tp),
            (data, def_nr, vars, &non_null_sets, &owns),
            &mut minted,
            &mut declined,
        );
        if !minted {
            declined.get_or_insert("never minted by a literal");
        }
        match declined {
            None => {
                if trace {
                    eprintln!(
                        "[loop-record] {}: {} keeps its store{} across iterations of loop {}",
                        def.name(),
                        vars.name(v),
                        if rec.refill { " and its vectors" } else { "" },
                        rec.loop_scope
                    );
                }
                rec.refill = rec.refill && !zeros.is_empty();
                out.field_zeros.extend(zeros);
                out.recs.insert(v, rec);
            }
            Some(why) => {
                crate::rewrite_census::declined_in("R-LoopRecord", def.name(), vars.name(v), why);
                if trace {
                    eprintln!(
                        "[loop-record] {}: {} declines: {why}",
                        def.name(),
                        vars.name(v)
                    );
                }
            }
        }
    }
    out
}
