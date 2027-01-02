// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! What code DISTURBS: the containers a body grows, removes from or reshapes, directly or through
//! a `&` parameter of a callee, closed over the call graph — and the sentence that tells the author
//! why a view had to be copied out of its container.

use super::places::{
    ParamPlace, add_offset, base_container_place, call_arg_at, compose_param_at, named_place_depth,
    peel_stack_ref,
};
use crate::data::{Data, Type, Value};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::use_analysis::ANY_FIELD;
use crate::variables::Function;

/// Tell the author that a view was COPIED out of its container, in the sentence its cause
/// earns.
///
/// One home for the three sentences, because the copy itself has two mechanisms and the report
/// must not differ between them: the deps STRIP materialises a plain projection bind, and the
/// per-ARM lift materialises a branch- or discharge-valued one.  A reader cannot tell which
/// route their binding took, and `@FR-H-Materialise`'s promise — "the author is told" — is about
/// the copy, not about how it was arranged.
/// `via` is the CALLEE that did it, where this frame's own statements did not (@PLN164 C3).
/// It is the same principle the `Grown` arm's note below already states: a reader sent looking
/// for a statement that is not in the function pays for the difference, and a disturbance one
/// frame down is exactly that — nothing in `c_grow_callee` appends to `sc`.
///
/// `bound` is the binding's own line and column, which the trace names.
/// `loop_var` says the view is a loop variable, for the value-or-place census (@PLN236).
/// `observable` is [`Scopes::copy_is_observable`]: a view nothing writes through reads the same
/// values from its copy, so the author is told only of one that is written through.  Every
/// copy is still named under `LOFT_TRACE_DISTURB=1`, which is how a guard sees one the
/// author is not told of.
#[expect(
    clippy::too_many_arguments,
    reason = "each argument is one part of the advice"
)]
pub(super) fn report_materialised_view(
    data: &crate::data::Data,
    cause: ViewCause,
    vname: &str,
    cname: &str,
    fname: &str,
    via: Option<&str>,
    at: (&str, u32),
    observable: bool,
    bound: (u32, u32),
    loop_var: bool,
) {
    // The advice is the author's to read, so a payload binding is named as they wrote it.
    let vname = crate::variables::author_spelling(vname);
    let vname = vname.as_str();
    if crate::env_once!(std::env::var_os("LOFT_TRACE_DISTURB").is_some()) {
        eprintln!(
            "[materialise] {fname} `{vname}` out of `{cname}` ({cause:?}) bound at {}:{}:{}, \
             disturbed at line {}{}",
            at.0,
            bound.0,
            bound.1,
            at.1,
            via.map_or(String::new(), |c| format!(" by `{c}`"))
        );
    }
    // @PLN236 value-or-place census: a write through a view the disturbance copies out.
    if observable
        && crate::vp_census::on()
        && !matches!(cause, ViewCause::Written | ViewCause::WrittenThrough)
    {
        crate::vp_census::report(
            if loop_var {
                "disturbed-write:loopvar"
            } else {
                "disturbed-write:local"
            },
            fname,
            vname,
            (at.0, at.1, 0),
            &format!("{cause:?} {cname}, bound at {}:{}", bound.0, bound.1),
        );
    }
    if !observable || vname.starts_with('_') || cname.starts_with('_') {
        return;
    }
    match cause {
        // A plain bind copies (`@FR-B-Copy`): the copy is what the program says, so there is
        // nothing to tell the author.
        ViewCause::Written | ViewCause::WrittenThrough => {}
        ViewCause::Reshaped => {
            crate::copy_manifest::note_materialised_view(data, vname, cname, fname, via, at);
        }
        // `@FR-B-Disturb`'s growth: the container GREW, so the elements may
        // have moved to a larger record. Same materialise, different sentence: a
        // reader told "removing an element renumbers the others" goes looking for a
        // `remove` that is not in the function.
        ViewCause::Grown => {
            crate::copy_manifest::note_grown_view(data, vname, cname, fname, via, at);
        }
        // @PLN130 F8 — the third invalidator: the container VARIABLE is reassigned,
        // so the dep still names `bx` while the store it named is gone. Different
        // cause, different way out, so a distinct advice line.
        ViewCause::Reassigned => {
            crate::copy_manifest::note_reassigned_view(data, vname, cname, fname, via, at);
        }
        ViewCause::Released => {
            crate::copy_manifest::note_released_view(data, vname, cname, fname, via, at);
        }
        ViewCause::Overwritten => {
            crate::copy_manifest::note_overwritten_view(data, vname, cname, fname, via, at);
        }
    }
}

impl super::Scopes<'_> {
    /// Does the copy of view `v` change what the program computes?  Only where something
    /// writes through `v` (`use_analysis::written_through_locals`): the copy is what makes such
    /// a write miss the container, which is what `view-copied` warns of.  A view that is only
    /// ever READ — directly, or by callees that write none of what they are handed — reads the
    /// same bytes from the copy as from the place, so its copy is silent.  The walk counts what
    /// it cannot see into as a write, so a doubtful view is still reported.
    pub(super) fn copy_is_observable(&self, v: u16) -> bool {
        self.written_through.contains(&v)
    }
}

/// Where the advice for a copied view points: the statement that disturbed the container, in
/// the function's own file — its definition line when the walk recorded none.
pub(super) fn disturbance_site(data: &Data, d_nr: u32, cause: &Disturbance) -> (&'static str, u32) {
    let at = data.def(d_nr).position();
    (
        at.file.as_str(),
        if cause.line == 0 { at.line } else { cause.line },
    )
}

/// The user-facing name of the callee a disturbance travelled through, if it did.
pub(super) fn disturbance_via(data: &Data, cause: &Disturbance) -> Option<String> {
    cause
        .via
        .filter(|d| *d != u32::MAX)
        .map(|d| data.def(d).original_name().clone())
}

/// Every container variable `code` RESHAPES — removes from, or grows.
///
/// Detects two of @FR-B-Disturb's four place-ending events: REMOVING from a container and
/// GROWING one.  (The other two are RE-KEYING an element and REASSIGNING the container
/// itself, which [`established_stores`] answers.  OVERWRITING a place does not disturb it —
/// the write lands in the place the view already points at, and `v[i] = x` lowers to
/// `OpCopyRecord`, which is named nowhere here.)
///
/// `v.remove(i)` lowers to `OpRemoveVector(v, size, index)` and the in-loop `e#remove` to
/// `OpRemove(index, container, …)` — the one op naming its container at arg 1, where every
/// other names it at arg 0.  Both renumber the positions inside the container's store, which
/// is what invalidates an element view.
///
/// GROWING is the fourth event (`@FR-B-Disturb`).  A vector
/// that outgrows its allocation is copied into a larger record — `Store::resize` answers a
/// NEW record number when it cannot absorb the free block beside it, `vector_append` repoints
/// the container's handle at it, and the old record is freed — so every element moves and a
/// view bound before the growth names an address the elements have left.  Measured: `d: S =
/// v[0]` followed by two hundred appends read `4294967296` on both backends with strict
/// stores silent, while the same code with TWO appends read `1`, because nothing had
/// reallocated yet.  One shape, two answers, decided by an allocation the author cannot see —
/// which is why ANY growth disturbs rather than only one that provably crosses the capacity.
///
/// The five growth spellings, each naming its container at arg 0: `OpNewRecord` (a
/// single-element append and a keyed add — it calls `vector_append`), `OpPreAllocVector` (the
/// capacity request a literal and a sized append make), `OpAppendVector` (`v += w`),
/// `OpInsertVector` (an insert, which also shifts every later element) and `OpHashAdd` (which
/// can rehash and move records).  A container's own CONSTRUCTION uses these too and needs no
/// separate test: the walk runs in ORDER and only shakes views that are already open, so an
/// op running before any view of that container exists reaches nothing.
///
/// A container is named through [`named_place_depth`] — a variable, a field run, or a chain
/// through elements, each with its depth — and a container reached any other way (a call
/// result) is not recognised: the answer is a lower bound there, and a missed case keeps
/// today's behaviour rather than inventing a new one.
/// **This frame only.** What a CALLEE disturbs is [`disturbed_params_map`]'s answer, unioned in
/// beside this one by [`ViewWalk::disturb_via_calls`] — kept apart because the two are read off
/// different bodies, not because the events differ.
///
/// The half that is still deliberately absent is the `&` PARAMETER VIEW: a callee holding
/// `target: &Box` while another parameter reshapes the container around it writes through a
/// reference that no longer reaches its source, and the write is silently lost (@PLN130 probe
/// 38 cell A1).  A parameter has no bind in the callee, so there is nothing to materialise AT,
/// and copying behind the author's back is not what `&` asked for (@PLN87) — the decided answer
/// there is to REFUSE the program (`@FR-B-Ref-Reshape`),
/// which is `reshape_refusals`' side of this file.
pub(super) fn reshaped_containers(
    code: &Value,
    data: &Data,
    function: &Function,
) -> HashMap<(u16, u32), ContainerAt> {
    reshaped_containers_except_slot(code, data, function, None)
}

pub(super) fn reshaped_containers_except_slot(
    code: &Value,
    data: &Data,
    function: &Function,
    skip_slot: Option<u16>,
) -> HashMap<(u16, u32), ContainerAt> {
    let mut out = places_named_by(code, data, &|name| match name {
        "OpRemove" => Some(1),
        "OpRemoveVector" | "OpKeepVectorRange" | "OpPrependVector" => Some(0),
        _ => None,
    });
    for (place, at) in released_children_except_slot(code, data, function, skip_slot) {
        let e = out.entry(place).or_insert(at);
        e.depth = e.depth.min(at.depth);
        e.index = None;
    }
    // @FR-Col-RemoveDense — a KEYED removal reaches all five keyed kinds through ONE op, and
    // only one of them renumbers, so this has to be keyed on the KIND and not on the op.
    //
    // `@FR-Col-RemoveKeyed`: `hash`, `index`, `spatial` and `trie` give each element a record
    // of its own, so removing one leaves every other key reachable AT THE SAME ADDRESS —
    // measured, a view of another element reads correctly after the removal and a write
    // through it still lands, which is why collecting them here would materialise a binding
    // whose write is fine today.  A `sorted` is the INLINE keyed kind: its elements sit in key
    // order in one dense array, so a removal shifts every later position exactly as a
    // vector's does, and `@FR-Col-RemoveDense` names the two by-value kinds together.
    //
    // The same split `Stores::remove_vector_at`'s `is_linked` gate makes for the LEAK half of
    // this rule: one `sorted` leaked through `#remove` and not through
    // `[key] = null`, and here it goes stale through `[key] = null` where `hash` does not.
    // Two symptoms, one boundary.
    //
    // Read off the container VARIABLE's type, so a `sorted` reached through a FIELD is not
    // collected — a lower bound, kept because the projection carries its element type rather
    // than its collection kind and guessing there would shake the dense kinds' siblings.
    for (place, at) in places_named_by(code, data, &|name| match name {
        "OpHashRemove" => Some(0),
        _ => None,
    }) {
        if at.depth != 0 {
            continue;
        }
        if place.1 != ANY_FIELD
            || matches!(
                function.tp(place.0).peel_link().base(),
                Type::Sorted(_, _, _)
                    | Type::Hash(_, _, _)
                    | Type::Index(_, _, _)
                    | Type::Radix(_, _, _)
                    | Type::Trie(_, _, _)
            )
        {
            out.insert(place, at);
        }
    }
    out
}

/// The out-of-line FIELDS `code` writes a value that may be null — `@FR-B-OutOfLine`: such a
/// write releases the child, which ends every view of it.  A record literal is present, and a
/// present value overwrites the child in place, where a view keeps reading it.  Part of
/// [`reshaped_containers`]; asked apart only for the advice, which names the null write.
pub(super) fn released_children(
    code: &Value,
    data: &Data,
    function: &Function,
) -> HashMap<(u16, u32), ContainerAt> {
    released_children_except_slot(code, data, function, None)
}

pub(super) fn released_children_except_slot(
    code: &Value,
    data: &Data,
    function: &Function,
    skip_slot: Option<u16>,
) -> HashMap<(u16, u32), ContainerAt> {
    let mut out: HashMap<(u16, u32), ContainerAt> = HashMap::default();
    code.walk(&mut |v| {
        // `@FR-B-RefType-Return`, `@FR-B-OutOfLine` — a may-be-null whole write through a `&S?`
        // slot link (`find_slot(root, k) = null`, `lk = null`), or handing that slot link to a
        // `&S?` parameter (`take_min(find_slot(root, 70))`), may release an out-of-line child in
        // the container the link borrows.
        if let Value::Set(lv, rhs) = v
            && skip_slot != Some(*lv)
            && data.slot_link_def(function.tp(*lv)).is_some()
            && !matches!(rhs.unspan(), Value::Block(_) | Value::Insert(_))
            && !matches!(
                rhs.unspan(),
                Value::Call(cd, _)
                    if (*cd as usize) < data.definitions.len()
                        && matches!(data.def(*cd).name(), "OpCreateStack" | "OpVarRef")
            )
        {
            for c in function.tp(*lv).depend() {
                if !function.is_compiler_generated(c) {
                    let at = out
                        .entry((c, ANY_FIELD))
                        .or_insert(ContainerAt::at(0, None));
                    at.depth = 0;
                }
            }
        }
        if let Value::Call(cd, cargs) = v
            && (*cd as usize) < data.definitions.len()
        {
            for (i, arg) in cargs.iter().enumerate() {
                if data
                    .def(*cd)
                    .attributes
                    .get(i)
                    .is_some_and(|a| data.slot_link_def(&a.typedef).is_some())
                    && let Value::Var(lv) = arg.unspan()
                    && skip_slot != Some(*lv)
                    && !function.is_argument(*lv)
                    && data.slot_link_def(function.tp(*lv)).is_some()
                {
                    for c in function.tp(*lv).depend() {
                        if !function.is_compiler_generated(c) {
                            let at = out
                                .entry((c, ANY_FIELD))
                                .or_insert(ContainerAt::at(0, None));
                            at.depth = 0;
                        }
                    }
                }
            }
        }
        // @PLN219 — an out-of-line field handed to a `&` parameter as a slot cell
        // (`Parser::slot_cell_argument`): the callee may write it null, as `h.f = v` may.
        let slot_arg = if let Value::Insert(ops) = v
            && let [Value::Set(_, tag), Value::Call(cs, _)] = &ops[..]
            && data.def(*cs).name() == "OpCreateStack"
            && let Value::Call(t, targs) = tag.unspan()
            && data.def(*t).name() == "OpSlotTag"
        {
            targs.first()
        } else {
            None
        };
        let moved = if let Value::Call(d, args) = v
            && data.def(*d).name() == "OpMoveChildRec"
        {
            args.first()
        } else {
            None
        };
        let field = if let Some(field) = slot_arg.or(moved) {
            Some(field)
        } else if let Value::Call(d, args) = v
            && data.def(*d).name() == "OpSetChildRec"
            && let [field, value, _] = &args[..]
            && !matches!(value.unspan(), Value::Block(_) | Value::Insert(_))
        {
            Some(field)
        } else {
            None
        };
        if let Some(field) = field
            && let Some((place, depth)) = named_place_depth(field, data)
        {
            out.entry(place)
                .and_modify(|at| at.merge(ContainerAt::at(depth, None)))
                .or_insert(ContainerAt::at(depth, None));
        }
    });
    out
}

/// A whole record written into a place that already held one — @FR-B-Disturb's fifth event.
///
/// `c.tp = y` lowers to `OpCopyRecord(y, c.tp, tp)`, which RELEASES what the old value owns
/// (its vectors, texts and out-of-line children) before it reads the new one.  The place
/// itself stays, so a view OF it (`a = c.tp`) re-reads the new value; a view INTO what the old
/// value owned (`y = c.tp.inner`, `x = o.inner.v[0]`) names a record that is gone.
///
/// Each write comes with the place it names, its depth and literal index as a growth's does,
/// and the byte SIZE of the record written, so the walk can end the views whose slot lies
/// anywhere inside it — a view carries the offset of its own vector or child slot, which is
/// inside the written record but not at its start.  `None` without a store to size the type:
/// the walk then ends every view of the variable deeper than the place, the safe direction.
///
/// A copy into a FRESH destination (`COPY_FRESH_DEST`) releases nothing and is skipped.
///
/// An OUT-OF-LINE field given a present record (`t.left = T{…}`, `OpSetChildRec` of a
/// literal) is the same event one level down (`@FR-B-OutOfLine`): the value is copied into
/// the child IN PLACE, so the child's record stays and a view of it (`l = t.left`) re-reads
/// it, while what the old child owned is released.  Reported as the child place — one element
/// read below the field — and the span of the child reference, the one slot every view
/// through the child carries.  A value that may be null is [`released_children`]' instead,
/// which ends the view of the child too.
pub(super) fn overwritten_records(
    code: &Value,
    data: &Data,
    database: Option<&crate::database::Stores>,
) -> Vec<Overwrite> {
    let mut out = Vec::new();
    code.walk(&mut |v| {
        let Value::Call(d, args) = v else { return };
        match (data.def(*d).name(), &args[..]) {
            ("OpCopyRecord", [_, dst, tp]) => {
                if let Value::Int(raw) = tp.unspan()
                    && let Ok(raw) = u16::try_from(*raw)
                    && raw & crate::keys::COPY_FRESH_DEST == 0
                    && let Some((place, depth)) = named_place_depth(dst, data)
                {
                    let tp = raw & crate::keys::COPY_TP_MASK;
                    out.push(Overwrite {
                        place,
                        at: ContainerAt::at(
                            depth,
                            crate::use_analysis::root_element_index(data, dst),
                        ),
                        size: database.map(|db| u32::from(db.size(tp))),
                        homed: None,
                        slot: None,
                    });
                }
            }
            ("OpChildRecInPlace", [field, _]) => {
                if let Some((place, depth)) = named_place_depth(field, data) {
                    out.push(Overwrite {
                        place,
                        at: ContainerAt::at(
                            depth.saturating_add(1),
                            crate::use_analysis::root_element_index(data, field),
                        ),
                        size: Some(4),
                        homed: None,
                        slot: None,
                    });
                }
            }
            ("OpSetChildRec", [field, value, _]) => {
                if matches!(value.unspan(), Value::Block(_) | Value::Insert(_))
                    && let Some((place, depth)) = named_place_depth(field, data)
                {
                    out.push(Overwrite {
                        place,
                        at: ContainerAt::at(
                            depth.saturating_add(1),
                            crate::use_analysis::root_element_index(data, field),
                        ),
                        size: Some(4),
                        homed: None,
                        slot: None,
                    });
                }
            }
            _ => {}
        }
    });
    out
}

/// The tagged `__nullable<S>` slots `code` clears — the `OpClearKeyed(slot)` that
/// `Parser::build_nullable_set_null` and a may-be-null write put before the discriminant.
/// The clear releases what the payload owned and the slot answers absent until a value is
/// written back, so every view inside the slot ends (`@FR-B-Disturb`), and a view OF the
/// slot ends too: its reference holds the payload's address, which cannot re-read an
/// absence.  That is `@FR-B-OutOfLine`'s null write, for the same `S?` field stored inline
/// (`@FR-L-Null-Tag`).  Reported with the slot's own depth and byte span, as
/// [`overwritten_records`] reports a record; without a store to read the type by, none.
///
/// Each comes with whether it opens a VALUE write ([`value_write_clears`]): `value_clears`
/// names those the caller saw in a statement list, and those inside `code` are found here.
pub(super) fn cleared_tagged_slots(
    code: &Value,
    data: &Data,
    database: Option<&crate::database::Stores>,
    value_clears: &HashSet<*const Value>,
) -> Vec<(Overwrite, bool)> {
    let mut out = Vec::new();
    let Some(db) = database else { return out };
    let mut inner: HashSet<*const Value> = HashSet::default();
    code.walk(&mut |v| match v {
        Value::Block(b) => inner.extend(value_write_clears(&b.operators, data)),
        Value::Insert(ops) => inner.extend(value_write_clears(ops, data)),
        _ => {}
    });
    code.walk(&mut |v| {
        let Value::Call(d, args) = v else { return };
        let ("OpClearKeyed", [slot, tp]) = (data.def(*d).name(), &args[..]) else {
            return;
        };
        let Value::Int(kt) = tp.unspan() else { return };
        let Some(kt) = u16::try_from(*kt).ok().filter(|&kt| {
            db.types
                .get(usize::from(kt))
                .is_some_and(|t| t.name.starts_with("__nullable<"))
        }) else {
            return;
        };
        if let Some((place, depth)) = named_place_depth(slot, data) {
            let at = std::ptr::from_ref(v);
            out.push((
                Overwrite {
                    place,
                    at: ContainerAt::at(depth, crate::use_analysis::root_element_index(data, slot)),
                    size: Some(u32::from(db.size(kt))),
                    homed: homed_payload_pos(data, db, kt),
                    slot: Some(kt),
                },
                value_clears.contains(&at) || inner.contains(&at),
            ));
        }
    });
    out
}

/// The payload's byte offset inside a `__nullable<τ>` slot (row `kt`) whose payload is a
/// record of its own ([`crate::data::Data::nullable_row_payload_homed`]); `None` for an inline
/// payload.
fn homed_payload_pos(data: &Data, db: &crate::database::Stores, kt: u16) -> Option<u32> {
    if !data.nullable_row_payload_homed(kt) {
        return None;
    }
    let syn = (0..data.definitions())
        .find(|&d| data.def(d).known_type() == kt && data.def(d).name.starts_with("__nullable<"))?;
    let some = data.variant_of(syn, "Some");
    if some == u32::MAX {
        return None;
    }
    let some_kt = data.def(some).known_type();
    (some_kt != u16::MAX).then(|| u32::from(db.position(some_kt, "payload")))
}

/// The tagged-slot clears in `ops` that open a VALUE write: a may-be-null write's present arm
/// clears the slot, then writes a present discriminant (`OpSetEnum(slot, 0, k)`, `k ≠ 0`) and
/// the value.  The slot is OVERWRITTEN, not emptied: what its old payload owned ends, and a
/// view of the slot itself stays (`@FR-B-Disturb`), so `keep = n.lib; …; n.lib = keep` is a
/// write-back of a live view.  Named by address, the node [`cleared_tagged_slots`] meets.
pub(super) fn value_write_clears(ops: &[Value], data: &Data) -> Vec<*const Value> {
    let slot_of = |v: &Value, name: &str| match v.unspan() {
        Value::Call(d, args) if data.def(*d).name() == name => {
            args.first().and_then(|s| named_place_depth(s, data))
        }
        _ => None,
    };
    let mut out = Vec::new();
    for (i, op) in ops.iter().enumerate() {
        let Some(slot) = slot_of(op, "OpClearKeyed") else {
            continue;
        };
        let present = ops[i + 1..].iter().find_map(|o| {
            let Value::Call(_, args) = o.unspan() else {
                return None;
            };
            (slot_of(o, "OpSetEnum") == Some(slot)).then(
                || matches!(args.get(2).map(Value::unspan), Some(Value::Enum(k, _)) if *k != 0),
            )
        });
        if present == Some(true) {
            out.push(std::ptr::from_ref(op.unspan()));
        }
    }
    out
}

/// One write [`overwritten_records`] found.
pub(super) struct Overwrite {
    pub(super) place: (u16, u32),
    pub(super) at: ContainerAt,
    pub(super) size: Option<u32>,
    /// A cleared tagged slot whose payload is a record of its own
    /// ([`crate::data::Data::nullable_row_payload_homed`]): the payload's byte offset in the
    /// slot.  The clear frees that record, which a view of the payload names there.
    pub(super) homed: Option<u32>,
    /// The type row of the cleared tagged slot; `None` for a record overwritten whole.
    pub(super) slot: Option<u16>,
}

/// Whether a value of type row `tp` holds a slot of row `slot` in its own bytes: in a field, in a
/// field of an inline field, or in a variant.  A record that does is not the slot's payload, nor
/// inside it, since no inline payload can hold its own slot.
pub(super) fn holds_slot_inline(db: &crate::database::Stores, tp: u16, slot: u16) -> bool {
    use crate::database::Parts;
    let within = |t: u16| t == slot || holds_slot_inline(db, t, slot);
    match db.types.get(usize::from(tp)).map(|t| &t.parts) {
        Some(Parts::Struct(fields) | Parts::EnumValue(_, fields)) => {
            fields.iter().any(|f| within(f.content))
        }
        Some(Parts::Enum(values)) => values
            .iter()
            .any(|(row, _)| *row != tp && *row != u16::MAX && within(*row)),
        _ => false,
    }
}

/// Every container variable `code` GROWS — @FR-B-Disturb's fourth place-ending event.
///
/// Apart from [`reshaped_containers`] because the ADVICE differs, and only because of that:
/// a removal renumbers the elements after the one removed, while a growth can move ALL of
/// them to a larger record, so a reader told the wrong one goes looking for a `remove` that
/// is not there.  Both shake the same views for the same reason.
///
/// The five spellings, each naming its container at arg 0: `OpNewRecord` (a single-element
/// append and a keyed add — it calls `vector_append`), `OpPreAllocVector` (the capacity
/// request a literal and a sized append make), `OpAppendVector` (`v += w`), `OpInsertVector`
/// (an insert, which also shifts every later element) and `OpHashAdd` (which can rehash and
/// move records).
///
/// Each place comes with its container's DEPTH — the element reads between it and its root
/// variable ([`named_place_depth`]) — because a growth ends only the places INSIDE the
/// container it grows: `vv[0] += [x]` is a depth-1 container, so it ends `vv[0][0]` (depth 2)
/// and leaves `a = vv[0]` (depth 1, the element SLOT) re-reading the repointed handle.  A place
/// grown at two depths keeps the shallower one, which ends more.
///
/// A REBUILT field (`w.a = [..]`, an `OpClearVector` and then these same appends) is not
/// subtracted here: what a rebuild spares is the view OF the field, not the views into its
/// elements, and only the caller holds the views to tell the two apart.
pub(super) fn grown_containers(
    code: &Value,
    data: &Data,
    function: &Function,
    database: Option<&crate::database::Stores>,
) -> HashMap<(u16, u32), ContainerAt> {
    let mut out: HashMap<(u16, u32), ContainerAt> = HashMap::default();
    let mut add = |place: (u16, u32), depth: u8, index: Option<(u32, i32)>| {
        out.entry(place)
            .and_modify(|g| g.merge(ContainerAt::at(depth, index)))
            .or_insert(ContainerAt::at(depth, index));
    };
    code.walk(&mut |v| {
        let Value::Call(d, args) = v else { return };
        let name = data.def(*d).name();
        // @PLN157 § V-m — a fused scalar append (`OpPush<Kind>`) grows its container, named at
        // arg 0 as every spelling below names it.
        let fused = name.starts_with("OpPush");
        if !fused
            && !matches!(
                name,
                "OpNewRecord"
                    | "OpFillKeyed"
                    | "OpPreAllocVector"
                    | "OpAppendVector"
                    | "OpInsertVector"
                    | "OpHashAdd"
                    | "OpSetKeyed"
            )
        {
            return;
        }
        // The container is named through the ONE resolver the view side uses, whatever its
        // spelling: a variable (`v += …`), a field (`w.a += …`), a field of a field
        // (`o.inner.a += …`) or a container inside an element (`vv[0] += …`).  Each spelling
        // matched its own shape here before, and only `OpNewRecord` and the fused push took a
        // field at all — so `w.a += other`, `w.a.insert(…)`, `o.inner.a += [x]` and
        // `vv[0] += [x]` moved the elements under a live view and the view read the freed
        // block, on both backends and in silence (loft#2161).
        let Some(arg) = args.first() else { return };
        let Some((parent, depth)) = named_place_depth(arg, data) else {
            return;
        };
        let index = crate::use_analysis::root_element_index(data, arg);
        if fused || !matches!(name, "OpNewRecord" | "OpFillKeyed") {
            add(parent, depth, index);
            return;
        }
        let (tp_arg, fld_arg) = if name == "OpFillKeyed" {
            (args.get(3), args.get(4))
        } else {
            (args.get(1), args.get(2))
        };
        // `OpNewRecord(parent, tp, fld)` / `OpFillKeyed(parent, src, ktp, tp, fld)` names its
        // container in TWO parts: `fld == u16::MAX`
        // is an append to `parent` itself (`v += [x]`), any other `fld` an append to that
        // FIELD of it (`w.a += [x]` emits `OpNewRecord(w, tp, 1)`).  The field is a NUMBER and
        // a place carries a byte OFFSET, so it is converted — `Stores::field_position` on
        // `tp`, the parent's own struct type — and added to the parent's offset.
        //
        // Without the store the conversion cannot be made, and the field-qualified growth is
        // left UNCOLLECTED rather than widened to the parent: reading the parent alone shakes
        // every view rooted at it whichever field it names, which silently emptied
        // `moros_editor`'s undo stack when growth first counted as a disturbance.
        let fld = match fld_arg.map(Value::unspan) {
            Some(Value::Int(f)) => *f,
            _ => return,
        };
        if fld == i32::from(u16::MAX) {
            add(parent, depth, index);
            return;
        }
        let Some(db) = database else { return };
        let tp = match (arg.unspan(), tp_arg.map(Value::unspan)) {
            (Value::Var(c), fallback) => {
                let def = data.type_def_nr(function.tp(*c).base());
                if def != u32::MAX && data.def(def).known_type() != u16::MAX {
                    data.def(def).known_type()
                } else if let Some(Value::Int(tp)) = fallback
                    && let Ok(tp) = u16::try_from(*tp)
                {
                    tp
                } else {
                    return;
                }
            }
            (_, Some(Value::Int(tp))) => match u16::try_from(*tp) {
                Ok(tp) => tp,
                Err(_) => return,
            },
            _ => return,
        };
        let tp = tp & 0x7fff;
        let off = db.field_position(tp, fld as u16);
        if off == u16::MAX {
            return;
        }
        let field = if depth == 0 {
            add_offset(parent.1, u32::from(off))
        } else {
            parent.1
        };
        add((parent.0, field), depth, index);
    });
    out
}

/// Where a growth or a removal reached its container: the element reads between the container
/// and its root ([`named_place_depth`]), and the literal index of the one nearest the root when
/// every event at that place used the same one ([`crate::use_analysis::root_element_index`]) —
/// the proof a view of a DIFFERENT element is spared on.
///
/// `deepest` is the DEEPEST of the containers merged into one place, where `depth` is the
/// shallowest: a growth moves the bytes of its own container's elements and nothing a further
/// element read reaches (`@FR-B-Disturb`, @C189), so a growth at depth `d` ends the views at
/// depth `d + 1` only — and a place grown at two depths ends the views between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContainerAt {
    pub depth: u8,
    pub index: Option<(u32, i32)>,
    pub deepest: u8,
}

/// Past this many element reads a deepest growth is read as unbounded: a recursive callee
/// composes its own growth one element deeper on every round, and [`ParamDisturbance::merge`]
/// must move one way to a fixed point.
const DEEPEST_BOUND: u8 = 16;

/// @C189 — whether a growth is bounded by [`ContainerAt::deepest`]; `LOFT_NO_GROWTH_REACH=1`
/// ends every place below a grown container again, the first step of a bisect.
pub(crate) fn growth_reach() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_GROWTH_REACH").is_some())
}

impl ContainerAt {
    /// A container reached once, `depth` element reads below its root.
    #[must_use]
    pub fn at(depth: u8, index: Option<(u32, i32)>) -> Self {
        ContainerAt {
            depth,
            index,
            deepest: depth,
        }
    }

    /// Fold a second reach of the same place in: the shallowest depth, the deepest one (past
    /// [`DEEPEST_BOUND`], unbounded), and the literal index only where both agree.
    pub fn merge(&mut self, other: ContainerAt) {
        self.depth = self.depth.min(other.depth);
        self.deepest = self.deepest.max(other.deepest);
        if self.deepest > DEEPEST_BOUND {
            self.deepest = u8::MAX;
        }
        if self.index != other.index {
            self.index = None;
        }
    }
}

/// The PLACES `code` disturbs at the argument `which` picks, for the ops it picks.
///
/// A whole VARIABLE ends every place inside it (`ANY_FIELD`); a FIELD of one ends the places
/// inside THAT field only.  The distinction is the whole reason this answers places rather
/// than variables: `p.va.remove(0)` and `p.vb.remove(0)` both name `p`, and treating either as
/// "everything in `p`" materialises a view whose write lands today.  `grown_containers` records
/// the measurement — collecting the PARENT for a field-qualified growth shook every view rooted
/// at the same variable, and `moros_editor`'s undo stack silently stopped recording.
///
/// Before loft#1401's matrix this collected ONLY a plain `Var`, so a removal reached through a
/// field was not a disturbance at all: `c = p.va[1]; p.va.remove(0)` read the element that
/// shifted in, on both backends and in silence, where the same code with `va` in a local
/// materialises and says so.  The VIEW side already named the place `(p, off_va)` —
/// [`value_view_place`] resolves a projection chain to its place — so only this half was short
/// and the two never met.
///
/// A container reached through a CALL result is still uncollected, and that stays the lower
/// bound it always was.
///
/// Each place comes with where its container sits ([`ContainerAt`]) — `vv[0].remove(0)` is a
/// container one element read deep, which ends `vv[0][1]` and leaves `a = vv[1]` and the slot
/// view `a = vv[0]` alone, the answer a growth of the same container gives (loft#2161).
fn places_named_by(
    code: &Value,
    data: &Data,
    which: &dyn Fn(&str) -> Option<usize>,
) -> HashMap<(u16, u32), ContainerAt> {
    let mut out: HashMap<(u16, u32), ContainerAt> = HashMap::default();
    code.walk(&mut |v| {
        let Value::Call(d, args) = v else { return };
        let Some(at) = which(data.def(*d).name()) else {
            return;
        };
        let Some(arg) = args.get(at) else { return };
        if let Some((place, depth)) = named_place_depth(arg, data) {
            let index = crate::use_analysis::root_element_index(data, arg);
            out.entry(place)
                .and_modify(|c| c.merge(ContainerAt::at(depth, index)))
                .or_insert(ContainerAt::at(depth, index));
        }
    });
    out
}

/// The PLACE an op argument names — a bare variable is the WHOLE variable, anything else is
/// asked of [`base_container_place`].
///
/// One home because two readers need the same answer and the bare-`Var` case is the one a
/// second reader forgets: `OpHashRemove(h, …)` passes its container as a plain `Value::Var`,
/// and `base_container_place` alone answers `None` for that (it resolves PROJECTIONS), so a
/// reader built on it silently sees no removals at all.  Measured — loft#1460's key filter
/// spared nothing until both sides asked this.
pub(super) fn named_place(arg: &Value, data: &Data) -> Option<(u16, u32)> {
    let arg = super::places::peel_walk_vec(arg, data);
    match arg.unspan() {
        Value::Var(c) => Some((*c, ANY_FIELD)),
        other => crate::use_analysis::captured_place(data, other)
            .or_else(|| base_container_place(other, data)),
    }
}

/// @PLN130 F9 — which `&` parameters of `d_nr` its body REMOVES from.
///
/// The mirror of [`reassigned_ref_params`], and needed for the same reason: a `&` parameter
/// is a double indirection into the CALLER's variable, so `all.remove(0)` in the callee
/// renumbers the caller's container. Nothing at the call site says so, which is why the
/// caller needs this fact about the callee rather than a guess from the argument's shape.
///
/// Answered from the callee's IR: an `OpRemoveVector` / `OpRemove` whose container argument
/// is an argument slot declared `RefVar`. Argument slots lead the variable numbering, so the
/// slot number indexes the attribute list. This is the DIRECT answer only; a removal further
/// down reaches the caller through [`removed_params_map`], which closes it over the call graph.
fn removed_ref_params(data: &Data, d_nr: u32) -> HashSet<u16> {
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    let mut out: HashSet<u16> = HashSet::default();
    if def.attributes.is_empty() {
        return out;
    }
    def_body.code.walk(&mut |v| {
        let Value::Call(d, args) = v else { return };
        let arg = match data.def(*d).name() {
            "OpRemoveVector" | "OpKeepVectorRange" | "OpPrependVector" => args.first(),
            "OpRemove" => args.get(1),
            _ => return,
        };
        if let Some(Value::Var(slot)) = arg.map(|a| super::places::peel_walk_vec(a, data).unspan())
            && let Some(a) = def.attributes.get(usize::from(*slot))
            && matches!(a.typedef, Type::RefVar(_))
        {
            out.insert(*slot);
        }
    });
    out
}

/// Every user definition that removes from at least one of its `&` parameters, and which.
///
/// Built once per program rather than re-derived at each call site: the question is asked once
/// per CALL, and a callee body would otherwise be re-walked once per call to it.
pub(super) type RemovedParams = HashMap<u32, HashSet<u16>>;

/// [`RemovedParams`], CLOSED OVER THE CALL GRAPH: a function that forwards its own `&`
/// parameter to something that removes from it removes from it too.
///
/// Without the closure the answer is one frame deep, and the hole is one an author would trip
/// over by refactoring: extracting `all.remove(0)` into a helper makes the refusal disappear and
/// the silent lost write come back (probe 40 cell X7). Closed with a worklist over
/// *"caller `c` passes its own `&` parameter `s` as callee `e`'s parameter `k`"* edges, built in
/// the same pass as the direct removals, so the cost stays one walk of each body plus the
/// propagation.
///
/// A callee reached only through a runtime fn-ref has no edge here and keeps today's behaviour —
/// a lower bound in the safe direction, since the refusal simply does not fire.
pub(super) fn removed_params_map(data: &Data) -> RemovedParams {
    let mut out = RemovedParams::default();
    let mut work: Vec<(u32, u16)> = Vec::new();
    // (callee, its param) -> every (caller, caller's own `&` param) that feeds it.
    let mut forwards: HashMap<(u32, u16), Vec<(u32, u16)>> = HashMap::default();
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        // @PLN249 B10 — a function placed from its header removes what its header says,
        // already closed over what it hands on.
        if let Some(removed) = super::placed_params(data, d_nr, super::FACT_REMOVES) {
            for k in removed {
                if out.entry(d_nr).or_default().insert(k) {
                    work.push((d_nr, k));
                }
            }
            continue;
        }
        if !def.is_loft_defined(def_body) {
            continue;
        }
        for k in removed_ref_params(data, d_nr) {
            if out.entry(d_nr).or_default().insert(k) {
                work.push((d_nr, k));
            }
        }
        if def.attributes.is_empty() {
            continue;
        }
        def_body.code.walk(&mut |v| {
            let Value::Call(callee, args) = v else { return };
            if !data.loft_defined(*callee) {
                return;
            }
            for (i, arg) in args.iter().enumerate() {
                let Ok(i) = u16::try_from(i) else { continue };
                // Only the caller's OWN `&` parameter forwards a reshape upwards; a local
                // container passed down is reshaped inside this frame, not the caller's.
                if let Value::Var(slot) = peel_stack_ref(arg, data)
                    && def
                        .attributes
                        .get(usize::from(*slot))
                        .is_some_and(|a| matches!(a.typedef, Type::RefVar(_)))
                {
                    forwards
                        .entry((*callee, i))
                        .or_default()
                        .push((d_nr, *slot));
                }
            }
        });
    }
    while let Some(key) = work.pop() {
        let Some(ups) = forwards.get(&key) else {
            continue;
        };
        for (caller, slot) in ups {
            if out.entry(*caller).or_default().insert(*slot) {
                work.push((*caller, *slot));
            }
        }
    }
    out
}

/// @PLN130 F2/F8 — why a view had to give up its alias.
///
/// The two causes read differently to an author and have different remedies, so the walk
/// carries which one fired. A view reached by both reports the reshape: that is the cause
/// with something to act on at the container.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ViewCause {
    /// The container is RESHAPED — `v.remove(i)` / `e#remove` renumbers its positions (F2).
    Reshaped,
    /// The container GROWS — an append, an insert or a keyed add can move every element to a
    /// larger record (@FR-B-Disturb's growth).
    Grown,
    /// The container VARIABLE is re-established, so the name stops meaning the store (F8).
    Reassigned,
    /// An out-of-line field is written a value that may be null, which releases the child a
    /// view names (`@FR-B-OutOfLine`).
    Released,
    /// A whole record is written into a place, which releases what the old value owned
    /// (@FR-B-Disturb's fifth event).
    Overwritten,
    /// `@FR-B-Copy` — the place a plain bind names is written by another route while the
    /// binding is live: the binding holds the value AT THE BIND, so it takes its copy there.
    Written,
    /// `@FR-B-Copy` — something writes THROUGH a plain bind: the write lands in the binding's
    /// own copy, never in the place it was read from.
    WrittenThrough,
}

/// One disturbance of a container, as the walk saw it.
///
/// The cause decides the advice line; `line` and `via` exist only so the F9 refusal can point
/// its caret at the statement responsible instead of at the whole function.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "four facts of one event, any of which holds without the others"
)]
pub(super) struct Disturbance {
    pub(super) cause: ViewCause,
    /// Source line of the statement that disturbed the container.
    pub(super) line: u32,
    /// The callee that did the removal, when it was not this frame's own statement.
    pub(super) via: Option<u32>,
    /// The container the view names — carried so a diagnostic can name it without re-deriving
    /// the view→container mapping from a frame that has since closed.
    pub(super) container: u16,
    /// A `Grown` that is the REFILL of a whole-value assignment, `v = [R { n: 5 }]`: a
    /// vector local is given its new value as a `Set` of a fresh store followed by the appends
    /// that fill it, so the disturbance a view sees is the append.  The cause stays `Grown`,
    /// because that is what decides which bindings survive; this only picks the SENTENCE —
    /// "cannot grow `v`" named an act the line does not perform.
    pub(super) replaced: bool,
    /// A `Reassigned` that is a REBUILD of a place below the root, `e.b.parts = [..]`: the
    /// field is given a new value, not the variable.  The cause stays `Reassigned`, which is
    /// what decides which views end; this only picks the SENTENCE — "`e` is reassigned" named
    /// an act the line does not perform, and the overwrite's names the part that is.
    pub(super) rebuilt_part: bool,
    /// `@C193` — a removal that is a callee's hand-over of the container to a function value
    /// it cannot see into: the cause stays `Reshaped`, which decides what ends; this only picks
    /// the SENTENCE, since the callee itself removes nothing.
    pub(super) opaque: bool,
    /// A new value written over the place of a pattern's capture: the capture keeps the value it
    /// matched because that is what it means (`@FR-P-Cap-View`), so the author is not told.
    pub(super) covers: bool,
    /// Non-zero when recorded by a LOOP's whole-body shake: the nesting level of that loop
    /// (1 = outermost).  The shake runs at the loop's head, before the body is walked, so it
    /// stands for a disturbance somewhere INSIDE the body and carries the loop's line.  The
    /// walk of the body CONFIRMS it — replaces it with the disturbing statement's own record —
    /// on every path that passes through that statement; an unconfirmed one ends at the loop's
    /// exit, which the head reaches without passing through the body.
    pub(super) provisional: u8,
}

impl Disturbance {
    /// The cause as the AUTHOR reads it: a refill after a whole-value assignment is a
    /// replacement, whatever mechanism carried it (`Disturbance::replaced`), and a part given
    /// a new value is an overwrite of that part (`Disturbance::rebuilt_part`).
    pub(super) fn reported_cause(&self) -> ViewCause {
        if self.replaced {
            ViewCause::Reassigned
        } else if self.rebuilt_part {
            ViewCause::Overwritten
        } else {
            self.cause
        }
    }
}

/// @PLN164 C3 (@FR-B-Disturb, @FR-B-View) — every definition that GROWS or REMOVES FROM a
/// container reached through one of its parameters, which places, and which cause, CLOSED OVER
/// THE CALL GRAPH.
///
/// `(B-Disturb)`'s events end a place wherever they happen: `(B-Ref-Reshape)` states it
/// outright — *"the disturbance may be in this frame or in anything the frame CALLS … at any
/// depth"* — and `(B-View)` keys its materialise on the same four events, so it inherits the
/// same reach. This is the fact the materialise was missing; see [`ViewWalk::disturb`].
pub type DisturbedParams = HashMap<u32, HashMap<ParamPlace, ParamDisturbance>>;

/// Bit tagging a [`ParamPlace`]'s slot as a closure capture offset (`CAPTURE_SLOT_BIT | (off / 4)`)
/// rather than a visible argument index (`< CAPTURE_SLOT_BIT`).
pub(crate) const CAPTURE_SLOT_BIT: u16 = 0x8000;

/// Bit tagging a [`ParamPlace`]'s slot as a null written into a slot that may be null
/// (`p.q = null`), in the map [`nulled_params_map`] answers alone.  It ends a pattern's capture
/// of the slot (`@FR-P-Cap-View`); a view that is no capture reads the slot (`@FR-L-Null-Which`),
/// so the readers of [`disturbed_params_map`] never meet one.
pub(super) const NULLED_SLOT_BIT: u16 = 0x4000;

/// What a definition does to one place of a parameter: the cause, and where the container
/// sits inside the parameter ([`ContainerAt`]) — `p[0].remove(0)` is a container one element
/// read deep, which ends the caller's views INTO that element and not its view of the element
/// slot, exactly as the same statement written in the caller does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "four facts of one event, any of which holds without the others"
)]
pub struct ParamDisturbance {
    pub cause: ViewCause,
    pub at: ContainerAt,
    /// For a whole record written into the place (`ViewCause::Overwritten`), the bytes it
    /// covers: the views it ends sit at any slot inside them, not only at the place's offset.
    /// `None` for every other event, and for a write whose type the walk could not size.
    pub span: Option<u32>,
    /// `@C187`, `@FR-B-Ref-Reshape` — the event is a call through a function value the
    /// compiler cannot see into (a parameter, a local given two functions): it may grow or
    /// remove, and is counted as the removal.  The refusal names the hand-over, not an event.
    pub opaque: bool,
    /// The place GROWS, whatever `cause` reports: a callee that removes and appends reports
    /// the reshape (the cause with a remedy at the container), and still adds to it — the
    /// one fact a walk over it needs (`@FR-F-Ends`).
    pub grows: bool,
    /// The place is CLEARED — `p.clear()`, or a whole new value `p = [..]`, which lowers to a
    /// clear and appends: every element it held is released, so no position the caller kept
    /// names anything of its after the call, and the refusal's cure is not the index
    /// (`@FR-B-Disturb`).
    pub cleared: bool,
    /// The place is a collection FIELD the body builds again (`p.items = [..]`), which a capture
    /// of the field does not follow (`@FR-P-Cap-View`); `p.items.clear()` empties it in place.
    pub replaced: bool,
}

impl ParamDisturbance {
    /// An event the callee's own body makes: a growth, a removal, a write.
    pub(super) fn event(cause: ViewCause, at: ContainerAt, span: Option<u32>) -> Self {
        ParamDisturbance {
            cause,
            at,
            span,
            opaque: false,
            grows: cause == ViewCause::Grown,
            cleared: false,
            replaced: false,
        }
    }

    /// Fold a second disturbance of the same place in, answering whether anything changed: the
    /// shallower container (it ends more), the literal index only where both agree, and the
    /// reshape over the growth ([`record_cause`]).  Each moves one way only, which is what
    /// ends [`disturbed_params_map`]'s worklist.
    fn merge(&mut self, other: ParamDisturbance) -> bool {
        let before = *self;
        self.at.merge(other.at);
        if other.cause == ViewCause::Reshaped {
            self.cause = ViewCause::Reshaped;
        }
        self.span = match (self.span, other.span) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        self.opaque |= other.opaque;
        self.grows |= other.grows;
        self.cleared |= other.cleared;
        self.replaced |= other.replaced;
        *self != before
    }
}

/// Record `d` at `place`, merged with what is already there; whether the map changed.
fn record_param(
    out: &mut HashMap<ParamPlace, ParamDisturbance>,
    place: ParamPlace,
    d: ParamDisturbance,
) -> bool {
    match out.entry(place) {
        std::collections::hash_map::Entry::Vacant(e) => {
            e.insert(d);
            true
        }
        std::collections::hash_map::Entry::Occupied(mut e) => e.get_mut().merge(d),
    }
}

/// The parameter places `d_nr`'s OWN body disturbs — the direct answer [`disturbed_params_map`]
/// closes over the call graph.
///
/// Read through the same two producers the inline walk uses ([`grown_containers`],
/// [`reshaped_containers`]), so a callee's growth and the caller's own growth cannot be
/// answered by two different readers.  A callee that REBUILDS the field it was handed
/// (`sc.els = [x]` lowers to a clear and then the appends) ends the caller's views into its
/// elements and spares its view of the field, exactly as the same statement written inline
/// does — the caller's walk spares every view at the container's own depth.
///
/// Only places rooted at a VISIBLE argument slot are kept. A container the callee minted itself
/// dies with the callee and no caller can hold a view into it; and the callee's own hidden
/// RETURN BUFFER is an argument slot too, so without that test every record-returning function
/// that builds a vector field reports a disturbance — `fn mk() -> Sc { Sc { els: […] } }` grows
/// `__retbuf.els`, which is the callee BUILDING its result, not a place the caller was already
/// viewing (`@FR-O-Buffer`: the buffer is the caller's store, and the value only becomes the
/// caller's at the bind).
fn disturbed_param_places(
    data: &Data,
    d_nr: u32,
    database: Option<&crate::database::Stores>,
) -> HashMap<ParamPlace, ParamDisturbance> {
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    let mut out: HashMap<ParamPlace, ParamDisturbance> = HashMap::default();
    if def.attributes.is_empty() || matches!(def_body.code, Value::Null) {
        return out;
    }
    let function = &def_body.variables;
    // A REBUILD of a field the callee was handed (`p.els = [x]`: a clear, then the appends)
    // ends the caller's views into its elements and not its view of the field, which is the
    // depth rule the caller's walk applies to every event read off this map — so the clear is
    // reported as what it does to those elements, a removal of all of them.  Subtracted as an
    // overwrite before, which spared the views into the elements too (loft#2161).
    let cleared = cleared_collections(&def_body.code, data, database);
    // A hidden attribute is COMPILER-GENERATED, which is the one test that covers the return
    // buffer and every other `__`-named slot alike; a user parameter is never one.  A promoted
    // result buffer keeps its author's name (`result` in `File.files`), so the name alone does
    // not tell it apart: the attribute's own `hidden` flag does.  Matched by name, because a
    // promoted local's slot is not its attribute's index.
    let visible = |v: u16| {
        function.is_argument(v)
            && !function.is_compiler_generated(v)
            && !def
                .attributes
                .iter()
                .any(|a| a.hidden && a.name == function.name(v))
    };
    // Every depth, each with where its container sits: the caller composes it with the depth
    // of the argument it passed ([`compose_param_at`]) and ends the views the same statement
    // written inline would end.  Kept to depth 0 before, which dropped `p[0].remove(0)` — a
    // removal `main` had reported as one of the whole parameter — and the caller's view of
    // the element that shifted in read the wrong record (loft#2161).
    for (place, at) in grown_containers(&def_body.code, data, function, database) {
        if visible(place.0) {
            let cause = ViewCause::Grown;
            record_param(
                &mut out,
                place,
                ParamDisturbance {
                    cause,
                    at,
                    span: None,
                    opaque: false,
                    grows: true,
                    cleared: false,
                    replaced: false,
                },
            );
        }
    }
    // A place reached by both reports the RESHAPE — the cause with something to act on at the
    // container ([`record_cause`]); [`ParamDisturbance::merge`] keeps it.
    for (place, at) in reshaped_containers(&def_body.code, data, function) {
        if visible(place.0) {
            let cause = ViewCause::Reshaped;
            record_param(
                &mut out,
                place,
                ParamDisturbance {
                    cause,
                    at,
                    span: None,
                    opaque: false,
                    grows: false,
                    cleared: false,
                    replaced: false,
                },
            );
        }
    }
    for (place, d) in cleared {
        if visible(place.0) {
            record_param(&mut out, place, d);
        }
    }
    // A whole record written into a field of a parameter releases what the old value owned,
    // as the same write inline does (`@FR-B-Disturb`'s fifth event).
    for w in overwritten_records(&def_body.code, data, database) {
        if visible(w.place.0) {
            let d = ParamDisturbance::event(ViewCause::Overwritten, w.at, w.size);
            record_param(&mut out, w.place, d);
        }
    }
    if super::capture_keep::enabled() {
        for (place, d) in values_in_place(data, d_nr, database) {
            if visible(place.0) {
                record_param(&mut out, place, d);
            }
        }
        for (w, value_write) in
            cleared_tagged_slots(&def_body.code, data, database, &HashSet::default())
        {
            if !value_write && visible(w.place.0) {
                let d = ParamDisturbance::event(ViewCause::Overwritten, w.at, w.size);
                record_param(&mut out, (w.place.0 | NULLED_SLOT_BIT, w.place.1), d);
            }
        }
    }
    // `@FR-H-Removed`, `@FR-B-OutOfLine` — a null written into a tagged slot of a parameter
    // whose payload is a record of its own frees that record, as `t.left = null` frees an
    // out-of-line child: a view of the payload the caller handed in beside the holder ends.
    // An inline payload's bytes stay, and its view reads them (`@FR-L-Null-Which`).
    for (w, value_write) in
        cleared_tagged_slots(&def_body.code, data, database, &HashSet::default())
    {
        if let Some(pos) = w.homed
            && !value_write
            && visible(w.place.0)
            && w.place.1 != ANY_FIELD
        {
            let d = ParamDisturbance::event(ViewCause::Released, w.at, None);
            record_param(&mut out, (w.place.0, w.place.1 + pos), d);
        }
    }
    if def.closure_record() != u32::MAX {
        for (place, d) in closure_capture_places(data, d_nr, database).0 {
            record_param(&mut out, place, d);
        }
    }
    out
}

/// The new values `d_nr` writes into a place of a parameter where the code holds no copy: a record
/// literal written field by field, and a text of an enum's payload.
fn values_in_place(
    data: &Data,
    d_nr: u32,
    database: Option<&crate::database::Stores>,
) -> Vec<(ParamPlace, ParamDisturbance)> {
    let def_body = data.body(d_nr);
    let mut out = Vec::new();
    let Some(db) = database else { return out };
    for (&root, noted) in &def_body.variables.place_literals {
        for p in noted {
            let at = ContainerAt::at(p.depth, None);
            let size = Some(u32::from(db.size(p.row)));
            let d = ParamDisturbance::event(ViewCause::Overwritten, at, size);
            out.push(((root, p.field), d));
        }
    }
    def_body.code.walk(&mut |v| {
        if let Value::Call(d, args) = v
            && data.def(*d).name() == "OpSetTextReplace"
            && let [holder, off, _] = &args[..]
            && holds_a_variant(holder, data, &def_body.variables, db)
            && let Some(((var, field), depth)) = named_place_depth(holder, data)
        {
            let field = super::places::text_field(field, depth, off);
            let index = crate::use_analysis::root_element_index(data, holder);
            let at = ContainerAt::at(depth, index);
            let d = ParamDisturbance::event(ViewCause::Overwritten, at, Some(4));
            out.push(((var, field), d));
        }
    });
    out
}

/// The captured variable `arg` hands on whole to a `&` parameter, through the temporary that is
/// bound to it, in a capture view ([`capture_view`]).
fn whole_capture(
    arg: &Value,
    captures: &HashMap<u16, u16>,
    data: &Data,
) -> Option<(ParamPlace, ContainerAt)> {
    let Value::Insert(ops) = arg.unspan() else {
        return None;
    };
    let Value::Var(temp) = super::places::peel_stack_ref(ops.last()?, data) else {
        return None;
    };
    ops.iter().find_map(|op| match op.unspan() {
        Value::Set(t, of) if t == temp => match of.unspan() {
            Value::Var(v) if captures.contains_key(v) => {
                Some(((*v, ANY_FIELD), ContainerAt::at(0, None)))
            }
            _ => None,
        },
        _ => None,
    })
}

/// What the closure `d_nr` writes into the values it captured where the code holds no copy
/// ([`values_in_place`]).  Such a place is the closure's record there
/// ([`crate::use_analysis::capture_place`]): the capture's offset and one in the high half, the
/// field inside the captured value in the low half.
fn values_in_captures(
    data: &Data,
    d_nr: u32,
    database: Option<&crate::database::Stores>,
) -> Vec<(ParamPlace, ParamDisturbance)> {
    let function = &data.body(d_nr).variables;
    values_in_place(data, d_nr, database)
        .into_iter()
        .filter(|((root, field), _)| *field != ANY_FIELD && function.label(*root) == "__closure")
        .filter_map(|((_, field), d)| {
            let off = (field >> 16).checked_sub(1)?;
            // No offset is the whole value, or its first field: the bytes written tell the two
            // apart, but not past an element read.
            let inner = match field & 0xffff {
                0 if d.at.depth > 0 => ANY_FIELD,
                inner => inner,
            };
            Some(((CAPTURE_SLOT_BIT | (off / 4) as u16, inner), d))
        })
        .collect()
}

/// Does `holder` name a struct-enum's record?  A captured variable counts as one: a text a pattern
/// captures of a plain record is not written back, so a write to it ends nothing.
fn holds_a_variant(
    holder: &Value,
    data: &Data,
    function: &Function,
    db: &crate::database::Stores,
) -> bool {
    match holder.unspan() {
        Value::Var(v) => matches!(function.tp(*v).peel_link().base(), Type::Enum(_, true, _)),
        of if crate::use_analysis::captured_place(data, of).is_some() => true,
        Value::Call(d, args) if data.def(*d).name() == "OpGetField" => {
            matches!(args.get(2).map(Value::unspan), Some(Value::Int(row))
                if u16::try_from(*row).is_ok_and(|row| db.is_struct_enum(row)))
        }
        _ => false,
    }
}

/// The collections `code` empties, each a place of it: `xs.clear()`, and the clear a collection
/// built again starts with.
fn cleared_collections(
    code: &Value,
    data: &Data,
    database: Option<&crate::database::Stores>,
) -> HashMap<ParamPlace, ParamDisturbance> {
    let mut cleared: HashMap<ParamPlace, ParamDisturbance> = HashMap::default();
    code.walk(&mut |v| {
        let Value::Call(d, args) = v else { return };
        let keyed = data.def(*d).name() == "OpClearKeyed";
        if data.def(*d).name() != "OpClearVector" && !(keyed && clears_collection(args, database)) {
            return;
        }
        let Some(arg) = args.first() else { return };
        if let Some((place, depth)) = named_place_depth(arg, data) {
            let index = crate::use_analysis::root_element_index(data, arg);
            record_param(
                &mut cleared,
                place,
                ParamDisturbance {
                    // What the views into a keyed collection meet is the entries that follow.
                    cause: if keyed {
                        ViewCause::Grown
                    } else {
                        ViewCause::Reshaped
                    },
                    at: ContainerAt::at(depth, index),
                    span: None,
                    opaque: false,
                    grows: false,
                    cleared: !keyed,
                    replaced: matches!(arg.unspan(), Value::Call(..)),
                },
            );
        }
    });
    cleared
}

/// Does this `OpClearKeyed` empty a keyed collection, not a slot that may be null
/// ([`cleared_tagged_slots`])?
fn clears_collection(args: &[Value], database: Option<&crate::database::Stores>) -> bool {
    let (Some(db), Some(Value::Int(kt))) = (database, args.get(1).map(Value::unspan)) else {
        return false;
    };
    usize::try_from(*kt)
        .ok()
        .and_then(|kt| db.types.get(kt))
        .is_some_and(|t| !t.name.starts_with("__nullable<"))
}

/// A closure's body with each capture read `OpGetDbRef(__closure, off)` turned into a variable
/// of its own (typed as a stand-in collection), and the capture slot each such variable is
/// (`CAPTURE_SLOT_BIT | off / 4`).  `None` for a definition that reads no capture.
///
/// The one rewrite both readers take: the disturbance producers below, and the call-side
/// refusal that asks whether an argument is still live where the closure disturbs what it
/// captured (`reshape_refusals`, @C187).
pub(crate) struct CaptureView {
    pub code: Value,
    pub vars: Function,
    pub slot_of_var: HashMap<u16, u16>,
}

pub(crate) fn capture_view(data: &Data, d_nr: u32) -> Option<CaptureView> {
    let def_body = data.body(d_nr);
    let function = &def_body.variables;
    let clos_var = (0..function.count())
        .find(|&v| function.is_argument(v) && function.label(v) == "__closure")?;
    let get_dbref = data.def_nr("OpGetDbRef");
    let mut fn_caps = Function::copy(function);
    let mut slot_of_var: HashMap<u16, u16> = HashMap::default();
    let mut var_of_off: HashMap<i32, u16> = HashMap::default();
    let mut code = def_body.code.clone();
    let cap_tp = Type::Sorted(0, Vec::new(), crate::data::Deps::none());
    code.map_nodes(&mut |n| {
        if let Value::Call(cd, args) = n
            && *cd == get_dbref
            && args.len() >= 2
            && matches!(args[0].unspan(), Value::Var(v) if *v == clos_var)
            && let Value::Int(off) = args[1].unspan()
            && *off >= 0
            && let Ok(q) = u16::try_from(*off / 4)
        {
            let off = *off;
            let cv = *var_of_off
                .entry(off)
                .or_insert_with(|| fn_caps.add_unique("cap", &cap_tp, 0));
            slot_of_var.insert(cv, CAPTURE_SLOT_BIT | q);
            *n = Value::Var(cv);
        }
    });
    (!slot_of_var.is_empty()).then_some(CaptureView {
        code,
        vars: fn_caps,
        slot_of_var,
    })
}

/// For a closure `d_nr`, rewrite `OpGetDbRef(__closure, off)` reads to synthetic variables so the
/// inline disturbance producers and call-forwarding edges answer for captured containers too.
fn closure_capture_places(
    data: &Data,
    d_nr: u32,
    database: Option<&crate::database::Stores>,
) -> (
    HashMap<ParamPlace, ParamDisturbance>,
    Vec<(u32, u16, ParamPlace, ContainerAt)>,
) {
    let Some(CaptureView {
        code,
        vars: fn_caps,
        slot_of_var,
    }) = capture_view(data, d_nr)
    else {
        return (HashMap::default(), Vec::new());
    };
    let mut out: HashMap<ParamPlace, ParamDisturbance> = HashMap::default();
    for (place, at) in grown_containers(&code, data, &fn_caps, database) {
        if let Some(&slot) = slot_of_var.get(&place.0) {
            record_param(
                &mut out,
                (slot, place.1),
                ParamDisturbance::event(ViewCause::Grown, at, None),
            );
        }
    }
    for (place, at) in reshaped_containers(&code, data, &fn_caps) {
        if let Some(&slot) = slot_of_var.get(&place.0) {
            record_param(
                &mut out,
                (slot, place.1),
                ParamDisturbance::event(ViewCause::Reshaped, at, None),
            );
        }
    }
    for (place, d) in cleared_collections(&code, data, database) {
        if let Some(&slot) = slot_of_var.get(&place.0) {
            record_param(&mut out, (slot, place.1), d);
        }
    }
    for w in overwritten_records(&code, data, database) {
        if let Some(&slot) = slot_of_var.get(&w.place.0) {
            record_param(
                &mut out,
                (slot, w.place.1),
                ParamDisturbance::event(ViewCause::Overwritten, w.at, w.size),
            );
        }
    }
    if super::capture_keep::enabled() {
        for (place, d) in values_in_captures(data, d_nr, database) {
            record_param(&mut out, place, d);
        }
    }
    let mut fwd = Vec::new();
    code.walk(&mut |v| {
        let Value::Call(callee, args) = v else { return };
        if !data.loft_defined(*callee) {
            return;
        }
        for (i, arg) in args.iter().enumerate() {
            let Ok(i) = u16::try_from(i) else { continue };
            let handed = call_arg_at(arg, data).or_else(|| whole_capture(arg, &slot_of_var, data));
            let Some((place, at)) = handed else {
                continue;
            };
            if let Some(&slot) = slot_of_var.get(&place.0) {
                fwd.push((*callee, i, (slot, place.1), at));
            }
        }
    });
    (out, fwd)
}

/// [`DisturbedParams`] for the whole program.
///
/// Closed over the call graph by the same worklist [`removed_params_map`] uses, and for the
/// same measured reason: without it the answer is one frame deep, and extracting the append
/// into a helper makes the materialise disappear and the corrupt read come back.
///
/// The forward edge is wider than that one's, because the DISTURBANCE is: a caller forwards a
/// place whenever the argument it passes is rooted at one of its OWN parameter slots, whether
/// that parameter is spelled `&` or not. A plain heap parameter aliases the caller's container
/// exactly as a `&` one does (`calls.md` F-ParamHeap, and probe 40 cell X9 measured it), so
/// keying on the spelling would let an author lose the materialise by taking loft's own
/// `warn_redundant_amp` advice.
///
/// A callee reached only through a runtime fn-ref has no static call edge and keeps today's
/// behaviour — the lower bound, in the direction that costs a materialise rather than a
/// program's meaning.
/// `@C193`, `@C187`, `@FR-B-Ref-Reshape` — the calls through a FUNCTION VALUE in `d_nr`'s body,
/// as [`disturbed_params_map`] reads a call by name: a value that holds one definition (`g =
/// grow`, a lambda bound once) forwards that definition's facts to the parameters it is handed
/// and to the parameters a closure captured (`forwards`); a value that may hold any (a
/// parameter, a local given two functions) may grow or remove from every heap value it is
/// handed, so each place rooted at `d_nr`'s own parameter is answered — the frame's rule
/// (`reshape_refusals`, `ViewWalk`'s `CallRef` arm) applied to the callee.
fn through_fn_values(
    data: &Data,
    d_nr: u32,
    forwards: &mut HashMap<(u32, u16), Vec<(u32, ParamPlace, ContainerAt)>>,
    param_targets: &mut super::fn_param_targets::FnParamTargets<'_>,
) -> Vec<(ParamPlace, ParamDisturbance)> {
    let def_body = data.body(d_nr);
    let function = &def_body.variables;
    let mut opaque = Vec::new();
    if !(0..function.count()).any(|v| matches!(function.tp(v).base(), Type::Function(..))) {
        return opaque;
    }
    let targets = super::phase::collect_fnref_targets(&def_body.code, function);
    let captures = super::phase::collect_fnref_captures(&def_body.code, function, data);
    def_body.code.walk(&mut |v| {
        let Value::CallRef(fv, args) = v.unspan() else {
            return;
        };
        let target = targets
            .get(fv)
            .copied()
            .filter(|&t| t != u32::MAX && data.loft_defined(t));
        // A function-value PARAMETER holds what the program's calls hand it: where each is a
        // named function (`fn_param_targets`), the call answers with their facts, as a local
        // holding one function does.  `LOFT_NO_FN_PARAM_TARGETS=1` reads it as one that may
        // hold any.
        let handed: Vec<u32> = if target.is_none()
            && function.is_argument(*fv)
            && !crate::env_once!(std::env::var_os("LOFT_NO_FN_PARAM_TARGETS").is_some())
        {
            param_targets.targets(d_nr, *fv).unwrap_or_default()
        } else {
            Vec::new()
        };
        if target.is_none() && !handed.is_empty() {
            for &t in &handed {
                for (i, arg) in args.iter().enumerate() {
                    let Ok(i) = u16::try_from(i) else { continue };
                    if let Some((place, at)) = call_arg_at(arg, data)
                        && function.is_argument(place.0)
                    {
                        forwards.entry((t, i)).or_default().push((d_nr, place, at));
                    }
                }
            }
            return;
        }
        if let Some(t) = target {
            for (i, arg) in args.iter().enumerate() {
                let Ok(i) = u16::try_from(i) else { continue };
                if let Some((place, at)) = call_arg_at(arg, data)
                    && function.is_argument(place.0)
                {
                    forwards.entry((t, i)).or_default().push((d_nr, place, at));
                }
            }
            for &(off, cvar) in captures.get(fv).into_iter().flatten() {
                if function.is_argument(cvar)
                    && let Ok(slot) = u16::try_from(off / 4)
                {
                    forwards
                        .entry((t, CAPTURE_SLOT_BIT | slot))
                        .or_default()
                        .push((d_nr, (cvar, ANY_FIELD), ContainerAt::at(0, None)));
                }
            }
            return;
        }
        let Type::Function(params, ..) = function.tp(*fv).peel_link().base() else {
            return;
        };
        for (i, arg) in args.iter().enumerate() {
            let Some(pt) = params.get(i) else { continue };
            if !super::reshape_refusals::may_be_disturbed(data, pt, &mut HashSet::default()) {
                continue;
            }
            if let Some((place, at)) = call_arg_at(arg, data)
                && function.is_argument(place.0)
            {
                let (place, at) = compose_param_at(place, at, ANY_FIELD, ContainerAt::at(0, None));
                let d = ParamDisturbance {
                    cause: ViewCause::Reshaped,
                    at,
                    span: None,
                    opaque: true,
                    grows: false,
                    cleared: false,
                    replaced: false,
                };
                opaque.push((place, d));
            }
        }
    });
    opaque
}

/// `LOFT_TRACE_DISTURB`: one line for a parameter found disturbed, and the callee it was
/// disturbed through.
fn trace_disturbance(
    data: &Data,
    d_nr: u32,
    (slot, off): ParamPlace,
    d: ParamDisturbance,
    via: Option<u32>,
) {
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    let field = if off == ANY_FIELD {
        "whole".to_string()
    } else {
        format!("+{off}")
    };
    let via = via.map_or(String::new(), |c| format!(", via {}", data.def(c).name()));
    let pname = if slot & CAPTURE_SLOT_BIT != 0 {
        format!("capture+{}", (slot & !CAPTURE_SLOT_BIT) * 4)
    } else {
        def_body.variables.name(slot & !NULLED_SLOT_BIT).to_string()
    };
    eprintln!(
        "[disturb] {} {:?} through parameter `{pname}` ({field}, depth {}){via}",
        def.name(),
        d.cause,
        d.at.depth
    );
}

/// The places of its parameters each function disturbs, closed over the call graph.
pub fn disturbed_params_map(
    data: &Data,
    database: Option<&crate::database::Stores>,
) -> DisturbedParams {
    let mut out = nulled_params_map(data, database);
    out.retain(|_, places| {
        places.retain(|(slot, _), _| slot & CAPTURE_SLOT_BIT != 0 || slot & NULLED_SLOT_BIT == 0);
        !places.is_empty()
    });
    out
}

/// [`disturbed_params_map`] with the slots a null is written into beside it, each under its
/// parameter's number with [`NULLED_SLOT_BIT`].
pub(super) fn nulled_params_map(
    data: &Data,
    database: Option<&crate::database::Stores>,
) -> DisturbedParams {
    let mut out = DisturbedParams::default();
    let trace = crate::env_once!(std::env::var_os("LOFT_TRACE_DISTURB").is_some());
    let say = |d_nr, place, d, via| trace_disturbance(data, d_nr, place, d, via);
    let mut work: Vec<(u32, ParamPlace)> = Vec::new();
    // (callee, its param slot) -> every (caller, the caller's own place, where it sits) that
    // feeds it.
    type Forward = (u32, ParamPlace, ContainerAt);
    let mut forwards: HashMap<(u32, u16), Vec<Forward>> = HashMap::default();
    let mut param_targets = super::fn_param_targets::FnParamTargets::new(data);
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        // @PLN249 B10 — a function placed from its header disturbs what its header says,
        // already closed over what it hands on; its callers forward it as any callee's.
        if let Some(fact) = super::placed_fact(data, d_nr, super::FACT_DISTURBS) {
            for (place, d) in fact.map(decode_disturbs).unwrap_or_default() {
                if record_param(out.entry(d_nr).or_default(), place, d) {
                    work.push((d_nr, place));
                }
            }
            continue;
        }
        if !def.is_loft_defined(def_body) {
            continue;
        }
        // By reference: consuming the map runs `RawIntoIter::drop`, whose test of an
        // allocation-less table's `Option<(ptr, Layout, _)>` memcheck reports as a
        // conditional jump on uninitialised bytes, on every run.
        let places = disturbed_param_places(data, d_nr, database);
        let handed = through_fn_values(data, d_nr, &mut forwards, &mut param_targets);
        for (&place, &d) in places.iter().chain(handed.iter().map(|(p, d)| (p, d))) {
            if trace {
                say(d_nr, place, d, None);
            }
            if record_param(out.entry(d_nr).or_default(), place, d) {
                work.push((d_nr, place));
            }
        }
        if def.attributes.is_empty() {
            continue;
        }
        let function = &def_body.variables;
        def_body.code.walk(&mut |v| {
            let Value::Call(callee, args) = v else { return };
            if !data.loft_defined(*callee) {
                return;
            }
            for (i, arg) in args.iter().enumerate() {
                let Ok(i) = u16::try_from(i) else { continue };
                let Some((place, at)) = call_arg_at(arg, data) else {
                    continue;
                };
                // Only a place rooted at the caller's OWN parameter reaches ITS caller; a
                // local container passed down is disturbed inside this frame, where the
                // inline producers already see it.
                if function.is_argument(place.0) {
                    forwards
                        .entry((*callee, i))
                        .or_default()
                        .push((d_nr, place, at));
                }
            }
        });
        if def.closure_record() != u32::MAX {
            for (callee, i, place, at) in closure_capture_places(data, d_nr, database).1 {
                forwards
                    .entry((callee, i))
                    .or_default()
                    .push((d_nr, place, at));
            }
        }
    }
    while let Some((callee, (slot, inner))) = work.pop() {
        let nulled = if slot & CAPTURE_SLOT_BIT == 0 {
            slot & NULLED_SLOT_BIT
        } else {
            0
        };
        let Some(ups) = forwards.get(&(callee, slot ^ nulled)) else {
            continue;
        };
        let Some(&d) = out.get(&callee).and_then(|m| m.get(&(slot, inner))) else {
            continue;
        };
        for &(caller, base, base_at) in ups {
            let ((base_slot, field), at) = compose_param_at(base, base_at, inner, d.at);
            let place = (base_slot | nulled, field);
            let up = ParamDisturbance {
                cause: d.cause,
                at,
                span: d.span,
                opaque: d.opaque,
                grows: d.grows,
                cleared: d.cleared,
                replaced: d.replaced,
            };
            if record_param(out.entry(caller).or_default(), place, up) {
                if trace {
                    say(caller, place, up, Some(callee));
                }
                work.push((caller, place));
            }
        }
    }
    out
}

/// [`removed_params_map`] as a header carries it: per function, the `&` parameters it removes
/// from, closed over calls.
pub(super) fn removes_facts(data: &Data) -> std::collections::HashMap<u32, String> {
    removed_params_map(data)
        .into_iter()
        .filter(|(d, ps)| !ps.is_empty() && data.has_loft_body(*d))
        .map(|(d, ps)| {
            let mut ps: Vec<u16> = ps.into_iter().collect();
            ps.sort_unstable();
            let text: Vec<String> = ps.iter().map(u16::to_string).collect();
            (d, text.join(" "))
        })
        .collect()
}

const CAUSES: [ViewCause; 7] = [
    ViewCause::Reshaped,
    ViewCause::Grown,
    ViewCause::Reassigned,
    ViewCause::Released,
    ViewCause::Overwritten,
    ViewCause::Written,
    ViewCause::WrittenThrough,
];

/// [`disturbed_params_map`] as a header carries it, per function: one entry per place,
/// `slot,offset,cause,depth,deepest,index,span,opaque,grows,cleared` (`cleared`: 1, with 2 added
/// for a place built again), a `-` for an absent index or
/// span, entries apart by a space.  A slot a null is written into has [`NULLED_SLOT_BIT`].
pub(super) fn disturbs_facts(
    data: &Data,
    stores: &crate::database::Stores,
) -> std::collections::HashMap<u32, String> {
    let opt = |v: Option<String>| v.unwrap_or_else(|| "-".to_string());
    nulled_params_map(data, Some(stores))
        .into_iter()
        .filter(|(d, m)| !m.is_empty() && data.has_loft_body(*d))
        .map(|(d, m)| {
            let mut es: Vec<(ParamPlace, ParamDisturbance)> = m.into_iter().collect();
            es.sort_unstable_by_key(|(p, _)| *p);
            let text: Vec<String> = es
                .iter()
                .map(|((slot, off), x)| {
                    let cause = CAUSES.iter().position(|c| *c == x.cause).unwrap_or(0);
                    format!(
                        "{slot},{off},{cause},{},{},{},{},{},{},{}",
                        x.at.depth,
                        x.at.deepest,
                        opt(x.at.index.map(|(a, b)| format!("{a}:{b}"))),
                        opt(x.span.map(|s| s.to_string())),
                        u8::from(x.opaque),
                        u8::from(x.grows),
                        u8::from(x.cleared) + 2 * u8::from(x.replaced)
                    )
                })
                .collect();
            (d, text.join(" "))
        })
        .collect()
}

fn decode_disturbs(text: &str) -> Vec<(ParamPlace, ParamDisturbance)> {
    text.split(' ')
        .filter_map(|e| {
            let f: Vec<&str> = e.split(',').collect();
            let [
                slot,
                off,
                cause,
                depth,
                deepest,
                index,
                span,
                opaque,
                grows,
                cleared,
            ] = f[..]
            else {
                return None;
            };
            let index = match index {
                "-" => None,
                i => {
                    let (a, b) = i.split_once(':')?;
                    Some((a.parse().ok()?, b.parse().ok()?))
                }
            };
            Some((
                (slot.parse().ok()?, off.parse().ok()?),
                ParamDisturbance {
                    cause: *CAUSES.get(cause.parse::<usize>().ok()?)?,
                    at: ContainerAt {
                        depth: depth.parse().ok()?,
                        index,
                        deepest: deepest.parse().ok()?,
                    },
                    span: if span == "-" {
                        None
                    } else {
                        Some(span.parse().ok()?)
                    },
                    opaque: opaque == "1",
                    grows: grows == "1",
                    cleared: matches!(cleared, "1" | "3"),
                    replaced: matches!(cleared, "2" | "3"),
                },
            ))
        })
        .collect()
}

/// `@FR-F-Ends` (@C199) — a `for` over a collection ends of its own unless its body ADDS to it:
/// the walk gives an element added ahead of it in its turn (`@FR-I-Position`, `@FR-I-Resume`).
/// `Grown` events only (`ParamDisturbance::grows`): a removal or a write adds nothing.
///
/// The walked collection's place inside its root variable, and its element depth — the same
/// resolver `(B-Disturb)` names a grown container by, so the two cannot disagree about what a
/// place is.  `None` for a source that names no place (a call's result, a literal).
pub(crate) fn walk_place(source: &Value, data: &Data) -> Option<((u16, u32), u8)> {
    super::places::named_place_depth(source, data)
}

/// Does a container grown at `at` grow the walked one at `depth`?  A growth is kept per place
/// as the shallowest and the deepest depth it reaches ([`ContainerAt`]), so the answer is the
/// range: a place grown at depths 0 and 2 may have grown its depth-1 container too, and a
/// walk is warned rather than missed.
fn grows_at(at: ContainerAt, depth: u8) -> bool {
    at.depth <= depth && depth <= at.deepest
}

/// The body's own growth of the walked collection at `place`, `depth` elements below its root.
pub(crate) fn body_grows(
    body: &Value,
    data: &Data,
    function: &Function,
    database: Option<&crate::database::Stores>,
    place: (u16, u32),
    depth: u8,
) -> bool {
    grown_containers(body, data, function, database)
        .iter()
        .any(|(&p, &at)| super::places::same_place(place, p) && grows_at(at, depth))
}

/// The growth ops [`grown_containers`] counts.
pub(super) fn is_growth_op(name: &str) -> bool {
    name.starts_with("OpPush")
        || matches!(
            name,
            "OpNewRecord"
                | "OpFillKeyed"
                | "OpPreAllocVector"
                | "OpAppendVector"
                | "OpInsertVector"
                | "OpHashAdd"
                | "OpSetKeyed"
        )
}

/// `@FR-I-Replace` — the body a walk over `place` is judged on, when it differs from `body`: the
/// growths that build a REPLACEMENT taken out.  A replace is a rebind of the place's root
/// (`v = [x, 7]`: the rebind, then its pushes), or a statement the parser marked as replacing a
/// walk's source (a `walk replace` block before it: `o.items = [7]`, a clear and its pushes).
/// After one in a block, a growth later in that block, or a call handed the place, fills the new
/// value, and the walk goes on over the collection it started with, which never sees it.  After
/// a rebind every growth of the root counts so; after a marker, which may be another walk's,
/// only the walked place's.  A growth BEFORE the replace, or in another block, is kept: on a
/// round where the replace does not run it grows what the walk walks.  A block that LEAVES the
/// walk — it ends in a `return`, or a `break` of the walk itself — is taken out whole: what it
/// adds is added once, as the walk ends (`return [7]` from a function whose answer is the walked
/// vector writes that vector).  `None` when the body neither replaces nor leaves.
pub(crate) fn walked_body(body: &Value, data: &Data, place: (u16, u32)) -> Option<Value> {
    let root = place.0;
    let marker = |v: &Value| matches!(v, Value::Block(b) if b.name == "walk replace");
    let mut has_replace = false;
    body.walk(&mut |v| has_replace |= marker(v) || matches!(v, Value::Set(r, _) if *r == root));
    if !has_replace && !leaves(body, 0) {
        return None;
    }
    let mut out = body.clone();
    drop_leaving(&mut out, 0);
    if !has_replace {
        return Some(out);
    }
    // Which places a replace fills: a rebind, the root's whole; a marker, the walked place.
    let filled = |p: (u16, u32), rebind: bool| {
        if rebind {
            p.0 == root
        } else {
            super::places::same_place(place, p)
        }
    };
    out.map_nodes(&mut |n| {
        let ops = match n {
            Value::Block(b) => &mut b.operators,
            Value::Insert(ops) => ops,
            _ => return,
        };
        // `Some(true)` after a rebind, `Some(false)` after a marker.
        let mut replaced: Option<bool> = None;
        for op in ops.iter_mut() {
            if matches!(op.unspan(), Value::Set(r, _) if *r == root) {
                replaced = Some(true);
                continue;
            }
            if marker(op.unspan()) {
                replaced = Some(replaced == Some(true));
                continue;
            }
            let Some(rebind) = replaced else { continue };
            // (An element pushed as a record is bound first: `_elm = OpNewRecord(root, …)`.)
            let target = match op.unspan() {
                Value::Set(w, inner) if *w != root => inner.unspan(),
                other => other,
            };
            let fills = match target {
                Value::Call(d, args) if is_growth_op(data.def(*d).name()) => args
                    .first()
                    .and_then(|a| named_place_depth(a, data))
                    .is_some_and(|(p, _)| filled(p, rebind)),
                Value::Call(_, args) | Value::CallRef(_, args) => args
                    .iter()
                    .any(|a| call_arg_at(a, data).is_some_and(|(p, _)| filled(p, rebind))),
                _ => false,
            };
            if fills {
                *op = Value::Null;
            }
        }
    });
    Some(out)
}

/// Whether `b`'s block ends the walk it sits in, `depth` loops inside the walk's body: its last
/// statement is a `return`, or a `break` past every loop between it and the walk.  A `break` of
/// an inner loop (`depth` above its level) goes on with the walk.
fn ends_walk(ops: &[Value], depth: u16) -> bool {
    let last = ops
        .iter()
        .rev()
        .find(|o| !matches!(o.unspan(), Value::Line(_) | Value::Null));
    match last.map(Value::unspan) {
        Some(Value::Return(_)) => true,
        Some(Value::Break(k)) => *k >= depth,
        _ => false,
    }
}

/// Whether a block in `v` leaves the walk ([`ends_walk`]).  `depth` counts the loops crossed.
fn leaves(v: &Value, depth: u16) -> bool {
    let v = v.unspan();
    let inner = match v {
        Value::Block(b) if ends_walk(&b.operators, depth) => return true,
        Value::Loop(_) => depth + 1,
        _ => depth,
    };
    let mut found = false;
    v.for_each_child(&mut |c| found |= leaves(c, inner));
    found
}

/// Take out every block in `v` that leaves the walk ([`leaves`]).
fn drop_leaving(v: &mut Value, depth: u16) {
    let v = v.unspan_mut();
    let inner = match v {
        Value::Block(b) if ends_walk(&b.operators, depth) => {
            *v = Value::Null;
            return;
        }
        Value::Loop(_) => depth + 1,
        _ => depth,
    };
    v.for_each_child_mut(&mut |c| drop_leaving(c, inner));
}

/// Whether the body hands the walked collection to any call — the one case the callee map
/// ([`disturbed_params_map`]) is needed for, so a caller builds it only then.
pub(crate) fn body_hands_place(body: &Value, data: &Data, place: (u16, u32)) -> bool {
    let mut found = false;
    body.walk(&mut |v| {
        let (Value::Call(_, args) | Value::CallRef(_, args)) = v else {
            return;
        };
        if args.iter().any(|a| {
            call_arg_at(a, data)
                .is_some_and(|((slot, off), _)| super::places::same_place(place, (slot, off)))
        }) {
            found = true;
        }
    });
    found
}

/// A callee's growth of the walked collection through the argument the body hands it, composed
/// onto the argument as `(B-Disturb)` composes it ([`compose_param_at`]); a call through a
/// function value handed the collection counts too: the compiler cannot see into one, and an
/// addition is what it would miss.
pub(crate) fn calls_grow(
    body: &Value,
    data: &Data,
    disturbed: &DisturbedParams,
    place: (u16, u32),
    depth: u8,
) -> bool {
    let mut found = false;
    body.walk(&mut |v| match v {
        Value::Call(d, args) => {
            let Some(places) = disturbed.get(d) else {
                return;
            };
            for (&(slot, inner), pd) in places {
                if !(pd.opaque || pd.grows) {
                    continue;
                }
                let Some(arg) = args.get(usize::from(slot)) else {
                    continue;
                };
                let Some((base, base_at)) = call_arg_at(arg, data) else {
                    continue;
                };
                let (p, at) = compose_param_at(base, base_at, inner, pd.at);
                if super::places::same_place(place, p) && grows_at(at, depth) {
                    found = true;
                }
            }
        }
        Value::CallRef(_, args)
            if args.iter().any(|a| {
                call_arg_at(a, data).is_some_and(|(p, _)| super::places::same_place(place, p))
            }) =>
        {
            found = true;
        }
        _ => {}
    });
    found
}
