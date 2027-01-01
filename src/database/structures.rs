// Copyright (c) 2024-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I70 — Database subsystem (alloc / persistence / journal / snapshot / schema)
//! Structure allocation, initialization, field get/set, parsing operations.

use crate::database::{Field, NumberRange, Parts, ReadSlot, Stores};

/// `LOFT_TRACE_VADD=1` — trace `vector_add` stride resolution (read once;
/// `vector_add` is runtime-hot, a per-call `env::var` lookup is not).
/// `LOFT_NO_SELF_APPEND_BLOCK=1` — a self-append copies through a pre-growth byte snapshot
/// again instead of one block copy inside the grown record (the first bisect step for a wrong
/// element out of `v += v`).
/// `LOFT_NO_BLOCK_REPEAT=1` — `[x; n]` fills one element at a time again, a copy and a claims
/// walk each, instead of doubling block copies (the first bisect step for a wrong element out
/// of a repeat literal or a constant comprehension).
fn block_repeat_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_NO_BLOCK_REPEAT").is_none())
}
fn self_append_block_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_NO_SELF_APPEND_BLOCK").is_none())
}
/// `LOFT_NO_EXACT_COPY_CLAIM=1` gives a vector copied into an empty destination
/// `vector_append`'s eleven-element first claim again (the first bisect step for a wrong
/// element or a size change out of a whole-vector append into a fresh field).
fn exact_copy_claim_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_NO_EXACT_COPY_CLAIM").is_none())
}
/// `LOFT_NO_SLICE_BLOCK=1` gives `r += src[lo..hi]` its snapshot form again — the span
/// copied into a heap buffer and written back — the first bisect step for a wrong element
/// out of a slice append.
fn slice_block_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_NO_SLICE_BLOCK").is_none())
}
fn vadd_fits_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_NO_VADD_FITS").is_none_or(|v| v == "0"))
}
fn vadd_trace_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LOFT_TRACE_VADD").is_ok())
}
use crate::keys::DbRef;
use crate::store::{RECORD_PAYLOAD, Store};
use crate::vector;
use crate::{btree, hash, keys};

/// @PLN174 F5 — one cdylib bridge call's heap-typed arguments as the bridge is handed
/// them ([`Stores::bridge_args`]): the store the bridge allocates in, whether that store
/// was minted for this call, and per argument the handle to pass (the argument itself, or
/// the copy a foreign vector's bytes took in `store_nr`).
#[derive(Debug)]
pub struct BridgeArgs {
    pub store_nr: u16,
    pub minted: bool,
    pub handed: Vec<DbRef>,
    copies: Vec<(DbRef, DbRef)>,
    /// The arguments of OTHER stores copied into the call's store, with their copies
    /// (`bridge_args`): written back after the call when the parameter is not `const`.
    moved: Vec<(BridgeArg, DbRef)>,
    /// The call works in a writable COPY of the read-only store it pinned (`bridge_args`):
    /// freed whole by `bridge_args_done`, after the answer is copied out of it.
    cloned: bool,
}

/// One heap-typed argument of a library call ([`Stores::bridge_args`]), in declaration order.
#[derive(Clone, Copy, Debug)]
pub struct BridgeArg {
    pub db: DbRef,
    /// A vector (`tp` is its ELEMENT type) or a record (`tp` is its own type).
    pub is_vec: bool,
    /// The type it is copied with when it lies in another store than the call's;
    /// `u16::MAX` when it is not known, and it is then handed as it is.
    pub tp: u16,
    /// The parameter is not `const`: the call may write through it, so a copy is written back.
    pub writable: bool,
}

impl BridgeArg {
    /// Each argument with the type it is copied in with and whether it may be written; an
    /// argument past `types` (a caller that knows none) is handed as it is.
    #[must_use]
    pub fn typed(args: &[(DbRef, bool)], types: &[(u16, bool)]) -> Vec<Self> {
        args.iter()
            .enumerate()
            .map(|(i, &(db, is_vec))| match types.get(i) {
                Some(&(tp, writable)) => Self {
                    db,
                    is_vec,
                    tp,
                    writable,
                },
                None => Self::untyped(db, is_vec),
            })
            .collect()
    }

    /// An argument whose type the caller does not know: handed as it is when it is not foreign.
    #[must_use]
    pub fn untyped(db: DbRef, is_vec: bool) -> Self {
        Self {
            db,
            is_vec,
            tp: u16::MAX,
            writable: false,
        }
    }
}

/// Why a field is being given its absent value — which decides what that value may COST.
///
/// The two are the same for every type whose absence is a bit pattern, and differ only for
/// `text`, whose empty value has to be interned. `set_default_value` runs per RECORD on the
/// allocation path, where the literal or the walker that follows writes every field anyway;
/// making it intern there is pure garbage (measured: +78 % wall, +91 % peak heap over 400 000
/// three-text-field rows). What a reader actually sees is written by the walker, per FIELD,
/// and that is the call that has to be right.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Absent {
    /// Pre-fill for a freshly claimed record: a value nothing may MISREAD, on the
    /// understanding that the caller overwrites it.
    Prefill,
    /// The value that stays. A JSON key written `null`, one the document omits, and a parse
    /// that failed all leave the field exactly as this call writes it.
    Final,
}

/// `LOFT_NO_PREFILL_IMAGE=1` restores the field-by-field default walk for every mint
/// (`@FR-R-Prefill`) — the bisect step for a wrong default or sentinel in a minted record
/// on either backend.  Read once: this runs on every record allocation.
fn prefill_image_enabled() -> bool {
    static F: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *F.get_or_init(|| !std::env::var("LOFT_NO_PREFILL_IMAGE").is_ok_and(|v| v != "0"))
}

/// `LOFT_PREFILL_VERIFY=1` runs the walk after every image write and panics where the two
/// disagree — the falsifier for "the image is what the walk writes".
fn prefill_verify_enabled() -> bool {
    static F: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *F.get_or_init(|| std::env::var("LOFT_PREFILL_VERIFY").is_ok_and(|v| v != "0"))
}

/// `LOFT_TRACE_PREFILL=1` names each image capture and each image use on stderr — what
/// says whether a run REACHES the image path at all (on `--native` a literal's mint is a
/// complete write that never prefills, so a cell can pass without exercising the image).
fn prefill_trace_enabled() -> bool {
    static F: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *F.get_or_init(|| std::env::var("LOFT_TRACE_PREFILL").is_ok_and(|v| v != "0"))
}

/// `@FR-F-Read-Ref` — what one top-level text read knows about places and references: the
/// path it is at, the record each pointer names, and every reference field read so far as
/// `(its slot, its pointer, the type it names)`.
#[derive(Default)]
pub(super) struct ReadRefs {
    pub path: Vec<String>,
    /// The record each pointer names, with the type it was read as.
    pub at: std::collections::HashMap<String, (DbRef, u16)>,
    pub pending: Vec<(DbRef, String, u16)>,
    /// The records this read marked as named (`@FR-H-Removed`), so the marks no reference
    /// ends up needing are taken back when the read ends.
    pub marked: Vec<(u16, u32)>,
}

/// The pointer of `path`, as the writer spells it (`format::json_pointer`).
pub(super) fn read_pointer(path: &[String]) -> String {
    let mut p = String::from("#");
    for seg in path {
        p.push('/');
        p.push_str(&seg.replace('~', "~0").replace('/', "~1"));
    }
    p
}

/// Walker-native diagnostic for `walk_parsed_into` failures.
///
/// `at` is a byte offset into the original input; `path` is the
/// dotted-key / `[index]` path to the failing node.  `format.rs`
/// converts these into the user-visible `"line N:M path:X"` shape
/// using `crate::json::line_col_of`.
pub(super) struct WalkErr {
    pub at: usize,
    pub path: Vec<String>,
    /// What the value should have been, where its place alone does not say it.
    pub why: Option<String>,
}

/// The part of a collection's `Parts` that `insert_record` dispatches on, copied out so the
/// arms can borrow `self` mutably without cloning a `Struct`'s field list per insert
/// (@PLN157 § V-k).
#[derive(Clone, Copy)]
enum InsertKind {
    Vector,
    Sorted(u16),
    Array,
    Hash(u16),
    Index(u16),
    Ordered(u16),
    Trie(u16),
    Radix,
    Other,
}

impl InsertKind {
    fn of(parts: &Parts) -> Self {
        match parts {
            Parts::Vector(_) => Self::Vector,
            Parts::Sorted(c, _) => Self::Sorted(*c),
            Parts::Array(_) => Self::Array,
            Parts::Hash(c, _) => Self::Hash(*c),
            Parts::Index(c, _) => Self::Index(*c),
            Parts::Ordered(c, _) => Self::Ordered(*c),
            Parts::Trie(c, _) => Self::Trie(*c),
            Parts::Radix(_, _) => Self::Radix,
            _ => Self::Other,
        }
    }
}

/// Note that a member named field `f_nr`: a bit of `found` for the first 64 fields, an entry of
/// `more` for a later one.
fn note_found(found: &mut u64, more: &mut Vec<u16>, f_nr: u16) {
    if f_nr < 64 {
        *found |= 1 << f_nr;
    } else {
        more.push(f_nr);
    }
}

impl Stores {
    /**
    # Panics
    When requesting a record on a non-structure
    */
    /// @PLN25 single-payload — for a FIELD (`field != MAX`) inside a `__nullable<S>` parent,
    /// redirect to the inline `payload`'s dense `S` (the `key_owner` struct) + add the payload
    /// base to the record ref, so the field resolves on dense `S` instead of the enum top level
    /// (whose field 0 is the discriminant).  Returns `(resolved_parent_tp, adjusted_ref)`.
    /// A `field == MAX` call (creating the element record itself, which IS the enum) and any
    /// non-nullable parent are returned unchanged.  Shared by `record_new` / `record_finish` so
    /// the create + finalize halves agree on the type/offset.
    pub(super) fn nullable_field_parent(
        &self,
        data: &DbRef,
        parent_tp: u16,
        field: u16,
    ) -> (u16, DbRef) {
        if field != u16::MAX {
            let owner = self.key_owner(parent_tp);
            if owner != parent_tp {
                let mut adj = *data;
                adj.pos += u32::from(self.key_base(parent_tp));
                return (owner, adj);
            }
        }
        (parent_tp, *data)
    }

    /// The plain vector FIELD `field` of the plain-struct record at `data`, as the vector's
    /// `DbRef` and its element type — the shape `record_new` / `record_finish` serve with a
    /// plain append and a length bump (`Stores::plain_vector_field` decides the shape: a
    /// `Parts::Struct` parent, a `Parts::Vector` field, no sibling sharing its records).
    /// `None` for every other shape, and under `LOFT_NO_PLAIN_FIELD_APPEND=1`, which keeps
    /// the general dispatch for a bisect.
    fn plain_field_vector(&self, data: &DbRef, parent_tp: u16, field: u16) -> Option<(DbRef, u16)> {
        if field == u16::MAX || !plain_field_append_enabled() {
            return None;
        }
        let (pos, vtp) = self.plain_vector_field(parent_tp, field)?;
        let Parts::Vector(c) = self.types.get(vtp as usize)?.parts else {
            return None;
        };
        Some((
            DbRef {
                store_nr: data.store_nr,
                rec: data.rec,
                pos: data.pos + u32::from(pos),
            },
            c,
        ))
    }

    /// The type of the sub-record `record_new` / `record_finish` operate on: the parent
    /// itself when `field == u16::MAX` (the element record IS the parent), otherwise that
    /// field's own content type.
    ///
    /// One derivation, shared by both halves, so the record that gets created and the record
    /// that gets inserted cannot disagree about their type.
    ///
    /// # Panics
    /// When the parent record does not declare `field`. `field_type` answers `u16::MAX` for
    /// a miss, which is a not-found sentinel and not a type — letting it through reaches the
    /// type table as an index and reports `index out of bounds: … the index is 65535`, naming
    /// neither the type nor the field it failed to find (loft#977).
    pub(super) fn sub_record_type(&self, parent_tp: u16, field: u16) -> u16 {
        if field == u16::MAX {
            return parent_tp;
        }
        let tp = self.field_type(parent_tp, field);
        assert!(
            (tp as usize) < self.types.len(),
            "field {field} of '{}' has no storage in that type — a record operation named a \
             field the type does not declare",
            self.types
                .get(parent_tp as usize)
                .map_or("<unknown type>", |t| t.name.as_str())
        );
        tp
    }

    /// `insert(v, index, …)`: make room at `index` and answer the element the caller then
    /// writes — the one body both backends' `OpInsertVector` run.
    ///
    /// An INLINE vector holds its elements in its slots, so the reserved slot IS the element.
    /// A LINKED vector's slot holds a 4-byte record id (`Parts::Array`), and the element is a
    /// record of its own — so the reserved slot is given one, claimed the way
    /// [`Self::record_new`] claims a linked element (its owner at offset 4), with the id
    /// written into the slot, and the RECORD is what is answered.  Answered as the slot, the
    /// caller wrote the element's fields over the 4-byte id: `[1,2,3]` + `insert(1, …)` read
    /// back `1,4294967298,null,3,`.  `size` is the slot width
    /// (`Parser::element_store_size`, 4 for a linked element).  An out-of-range index answers
    /// the absent element, and nothing is claimed.
    pub fn insert_vector_element(
        &mut self,
        data: &DbRef,
        size: u32,
        index: i64,
        elem_tp: u16,
    ) -> DbRef {
        let slot = vector::insert_vector(data, size, index, &mut self.allocations);
        // An index outside `0..=len` inserts nothing and answers `DbRef::NULL`: nothing
        // to default, nothing to link.
        if slot.is_null() || slot.rec == 0 {
            return slot;
        }
        if !self.is_linked(elem_tp) {
            self.set_default_value(elem_tp, &slot);
            return slot;
        }
        let rec = self.claim(&slot, 1 + ((u32::from(self.size(elem_tp)) + 7) >> 3));
        self.store_mut(&rec).set_u32_raw(rec.rec, 4, data.rec);
        self.store_mut(&slot)
            .set_u32_raw(slot.rec, slot.pos, rec.rec);
        self.set_default_value(elem_tp, &rec);
        rec
    }

    /// `@FR-R-FieldAppend` — [`Self::record_new`]'s plain-field path with the dispatch resolved
    /// by the emitter: the element slot `vector_append` claims at the vector field `pos`
    /// bytes into `data`, `size` bytes wide, prefilled with `elem`'s defaults when `PREFILL`
    /// (`OpNewRecord`; `OpNewRecordNP` when the group writes every field).  The emitter
    /// admits only what `plain_field_vector` admits at runtime — a struct parent, a plain
    /// vector field no sibling collection shares — so the slot is the one `record_new`
    /// answers, a null parent's included.
    #[inline]
    pub fn field_vector_append<const PREFILL: bool>(
        &mut self,
        data: &DbRef,
        pos: u32,
        size: u32,
        elem: u16,
    ) -> DbRef {
        self.records_created += 1;
        let d = DbRef {
            store_nr: data.store_nr,
            rec: data.rec,
            pos: data.pos + pos,
        };
        let slot = vector::vector_append(&d, size, &mut self.allocations);
        if PREFILL {
            self.set_default_value(elem, &slot);
        }
        slot
    }

    /// `@FR-R-FieldAppend`'s bare clause — [`Self::record_new`]'s first path with the dispatch
    /// resolved by the emitter: `v += [x]` on a PLAIN vector `data` (`OpNewRecord(v, tp,
    /// MAX)` whose `tp` is a `Parts::Vector`), the element slot `vector_append` claims,
    /// `size` bytes wide.  `PREFILL` is the template's prefill (`OpNewRecord`; off for
    /// `OpNewRecordNP`): one zero fill when `ZERO` — the emitter's proof that `elem`'s
    /// default is all zero bytes ([`Self::zero_default`]) — else `elem`'s default walk.
    #[inline]
    pub fn vector_record_append<const PREFILL: bool, const ZERO: bool>(
        &mut self,
        data: &DbRef,
        size: u32,
        elem: u16,
    ) -> DbRef {
        self.records_created += 1;
        let slot = vector::vector_append(data, size, &mut self.allocations);
        if PREFILL {
            if ZERO {
                // An absent vector answers no slot: nothing to fill, as the walk's own test.
                if !slot.is_null() && slot.rec != 0 {
                    self.store_mut(&slot).zero_range(slot.rec, slot.pos, size);
                }
            } else {
                self.set_default_value(elem, &slot);
            }
        }
        slot
    }

    /// `@FR-R-FieldAppend` — [`Self::record_finish`]'s plain-field path: the length bump of the
    /// vector field `pos` bytes into `data`.
    #[inline]
    pub fn field_vector_finish(&mut self, data: &DbRef, pos: u32) {
        let d = DbRef {
            store_nr: data.store_nr,
            rec: data.rec,
            pos: data.pos + pos,
        };
        vector::vector_finish(&d, &mut self.allocations);
    }

    /// `@FR-Col-Inline` / `@FR-Col-Group` — a fresh entry for the hash at `hash` over element
    /// type `c`, owned by the record `owner`: a slot the table hands out when its entries are
    /// its own, ONE RECORD per entry when `c` is `linked` — a sibling view or a stored
    /// reference names the entry by record number, which only a record that owns its block
    /// answers (loft#843), and a table slot moves when the table grows.  Every path that
    /// makes an entry — a constructor, a deep copy, a paged load — asks here, so the layout
    /// follows the type and not the path.  The answer's payload is `stride_for(size)` bytes
    /// either way, unwritten (`@FR-H-Claim`).
    pub(crate) fn hash_entry(&mut self, hash: &DbRef, c: u16, owner: u32) -> DbRef {
        let size = u32::from(self.size(c));
        if self.types[c as usize].linked {
            let rec = self.claim(hash, 1 + size.div_ceil(8));
            self.store_mut(&rec).set_u32_raw(rec.rec, 4, owner);
            rec
        } else {
            let stride = crate::hash::stride_for(size);
            crate::hash::alloc_entry(hash, stride, owner, &mut self.allocations)
        }
    }

    /// [`Self::record_new`] for a mint without the default prefill (`@FR-R-CompleteWrite`):
    /// the group that follows writes every FIELD, and the bytes no field holds (a type's
    /// padding) are zeroed here, as the C's mint leaves them, so a persisted image is the same
    /// on every backend and carries no recycled bytes.  A memset of the element, not the
    /// default walk.  The interpreter's `OpNewRecordNP` and rustc's both mint through it.
    pub fn record_new_np(&mut self, data: &DbRef, parent_tp: u16, field: u16) -> DbRef {
        let rec = self.record_new(data, parent_tp, field);
        let tp = if field == u16::MAX {
            self.content(parent_tp)
        } else {
            self.content(self.field_type(parent_tp, field))
        };
        let size = u32::from(self.size(tp));
        if !rec.is_null() && rec.rec != 0 && size != u32::from(u16::MAX) {
            keys::mut_store(&rec, &mut self.allocations).zero_range(rec.rec, rec.pos, size);
        }
        rec
    }

    /// Create a fresh record for a collection element / nullable field and return its `DbRef`.
    ///
    /// # Panics
    /// Panics on an unsupported `parent_tp`/`field` parts kind (an internal invariant
    /// violation — the parser only emits `OpNewRecord` for collection/struct field types).
    ///
    /// `@C145`, `@FR-H-LongRef` — a linked element claims a record of its own here, so a
    /// reference to it keeps its place while the collection around it grows or re-sorts.
    pub fn record_new(&mut self, data: &DbRef, parent_tp: u16, field: u16) -> DbRef {
        // `@FR-H-WriteNull` — an append through a record that names nothing claims nothing: it
        // answers the null it was given, so the element's field writes and `record_finish` skip.
        // A plain vector already did (`vector_append` tests it); a keyed one reached the hash
        // and indexed `stores[u16::MAX]` on the interpreter (`ds[9].hs += [E { … }]`).
        if data.is_null() {
            return *data;
        }
        // @PLN101 Slice 0 — count every heap record allocation (the cost value structs remove).
        self.records_created += 1;
        // @PLN157 § V-k — the commonest shape, `v += [x]` on a plain vector: `field` is
        // `u16::MAX`, so the three lookups below answer the identity, and the element is
        // an inline slot `vector_append` claims.  Taking it here, before the general
        // dispatch, is the difference the `lock` row measured (the append machinery was
        // 40 % of it); `set_default_value` still runs on the caller's side of this.
        if field == u16::MAX
            && let Parts::Vector(c) = self.types[parent_tp as usize].parts
        {
            return vector::vector_append(data, u32::from(self.size(c)), &mut self.allocations);
        }
        // The next commonest, `self.items += [x]` on a plain vector FIELD of a plain struct:
        // no nullable parent to redirect, no sibling to link, no key to place — the element
        // is the inline slot `vector_append` claims at the field's vector, which is all the
        // general dispatch below did for it (two type walks and three no-ops around it).
        if let Some((d, c)) = self.plain_field_vector(data, parent_tp, field) {
            return vector::vector_append(&d, u32::from(self.size(c)), &mut self.allocations);
        }
        // @PLN25 single-payload: when creating a sub-record for a FIELD inside a
        // `__nullable<S>` element (a nested collection/struct), the field lives in the inline
        // `payload` (dense S), not at the enum's top level (field 0 there is the discriminant,
        // which has no sub-structure → `field_type` = MAX → OOB).  Redirect a `__nullable<S>`
        // parent to the payload's struct + base offset so the field resolution + sub-record
        // allocation target the dense `S` — the `key_owner` redirect.  Only for `field != MAX`:
        // a `field == MAX` call creates the element record ITSELF (which IS the enum), so it
        // must keep `parent_tp`.  Non-nullable parents are unchanged (`key_owner` = identity).
        let (parent_tp, data_owned) = self.nullable_field_parent(data, parent_tp, field);
        let data = &data_owned;
        // The top-level (`field == u16::MAX`) case is the parent itself; see `sub_record_type`.
        let tp = self.sub_record_type(parent_tp, field);
        let d = self.field_ref(data, parent_tp, field);
        match self.types[tp as usize].parts {
            Parts::Sorted(c, _) => {
                vector::sorted_new(&d, u32::from(self.size(c)), &mut self.allocations)
            }
            Parts::Vector(c) => {
                // The outer slot strides by the element type's own size — for a
                // nested vector (`vector_element_type` registers a real
                // `vector<inner>`), `size(c)` is its 4-byte rec-id handle.
                vector::vector_append(&d, u32::from(self.size(c)), &mut self.allocations)
            }
            // A hash's entries live packed in a chunked arena instead of one store
            // record each: no per-entry header word, no `Store::claim` rounding, and
            // entries dense enough that a random lookup reads one cache line.  The
            // owning-collection back-pointer lives at byte 4 of the CHUNK, because
            // every slot in a chunk shares an owner and `database::search` reads that
            // offset to decide a record is live.  Allocation happens here, before the
            // constructor writes any field.
            // ...EXCEPT when a sibling collection VIEWS these same records through
            // a 4-byte record id.  A `vector` / `sorted` over an element type that
            // another keyed field also holds becomes an `array` / `ordered`, whose
            // slots store `rec.rec` alone and are read back at a hard-coded
            // `pos = 8` (`vector::ordered_find`) — an address that only names an
            // element OWNING its record.  A packed entry lives at a stride INSIDE a
            // shared record, so its position is not recoverable from the id (loft#843).
            //
            // `linked` is set where that conversion happens (`types.rs::finish_type`),
            // so a linked hash allocates one record per entry instead.  `hash::add`
            // then finds no arena of its own and builds a table with stride 0, which
            // records that it borrows the entries and frees nothing.
            Parts::Hash(c, _) => self.hash_entry(&d, c, data.rec),
            Parts::Array(c)
            | Parts::Ordered(c, _)
            | Parts::Index(c, _)
            | Parts::Radix(c, _)
            | Parts::Trie(c, _) => {
                let rec = self.claim(&d, 1 + ((u32::from(self.size(c)) + 7) >> 3));
                self.store_mut(&rec).set_u32_raw(rec.rec, 4, data.rec);
                rec
            }
            // loft#715 — say WHO handed us the type when a bridge call is on the
            // stack.  A type index that resolves to a non-structure is a program
            // error from loft code and an ABI/type-table mismatch from a shared
            // library, and the two read identically without this.
            _ => match crate::call_frames::shared_bridge_label(self.in_bridge, &self.bridge_labels)
            {
                Some(bridge) => panic!(
                    "Cannot add to none-structure '{}' — raised inside {bridge}. \
                     The library passed a type index this loft's table does not \
                     map to a structure, which means it was built against a \
                     different type layout; rebuild the package's native-auto/ \
                     artifact.",
                    self.types[tp as usize].name
                ),
                None => panic!(
                    "Cannot add to none-structure '{}'",
                    self.types[tp as usize].name
                ),
            },
        }
    }

    /// `@FR-R-KeyedEntry` — the record `c += [T{k: key, …}]` writes its other fields into, with
    /// the key already written and the record already filed: the entry under `key` when there
    /// is one, else a fresh one.  The emitter calls it in place of `record_new` … `record_finish`
    /// for an element type that owns no heap (`opt::keyed_entry`), so on a repeated key
    /// the overwrite IS the replace (`@FR-Col-Insert`: latest insert wins) and nothing is
    /// claimed or released.
    ///
    /// Where the one-walk form cannot serve — no table yet, a sorted snapshot of this
    /// collection live (a replace takes the displaced record out of it, an overwrite would not)
    /// — the record is claimed, keyed and finished through the general path, which files it
    /// before its other fields are written: a hash places an entry by its key alone, so that
    /// order lands where `record_finish` after the writes would.
    ///
    /// # Panics
    /// When `parent_tp` / `field` name no keyed collection with a key — the admission
    /// (`opt::keyed_entry`) only emits this for an integer-keyed hash.
    pub fn keyed_entry_long(
        &mut self,
        data: &DbRef,
        parent_tp: u16,
        field: u16,
        key: i64,
    ) -> DbRef {
        let tp = self.sub_record_type(parent_tp, field);
        let d = self.field_ref(data, parent_tp, field);
        if !self.live_scratches.iter().any(|(source, _)| *source == d)
            && let Some(rec) = crate::hash::entry_long(
                &d,
                &mut self.allocations,
                &self.types[tp as usize].keys,
                key,
                data.rec,
            )
        {
            if keys::keyed_verify() {
                let found = self.find(&d, tp, &[keys::Content::Long(key)]);
                assert!(
                    (found.rec, found.pos) == (rec.rec, rec.pos),
                    "LOFT_KEYED_VERIFY: key {key} answers {found:?} where the entry is {rec:?}"
                );
            }
            return rec;
        }
        let rec = self.record_new(data, parent_tp, field);
        let k = &self.types[tp as usize].keys[0];
        let at = rec.pos + u32::from(k.position);
        self.store_mut(&rec).set_int(rec.rec, at, key);
        self.record_finish(data, &rec, parent_tp, field);
        self.filed(&rec)
    }

    /// Where `rec` lives after `record_finish` filed it: the inline hash entry its staged bytes
    /// were copied into (`@FR-Col-Inline`), or `rec` itself.
    #[must_use]
    pub fn filed(&self, rec: &DbRef) -> DbRef {
        match self.last_filed {
            Some((staged, filed)) if staged == *rec => filed,
            _ => *rec,
        }
    }

    /// The constants a keyed field's entry needs, resolved where the emitter knows the field:
    /// its byte offset in the parent record (0 for `field == u16::MAX`, the collection being
    /// the value itself) and its element type ([`Self::keyed_entry_long_at`]).
    #[must_use]
    pub fn keyed_field_consts(&self, parent_tp: u16, field: u16) -> (u32, u16) {
        let tp = self.sub_record_type(parent_tp, field);
        let d = self.field_ref(
            &DbRef {
                store_nr: 0,
                rec: 0,
                pos: 0,
            },
            parent_tp,
            field,
        );
        (d.pos, tp)
    }

    /// [`Self::keyed_entry_long`] with the field's offset and element type handed in as the
    /// emitter resolved them ([`Self::keyed_field_consts`]), and `key_pos` — the byte position
    /// of an 8-byte integer key, `u32::MAX` for a narrower one.  An inline table
    /// (`@FR-Col-Inline`) answers from one checked walk inlined here; everything else is
    /// [`Self::keyed_entry_long_slow`].
    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    #[allow(clippy::inline_always)]
    pub fn keyed_entry_long_at(
        &mut self,
        data: &DbRef,
        parent_tp: u16,
        field: u16,
        field_off: u32,
        elem_tp: u16,
        key_pos: u32,
        key: i64,
    ) -> DbRef {
        // `@FR-H-WriteNull` — a filing through a record that names nothing lands nowhere: the
        // null record, which the field writes after it skip (`ds[9].hs += [E { … }]`).  The null
        // passed in is answered as it came, so a REPORTED one (a guard's arm owns it) stays so.
        if data.is_null() {
            return *data;
        }
        if key_pos != u32::MAX && self.live_scratches.is_empty() && !keys::keyed_verify() {
            let d = DbRef {
                store_nr: data.store_nr,
                rec: data.rec,
                pos: data.pos + field_off,
            };
            if let Some(store) = self.allocations.get(d.store_nr as usize) {
                let claim = store.collection_rec(d.rec, d.pos);
                if claim != 0
                    && let Some(rec) = crate::hash::inline_entry_int(
                        &d,
                        claim,
                        key_pos,
                        key,
                        &mut self.allocations,
                    )
                {
                    return rec;
                }
            }
        }
        self.keyed_entry_long_slow(data, parent_tp, field, field_off, elem_tp, key)
    }

    /// [`Self::keyed_entry_long_at`] past its inline walk: [`hash::entry_one_int`] on the
    /// table, and the general entry where it answers `None` (no table yet, a table that
    /// borrows its entries, a sort in flight over this collection).
    #[inline(never)]
    fn keyed_entry_long_slow(
        &mut self,
        data: &DbRef,
        parent_tp: u16,
        field: u16,
        field_off: u32,
        elem_tp: u16,
        key: i64,
    ) -> DbRef {
        if self.live_scratches.is_empty() && !keys::keyed_verify() {
            let d = DbRef {
                store_nr: data.store_nr,
                rec: data.rec,
                pos: data.pos + field_off,
            };
            if let Some(rec) = crate::hash::entry_one_int(
                &d,
                &mut self.allocations,
                &self.types[elem_tp as usize].keys,
                key,
                data.rec,
            ) {
                return rec;
            }
        }
        self.keyed_entry_long(data, parent_tp, field, key)
    }

    /// The entry `keyed_entry_ints(data, parent_tp, field, k1, k2, k3, k4)` answers
    /// (`@FR-R-KeyedEntry`, the interpreter's call): [`Self::keyed_entry_long`] for a one-part
    /// key, [`Self::keyed_entry_ints_at`] on the parts the hash's key has for a compound one.
    pub fn keyed_entry(
        &mut self,
        data: &DbRef,
        parent_tp: u16,
        field: u16,
        key: &[i64; 4],
    ) -> DbRef {
        // `@FR-H-WriteNull` — through a record that names nothing, the null record (loft#2549's
        // guarded filing redirects a locked collection to it too).  Without this the interpreter
        // indexed `stores[u16::MAX]`; the C backend already answered null.
        if data.is_null() {
            return *data;
        }
        let n = self.types[self.sub_record_type(parent_tp, field) as usize]
            .keys
            .len()
            .clamp(1, 4);
        if n == 1 {
            self.keyed_entry_long(data, parent_tp, field, key[0])
        } else {
            self.keyed_entry_ints_at(data, parent_tp, field, &key[..n])
        }
    }

    /// [`Self::keyed_entry_long`] for a hash keyed by one to four integer parts
    /// (`@FR-R-KeyedEntry`'s compound clause): [`Self::keyed_entry_ints`] on the hash the field
    /// holds.
    pub fn keyed_entry_ints_at(
        &mut self,
        data: &DbRef,
        parent_tp: u16,
        field: u16,
        key: &[i64],
    ) -> DbRef {
        let tp = self.sub_record_type(parent_tp, field);
        let d = self.field_ref(data, parent_tp, field);
        self.keyed_entry_ints(&d, tp, key)
    }

    /// [`Self::keyed_entry_long`] for a hash whose ONE key is a `text`
    /// (`@FR-R-KeyedEntry`'s text clause): the entry under `key`, or a fresh one with the key
    /// text written and filed.  The general path where the table cannot be walked that way.
    ///
    /// # Panics
    /// When `parent_tp` / `field` name no keyed collection with a key — the admission
    /// (`opt::keyed_entry`) only emits this for a hash keyed by one text — and under
    /// `LOFT_KEYED_VERIFY=1` when the entry differs from the general lookup's.
    pub fn keyed_entry_text(
        &mut self,
        data: &DbRef,
        parent_tp: u16,
        field: u16,
        key: &str,
    ) -> DbRef {
        // `@FR-H-WriteNull` — through a record that names nothing, the null record.
        if data.is_null() {
            return *data;
        }
        let tp = self.sub_record_type(parent_tp, field);
        let d = self.field_ref(data, parent_tp, field);
        if !self.live_scratches.iter().any(|(source, _)| *source == d)
            && let Some(rec) = crate::hash::entry_str(
                &d,
                &mut self.allocations,
                &self.types[tp as usize].keys,
                key,
                data.rec,
            )
        {
            if keys::keyed_verify() {
                let found = self.find(&d, tp, &[keys::Content::Str(keys::Str::new(key))]);
                assert!(
                    (found.rec, found.pos) == (rec.rec, rec.pos),
                    "LOFT_KEYED_VERIFY: key {key:?} answers {found:?} where the entry is {rec:?}"
                );
            }
            return rec;
        }
        let rec = self.record_new(data, parent_tp, field);
        let k = &self.types[tp as usize].keys[0];
        let at = rec.pos + u32::from(k.position);
        let store = self.store_mut(&rec);
        let text = store.set_str(key);
        store.set_u32_raw(rec.rec, at, text);
        self.record_finish(data, &rec, parent_tp, field);
        self.filed(&rec)
    }

    /**
    # Panics
    When the implementation is not yet written
    */
    pub fn record_finish(&mut self, data: &DbRef, rec: &DbRef, parent_tp: u16, field: u16) {
        // `@FR-H-WriteNull` — the twin of `record_new`'s: nothing was claimed, nothing is filed.
        if data.is_null() {
            return;
        }
        // @PLN157 § V-k — the twin of `record_new`'s short path: a plain vector's finish is
        // the length bump and nothing else (no siblings to link, no key to place).
        if field == u16::MAX && matches!(self.types[parent_tp as usize].parts, Parts::Vector(_)) {
            vector::vector_finish(data, &mut self.allocations);
            return;
        }
        // …and its field twin: `insert_record` on a vector IS `vector_finish`, and a field
        // with no sibling links nothing and displaces nothing.
        if let Some((d, _)) = self.plain_field_vector(data, parent_tp, field) {
            vector::vector_finish(&d, &mut self.allocations);
            return;
        }
        // @PLN25 single-payload: mirror `record_new`'s nullable-field redirect so the
        // create + finalize halves agree on the type/offset (a FIELD inside a `__nullable<S>`
        // element resolves on the payload's dense `S`, not the enum top level).
        let (parent_tp, data_owned) = self.nullable_field_parent(data, parent_tp, field);
        let data = &data_owned;
        // The top-level (`field == u16::MAX`) case is the parent itself; see `sub_record_type`.
        let tp = self.sub_record_type(parent_tp, field);
        let d = self.field_ref(data, parent_tp, field);
        // Does this field SHARE its records with a sibling?  A member of a linked
        // group does (@FR-Col-Group: several routes to ONE record set), and a displaced record
        // is then still held by the other member, so a dedup here must UNLINK ONLY.
        //
        // `secondary` already carries exactly that instruction, but it was describing the
        // collection's ROLE IN THIS CALL rather than who holds the record: the sibling inserts
        // below pass `true`, and the PRIMARY insert passed `false` unconditionally — including
        // when the field written is itself a group member.  So `g.ordered += [v]; g.by_nm +=
        // [v]` freed the record the first append had put in BOTH members, while the vector went
        // on holding it: every `text` field of that record read `null` and nothing reported.
        // The `integer` beside it survived, because only the nested heap was released.
        //
        // Non-empty `other_indexes` is the membership test — including the leading `u16::MAX`
        // marker form, which says this field is a VIEW of records another field also holds, and
        // is the direction that most needs the guard.
        let shares_records = field != u16::MAX
            && matches!(
                &self.types[parent_tp as usize].parts,
                Parts::Struct(fields) | Parts::EnumValue(_, fields)
                    if fields.get(field as usize).is_some_and(|f| !f.other_indexes.is_empty())
            );
        let mut displaced: Vec<DbRef> = Vec::new();
        displaced.extend(self.insert_record(&d, rec, tp, shares_records));
        self.link_siblings(data, rec, parent_tp, field, &mut displaced);
        self.settle_displaced(data, rec, parent_tp, field, &displaced);
    }

    /// Put a record ONE member of a linked group already holds into every OTHER member —
    /// the sibling half of [`Self::record_finish`] on its own (`@FR-Col-Group`: a record
    /// entering through any member is in every member).
    ///
    /// An element-level write through the vector member — `w.es[i] = e`, or the `Some`
    /// half of `w.es[i] = e` on a `vector<E?>` — keeps the record's IDENTITY and changes
    /// its contents, so the keyed views that index it by key are unlinked before the write
    /// and handed the record again after it.  The primary already holds it, and a
    /// `record_finish` here would append the record to the vector a second time.
    /// `OpLinkRecord` is the op that reaches this, emitted by the parser beside the write.
    pub fn link_record_siblings(&mut self, data: &DbRef, rec: &DbRef, parent_tp: u16, field: u16) {
        // A record that is not there links nowhere: the element place of an out-of-range
        // index reads null, and its write is a no-op.  Tested BEFORE any store is
        // resolved — an absent read answers `DbRef::NULL`, whose store number names no store.
        if rec.rec == 0 || data.rec == 0 {
            return;
        }
        let (parent_tp, data_owned) = self.nullable_field_parent(data, parent_tp, field);
        let mut displaced: Vec<DbRef> = Vec::new();
        self.link_siblings(&data_owned, rec, parent_tp, field, &mut displaced);
        self.settle_displaced(&data_owned, rec, parent_tp, field, &displaced);
    }

    /// The sibling walk itself, over a parent already redirected through
    /// [`Self::nullable_field_parent`]: every field named by `other_indexes` is handed
    /// the record as a SECONDARY insert (index-only, never freeing what it displaces).
    fn link_siblings(
        &mut self,
        data: &DbRef,
        rec: &DbRef,
        parent_tp: u16,
        field: u16,
        displaced: &mut Vec<DbRef>,
    ) {
        if field == u16::MAX {
            return;
        }
        // The sibling list is read out by index rather than by cloning the row's `Parts`:
        // this runs on every `record_finish` with a field, so the clone carried the
        // parent's whole field list per element append (@PLN157 § V-an, 1–2 % of the
        // drawing bench's `parse` row).  A field with no siblings — every plain vector —
        // reads one length and is done.
        let sibling_count = {
            let (Parts::Struct(fields) | Parts::EnumValue(_, fields)) =
                &self.types[parent_tp as usize].parts
            else {
                return;
            };
            fields[field as usize].other_indexes.len()
        };
        for i in 0..sibling_count {
            let (fld_nr, sibling_content) = {
                let (Parts::Struct(fields) | Parts::EnumValue(_, fields)) =
                    &self.types[parent_tp as usize].parts
                else {
                    unreachable!()
                };
                let fld_nr = fields[field as usize].other_indexes[i];
                // A leading `u16::MAX` marks this field as a VIEW of records
                // another field also holds — read by the JSON walk to skip
                // default-initialising it. It is a marker, not a field
                // number, so it is SKIPPED rather than treated as the end of
                // the list: that is what lets a view maintain its siblings
                // too, and an insert then means the same thing whichever of
                // the collections it is spelled through (@FR-Col-Group).
                if fld_nr == u16::MAX {
                    continue;
                }
                (fld_nr, fields[fld_nr as usize].content)
            };
            // @PLN25 Scope B — a keyed index over a shared NULLABLE array indexes only
            // the non-null records: when the sibling keyed element is `__nullable<S>`
            // and this record is the `Null` variant (discriminant 1 at byte offset 0),
            // skip the keyed insert.  The null stays in the vector (the primary insert
            // at the top of this fn) but is unreachable by key and cannot collide with a
            // real empty/zero-key element.  Inert for dense (non-nullable) keyed elements.
            // Index ONLY a `Some` record (discriminant 2).  A null element is either
            // the zeroed/absent slot (discriminant 0) or the explicit `Null` variant
            // (discriminant 1); both are skipped.
            if self.absent_nullable_record(self.content(sibling_content), rec) {
                continue;
            }
            let o = self.field_ref(data, parent_tp, fld_nr);
            // Secondary index for a sibling field — index-only, never
            // delete the displaced record here: `settle_displaced` decides it for the group.
            displaced.extend(self.insert_record(&o, rec, sibling_content, true));
        }
    }

    /// `@FR-Col-Group-Dup` — a record a repeated key displaced from ONE member of a linked
    /// group leaves EVERY keyed member, and is released when no vector member still holds it.
    ///
    /// Displacement is decided per member, inside each member's insert, and inside a group
    /// every one of those only UNLINKS (`secondary`), because a vector member may still hold
    /// the record.  Nothing took it out of the members where its key did NOT
    /// collide, and nothing asked whether any member still held it — so members keyed on
    /// different fields disagreed about the record set (`hash<B[bar]>` + `index<B[note]>`
    /// kept `1:x` in the index after `1:y` replaced it in the hash), and a group with no
    /// vector member stranded the record and its heap on every repeated key.
    ///
    /// Each keyed member is asked for the record under the record's OWN key and unlinks it
    /// only where the answer IS that record: the member where the key collided now answers
    /// the new record there, and an `index` asserts on removing what it does not hold.  A
    /// `trie` / `radix` allows duplicate keys, so a lookup names one of several; their
    /// removal is by identity and a no-op for a record they do not hold.  The vector member
    /// keeps the record — it has no key to refuse on — and is what decides the release.
    fn settle_displaced(
        &mut self,
        data: &DbRef,
        rec: &DbRef,
        parent_tp: u16,
        field: u16,
        displaced: &[DbRef],
    ) {
        if displaced.is_empty() || field == u16::MAX {
            return;
        }
        let members: Vec<(u16, u16)> = {
            let (Parts::Struct(fields) | Parts::EnumValue(_, fields)) =
                &self.types[parent_tp as usize].parts
            else {
                return;
            };
            std::iter::once(field)
                .chain(fields[field as usize].other_indexes.iter().copied())
                .filter(|m| *m != u16::MAX)
                .map(|m| (m, fields[m as usize].content))
                .collect()
        };
        let held_by_vector = members
            .iter()
            .any(|(_, tp)| matches!(self.types[*tp as usize].parts, Parts::Array(_)));
        let mut settled: Vec<u32> = Vec::new();
        for d in displaced {
            if d.rec == 0 || d.rec == rec.rec || settled.contains(&d.rec) {
                continue;
            }
            settled.push(d.rec);
            for &(m, m_tp) in &members {
                let o = self.field_ref(data, parent_tp, m);
                match self.types[m_tp as usize].parts {
                    Parts::Hash(..) | Parts::Index(..) | Parts::Ordered(..) => {
                        let key =
                            keys::get_key(d, &self.allocations, &self.types[m_tp as usize].keys);
                        if self.find(&o, m_tp, &key).rec == d.rec {
                            self.remove(&o, d, m_tp);
                        }
                    }
                    Parts::Trie(..) | Parts::Radix(..) => self.remove(&o, d, m_tp),
                    _ => {}
                }
            }
            if !held_by_vector {
                let content = self.content(members[0].1);
                self.remove_claims(d, content);
                self.store_mut(d).delete(d.rec);
            }
        }
    }

    /// True when the keyed field at byte offset `byte_off` in struct /
    /// enum-value type `struct_tp` is cross-linked with a sibling index (the
    /// multi-index case: two or more keyed fields sharing an element type are
    /// auto-linked in `types.rs`).  `OpSetKeyed` lacks the struct + field
    /// context to maintain the sibling indexes, so the parser falls back to the
    /// update-only path for these.
    #[must_use]
    pub fn keyed_field_is_linked(&self, struct_tp: u16, byte_off: u16) -> bool {
        if (struct_tp as usize) >= self.types.len() {
            return false;
        }
        if let Parts::Struct(fields) | Parts::EnumValue(_, fields) =
            &self.types[struct_tp as usize].parts
        {
            for f in fields {
                if f.position == byte_off {
                    return !f.other_indexes.is_empty();
                }
            }
        }
        false
    }

    /// Is the field at byte offset `byte_off` a MEMBER of a linked collection group — several
    /// routes to one record set (`@FR-Col-Group`)?
    ///
    /// [`Self::keyed_field_is_linked`] answers one DIRECTION of this and is not the same
    /// question: `other_indexes` is populated on the field that HOLDS the records, listing its
    /// views, so asking it of the view answers `false` for a one-vector-plus-one-keyed group —
    /// the commonest shape there is.  Measured: `d = &a.vp_look; d += [r]` reached `vp_look`
    /// alone while the direct `a.vp_look += [r]` reached both, so a caller using the linked test
    /// to decide whether the field spelling buys anything got the wrong answer at exactly the
    /// member whose spelling needs it.
    ///
    /// So both directions are asked: this field lists siblings, or some sibling lists this
    /// field.  The `u16::MAX` marker is not a field number and never matches one.
    #[must_use]
    pub fn field_is_group_member(&self, struct_tp: u16, byte_off: u16) -> bool {
        if (struct_tp as usize) >= self.types.len() {
            return false;
        }
        let (Parts::Struct(fields) | Parts::EnumValue(_, fields)) =
            &self.types[struct_tp as usize].parts
        else {
            return false;
        };
        let Some(nr) = fields.iter().position(|f| f.position == byte_off) else {
            return false;
        };
        let Ok(nr) = u16::try_from(nr) else {
            return false;
        };
        fields[nr as usize]
            .other_indexes
            .iter()
            .any(|&o| o != u16::MAX)
            || fields
                .iter()
                .enumerate()
                .any(|(i, f)| i != nr as usize && f.other_indexes.contains(&nr))
    }

    /// The content type of the field at byte offset `byte_off` in struct /
    /// enum-value type `struct_tp`, or `None` when there is no such field.
    ///
    /// The offset is what the IR carries (`OpGetField`'s second argument), so this is
    /// how a nested field access resolves the struct it reads out of.
    #[must_use]
    pub fn field_content_at(&self, struct_tp: u16, byte_off: u16) -> Option<u16> {
        if (struct_tp as usize) >= self.types.len() {
            return None;
        }
        let (Parts::Struct(fields) | Parts::EnumValue(_, fields)) =
            &self.types[struct_tp as usize].parts
        else {
            return None;
        };
        fields
            .iter()
            .find(|f| f.position == byte_off)
            .map(|f| f.content)
    }

    /// Insert every record the vector `primary` holds into the group member
    /// `view`, whose collection type is `view_tp` — a whole-vector write reaches every member
    /// (`@FR-Col-Group`).
    ///
    /// `Stores::record_finish` is the chokepoint that maintains a linked group: it walks the
    /// field's `other_indexes` and inserts the record into every sibling, so every route that
    /// adds records ONE AT A TIME keeps the members agreeing.  A whole-vector write does not
    /// pass through it — `OpAppendVector` reaches `vector_add` → `vector_add_array`, which
    /// moves the records in bulk — so the views stayed empty and nothing said so: `len`
    /// answered `0` and a lookup answered `null`, both legal values for an empty group.
    ///
    /// The records are NOT copied.  A group is several routes to a SINGLE record set, so the
    /// view is handed the primary's own element records by id, exactly as `record_finish`
    /// hands them over — which is what makes a write through the vector visible through the
    /// view.  `secondary: true` says so: the view indexes, and never frees.
    ///
    /// Reads the array through `is_linked`, not through the caller's word: a grouped element
    /// type is promoted to `Parts::Array` (a u32 rec-id per slot) by `finish_type`, and on an
    /// UNPROMOTED vector those same bytes are inline payload, so walking them as ids would
    /// hand `insert_record` addresses built out of field data.
    pub fn index_group_records(
        &mut self,
        primary: &DbRef,
        view: &DbRef,
        view_tp: u16,
        parent_tp: u16,
        fld: u16,
    ) {
        if (view_tp as usize) >= self.types.len() {
            return;
        }
        let elem = self.content(view_tp);
        if elem == u16::MAX || !self.is_linked(elem) {
            return;
        }
        let length = vector::length_vector(primary, &self.allocations);
        if length == 0 {
            return;
        }
        let arr = keys::store(primary, &self.allocations).get_u32_raw(primary.rec, primary.pos);
        if arr == 0 {
            return;
        }
        for i in 0..length {
            let rec = keys::store(primary, &self.allocations).get_u32_raw(arr, 8 + 4 * i);
            // A null element stays out of the index: it is reachable in the vector by
            // position and has no key to be found under.
            if rec == 0 {
                continue;
            }
            let elem_ref = DbRef {
                store_nr: primary.store_nr,
                rec,
                pos: 8,
            };
            // Nor has the null record of a `vector<S?>`, which a second vector still lists.
            if self.absent_nullable_record(elem, &elem_ref)
                && !matches!(self.types[view_tp as usize].parts, Parts::Array(_))
            {
                continue;
            }
            // A displaced record is settled across the whole group below, once this view
            // holds everything it will.
            let _ = self.insert_record(view, &elem_ref, view_tp, true);
        }
        self.settle_group(primary, parent_tp, fld);
    }

    /// `@FR-Col-Group-Dup` for a WHOLE-VECTOR write — the bulk twin of
    /// [`Self::settle_displaced`].
    ///
    /// The records reach the views one view at a time (one `OpIndexGroup` per member), so a
    /// record displaced from one view by a later record with its key is still in every view
    /// indexed before it, and is filed again in every view indexed after — the vector still
    /// holds it.  Keys are unique per keyed member, so the per-record rule settles to one
    /// statement about the final state: a record stays in the keyed members exactly when no
    /// LATER record in the vector shares one of its keys.  Once every view is indexed, each
    /// keyed member answers the LAST record under each of its keys, so a record some member
    /// answers a DIFFERENT record for is displaced and leaves every keyed member.  Run after
    /// each view, the pass the last view runs is the one that sees them all; a member not
    /// indexed yet answers nothing and says nothing.  The vector keeps every record, so
    /// nothing is released here.
    fn settle_group(&mut self, primary: &DbRef, parent_tp: u16, fld: u16) {
        if fld == u16::MAX || (parent_tp as usize) >= self.types.len() {
            return;
        }
        let (members, elem, base) = {
            let (Parts::Struct(fields) | Parts::EnumValue(_, fields)) =
                &self.types[parent_tp as usize].parts
            else {
                return;
            };
            let Some(f) = fields.get(fld as usize) else {
                return;
            };
            let Parts::Array(elem) = self.types[f.content as usize].parts else {
                return;
            };
            let position = u32::from(f.position);
            if primary.pos < position {
                return;
            }
            let members: Vec<(u16, u16)> = f
                .other_indexes
                .iter()
                .copied()
                .filter(|m| *m != u16::MAX)
                .map(|m| (m, fields[m as usize].content))
                .collect();
            (members, elem, primary.pos - position)
        };
        let data = DbRef {
            store_nr: primary.store_nr,
            rec: primary.rec,
            pos: base,
        };
        let length = vector::length_vector(primary, &self.allocations);
        let arr = keys::store(primary, &self.allocations).get_u32_raw(primary.rec, primary.pos);
        if length == 0 || arr == 0 {
            return;
        }
        for i in 0..length {
            let id = keys::store(primary, &self.allocations).get_u32_raw(arr, 8 + 4 * i);
            let r = DbRef {
                store_nr: primary.store_nr,
                rec: id,
                pos: 8,
            };
            if id == 0 || self.absent_nullable_record(elem, &r) {
                continue;
            }
            let answers = |s: &Self, m: u16, m_tp: u16| -> Option<u32> {
                if !matches!(
                    s.types[m_tp as usize].parts,
                    Parts::Hash(..) | Parts::Index(..) | Parts::Ordered(..)
                ) {
                    return None;
                }
                let o = s.field_ref(&data, parent_tp, m);
                let key = keys::get_key(&r, &s.allocations, &s.types[m_tp as usize].keys);
                Some(s.find(&o, m_tp, &key).rec)
            };
            let displaced = members
                .iter()
                .any(|&(m, m_tp)| answers(self, m, m_tp).is_some_and(|got| got != 0 && got != id));
            if !displaced {
                continue;
            }
            for &(m, m_tp) in &members {
                let o = self.field_ref(&data, parent_tp, m);
                match self.types[m_tp as usize].parts {
                    Parts::Hash(..) | Parts::Index(..) | Parts::Ordered(..) => {
                        if answers(self, m, m_tp) == Some(id) {
                            self.remove(&o, &r, m_tp);
                        }
                    }
                    Parts::Trie(..) | Parts::Radix(..) => self.remove(&o, &r, m_tp),
                    _ => {}
                }
            }
        }
    }

    /// Does any record of this program stand in more than one collection of its holder?
    #[must_use]
    pub fn links_records(&self) -> bool {
        self.types.iter().any(|t| t.linked)
    }

    /// The name of field `field` of record type `tp`.
    #[must_use]
    pub fn name_of_field(&self, tp: u16, field: u16) -> Option<&str> {
        match &self.types.get(tp as usize)?.parts {
            Parts::Struct(fields) | Parts::EnumValue(_, fields) => {
                fields.get(field as usize).map(|f| f.name.as_str())
            }
            _ => None,
        }
    }

    /// The FIELD INDEX of the field at byte offset `byte_off` in the struct or
    /// enum-value type `struct_tp`, or `None` when no field sits there.
    ///
    /// A field ref names a byte POSITION, while every group question — `other_indexes`, the
    /// sibling walk in [`Self::record_finish`] — is asked by field NUMBER. The two are
    /// related only through the field list, so the translation lives here beside the list
    /// rather than being re-derived at each caller.
    #[must_use]
    pub fn field_index_at(&self, struct_tp: u16, byte_off: u16) -> Option<u16> {
        if (struct_tp as usize) >= self.types.len() {
            return None;
        }
        let (Parts::Struct(fields) | Parts::EnumValue(_, fields)) =
            &self.types[struct_tp as usize].parts
        else {
            return None;
        };
        fields
            .iter()
            .position(|f| f.position == byte_off)
            .map(|i| i as u16)
    }

    /// `@FR-H-RefHome` — the record type a collection type holds, for a place that is one of
    /// its elements: a vector-like one's, or a keyed one's (`hash`, `index`, `spatial`, a
    /// trie), whose element a key lookup (`OpGetRecord`) names.
    #[must_use]
    pub fn collection_content(&self, tp: u16) -> Option<u16> {
        match &self.types.get(tp as usize)?.parts {
            Parts::Vector(c)
            | Parts::Array(c)
            | Parts::Sorted(c, _)
            | Parts::Ordered(c, _)
            | Parts::Hash(c, _)
            | Parts::Index(c, _)
            | Parts::Radix(c, _)
            | Parts::Trie(c, _) => Some(*c),
            _ => None,
        }
    }

    /// `@FR-H-RefHome` — does any record type but `link` hold a user's `reference<T>` field?
    /// A program without one stores no reference, so the analysis has nothing to judge.
    #[must_use]
    pub fn has_reference_fields(&self, link: u16) -> bool {
        self.types.iter().enumerate().any(|(n, t)| match &t.parts {
            Parts::Struct(fields) | Parts::EnumValue(_, fields) => {
                n != usize::from(link)
                    && fields.iter().any(|f| {
                        f.target != u16::MAX
                            && matches!(
                                self.types.get(f.content as usize).map(|t| &t.parts),
                                Some(Parts::DbRef)
                            )
                    })
            }
            _ => false,
        })
    }

    /// `@FR-H-RefHome` — the user's `reference<T>` fields (a stored reference with a target
    /// type) at byte `byte_off` of a record of type `tp`.  A struct or a variant has at most
    /// one.  A struct enum's record is one of its variants, and the place a variant literal
    /// writes into is typed as the enum, so each variant's field there counts (loft#2612).
    fn reference_fields_at(&self, tp: u16, byte_off: u16) -> Vec<&Field> {
        let user_ref = |f: &&Field| {
            f.position == byte_off
                && f.target != u16::MAX
                && matches!(
                    self.types.get(f.content as usize).map(|t| &t.parts),
                    Some(Parts::DbRef)
                )
        };
        match self.types.get(tp as usize).map(|t| &t.parts) {
            Some(Parts::Struct(fields) | Parts::EnumValue(_, fields)) => {
                fields.iter().filter(user_ref).collect()
            }
            Some(Parts::Enum(variants)) if self.is_struct_enum(tp) => variants
                .iter()
                .filter_map(
                    |(v, _)| match self.types.get(*v as usize).map(|t| &t.parts) {
                        Some(Parts::EnumValue(_, fields)) => fields.iter().find(user_ref),
                        _ => None,
                    },
                )
                .collect(),
            _ => Vec::new(),
        }
    }

    /// `@FR-H-RefHome` — the record type a user's `reference<T>` field at byte `byte_off` of
    /// record type `struct_tp` names: the type a copy of its record is made as.  Where the
    /// variants of a struct enum name different types there, the one `value_tp` (the type of
    /// the record written) is; `None` when that does not settle it.
    #[must_use]
    pub fn reference_field_target(
        &self,
        struct_tp: u16,
        byte_off: u16,
        value_tp: Option<u16>,
    ) -> Option<u16> {
        let fields = self.reference_fields_at(struct_tp, byte_off);
        let first = fields.first()?.target;
        if fields.iter().all(|f| f.target == first) {
            return Some(first);
        }
        let v = value_tp?;
        fields.iter().any(|f| f.target == v).then_some(v)
    }

    /// `@FR-H-RefHome` — the name of the field at byte `byte_off` of record type `struct_tp`
    /// when it is a user's `reference<T>` (a stored reference with a target type); `None` for
    /// any other field, a closure's captured reference included.
    #[must_use]
    pub fn reference_field_name(&self, struct_tp: u16, byte_off: u16) -> Option<String> {
        self.reference_fields_at(struct_tp, byte_off)
            .first()
            .map(|f| f.name.clone())
    }

    /// `@FR-H-Removed` — the element type whose records a clear of the vector field at
    /// `byte_off` of `struct_tp` releases one by one: the field is an `array` (its element
    /// type linked, each element a record of its own) and it holds those records itself —
    /// it is in no group, or it is the group's holder rather than a view of it.  `None` for
    /// every other field: an inline element dies with the length reset, and a view's records
    /// belong to the holder.
    #[must_use]
    pub fn clear_releases_records(&self, struct_tp: u16, byte_off: u16) -> Option<u16> {
        let (Parts::Struct(fields) | Parts::EnumValue(_, fields)) =
            &self.types.get(struct_tp as usize)?.parts
        else {
            return None;
        };
        let f = fields.iter().find(|f| f.position == byte_off)?;
        let Parts::Array(elem) = self.types.get(f.content as usize)?.parts else {
            return None;
        };
        (f.other_indexes.first() != Some(&u16::MAX)).then_some(elem)
    }

    /// `@FR-Col-Group` — the members of the linked collection group the keyed field at
    /// `byte_off` belongs to, as `(byte_off, collection_tp, is_view)` per member,
    /// INCLUDING the field itself. Empty when the field is not in a group.
    ///
    /// Ordering a clear needs three facts the parser cannot read off the
    /// expression: which member owns the records, where each sibling sits in the
    /// struct, and what type each one is. `types.rs` records all three — a
    /// leading `u16::MAX` in `other_indexes` marks a VIEW, the rest of the list
    /// names the other members by field number — so this reads them out in one
    /// place rather than having the caller re-walk the schema per question.
    #[must_use]
    pub fn keyed_group_members(&self, struct_tp: u16, byte_off: u16) -> Vec<(u16, u16, bool)> {
        if (struct_tp as usize) >= self.types.len() {
            return Vec::new();
        }
        let (Parts::Struct(fields) | Parts::EnumValue(_, fields)) =
            &self.types[struct_tp as usize].parts
        else {
            return Vec::new();
        };
        let Some(me) = fields.iter().position(|f| f.position == byte_off) else {
            return Vec::new();
        };
        if fields[me].other_indexes.is_empty() {
            return Vec::new();
        }
        // The list on the field names the OTHER members; add itself to get the
        // whole group. A `u16::MAX` entry is the view MARKER, not a field number.
        let mut nrs: Vec<u16> = vec![me as u16];
        nrs.extend(
            fields[me]
                .other_indexes
                .iter()
                .copied()
                .filter(|n| *n != u16::MAX),
        );
        nrs.sort_unstable();
        nrs.dedup();
        nrs.iter()
            .filter_map(|n| {
                let f = fields.get(*n as usize)?;
                Some((
                    f.position,
                    f.content,
                    f.other_indexes.first() == Some(&u16::MAX),
                ))
            })
            .collect()
    }

    pub(super) fn field_ref(&self, data: &DbRef, parent_tp: u16, field: u16) -> DbRef {
        if field == u16::MAX {
            *data
        } else if let Parts::Struct(fields) | Parts::EnumValue(_, fields) =
            &self.types[parent_tp as usize].parts
        {
            DbRef {
                store_nr: data.store_nr,
                rec: data.rec,
                pos: data.pos + u32::from(fields[field as usize].position),
            }
        } else {
            *data
        }
    }

    /// Back `reserve(h, n)` on a hash: size its bucket table for `n` entries up front
    /// so filling it does not rebuild the table along the way.
    ///
    /// Capacity only — the collection's contents and its `len` are untouched, and a
    /// count the table already covers does nothing.  A non-hash `tp` cannot reach here
    /// (the parser only emits `OpReserveHash` for a hash), so it is a silent no-op
    /// rather than a fault.
    pub fn reserve_hash(&mut self, data: &DbRef, count: i64, tp: u16) {
        let Parts::Hash(c, _) = self.types[tp as usize].parts else {
            return;
        };
        let keys = self.types[tp as usize].keys.clone();
        // Stride 0 for a hash whose records a sibling `array` / `ordered` also
        // holds: those entries are allocated one per record (see `record_new`),
        // and stride 0 is how a table records that it BORROWS them. Sizing the
        // table with a real stride here would claim an arena the entries never
        // come from, and make the teardown believe it owns them (loft#843).
        let stride = if self.types[c as usize].linked {
            0
        } else {
            crate::hash::stride_for(u32::from(self.size(c)))
        };
        crate::hash::reserve_with_scratches(
            data,
            count,
            stride,
            &mut self.allocations,
            &keys,
            &mut self.live_scratches,
        );
    }

    /// `LOFT_KEYED_VERIFY`'s check of one `hash::probe_for_insert` answer against the
    /// lookup `dedup_keyed` runs: the same duplicate, or none on both sides.
    fn verify_probe(&self, data: &DbRef, rec: &DbRef, tp: u16, probed: &hash::Probed) {
        let key = keys::get_key(rec, &self.allocations, &self.types[tp as usize].keys);
        let looked = self.find(data, tp, &key);
        let looked = (looked.rec != 0 && (looked.rec, looked.pos) != (rec.rec, rec.pos))
            .then_some((looked.rec, looked.pos));
        let walked = match probed {
            hash::Probed::Unknown => return,
            hash::Probed::Free { .. } => None,
            hash::Probed::Present { entry: e, .. } => Some((e.rec, e.pos)),
        };
        assert!(
            walked == looked,
            "LOFT_KEYED_VERIFY: the one-probe insert found duplicate {walked:?} where the \
             lookup finds {looked:?}"
        );
    }

    /// `LOFT_KEYED_VERIFY`'s check of the duplicate `btree::add` reports, taken BEFORE the
    /// add on a throwaway descent: the record `dedup_keyed`'s lookup names, or none.
    fn verify_tree_duplicate(&self, data: &DbRef, rec: &DbRef, tp: u16) {
        let key = keys::get_key(rec, &self.allocations, &self.types[tp as usize].keys);
        let looked = self.find(data, tp, &key);
        let looked = if looked.rec != 0 && looked.rec != rec.rec {
            looked.rec
        } else {
            0
        };
        let walked =
            btree::find_exact(data, &self.allocations, &self.types[tp as usize].keys, &key);
        let walked = if walked == rec.rec { 0 } else { walked };
        assert!(
            walked == looked,
            "LOFT_KEYED_VERIFY: the insert's descent meets duplicate {walked} where the \
             lookup finds {looked}"
        );
    }

    /// File `rec` in the collection at `data`.  A keyed kind first displaces any record already
    /// under `rec`'s key; with `secondary` that record is only UNLINKED — a group member, whose
    /// records another member may still hold — and it is answered, so the caller can settle it
    /// across the whole group ([`Self::settle_displaced`]).  Without `secondary` the displaced
    /// record is released here and `None` is answered.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(super) fn insert_record(
        &mut self,
        data: &DbRef,
        rec: &DbRef,
        tp: u16,
        secondary: bool,
    ) -> Option<DbRef> {
        // The kind and its content id are two words; cloning the whole `Parts` (a
        // `Struct`'s field list included) per insert was 1.5 % of the `lock` row
        // (@PLN157 § V-k).  The arms borrow `self` mutably, so the match is on a copy of
        // exactly what they read.
        let kind = InsertKind::of(&self.types[tp as usize].parts);
        let mut displaced = None;
        match kind {
            InsertKind::Vector => {
                vector::vector_finish(data, &mut self.allocations);
            }
            InsertKind::Sorted(c) => {
                let size = u32::from(self.size(c));
                vector::sorted_finish(
                    data,
                    size,
                    &self.types[tp as usize].keys,
                    &mut self.allocations,
                );
            }
            InsertKind::Array => {
                let reference = vector::vector_append(data, 4, &mut self.allocations);
                self.store_mut(data)
                    .set_u32_raw(reference.rec, reference.pos, rec.rec);
                vector::vector_finish(data, &mut self.allocations);
            }
            InsertKind::Hash(c) => {
                // @FR-Col-Insert — replace any existing record with this key (dedup),
                // then file the new one.  ONE walk answers both where it can
                // (`hash::probe_for_insert`); the two-walk form below is its fallback
                // and what `LOFT_NO_ONE_PROBE_INSERT=1` selects.
                let probed = if keys::one_probe_insert_enabled() {
                    hash::probe_for_insert(
                        data,
                        rec,
                        &self.allocations,
                        &self.types[tp as usize].keys,
                    )
                } else {
                    hash::Probed::Unknown
                };
                if keys::keyed_verify() {
                    self.verify_probe(data, rec, tp, &probed);
                }
                match probed {
                    hash::Probed::Free { bucket, index, tag } => hash::add_at_with_scratches(
                        data,
                        rec,
                        bucket,
                        index,
                        tag,
                        &mut self.allocations,
                        &self.types[tp as usize].keys,
                        &mut self.live_scratches,
                    ),
                    hash::Probed::Present {
                        entry: existing,
                        bucket,
                        index,
                    } if keys::keyed_replace_enabled() => {
                        // The new record takes the displaced entry's bucket (`@FR-I-Snapshot`):
                        // the unlink, its back-shift and the second walk of `hash::add` all left
                        // the table exactly as this one write does, and live snapshot scratches
                        // keep the key by pointing at `rec` instead of `existing`.
                        self.replace_in_scratches(data, &existing, rec);
                        let gone = hash::replace_at(data, bucket, index, &mut self.allocations);
                        if !secondary {
                            self.release_hash_entry(data, &existing, gone, c);
                        }
                        if keys::keyed_verify() {
                            let key = keys::get_key(
                                rec,
                                &self.allocations,
                                &self.types[tp as usize].keys,
                            );
                            let found = self.find(data, tp, &key);
                            assert!(
                                (found.rec, found.pos) == (rec.rec, rec.pos),
                                "LOFT_KEYED_VERIFY: the replaced bucket answers {found:?} \
                                 where the insert filed {rec:?}"
                            );
                        }
                        displaced = Some(existing);
                    }
                    hash::Probed::Present {
                        entry: existing, ..
                    } => {
                        self.displace_keyed(data, &existing, tp, c, secondary);
                        let filed = hash::add_with_scratches(
                            data,
                            rec,
                            &mut self.allocations,
                            &self.types[tp as usize].keys,
                            &mut self.live_scratches,
                        );
                        self.replace_in_scratches(data, &existing, &filed);
                        displaced = Some(existing);
                        self.last_filed = (filed != *rec).then_some((*rec, filed));
                    }
                    hash::Probed::Unknown => {
                        displaced = self.dedup_keyed(data, rec, tp, c, secondary);
                        let filed = hash::add_with_scratches(
                            data,
                            rec,
                            &mut self.allocations,
                            &self.types[tp as usize].keys,
                            &mut self.live_scratches,
                        );
                        if let Some(existing) = &displaced {
                            self.replace_in_scratches(data, existing, &filed);
                        }
                        self.last_filed = (filed != *rec).then_some((*rec, filed));
                    }
                }
            }
            InsertKind::Index(c) => {
                // @FR-Col-Insert — replace any existing record with this key (dedup);
                // `btree::add` otherwise refuses the duplicate and keeps the existing one.
                debug_assert_eq!(
                    rec.store_nr, data.store_nr,
                    "an index's records live in its store"
                );
                if !keys::fast_order_enabled() {
                    let gone = self.dedup_keyed(data, rec, tp, c, secondary);
                    btree::add(
                        data,
                        rec.rec,
                        &mut self.allocations,
                        &self.types[tp as usize].keys,
                    );
                    return if secondary { gone } else { None };
                }
                // The insert's OWN descent finds any duplicate: a refused `btree::add`
                // names it and leaves the tree intact, so only a displacement pays a
                // second descent.
                if keys::keyed_verify() {
                    self.verify_tree_duplicate(data, rec, tp);
                }
                let duplicate = btree::add(
                    data,
                    rec.rec,
                    &mut self.allocations,
                    &self.types[tp as usize].keys,
                );
                if duplicate != 0 {
                    let existing = DbRef {
                        store_nr: data.store_nr,
                        rec: duplicate,
                        pos: 8,
                    };
                    self.displace_keyed(data, &existing, tp, c, secondary);
                    displaced = Some(existing);
                    btree::add(
                        data,
                        rec.rec,
                        &mut self.allocations,
                        &self.types[tp as usize].keys,
                    );
                }
            }
            InsertKind::Ordered(c) => {
                // @FR-Col-Insert — the insert's own search finds the record this key
                // already held and puts the new one in its slot; releasing it is the part
                // `dedup_keyed` does for a hash / index.  An `ordered` element is a record of
                // its own, so it owns its block as well as its claims — except in a linked
                // group, where a sibling still holds it and the displacement only unlinks
                // (@FR-Col-Group-Dup, `secondary`).
                let gone = vector::ordered_finish(
                    data,
                    rec,
                    &self.types[tp as usize].keys,
                    &mut self.allocations,
                );
                if gone != 0 {
                    let old = DbRef {
                        store_nr: data.store_nr,
                        rec: gone,
                        pos: RECORD_PAYLOAD,
                    };
                    if secondary {
                        displaced = Some(old);
                    } else {
                        self.remove_claims(&old, c);
                        self.store_mut(data).delete(gone);
                    }
                }
            }
            InsertKind::Trie(c) => {
                // @FR-Col-Insert, @FR-I-Snapshot, @C68 — a trie key names one record: the record
                // already filed under this key is displaced first and replaced in any live
                // snapshot walk.  (A spatial keeps both: its key is a point, and two records may
                // share one.)
                displaced = self.dedup_keyed(data, rec, tp, c, secondary);
                let keys = self.types[tp as usize].keys.clone();
                crate::trie_db::add(data, rec, &mut self.allocations, &keys);
                if let Some(existing) = &displaced {
                    self.replace_in_scratches(data, existing, rec);
                }
            }
            InsertKind::Radix => {
                // @PLN48 S2 — no dedup: two records may share a cell (they differ in
                // the id suffix and land adjacent), which is what a spatial index
                // needs.  A future `radix<T[k]>` map surface can layer dedup on top.
                let keys = self.types[tp as usize].keys.clone();
                crate::radix_db::add(data, rec, &mut self.allocations, &keys);
            }
            InsertKind::Other => (),
        }
        if secondary { displaced } else { None }
    }

    /// Sound cross-store byte copy.  Copies `len` bytes from `src_idx`'s record
    /// (`src_rec` @ `from_pos`) into `dst_idx`'s record (`dst_rec` @ `to_pos`).
    /// `get_disjoint_mut` produces the two store borrows from disjoint
    /// sub-ranges of `allocations`, avoiding simultaneous aliasing borrows over
    /// the whole slice under Stacked Borrows.  Caller guarantees `src_idx != dst_idx`.
    #[allow(clippy::too_many_arguments)] // low-level (idx, rec, pos) src+dst+len copy descriptor
    pub(crate) fn copy_block_cross_store(
        &mut self,
        src_idx: u16,
        src_rec: u32,
        from_pos: isize,
        dst_idx: u16,
        dst_rec: u32,
        to_pos: isize,
        len: isize,
    ) {
        let [src_store, dst_store] = self
            .allocations
            .get_disjoint_mut([src_idx as usize, dst_idx as usize])
            .expect("copy_block_cross_store: src and dst store indices must be distinct");
        let src_store: &Store = src_store;
        src_store.copy_block_between(src_rec, from_pos, dst_store, dst_rec, to_pos, len);
    }

    /// Read the rec-id u32 at `host_field` and construct a `DbRef` pointing at
    /// element `[0]`'s standard struct payload start (`pos=8`) in the same
    /// Store as the host.  Returns the null sentinel (`store_nr=u16::MAX, rec=0,
    /// pos=0`) when the rec-id is 0 (non-capturing / default-init case).
    ///
    /// # Panics
    /// Under `LOFT_STRICT_STORES=1`, when the field names a record that is not live in the
    /// host's store.
    #[must_use]
    pub fn ref_from_child_rec(&self, host_field: &DbRef) -> DbRef {
        // `@FR-L-Null-Which` — a read that names no record answers `nullref` AT THE READ: the
        // field of an ABSENT holder (`t.left` with `t: Node?` null, `h.root.left` with the
        // tagged root absent) is no field at all, as `set_child_rec`, `new_child_rec` and the C
        // twin `loft_ref_from_child_rec` already say.  Read on, it reached the store accessor
        // with the null reference and the interpreter stopped with an internal error.
        if host_field.store_nr == u16::MAX || host_field.rec == 0 {
            return DbRef::NULL;
        }
        let store = keys::store(host_field, &self.allocations);
        let rec = store.get_u32_raw(host_field.rec, host_field.pos);
        // `@FR-L-OutOfLine` I1 — a child lives in its host's store, so under strict stores the
        // number must name a live record there: a copy that carried it into another store, or
        // a read after the child's release, is caught here instead of reading foreign bytes.
        // Record 1 counts when claimed: `@FR-R-HostStore` builds a whole tree in one store, so
        // the first leaf is the store's first record and a node built later adopts it.
        let live = rec == 0
            || !crate::keys::strict_stores()
            || store.is_claimed_record(rec)
            || (rec == crate::store::PRIMARY && store.has_root_record());
        if !live {
            crate::fault_log::record(
                "use-after-free",
                &[
                    ("store", host_field.store_nr.to_string()),
                    (
                        "detail",
                        format!(
                            "child record {rec} of #{}.{}+{} is not live",
                            host_field.store_nr, host_field.rec, host_field.pos
                        ),
                    ),
                ],
            );
        }
        assert!(
            live,
            "strict stores: the child-record field at #{}.{}+{} names record {rec}, which \
             is not a live record of store #{} — the child was released, or its number \
             left its host's store",
            host_field.store_nr, host_field.rec, host_field.pos, host_field.store_nr
        );
        if rec == 0 {
            DbRef::NULL
        } else {
            DbRef {
                store_nr: host_field.store_nr,
                rec,
                pos: 8,
            }
        }
    }

    /// `OpSlotTag` ([`crate::keys::slot_tag`]).
    #[must_use]
    pub fn slot_tag(&self, field: &DbRef) -> DbRef {
        crate::keys::slot_tag(field)
    }

    /// `@FR-F-ParamRef` (@PLN219) — what a slot cell's content reads as: the child a tagged
    /// field address holds ([`crate::keys::SLOT_FIELD_BIT`]), else the content itself.  A
    /// field links its content directly: a recursive `τ?` slot is the link word (`@C182`).
    #[must_use]
    pub fn slot_read(&self, content: &DbRef) -> DbRef {
        if crate::keys::slot_is_field(content) {
            self.ref_from_child_rec(&crate::keys::slot_field(content))
        } else {
            *content
        }
    }

    /// `OpMoveSlotRef` — `slot = slot.f` through a slot cell: the move (`move_child_rec`) when the
    /// cell names a field, else the cell takes the child's view (the variable's write-back).
    pub fn slot_move(&mut self, cell: &mut DbRef, src: &DbRef, tp: u16) {
        if crate::keys::slot_is_field(cell) {
            let field = crate::keys::slot_field(cell);
            self.move_child_rec(&field, src, tp);
        } else {
            // The variable's write-back: it views its own child now, and the store it held is
            // released where the child is not in it — a drain's last step reads null.
            let old = *cell;
            *cell = self.ref_from_child_rec(src);
            self.free_displaced(&old, cell);
        }
    }

    /// `@FR-F-ParamRef` (@PLN219) — a whole write through a slot cell: a cell naming a field is
    /// the field write `h.f = v` (`OpSetChildRec`, `raw_tp` with its `COPY_FREE_SOURCE` bit
    /// giving up an owned value's store), and the cell keeps naming the field; any other cell
    /// takes the value, as the write-back to a variable does.  The free bit is then not used:
    /// the value moved into the caller's variable.
    pub fn slot_write(&mut self, cell: &mut DbRef, data: &DbRef, raw_tp: u16) {
        if crate::keys::slot_is_field(cell) {
            let field = crate::keys::slot_field(cell);
            self.set_child_rec(&field, data, raw_tp);
        } else {
            *cell = *data;
        }
    }

    /// The words a `tp` child record claims: its header word and its payload, an enum's at
    /// its largest variant's size (`enum_parent_size`).
    #[must_use]
    pub fn child_rec_words(&self, tp: u16) -> u32 {
        1 + u32::from(self.enum_parent_size(tp)).div_ceil(8)
    }

    /// `OpSetChildRec` — `@FR-B-OutOfLine`: write the `tp` value `data` into the out-of-line
    /// field at `field`, with an inline field's value semantics.
    ///
    /// - A null value releases the child the field held, all the way down, and leaves the
    ///   field absent (record 0).  `Store::delete` entombs it where a stored reference named
    ///   it (`@FR-H-Removed`), so such a link reads null afterwards.
    /// - The child the field already holds, written back, is left as it is.
    /// - A value is copied into a FRESH record of the host's store first, because it may lie
    ///   inside the child it replaces (`t.left = t.left.left`).  An absent field then takes
    ///   the fresh record.  A present child keeps its record NUMBER: its claims are released
    ///   and the fresh bytes moved into it, so a view of the child still names it and sees the
    ///   new value, as a view of an inline field does.
    ///
    /// `raw_tp`'s `COPY_FREE_SOURCE` bit releases a given-up source store after the copy, as
    /// `OpCopyRecord`'s does.
    pub fn set_child_rec(&mut self, field: &DbRef, data: &DbRef, raw_tp: u16) {
        let free_source = raw_tp & crate::keys::COPY_FREE_SOURCE != 0;
        let tp = raw_tp & crate::keys::COPY_TP_MASK;
        let present = data.store_nr != u16::MAX && data.rec != 0;
        if field.store_nr == u16::MAX || field.rec == 0 {
            if free_source && present {
                self.release_copy_source(data, field);
            }
            return;
        }
        let old = self.store(field).get_u32_raw(field.rec, field.pos);
        if !present {
            if old != 0 {
                self.store_mut(field).set_u32_raw(field.rec, field.pos, 0);
                let old_db = DbRef {
                    store_nr: field.store_nr,
                    rec: old,
                    pos: 8,
                };
                self.remove_claims(&old_db, tp);
                self.store_mut(field).delete(old);
            }
            return;
        }
        // The child the field already holds, written back — `t.left = insert(t.left, k)` with the
        // callee handing its argument back: the field already says it, so nothing is copied or
        // released, where the copy below cost the child's whole extent per write.
        if old != 0 && data.store_nr == field.store_nr && data.rec == old && data.pos == 8 {
            return;
        }
        let size = u32::from(self.enum_parent_size(tp));
        let words = self.child_rec_words(tp);
        let fresh = self.allocations[field.store_nr as usize].claim(words);
        let fresh_db = DbRef {
            store_nr: field.store_nr,
            rec: fresh,
            pos: 8,
        };
        self.copy_block(data, &fresh_db, size);
        self.copy_claims(data, &fresh_db, tp);
        if old == 0 {
            self.store_mut(field)
                .set_u32_raw(field.rec, field.pos, fresh);
        } else {
            let old_db = DbRef {
                store_nr: field.store_nr,
                rec: old,
                pos: 8,
            };
            self.remove_claims(&old_db, tp);
            self.store_mut(field)
                .copy_block(fresh, 8, old, 8, size as isize);
            self.store_mut(field).delete(fresh);
        }
        if free_source {
            self.release_copy_source(data, field);
        }
    }

    /// `OpChildRec` — a fresh `tp` child record in `host_field`'s store, default-filled, its
    /// rec-id written into the field (loft#1867).  In-store mechanics only: a record the field
    /// held before is released as BYTES of this store; what it adopted outside the store is
    /// the emitted cascade's to release (CODEGEN_METHOD.md § Ownership and copy semantics are
    /// emitted code).
    pub fn new_child_rec(&mut self, host_field: &DbRef, tp: u16) -> DbRef {
        if host_field.store_nr == u16::MAX || host_field.rec == 0 {
            return DbRef::NULL;
        }
        let old = self
            .store(host_field)
            .get_u32_raw(host_field.rec, host_field.pos);
        if old != 0 {
            let old_db = DbRef {
                store_nr: host_field.store_nr,
                rec: old,
                pos: 8,
            };
            self.remove_claims(&old_db, tp);
            self.store_mut(host_field).delete(old);
        }
        let words = self.child_rec_words(tp);
        let rec = self.allocations[host_field.store_nr as usize].claim(words);
        let db = DbRef {
            store_nr: host_field.store_nr,
            rec,
            pos: 8,
        };
        self.set_default_value(tp, &db);
        self.store_mut(host_field)
            .set_u32_raw(host_field.rec, host_field.pos, rec);
        db
    }

    /// Make `db` (dest) hold `o_db` (src)'s content — the aliasing-safe vector
    /// "deliver into buffer" the return machinery needs.  When `db` and `o_db`
    /// name the SAME backing vector (the NRVO case where a returned local still
    /// ALIASES the function's buffer — `out` borrows `__vdb_1`, and the buffer is
    /// the return slot), the content is ALREADY in place: clearing first would
    /// DESTROY it, which is the `clear(buf); append(buf, out)` self-copy that
    /// silently returned an empty vector.  Same vector → no-op.  Distinct vectors
    /// → clear dest and append src (`vector_add` snapshots a same-store source).
    pub fn vector_replace(&mut self, db: &DbRef, o_db: &DbRef, known: u16) {
        // An ABSENT source copies NOTHING, and leaves the destination ABSENT — the same
        // rule `Stores::replace_keyed` carries for the keyed kinds (loft#1150), in the same
        // words, because it is the same question one collection kind over.  `vector_add`
        // alone reads an absent source as a zero LENGTH and returns, which leaves the
        // destination holding the empty store the bind allocated for it: `b = a` with `a`
        // absent then answered an empty vector where `a == null` (loft#1319).  Emptiness and
        // absence are different values, and only the whole-value replace may turn one into
        // the other — an `a += b` must leave `a` alone.
        self.deliver_vector_parse_errors(o_db, db, true);
        // Absent is asked of the SLOT too: a field source (`g = o.v`) is a reference AT its
        // slot, never the value-level null, so its absence is the marker the slot holds.
        let slot_absent = o_db.store_nr != u16::MAX
            && o_db.rec != 0
            && o_db.pos != 0
            && keys::store(o_db, &self.allocations).get_u32_raw(o_db.rec, o_db.pos)
                == DbRef::ABSENT_REC;
        if o_db.store_nr == u16::MAX || slot_absent {
            self.clear_vector_release(db);
            self.mark_collection_absent(db);
            return;
        }
        let dest_rec = keys::store(db, &self.allocations).get_u32_raw(db.rec, db.pos);
        let src_rec = keys::store(o_db, &self.allocations).get_u32_raw(o_db.rec, o_db.pos);
        if db.store_nr == o_db.store_nr && dest_rec != 0 && dest_rec == src_rec {
            return;
        }
        // `@FR-H-ClearRelease` — the destination may be a LIVE vector (`@FR-R-Rebind` hands a
        // callee the caller's own record as its buffer), so what its elements own is
        // released before the source is copied in; on a fresh or a zeroed buffer this is
        // the same length reset it always was.
        self.clear_vector_release(db);
        self.vector_add(db, o_db, known);
    }

    /// @PLN157 § V-m — one fused scalar append: the slot claimed (`vector_append`, growing on
    /// the ladder), `write` puts the element there, and the length bump lands on the same
    /// resolved store.  Nothing for a null or absent vector, which the four-op path also left
    /// untouched (`OpNewRecord` answered the null slot and every op after it declined).
    ///
    /// `@FR-R-ElementPath` — an element that fits takes the inline path
    /// ([`vector::append_slot_in_capacity`]); a new or full vector takes `vector_append`.  Each
    /// branch finishes the append itself: joined into one `Option<DbRef>` the two answers met
    /// in memory, written as narrow fields and re-read as one wide load — a store-forward
    /// stall on every push.
    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn append_with(&mut self, db: &DbRef, size: u32, write: impl Fn(&mut Store, &DbRef)) {
        if db.is_null() {
            return;
        }
        if let Some(slot) =
            vector::append_slot_in_capacity(db, size, crate::keys::store(db, &self.allocations))
        {
            let store = self.append_store(&slot);
            write(store, &slot);
            Self::append_done(store, &slot, size);
            return;
        }
        let slot = vector::vector_append(db, size, &mut self.allocations);
        if slot.rec != 0 {
            let store = self.append_store(&slot);
            write(store, &slot);
            Self::append_done(store, &slot, size);
        }
    }

    /// The store an append writes its element to — `store_mut`'s answer, with its
    /// `LOFT_STRICT_STORES` report behind a cold call so this inlines into every append op
    /// (`@FR-R-Cold`): `store_mut` whole, with the report's argument setup inline, fell out of
    /// line in them and cost a push op a call per element.
    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn append_store(&mut self, slot: &DbRef) -> &mut Store {
        let i = slot.store_nr as usize;
        if crate::keys::strict_stores() && !self.allocations[i].live {
            self.append_to_freed_store(slot);
        }
        &mut self.allocations[i]
    }

    /// [`Self::append_store`]'s rare half: the write through a freed store, reported by
    /// `store_mut` exactly as any other write is.
    #[cold]
    #[inline(never)]
    fn append_to_freed_store(&mut self, slot: &DbRef) {
        let _ = self.store_mut(slot);
    }

    /// The length bump of [`Self::append_with`]: `slot.rec` IS the vector record, and the
    /// slot it answered is element `len` (`8 + len * size`), so the length is derived rather
    /// than read a second time (`@FR-R-ElementPath`).
    #[inline]
    fn append_done(store: &mut Store, slot: &DbRef, size: u32) {
        let len = (slot.pos - 8) / size;
        store.set_u32_raw(slot.rec, 4, len + 1);
    }

    // The fused append fast paths are called once per element from GENERATED code, which is
    // another crate: without `#[inline]`, whether they are inlined there — and whether
    // `store_mut` is inlined into them — is rustc's call, and that call moves when this crate
    // grows elsewhere.  Forced since the two operator tables (`@FR-R-FastTable`) doubled their
    // callers: `append_i64` ran as a call of its own, 17 % of a push loop.
    #[allow(clippy::inline_always)]
    #[inline(always)]
    pub fn append_i64(&mut self, db: &DbRef, v: i64) {
        self.append_with(db, 8, |store, slot| {
            store.set_int(slot.rec, slot.pos, v);
        });
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    pub fn append_i32(&mut self, db: &DbRef, v: i32) {
        self.append_with(db, 4, |store, slot| {
            store.set_i32_raw(slot.rec, slot.pos, v);
        });
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    pub fn append_f64(&mut self, db: &DbRef, v: f64) {
        self.append_with(db, 8, |store, slot| {
            store.set_float(slot.rec, slot.pos, v);
        });
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    pub fn append_f32(&mut self, db: &DbRef, v: f32) {
        self.append_with(db, 4, |store, slot| {
            store.set_single(slot.rec, slot.pos, v);
        });
    }

    /// A boolean or a plain enum: one byte, no sentinel (`OpSetBoolean` / `OpSetEnum`'s
    /// `set_byte(…, 0, v)`).
    #[inline]
    pub fn append_byte(&mut self, db: &DbRef, v: i32) {
        self.append_byte_min(db, 0, v);
    }

    /// One element of a `vector<u8>` / `vector<i8>` (a byte biased by `min`), written as
    /// `OpSetByte` writes it — `OpPushByte`, the fused `v += [x]`.
    #[allow(clippy::inline_always)]
    #[inline(always)]
    pub fn append_byte_min(&mut self, db: &DbRef, min: i32, v: i32) {
        self.append_with(db, 1, |store, slot| {
            store.set_byte(slot.rec, slot.pos, min, v);
        });
    }

    /// `@FR-R-ByteCopy` — the bytes `[lo, hi)` of a text appended to a byte vector as ONE
    /// copy: what `for i in lo..hi { v += [t.byte_at(i) as u8] }` builds, reserved once and
    /// written with a single block copy.  The caller has proven `0 <= lo <= hi <= size(t)`
    /// and that the vector's element is one byte stored raw (`min` 0), so the text's bytes
    /// ARE the elements.  A vector with no record takes nothing, as the per-byte push takes
    /// nothing; a range the proof did not cover takes nothing either, since the loop it
    /// replaces is what runs for such a range.
    pub fn append_text_bytes(&mut self, db: &DbRef, t: impl AsRef<str>, lo: i64, hi: i64) {
        if db.is_null() || db.rec == 0 || db.pos == 0 {
            return;
        }
        let bytes = t.as_ref().as_bytes();
        let (Ok(lo), Ok(hi)) = (usize::try_from(lo), usize::try_from(hi)) else {
            return;
        };
        if lo >= hi || hi > bytes.len() {
            return;
        }
        crate::vector::append_bytes(db, &bytes[lo..hi], &mut self.allocations);
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    pub fn append_u32(&mut self, db: &DbRef, v: u32) {
        self.append_with(db, 4, |store, slot| {
            store.set_u32_raw(slot.rec, slot.pos, v);
        });
    }

    /// `@FR-H-Claim` (`@C137`) — a NULL source copied into a destination just created
    /// (`keys::COPY_FRESH_DEST` in `raw_tp`) leaves the destination ABSENT, because a claimed
    /// slot holds no value until one is written.  Absent is what the default walk writes: a
    /// struct's fields their type's defaults (a nullable field its null, which zero bytes are
    /// not for an `integer?` or a `float?`, loft#2414), after a zero fill of the rest; a
    /// struct-enum all-zero, its discriminant 0 the only null encoding a fresh slot has.  The
    /// field arm of `@FR-R-CompleteWrite` writes the same.  An existing destination keeps what it
    /// held (`vec[i] = <runtime-null>` into a non-nullable element, which has no null to write).
    /// Both backends' copy calls this from their null-source branch; the C writer emits the
    /// same default image (`FnWriter::fresh_default_arm`).
    pub fn copy_null_into(&mut self, to: &DbRef, raw_tp: u16) {
        if raw_tp & crate::keys::COPY_FRESH_DEST == 0 || to.store_nr == u16::MAX {
            return;
        }
        let tp = raw_tp & crate::keys::COPY_TP_MASK;
        let size = u32::from(self.size(tp));
        keys::mut_store(to, &mut self.allocations).zero_range(to.rec, to.pos, size);
        if matches!(self.types[tp as usize].parts, Parts::Struct(_)) {
            self.set_default_value(tp, to);
        }
    }

    /// The fill behind `[x; n]` (and the comprehension of a constant, which lowers to it):
    /// `extra` more copies of the TEMPLATE — the vector's last element, at `length - 1` —
    /// written into the `extra` slots that follow it, which `vector_set_size` has already
    /// claimed.  The bytes go as block copies that DOUBLE: the run copied so far is the source
    /// of the next copy, so a plane of 38 250 floats is sixteen `copy_block`s instead of
    /// 38 249, and the claims walk — one per copy, because every copy of a text, a record
    /// owning text or a nested vector needs its own claim — runs only for a template that owns
    /// heap.  `v_rec` is the backing record read AFTER the growth.  One home for both
    /// backends (`OpAppendCopy`, `State::append_copy`), so they cannot disagree on a
    /// heap-corrupting count.
    pub fn fill_from_template(
        &mut self,
        data: &DbRef,
        v_rec: u32,
        length: u32,
        extra: u32,
        size: u32,
        ctp: u16,
    ) {
        let from_pos = 8 + (length - 1) * size;
        if !block_repeat_enabled() {
            // The earlier form: one copy and one claims walk per element.  The first bisect
            // step for a wrong element out of `[x; n]`.
            let from = DbRef {
                store_nr: data.store_nr,
                rec: v_rec,
                pos: from_pos,
            };
            for i in 1..=extra {
                let to = DbRef {
                    store_nr: data.store_nr,
                    rec: v_rec,
                    pos: from_pos + i * size,
                };
                self.copy_block(&from, &to, size);
                self.copy_claims(&from, &to, ctp);
                self.watch_oob_text(&to, ctp, Some(data), "append_copy");
            }
            return;
        }
        {
            let store = keys::mut_store(data, &mut self.allocations);
            // Copied so far, in elements, the template included; the next copy takes as many
            // as exist, capped at what is still missing.
            let mut done: u32 = 1;
            let total = extra + 1;
            while done < total {
                let n = done.min(total - done);
                store.copy_block(
                    v_rec,
                    from_pos as isize,
                    v_rec,
                    (from_pos + done * size) as isize,
                    (n * size) as isize,
                );
                done += n;
            }
        }
        if !self.type_owns_heap(ctp) {
            return;
        }
        let from = DbRef {
            store_nr: data.store_nr,
            rec: v_rec,
            pos: from_pos,
        };
        for i in 1..=extra {
            let to = DbRef {
                store_nr: data.store_nr,
                rec: v_rec,
                pos: from_pos + i * size,
            };
            // The claim source is the TEMPLATE element, not the vector handle.
            self.copy_claims(&from, &to, ctp);
            self.watch_oob_text(&to, ctp, Some(data), "append_copy");
        }
    }

    /// @PLN174 F4a — append elements `lo..hi` of `o_db` to `db` in ONE block: the slice
    /// materialisation for a scalar element kind, where the per-element loop minted a record
    /// per element.  The bounds arrive clamped (the slice prelude's `slice_lo` / `slice_hi`),
    /// and are clamped again here so a stale prelude cannot read past the source.  The
    /// span is copied as one block straight from the source record — no intermediate
    /// buffer: into the destination's spare capacity when it fits, else after the growth,
    /// with a source in the SAME store re-read from its field slot (a growth may relocate
    /// it, and does when it IS the destination: `v += v[a..b]`).  The span lies below the
    /// source's length at entry and the new slots above the destination's, so the two never
    /// overlap.  A FOREIGN source (a mapped file) is read where its bytes are; one in the
    /// destination's own store keeps the snapshot form.  A linked or heap-owning element
    /// kind is refused: its elements are records to deep-copy, which the loop form does.
    ///
    /// # Panics
    /// When `known` is a linked or heap-owning element type — the parser never emits the op
    /// for one, so this is a generator defect, not a program's.
    pub fn vector_slice(&mut self, db: &DbRef, o_db: &DbRef, lo: i64, hi: i64, known: u16) {
        if db.is_null() || db.rec == 0 || o_db.is_null() || o_db.rec == 0 || o_db.pos == 0 {
            return;
        }
        assert!(
            !self.is_linked(known) && !self.type_owns_heap(known),
            "vector_slice: element type {known} owns records; the slice loop is its form"
        );
        let o_length = i64::from(vector::length_vector(o_db, &self.allocations));
        let lo = lo.clamp(0, o_length);
        let hi = hi.clamp(lo, o_length);
        let n = u32::try_from(hi - lo).unwrap_or(0);
        if n == 0 {
            return;
        }
        let size = u32::from(self.size(known));
        let o_rec = keys::store(o_db, &self.allocations).collection_rec(o_db.rec, o_db.pos);
        if o_rec == 0 {
            return;
        }
        let same_store = db.store_nr == o_db.store_nr;
        if !slice_block_enabled() || (same_store && Store::is_foreign_rec(o_rec)) {
            let store = keys::store(o_db, &self.allocations);
            let from = lo as usize * size as usize;
            let span = store.bytes_of(o_rec)[from..from + n as usize * size as usize].to_vec();
            self.append_span(db, &span, n, size);
            return;
        }
        let from = 8 + isize::try_from(u64::try_from(lo).unwrap_or(0) * u64::from(size))
            .unwrap_or(isize::MAX);
        let bytes = isize::try_from(u64::from(n) * u64::from(size)).unwrap_or(isize::MAX);
        let d_rec = keys::store(db, &self.allocations).collection_rec(db.rec, db.pos);
        if self.append_block_fits(db, d_rec, o_db, o_rec, from, n, size) {
            return;
        }
        let append_pos = vector::vector_append(db, size, &mut self.allocations).pos;
        self.vector_set_size(db, n, size);
        let dest_rec = keys::store(db, &self.allocations).get_u32_raw(db.rec, db.pos);
        if same_store {
            let store = keys::mut_store(db, &mut self.allocations);
            let o_rec = store.collection_rec(o_db.rec, o_db.pos);
            store.copy_block(o_rec, from, dest_rec, append_pos as isize, bytes);
        } else {
            self.copy_block_cross_store(
                o_db.store_nr,
                o_rec,
                from,
                db.store_nr,
                dest_rec,
                append_pos as isize,
                bytes,
            );
        }
    }

    /// Append `n` elements of `size` bytes, held as raw bytes in `span`, to the vector `db`.
    fn append_span(&mut self, db: &DbRef, span: &[u8], n: u32, size: u32) {
        let new_db = vector::vector_append(db, size, &mut self.allocations);
        let append_pos = new_db.pos;
        self.vector_set_size(db, n, size);
        let store = keys::mut_store(db, &mut self.allocations);
        let dest_rec = store.get_u32_raw(db.rec, db.pos);
        // `vector_append` answers the byte position of the new slot from the record's
        // start; `buffer` starts at the payload (+8).
        let at = (append_pos - 8) as usize;
        store.buffer(dest_rec)[at..at + span.len()].copy_from_slice(span);
    }

    /// `r = r[lo..hi]` for a SCALAR element kind (`OpKeepRange`): the vector keeps that range
    /// IN PLACE — the kept span moves to the front of its own record and the length is set —
    /// where the self-slice copied the span into a temporary, released `r` and copied it back
    /// (an alias break).  The bounds arrive clamped by the slice prelude and are clamped
    /// again here, as [`Self::vector_slice`] does.  A vector whose store may not be written —
    /// a FOREIGN view, a locked store — takes the copy form instead: the span copied out, the
    /// vector cleared as `OpClearVector` clears it (a view is released), the span appended.
    ///
    /// Answers whether the vector's record was KEPT — `true` on the in-place form, `false`
    /// when the copy form released and re-appended it (`@FR-R-Refresh`'s keep-range clause
    /// re-derives a held header on `false`, and only sets its length on `true`) and for an
    /// absent vector, which nothing holds.
    ///
    /// # Panics
    /// When `known` is an element kind that owns records — the parser never emits
    /// `OpKeepRange` for one.
    pub fn vector_keep_range(&mut self, db: &DbRef, lo: i64, hi: i64, known: u16) -> bool {
        if db.is_null() || db.rec == 0 || db.pos == 0 {
            return false;
        }
        assert!(
            !self.is_linked(known) && !self.type_owns_heap(known),
            "vector_keep_range: element type {known} owns records; the slice loop is its form"
        );
        let length = i64::from(vector::length_vector(db, &self.allocations));
        let lo = lo.clamp(0, length);
        let hi = hi.clamp(lo, length);
        let n = u32::try_from(hi - lo).unwrap_or(0);
        let size = u32::from(self.size(known));
        let (from, to) = (lo as usize * size as usize, hi as usize * size as usize);
        let store = keys::mut_store(db, &mut self.allocations);
        let v_rec = store.collection_rec(db.rec, db.pos);
        if v_rec == 0 {
            return false;
        }
        if store.is_foreign() || store.is_locked() || !crate::keys::keep_range_enabled() {
            let span = store.bytes_of(v_rec)[from..to].to_vec();
            self.clear_vector_release(db);
            if n > 0 {
                self.append_span(db, &span, n, size);
            }
            return false;
        }
        store.buffer(v_rec).copy_within(from..to, 0);
        store.set_u32_raw(v_rec, 4, n);
        crate::walks::keep_range(db, lo, hi - lo, &mut self.allocations);
        true
    }

    /// @PLN174 F4b — `r = src[lo..hi]` bound to a local that owns its backing store (a
    /// `__vdb_N`): when `src` is a FOREIGN store (a mapped file, a library's buffer) the
    /// local's store becomes a VIEW of the span — the same bytes under the same header
    /// contract, no copy, read-only like its source, alive for as long as the local is bound
    /// because the span shares the owner — and otherwise the span is copied exactly as
    /// [`Stores::vector_slice`] copies it.  `@FR-Slice-Value`'s view clause.  The parser emits
    /// this only for a bind whose backing is the local's OWN store, because the view LOCKS
    /// that store; an append, an argument or a field keeps the copy.  A store already
    /// serving a view is released first (a rebind), and one locked for any other reason
    /// takes the copy, whose write then meets the lock's own refusal.
    /// `LOFT_NO_FOREIGN_VIEW=1` copies everywhere — the A/B.
    pub fn vector_slice_view(&mut self, db: &DbRef, o_db: &DbRef, lo: i64, hi: i64, known: u16) {
        let view = crate::env_once!(std::env::var_os("LOFT_NO_FOREIGN_VIEW").is_none());
        if view
            && !db.is_null()
            && db.rec != 0
            && db.pos != 0
            && !o_db.is_null()
            && o_db.rec != 0
            && o_db.pos != 0
            && db.store_nr != o_db.store_nr
        {
            let o_length = i64::from(vector::length_vector(o_db, &self.allocations));
            let lo = lo.clamp(0, o_length);
            let hi = hi.clamp(lo, o_length);
            if hi > lo
                && let Some(span) =
                    keys::store(o_db, &self.allocations).foreign_span(lo as u32, hi as u32)
            {
                let store = keys::mut_store(db, &mut self.allocations);
                if store.is_foreign() {
                    store.release_foreign();
                }
                if !store.is_locked() {
                    store.make_foreign(db.rec, db.pos, span);
                    return;
                }
            }
        }
        self.vector_slice(db, o_db, lo, hi, known);
    }

    /// Adopt a `#native` call's vector answer into a local (`OpAdoptVector`):
    /// when the answer is a FOREIGN store (a library's buffer handed over with
    /// no copy) the local's store becomes a VIEW of the whole —
    /// [`Stores::vector_slice_view`] for the full span — and its `+=` meets the
    /// read-only refusal; otherwise the elements are copied into the local's
    /// store so an owned answer supports in-place `+=`.
    /// `LOFT_NO_FOREIGN_VIEW=1` copies everywhere.
    pub fn vector_adopt(&mut self, db: &DbRef, o_db: &DbRef, known: u16) {
        self.deliver_vector_parse_errors(o_db, db, true);
        let view = crate::env_once!(std::env::var_os("LOFT_NO_FOREIGN_VIEW").is_none());
        if view
            && !db.is_null()
            && db.rec != 0
            && db.pos != 0
            && !o_db.is_null()
            && o_db.rec != 0
            && o_db.pos != 0
            && db.store_nr != o_db.store_nr
        {
            let o_length = vector::length_vector(o_db, &self.allocations);
            if o_length > 0
                && let Some(span) = keys::store(o_db, &self.allocations).foreign_span(0, o_length)
            {
                let store = keys::mut_store(db, &mut self.allocations);
                if store.is_foreign() {
                    store.release_foreign();
                }
                if !store.is_locked() {
                    store.make_foreign(db.rec, db.pos, span);
                    return;
                }
            }
        }
        self.vector_add(db, o_db, known);
    }

    /// @PLN174 F5 — set up the heap-typed arguments of ONE cdylib bridge call.  A cdylib
    /// reads every vector or record argument through the ONE store handle it is given —
    /// raw pointer arithmetic on that store's buffer (`loft_ffi::LoftStore::vector_len`,
    /// `ptr + rec * 8`) — so two things follow.  The store is the first argument's, as it
    /// always was (a record argument is read and written through it, so a record always
    /// pins); and a FOREIGN vector, whose bytes that arithmetic cannot see (the read went
    /// sixteen gigabytes past the store), is COPIED into a record of THAT store for the
    /// call, in one block.  A foreign vector never pins: the next argument does, or a store
    /// is minted for the call — announced as the return store when the answer is a vector or
    /// record, freed after the call when it is not.  Every OTHER argument that lies in another
    /// store than the pinned one is read through it just the same, so it is deep-copied into
    /// that store for the call by its type (`@FR-Slice-Value`'s bridge clause), and written
    /// back when its parameter is not `const` — two vectors from two stores otherwise read the
    /// first twice.  `args` are the heap-typed arguments in
    /// declaration order with whether each is a vector, `types` each one's copy type and whether
    /// its parameter is not `const` (`BridgeArg::typed`); `handed` is what the bridge is
    /// given for each, and [`bridge_args_done`](Self::bridge_args_done) ends the call.  A
    /// `#rust` builtin and a `par` worker need none of this: they read through [`Store`]'s
    /// accessors, which serve the foreign record.
    #[must_use]
    pub fn bridge_args(
        &mut self,
        args: &[(DbRef, bool)],
        types: &[(u16, bool)],
        returns_ref: bool,
    ) -> BridgeArgs {
        let args = &BridgeArg::typed(args, types)[..];
        let foreign = |stores: &Self, db: &DbRef, is_vec: bool| {
            is_vec
                && !db.is_null()
                && (db.store_nr as usize) < stores.allocations.len()
                && stores.allocations[db.store_nr as usize].is_foreign()
        };
        let pin = args
            .iter()
            .find(|a| !foreign(self, &a.db, a.is_vec))
            .map(|a| a.db.store_nr);
        let any_foreign = args.iter().any(|a| foreign(self, &a.db, a.is_vec));
        // An argument the call reads through a store that is not its own: copied in below.
        let elsewhere = |stores: &Self, a: &BridgeArg, nr: u16| {
            a.tp != u16::MAX
                && !a.db.is_null()
                && a.db.rec != 0
                && a.db.store_nr != nr
                && !foreign(stores, &a.db, a.is_vec)
        };
        let copy_any = pin.is_some_and(|nr| args.iter().any(|a| elsewhere(self, a, nr)));
        let (mut store_nr, minted) = match pin {
            Some(nr) => (nr, false),
            None if returns_ref || any_foreign => (self.null().store_nr, true),
            None => (0, false),
        };
        // A pinned store the call may not write — a `par` worker's borrow of its parent's
        // (@PLN108), a locked one — cannot take a heap answer: the native's claim there was
        // refused, and the callback answered record 0, a null answer nobody reported.  The
        // call is handed a writable copy of the whole store instead, so every argument keeps
        // its record numbers; `own_bridge_answer` copies the answer out of it and
        // `bridge_args_done` frees it.
        let cloned = (returns_ref || copy_any)
            && pin.is_some()
            && self.allocations[store_nr as usize].is_locked()
            && !self.allocations[store_nr as usize].is_file_backed();
        if cloned {
            let from = store_nr;
            store_nr = self.clone_store_for_call(from);
        }
        let pinned_from = pin.unwrap_or(u16::MAX);
        let mut handed = Vec::with_capacity(args.len());
        let mut copies = Vec::new();
        let mut moved = Vec::new();
        for arg in args {
            let (db, is_vec) = (&arg.db, &arg.is_vec);
            let span = if foreign(self, db, *is_vec) {
                keys::store(db, &self.allocations).foreign_span(0, u32::MAX)
            } else {
                None
            };
            let Some(span) = span else {
                let mut db = *db;
                if cloned && db.store_nr == pinned_from {
                    db.store_nr = store_nr;
                } else if pin.is_some() && elsewhere(self, arg, pinned_from) {
                    let copy = self.bridge_copy_in(arg, store_nr);
                    moved.push((*arg, copy));
                    db = copy;
                }
                handed.push(db);
                continue;
            };
            // SAFETY: the span's owner keeps `len * elem_size` bytes live at `base`, and
            // the source store is locked for as long as it serves them.
            let bytes = unsafe {
                std::slice::from_raw_parts(span.base, span.len as usize * span.elem_size as usize)
            };
            let base = DbRef {
                store_nr,
                rec: 0,
                pos: 0,
            };
            // The one-word root with its slot at `+4`: the shape a bridge's own vector
            // answer takes (`extensions::bridge_push_ref`), so the deref is the same.
            let root = self.claim(&base, 1);
            let rec = vector::alloc_vector_from_bytes(
                self.store_mut(&base),
                span.elem_size,
                span.len,
                bytes,
            );
            self.store_mut(&base).set_u32_raw(root.rec, 4, rec);
            let copy = DbRef {
                store_nr,
                rec: root.rec,
                pos: 4,
            };
            handed.push(copy);
            copies.push((*db, copy));
        }
        BridgeArgs {
            store_nr,
            minted,
            handed,
            copies,
            moved,
            cloned,
        }
    }

    /// A deep copy of `arg` in store `nr`, for a library call that reads it through that store
    /// ([`Self::bridge_args`]): a vector in the one-word root a bridge's vector answer has
    /// (`extensions::bridge_push_ref`), a record as `own_bridge_answer` copies one.
    fn bridge_copy_in(&mut self, arg: &BridgeArg, nr: u16) -> DbRef {
        let base = DbRef {
            store_nr: nr,
            rec: 0,
            pos: 0,
        };
        if arg.is_vec {
            let root = self.claim(&base, 1);
            self.store_mut(&base).set_u32_raw(root.rec, 4, 0);
            let to = DbRef {
                store_nr: nr,
                rec: root.rec,
                pos: 4,
            };
            self.vector_add(&to, &arg.db, arg.tp);
            to
        } else {
            let size = self.enum_parent_size(arg.tp);
            let r = self.claim(&base, 1 + u32::from(size).div_ceil(8));
            self.store_mut(&r).zero_fill(r.rec);
            let to = DbRef {
                store_nr: nr,
                rec: r.rec,
                pos: 8,
            };
            self.copy_block_cross_store(
                arg.db.store_nr,
                arg.db.rec,
                arg.db.pos as isize,
                nr,
                to.rec,
                8,
                size as isize,
            );
            self.copy_claims(&arg.db, &to, arg.tp);
            to
        }
    }

    /// The end of a moved argument's copy: written back over the original when the parameter is
    /// not `const` (what the call did to it, as it would have done in place), then released.
    fn bridge_move_back(&mut self, arg: &BridgeArg, copy: &DbRef, release: bool) {
        if arg.writable && !self.store(&arg.db).is_locked() {
            if arg.is_vec {
                self.vector_replace(&arg.db, copy, arg.tp);
            } else {
                let size = self.enum_parent_size(arg.tp);
                self.remove_claims(&arg.db, arg.tp);
                self.copy_block_cross_store(
                    copy.store_nr,
                    copy.rec,
                    copy.pos as isize,
                    arg.db.store_nr,
                    arg.db.rec,
                    arg.db.pos as isize,
                    size as isize,
                );
                self.copy_claims(copy, &arg.db, arg.tp);
            }
        }
        if !release {
            return;
        }
        if arg.is_vec {
            self.clear_vector_release(copy);
            let store = self.store_mut(copy);
            let rec = store.collection_rec(copy.rec, copy.pos);
            if rec != 0 {
                store.delete(rec);
            }
            store.delete(copy.rec);
        } else {
            self.remove_claims(copy, arg.tp);
            self.store_mut(copy).delete(copy.rec);
        }
    }

    /// A writable deep copy of store `from` in a store of its own (`Store::snapshot_copy`),
    /// for ONE bridge call pinned to a read-only store; its number.
    fn clone_store_for_call(&mut self, from: u16) -> u16 {
        let fresh = self.null().store_nr;
        let mut copy = self.allocations[from as usize].snapshot_copy();
        copy.store_nr = self.allocations[fresh as usize].store_nr;
        copy.alloc_serial = self.allocations[fresh as usize].alloc_serial;
        copy.user_locked = false;
        copy.lock_origin = std::borrow::Cow::Borrowed("");
        self.allocations[fresh as usize] = copy;
        fresh
    }

    /// `@FR-F-Ret` — a call's answer is FRESH.  A bridge call PINNED to an argument's
    /// store (`bridge_args`) builds its heap answer in that store, because the cdylib reads its
    /// arguments and writes its answer through the ONE store handle it is given.  Left there,
    /// the answer is a second owner of the argument's store: the caller's temporary frees the
    /// store, argument and all, and an answer that reuses the argument's own records (the
    /// argument itself, a field of it, its text) aliases them.
    ///
    /// So the answer is copied out into a store of its own — deep, with `tp`: a vector's
    /// ELEMENT type (`vector_add`, as `OpAppendVector` copies) or a record's own type
    /// (`copy_claims`) — and then only the records the call CLAIMED (`claimed`, logged at the
    /// ffi claim callbacks) are deleted from the argument's store.  A record the answer shares
    /// with an argument predates the call, so it is copied and never deleted.  `answer` is
    /// loft's handle: a vector's one-word header (claimed after the call, deleted here too) or
    /// the record itself.  Anything else — a minted store, an answer elsewhere, no type —
    /// passes through unchanged.  Call it before [`bridge_args_done`](Self::bridge_args_done),
    /// which deletes the foreign-vector copies an identity answer may name.
    #[must_use]
    pub fn own_bridge_answer(
        &mut self,
        args: &BridgeArgs,
        answer: DbRef,
        is_vec: bool,
        tp: u16,
        claimed: &[u32],
    ) -> DbRef {
        if args.minted
            || tp == u16::MAX
            || answer.is_null()
            || answer.rec == 0
            || answer.store_nr != args.store_nr
            || self.store(&answer).is_locked()
        {
            return answer;
        }
        let fresh = DbRef {
            store_nr: self.null().store_nr,
            rec: 0,
            pos: 0,
        };
        let owned = if is_vec {
            // The shape `bridge_push_ref` gives a vector answer: a one-word root, its slot at +4.
            let root = self.claim(&fresh, 1);
            self.store_mut(&fresh).set_u32_raw(root.rec, 4, 0);
            let to = DbRef {
                store_nr: fresh.store_nr,
                rec: root.rec,
                pos: 4,
            };
            self.vector_add(&to, &answer, tp);
            to
        } else {
            let size = self.enum_parent_size(tp);
            let r = self.claim(&fresh, 1 + u32::from(size).div_ceil(8));
            self.store_mut(&r).zero_fill(r.rec);
            self.store_mut(&r).set_u32_raw(r.rec, 4, u32::from(tp));
            self.allocations[fresh.store_nr as usize].set_known_type(tp);
            let to = DbRef {
                store_nr: fresh.store_nr,
                rec: r.rec,
                pos: 8,
            };
            self.copy_block_cross_store(
                answer.store_nr,
                answer.rec,
                answer.pos as isize,
                to.store_nr,
                to.rec,
                8,
                size as isize,
            );
            self.copy_claims(&answer, &to, tp);
            to
        };
        let store = self.store_mut(&answer);
        for &rec in claimed {
            if rec != 0 {
                store.delete(rec);
            }
        }
        if is_vec {
            store.delete(answer.rec);
        }
        owned
    }

    /// The call is over.  A bridge that WROTE through a foreign vector's copy — grew it,
    /// or changed an element — wrote to bytes the program does not own, and the copy has
    /// nowhere to carry that: it is the same refusal a direct write meets, raised after
    /// the call instead of silently dropped.  Then the copies go: a store minted for an
    /// answer it does not hold — a scalar, or a null (`returns_ref` false; STORE_MODEL.md
    /// D19i) — is freed whole; otherwise each copy's records are deleted from the
    /// store they were claimed in — unless a foreign ANSWER locked that store, which the
    /// answer's own free releases, copies and all.
    pub fn bridge_args_done(&mut self, args: &BridgeArgs, returns_ref: bool) {
        let mut changed = false;
        for (orig, copy) in &args.copies {
            let o_len = vector::length_vector(orig, &self.allocations);
            let c_len = vector::length_vector(copy, &self.allocations);
            let o = keys::store(orig, &self.allocations);
            let c = keys::store(copy, &self.allocations);
            let c_rec = c.collection_rec(copy.rec, copy.pos);
            let n = o
                .foreign_span(0, u32::MAX)
                .map_or(0, |sp| sp.len as usize * sp.elem_size as usize);
            changed |= o_len != c_len
                || o.bytes_of(crate::store::FOREIGN_REC)[..n] != c.bytes_of(c_rec)[..n];
        }
        let base = DbRef {
            store_nr: args.store_nr,
            rec: 0,
            pos: 0,
        };
        // A moved argument's copy goes back first: the store it lives in may be freed below.
        let whole = (args.minted && !returns_ref) || args.cloned;
        let release = !whole && !self.store(&base).is_locked();
        for (arg, copy) in &args.moved {
            self.bridge_move_back(arg, copy, release);
        }
        if whole {
            self.free(&base);
        } else if !args.copies.is_empty() && !self.store(&base).is_locked() {
            let store = self.store_mut(&base);
            for (_, copy) in &args.copies {
                let rec = store.collection_rec(copy.rec, copy.pos);
                if rec != 0 {
                    store.delete(rec);
                }
                store.delete(copy.rec);
            }
        }
        if changed {
            crate::runtime_error::RuntimeError::locked_store_write(
                crate::store::FOREIGN_REC,
                8,
                Store::FOREIGN_ORIGIN,
            )
            .report_and_exit_on(&self.frames);
        }
    }

    /// [`Self::vector_add`] when the elements own no heap and the destination already has room
    /// for them in a record of its own: the length read once, one block copy, one length
    /// write.  The general path reaches the same bytes through `vector_append` and
    /// `vector_set_size`, which derive the capacity twice and `resize` on every call.  `false`
    /// leaves everything untouched for the general path: a destination with no record yet, a
    /// self-append (`v += v`), one that must grow, an element type that owns heap, or a store
    /// `LOFT_WATCH_STORE` names.  `LOFT_NO_VADD_FITS=1` sends every append the general way.
    #[inline]
    fn vector_add_fits(&mut self, db: &DbRef, o_db: &DbRef, known: u16, o_length: u32) -> bool {
        let size = u32::from(self.size(known));
        if size == 0
            || db.is_null()
            || db.rec == 0
            || !vadd_fits_enabled()
            || self.type_owns_heap(known)
            || crate::keys::watch_store() == Some(db.store_nr)
        {
            return false;
        }
        let o_rec = keys::store(o_db, &self.allocations).get_u32_raw(o_db.rec, o_db.pos);
        let d_rec = keys::store(db, &self.allocations).collection_rec(db.rec, db.pos);
        if db.store_nr == o_db.store_nr && d_rec == o_rec {
            return false;
        }
        self.append_block_fits(db, d_rec, o_db, o_rec, 8, o_length, size)
    }

    /// Append `n` elements of `size` bytes, read from byte `from` of the source record
    /// `o_rec` (in `o_db`'s store), to the vector `db` — whose record is `d_rec` — when that
    /// record has the room: one block copy and the length written, no claim.  Answers false
    /// — nothing written — when the destination has no record, no room, or is the watched
    /// store.  The source span must lie below the destination's length when the two are one
    /// record, which both callers guarantee (a whole-vector append refuses that case first).
    // Measured: as a hint `vector_add`'s fits path ran +26 % slower than the inline test it
    // replaced (the out-of-line call per append); forced inline, +8 %.
    #[expect(
        clippy::inline_always,
        clippy::too_many_arguments,
        reason = "measured on vector_add's fits path; the two callers' block coordinates"
    )]
    #[inline(always)]
    fn append_block_fits(
        &mut self,
        db: &DbRef,
        d_rec: u32,
        o_db: &DbRef,
        o_rec: u32,
        from: isize,
        n: u32,
        size: u32,
    ) -> bool {
        if size == 0 || !vadd_fits_enabled() || crate::keys::watch_store() == Some(db.store_nr) {
            return false;
        }
        let store = keys::store(db, &self.allocations);
        if d_rec == 0 || Store::is_foreign_rec(d_rec) {
            return false;
        }
        let length = store.get_u32_raw(d_rec, 4);
        let Some(needed) = length.checked_add(n) else {
            return false;
        };
        if needed > vector::append_capacity(store, db, d_rec, size) {
            return false;
        }
        let to = 8 + isize::try_from(u64::from(length) * u64::from(size)).unwrap_or(isize::MAX);
        let bytes = isize::try_from(u64::from(n) * u64::from(size)).unwrap_or(isize::MAX);
        if db.store_nr == o_db.store_nr {
            keys::mut_store(db, &mut self.allocations).copy_block(o_rec, from, d_rec, to, bytes);
        } else {
            self.copy_block_cross_store(o_db.store_nr, o_rec, from, db.store_nr, d_rec, to, bytes);
        }
        keys::mut_store(db, &mut self.allocations).set_u32_raw(d_rec, 4, needed);
        true
    }

    /// Append every element of the vector at `o_db` to the vector at `db`, deep-copying
    /// the heap each element owns.
    ///
    /// # Panics
    ///
    /// When the source's byte length does not fit a store claim.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub fn vector_add(&mut self, db: &DbRef, o_db: &DbRef, known: u16) {
        // `@FR-H-WriteNull` — an append onto a vector that names nothing lands nowhere
        // (`ds[9].xs += ys`, or a guarded append whose store is locked, loft#2549).
        if db.is_null() {
            return;
        }
        // `LOFT_TRACE_VADD=1` prints one line per vector concat/append-copy
        // with the resolved stride — the instrument that settled the nested
        // `a += b` stride bug (rows strode by the 4-byte field-slot size
        // instead of the read path's clamped content size).
        if vadd_trace_enabled() {
            crate::loft_eprintln!(
                "[vadd] db={db:?} o_db={o_db:?} known={} size={} linked={} parts={:?}",
                known,
                self.size(known),
                self.is_linked(known),
                self.types.get(known as usize).map(|t| t.parts.clone())
            );
        }
        self.deliver_vector_parse_errors(o_db, db, false);
        let o_length = vector::length_vector(o_db, &self.allocations);
        if o_length == 0 {
            // The other vector has no data
            return;
        }
        // Make the copy visible: a non-empty source means `vector_add`
        // deep-copies `o_length` elements into the destination store.
        // `LOFT_COPY_DUMP` reports it with the runtime element count (`Stores`
        // carries no `State`, so source location is reported at compile time).
        if keys::copy_dump_enabled() {
            crate::loft_eprintln!("[copy] vector-append elements={o_length}  tp={known}");
        }
        // When `known` is `linked` (multiple containers share this content
        // type), `vector<known>` was promoted to `Array(known)` in
        // `Stores::finish_type`: storage is a u32 rec-id per element pointing
        // to a separate record of type `known`, not an inline `size(known)`
        // payload.  Route `Array`→`Array` appends through `vector_add_array`,
        // mirroring `out += [elem]` (claim fresh element record in dest store,
        // byte-copy from source's element record, deep-copy nested heap, append
        // u32 rec-id to dest's array).
        if self.is_linked(known) {
            self.vector_add_array(db, o_db, known, o_length);
            return;
        }
        if self.vector_add_fits(db, o_db, known, o_length) {
            return;
        }
        // The source record, read BEFORE the growth.  A source in another store cannot move
        // under the growth and keeps this number; a source in the SAME store is re-read from
        // its field slot after the growth below, because a self-append (`v += v`) grows the
        // very record the source elements live in and may relocate it — the slot is the one
        // authority on where the record is now, and this number is then a freed block.
        let mut o_rec = keys::store(o_db, &self.allocations).get_u32_raw(o_db.rec, o_db.pos);
        // Element stride — the element type's own size, for every row shape.
        // A VECTOR-typed row (`vector<vector<T>>`) is the inner vector's 4-byte
        // handle, which is exactly `size(known)` now that the element type
        // registers as a real `vector<inner>` (`Data::vector_element_type`)
        // rather than the level-collapsed inner scalar.  The former
        // `size(content(known)).max(4)` reproduced the READ path's own
        // mis-derivation; both now read this one fact.
        let size = u32::from(self.size(known));
        // A self-append — source and destination are ONE backing record (`v += v`, the
        // doubling fill's step).  The growth carries the original elements along, so after
        // it they sit at the front of the current record and the new slots follow them
        // without overlap: the same-store block copy below serves this shape once the source
        // rec is re-read.  `LOFT_NO_SELF_APPEND_BLOCK=1` restores the earlier form, a byte
        // snapshot taken before the growth and written back byte by byte — the first bisect
        // step for a wrong element out of a self-append.
        let same_vec = db.store_nr == o_db.store_nr && o_rec != 0 && {
            let dest_rec = keys::store(db, &self.allocations).get_u32_raw(db.rec, db.pos);
            dest_rec == o_rec
        };
        let snapshot_form = same_vec && !self_append_block_enabled();
        let snapshot: Vec<u8> = if snapshot_form {
            let store = keys::store(o_db, &self.allocations);
            let byte_len = o_length as usize * size as usize;
            (0..byte_len)
                .map(|i| store.read::<u8>(o_rec, 8 + i as u32))
                .collect()
        } else {
            Vec::new()
        };
        // A copy into an EMPTY destination claims the source's length, as a deep copy does —
        // not `vector_append`'s eleven-element first claim, which would make every short
        // vector written into a fresh field (a record literal's `xs: v`, a rebuild's
        // `Rec { xs: r.xs }`) a flat block however few elements it holds.  A later push
        // grows it ~2x from there.
        if !same_vec && db.rec != 0 && exact_copy_claim_enabled() {
            let store = keys::mut_store(db, &mut self.allocations);
            if store.get_u32_raw(db.rec, db.pos) == 0 {
                let words = u32::try_from((u64::from(o_length) * u64::from(size) + 15) / 8)
                    .unwrap_or_else(|_| panic!("vector_add: {o_length} elements of {size} bytes"));
                let rec = store.claim(words);
                store.set_u32_raw(db.rec, db.pos, rec);
                store.set_u32_raw(rec, 4, 0);
                crate::walks::allocated(db, rec, &mut self.allocations);
            }
        }
        let new_db = vector::vector_append(db, size, &mut self.allocations);
        let append_pos = new_db.pos;
        // Claim more than 1 record if needed for the actual copy.
        self.vector_set_size(db, o_length, size);
        // `vector_set_size` may have relocated the destination record.
        // `new_db.rec` captured from `vector_append` is stale after relocation;
        // re-read the current rec from the field slot (which `vector_set_size`
        // keeps up to date) before we use it for the byte copy.  Element
        // offset (`append_pos`) is layout-stable across relocation.
        let dest_rec = keys::store(db, &self.allocations).get_u32_raw(db.rec, db.pos);
        let new_db = DbRef {
            store_nr: db.store_nr,
            rec: dest_rec,
            pos: append_pos,
        };
        if db.store_nr == o_db.store_nr {
            // The source may have moved with the growth (it did whenever it IS the
            // destination); the field slot names where it is now, for this copy and for
            // the claims walk below alike.
            o_rec = keys::store(o_db, &self.allocations).get_u32_raw(o_db.rec, o_db.pos);
        }
        if snapshot_form {
            // The earlier form: write the pre-growth snapshot back, a byte at a time.
            let store = keys::mut_store(db, &mut self.allocations);
            for (i, &byte) in snapshot.iter().enumerate() {
                store.write::<u8>(new_db.rec, new_db.pos + i as u32, byte);
            }
        } else if db.store_nr == o_db.store_nr {
            // One block copy — for a self-append the source range is the record's own
            // front, [8, 8 + len), and the destination its new tail; they do not overlap.
            keys::mut_store(db, &mut self.allocations).copy_block(
                o_rec,
                8,
                new_db.rec,
                new_db.pos as isize,
                o_length as isize * size as isize,
            );
        } else {
            // Two different data structures in distinct stores — copy via the
            // sound disjoint-borrow helper instead of an aliasing reborrow.
            self.copy_block_cross_store(
                o_db.store_nr,
                o_rec,
                8,
                db.store_nr,
                new_db.rec,
                new_db.pos as isize,
                o_length as isize * size as isize,
            );
        }
        // After the raw byte copy, slot indices for text and sub-structure fields in each
        // appended element still point into the source store.  Deep-copy those claims so
        // that the destination owns independent copies and is not affected when the source
        // vector is freed.
        // An element that owns no heap has no claims to copy: its bytes are the whole value.
        // The walk stays armed for a store `LOFT_WATCH_STORE` names, which reports per element.
        if !self.type_owns_heap(known) && crate::keys::watch_store() != Some(db.store_nr) {
            return;
        }
        for i in 0..o_length {
            self.copy_claims(
                &DbRef {
                    store_nr: o_db.store_nr,
                    rec: o_rec,
                    pos: 8 + size * i,
                },
                &DbRef {
                    store_nr: db.store_nr,
                    rec: new_db.rec,
                    pos: new_db.pos + size * i,
                },
                known,
            );
            // LOFT_WATCH_STORE — flag the element if this append left a garbage text-ptr.
            self.watch_oob_text(
                &DbRef {
                    store_nr: db.store_nr,
                    rec: new_db.rec,
                    pos: new_db.pos + size * i,
                },
                known,
                Some(&DbRef {
                    store_nr: o_db.store_nr,
                    rec: o_rec,
                    pos: 8 + size * i,
                }),
                "vector_add",
            );
        }
    }

    /// `Array(content)` → `Array(content)` append.  When the content
    /// type is "linked" the vector storage is a u32-per-element rec-id
    /// table pointing to separately-claimed element records (see
    /// `Stores::finish_type` for the Vector→Array promotion).  Mirror what
    /// the IR emits for `out += [elem]`: claim a fresh element record in
    /// the destination's store, byte-copy the source record's payload,
    /// deep-copy nested heap, then push the new rec-id into the dest's
    /// array via `vector_append` (size=4) + `vector_finish`.
    fn vector_add_array(&mut self, db: &DbRef, o_db: &DbRef, known: u16, o_length: u32) {
        let elem_size = u32::from(self.size(known));
        // Source array record (u32 rec-id per slot, header at offset 0/4).
        let o_rec = keys::store(o_db, &self.allocations).get_u32_raw(o_db.rec, o_db.pos);
        if o_rec == 0 {
            return;
        }
        for i in 0..o_length {
            let src_rec = keys::store(o_db, &self.allocations).get_u32_raw(o_rec, 8 + 4 * i);
            self.append_linked_copy(db, o_db.store_nr, src_rec, known, elem_size);
        }
    }

    /// `[x; n]` of a linked element type: `extra` more elements, each a record of its own copied
    /// from the last of the `length` there are.  A slot holds a record number, so filling the
    /// slots as `fill_from_template` does would name one record `n` times.
    /// Twin of the linked arm of the C's `loft_vec_append_copy`.
    pub fn repeat_linked(&mut self, db: &DbRef, known: u16, length: u32, extra: u32) {
        if length == 0 {
            return;
        }
        let elem_size = u32::from(self.size(known));
        let store = keys::store(db, &self.allocations);
        let template = store.get_u32_raw(store.get_u32_raw(db.rec, db.pos), 8 + 4 * (length - 1));
        for _ in 0..extra {
            self.append_linked_copy(db, db.store_nr, template, known, elem_size);
        }
    }

    /// One element more in the linked vector `db`: a fresh record holding a deep copy of record
    /// `src_rec` of store `src_store`, or a null slot where that is 0.
    fn append_linked_copy(
        &mut self,
        db: &DbRef,
        src_store: u16,
        src_rec: u32,
        known: u16,
        elem_size: u32,
    ) {
        // Words to claim per element record: matches `record_new`'s Array
        // arm — 1 header word + ceil(content_size / 8) data words.
        let elem_words = 1 + elem_size.div_ceil(8);
        // Append a slot to the destination array (4-byte rec-id stride);
        // `vector_append` allocates / resizes the dest vec_rec as needed.
        let slot = vector::vector_append(db, 4, &mut self.allocations);
        if src_rec == 0 {
            // Preserve null elements as null slots in the destination.
            self.store_mut(db).set_u32_raw(slot.rec, slot.pos, 0);
        } else {
            // Claim a fresh element record in the destination's store and
            // copy the source record's data + nested heap into it.
            let new_rec = self.allocations[db.store_nr as usize].claim(elem_words);
            if db.store_nr == src_store {
                self.store_mut(db)
                    .copy_block(src_rec, 8, new_rec, 8, elem_size as isize);
            } else {
                // Sound disjoint-borrow cross-store copy.
                self.copy_block_cross_store(
                    src_store,
                    src_rec,
                    8,
                    db.store_nr,
                    new_rec,
                    8,
                    elem_size as isize,
                );
            }
            self.copy_claims(
                &DbRef {
                    store_nr: src_store,
                    rec: src_rec,
                    pos: 8,
                },
                &DbRef {
                    store_nr: db.store_nr,
                    rec: new_rec,
                    pos: 8,
                },
                known,
            );
            self.store_mut(db).set_u32_raw(slot.rec, slot.pos, new_rec);
            // LOFT_WATCH_STORE — flag this element if the append left a garbage text-ptr.
            self.watch_oob_text(
                &DbRef {
                    store_nr: db.store_nr,
                    rec: new_rec,
                    pos: 8,
                },
                known,
                Some(&DbRef {
                    store_nr: src_store,
                    rec: src_rec,
                    pos: 8,
                }),
                "vector_add_array",
            );
        }
        vector::vector_finish(db, &mut self.allocations);
    }

    /// Make room for `adding` more elements of `size` bytes in the vector at `db`.
    ///
    /// # Panics
    /// When the new length or its byte size does not fit the store's 32-bit words: a vector
    /// too large for a store stops the program.
    pub fn vector_set_size(&mut self, db: &DbRef, adding: u32, size: u32) {
        let store = keys::mut_store(db, &mut self.allocations);
        let mut vec_rec = store.get_u32_raw(db.rec, db.pos);
        let length = store.get_u32_raw(vec_rec, 4);
        if adding > 1 {
            // A count that comes from the program's input: the sum and the product are
            // checked, where a wrapped one would resize to less than the length says.
            let total = length.checked_add(adding).unwrap_or_else(|| {
                panic!("Vector capacity overflow: count={length}+{adding} size={size}")
            });
            let new_vec = store.resize(vec_rec, vector::checked_vec_cap(total, size));
            if new_vec != vec_rec {
                store.set_u32_raw(db.rec, db.pos, new_vec);
                crate::walks::rekey(db.store_nr, vec_rec, new_vec, &mut self.allocations);
                // track the relocation so the length write below lands
                // in the current record instead of the freed one.
                vec_rec = new_vec;
            }
        }
        keys::mut_store(db, &mut self.allocations).set_u32_raw(vec_rec, 4, length + adding);
    }

    /// `T.parse`: read the value at `rd` into the `tp` at `to`, writing it as it is read.
    ///
    /// A collection is filled from an array element by element and a record from an object
    /// member by member, with nothing built between the text and the store.  A value that
    /// is one piece — a number, a text, a bare word — and any value under an enum is read
    /// as a [`crate::json::Parsed`] and written by [`Self::walk_parsed_into`], which is
    /// where each target type says what it accepts; so is a value whose shape its type
    /// does not have, which that walk refuses.
    ///
    /// `value_at` is where the value is expected in the text, `at` the offset an error in
    /// it reports (its field's key, [`Self::walk_parsed_into`]).  Every value that does
    /// not fit lands in `failed`, in document order, and leaves its slot as the defaults
    /// wrote it; the values around it are read and written as if it fit (@C148:
    /// `#errors` names every mismatch, in both parse forms).  A document that
    /// is not well-formed is refused whole (`Err`), wherever the fault is.
    #[allow(clippy::too_many_arguments)] // the walk's dispatch, as `walk_parsed_into`
    pub(super) fn read_into(
        &mut self,
        rd: &mut crate::json::JParser,
        failed: &mut Vec<WalkErr>,
        value_at: usize,
        tp: u16,
        rec_tp: u16,
        field: u16,
        to: &DbRef,
        at: usize,
    ) -> Result<(), crate::json::Fault> {
        use crate::json::Opening;
        let (content, record) = match &self.types[tp as usize].parts {
            Parts::Sorted(c, _)
            | Parts::Vector(c)
            | Parts::Array(c)
            | Parts::Ordered(c, _)
            | Parts::Hash(c, _)
            | Parts::Radix(c, _)
            | Parts::Trie(c, _)
            | Parts::Index(c, _) => (Some(*c), false),
            Parts::Struct(_) | Parts::EnumValue(..) => (None, true),
            _ => (None, false),
        };
        let walked = match (content, record, rd.opening()) {
            (Some(c), _, Opening::Array) => {
                return self.read_array(rd, failed, tp, c, rec_tp, field, to, at);
            }
            (_, true, Opening::Object) => {
                return self.read_struct(rd, failed, tp, rec_tp, field, to);
            }
            (_, true, Opening::Word) => match rd.word() {
                // The tag is informational for a record: its type is the schema's.
                (_, _, true) => return self.read_struct(rd, failed, tp, rec_tp, field, to),
                (word, _, _) => self.walk_parsed_into(&word, tp, rec_tp, field, to, failed, at),
            },
            _ => {
                let value = rd.parse_value(value_at)?;
                self.walk_parsed_into(&value, tp, rec_tp, field, to, failed, at)
            }
        };
        if let Err(e) = walked {
            failed.push(e);
        }
        Ok(())
    }

    /// [`Self::read_into`] for a collection: the `[` is at `rd`.  The steps are the array
    /// arm's of [`Self::walk_parsed_into`], taken as each element is read.
    #[allow(clippy::too_many_arguments)] // the walk's dispatch, as `walk_parsed_into`
    fn read_array(
        &mut self,
        rd: &mut crate::json::JParser,
        failed: &mut Vec<WalkErr>,
        tp: u16,
        content: u16,
        rec_tp: u16,
        field: u16,
        to: &DbRef,
        at: usize,
    ) -> Result<(), crate::json::Fault> {
        let (start, mut next) = rd.open_array();
        // Written empty before any element is appended — see the array arm of
        // `walk_parsed_into` for why, and for which slot.
        let slot = self.field_ref(to, rec_tp, field);
        self.set_default_value(tp, &slot);
        let list = self.read_slot;
        let staged = self.stages(content);
        let mut idx = 0usize;
        while let Some(value_at) = next {
            let res = self.new_entry(staged, to, rec_tp, field);
            let owed = self.owed_mark();
            self.read_slot = list.element();
            let seen = failed.len();
            // `@FR-F-Read-Ref` — an element's position is its segment of the path.
            if let Some(r) = self.read_refs.as_mut() {
                r.path.push(idx.to_string())
            }
            self.read_into(rd, failed, value_at, content, content, u16::MAX, &res, at)?;
            self.read_refs.as_mut().map(|r| r.path.pop());
            // An element that did not fit keeps its slot, so the elements after it keep
            // their positions: a leaf holds what a field of its type would
            // ([`Self::write_absent_element`]), and a record keeps the fields that fit
            // beside the defaults of those that did not (its own `read_struct` wrote them).
            // The element ITSELF failed to fit when an error arrives with an empty path
            // (not yet prefixed with `[index]`); an error deeper down left the element written.
            let misfit = failed[seen..].iter().any(|e| e.path.is_empty());
            for e in &mut failed[seen..] {
                e.path.insert(0, format!("[{idx}]"));
            }
            if misfit {
                self.read_slot = list.element();
                self.write_absent_element(content, &res);
                self.owed_back(owed);
                self.owe_whole(content, &res);
            }
            self.finish_entry(staged, to, &res, rec_tp, field);
            next = rd.next_item(start)?;
            idx += 1;
        }
        self.read_slot = list;
        Ok(())
    }

    /// [`Self::read_into`] for a record: the `{` is at `rd`.  The steps are
    /// [`Self::walk_parsed_struct`]'s, taken as each member is read: a member is matched to
    /// its field by name and read into it, a key the type does not have is read and
    /// dropped, the last of a repeated key stands, and a field no member named
    /// takes its absent value.
    fn read_struct(
        &mut self,
        rd: &mut crate::json::JParser,
        failed: &mut Vec<WalkErr>,
        tp: u16,
        rec_tp: u16,
        field: u16,
        to: &DbRef,
    ) -> Result<(), crate::json::Fault> {
        let (start, mut more) = rd.open_object();
        if self.unfilled_record(rec_tp, field) {
            self.write_absent_fields(tp, to, 0, &[], false);
        }
        let mut owed_by = Vec::new();
        let fld = if to.rec == 0 { 0 } else { to.pos };
        let rec = if to.rec == 0 {
            let size = self.types[tp as usize].size;
            self.store_mut(to).claim(u32::from(size).div_ceil(8))
        } else {
            to.rec
        };
        // The fields a member named, by field number: a word for the first 64, and a
        // vector only for a record with more.
        let mut found = 0u64;
        let mut found_more: Vec<u16> = Vec::new();
        // `@FR-F-Read-Ref` — this record's pointer is the path it is read at.
        self.read_place(to.store_nr, rec, fld, tp);
        let top_level = self.read_refs.as_mut().map(|r| r.path.is_empty());
        while more {
            let (name, key_at, value_at) = rd.member(start)?;
            if top_level == Some(true) && name == "$refs" {
                self.read_refs_list(rd, failed, to, value_at)?;
                more = rd.next_member(start)?;
                continue;
            }
            if let Some(r) = self.read_refs.as_mut() {
                r.path.push(name.clone())
            }
            if top_level.is_some()
                && let Some(f_nr) = self.record_fields(tp).iter().position(|f| f.name == name)
                && matches!(
                    self.types[self.record_fields(tp)[f_nr].content as usize].parts,
                    Parts::DbRef
                )
                && self.read_reference_field(
                    rd,
                    failed,
                    tp,
                    f_nr,
                    &DbRef {
                        store_nr: to.store_nr,
                        rec,
                        pos: fld,
                    },
                    value_at,
                    key_at,
                )?
            {
                note_found(&mut found, &mut found_more, f_nr as u16);
                self.read_refs.as_mut().map(|r| r.path.pop());
                more = rd.next_member(start)?;
                continue;
            }
            let hit = self
                .record_fields(tp)
                .iter()
                .position(|f| f.name == name)
                .map(|f_nr| {
                    let f = &self.record_fields(tp)[f_nr];
                    (f_nr as u16, f.content, f.position)
                });
            if let Some((f_nr, f_content, position)) = hit {
                // A collection field is reached through the record and its field number
                // (`record_new`); any other through its own slot.
                let target = if self.content(f_content) == u16::MAX {
                    DbRef {
                        store_nr: to.store_nr,
                        rec,
                        pos: fld + u32::from(position),
                    }
                } else {
                    *to
                };
                let seen = failed.len();
                let owed = self.owed_mark();
                let around = self.read_slot;
                self.read_slot = ReadSlot::of(&self.record_fields(tp)[f_nr as usize]);
                let r = self.read_into(rd, failed, value_at, f_content, tp, f_nr, &target, key_at);
                self.read_slot = around;
                r?;
                // The member's value ITSELF did not fit when an error's path is empty
                // before its name goes in front: the field is then ABSENT, so the pass
                // below writes its default.  An error deeper down (an element, a nested
                // field) left this field written, with the values around the misfit.
                let misfit = failed[seen..].iter().any(|e| e.path.is_empty());
                for e in &mut failed[seen..] {
                    e.path.insert(0, name.clone());
                }
                // A misfit stays absent: the default pass writes it.
                if misfit {
                    self.owed_back(owed);
                } else {
                    note_found(&mut found, &mut found_more, f_nr);
                }
                self.owed_member(&mut owed_by, f_nr, owed);
            } else {
                rd.parse_value(value_at)?;
            }
            self.read_refs.as_mut().map(|r| r.path.pop());
            more = rd.next_member(start)?;
        }
        let base = DbRef {
            store_nr: to.store_nr,
            rec,
            pos: fld,
        };
        self.write_absent_fields(tp, &base, found, &found_more, true);
        Ok(())
    }

    /// `@FR-F-Read-Ref` — a top-level `$refs` list: each entry is the target of the pointers
    /// that name `#/$refs/i`, built as a fresh record of the type they expect, in `to`'s store —
    /// the result's own, so it lives and dies with the result.  An entry nothing points at is
    /// read and dropped.
    pub(super) fn read_refs_list(
        &mut self,
        rd: &mut crate::json::JParser,
        failed: &mut Vec<WalkErr>,
        to: &DbRef,
        list_at: usize,
    ) -> Result<(), crate::json::Fault> {
        if !matches!(rd.opening(), crate::json::Opening::Array) {
            rd.parse_value(list_at)?;
            return Ok(());
        }
        let (start, mut next) = rd.open_array();
        let mut idx = 0usize;
        while let Some(value_at) = next {
            let ptr = format!("#/$refs/{idx}");
            let tp = self.read_refs.as_ref().and_then(|r| {
                r.pending
                    .iter()
                    .find(|(_, p, _)| *p == ptr)
                    .map(|(_, _, t)| *t)
            });
            match tp {
                Some(tp) if (tp as usize) < self.types.len() => {
                    let words = 1 + u32::from(self.types[tp as usize].size).div_ceil(8);
                    let rec = self.claim(to, words);
                    self.set_default_value(tp, &rec);
                    if let Some(r) = self.read_refs.as_mut() {
                        r.path = vec!["$refs".to_string(), idx.to_string()];
                    }
                    self.read_into(rd, failed, value_at, tp, tp, u16::MAX, &rec, value_at)?;
                }
                _ => {
                    rd.parse_value(value_at)?;
                }
            }
            next = rd.next_item(start)?;
            idx += 1;
        }
        if let Some(r) = self.read_refs.as_mut() {
            r.path.clear()
        }
        Ok(())
    }

    /// `@FR-F-Read-Ref` — the record read at the current path is the one its pointer names.
    /// The first record read at a path keeps it, unless a duplicate member or key in the
    /// document removes that record — in which case the path names the replacement record.
    ///
    /// `@FR-H-Removed` — a pointer may name this record before the read ends, so it is marked
    /// as named now: a removal during the read then keeps its position, no later record takes
    /// it, and the pointer finds a removed record instead of a stranger.
    fn read_place(&mut self, store_nr: u16, rec: u32, pos: u32, tp: u16) {
        let Some((path, old)) = self.read_refs.as_mut().map(|r| {
            let p = read_pointer(&r.path);
            let old = r.at.get(&p).map(|(d, _)| *d);
            (p, old)
        }) else {
            return;
        };
        if let Some(old) = old
            && !self.reference_removed(old.store_nr, old.rec)
        {
            return;
        }
        let fresh = self
            .allocations
            .get_mut(store_nr as usize)
            .is_some_and(|s| s.note_referenced_new(rec));
        if let Some(r) = self.read_refs.as_mut() {
            r.at.insert(path, (DbRef { store_nr, rec, pos }, tp));
            if fresh {
                r.marked.push((store_nr, rec));
            }
        }
    }

    /// `@FR-F-Read-Ref` — write every parked reference: the record its pointer names, or a
    /// misfit for a pointer that names no record, a record of another type than the
    /// reference's, or one the document itself replaced.  A reference is stored through
    /// [`Self::set_db_ref`], as every other one is, so its record is marked as named.
    pub(super) fn resolve_read_refs(&mut self, failed: &mut Vec<WalkErr>) {
        let Some(ctx) = self.read_refs.take() else {
            return;
        };
        let mut named: std::collections::HashSet<(u16, u32)> = std::collections::HashSet::new();
        for (slot, ptr, wanted) in &ctx.pending {
            let misfit = match ctx.at.get(ptr) {
                None => Some("names no record of the document"),
                Some((_, tp)) if tp != wanted => Some("names a record of another type"),
                Some((target, _)) if self.reference_removed(target.store_nr, target.rec) => {
                    Some("names a record the document replaced")
                }
                Some((target, _)) => {
                    named.insert((target.store_nr, target.rec));
                    self.set_db_ref(slot, 0, *target);
                    None
                }
            };
            if let Some(why) = misfit {
                failed.push(WalkErr {
                    why: None,
                    at: 0,
                    path: vec![format!("$ref \"{ptr}\" {why}")],
                });
            }
        }
        // A record no reference came to name gives its mark back: it is removed as any
        // other record is.  One removed during the read keeps its position.
        for (store_nr, rec) in ctx.marked {
            if !named.contains(&(store_nr, rec))
                && !self.reference_removed(store_nr, rec)
                && let Some(store) = self.allocations.get_mut(store_nr as usize)
            {
                store.forget_referenced(rec);
            }
        }
    }

    /// `@FR-F-Read-Ref` — a reference field's member: `{"$ref": "#/…"}` is parked until the
    /// whole document is read (its target may come later), the slot holding null meanwhile.
    /// `false` leaves any other member (a `null`) to the ordinary read.
    #[allow(clippy::too_many_arguments)] // the struct read's position, passed through
    fn read_reference_field(
        &mut self,
        rd: &mut crate::json::JParser,
        failed: &mut Vec<WalkErr>,
        tp: u16,
        f_nr: usize,
        base: &DbRef,
        value_at: usize,
        key_at: usize,
    ) -> Result<bool, crate::json::Fault> {
        if !matches!(rd.opening(), crate::json::Opening::Object) {
            return Ok(false);
        }
        let value = rd.parse_value(value_at)?;
        let (position, target, name) = {
            let f = &self.record_fields(tp)[f_nr];
            (f.position, f.target, f.name.clone())
        };
        let slot = DbRef {
            store_nr: base.store_nr,
            rec: base.rec,
            pos: base.pos + u32::from(position),
        };
        // Null until resolved (`@FR-H-Removed`'s null spelling: no store, no record).
        {
            let store = self.store_mut(&slot);
            store.set_u32_raw(slot.rec, slot.pos, u32::from(u16::MAX));
            store.set_u32_raw(slot.rec, slot.pos + 4, 0);
            store.set_u32_raw(slot.rec, slot.pos + 8, 0);
        }
        let pointer = match &value {
            crate::json::Parsed::Object(members) => match members.as_slice() {
                [(key, _, crate::json::Parsed::Str(p))] if key == "$ref" => Some(p.clone()),
                _ => None,
            },
            _ => None,
        };
        if let Some(p) = pointer {
            if let Some(r) = self.read_refs.as_mut() {
                r.pending.push((slot, p, target))
            }
        } else {
            failed.push(WalkErr {
                why: None,
                at: key_at,
                path: vec![name],
            });
        }
        Ok(true)
    }

    /// The fields of record type `tp`; none for a type that is not a record.
    pub(super) fn record_fields(&self, tp: u16) -> &[Field] {
        match &self.types[tp as usize].parts {
            Parts::Struct(fields) | Parts::EnumValue(_, fields) => fields,
            _ => &[],
        }
    }

    /// Walk a [`crate::json::Parsed`] tree into the record at
    /// `to`, dispatching on the target type's [`Parts`] variant.
    /// `Err` when `parsed` itself does not fit: its slot is the caller's to write.  A member or
    /// an element that does not fit joins `failed` under its path, holds its absent value, and the
    /// values around it are written, as [`Self::read_into`] leaves them (@C148).
    ///
    /// `at` is the byte offset in the source text where this value
    /// was parsed (for struct fields, the field's key offset; for
    /// array elements / top-level, 0 — `Parsed::Array` doesn't carry
    /// per-element offsets).  Populates the `at` field of `WalkErr`
    /// when a leaf hits a type mismatch, so diagnostics report the
    /// field's `line N:M path:X` position.
    ///
    /// Schema-driven counterpart to the parser-side
    /// [`crate::json::parse_with(text, Dialect::Lenient)`] — the
    /// parser stays schema-free; all type dispatch lives here.
    ///
    /// `@FR-H-Claim` — a claimed block holds whatever it held last, so a record this walk
    /// makes reachable has every field written before a member can fail to fit: the root
    /// by its caller's prefill, and the two records no prefill reaches — an enum's payload
    /// and a nullable record — by this walk, before their members are read
    /// ([`Self::write_absent_fields`]).  A program never reads what an earlier value left.
    #[allow(clippy::too_many_arguments)] // arg-count is intrinsic to the dispatch
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(super) fn walk_parsed_into(
        &mut self,
        parsed: &crate::json::Parsed,
        tp: u16,
        rec_tp: u16,
        field: u16,
        to: &DbRef,
        failed: &mut Vec<WalkErr>,
        at: usize,
    ) -> Result<(), WalkErr> {
        // `null` at any target position resets to the target's default and keeps
        // round-tripping consistent.  Which
        // default is the FIELD's question, not the type's, and
        // [`Self::write_absent_value`] is where that question is answered.
        let mismatch = || WalkErr {
            why: None,
            at,
            path: Vec::new(),
        };
        if matches!(parsed, crate::json::Parsed::Null) {
            let misfit = self.parse_checked && self.is_strict_enum_field(tp, rec_tp, field);
            self.write_absent_at(tp, rec_tp, field, to);
            self.owe_absent_at(tp, rec_tp, field, to);
            return if misfit { Err(mismatch()) } else { Ok(()) };
        }
        // `@FR-D-Json` — a `JsonValue` holds whatever JSON stands there; a tag of its own
        // (`JInteger {value:5}`, loft's own rendering) names the variant, as for any enum.
        if self.types[tp as usize].name == "JsonValue"
            && !matches!(
                parsed,
                crate::json::Parsed::Ident(_) | crate::json::Parsed::Constructor(..)
            )
        {
            crate::native::materialise_primitive_into(self, to, parsed);
            return Ok(());
        }
        match self.types[tp as usize].parts.clone() {
            Parts::Base => self.walk_primitive_into(parsed, tp, to, at),
            Parts::Sorted(c, _)
            | Parts::Vector(c)
            | Parts::Array(c)
            | Parts::Ordered(c, _)
            | Parts::Hash(c, _)
            | Parts::Radix(c, _)
            | Parts::Trie(c, _)
            | Parts::Index(c, _) => {
                let crate::json::Parsed::Array(items) = parsed else {
                    return Err(mismatch());
                };
                // The collection field is WRITTEN empty before any item is
                // appended, whatever the item count.  Nothing else initialises it: the
                // first `record_new` READS the field's handle to find the vector, so a
                // field holding the claim's bytes — an element the loop above just
                // minted, whose own vector field is walked here — appended into a
                // handle that was never written (`LOFT_POISON_CLAIM=1` reads it as
                // 0xDEADBEEF), and an empty array read back a phantom length.  The
                // `Parts::Null` arm above writes the same default for the same reason.
                {
                    // Write the default to the COLLECTION FIELD's slot, not to
                    // `to` — which for a struct field is the struct base (field 0).
                    // `field_ref` maps `(to, rec_tp, field)` → the field slot, and
                    // returns `*to` unchanged when `field == u16::MAX` (top-level
                    // `json_parse("[]")`).
                    let slot = self.field_ref(to, rec_tp, field);
                    self.set_default_value(tp, &slot);
                }
                let list = self.read_slot;
                let staged = self.stages(c);
                for (idx, item) in items.iter().enumerate() {
                    let res = self.new_entry(staged, to, rec_tp, field);
                    let owed = self.owed_mark();
                    self.read_slot = list.element();
                    if let Some(r) = self.read_refs.as_mut() {
                        r.path.push(idx.to_string())
                    }
                    let seen = failed.len();
                    let walked = self.walk_parsed_into(item, c, c, u16::MAX, &res, failed, at);
                    self.read_refs.as_mut().map(|r| r.path.pop());
                    if let Err(e) = walked {
                        failed.push(e);
                        self.read_slot = list.element();
                        self.write_absent_element(c, &res);
                        self.owed_back(owed);
                        self.owe_whole(c, &res);
                    }
                    for e in &mut failed[seen..] {
                        e.path.insert(0, format!("[{idx}]"));
                    }
                    self.finish_entry(staged, to, &res, rec_tp, field);
                }
                self.read_slot = list;
                Ok(())
            }
            Parts::Struct(object) | Parts::EnumValue(_, object) => {
                // A type-tagged constructor `Type{…}` unwraps to its body for a
                // struct target — the tag is informational (the schema fixes the
                // type).  A plain object reads as fields directly, so old
                // un-tagged dumps still load: this is the disambiguation a single
                // `Constructor` node buys us over the collapsed-object shape.
                let body = match parsed {
                    crate::json::Parsed::Constructor(_tag, _, inner) => inner.as_ref(),
                    other => other,
                };
                if matches!(body, crate::json::Parsed::Object(_))
                    && self.unfilled_record(rec_tp, field)
                {
                    self.write_absent_fields(tp, to, 0, &[], false);
                }
                self.walk_parsed_struct(body, tp, to, &object, failed, at)
            }
            Parts::Enum(fields) => {
                // Accepted shapes:
                //   - `Str("Tag")` / `Ident("Tag")` / `Ident("Enum.Tag")` — unit
                //   - `Constructor("Tag", _, body)` — variant with payload (the
                //     `Tag { … }` shape from the Lenient parser)
                //   - `Object([("Tag", _, body)])` — single-key `{"Tag":{…}}`
                //     object shape
                // A synthetic `__nullable<S>` enum (a `vector<S>` element
                // rewritten so it can be null — see `Data::nullable_enum_for`)
                // deserialises a bare JSON object as the PRESENT case: the object
                // holds S's fields directly, not a variant tag.  Route it to the
                // `Some` variant with the whole object as the payload.  `null` is
                // already handled above (`Parsed::Null` → `set_default_value` →
                // the absent disc 0).
                let synth_nullable = self.types[tp as usize]
                    .declared_name()
                    .starts_with("__nullable<");
                let (name, payload) = match parsed {
                    crate::json::Parsed::Object(_) | crate::json::Parsed::Constructor(..)
                        if synth_nullable =>
                    {
                        ("Some", Some(parsed))
                    }
                    crate::json::Parsed::Str(s) | crate::json::Parsed::Ident(s) => {
                        (s.as_str(), None)
                    }
                    crate::json::Parsed::Constructor(tag, _, body) => {
                        (tag.as_str(), Some(body.as_ref()))
                    }
                    crate::json::Parsed::Object(entries) if entries.len() == 1 => {
                        (entries[0].0.as_str(), Some(&entries[0].2))
                    }
                    _ => return Err(mismatch()),
                };
                // Accept a *qualified* tag (`Enum.Variant`): match on the last
                // segment.  The schema already fixes the enum type, so the prefix
                // is informational — the lenient dialect does not validate it.
                let name = name.rsplit('.').next().unwrap_or(name);
                if name == "null" && payload.is_none() {
                    let null = crate::json::Parsed::Null;
                    return self.walk_parsed_into(&null, tp, rec_tp, field, to, failed, at);
                }
                // A name the enum does not have (a variant an edit removed, say) is a value that
                // does not fit, wherever it stands: the slot takes what an absent value takes
                // there, never a variant the text did not name, and the read lists it under
                // `#errors` (@C148).
                let Some(f_nr) = fields.iter().position(|f| f.1 == name) else {
                    if field != u16::MAX && rec_tp != u16::MAX {
                        self.write_absent_at(tp, rec_tp, field, to);
                    }
                    return Err(mismatch());
                };
                let (val, enum_tp) = (f_nr as i32 + 1, fields[f_nr].0);
                self.store_mut(to).set_byte(to.rec, to.pos, 0, val);
                // @PLN25 single-payload: a synth `__nullable<S>` `Some` variant holds the
                // object in its inline `payload` dense-`S` field — recurse the body into
                // the payload sub-record (`to.pos + payload offset`), NOT the `Some` variant
                // (whose direct fields are {enum, payload}, not S's).
                if synth_nullable
                    && name == "Some"
                    && enum_tp != u16::MAX
                    && let Some(body) = payload
                {
                    let pinfo = if let Parts::Struct(sf) | Parts::EnumValue(_, sf) =
                        &self.types[enum_tp as usize].parts
                    {
                        sf.iter()
                            .find(|f| f.name == "payload")
                            .map(|f| (f.content, f.position))
                    } else {
                        None
                    };
                    if let Some((pcontent, ppos)) = pinfo {
                        let payload_to = DbRef {
                            store_nr: to.store_nr,
                            rec: to.rec,
                            pos: to.pos + u32::from(ppos),
                        };
                        return self.walk_parsed_into(
                            body,
                            pcontent,
                            rec_tp,
                            field,
                            &payload_to,
                            failed,
                            at,
                        );
                    }
                    return Ok(());
                }
                // Variant-with-payload (hand-written struct-enum): recurse so the payload
                // fields land in the same slot as the discriminant byte.  The variant is
                // chosen by now and nothing has prefilled its fields, so they are written
                // first: a tag alone (`Circle`) answers what `Circle{}` answers, and a
                // payload that stops at a member leaves the rest absent.
                if enum_tp != u16::MAX && self.types[enum_tp as usize].size > 1 {
                    self.write_absent_fields(enum_tp, to, 0, &[], payload.is_none());
                    if let Some(body) = payload {
                        return self.walk_parsed_into(body, enum_tp, rec_tp, field, to, failed, at);
                    }
                }
                Ok(())
            }
            // The five narrow-integer encodings (@FR-L-Narrow) live in `write_narrow_value`,
            // so this walker and the `JsonValue` one spell a narrow slot's bytes the same way.
            Parts::Byte(_, _)
            | Parts::Short(_, _)
            | Parts::ShortRaw(_, _)
            | Parts::Int(_, _)
            | Parts::IntRaw(_, _) => {
                if self.types[tp as usize].is_function() {
                    return self.read_function(parsed, tp, to).map_err(|why| WalkErr {
                        at,
                        path: Vec::new(),
                        why: Some(why),
                    });
                }
                let Some(n) = parsed.as_whole().filter(|n| self.number_fits(tp, *n)) else {
                    return Err(mismatch());
                };
                self.write_narrow_value(tp, n, to);
                Ok(())
            }
            // Stored DbRef pointer has no JSON-representable form — closures
            // don't survive a JSON round-trip.  Surface as a clean error.
            Parts::DbRef => Err(mismatch()),
            // `@FR-L-OutOfLine` — an out-of-line field reads its value into a fresh child
            // record of the host's store, through the content's own walk.
            Parts::ChildRec(content) if self.child_rec_is_value(content) => {
                let child = self.new_child_rec(to, content);
                if child.rec == 0 {
                    return Err(mismatch());
                }
                self.walk_parsed_into(parsed, content, u16::MAX, u16::MAX, &child, failed, at)
            }
            // P213: a closure record's child — same JSON restriction as DbRef.
            Parts::ChildRec(_) => Err(mismatch()),
        }
    }

    /// `@FR-D-Function` — the slot `to` of a function value of type `tp` takes the function the
    /// text names in full.  Nothing else is one: the answer says what the text should name.
    fn read_function(
        &mut self,
        parsed: &crate::json::Parsed,
        tp: u16,
        to: &DbRef,
    ) -> Result<(), String> {
        use crate::json::Parsed;
        if let Parsed::Str(name) = parsed
            && let Some(nr) = self.types[tp as usize].function_nr(name)
        {
            self.store_mut(to)
                .set_i32_raw(to.rec, to.pos, nr.cast_signed());
            return Ok(());
        }
        Err(if parsed.as_whole().is_some() {
            format!(
                "{} is not the name of a function. Write this text again with this loft, or put \
                 the function's name there.",
                crate::json::to_exact_json(parsed)
            )
        } else {
            format!(
                "{} is not the name of a function of type `{}`.",
                crate::json::to_exact_json(parsed),
                self.types[tp as usize].function_type()
            )
        })
    }

    /// `@FR-N-Cast?` — is field `field` of `rec_tp` an enum that may not be null and declares no
    /// value, so that a `null` the text writes for it does not fit?  A field the text leaves out
    /// is no misfit: it takes the default.
    fn is_strict_enum_field(&self, tp: u16, rec_tp: u16, field: u16) -> bool {
        if rec_tp == u16::MAX || field == u16::MAX || self.field_declared_nullable(rec_tp, field) {
            return false;
        }
        let held = match self.types[tp as usize].parts {
            Parts::ChildRec(held) => held,
            _ => tp,
        };
        let row = &self.types[held as usize];
        matches!(row.parts, Parts::Enum(_))
            && !row.declared_name().starts_with("__")
            && row.name != "JsonValue"
            && self
                .record_fields(rec_tp)
                .get(field as usize)
                .is_some_and(|f| f.default.is_none())
    }

    /// The absent value of the `tp` that `(to, rec_tp, field)` names, written to its slot.
    ///
    /// A COLLECTION field arrives with `to` at the struct BASE and its index in `field`
    /// (`walk_parsed_struct`'s `else` arm, as the non-null path feeds `record_new`), so
    /// its absent marker belongs at the field's own slot.  Written at `to` it landed on
    /// the FIRST field: `{"p":{"x":1},"v":null}` read `p.x` back as 4294967295
    /// (`DbRef::ABSENT_REC`) — reachable from every `{r:j}` of a record with a null
    /// collection field once null fields are written (@C143).
    fn write_absent_at(&mut self, tp: u16, rec_tp: u16, field: u16, to: &DbRef) {
        let slot = if self.content(tp) == u16::MAX {
            *to
        } else {
            self.field_ref(to, rec_tp, field)
        };
        self.write_absent_value(tp, rec_tp, field, &slot);
    }

    /// [`Self::owe_absent`] for the value [`Self::write_absent_at`] wrote.
    fn owe_absent_at(&mut self, tp: u16, rec_tp: u16, field: u16, to: &DbRef) {
        if field == u16::MAX || rec_tp == u16::MAX {
            self.owe_whole(tp, to);
            return;
        }
        // A collection field arrives with the record itself, any other with its own slot.
        let at = self
            .record_fields(rec_tp)
            .get(field as usize)
            .filter(|_| self.content(tp) == u16::MAX)
            .map_or(0, |f| u32::from(f.position));
        let base = DbRef {
            pos: to.pos - at,
            ..*to
        };
        self.owe_absent(&base, rec_tp, field);
    }

    /// Schema-driven struct fill from a [`crate::json::Parsed::Object`].
    /// Matches fields by name, recurses into the walker for each
    /// value (passing the field's key byte offset as the recursion's
    /// `at` hint so a leaf type-mismatch reports the field's position),
    /// and default-fills any unmentioned field.
    fn walk_parsed_struct(
        &mut self,
        parsed: &crate::json::Parsed,
        tp: u16,
        to: &DbRef,
        object: &[Field],
        failed: &mut Vec<WalkErr>,
        at: usize,
    ) -> Result<(), WalkErr> {
        let crate::json::Parsed::Object(entries) = parsed else {
            return Err(WalkErr {
                why: None,
                at,
                path: Vec::new(),
            });
        };
        let fld = if to.rec == 0 { 0 } else { to.pos };
        let rec = if to.rec == 0 {
            let size = self.types[tp as usize].size;
            self.store_mut(to).claim(u32::from(size).div_ceil(8))
        } else {
            to.rec
        };
        // The fields a member named, by field number ([`Self::write_absent_fields`]).
        let mut found = 0u64;
        let mut found_more: Vec<u16> = Vec::new();
        // `@FR-F-Read-Ref` — the tree walk (an out-of-line child's members, a `JsonValue`
        // read) keeps the same path and parks the same references as `read_struct`.
        self.read_place(to.store_nr, rec, fld, tp);
        let tracked = self.read_refs.is_some();
        let mut owed_by = Vec::new();
        for (name, key_at, value) in entries {
            // A key no field has matches nothing here and is skipped, not refused — as
            // `Self::read_struct` does.  Refusing it
            // would empty a whole `vector<Struct>` whenever its text carries one extra key.
            for (f_nr, f) in object.iter().enumerate() {
                if f.name == *name {
                    if tracked
                        && matches!(self.types[f.content as usize].parts, Parts::DbRef)
                        && let crate::json::Parsed::Object(members) = value
                    {
                        let slot = DbRef {
                            store_nr: to.store_nr,
                            rec,
                            pos: fld + u32::from(f.position),
                        };
                        let store = self.store_mut(&slot);
                        store.set_u32_raw(slot.rec, slot.pos, u32::from(u16::MAX));
                        store.set_u32_raw(slot.rec, slot.pos + 4, 0);
                        store.set_u32_raw(slot.rec, slot.pos + 8, 0);
                        if f_nr < 64 {
                            found |= 1 << f_nr;
                        } else {
                            found_more.push(f_nr as u16);
                        }
                        if let [(key, _, crate::json::Parsed::Str(ptr))] = members.as_slice()
                            && key == "$ref"
                        {
                            let target = f.target;
                            if let Some(r) = self.read_refs.as_mut() {
                                r.pending.push((slot, ptr.clone(), target))
                            }
                            break;
                        }
                        failed.push(WalkErr {
                            why: None,
                            at: *key_at,
                            path: vec![name.clone()],
                        });
                        break;
                    }
                    if let Some(r) = self.read_refs.as_mut() {
                        r.path.push(name.clone())
                    }
                    let seen = failed.len();
                    let owed = self.owed_mark();
                    let around = self.read_slot;
                    self.read_slot = ReadSlot::of(f);
                    // A collection is written from the record's own place ([`Self::write_absent_at`]).
                    let dest = if self.content(f.content) == u16::MAX {
                        DbRef {
                            store_nr: to.store_nr,
                            rec,
                            pos: fld + u32::from(f.position),
                        }
                    } else {
                        *to
                    };
                    let nr = f_nr as u16;
                    let res =
                        self.walk_parsed_into(value, f.content, tp, nr, &dest, failed, *key_at);
                    self.read_slot = around;
                    self.read_refs.as_mut().map(|r| r.path.pop());
                    if let Err(e) = res {
                        // absent: the default pass writes it
                        failed.push(e);
                        self.owed_back(owed);
                    } else if f_nr < 64 {
                        found |= 1 << f_nr;
                    } else {
                        found_more.push(f_nr as u16);
                    }
                    self.owed_member(&mut owed_by, nr, owed);
                    for e in &mut failed[seen..] {
                        e.path.insert(0, name.clone());
                    }
                    break;
                }
            }
        }
        let base = DbRef {
            store_nr: to.store_nr,
            rec,
            pos: fld,
        };
        self.write_absent_fields(tp, &base, found, &found_more, true);
        Ok(())
    }

    /// Is the record that field `field` of `rec_tp` holds one nothing has written yet?
    /// A nullable record is: the prefill of the record around it writes its absence, not
    /// its fields.
    fn unfilled_record(&self, rec_tp: u16, field: u16) -> bool {
        field != u16::MAX && self.field_declared_nullable(rec_tp, field)
    }

    /// Write the absent value of every field of record type `tp` at `base` that no member
    /// named: `found` holds a bit per field number below 64, `found_more` the numbers
    /// from 64 up.  A key the text simply omits is the same question as one written
    /// `null`, and gets the same answer (loft#870).  With nothing named it is the prefill
    /// of a record no caller prefilled (`@FR-H-Claim`).  `last`: no member is read after this,
    /// so a default the program computes is owed ([`Self::owe_absent`]).
    fn write_absent_fields(
        &mut self,
        tp: u16,
        base: &DbRef,
        found: u64,
        found_more: &[u16],
        last: bool,
    ) {
        for f_nr in 0..self.record_fields(tp).len() as u16 {
            let f = &self.record_fields(tp)[f_nr as usize];
            let named = if f_nr < 64 {
                found & (1 << f_nr) != 0
            } else {
                found_more.contains(&f_nr)
            };
            // `@FR-Col-Group` — a member the text named filled the whole group, the owner with it.
            let filled = f.other_indexes.iter().any(|m| {
                if *m < 64 {
                    found & (1 << m) != 0
                } else {
                    found_more.contains(m)
                }
            });
            if f.other_indexes.first() != Some(&u16::MAX) && !named && !filled && f.name != "enum" {
                let (f_content, position) = (f.content, f.position);
                let slot = DbRef {
                    store_nr: base.store_nr,
                    rec: base.rec,
                    pos: base.pos + u32::from(position),
                };
                self.write_absent_value(f_content, tp, f_nr, &slot);
                if last {
                    self.owe_absent(base, tp, f_nr);
                }
            }
        }
    }

    /// Schema-driven primitive write.  `tp` is one of the
    /// low-numbered base-type IDs (0 = integer, 1 = long, 2 = single,
    /// 3 = float, 4 = bool, 5 = text, 6 = character).
    /// `at` is the byte offset where this primitive was parsed —
    /// reported on the [`WalkErr`] of any type mismatch so users
    /// see the real position instead of byte 0.
    fn walk_primitive_into(
        &mut self,
        parsed: &crate::json::Parsed,
        tp: u16,
        to: &DbRef,
        at: usize,
    ) -> Result<(), WalkErr> {
        let mismatch = || WalkErr {
            why: None,
            at,
            path: Vec::new(),
        };
        match tp {
            0 => {
                let Some(n) = parsed.as_whole().filter(|n| self.number_fits(tp, *n)) else {
                    return Err(mismatch());
                };
                self.store_mut(to).set_int(to.rec, to.pos, n);
                Ok(())
            }
            6 => {
                // `character` is FOUR bytes (`set_char`, not 8-byte `set_int` — writing
                // 8 bytes spills into the next field, loft#1014).  On the wire a
                // character is the one-character STRING `to_json` writes, or a NUMBER
                // giving its Unicode scalar value.
                let cp = if let crate::json::Parsed::Str(t) = parsed {
                    let mut cs = t.chars();
                    match (cs.next(), cs.next()) {
                        (Some(c), None) => u32::from(c),
                        _ => return Err(mismatch()),
                    }
                } else {
                    let Some(n) = parsed.as_whole() else {
                        return Err(mismatch());
                    };
                    u32::try_from(n).map_err(|_| mismatch())?
                };
                // Code 0 is the null of a `character`, and not every number is a code.
                if cp == 0 || char::from_u32(cp).is_none() {
                    return Err(mismatch());
                }
                #[allow(clippy::cast_possible_wrap)]
                self.store_mut(to).set_i32_raw(to.rec, to.pos, cp as i32);
                Ok(())
            }
            1 => {
                let Some(n) = parsed.as_whole().filter(|n| self.number_fits(tp, *n)) else {
                    return Err(mismatch());
                };
                self.store_mut(to).set_long(to.rec, to.pos, n);
                Ok(())
            }
            2 => {
                let Some(n) = parsed.as_f64() else {
                    return Err(mismatch());
                };
                #[allow(clippy::cast_possible_truncation)]
                self.store_mut(to).set_single(to.rec, to.pos, n as f32);
                Ok(())
            }
            3 => {
                let Some(n) = parsed.as_f64() else {
                    return Err(mismatch());
                };
                self.store_mut(to).set_float(to.rec, to.pos, n);
                Ok(())
            }
            4 => {
                let crate::json::Parsed::Bool(b) = parsed else {
                    return Err(mismatch());
                };
                self.store_mut(to)
                    .set_byte(to.rec, to.pos, 0, i32::from(*b));
                Ok(())
            }
            5 => {
                // Text accepts only a quoted string — bare identifiers
                // (`Parsed::Ident`) are NOT promoted to text.
                let crate::json::Parsed::Str(s) = parsed else {
                    return Err(mismatch());
                };
                let text_pos = self.store_mut(to).set_str(s);
                self.store_mut(to).set_u32_raw(to.rec, to.pos, text_pos);
                Ok(())
            }
            _ => Err(mismatch()),
        }
    }

    /// Is the field at `field` of struct `rec_tp` DECLARED nullable?
    ///
    /// Answers `true` — today's behaviour, the null sentinel — whenever the question
    /// does not apply: a top-level or array-element target carries `field == u16::MAX`,
    /// and a non-struct `rec_tp` has no fields to consult. Only a field that a
    /// declaration site actually spelled non-null gets the other answer.
    fn field_declared_nullable(&self, rec_tp: u16, field: u16) -> bool {
        if rec_tp == u16::MAX || field == u16::MAX {
            return true;
        }
        match &self.types[rec_tp as usize].parts {
            Parts::Struct(fields) | Parts::EnumValue(_, fields) => {
                fields.get(field as usize).is_none_or(|f| f.nullable)
            }
            _ => true,
        }
    }

    /// loft#876 — write a field's DECLARED default into `slot`, answering whether there
    /// was one.  `false` means the caller writes the type's absent value as before.
    ///
    /// The value goes in through [`Self::walk_parsed_into`] — the same writer the cast
    /// uses for a key the document DID carry — so a declared default lands exactly as if
    /// the JSON had spelled it, and every field encoding (narrow ranged ints, text
    /// interning, the `Parts` dispatch) is handled in one place rather than restated
    /// here.  A default whose literal does not fit the field's type writes nothing and
    /// answers `false`, so the absent value stays what it was.
    fn write_declared_default(&mut self, rec_tp: u16, field: u16, slot: &DbRef) -> bool {
        // A top-level or array-element target carries `field == u16::MAX` (and a bare value
        // `rec_tp == u16::MAX`): neither names a declared field, and the second is not an
        // index into `types` at all.  The companion of [`Self::field_declared_nullable`],
        // which asks the same question of the same two sentinels; the field is read in
        // place rather than cloned out, because this runs on every absent field of every
        // parsed record (@PLN157 § V-e).
        if rec_tp == u16::MAX || field == u16::MAX {
            return false;
        }
        let (c, content) = {
            let (Parts::Struct(fields) | Parts::EnumValue(_, fields)) =
                &self.types[rec_tp as usize].parts
            else {
                return false;
            };
            let Some(f) = fields.get(field as usize) else {
                return false;
            };
            let Some(c) = f.default.clone() else {
                return false;
            };
            (c, f.content)
        };
        // A function's default is its number: the declaration names it, and may name one that a
        // text cannot (`@FR-D-Function`).
        if self.types[content as usize].is_function() {
            let crate::keys::Content::Long(nr) = c else {
                return false;
            };
            return self.write_narrow_value(content, nr, slot);
        }
        // An enum field's default is its discriminant (`typedef::fold_declared_default`); the
        // walker's enum arm reads a variant by NAME, so it goes in as the name.
        let held = match self.types[content as usize].parts {
            Parts::ChildRec(held) => held,
            _ => content,
        };
        let variant = match (&c, &self.types[held as usize].parts) {
            (crate::keys::Content::Long(n), Parts::Enum(vals)) if *n > 0 => {
                vals.get(*n as usize - 1).map(|v| v.1.clone())
            }
            _ => None,
        };
        let parsed = match c {
            crate::keys::Content::Long(_) if variant.is_some() => {
                crate::json::Parsed::Str(variant.expect("checked by the guard"))
            }
            // A boolean field is content type 4, whose walker arm accepts only
            // `Parsed::Bool`; every other numeric field reads the integer spelling.
            crate::keys::Content::Long(n) if content == 4 => crate::json::Parsed::Bool(n != 0),
            crate::keys::Content::Long(n) => crate::json::Parsed::Int(n),
            crate::keys::Content::Float(v) => crate::json::Parsed::Number(v),
            crate::keys::Content::Single(v) => crate::json::Parsed::Number(f64::from(v)),
            crate::keys::Content::Str(s) => crate::json::Parsed::Str(s.str().to_string()),
        };
        let mut failed = Vec::new();
        // The declaration was checked where it stands.
        let around = std::mem::take(&mut self.read_slot);
        let written = self
            .walk_parsed_into(&parsed, content, rec_tp, field, slot, &mut failed, 0)
            .is_ok()
            && failed.is_empty();
        self.read_slot = around;
        written
    }

    /// What a slot holds when the document hands it no usable value — an omitted key, an
    /// explicit `null`, or a value the slot's type cannot hold.  All three are the same
    /// question, and this is the ONE place that answers it.
    ///
    /// Enforces @FR-L-Null: a nullable field has the SAME bytes as its not-null form, so
    /// "what does an absent field hold?" is the DECLARATION's question, not the type's.
    ///
    /// A field that DECLARES a default answers with it (loft#876).  Otherwise the type's
    /// absent value stands, which per [`formal/layout.md`] `@FR-L-Null` is the null sentinel
    /// inside the slot's own bytes when the slot is nullable, and the type's zero when it
    /// is not — a null written into a non-null slot is a value `@FR-N-Decl` says it cannot
    /// hold.
    ///
    /// `tp` is the slot's content type; `rec_tp` and `field` name the declaration to
    /// consult.  A target that is not a declared field — a top-level cast target, a
    /// collection element — carries `field == u16::MAX`, and [`Self::read_slot`] says whether
    /// it may be null.
    ///
    /// ⚠ Both JSON walkers must ask HERE rather than answer for themselves.  Four things
    /// have to agree for an absent field to read back correctly — the declared default, the
    /// not-null integer sentinel, the one-byte width's absence code, and the boolean's —
    /// and a second implementation gets to disagree on each of them independently, with no
    /// error at any of the four.
    ///
    /// [`formal/layout.md`]: ../../../doc/claude/formal/layout.md
    pub fn write_absent_value(&mut self, tp: u16, rec_tp: u16, field: u16, slot: &DbRef) {
        if self.write_declared_default(rec_tp, field, slot) {
            return;
        }
        let nullable = self.field_declared_nullable(rec_tp, field);
        // `@FR-D-Json`: JSON's own absence is `JNull`, so a `JsonValue` the text gives no value
        // holds it — a field declared `JsonValue`, an element, a value with no declaration.
        // Only a field DECLARED `JsonValue?` holds null.
        if self.types[tp as usize].name == "JsonValue"
            && !(rec_tp != u16::MAX && field != u16::MAX && nullable)
        {
            self.store_mut(slot)
                .set_byte(slot.rec, slot.pos, 0, crate::native::JV_DISCR_NULL);
            return;
        }
        // `@FR-D-Enum`: a non-null field of an enum that has no default has no value to take —
        // the 0 IS its null — so a parse that leaves one without a value has not produced the
        // record.  The checked cast reads this and answers null; the asserting forms are refused
        // at compile time for a type where it can happen (`Data::parse_unfillable`).
        if !nullable
            && self.parse_unfilled.is_none()
            && !self.fills_later(rec_tp, field)
            && matches!(self.types[tp as usize].parts, Parts::Enum(_))
            && !self.types[tp as usize].declared_name().starts_with("__")
            && self.types[tp as usize].default_tag == 0
        {
            let fname = self
                .record_fields(rec_tp)
                .get(field as usize)
                .map(|f| f.name.clone())
                .unwrap_or_default();
            self.parse_unfilled = Some(fname);
        }
        if field == u16::MAX {
            self.write_absent_element(tp, slot);
        } else {
            self.set_default_value_nullable(tp, nullable, Absent::Final, slot);
        }
    }

    /// The absent value of a list's element of type `tp`, as a field of its type has it: null
    /// where the list says its elements may be (`@FR-N-Dense`), else the default, within the
    /// declared range of the numbers (`@FR-E-Uncomp-NN`).  Only the list's field knows either
    /// ([`Self::read_slot`]).
    fn write_absent_element(&mut self, tp: u16, slot: &DbRef) {
        let ReadSlot { range, nulls } = self.read_slot;
        self.write_element_without_value(tp, nulls & 1 != 0, range, slot);
    }

    /// `@FR-L-Upgrade-Null` — the default of a list's element of type `tp`, which may not be
    /// null, in a list whose field declares its numbers' `range`.
    pub(super) fn write_default_element(
        &mut self,
        tp: u16,
        range: Option<NumberRange>,
        slot: &DbRef,
    ) {
        self.write_element_without_value(tp, false, range, slot);
    }

    fn write_element_without_value(
        &mut self,
        tp: u16,
        nullable: bool,
        range: Option<NumberRange>,
        slot: &DbRef,
    ) {
        self.set_default_value_nullable(tp, nullable, Absent::Final, slot);
        if let Some(range) = range
            && range.absent != i64::MIN
        {
            if matches!(tp, 0 | 1) {
                self.store_mut(slot)
                    .set_int(slot.rec, slot.pos, range.absent);
            } else {
                self.write_narrow_value(tp, range.absent, slot);
            }
        }
    }

    /// Write `n` into a NARROW integer slot through the encoding its `Parts` declares,
    /// answering whether `tp` was a narrow integer at all — `false` lets a caller fall
    /// through to its own dispatch.
    ///
    /// Enforces @FR-L-Null and @FR-L-Narrow-Enc for the narrow widths — the write twin of
    /// `narrow_is_null`.
    ///
    /// The five encodings disagree about where the null code sits: `Byte` and `Short`
    /// store `value - min + 1` and reserve the raw code for absence, `ShortRaw` stores
    /// `value - min` directly, `Int` is a raw `i32` whose null is `i32::MIN`, and
    /// `IntRaw` is a raw `u32` whose null is `u32::MAX`.  That
    /// makes the encoding part of the slot's LAYOUT, so it lives at one address.  A second
    /// writer re-deriving it does not fail loudly: it writes plausible bytes that decode to
    /// the wrong value, or to absence, for present input.
    /// Has the type of the slot a document's number `n` is read into that number: the encoding of
    /// `tp` codes it, and it lies in the declared range of the field being read
    /// (`Self::read_slot`)?  `@FR-L-Narrow-Spare`: a code left spare in the width is no number
    /// of the type.  The wide null fits every type.
    #[must_use]
    pub(crate) fn number_fits(&self, tp: u16, n: i64) -> bool {
        self.narrow_fits(tp, n) != Some(false)
            && (n == i64::MIN || self.read_slot.range.is_none_or(|r| r.holds(n)))
    }

    /// Whether `n` fits the narrow encoding of `tp`, `None` when `tp` is not narrow.  A value
    /// read from a document has no author to name its fallback (`@FR-L-Narrow-Spare`), so a
    /// walker reads one that does not fit as a misfit — as it reads a string in that field —
    /// and the field keeps what it was given before the walk.  The wide null fits every width.
    #[must_use]
    pub fn narrow_fits(&self, tp: u16, n: i64) -> Option<bool> {
        use crate::store::Store;
        if tp == u16::MAX || tp <= 6 {
            return None;
        }
        if n == i64::MIN {
            return Some(true);
        }
        let v = i32::try_from(n).ok().filter(|v| *v != i32::MIN);
        Some(match self.types[tp as usize].parts {
            // The nullable byte spends its top code, `from + 255`, on null.
            Parts::Byte(from, nullable) => {
                v.is_some_and(|v| Store::byte_fits(from, v) && !(nullable && v == from + 255))
            }
            Parts::Short(from, _) => v.is_some_and(|v| Store::short_fits(from, v)),
            Parts::ShortRaw(from, _) => v.is_some_and(|v| Store::short_raw_fits(from, v)),
            Parts::Int(min, _) => v.is_some_and(|v| v >= min),
            Parts::IntRaw(min, nullable) => {
                n >= i64::from(min) && u32::try_from(n).is_ok_and(|u| !nullable || u != u32::MAX)
            }
            _ => return None,
        })
    }

    pub fn write_narrow_value(&mut self, tp: u16, n: i64, slot: &DbRef) -> bool {
        enum Enc {
            Byte(i32, bool),
            Short(i32, bool),
            ShortRaw(i32, bool),
            Int(i32, bool),
            IntRaw(i32, bool),
        }
        if tp == u16::MAX || tp <= 6 {
            return false;
        }
        // Copy the encoding out before taking the store's mutable borrow.  Every narrow
        // `Parts` carries just `(min, nullable)`, so this clones no field list.
        let enc = match self.types[tp as usize].parts {
            Parts::Byte(from, nullable) => Enc::Byte(from, nullable),
            Parts::Short(from, nullable) => Enc::Short(from, nullable),
            Parts::ShortRaw(from, nullable) => Enc::ShortRaw(from, nullable),
            Parts::Int(min, nullable) => Enc::Int(min, nullable),
            Parts::IntRaw(min, nullable) => Enc::IntRaw(min, nullable),
            _ => return false,
        };
        // `i64::MIN` is the wide null (`@FR-L-Null`): every width's setter is handed its own
        // null, `i32::MIN`, never the truncated `0`, which would store a live value.
        // A number outside 32 bits does not fit any of these widths (loft#984's rule: it stores
        // the type's default), so it reaches a narrow setter as a value outside that setter's
        // range — never as its low 32 bits, which read as a different, in-range value
        // (loft#2373).  `span` is the encoding's top above its `min`.
        let wide_misfit = n != i64::MIN && i32::try_from(n).is_err();
        let out_of = |from: i32, span: i32| from.checked_add(span + 1).unwrap_or(from - 1);
        #[allow(clippy::cast_possible_truncation)]
        let v = if n == i64::MIN {
            i32::MIN
        } else if wide_misfit {
            match enc {
                Enc::Byte(from, _) => out_of(from, 255),
                Enc::Short(from, _) => out_of(from, 65534),
                Enc::ShortRaw(from, _) => out_of(from, 65535),
                Enc::Int(..) | Enc::IntRaw(..) => 0,
            }
        } else {
            n as i32
        };
        // A nullable narrow field answers a misfit with its null, not its lowest value: absence
        // is a value it can hold (loft#984's rule), as a checked `as u8?` answers.
        let v = match enc {
            Enc::Byte(from, true) if !crate::store::Store::byte_fits(from, v) => i32::MIN,
            Enc::Short(from, true) if !crate::store::Store::short_fits(from, v) => i32::MIN,
            Enc::ShortRaw(from, true) if !crate::store::Store::short_raw_fits(from, v) => i32::MIN,
            _ => v,
        };
        let store = self.store_mut(slot);
        // The setters answer whether the value FIT the slot's range; out-of-range is
        // theirs to handle (they store the slot's default) and both walkers have always
        // let that stand.  The answer here is the narrower question the caller asked:
        // was this a narrow slot at all?
        let _fits = match enc {
            Enc::Byte(from, _) => store.set_byte(slot.rec, slot.pos, from, v),
            Enc::Short(from, _) => store.set_short(slot.rec, slot.pos, from, v),
            Enc::ShortRaw(from, _) => store.set_i16_raw(slot.rec, slot.pos, from, v),
            // `i64::MIN` is the wide null, and it must not truncate to a live `i32`.
            Enc::Int(min, nullable) => store.set_i32_raw(
                slot.rec,
                slot.pos,
                if n == i64::MIN || (wide_misfit && nullable) {
                    i32::MIN
                } else if wide_misfit {
                    min
                } else {
                    v
                },
            ),
            // The unsigned twin, whose absence is the top code — and whose value must
            // NOT go through `v`, an `i32`, or every value past 2147483647 truncates.
            #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
            Enc::IntRaw(min, nullable) => store.set_u32_raw(
                slot.rec,
                slot.pos,
                // The nullable encoding spends `u32::MAX` on absence, so there it does not fit
                // either; a non-null `u32` holds it.
                if n == i64::MIN || (nullable && u32::try_from(n).map_or(true, |u| u == u32::MAX)) {
                    u32::MAX
                } else if u32::try_from(n).is_err() {
                    min as u32
                } else {
                    n as u32
                },
            ),
        };
        true
    }

    /**
        Write default(null) values on all fields. This should normally only be done while debugging
        as all fields should be set anyway under correctly generated code.
        # Panics
        On inconsistent database definitions.
    */
    pub fn set_default_value(&mut self, tp: u16, rec: &DbRef) {
        self.set_default_value_nullable(tp, true, Absent::Prefill, rec);
    }

    /// [`Self::set_default_value`] for a record the caller is about to HAND OUT — a
    /// `text as Struct` fills its target this way before parsing, so every field the
    /// document does not reach keeps exactly what this writes.  A parse that fails
    /// outright reaches none of them, which is why the difference is not academic:
    /// `#errors` is the channel that says a parse failed, and the value must not
    /// double as that signal (loft#870, and its `text` half loft#875).
    pub fn set_final_default_value(&mut self, tp: u16, rec: &DbRef) {
        self.set_default_value_nullable(tp, true, Absent::Final, rec);
    }

    /// The field-by-field default walk of a record type — what
    /// [`Self::set_default_value_nullable`] writes for a `Shape::Record`, and the ORACLE
    /// the prefill image is captured from (`@FR-R-Prefill`).
    fn prefill_walk(&mut self, tp: u16, n_fields: usize, why: Absent, rec: &DbRef) {
        for f_nr in 0..n_fields {
            let (position, content, nullable, is_type_tag) = {
                let (Parts::Struct(fields) | Parts::EnumValue(_, fields)) =
                    &self.types[tp as usize].parts
                else {
                    unreachable!()
                };
                let f = &fields[f_nr];
                (
                    f.position,
                    f.content,
                    f.nullable,
                    f.name == "type" && f.position == 0,
                )
            };
            if is_type_tag {
                self.store_mut(rec)
                    .set_short(rec.rec, rec.pos, 0, i32::from(tp));
                continue;
            }
            let slot = DbRef {
                store_nr: rec.store_nr,
                rec: rec.rec,
                pos: rec.pos + u32::from(position),
            };
            if why == Absent::Final && self.write_declared_default(tp, f_nr as u16, &slot) {
                continue;
            }
            self.set_default_value_nullable(content, nullable, why, &slot);
        }
    }

    /// `@FR-R-Prefill` — prefill `rec` from the type's image, capturing the image from
    /// the walk's first run when there is none yet.  `false` leaves the walk to the
    /// caller: an image whose length disagrees with the layout, or a type with a
    /// field not laid out yet (`u16::MAX` content — the walk writes nothing for it now
    /// and its sentinel once it is laid out, so an image captured now would freeze the
    /// wrong bytes).
    ///
    /// The image is what the walk writes, by construction: it is READ BACK from the
    /// first record the walk filled over a zeroed span, never computed a second way.
    /// `LOFT_PREFILL_VERIFY=1` re-runs the walk after every image write and panics where
    /// the two disagree — the falsifier for that claim.
    fn prefill_from_image(&mut self, tp: u16, n_fields: usize, size: u16, rec: &DbRef) -> bool {
        let len = u32::from(size);
        if let Some(img) = self.types[tp as usize].prefill.get() {
            if img.len() != len as usize {
                return false;
            }
            // The image borrows `types`; the store is reached by field so the two
            // borrows are disjoint — `store_mut` would take the whole of `self`.  The
            // strict-store check it carries is not lost: the mint that reached here
            // claimed through `store_mut` a moment ago.
            self.allocations[rec.store_nr as usize].write_image(rec.rec, rec.pos, img);
            if prefill_trace_enabled() {
                eprintln!(
                    "[prefill] `{}`: image used ({len} bytes)",
                    self.types[tp as usize].name
                );
            }
            if prefill_verify_enabled() {
                self.prefill_walk(tp, n_fields, Absent::Prefill, rec);
                let after = self.store(rec).read_span(rec.rec, rec.pos, len);
                let img = self.types[tp as usize]
                    .prefill
                    .get()
                    .expect("captured above");
                assert!(
                    *after == *img,
                    "prefill image of `{}` disagrees with the walk: image {:?}, walk {:?}",
                    self.types[tp as usize].name,
                    img,
                    after
                );
            }
            return true;
        }
        if !self.layout_complete(tp, &mut Vec::new()) {
            return false;
        }
        self.store_mut(rec).zero_range(rec.rec, rec.pos, len);
        self.prefill_walk(tp, n_fields, Absent::Prefill, rec);
        let img = self.store(rec).read_span(rec.rec, rec.pos, len);
        self.types[tp as usize].prefill.set(img);
        if prefill_trace_enabled() {
            eprintln!(
                "[prefill] `{}`: image captured ({len} bytes)",
                self.types[tp as usize].name
            );
        }
        true
    }

    /// Has the value type `held` lays out in a record of its own a default: is it a record, or
    /// an enum with one (`@FR-D-Enum`)?  The records a closure keeps are no values.
    pub(super) fn has_default_record(&self, held: u16) -> bool {
        self.child_rec_is_value(held)
            && match self.types[held as usize].parts {
                Parts::Enum(_) => self.types[held as usize].default_tag != 0,
                _ => true,
            }
    }

    /// Whether every field the prefill walk of `tp` reaches is laid out — no `u16::MAX`
    /// content and no `u16::MAX` size on the inline record tree.  A struct field is
    /// INLINE (the walk recurses into it at its position); a pointer field is a
    /// `ChildRec`/`DbRef` part and a collection field a handle, so neither recurses.
    fn layout_complete(&self, tp: u16, seen: &mut Vec<u16>) -> bool {
        let Some(row) = self.types.get(tp as usize) else {
            return false;
        };
        if seen.contains(&tp) {
            return true;
        }
        seen.push(tp);
        match &row.parts {
            Parts::Struct(fields) | Parts::EnumValue(_, fields) => {
                row.size != u16::MAX
                    && fields
                        .iter()
                        .all(|f| f.content != u16::MAX && self.layout_complete(f.content, seen))
            }
            _ => true,
        }
    }

    /// The absent value of a struct FIELD, which is not the same question as the
    /// absent value of its TYPE.
    ///
    /// `integer`(0), `long`(1), `single`(2) and `float`(3) spell absence with a
    /// SENTINEL and share one content type between their `T` and `T?` spellings, so
    /// a type-only answer has to pick one, and [`Self::set_default_value`] picks the
    /// sentinel. Writing that into a field declared non-null puts a null in a slot
    /// DN1 says cannot hold one: the reader answers `null`, the declared type says
    /// otherwise, and `redundant-coalesce` then advises deleting the guard that is
    /// doing the work (`@FR-N-Decl`).
    ///
    /// Every other type either has no sentinel to choose (`text`, `boolean`,
    /// `character`, a collection header — all already zero) or carries its own
    /// nullability in its `Parts` (`Byte`/`Short`/`ShortRaw`/`Int`), which is why a
    /// ranged `u8` field was already right while a plain `integer` was not. So
    /// `nullable` changes exactly four arms and nothing else.
    ///
    /// # Panics
    /// On inconsistent database definitions.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub fn set_default_value_nullable(
        &mut self,
        tp: u16,
        nullable: bool,
        why: Absent,
        rec: &DbRef,
    ) {
        // @PLN25 — a forward-referenced field's content can still be u16::MAX here (its known_type
        // is not laid out yet — e.g. a `__nullable<S>` element of a forward-ref'd struct, gate-on
        // 371_p375_forward_ref_positions).  It has no per-type default to write, and zero-on-claim
        // already zeroed the record (0 = the correct default: a `null` discriminant for a nullable
        // field, or a zero scalar), so skip rather than OOB-index `self.types[tp]` below.
        if tp == u16::MAX {
            return;
        }
        // An ABSENT destination has no record to default — writing one indexes
        // `allocations[u16::MAX]` and takes the interpreter down. Both spellings of
        // absence count, exactly as on the read side (the null sentinel, and a record id
        // of 0 for a field that is not there). Sibling of the `tp == u16::MAX` guard
        // above: nothing to write INTO rather than nothing to write.
        if rec.is_null() || rec.rec == 0 {
            return;
        }
        if tp <= 6 {
            match tp {
                0 => {
                    let v = if nullable { i64::MIN } else { 0 };
                    self.store_mut(rec).set_int(rec.rec, rec.pos, v);
                }
                6 => {
                    // Content type 6 is a 4-byte u32-raw field (read via `get_u32_raw`,
                    // e.g. a `character` codepoint), NOT an 8-byte integer.  The old
                    // `set_int(i64::MIN)` wrote 8 bytes — its high 4 bytes spilled into
                    // the NEXT slot, which silently corrupts a tightly-sized record when
                    // the field is the LAST one (a trailing `character` in a single-payload
                    // `Some` payload overran the record and clobbered the adjacent free
                    // block's size header → `fl_size` negate-overflow).  `i64::MIN`'s low 4
                    // bytes are 0, so write 0 in exactly 4 bytes — same field value, no spill.
                    self.store_mut(rec).set_i32_raw(rec.rec, rec.pos, 0);
                }
                1 => {
                    let v = if nullable { i64::MIN } else { 0 };
                    self.store_mut(rec).set_long(rec.rec, rec.pos, v);
                }
                2 => {
                    let v = if nullable { f32::NAN } else { 0.0 };
                    self.store_mut(rec).set_single(rec.rec, rec.pos, v);
                }
                3 => {
                    let v = if nullable { f64::NAN } else { 0.0 };
                    self.store_mut(rec).set_float(rec.rec, rec.pos, v);
                }
                4 => {
                    // @PLN17 @C73 — a boolean stores tri-state (0 / 1 / 255), and 255 IS
                    // its null.  Writing `false` for an absent NULLABLE boolean made it
                    // the one nullable base type whose absence read back as a VALUE; the
                    // integer, float and text arms beside it all write their sentinel.
                    let v = if nullable { 255 } else { 0 };
                    self.store_mut(rec).set_byte(rec.rec, rec.pos, 0, v);
                }
                5 => {
                    // A text handle of 0 reads back as `null` (`Store::get_str`), so a field
                    // declared plain `text` that KEEPS this value needs an interned empty
                    // string — the same value a struct literal writes for an omitted field
                    // (`OpSetText(rec, off, "")`), so a cast and a literal answer the same
                    // question the same way (loft#875).
                    //
                    // Only for `Absent::Final`. An empty string claims a word, and the
                    // prefill runs per RECORD on the allocation path: interning there cost
                    // +78 % wall and +91 % peak heap on 400 000 rows with three text fields,
                    // every one of them overwritten by the literal that followed.
                    let intern = !nullable && why == Absent::Final;
                    let h = if intern {
                        self.store_mut(rec).set_str("")
                    } else {
                        0
                    };
                    self.store_mut(rec).set_u32_raw(rec.rec, rec.pos, h);
                }
                _ => (),
            }
            return;
        }
        // Read the row's shape into a few numbers first, so the writes below borrow `self`
        // mutably without a clone of `Parts` — which carried the whole field list, on every
        // record allocation (@PLN157 § V-e: ~5 % of the `smooth` row).
        enum Shape {
            Enum,
            Variant(u8, u16),
            Byte(i32, bool),
            Short(i32, bool),
            ShortRaw(i32, bool),
            Int(bool),
            IntRaw(bool),
            Record(usize),
            DbRef,
            ChildRec,
            Held(u16),
            Base,
            Other,
        }
        let shape = match &self.types[tp as usize].parts {
            // `@FR-D-Enum`: an enum that may not be null defaults to a variant, not to the null
            // tag; a prefill, which the caller overwrites, writes only `JNull` (`@FR-D-Json`).
            Parts::Enum(values)
                if !nullable
                    && self.types[tp as usize].default_tag != 0
                    && (why == Absent::Final || self.types[tp as usize].name == "JsonValue") =>
            {
                let tag = self.types[tp as usize].default_tag;
                Shape::Variant(tag, values[tag as usize - 1].0)
            }
            Parts::Enum(_) => Shape::Enum,
            Parts::Byte(from, null) => Shape::Byte(*from, *null),
            Parts::Short(from, null) => Shape::Short(*from, *null),
            Parts::ShortRaw(from, null) => Shape::ShortRaw(*from, *null),
            Parts::Int(_, null) => Shape::Int(*null),
            Parts::IntRaw(_, null) => Shape::IntRaw(*null),
            Parts::Struct(fields) | Parts::EnumValue(_, fields) => Shape::Record(fields.len()),
            Parts::DbRef => Shape::DbRef,
            // `@FR-L-OutOfLine`: a value held in a record of its own gets that record.
            Parts::ChildRec(held)
                if !nullable && why == Absent::Final && self.has_default_record(*held) =>
            {
                Shape::Held(*held)
            }
            Parts::ChildRec(_) => Shape::ChildRec,
            Parts::Base => Shape::Base,
            _ => Shape::Other,
        };
        match shape {
            // A struct-enum's slot is its largest variant, and its null is tested on more than
            // the tag (`OpGetInt4(field, 0) == 0`), so the whole slot is written; a plain enum
            // is its one byte (`@FR-H-Claim`).
            Shape::Enum => {
                let size = u32::from(self.types[tp as usize].size);
                if size > 1 && size != u32::from(u16::MAX) {
                    self.store_mut(rec).zero_range(rec.rec, rec.pos, size);
                } else {
                    self.store_mut(rec).set_byte(rec.rec, rec.pos, 0, 0);
                }
            }
            Shape::Variant(tag, variant) => {
                let size = u32::from(self.types[tp as usize].size);
                if size > 1 && size != u32::from(u16::MAX) {
                    self.store_mut(rec).zero_range(rec.rec, rec.pos, size);
                    if variant != u16::MAX && self.types[variant as usize].size > 1 {
                        self.set_default_value_nullable(variant, false, why, rec);
                    }
                }
                self.store_mut(rec)
                    .set_byte(rec.rec, rec.pos, 0, i32::from(tag));
            }
            // The value that stays is 0, or the value nearest to it that the slot can code
            // (`@FR-E-Uncomp-NN`); a prefill, which the caller overwrites, is the zero byte.
            Shape::Byte(from, null) => {
                let v = if null {
                    i32::MIN
                } else if why == Absent::Final {
                    0.clamp(from, from.saturating_add(255))
                } else {
                    from
                };
                self.store_mut(rec).set_byte(rec.rec, rec.pos, from, v);
            }
            Shape::Short(from, null) => {
                let v = if null {
                    i32::MIN
                } else if why == Absent::Final {
                    0.clamp(from, from.saturating_add(65534))
                } else {
                    from
                };
                self.store_mut(rec).set_short(rec.rec, rec.pos, from, v);
            }
            Shape::ShortRaw(from, null) => {
                let v = if null {
                    i32::MIN
                } else if why == Absent::Final {
                    0.clamp(from, from.saturating_add(65535))
                } else {
                    from
                };
                self.store_mut(rec).set_i16_raw(rec.rec, rec.pos, from, v);
            }
            Shape::Int(null) => {
                self.store_mut(rec)
                    .set_i32_raw(rec.rec, rec.pos, if null { i32::MIN } else { 0 });
            }
            // The unsigned twin's absence is the TOP code; `i32::MIN` is a legal value
            // of this encoding, so writing it here would store 2147483648 as the null.
            Shape::IntRaw(null) => {
                self.store_mut(rec)
                    .set_u32_raw(rec.rec, rec.pos, if null { u32::MAX } else { 0 });
            }
            Shape::Record(n_fields) => {
                // A record whose prefill is all zero bytes — no nullable field, no
                // declared default, no text, no variant tag, recursively — is one
                // `zero_range` rather than a walk writing each field's zero.  The value
                // that stays is walked too: the zero byte of an `i16` is -32768.
                let size = self.types[tp as usize].size;
                if size != u16::MAX {
                    if self.heap_facts(tp).1 {
                        self.store_mut(rec)
                            .zero_range(rec.rec, rec.pos, u32::from(size));
                        if why == Absent::Prefill {
                            return;
                        }
                    }
                    // @FR-R-Prefill — every other prefill is one block write of the
                    // type's image, captured from the walk's first run.
                    if why == Absent::Prefill
                        && prefill_image_enabled()
                        && self.prefill_from_image(tp, n_fields, size, rec)
                    {
                        return;
                    }
                }
                self.prefill_walk(tp, n_fields, why, rec);
            }
            Shape::Other => {
                // Zero is the EMPTY collection, which is the right absent value for a
                // field that cannot be null — but it is the WRONG one for a field
                // declared `?`, and this arm was the only one in the match that did not
                // ask.  `DbRef::ABSENT_REC` is the third state (loft#917), the same code
                // `mark_collection_absent` writes and `vector::is_absent_collection`
                // reads, so an absent `vector<T>?` reads back `null` rather than `[]` —
                // which is the entire distinction the `?` was written to express.
                //
                // Only for `Absent::Final`, and the reason is the same one the text arm
                // gives: a PREFILL runs per record on the allocation path and is
                // overwritten by whatever fills the field, so marking it absent there
                // makes an empty `[]` the JSON walker DID write read back as null — the
                // handle it leaves at zero is the prefilled one.  A `Final` is a decision
                // that the field is not there.
                let v = if nullable && why == Absent::Final {
                    DbRef::ABSENT_REC
                } else {
                    0
                };
                self.store_mut(rec).set_u32_raw(rec.rec, rec.pos, v);
            }
            // Default for a 12-byte stored DbRef = three zero u32 words;
            // the read path treats `rec == 0` as null.
            Shape::DbRef => {
                let s = self.store_mut(rec);
                s.set_u32_raw(rec.rec, rec.pos, 0);
                s.set_u32_raw(rec.rec, rec.pos + 4, 0);
                s.set_u32_raw(rec.rec, rec.pos + 8, 0);
            }
            // P213: default child-record pointer = 0 (null sentinel /
            // empty / non-capturing).
            Shape::ChildRec => {
                self.store_mut(rec).set_u32_raw(rec.rec, rec.pos, 0);
            }
            Shape::Held(held) => {
                let words = self.child_rec_words(held);
                let store = self.store_mut(rec);
                let child = store.claim(words);
                store.zero_fill(child);
                store.set_u32_raw(rec.rec, rec.pos, child);
                let at = DbRef {
                    store_nr: rec.store_nr,
                    rec: child,
                    pos: 8,
                };
                self.set_default_value_nullable(held, false, why, &at);
            }
            Shape::Base => {
                panic!(
                    "not implemented default {:?}",
                    self.types[tp as usize].parts
                );
            }
        }
    }

    /// The record a four-byte child pointer field names, as a VALUE: `nullref` when the
    /// holder has no record or the pointer is zero (`DbRef::or_null`, @FR-L-Null) — a zero
    /// pointer is the slot's spelling of absence and does not leave the slot.
    #[must_use]
    pub fn get_ref(&self, db: &DbRef, fld: u32) -> DbRef {
        if db.rec == 0 {
            // An absence that was reported stays so (`@FR-E-Report`).
            return if db.absence_reported() {
                DbRef::NULL_REPORTED
            } else {
                DbRef::NULL
            };
        }
        let store = self.store(db);
        let res = store.get_u32_raw(db.rec, db.pos + fld);
        DbRef {
            store_nr: db.store_nr,
            rec: res,
            pos: 8,
        }
        .or_null()
    }

    /// The 12-byte stored reference at field `fld` of `db` (`OpGetDbRef`): null when the
    /// holder has no record, and null when [`Self::reference_removed`] holds for the
    /// record it names (`@FR-H-Removed`) — the position is not a live record, whatever
    /// claim came after.
    #[must_use]
    pub fn get_db_ref(&self, db: &DbRef, fld: u32) -> DbRef {
        if db.rec == 0 {
            return DbRef::NULL;
        }
        let store = self.store(db);
        let off = db.pos + fld;
        let store_nr = store.get_u32_raw(db.rec, off) as u16;
        let rec = store.get_u32_raw(db.rec, off + 4);
        let pos = store.get_u32_raw(db.rec, off + 8);
        if self.reference_removed(store_nr, rec) {
            return DbRef::NULL;
        }
        DbRef { store_nr, rec, pos }
    }

    /// `@FR-H-Removed` — whether a stored reference to record `rec` of store `store_nr` names
    /// a removed record, and so reads null.
    #[inline]
    #[must_use]
    pub fn reference_removed(&self, store_nr: u16, rec: u32) -> bool {
        rec != 0
            && self
                .allocations
                .get(store_nr as usize)
                .is_some_and(|s| s.is_removed(rec))
    }

    /// Store `r` as the 12-byte reference at field `fld` of `db` (`OpSetDbRef`), and mark the
    /// record it names (`@FR-H-Removed`): removing that record later leaves its position
    /// behind, so this reference reads null instead of the next record claimed there.
    /// `false` when the holder has no record, for the caller to report the dropped write.
    /// `@C145` — the record the field named before is left where it is: nothing records who
    /// else names it.
    pub fn set_db_ref(&mut self, db: &DbRef, fld: u32, r: DbRef) -> bool {
        if db.rec == 0 {
            return false;
        }
        let off = db.pos + fld;
        let store = self.store_mut(db);
        store.set_u32_raw(db.rec, off, u32::from(r.store_nr));
        store.set_u32_raw(db.rec, off + 4, r.rec);
        store.set_u32_raw(db.rec, off + 8, r.pos);
        if r.rec != 0
            && let Some(target) = self.allocations.get_mut(r.store_nr as usize)
        {
            target.note_referenced(r.rec);
        }
        true
    }

    /// `@FR-H-RefHome` (`OpEvacuate`) — the store `home` names is about to be freed: when the
    /// stored reference at byte `fld` of `holder` names a record in it, that record is copied
    /// as a `tp` record into the holder's own store and the reference names the copy.  A null
    /// or removed reference, one naming another store, and a holder inside the store being
    /// freed are left as they are.  Two holders in one store that named one record name one
    /// copy, so a write through either still shows through the other.
    pub fn evacuate(&mut self, holder: &DbRef, fld: u32, home: &DbRef, tp: u16) {
        if holder.rec == 0
            || holder.store_nr == u16::MAX
            || home.store_nr == u16::MAX
            || holder.store_nr == home.store_nr
            || (holder.store_nr as usize) >= self.allocations.len()
        {
            return;
        }
        let old = self.get_db_ref(holder, fld);
        if old.rec == 0 || old.store_nr != home.store_nr {
            return;
        }
        let key = (old, holder.store_nr);
        let copy = if let Some((_, copy)) = self.evacuated.iter().find(|(k, _)| *k == key) {
            *copy
        } else {
            let copy = self.place_record_prefilled(holder, tp);
            let size = u32::from(self.size(tp));
            self.remove_claims(&copy, tp);
            self.copy_block(&old, &copy, size);
            self.copy_claims(&old, &copy, tp);
            self.evacuated.push((key, copy));
            copy
        };
        self.set_db_ref(holder, fld, copy);
    }

    #[must_use]
    #[allow(dead_code)]
    pub fn get_field(db: &DbRef, fld: u32) -> DbRef {
        DbRef {
            store_nr: db.store_nr,
            rec: db.rec,
            pos: db.pos + fld,
        }
    }

    /// `@FR-R-FlatCopy`'s emitted clause: the copy of a record that owns no heap, `N` bytes,
    /// for a site whose type the emitter read off the schema — `OpCopyRecord`'s flat path
    /// without its per-copy type lookups, and with the width a constant, so the copy is a few
    /// moves rather than a call.  `false` where that path would not have been a plain byte
    /// copy (a null end, a locked or foreign destination, a store whose shadow tags travel
    /// with its bytes, a copy the instruments trace or check), and nothing was done: the
    /// caller takes `OpCopyRecord`.  A record copied onto itself is done.
    #[inline]
    pub fn copy_flat_record<const N: usize>(&mut self, from: &DbRef, to: &DbRef) -> bool {
        if from.store_nr == u16::MAX
            || to.store_nr == u16::MAX
            || from.rec == 0
            || to.rec == 0
            || Store::is_foreign_rec(to.rec)
            || crate::keys::trace_copy()
            || self.copy_check_enabled()
        {
            return false;
        }
        let dst = &self.allocations[to.store_nr as usize];
        if dst.is_locked() || dst.shadow_armed() {
            return false;
        }
        if from != to {
            let s = vector::rec_ptr(from, &self.allocations);
            let d = vector::rec_ptr(to, &self.allocations).cast_mut();
            // SAFETY: both are records of live stores (checked non-null above), each at least
            // `N` bytes wide — the width of the type the emitter read the site's copy off —
            // and `ptr::copy` admits an overlap.
            unsafe { std::ptr::copy(s, d, N) };
        }
        true
    }

    pub fn copy_block(&mut self, from: &DbRef, to: &DbRef, len: u32) {
        if !self.store(to).write_allowed(to.rec, to.pos) {
            return;
        }
        #[cfg(feature = "op-census")]
        {
            let tap = self.store(to).tap.as_deref();
            crate::op_census::moved(tap, crate::op_census::Moved::Copy, len as usize);
            if let Some(tap) = tap {
                tap.copied_into(to.store_nr, u64::from(len));
            }
        }
        let to_at = self
            .store(to)
            .block_in_bounds(to.rec, to.pos as isize, len as isize);
        // SAFETY: `block_src` and `block_in_bounds` held each span inside its own store.
        unsafe {
            std::ptr::copy(
                self.store(from)
                    .block_src(from.rec, from.pos as isize, len as isize),
                self.store_mut(to).ptr.offset(to_at),
                len as usize,
            );
        }
        // @PLN154 — this is the return-value slide, the one untyped byte move on the
        // interpreter stack, and the tags have to travel with the bytes: the destination
        // otherwise keeps whatever its previous occupant left, and a callee that returned
        // nothing would read as a value at the caller.  A source with no shadow is real
        // heap data, so it arrives WRITTEN.
        if self.store(to).shadow_armed() {
            let at = (to.rec as isize * 8 + to.pos as isize) as usize;
            let src = (from.rec as isize * 8 + from.pos as isize) as usize;
            let tags = if self.store(from).shadow_armed() {
                self.store(from).shadow_tags(src, len as usize)
            } else {
                // Heap bytes carry no tag, and they are real data: opaque, so they match
                // whatever the destination is read as.
                self.store_mut(to)
                    .shadow_write(at, len as usize, crate::stack_verify::OPAQUE);
                Vec::new()
            };
            if tags.is_empty() {
                return;
            }
            self.store_mut(to).shadow_set_tags(at, &tags);
        }
    }
}

/// `LOFT_NO_PLAIN_FIELD_APPEND=1` routes `self.items += [x]` through the general record
/// dispatch again (BOTH backends): the first bisect step for a wrong element out of an
/// append to a struct's vector field.
fn plain_field_append_enabled() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_PLAIN_FIELD_APPEND").is_none())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Stores;

    /// `@FR-B-OutOfLine` on the runtime alone: `Tree { key: integer, left: child_rec<Tree> }`.
    /// An overwrite of a present child keeps its record NUMBER (a view of it stays valid,
    /// S1(a)); a null write releases the record, so the number fails `is_claimed_record` —
    /// the test the strict read (`ref_from_child_rec`, I1) applies to a stale number.
    #[test]
    fn a_child_write_keeps_its_record_and_a_null_write_releases_it() {
        let mut stores = Stores::new();
        let int_tp = stores.name("integer");
        let tree = stores.structure("ProbeTree", 0);
        stores.field(tree, "key", int_tp);
        let child = stores.child_rec(tree);
        stores.field(tree, "left", child);
        stores.finish();
        let (key_pos, _) = field_at(&stores, tree, "key");
        let (left_pos, _) = field_at(&stores, tree, "left");
        let host = stores.database(8);
        stores.set_default_value(tree, &host);
        let value = stores.database(8);
        stores.set_default_value(tree, &value);
        stores
            .store_mut(&value)
            .set_int(value.rec, value.pos + u32::from(key_pos), 4);
        let field = DbRef {
            pos: host.pos + u32::from(left_pos),
            ..host
        };
        stores.set_child_rec(&field, &value, tree);
        let first = stores.ref_from_child_rec(&field);
        assert_eq!(
            stores
                .store(&first)
                .get_int(first.rec, first.pos + u32::from(key_pos)),
            4
        );
        stores
            .store_mut(&value)
            .set_int(value.rec, value.pos + u32::from(key_pos), 9);
        stores.set_child_rec(&field, &value, tree);
        let second = stores.ref_from_child_rec(&field);
        assert_eq!(
            second.rec, first.rec,
            "an overwrite keeps the child's record number"
        );
        assert_eq!(
            stores
                .store(&second)
                .get_int(second.rec, second.pos + u32::from(key_pos)),
            9
        );
        stores.set_child_rec(&field, &DbRef::NULL, tree);
        assert_eq!(
            stores.ref_from_child_rec(&field),
            DbRef::NULL,
            "a null write leaves it absent"
        );
        assert!(
            !stores.store(&host).is_claimed_record(first.rec),
            "and releases the record, which a stale number then fails"
        );
    }

    /// Build `enum Shape { Words { ws: vector<text> }, Nums { ns: vector<float> } }` and
    /// answer `(enum type, Words type, Nums type)`.
    ///
    /// Two variants each holding ONE collection is the arrangement `variant_owning_field`
    /// has to tell apart: a collection field is a 4-byte handle laid down straight after the
    /// discriminant, so both land at the same byte offset and only the content type
    /// separates them.  The tests assert that collision rather than assume it.
    fn shape_enum(stores: &mut Stores) -> (u16, u16, u16) {
        let text_tp = stores.name("text");
        let float_tp = stores.name("float");
        let words_vec = stores.vector(text_tp);
        let nums_vec = stores.vector(float_tp);
        let enum_tp = stores.enumerate("ProbeShape");
        let words_tp = stores.structure("ProbeShape::Words", 1);
        stores.field(words_tp, "ws", words_vec);
        let nums_tp = stores.structure("ProbeShape::Nums", 2);
        stores.field(nums_tp, "ns", nums_vec);
        stores.value(enum_tp, "Words", words_tp);
        stores.value(enum_tp, "Nums", nums_tp);
        stores.finish();
        (enum_tp, words_tp, nums_tp)
    }

    /// The byte position and content type of one field of a built record type.
    fn field_at(stores: &Stores, tp: u16, name: &str) -> (u16, u16) {
        let (Parts::Struct(fields) | Parts::EnumValue(_, fields)) =
            &stores.types[tp as usize].parts
        else {
            panic!("'{name}' lives in a record type");
        };
        let f = fields
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("no field '{name}'"));
        (f.position, f.content)
    }

    /// loft#977 — a field written through the ENUM type resolves to the VARIANT that
    /// declares it, and the offset alone is not enough to say which.
    ///
    /// Both fields sit at the same byte offset, so an offset-keyed lookup answers the FIRST
    /// variant for both and every write lands in `Words`.  Only the content type separates
    /// them, and the second assertion is the one that fails without it.
    #[test]
    fn a_struct_enum_field_resolves_to_the_variant_that_declares_it() {
        let mut stores = Stores::new();
        let (enum_tp, words_tp, nums_tp) = shape_enum(&mut stores);

        let (ws_pos, ws_tp) = field_at(&stores, words_tp, "ws");
        let (ns_pos, ns_tp) = field_at(&stores, nums_tp, "ns");
        assert_eq!(
            ws_pos, ns_pos,
            "the two variants put their collection at the same offset — that is the point"
        );
        assert_ne!(ws_tp, ns_tp, "and they differ only in content type");

        assert_eq!(
            stores.variant_owning_field(enum_tp, ws_pos, ws_tp),
            words_tp,
            "the text collection resolves to Words"
        );
        assert_eq!(
            stores.variant_owning_field(enum_tp, ns_pos, ns_tp),
            nums_tp,
            "and the float one to Nums, not to the first variant sharing its offset"
        );
    }

    /// A field no variant declares leaves the type UNCHANGED, so the caller keeps whatever
    /// behaviour it had — the redirect may never invent a record type.
    #[test]
    fn an_unclaimed_field_leaves_the_enum_type_alone() {
        let mut stores = Stores::new();
        let (enum_tp, _, nums_tp) = shape_enum(&mut stores);
        let (ns_pos, ns_tp) = field_at(&stores, nums_tp, "ns");

        assert_eq!(
            stores.variant_owning_field(enum_tp, ns_pos + 64, ns_tp),
            enum_tp,
            "no variant has a field there"
        );
        assert_eq!(
            stores.variant_owning_field(enum_tp, ns_pos, u16::MAX),
            enum_tp,
            "no variant has a field of that type"
        );
        let plain = stores.structure("ProbePlain", -1);
        assert_eq!(
            stores.variant_owning_field(plain, 0, ns_tp),
            plain,
            "a plain struct is not an enum and is answered unchanged"
        );
    }

    /// loft#977 — the message when a record operation names a field its parent does not
    /// declare.  `field_type` answers `u16::MAX` there, and letting that reach the type
    /// table reported `index out of bounds: the len is 83 but the index is 65535`, naming
    /// neither the type nor the field.
    ///
    /// No loft program can reach this any more — the parser resolves the variant before
    /// emitting — so the guard has to be produced from here or not at all.
    #[test]
    #[should_panic(expected = "has no storage in that type")]
    fn a_field_the_parent_cannot_hold_is_named_rather_than_indexed() {
        let mut stores = Stores::new();
        let (enum_tp, _, _) = shape_enum(&mut stores);
        let rec = stores.database(8);
        // The enum type itself holds no fields at all (`Parts::Enum`).
        stores.record_new(&rec, enum_tp, 0);
    }
}
