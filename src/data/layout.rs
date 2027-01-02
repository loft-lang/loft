// Copyright (c) 2022 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I62 — IR data model, what a type occupies

//! What a value of a type occupies on the stack and in a store, tuples member by member, and the
//! questions about its shape that decide it: does it reach a store, own a buffer, have a null, may
//! two parameters name one store.

use super::{Data, LinkedFieldGroup, NarrowIntKind, Type, Value};
use std::fmt::Debug;

///
/// Used by `element_stack_offsets` to pad tuple-element offsets so each
/// element lands on its natural-alignment boundary — a tuple
/// `(byte, integer)` has `_0` at offset 0 and `_1` at offset 8 (not 1).
/// Mirrors the alignment table in `LinkedFieldGroup::group_alignment`'s
/// caller (`Data::tuple_def`) and the database `align` field set by
/// `database::types`.
#[must_use]
pub fn element_stack_align(t: &Type) -> u8 {
    match t {
        // @PLN25 slice (b): `Optional(τ)` aligns like its base (same storage).
        Type::Optional(inner) => element_stack_align(inner),
        Type::Boolean | Type::Enum(_, false, _) => 1,
        Type::Single | Type::Character => 4,
        // P249 — fn-ref slot layout per `variables::size` and
        // `OpVarFnRef`'s `[u8; 20]` read: 8 B d_nr (i64) + 12 B
        // closure DbRef.  The d_nr's i64 alignment dictates the
        // overall slot alignment.
        Type::Function(..) => 8,
        Type::Integer(_) | Type::Float => 8,
        Type::Text(_) => 4,
        Type::Reference(_, _)
        | Type::Vector(_, _)
        | Type::RefVar(_)
        | Type::Sorted(_, _, _)
        | Type::Index(_, _, _)
        | Type::Hash(_, _, _)
        | Type::Radix(_, _, _)
        | Type::Trie(_, _, _)
        | Type::Enum(_, true, _) => 4,
        Type::Tuple(elems) => element_offsets_alignment_max(elems),
        _ => 1,
    }
}

/// Internal: max alignment across a tuple's elements.  Recursive
/// because nested tuples contribute their own max alignment.
fn element_offsets_alignment_max(types: &[Type]) -> u8 {
    types.iter().map(element_stack_align).max().unwrap_or(1)
}

/// Stack width in bytes of a single element type.
/// Uses the same sizing as `variables::size(tp, &Context::Argument)`.
///
/// For tuples this returns the **atomic group size** —
/// alignment-padded so each element lands on its natural-alignment
/// boundary.  Matches `LinkedFieldGroup::group_size`'s packing so
/// the runtime read path (`element_stack_offsets`) and the storage layout
/// (`calculate_positions_with_groups`) agree on every byte offset.
#[must_use]
pub fn element_stack_size(t: &Type) -> usize {
    element_stack_size_in(t, false)
}

/// `@FR-T-Record` — does a tuple LOCAL's frame slot hold each `text` member as the tuple's own
/// text?  The one switch both halves of the layout read: the slot size a tuple variable is
/// given (`variables::size(Tuple, Context::Variable)`) and the member offsets every emitter
/// lays the slot out by (`state::codegen::tuple_slot_owned`).  A by-value tuple parameter and
/// a tuple value on the eval stack stay borrowed either way.
pub const TUPLE_LOCAL_TEXT_OWNED: bool = true;

/// [`element_stack_size`] for a tuple held in an OWNED slot or not.  A `text` member of an
/// owned tuple — a tuple LOCAL's frame slot — is the tuple's own text, a `String`, as a text
/// local is (`variables::size(Text, Context::Variable)`); in a borrowed position — a tuple
/// value on the eval stack, a by-value parameter — it is the `Str` a text argument is
/// (`@FR-T-Record`).  Every other member is the same width either way.
#[must_use]
pub fn element_stack_size_in(t: &Type, owned: bool) -> usize {
    match t {
        // @PLN25 slice (b): `Optional(τ)` shares its base's sentinel storage size.
        Type::Optional(inner) => element_stack_size_in(inner, owned),
        Type::Text(_) if owned => std::mem::size_of::<String>(),
        Type::Boolean | Type::Enum(_, false, _) => 1,
        Type::Single | Type::Character => 4,
        // P249 — fn-ref slot is 20 bytes (8 B d_nr + 12 B closure DbRef);
        // matches `variables::size(Type::Function, _) = 20` and
        // `OpVarFnRef`'s `[u8; 20]` read.  Pre-fix returned 4, which
        // truncated tuple-stored closures and produced garbage on
        // call.
        Type::Function(..) => 20,
        Type::Integer(_) | Type::Float => 8,
        Type::Text(_) => std::mem::size_of::<crate::keys::Str>(),
        Type::Reference(_, _)
        | Type::Vector(_, _)
        | Type::Sorted(_, _, _)
        | Type::Index(_, _, _)
        | Type::Hash(_, _, _)
        | Type::Radix(_, _, _)
        | Type::Trie(_, _, _)
        | Type::Enum(_, true, _)
        // `@FR-O-One-Kind` — every heap value is one `DbRef` on the stack (@C125).
        // A generator handle is a `DbRef` naming its frame (loft#1585); sized 0 here, a tuple
        // member of one overlapped its neighbours.
        | Type::Iterator(..) => std::mem::size_of::<crate::keys::DbRef>(),
        Type::Tuple(elems) => {
            // @PLN114 — the STACK view: one `aligned_stack_step` slot per element,
            // because that is what a push actually advances.  The natural-alignment
            // packing this used to do described neither side — the callee's frame was
            // sized from it while the caller's pushes stepped by 8, so `(P,P)`
            // reserved 24 bytes for a 32-byte push and the callee read its second
            // element 4 bytes early.  Storage is `element_storage_size`'s job now, so
            // widening here no longer costs a byte on the heap.
            elems
                .iter()
                .map(|t| {
                    crate::variables::aligned_stack_step(element_stack_size_in(t, owned) as u32)
                        as usize
                })
                .sum()
        }
        _ => 0,
    }
}

/// The **STORAGE** width of one tuple element, in the record's terms (@PLN114).
///
/// Sibling of [`element_stack_size`]. A tuple has two legitimate layouts and the
/// names must say which is which — they genuinely differ: `(u8, u16)` is **3 bytes
/// stored** and **16 on the stack**. Consulting the wrong one silently is the whole
/// bug class this pair exists to end.
///
/// [`element_size`] reports the **eval-stack** width: `Integer` is 8 bytes flat,
/// because that is what a push occupies regardless of the alias's `size(N)`.  A
/// tuple element stored in a record or a vector is a *field*, so it must be sized
/// the way a field is — `IntegerSpec::byte_width`, the one home for the storage
/// width (`forced_size` first, else the range).  Using the stack width for storage
/// is what makes `(u8, u16)` occupy 16 bytes where `struct { a: u8, b: u16 }`
/// occupies 3.
///
/// `@FR-L-Align` (@C138) — every element sits on its natural boundary
/// ([`element_storage_align`]), and a nested tuple's size is a multiple of its own
/// alignment, exactly as the layout routine places a `__tuple<…>` record's members.
#[must_use]
pub fn element_storage_size(t: &Type) -> usize {
    match t.base() {
        Type::Integer(spec) => spec.byte_width(true) as usize,
        Type::Tuple(elems) => {
            let offsets = element_storage_offsets(elems);
            let end = elems
                .iter()
                .zip(&offsets)
                .map(|(e, o)| o + element_storage_size(e))
                .max()
                .unwrap_or(0);
            end.next_multiple_of(element_storage_align(t))
        }
        // Measured against the record oracle: `(u8, text)` is 5 bytes, so a stored
        // `text` element is the 4-byte heap pointer, NOT the 16-byte stack `Str`.
        // `read_tuple_at_wide` says the same ("text: 4-byte heap-pointer") and
        // inflates it to a `Str` for the worker slot.
        Type::Text(_) => 4,
        // A stored fn-ref is EIGHT bytes: `parser/mod.rs`'s `get_val` documents the
        // shape — "storage is two database fields per loft attribute: `<attr>` 4B
        // i32 d_nr, `<attr>__closure_rec` 4B vector header at pos+4".  The 20-byte
        // figure is the STACK slot (8B d_nr + 12B closure DbRef), which `get_val`
        // reconstructs from these two halves.  Reserving only 4 truncates the
        // closure half and the fn-ref reads back wrong.
        Type::Function(..) => 8,
        other => element_stack_size(other),
    }
}

/// The natural alignment of a tuple element as STORED — the alignment the layout routine
/// gives the matching field of a `__tuple<…>` record: a narrow integer its own width, a
/// text or a record pointer 4, a nested tuple its largest member's.
#[must_use]
pub fn element_storage_align(t: &Type) -> usize {
    match t.base() {
        Type::Integer(spec) => spec.byte_width(true) as usize,
        Type::Tuple(elems) => elems.iter().map(element_storage_align).max().unwrap_or(1),
        Type::Function(..) => 4,
        other => element_stack_align(other) as usize,
    }
}

/// Element offsets in the **STORAGE** (record) layout: each element at the next position
/// its [`element_storage_align`] divides (`@FR-L-Align`, @C138).  Sibling of
/// [`element_stack_offsets`]; the layout of the `__tuple<…>` record is the authority, and
/// `tests/layout_alignment.rs` holds the two to the same answer.
#[must_use]
pub fn element_storage_offsets(types: &[Type]) -> Vec<usize> {
    // `@FR-L-Tuple` — the record's own packing, largest alignment first
    // (`LinkedFieldGroup::record_member_offsets`), so the two agree byte for byte.
    let sa: Vec<(u16, u8)> = types
        .iter()
        .map(|t| {
            (
                element_storage_size(t) as u16,
                element_storage_align(t) as u8,
            )
        })
        .collect();
    LinkedFieldGroup::record_member_offsets(&sa)
        .0
        .into_iter()
        .map(usize::from)
        .collect()
}

/// Byte offset of each element in a tuple-like layout.
/// Element *i* starts at `offsets[i]`; total size is `element_stack_size(&Type::Tuple(types))`.
///
/// **Alignment-aware**: each element is placed at the next position
/// that satisfies its natural alignment.  For `(byte, integer)`,
/// returns `[0, 8]` (not `[0, 1]`) — `_1` (integer, align 8) needs
/// an 8-byte boundary, so 7 bytes of padding follow `_0`.
///
/// Enforces the STACK half of @FR-L-Tuple.  A tuple has two layout views and the rule
/// requires them to compute the SAME offsets: this one, and the STORAGE view (the
/// synthetic `__tuple<…>` struct via `calculate_positions_with_groups`, read back by
/// [`stored_tuple_offsets`]).  This function matches
/// `LinkedFieldGroup::group_member_offsets` exactly, which is what makes them agree.
///
/// ⚠ Picking the wrong view does not fail — it returns a plausible offset from the other
/// model.  @PLN114 split the one ambiguous `element_offsets` into these two named
/// functions so a call site has to say which it means.
#[must_use]
pub fn element_stack_offsets(types: &[Type]) -> Vec<usize> {
    element_stack_offsets_in(types, false)
}

/// [`element_stack_offsets`] for a tuple held in an OWNED slot or not — see
/// [`element_stack_size_in`]: only a `text` member's width differs.
#[must_use]
pub fn element_stack_offsets_in(types: &[Type], owned: bool) -> Vec<usize> {
    let mut offsets = Vec::with_capacity(types.len());
    let mut pos: usize = 0;
    for t in types {
        offsets.push(pos);
        // @PLN114 — one stepped slot per element; see `element_stack_size`.
        pos +=
            crate::variables::aligned_stack_step(element_stack_size_in(t, owned) as u32) as usize;
    }
    offsets
}

/// Resolve per-element byte offsets for a STORED tuple via the synthetic
/// `__tuple<…>` struct's post-finish field positions.
///
/// Enforces the STORAGE half of @FR-L-Tuple — the twin of [`element_stack_offsets`],
/// which the rule requires to agree with it byte for byte.
///
/// Returns `Some(offsets)` when:
/// - `tuple_def` has registered the synthetic struct, AND
/// - `Stores::finish_type` has assigned `position` to every field
///   (i.e. layout has been finalised).
///
/// Returns `None` in any other situation (struct not yet registered,
/// not yet finished, or wrong arity) so callers can fall back to
/// `element_stack_offsets` for early-parse paths.
///
/// **Why this exists**: storage reads / writes for tuple elements MUST
/// use the same field offsets that ordinary struct fields use via
/// `OpGetInt` / `OpSetInt`.  Routing through the synthetic struct's
/// finished layout (rather than recomputing via `element_stack_offsets`)
/// means any divergence between the two paths is detected immediately
/// — and keeps a single source of truth for stored-tuple field
/// offsets.
#[must_use]
pub fn stored_tuple_offsets(
    data: &Data,
    database: &crate::database::Stores,
    elems: &[Type],
) -> Option<Vec<u16>> {
    let def_nr = data.def_nr(&data.tuple_key(elems));
    if def_nr == u32::MAX {
        return None;
    }
    stored_tuple_offsets_for_def(data, database, def_nr, elems.len())
}

/// Does this tuple member type carry a `fn(…)` anywhere inside it?
///
/// A fn-ref value is the PAIR — an 8-byte d_nr plus a 12-byte closure DbRef — while a
/// non-capturing source lowers to the d_nr alone, so only the DESTINATION can ask for the
/// whole slot to be built.  The member that needs asking can sit at any depth, which is
/// why this sees through nested tuples: reading only the top level is what left
/// `((dbl, 1), "z")` broken after the flat case was fixed.
///
/// Both backends decide with THIS function — the interpreter when it pushes a tuple
/// literal's members and the native emitter when it hands declared element types down to a
/// nested member.  One list, on purpose: two copies of a tuple element list once
/// disagreed, and this is the same hazard.
#[must_use]
pub fn tuple_carries_fn_ref(tp: &Type) -> bool {
    match tp.base() {
        Type::Function(..) => true,
        Type::Tuple(inner) => inner.iter().any(tuple_carries_fn_ref),
        _ => false,
    }
}

/// Same as [`stored_tuple_offsets`] but with the synthetic struct's
/// `def_nr` already resolved.  Use when the caller already has the
/// def_nr (e.g. parser sites that called `tuple_def` directly).
#[must_use]
pub fn stored_tuple_offsets_for_def(
    data: &Data,
    database: &crate::database::Stores,
    def_nr: u32,
    expected_arity: usize,
) -> Option<Vec<u16>> {
    if def_nr == u32::MAX {
        return None;
    }
    let known_type = data.def(def_nr).known_type;
    if (known_type as usize) >= database.types.len() {
        return None;
    }
    let parts = &database.types[known_type as usize].parts;
    let fields = match parts {
        crate::database::Parts::Struct(f) | crate::database::Parts::EnumValue(_, f) => f,
        _ => return None,
    };
    if fields.len() != expected_arity {
        return None;
    }
    let mut out = Vec::with_capacity(fields.len());
    for f in fields {
        if f.position == u16::MAX {
            return None;
        }
        out.push(f.position);
    }
    Some(out)
}

/// `(offset, index)` pairs for elements that need cleanup on scope exit
/// (text, reference, vector, collection, struct-enum).
#[must_use]
/// Is this assignment the null-sentinel DETACH that `Scopes::convert` emits?
///
/// A detach stops a literal-backing accumulator naming a store the frame does not own.  It
/// produces no store and asserts nothing about who owned the one being left, so every site
/// that frees *"the store this binding is displacing"* must decline it: that free is licensed
/// by the binding having OWNED what it moves off, which a detach does not claim.
///
/// ⚠ BOTH halves are load-bearing, and the target is the half that is easy to drop.  A
/// user-visible `= null` on a NULLABLE collection lowers to the same bare
/// `OpNullRefSentinel()` call, and that one displaces a store the frame really does own — so
/// keying on the value alone suppresses a free the language owes, and four nullable keyed
/// locals leaked in one corpus file.  Only a `__kvb_N` / `__vdb_N` accumulator is ever the
/// target of a detach, so [`crate::variables::owns_literal_backing_store`] is what separates
/// the two spellings of one call.
///
/// One home, read by BOTH displacement frees through `Function::owns_displaced_store` — the
/// C's `displacing_rebind` and `state::codegen`'s `owned_ref` — because a shape one backend excludes and the other
/// does not is the divergence @FR-O-NoDiverge forbids.  The native gate already names the
/// shape it wants in prose (*"a fresh-store-producing rhs"*); a sentinel call is not one, and
/// this is that sentence made checkable.
pub fn is_null_sentinel_detach(
    var: u16,
    value: &Value,
    data: &Data,
    function: &crate::variables::Function,
) -> bool {
    // A `__ref_`/`__rref_` work-ref assigned the bare sentinel is the scope scan's DISARM:
    // the scan writes it only after the store the work-ref named is already released
    // (the owned→view transition free, a tuple element free) or ADOPTED by the binding the
    // construction delivered to — so the write displaces nothing the work-ref
    // still owns.  The displacement free fired here regardless, and on the adoption shape it
    // freed the store the binding had just taken: the scope-end hook then read freed memory.
    // A closure record local assigned the sentinel is `@FR-L-CapKeep`'s hand-over: the record
    // it held is now the fn-ref's that still names it (loft#1636).  So is a `??` temp's: the
    // scope scan disarms `__ncc_N` once it has handed the store the temp held to a closure's
    // owner slot (`Scopes::owner_slot_handoff`); the parser frees that temp itself
    // before every reassignment and never writes it the bare sentinel.
    // A local whose one bind adopts its callee's record (`deferred_first_bind`) is let go the
    // same way: `@FR-R-HostStore`'s result clause detaches a result once a field adopted it
    // (`host_result::adopt_and_release`), and the store lives on for the answer.
    let name = function.label(var);
    (crate::variables::owns_literal_backing_store(name)
        || name.starts_with("__ref_")
        || name.starts_with("__rref_")
        || name.starts_with("__ncc_")
        || name.starts_with("___clos_")
        || function.is_deferred_first_bind(var))
        && matches!(value.unspan(), Value::Call(nr, args)
            if args.is_empty() && data.def(*nr).name() == "OpNullRefSentinel")
}

pub fn owned_elements(types: &[Type]) -> Vec<(usize, usize)> {
    let offsets = element_stack_offsets(types);
    let mut result = Vec::new();
    for (i, t) in types.iter().enumerate() {
        // The store-backed set plus `text`, which owns a heap `String` rather than a store.
        // Asked through [`is_dbref`] rather than restated — that function's own doc says a
        // hand-spelled copy drifts short by the five keyed collections, and this was a copy.
        //
        // Peeled: `Optional(τ)` occupies τ's slot exactly (@FR-L-Null), so a `(integer, S?)`
        // element carries the same `DbRef` as `(integer, S)` and owns the same store.
        let base = t.base();
        if is_dbref(base) || matches!(base, Type::Text(_)) {
            result.push((offsets[i], i));
        }
    }
    result
}

/// May a `&(…)` reference tuple — a `__tuple<…>` RECORD (`@FR-T-Ref-Rep`) — hold an element of
/// this type?  Enforces @FR-T-Ref-El.  Everything a struct field can hold, which is what the
/// `__tuple<…>` record is; what it cannot is what `tuple_def` cannot spell or lay out as a
/// field: a nullable element (its `?` does not survive the synthetic name), a fn-ref, and a
/// nested tuple.  Those stay refused, and the refusal names them (tuples.md T-Ref-El).
#[must_use]
pub fn ref_tuple_record_element_ok(tp: &Type) -> bool {
    !matches!(tp, Type::Optional(_) | Type::Function(..) | Type::Tuple(_))
}

/// `@FR-T-Ref-Rep` — is a `&(…)` over these members the `__tuple<…>` RECORD?  Every `&(…)` the
/// record can lay out is: a scalar-only one as much as one with a heap member, so a
/// link names a tuple local, a vector element and a struct field the same way, as a `&S` names
/// a record.  What the record cannot spell ([`ref_tuple_record_element_ok`]) is refused where
/// the `&` is written.  The ONE answer: the type, the local's build and the link bind ask it.
#[must_use]
pub fn ref_tuple_is_record(elems: &[Type]) -> bool {
    !elems.is_empty() && elems.iter().all(ref_tuple_record_element_ok)
}

/// `@FR-N-Opt`'s side condition: does τ have a value to spend on ABSENCE?
///
/// `τ?` is well-formed only for a τ that can REPRESENT absence — a reserved sentinel
/// (`@FR-L-Null`) or a discriminant (`@FR-L-Null-Tag`).  Either suffices, and which one a τ gets
/// is layout's question: a `value struct` is stored inline and carries the tag, so it HAS a null
/// (owner ruling 2026-09-08).  Two type formers have neither.  A TUPLE is its members' bytes,
/// with no reserved value and no room for a discriminant — `tuples.md (T-Absent)` rules that an
/// absent tuple is a PRESENT tuple of null members, so no `(τ, τ)?` exists even in flight.  A
/// FUNCTION type is the second: a fn-ref is a `(d_nr, closure)` pair with no spare encoding, and
/// the language has no spelling for one anyway.
///
/// ⚠ **This is a side condition on a FORMATION rule, so every rule that CONSTRUCTS a `τ?` owes
/// it** — `(N-Domain)`'s index, `(N-Chain)`'s projection, `(Col-Lookup)`'s keyed miss — and not
/// only the declaration that spells one.  It had no implementation at all until now: it was
/// re-derived inline at the sites that happened to ask, with a DIFFERENT list each time, and two
/// of the four asked nothing.  Measured on that state: `v[i]` on a `vector<fn() -> integer>` by a
/// plain variable index minted `fn?`, and because `gen_set_first_at_tos` tests `Type::Function`
/// BARE the wrapper hid the fn-ref branch from it — an internal compiler error on both backends
/// for a program the rules never permitted to have that type.  The same index minted
/// `(integer, text)?`, which `(T-Absent)` says cannot exist.
///
/// So call this rather than restating it.  A restated list is the `is_dbref` failure mode below
/// with a rule attached: short by one former is not a compile error anywhere, it just mints a
/// type nothing downstream expects.
#[must_use]
pub fn has_null(tp: &Type) -> bool {
    !matches!(tp.base(), Type::Function(..) | Type::Tuple(_))
}

/// Should a rule that CONSTRUCTS a `τ?` actually wrap this τ — the CODE's answer, which differs
/// from the rule's at exactly one former.
///
/// [`has_null`] is `(N-Opt)`'s answer and says a TUPLE has no `τ?`.  That is not the same as
/// "a tuple has no absence": `tuples.md (T-Absent)` gives it one, the member-nullable tuple
/// `optional((τ₁, …, τₙ)) ≡ (τ₁?, …, τₙ?)`.  So the cure for a tuple is to build THAT form, not
/// to stop marking absence — and building it is `tuples.md D-tup-10`, six or seven pieces
/// (`Type::optional`'s own arm, the `== null` home, `??`, `?`, the typed decoder) whose entry
/// says outright that the one-arm change must not be landed alone.
///
/// ⚠ **Measured 2026-09-09, which is why this predicate exists rather than one.**  Making the
/// constructors ask `has_null` alone types an out-of-range `vector<(integer, text)>` read
/// `(integer, text)` — non-null members, holding nulls, with no diagnostic.  That is WORSE than
/// the `Optional(Tuple)` the rule forbids, because the forbidden type at least says *absent*:
/// it trades a type the language cannot spell for a type that lies about what it holds.  A
/// FUNCTION has no such second form — there is no member to make nullable and no spelling for a
/// nullable fn-ref — so `has_null` is complete for it, and the two answers coincide everywhere
/// except the tuple.
///
/// ⚠ **Not a temporary carve-out.**  This line read *"the gap between the two IS `D-tup-10`, and
/// it closes by deleting this function"* until 2026-09-16, when the owner's option-2 ruling on
/// that entry made the in-flight spelling permanent: `(T-Absent)` refuses `(τ₁, …, τₙ)?` at
/// every DECLARATION and has the compiler carry an absence that ARRIVES with the `?` on the
/// OUTSIDE.  So the two predicates answer two different questions and both stay — `has_null`
/// whether a `τ?` may be DECLARED for this τ, this one whether absence may be MARKED for it in
/// flight.  What `D-tup-10` still carries is the `?` discharge on a member-nullable tuple.
#[must_use]
pub fn constructs_optional(tp: &Type) -> bool {
    has_null(tp) || matches!(tp.base(), Type::Tuple(_))
}

/// Is `tp` carried as a `DbRef` — a handle into a store rather than an inline value?
///
/// The authority is the layout: [`element_stack_size`] gives exactly these eight
/// `size_of::<DbRef>()`, and any site deciding "does this travel as a handle?" is asking
/// that same question.
///
/// Enforces @FR-Col-Store (the store-backed set) and @FR-L-Scalar's complement.
///
/// ⚠ Spelled inline, this list drifts SHORT in one specific way: the three obvious kinds
/// (`Reference` / `Vector` / struct-`Enum`) get written and the five keyed collections are
/// forgotten, because they are reached by key and do not look like references at the call
/// site.  A short list is not a compile error anywhere — it routes a handle down the
/// scalar path — so call this function rather than restating it.
///
/// `Parser::is_heap_handle` is the same question with a `.base()` peel, and delegates here.
///
/// ⚠ **This one does NOT peel, and that is measured rather than chosen.**  `@FR-N-Shape` says a
/// shape question answers alike for `τ` and `τ?`, so peeling here is what the rule asks for — and
/// it is not landable at the verb: measured over the corpus, the peel moves 102 files and breaks
/// **12** guards, because at least thirteen callers use the bare answer as a NULLABILITY test.
/// They ask *"is this a non-null heap slot?"* and get it from this predicate's blindness instead
/// of from a `?` test of their own, so peeling silently re-points store-lifetime and null-gate
/// decisions.  Splitting those callers is a walk of its own; until then, a site that wants the
/// SHAPE writes `is_dbref(tp.base())` (or `Parser::is_heap_handle`) and a site that wants
/// non-nullness spells that test beside it.
#[must_use]
pub fn is_dbref(tp: &Type) -> bool {
    matches!(
        tp,
        Type::Reference(_, _)
            | Type::Vector(_, _)
            | Type::Sorted(_, _, _)
            | Type::Index(_, _, _)
            | Type::Hash(_, _, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _)
            | Type::Enum(_, true, _)
    )
}

/// [`is_dbref`], or a generator handle: every value a tuple slot moves as one 12-byte `DbRef`.
/// A handle names a frame in the coroutine table rather than a store, so it answers no store
/// question and stays out of `is_dbref`; a tuple member of one ended in an internal compiler
/// error at the first put (loft#1585).
#[must_use]
pub fn is_dbref_slot(tp: &Type) -> bool {
    is_dbref(tp) || matches!(tp, Type::Iterator(..))
}

/// How many HEAP LEAVES a tuple type holds, counting THROUGH nested tuples.
///
/// The pre-order this counts in is the order a tuple's members are laid out and the order
/// its dep list runs in, so it is also the ordinal a leaf is addressed by
/// (`scopes::tuple_leaf_at`) and the index [`tuple_own_backings`] records against.  One home
/// for all three: a second spelling of this walk could only agree by accident, and the
/// ordinal it produces addresses a store.
#[must_use]
pub fn tuple_heap_leaves(tp: &Type) -> usize {
    match tp.base() {
        Type::Tuple(elems) => elems.iter().map(tuple_heap_leaves).sum(),
        other => usize::from(is_dbref(other)),
    }
}

/// The single dep each of a tuple type's heap leaves carries of its OWN, in
/// [`tuple_heap_leaves`] pre-order — `None` when `tp` is not a tuple with heap leaves.
///
/// A tuple has no dep list of its own, so the deps of a freshly built tuple LITERAL sit in
/// its members, one per member that carries one: `(s, w)` spells
/// `(ref(S)["__ref_1"], text["w"])`, where `__ref_1` backs the record member and `w` is what
/// the text member borrows.  That is the pairing every store-lifetime decision about a member
/// needs, and it survives only until the variable is given the union
/// (`Vars::depend_on_all`), which writes the whole list into every member.
///
/// `u16::MAX` marks a leaf this cannot name — one carrying no dep, or already carrying more
/// than one — so the position of the leaves that CAN be named is still right.  A reader must
/// treat that entry as "no answer" rather than as a variable number, which is the same
/// convention a dep list itself uses for the share marker.
#[must_use]
pub fn tuple_own_backings(tp: &Type) -> Option<Vec<u16>> {
    if !matches!(tp.base(), Type::Tuple(_)) {
        return None;
    }
    let mut out = Vec::new();
    collect_own_backings(tp, &mut out);
    // A tuple type NO leaf of which names a backing says nothing about the pairing — the
    // declared type of `t: (S?, text) = …` before the value's deps are carried across is
    // exactly that, every member empty.  Answering `[MAX, MAX]` would make it an assignment
    // that DISAGREES with the real one, which is not what an empty annotation is.
    (out.iter().any(|d| *d != u16::MAX)).then_some(out)
}

fn collect_own_backings(tp: &Type, out: &mut Vec<u16>) {
    match tp.base() {
        Type::Tuple(elems) => {
            for e in elems {
                collect_own_backings(e, out);
            }
        }
        other if is_dbref(other) => {
            let own = other.depend();
            out.push(if own.len() == 1 && own[0] != u16::MAX {
                own[0]
            } else {
                u16::MAX
            });
        }
        _ => {}
    }
}

/// Does a value of this type REACH a store — directly, or through a tuple element?
///
/// [`is_dbref`] answers the direct question and says `false` for a `Type::Tuple`, which is
/// right: a tuple is a stack value and holds no handle of its own.  Its ELEMENTS each may,
/// though, so a site asking *"does this binding reach a store?"* — a borrow to record, a
/// free to emit — has to look inside, and `is_dbref` alone silently answers "no" for
/// `(integer, S)`.  That is a whole spelling of the question falling outside the set, not
/// an edge: it is why a `for` over a generator yielding `(integer, S)` bound its loop
/// variable as an OWNER and whole-store-freed the generator's frame once per iteration.
///
/// The store-membership half of @FR-Col-Store, asked as a REACH question rather than a
/// layout one.  Recursive, because a tuple element may itself be a tuple.  `Optional` is
/// peeled (`.base()`): a `S?` occupies `S`'s slot and carries the same handle (@FR-L-Null).
///
/// `text` is deliberately NOT here.  It owns a heap `String` rather than a store, and the
/// two are released by different ops on different rules — [`owned_elements`] is the home
/// for the wider "needs cleanup" set that spans both.
#[must_use]
pub fn holds_dbref(tp: &Type) -> bool {
    let base = tp.base();
    is_dbref(base) || matches!(base, Type::Tuple(elems) if elems.iter().any(holds_dbref))
}

/// Can a value of type `from` be, or hold inside it, a value shaped like one of `goals`
/// — through vector elements, tuple members, struct fields and enum variants?  Types
/// compare by SHAPE (a record by its definition, a number by its kind), so a narrowed
/// integer and its plain spelling are one.  An unresolved or opaque type answers `true`:
/// every caller asks to rule a sharing OUT, so the unknown answer is the one that keeps it.
#[must_use]
pub fn type_may_hold(data: &Data, from: &Type, goals: &[Type]) -> bool {
    fn shape_eq(a: &Type, b: &Type) -> bool {
        match (a.base(), b.base()) {
            (Type::Vector(x, _), Type::Vector(y, _)) => shape_eq(x, y),
            (
                Type::Reference(x, _) | Type::Enum(x, true, _),
                Type::Reference(y, _) | Type::Enum(y, true, _),
            ) => x == y,
            (Type::Tuple(x), Type::Tuple(y)) => {
                x.len() == y.len() && x.iter().zip(y).all(|(p, q)| shape_eq(p, q))
            }
            (x, y) => std::mem::discriminant(x) == std::mem::discriminant(y),
        }
    }
    let mut seen: Vec<u32> = Vec::new();
    let mut work = vec![from];
    while let Some(t) = work.pop() {
        let t = match t {
            // A wrapper says nothing about what its value can hold, so it is looked
            // through — `τ?` included (`@FR-N-Shape`): a nullable view of the destination
            // holds it as surely as a plain one, and a wrapper inside another is peeled
            // on the next turn.
            Type::RefVar(b) | Type::Rewritten(b) | Type::Optional(b) => {
                work.push(b);
                continue;
            }
            other => other,
        };
        if goals.iter().any(|g| shape_eq(t, g)) {
            return true;
        }
        match t.base() {
            Type::Vector(e, _) => work.push(e),
            Type::Tuple(ms) => work.extend(ms),
            Type::Reference(d, _)
            | Type::Enum(d, true, _)
            | Type::Sorted(d, _, _)
            | Type::Index(d, _, _)
            | Type::Hash(d, _, _)
            | Type::Radix(d, _, _)
            | Type::Trie(d, _, _) => {
                if seen.contains(d) {
                    continue;
                }
                seen.push(*d);
                for r in std::iter::once(*d).chain(data.children_of(*d)) {
                    work.extend(data.def(r).attributes.iter().map(|a| &a.typedef));
                }
            }
            Type::Unknown(_) | Type::Function(..) | Type::Iterator(..) => return true,
            _ => {}
        }
    }
    false
}

/// Can a value of type `from` hold, anywhere inside it, a STORED REFERENCE — a
/// `reference<T>` field (`@FR-B-Ref-StoredRef`), which points into a store the value does
/// not own?  Such a value reaches a store that no dependency of its variable names.  An
/// unresolved or opaque type answers `true`, as in [`type_may_hold`].
#[must_use]
pub fn type_holds_stored_ref(data: &Data, from: &Type) -> bool {
    any_stored_ref(data, from, true, &|_| true)
}

/// Can a stored reference inside a value of type `from` lead to a value of type `to`?  What is
/// reached through it lies in no store the value owns (`@FR-B-Ref-StoredRef`).
#[must_use]
pub fn stored_ref_leads_to(data: &Data, from: &Type, to: &Type) -> bool {
    any_stored_ref(data, from, false, &|target| {
        type_may_hold(data, target, std::slice::from_ref(to))
    })
}

/// Is there a stored reference anywhere inside a value of type `from` whose type `wanted` takes?
/// A type that says nothing about what it holds answers `opaque`.
fn any_stored_ref(data: &Data, from: &Type, opaque: bool, wanted: &dyn Fn(&Type) -> bool) -> bool {
    let mut seen: Vec<u32> = Vec::new();
    let mut work = vec![from];
    while let Some(t) = work.pop() {
        let t = match t {
            Type::RefVar(b) | Type::Rewritten(b) | Type::Optional(b) => {
                work.push(b);
                continue;
            }
            other => other,
        };
        // The field's type carries the share marker (`u16::MAX`) that selects its layout.
        if matches!(t.base(), Type::Reference(_, _)) && t.depend().contains(&u16::MAX) && wanted(t)
        {
            return true;
        }
        match t.base() {
            Type::Vector(e, _) => work.push(e),
            Type::Tuple(ms) => work.extend(ms),
            Type::Reference(d, _)
            | Type::Enum(d, true, _)
            | Type::Sorted(d, _, _)
            | Type::Index(d, _, _)
            | Type::Hash(d, _, _)
            | Type::Radix(d, _, _)
            | Type::Trie(d, _, _) => {
                if seen.contains(d) {
                    continue;
                }
                seen.push(*d);
                for r in std::iter::once(*d).chain(data.children_of(*d)) {
                    work.extend(data.def(r).attributes.iter().map(|a| &a.typedef));
                }
            }
            Type::Unknown(_) | Type::Function(..) | Type::Iterator(..) if opaque => return true,
            _ => {}
        }
    }
    false
}

/// `@FR-F-ParamHeap` — the declared heap parameters of `d_nr` that may name the SAME store as
/// its parameter `p`.  One call may hand one place to two heap parameters (`both(a, a)`), or
/// a container to one and its holder to another (`g(h.items, h)`), and `const` on either does
/// not stop it (it restricts writes through that name only).  So two parameters whose types
/// overlap — one is, or can hold inside it, the shape of the other ([`type_may_hold`]) — may.
/// A write through one is then a write through the other (`@FR-I-Write`: the route never
/// matters).  A hidden parameter is left out: a return buffer is a fresh destination the
/// caller made (`@FR-F-Ret`), never one of its arguments.  Parameters lead the variable
/// numbering, so `p` indexes the attribute list; one past it answers nothing.
#[must_use]
pub fn store_sharing_params(data: &Data, d_nr: u32, p: u16) -> Vec<u16> {
    if d_nr as usize >= data.definitions.len() {
        return Vec::new();
    }
    let attrs = &data.def(d_nr).attributes;
    let heap = |t: &Type| holds_dbref(t) || matches!(t.base(), Type::RefVar(i) if holds_dbref(i));
    let Some(own) = attrs
        .get(usize::from(p))
        .filter(|a| !a.hidden && heap(&a.typedef))
    else {
        return Vec::new();
    };
    attrs
        .iter()
        .enumerate()
        .filter(|(i, a)| {
            *i != usize::from(p)
                && !a.hidden
                && heap(&a.typedef)
                && (type_may_hold(data, &own.typedef, std::slice::from_ref(&a.typedef))
                    || type_may_hold(data, &a.typedef, std::slice::from_ref(&own.typedef)))
        })
        .filter_map(|(i, _)| u16::try_from(i).ok())
        .collect()
}

/// `@FR-L-CapHeap` — the type of what capture `at` of the closure record `rec` holds, as the
/// program wrote it: a shared vector is spelled by its element in the record
/// ([`Data::closure_shared_vectors`]).
#[must_use]
pub fn capture_type(data: &Data, rec: u32, at: usize) -> Type {
    let a = &data.def(rec).attributes()[at];
    data.closure_shared_vectors
        .get(&(rec, a.name.clone()))
        .unwrap_or(&a.typedef)
        .peel_link()
        .clone()
}

/// `@FR-L-CapHeap` — may two captures of the closure record `rec` name one store?  A lambda
/// captures whatever names its frame has, and two of them may be one record (two parameters, a
/// value and a link to it), as two arguments may ([`store_sharing_params`]).
#[must_use]
pub fn captures_may_share(data: &Data, rec: u32) -> bool {
    let held: Vec<&Type> = data
        .def(rec)
        .attributes()
        .iter()
        .map(|a| a.typedef.peel_link())
        .filter(|tp| holds_dbref(tp))
        .collect();
    held.iter().enumerate().any(|(i, a)| {
        held[i + 1..].iter().any(|b| {
            type_may_hold(data, a, std::slice::from_ref(*b))
                || type_may_hold(data, b, std::slice::from_ref(*a))
        })
    })
}

/// Is `tp` a SCALAR — a value that lives inline in its slot and owns no store?
///
/// The one home for a membership test written at several sites and already drifted between
/// them: `generation`'s two copies included `Enum(_, false, _)` and the stack reference
/// tuple's element list did not, so `&(Col, Col)` over a value enum was refused while
/// `&(boolean, boolean)` was admitted — with an identical 1-byte layout
/// (`element_stack_size`: `Boolean | Enum(_, false, _) => 1`).
///
/// A value enum is a scalar; a STRUCT-enum (`Enum(_, true, _)`) is not — it carries a
/// `DbRef` like a `Reference`.  `text` is not: its stack form is a 16-byte `Str` borrow
/// against a 4-byte record handle, which is the whole of `binding.md` D-bind-11.
///
/// See [formal/types.md](../doc/claude/formal/types.md) for the scalar/heap split and
/// [formal/IMPLEMENTATIONS.md](../doc/claude/formal/IMPLEMENTATIONS.md) for the other sites
/// still spelling this list inline — adopting them changes behaviour per site and each needs
/// its own probe, which is why they are a checklist and not a sweep.
#[must_use]
/// How a LINKED narrow integer local holds its value — the encoding a FIELD of its type has
/// (@PLN167 decision 1, `@FR-B-Ref-Uniform`), so that one `&u8` pointer or `DbRef` reads a
/// local and a field alike.
///
/// A local is a slot like a field, never a narrow-vector element (`narrow_vec = false`), so
/// a non-nullable two-byte type takes the full-range kind and a nullable one the `+1` kind;
/// `min` is what the kind's read and write ops take.  `None` for a type that is not narrow:
/// the full `integer`, which stays the 8-byte slot every local has.  The bytes themselves are
/// written and read by `crate::narrow`, on both backends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NarrowSlot {
    pub kind: NarrowIntKind,
    /// The `min` operand of the kind's ops; `0` for a kind that takes none.
    pub min: i32,
    pub width: u8,
}

impl NarrowSlot {
    /// The slot a STORE PLACE of this spec takes: a struct field, a vector element, a keyed
    /// collection's element field — the one home for which read and write ops that place's
    /// bytes pass through, and for the `min` they are handed.
    ///
    /// `width` is the caller's, because a field's width comes from the alias's `forced_size`
    /// before the spec's own range (`@C83`), and `narrow_vec` says the place is a
    /// narrow-vector ELEMENT, whose stride/value contract is the raw one rather than the
    /// field-sentinel one.
    ///
    /// ⚠ A NON-nullable type that leaves a code spare inside its width — `limit(-100, 100)
    /// size(1)`, 201 values in 256 — takes the PLAIN kind here, exactly as one that fills its
    /// width does.  No `spare` encoding decodes that code as null: whether `hi - lo + 1` falls
    /// short of `2^(8*width)` is arithmetic the author did not do, and two declarations one
    /// value apart would answer differently.  Such a value now takes the type's DEFAULT
    /// before it reaches any slot (`parser::expressions::uncomputable_default`), so no slot
    /// here needs a code for it (`@FR-L-Narrow-Spare`, `@FR-N-Reserve`, `@FR-E-Uncomp-NN`).
    ///
    /// A width of 8 is the wide `integer`, which answers [`NarrowIntKind::Int`] and takes no
    /// `min`: the two store-place callers pass every supported width here, so this is total
    /// rather than an `Option` (`of_type`, which asks about a LOCAL, keeps its own `None`).
    pub fn of_slot(
        width: u8,
        nullable: bool,
        narrow_vec: bool,
        spec: &crate::data::IntegerSpec,
    ) -> Self {
        let kind = NarrowIntKind::of(width, nullable, narrow_vec, spec.unsigned_wide());
        let min = if kind.takes_min() {
            spec.usable_min(kind.reserves_sentinel())
        } else {
            0
        };
        Self { kind, min, width }
    }

    /// The slot a narrow integer LOCAL of this type takes — a slot like a field, never a
    /// narrow-vector element, so [`Self::of_slot`] answers it with the type's own width.
    /// `None` for the wide `integer`, which keeps the 8-byte slot every local has.
    #[must_use]
    pub fn of_type(tp: &Type) -> Option<Self> {
        let nullable = matches!(tp, Type::Optional(_));
        let Type::Integer(spec) = tp.base() else {
            return None;
        };
        let width = spec.byte_width(nullable);
        if width >= 8 {
            return None;
        }
        Some(Self::of_slot(width, nullable, false, spec))
    }

    /// The kind as the interpreter's op operand spells it.
    #[must_use]
    pub fn code(self) -> u8 {
        self.kind.code()
    }

    /// The interpreter op a LINK to a place of this kind reads through.
    #[must_use]
    pub fn get_op(self) -> &'static str {
        self.kind.get_op()
    }

    /// The write twin of [`Self::get_op`].
    #[must_use]
    pub fn set_op(self) -> &'static str {
        self.kind.set_op()
    }

    /// The Rust type a native local of this kind is declared as: the storage width, unsigned
    /// where the encoding is a biased code.
    #[must_use]
    pub fn rust_type(self) -> &'static str {
        match self.kind {
            NarrowIntKind::Byte | NarrowIntKind::ByteNullable => "u8",
            NarrowIntKind::ShortRaw | NarrowIntKind::Short | NarrowIntKind::ShortFull => "u16",
            NarrowIntKind::Int4 => "i32",
            NarrowIntKind::Int4Raw | NarrowIntKind::Int4Full => "u32",
            NarrowIntKind::Int => "i64",
        }
    }

    /// The `crate::narrow` function pair for this kind, `(enc, dec)`, and whether it takes
    /// the `min` argument.
    fn fns(self) -> (&'static str, &'static str, bool) {
        match self.kind {
            NarrowIntKind::Byte => ("enc_byte", "dec_byte", true),
            NarrowIntKind::ByteNullable => ("enc_byte_nullable", "dec_byte_nullable", true),
            NarrowIntKind::ShortRaw => ("enc_short_raw", "dec_short_raw", true),
            NarrowIntKind::Short => ("enc_short", "dec_short", true),
            NarrowIntKind::ShortFull => ("enc_short_full", "dec_short_full", true),
            NarrowIntKind::Int4 => ("enc_int4", "dec_int4", false),
            NarrowIntKind::Int4Raw => ("enc_int4_raw", "dec_int4_raw", false),
            NarrowIntKind::Int4Full | NarrowIntKind::Int => {
                ("enc_int4_full", "dec_int4_full", false)
            }
        }
    }
}

pub fn is_scalar(tp: &Type) -> bool {
    matches!(
        // `@FR-N-Shape` — a `τ?` scalar is stored in `τ`'s own width with an in-band sentinel
        // (@C90), so every question this answers is the same question for both.
        tp.base(),
        Type::Integer(_)
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Boolean
            | Type::Enum(_, false, _)
    )
}

/// Is `def_nr` a record type with no heap in it — every field a fixed-width scalar (a constant
/// and a routine field hold no store either)?  Such a record owns no vector, text or link, so
/// nothing written through it resizes a collection or names another record: the fact
/// `@FR-R-Callee`'s return-buffer half, § V-ad's discharge buffer and `@FR-R-ForwardWalk`'s
/// field clause stand on.
#[must_use]
pub fn all_scalar_record(data: &Data, def_nr: u32) -> bool {
    data.def(def_nr).attributes().iter().all(|a| {
        a.constant || matches!(a.typedef.base(), Type::Routine(_)) || is_scalar(&a.typedef)
    })
}

#[cfg(test)]
mod tuple_stack_layout_tests {
    //! Stack-level tuple layout tests.  `element_size` and
    //! `element_stack_offsets` operate at stack widths — every
    //! `Type::Integer` reports 8 bytes regardless of `forced_size`,
    //! `Type::Text` reports `size_of::<Str>()` (16 bytes), etc.
    //! Used by codegen for STACK tuples (`Value::TupleGet` on
    //! `Type::Tuple` variables) and the par worker's tuple-arg
    //! inflation in `read_tuple_at_wide`.
    //!
    //! **Storage** (`Store` heap) tuple element access does NOT use
    //! these helpers — it goes through the synthetic `__tuple<…>`
    //! struct's post-finish field positions via
    //! `state::codegen::stored_tuple_field_offset`.
    use crate::data::{
        IntegerSpec, Type, element_stack_align, element_stack_offsets, element_stack_size,
    };

    fn integer() -> Type {
        Type::Integer(IntegerSpec {
            min: i32::MIN + 1,
            max: i64::from(i32::MAX),
            not_null: false,
            forced_size: None,
        })
    }

    fn boolean() -> Type {
        Type::Boolean
    }

    #[test]
    fn stack_offsets_two_integers() {
        // (int, int): both 8B aligned 8.  Stack layout: [0, 8].
        let elems = vec![integer(), integer()];
        assert_eq!(element_stack_offsets(&elems), vec![0, 8]);
        assert_eq!(element_stack_size(&Type::Tuple(elems)), 16);
    }

    #[test]
    fn stack_offsets_three_bools() {
        // (bool, bool, bool) on the STACK: one stepped slot each, so [0, 8, 16] and
        // 24 bytes — NOT the packed [0, 1, 2] this asserted before @PLN114.
        //
        // The old expectation described the storage layout while naming itself a
        // stack test, and it was wrong about the stack in a way that mattered: a
        // bool push advances `aligned_stack_step(1)` = 8, so a callee reading the
        // second element at +1 read the first element's padding.  `probes/bool3`
        // (a `(boolean,boolean,boolean)` argument) is the runtime witness.
        // Storage still packs these into 3 bytes — see `storage_view_packs_like_a_record`.
        let elems = vec![boolean(), boolean(), boolean()];
        assert_eq!(element_stack_offsets(&elems), vec![0, 8, 16]);
        assert_eq!(element_stack_size(&Type::Tuple(elems)), 24);
    }

    fn narrow(bits: u8) -> Type {
        // u8 / u16 / u32 shaped: a range-limited integer carrying `size(N)`.
        Type::Integer(IntegerSpec {
            min: 0,
            max: match bits {
                1 => 255,
                2 => 65535,
                _ => 4_294_967_295,
            },
            not_null: false,
            forced_size: std::num::NonZeroU8::new(bits),
        })
    }

    /// @PLN114 D1 — the storage view sizes elements as record FIELDS; `@C138` places each on
    /// its natural boundary.
    ///
    /// Hand-computed (`@FR-L-Tuple`, @C139): a stored tuple packs as a record, largest
    /// alignment first — `(u8, u32, u16)` puts the u32 at 0, the u16 at 4 and the u8 at 6: 7
    /// bytes, padded to 8, as `struct { a: u8, b: u32, c: u16 }`.  The `__tuple<…>` record's
    /// layout answers the same (`tests/layout_alignment.rs`).
    #[test]
    fn storage_view_packs_like_a_record() {
        use super::{element_storage_offsets, element_storage_size};
        let elems = vec![narrow(1), narrow(4), narrow(2)];
        assert_eq!(element_storage_offsets(&elems), vec![6, 0, 4]);
        assert_eq!(
            element_storage_size(&Type::Tuple(elems)),
            8,
            "u32, u16, u8, pad 1"
        );

        let pair = vec![narrow(1), narrow(2)];
        assert_eq!(element_storage_offsets(&pair), vec![2, 0]);
        assert_eq!(element_storage_size(&Type::Tuple(pair)), 4);
    }

    /// The stack view is unchanged and deliberately WIDER — a push occupies a whole
    /// slot whatever the alias says.  The two views must not be confused, so pin the
    /// difference rather than leaving it implicit.
    #[test]
    fn stack_view_stays_wide_where_storage_narrows() {
        use super::{element_stack_size, element_storage_size};
        let elems = vec![narrow(1), narrow(4), narrow(2)];
        assert_eq!(
            element_stack_size(&Type::Tuple(elems.clone())),
            24,
            "stack: three 8-byte integer slots"
        );
        assert_eq!(
            element_storage_size(&Type::Tuple(elems)),
            8,
            "storage: 4, 2 and 1, largest alignment first"
        );
    }

    /// Plain `integer` has no `forced_size`, so both views agree at 8 — which is why
    /// `(integer, integer)` tuples have never shown either defect.
    #[test]
    fn storage_and_stack_agree_for_plain_integers() {
        use super::{element_stack_size, element_storage_size};
        let elems = vec![integer(), integer()];
        assert_eq!(element_stack_size(&Type::Tuple(elems.clone())), 16);
        assert_eq!(element_storage_size(&Type::Tuple(elems)), 16);
    }

    #[test]
    fn stack_alignment_max_member() {
        // Max alignment among elements drives the tuple's alignment.
        let elems = vec![boolean(), integer()];
        assert_eq!(element_stack_align(&Type::Tuple(elems)), 8);
    }

    /// The two membership questions part company at `Type::Tuple`, and that is the whole
    /// reason [`super::holds_dbref`] exists beside [`super::is_dbref`].
    ///
    /// A tuple occupies no `DbRef` slot (the LAYOUT answer, `false`) and reaches a store
    /// through its elements (the BORROW answer, `true`).  Asking the layout predicate for
    /// the borrow answer bound a generator's loop variable as an OWNER and whole-store-freed
    /// the generator's frame once per iteration.
    #[test]
    fn a_tuple_reaches_a_store_without_occupying_a_dbref_slot() {
        use crate::data::{Deps, holds_dbref, is_dbref};
        let handle = Type::Reference(7, Deps::none());
        let pair = Type::Tuple(vec![integer(), handle.clone()]);

        assert!(
            is_dbref(&handle) && holds_dbref(&handle),
            "a bare handle is both"
        );
        assert!(!is_dbref(&pair), "a tuple occupies no DbRef slot");
        assert!(
            holds_dbref(&pair),
            "…and still reaches the store in its second element"
        );

        // A scalar tuple reaches nothing, so it must stay outside the set: a dep there would
        // make a value the consumer owns read as a borrow.
        let scalars = Type::Tuple(vec![integer(), boolean()]);
        assert!(!holds_dbref(&scalars), "a scalar tuple is not a handle");
    }

    /// The recursive arm.  A nested tuple is the shape the corpus cannot cover, so the
    /// predicate is pinned here instead of through a program.
    #[test]
    fn holds_dbref_looks_through_a_nested_tuple_and_through_optional() {
        use crate::data::{Deps, holds_dbref};
        let handle = Type::Reference(7, Deps::none());
        let nested = Type::Tuple(vec![
            Type::Tuple(vec![integer(), handle.clone()]),
            integer(),
        ]);
        assert!(holds_dbref(&nested), "the handle is one level down");

        let nested_scalars = Type::Tuple(vec![Type::Tuple(vec![integer(), boolean()]), integer()]);
        assert!(
            !holds_dbref(&nested_scalars),
            "nothing to reach at any depth"
        );

        // `S?` occupies `S`'s slot and carries the same handle (@FR-L-Null), so the peel is
        // not a convenience: without it a `(integer, S?)` reads as reaching nothing while its
        // dense twin reaches a store.
        let opt = Type::Tuple(vec![integer(), Type::optional(handle)]);
        assert!(
            holds_dbref(&opt),
            "a nullable element carries its dense twin's handle"
        );
    }
}
