// Copyright (c) 2024-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I70 — Database (alloc/persistence/journal/snapshot)
//! Database operations on stores
#![allow(dead_code)]

mod allocation;
pub use allocation::SLICE_UNCAPPED;
mod descriptor;
mod equality;
mod field_groups;
mod image_sound;
mod layout_parse;
#[cfg(paged_store)]
mod paged_nulls;
#[cfg(paged_store)]
pub(crate) use paged_nulls::LostNulls;
mod release;
pub use release::{Release, version_triple};
pub(crate) mod reverse;
mod upgrade;
mod upgrade_map;
pub use field_groups::{LinkedFieldGroup, LinkedFieldKind};
mod format;
pub(crate) use format::fill_display_marks;
mod io;
pub mod journal;
pub mod lazy;
mod owed;
mod rebase;
pub use rebase::StoreRebase;
#[cfg(not(feature = "wasm"))]
pub mod loft_file;
mod search;
pub mod snapshot;
/// @PLN126 — does ordered insertion leave a finished record contiguous?
/// A measurement, not a gate: see the module header for how to run it.
#[cfg(test)]
mod spans;
pub mod sql_query;
pub mod sql_source;
mod structures;
pub use structures::{BridgeArg, BridgeArgs};
mod types;

pub use allocation::{CLEAR_KEYED_VIEW, FILL_KEYED_SOURCE, timeline_summary};
pub use descriptor::{BaseKind, Iterated, LayoutDesc, LayoutField, LayoutNode};
pub use journal::Journal;
pub use types::{NamedFunction, Type};
pub use upgrade::{
    FileUpgrade, FileUpgradeJob, Fills, Pending, PendingFills, Routine, Routines, WorldPlan,
    WorldUpgrade, owed_key, routine_key,
};
pub use upgrade_map::{FieldFrom, Held, How, Pair, Refusal, UpgradeMap};

/// Store index reserved for compile-time constant data (vectors, long strings).
/// Always allocated during `State::new()`, locked before execution begins.
pub const CONST_STORE: u16 = 1;

/// Reserved store number for coroutine `DbRef` encoding (CO1.1).
/// Cannot clash with real Stores allocations (limited by `Stores::max`).
pub const COROUTINE_STORE: u16 = u16::MAX;

/// Sentinel `store_nr` for `DbRef`s that point to native coroutine generators.
/// Must not clash with any real `Stores` allocation (stores use 0..`Stores::max`).
pub const NATIVE_COROUTINE_STORE: u16 = 0xFFFD;

use crate::keys::{Content, DbRef};
use crate::store::{Store, StoreChange};
use std::collections::HashMap;
use std::fmt::{Debug, Formatter, Write as _};
use std::sync::Arc;

// the `--html` build compiles for wasm32-unknown-unknown
// WITHOUT the `wasm` feature (the feature carries wasm-bindgen
// host bridges that `--html`'s hand-rolled JS runtime does not
// provide).  That leaves `std::time::Instant` on a target with no
// time source — calling `Instant::now()` panics, and the panic
// compiles to `(unreachable)` which was the root of every
// `--html loft_start` trap.  Use Instant only on non-wasm32
// targets; wasm32 (with or without the feature) tracks time in
// milliseconds through the host bridge.
#[cfg(any(not(target_arch = "wasm32"), target_os = "wasi"))]
use std::time::Instant;

/// Type alias for a native function callable from loft bytecode.
pub type Call = fn(&mut Stores, &mut DbRef);

/// The interpreter's context, held by a store it runs on (`Stores::parallel_ctx`).  Opaque
/// to the store; unwind-safe like the context it holds, so a `State` still crosses a
/// `catch_unwind`.
pub type InterpreterCtx = std::sync::Arc<
    dyn std::any::Any + Send + Sync + std::panic::RefUnwindSafe + std::panic::UnwindSafe,
>;

/// TR1.4: snapshot of one local variable's runtime value, captured by
/// `State::static_call` for inclusion in a `StackFrame.variables` vector.
/// All fields are owned values — no raw pointers — so the snapshot is safe
/// to retain across native function boundaries.
#[derive(Debug, Clone)]
pub struct VarSnapshot {
    pub name: String,
    pub type_name: String,
    pub value: VarValueSnapshot,
    /// A parameter of the frame's function: it also lands in `StackFrame.arguments`.
    pub is_argument: bool,
}

/// Owned snapshot of a variable's typed runtime value.  Mirrors the loft
/// `ArgValue` enum so the native can populate `VarInfo.value` directly.
#[derive(Debug, Clone)]
pub enum VarValueSnapshot {
    Null,
    Bool(bool),
    Int(i32),
    Long(i64),
    Float(f64),
    Single(f32),
    Char(char),
    Text(String),
    Ref { store: i32, rec: i32, pos: i32 },
    Other(String),
}

/// The part of a declaration that the type of a slot's content does not say, for the slot a
/// document's value is read into ([`Field::range`], [`Field::nullable`], [`Field::elem_null`]).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ReadSlot {
    /// The declared range of the number, or of the elements of the list.
    pub range: Option<NumberRange>,
    /// `@FR-N-Dense` — may the value be null (bit 0), and the elements `n` levels in (bit `n`)?
    pub nulls: u16,
}

impl ReadSlot {
    fn of(f: &Field) -> ReadSlot {
        ReadSlot {
            range: f.range,
            nulls: u16::from(f.nullable) | (u16::from(f.elem_null) << 1),
        }
    }

    /// This slot for a list that is the whole of a text: null where the text is `null`.
    fn whole(self) -> ReadSlot {
        ReadSlot {
            nulls: self.nulls | 1,
            ..self
        }
    }

    /// The slot of an element of the list this slot holds.
    fn element(self) -> ReadSlot {
        ReadSlot {
            nulls: self.nulls >> 1,
            ..self
        }
    }
}

/// The numbers a declared integer type has, where its storage codes more ([`Field::range`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NumberRange {
    pub low: i64,
    pub high: i64,
    /// What a list's element of the type holds when nothing gave it a value: the wide null for a
    /// `T?`, else the type's default, 0 or the bound nearest to it (`@FR-E-Uncomp-NN`).
    pub absent: i64,
}

impl NumberRange {
    /// Whether `n` is a number of the type.
    #[must_use]
    pub fn holds(&self, n: i64) -> bool {
        self.low <= n && n <= self.high
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub name: String,
    /// Known-type number of the field's value type — needed by
    /// runtime struct-schema walkers (e.g. `n_struct_from_jsonvalue`)
    /// that iterate `Parts::Struct(_)`.
    pub content: u16,
    pub position: u16,
    /// loft#876 — the field's DECLARED default (`height: float = 1.5`), folded to a
    /// constant, or `None` when the field declares none.
    ///
    /// Only a default that folds to a literal lands here. `= mk()` / `= [1, 2]` and
    /// anything else needing a temporary is lowered parser-side into a function the
    /// CONSTRUCTION site calls, and the store layer has no evaluator to run it — so
    /// those keep applying where the constructor runs, and nowhere else. That split is
    /// the contract, not an omission ([`crate::typedef::fold_declared_default`]).
    ///
    /// Carried, never RENDERED: a default changes no width and no offset, so
    /// `layout_dump` / `LayoutDesc::render_dump` must not see it or adding `= 1.5` to a
    /// field would change the layout identity and refuse an existing store.
    /// Same reasoning as `nullable` below.
    ///
    /// Serialized as its `Content` with `None` written as `Content::Str("")`, keeping the
    /// snapshot and IR-store encoding compact for fields with no default.
    pub default: Option<Content>,
    /// Whether this field was DECLARED nullable.
    ///
    /// Not derivable from anything else here: a narrow scalar registers a
    /// distinct content type per nullability, but `text?` and `integer?` share
    /// their non-null type and spell an absent value with a SENTINEL. So the
    /// fact reaches the store only because the parser deposits it, and it is
    /// carried rather than RENDERED — `layout_dump` and `LayoutDesc::render_dump`
    /// omit it so the layout identity is unaffected.
    pub nullable: bool,
    /// `@FR-E-Eq`, @C91 — the known type a stored `reference<T>` field (`Parts::DbRef`) names,
    /// or `u16::MAX`.  The 12-byte row is shared by every reference field, so this is the
    /// only place the runtime learns what one points at: content `==` follows it
    /// (`Stores::eq_content`).  Carried like `nullable`, never RENDERED, so the @PLN97 layout
    /// identity is untouched.  Set by `typedef::fill_all` once every target has its row.
    pub target: u16,
    /// `@FR-L-Narrow-Spare` — the lowest and highest number the field's DECLARED type has, where
    /// that is less than its storage codes (`limit(0, 100)` in one byte); for a vector field the
    /// same of its elements.  What a program assigns is held to the range by the parser; a number
    /// read from a document has only this row to be held to ([`Stores::number_fits`]).  Carried
    /// like `nullable`, never RENDERED.
    pub range: Option<NumberRange>,
    /// `@FR-L-Upgrade-Null` — which elements of a collection field were DECLARED nullable: bit
    /// `n` for those `n + 1` levels in (`vector<integer?>` is 1, `vector<vector<text?>>` is 2),
    /// eight levels at most.  A collection's row does not say it, for the reason `nullable`
    /// gives.  Carried like `nullable`, never RENDERED.
    pub elem_null: u8,
    /// `@FR-L-Upgrade-Null` — whether the declared default is one the program computes
    /// (`integer = $.id * 10`), which no loader that reads page by page can write.  Carried like
    /// `nullable`, never RENDERED.
    pub computed: bool,
    pub(self) other_indexes: Vec<u16>, // For now only fields on the same record
}

impl Field {
    /// The owner of field `i`'s linked group — the member that holds the records, the one
    /// whose `other_indexes` does not start with the view marker — or `None` outside a group.
    pub(crate) fn group_owner(fields: &[Field], i: usize) -> Option<usize> {
        let others = fields[i].other_indexes();
        if others.is_empty() {
            return None;
        }
        if others.first() != Some(&u16::MAX) {
            return Some(i);
        }
        others
            .iter()
            .copied()
            .filter(|m| *m != u16::MAX)
            .map(usize::from)
            .find(|&m| fields[m].other_indexes().first() != Some(&u16::MAX))
    }

    /// Is field `i` one a record's text and its comparison go through: a field outside every
    /// linked group, or the member that owns the group's records (`@FR-Col-Group`): its first
    /// vector, which alone holds every record, or its first member where it has none.
    pub(crate) fn group_written(fields: &[Field], i: usize) -> bool {
        Self::group_owner(fields, i).is_none_or(|owner| owner == i)
    }

    /// `@FR-F-Render-Fields` (@C143) — a record renders EVERY field it declares, a null one as
    /// `null` (JSON `null` under `:j`), so `{x:3,y:null}` and `{"x":3,"y":null}` say what the
    /// record holds.  The fields left out are the ones that are not values of the record at
    /// all: the `enum` discriminator (the variant name already says it), an internal
    /// `#`-named field, the captures beside a function field, and every member of a linked group
    /// but the one that owns its records ([`Self::group_written`]).  None of them is about null.
    pub(crate) fn is_shown(fields: &[Field], i: usize) -> bool {
        let f = &fields[i];
        f.name != "enum"
            && !f.name.starts_with('#')
            && !f.name.ends_with("__closure_rec")
            && Self::group_written(fields, i)
    }

    /// @PLN11 D2a read seam — `other_indexes` is module-private; expose it
    /// `pub(crate)` so the schema materializer (`crate::ir_store`) can cache it.
    #[must_use]
    pub(crate) fn other_indexes(&self) -> &[u16] {
        &self.other_indexes
    }

    /// @PLN11 D2a — reconstruct a `Field` from cached store fields (the
    /// `pub(self)` `other_indexes` makes a direct literal impossible outside
    /// this module).
    /// The wire spelling of a declared default: `None` is written as the empty string,
    /// which is what every registration site wrote before defaults were carried, so an
    /// existing snapshot / IR store round-trips byte-identically.  A field declaring
    /// `= ""` collapses onto the same spelling, and reads back as "no declared
    /// default" — harmless, because the absent value of a non-null `text` IS the
    /// interned empty string (loft#875), so both routes answer identically.
    #[must_use]
    pub(crate) fn default_to_wire(default: Option<&Content>) -> Content {
        match default {
            Some(c) => c.clone(),
            None => Content::Str(crate::keys::Str::new("")),
        }
    }

    /// Inverse of [`Self::default_to_wire`].
    #[must_use]
    pub(crate) fn default_from_wire(c: Content) -> Option<Content> {
        match &c {
            Content::Str(s) if s.len == 0 => None,
            _ => Some(c),
        }
    }

    #[must_use]
    pub(crate) fn from_stored(
        name: String,
        content: u16,
        position: u16,
        default: Content,
        nullable: bool,
        target: u16,
        other_indexes: Vec<u16>,
    ) -> Field {
        Field {
            name,
            content,
            position,
            default: Self::default_from_wire(default),
            nullable,
            target,
            range: None,
            elem_null: 0,
            computed: false,
            other_indexes,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Parts {
    Base,                      // One of the simple base types or text.
    Struct(Vec<Field>),        // The fields of this record.
    Enum(Vec<(u16, String)>),  // Enumerate type with possible values.
    EnumValue(u8, Vec<Field>), // Enumerate value with actual value for typed structures.
    Byte(i32, bool),           // start number and nullable flag
    Short(i32, bool),          // start number and nullable flag
    Int(i32, bool), // 4-byte integer field (size(4) annotation). Null sentinel: i32::MIN.
    ShortRaw(i32, bool), // P184 Phase 4b: 2-byte narrow vector element. Direct encoding (no +1 shift). Null sentinel: i16::MIN.
    // 4-byte UNSIGNED integer slot — a type whose range is non-negative and runs past
    // `i32::MAX` (`u32`).  Stored raw by `OpSetInt4Raw`; null sentinel `u32::MAX`.
    //
    // The 4-byte twin of `ShortRaw`, and it exists for the same reason: the width alone
    // does not say how the bytes decode.  `Int` sign-extends and spends `i32::MIN` on
    // absence, which reads a `u32` at or above 2147483648 as a negative number and reads
    // this encoding's absence (`u32::MAX`) as the value -1.  Which of the two a slot uses
    // is `IntegerSpec::unsigned_wide()`, asked once in `NarrowIntKind::of`.
    IntRaw(i32, bool),
    Vector(u16),                    // The records are part of the vector
    Array(u16),                     // The array holds references for each record
    Sorted(u16, Vec<(u16, bool)>),  // Sorted vector on fields with an ascending flag
    Ordered(u16, Vec<(u16, bool)>), // Sorted array on fields with an ascending flag
    Hash(u16, Vec<u16>),            // A hash table, listing the field numbers that define its key
    Index(u16, Vec<(u16, bool)>), // An index to a table (a B+tree, `btree.rs`), listing the key fields
    Radix(u16, Vec<u16>),         // A spatial index with the listed coordinate fields as a key
    // A trie: a radix tree over ONE `text` key field, answering exact lookup, key
    // order and prefix.  Shares `radix_tree` with `Radix` and nothing above it —
    // `Radix` is geometric (Morton interleave, boxes, near/within/nearest) and none
    // of that means anything for a word, which is why `spatial` is not called `radix`
    // at the surface.  See doc/claude/plans/text-keyed-trie.md.
    //
    // ONE key, held as a `u16` rather than a `Vec<u16>`: a trie over two text fields
    // is not a thing, and encoding that in the type means no site has to check it.
    Trie(u16, u16),
    // 12-byte stored DbRef pointer (store_nr u16 padded to u32 + rec u32 + pos u32).
    // Distinct from `Vector` / `Hash` / etc. which all store a 4-byte rec pointer; this
    // variant preserves the FULL DbRef so the closure half of a fn-ref struct field can
    // round-trip through storage. No element type — DbRef bytes are opaque at this layer.
    DbRef,
    // 4-byte u32 rec-id pointing at a child record (of type `content`) co-located in the
    // SAME Store as the host record. Lifetime is exactly the host's: `copy_claims` /
    // `remove_claims` cascade automatically claim/free the child via the cascade arms
    // for this variant. Distinct from `Vector(c)` (which holds N elements with a
    // length-prefixed chunk) and `DbRef` (12B opaque pointer with no cascade). Used by
    // capturing-closure-in-struct-field codegen to co-locate the closure record in host's Store.
    ChildRec(u16),
}

impl PartialEq for Content {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Content::Long(l), Content::Long(r)) => l == r,
            (Content::Float(l), Content::Float(r)) => l == r,
            (Content::Single(l), Content::Single(r)) => l == r,
            (Content::Str(s), Content::Str(o)) => s.str() == o.str(),
            _ => false,
        }
    }
}

impl Debug for Content {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Content::Long(l) => f.write_fmt(format_args!("Long({l})"))?,
            Content::Float(v) => f.write_fmt(format_args!("Float({v})"))?,
            Content::Single(s) => f.write_fmt(format_args!("Single({s})"))?,
            Content::Str(t) => {
                f.write_char('"')?;
                f.write_str(t.str())?;
                f.write_char('"')?;
            }
        }
        Ok(())
    }
}

#[allow(clippy::struct_excessive_bools)]
/// A collection's lazy source, plus the identity it was PINNED to at bind time.
///
/// A store is a consistent image; a live source is not. Two faults in one
/// traversal reading different worlds breaks that silently.
///
/// A local file cannot be snapshotted cheaply (copying it defeats the point), so
/// the pin is its identity — length and modification time — and drift is
/// DETECTED rather than prevented: the traversal either sees one world or is told
/// it did not, matching the unreachability channel on [`Stores::lazy_errors`]. An
/// `http(s)` source carries no pin (there is nothing cheap to stat), and a database
/// source pins a connection instead, where consistency can be provided directly.
#[derive(Clone, Debug)]
pub struct LazyBinding {
    /// Where to fetch from — a local path or an `http(s)://` URL.
    pub source: String,
    /// `(len, mtime_nanos, inode)` for a local file at bind time; `None` when the
    /// source cannot be stat'ed cheaply.
    ///
    /// All three, because each alone is too coarse and that was MEASURED, not
    /// guessed: the first version pinned `(len, mtime_secs)` and failed to notice
    /// a swap between two images that were both 8192 bytes and written in the
    /// same second. Nanoseconds catch an in-place rewrite; the inode catches a
    /// rename-replace, which does not touch the new file's mtime at all.
    pub pin: Option<(u64, u64, u64)>,
    /// Whether this source's schema can serve this collection, decided once.
    pub check: SchemaCheck,
}

/// The verdict on a database schema loft does not own.
///
/// Decided on the FIRST fetch rather than at bind, because that is the first
/// moment the collection's TYPE is known — a bind takes a reference, and a
/// reference does not carry one. Still before any answer a program could
/// believe, which is the property the check exists for.
///
/// Re-decided by a rebind: a rebind is a caller saying "this is a different
/// world now", and the schema is part of that world.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SchemaCheck {
    Unchecked,
    Ok,
    /// The bind cannot be served, and this says why. Sticky for the life of the
    /// binding: nothing about the schema changes between two lookups, so
    /// re-asking would cost a round trip per fault to get the same answer.
    Refused(String),
}

/// The runtime-type-name prefix reserved for a generic's TYPE VARIABLE.
///
/// A `<T>` type parameter needs a row in the name-keyed type table so a template body
/// can be parsed at all, and that row is registered under this prefix rather than under
/// `T` — a name a user type may legitimately carry, and did: a user `enum T` reused the
/// marker's size-0 entry and divided by zero (`typedef::fill_database`).
///
/// It is a constant rather than a spelling because two sites depend on it agreeing: the
/// one that MINTS the row (`typedef::fill_database`) and the one that REFUSES to allocate
/// a record with it (`Stores::enum_parent_size`, loft#1070). A prefix that drifted between
/// them would leave the guard silently matching nothing.
pub const TYPEVAR_ROW_PREFIX: &str = "__typevar_";

/// The reports a run makes once ([`RunDiagnostics::first_report`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum RunReport {
    /// `refuse_owned_edge`: an owned edge pointing outside its store (#796).
    OwnedEdge,
    /// `remove_claims`: a text field holding a pointer past its store's end.
    StaleTextClaim,
    /// `LOFT_WATCH_STORE`: an out-of-bounds text pointer arriving in the watched store.
    WatchedOob,
    /// `LOFT_UAF`: a record copy read from a freed source store, named once per store.
    LeakNamed,
    /// `LOFT_UAF`: a record copy read from a live but reused source store, once per store.
    ReuseNamed,
    /// `LOFT_UAF_GEN`: a stale reference popped, once per code position.
    StaleGenerator,
}

/// `@PLN226` — what one run reports once, and its store timeline (`LOFT_STORES=timeline`): kept
/// in the run's `Stores` rather than in thread-locals.  `RefCell`s, not locks: the reports are
/// made from `&self` reads, and a `Stores` is used by one thread at a time (`@FR-C-Own`) — a `par`
/// worker's `Stores` is its own, as each thread's sets were.
#[derive(Default)]
pub(crate) struct RunDiagnostics {
    reported: std::cell::RefCell<std::collections::HashSet<(RunReport, u16, u32, u32)>>,
    pub(crate) timeline: std::cell::RefCell<allocation::TimelineState>,
}

impl RunDiagnostics {
    /// Whether `(what, a, b, c)` is reported for the first time this run (and mark it so).
    pub(crate) fn first_report(&self, what: RunReport, a: u16, b: u32, c: u32) -> bool {
        self.reported.borrow_mut().insert((what, a, b, c))
    }
}

/// A context's stores and the state its thread keeps beside them (`@FR-C-Own`): the vector and
/// slice walks it is running (`@FR-I-Position`, [`crate::walks`]).  The walks are the thread's,
/// not the data's, so they never sit in a [`Store`] — a worker's table holds its starter's stores
/// shared and read-only (`@FR-C-Shared`), and a table on one of them would be written by every
/// worker that walks it.  Here every context has its own: a worker's `Stores` is built with an
/// empty one, and nothing in it crosses back at the join (`@FR-C-Adopt`).  Changed through
/// `&mut`, so no lock — the C runtime keeps the same table in its context (`loft_cx.walks`).
///
/// Reads as the `Vec<Store>` it holds ([`Deref`](std::ops::Deref)), so every site that indexes,
/// grows or slices the stores is unchanged; a site that moves a vector's elements takes the
/// whole `Allocations` and hands the walks their part.
#[derive(Default)]
pub struct Allocations {
    stores: Vec<Store>,
    walks: crate::walks::WalkTable,
}

impl Allocations {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Where the walk table sits in an `Allocations` (`walks::LIVE_AT`, `LOFT_WALKS_LIVE_AT`).
    pub const WALKS_AT: usize = std::mem::offset_of!(Allocations, walks);

    /// The walks to change and the stores to read, borrowed apart.
    pub fn parts(&mut self) -> (&mut crate::walks::WalkTable, &[Store]) {
        (&mut self.walks, &self.stores)
    }

    /// The walks and the stores, both to read.
    #[must_use]
    pub fn view(&self) -> (&crate::walks::WalkTable, &[Store]) {
        (&self.walks, &self.stores)
    }

    #[must_use]
    pub(crate) fn snapshot_walks(&self) -> crate::walks::WalkTableSnapshot {
        self.walks.snapshot()
    }

    pub(crate) fn restore_walks(&mut self, snap: &crate::walks::WalkTableSnapshot) {
        self.walks.restore(snap);
    }
}

impl From<Vec<Store>> for Allocations {
    fn from(stores: Vec<Store>) -> Self {
        Self {
            stores,
            walks: crate::walks::WalkTable::new(),
        }
    }
}

impl FromIterator<Store> for Allocations {
    fn from_iter<I: IntoIterator<Item = Store>>(iter: I) -> Self {
        Self::from(iter.into_iter().collect::<Vec<Store>>())
    }
}

impl<'a> IntoIterator for &'a Allocations {
    type Item = &'a Store;
    type IntoIter = std::slice::Iter<'a, Store>;
    fn into_iter(self) -> Self::IntoIter {
        self.stores.iter()
    }
}

impl<'a> IntoIterator for &'a mut Allocations {
    type Item = &'a mut Store;
    type IntoIter = std::slice::IterMut<'a, Store>;
    fn into_iter(self) -> Self::IntoIter {
        self.stores.iter_mut()
    }
}

impl std::ops::Deref for Allocations {
    type Target = Vec<Store>;
    fn deref(&self) -> &Vec<Store> {
        &self.stores
    }
}

impl std::ops::DerefMut for Allocations {
    fn deref_mut(&mut self) -> &mut Vec<Store> {
        &mut self.stores
    }
}

/// The types whose records must not move because a collection or a stored reference anywhere in
/// the program names them by record id (`Stores::finish`).
#[derive(Debug, Clone, Default)]
pub struct ProgramLinks {
    /// What the program's process handed a library process, each with whether a collection of
    /// the type is laid out by record id (`program_layouts::given_links`).
    pub given: Vec<(u16, bool)>,
    /// What the last layout found, the given ones among them.
    pub homes: std::collections::HashSet<u16>,
}

#[allow(clippy::struct_excessive_bools)]
pub struct Stores {
    pub types: Vec<Type>,
    pub links: ProgramLinks,
    pub names: HashMap<String, u16>,
    /// @PLN165 D10 — the name the loft-literal form writes for a type whose schema name is
    /// a KEY: an instance of a generic type is keyed `Box<integer(0, 255)s1>`, which no
    /// parser reads back, and written `Box` — its template, which a literal infers from its
    /// values or takes from an annotation.  Filled from `Data` when bytecode is generated
    /// (`compile::byte_code_from`), read only by that form; not part of the schema.
    pub shown: HashMap<u16, String>,
    pub allocations: Allocations,
    /// #306 — true when slot 0 holds the interpreter's eval-stack store
    /// (set by `State::new`).  `free_named` then refuses a whole-store free
    /// of slot 0: such a ref is always a stack-allocated record
    /// (`OpCreateStack`) wrongly treated as an owned heap store, and the
    /// free would destroy every live frame.  Bare `Stores` (unit tests,
    /// tooling) and the NATIVE runtime keep `false` — there slot 0 is an
    /// ordinary heap store that must stay freeable and leak-checkable
    /// (#490/#491).  Always test via [`Stores::is_stack_store`], never a
    /// bare `store_nr == 0`.
    pub stack_store_at_zero: bool,
    /// Collections bound to a LAZY source, keyed by the collection's root
    /// `(store_nr, rec, pos)`.
    ///
    /// Per COLLECTION, not per store and not per type: `persons` and `companies`
    /// are different tables, and two collections of one type can be bound
    /// differently. A runtime-only field — configuration, not data — so `clone`
    /// resets it alongside `allocations`, and it never reaches a store image.
    ///
    /// Empty for every program that binds nothing, which is the common case: a
    /// miss consults this map only after the ordinary lookup has already failed,
    /// so an unbound collection pays one hash probe on a path that was about to
    /// return "absent" anyway.
    pub lazy_sources: HashMap<(u16, u32, u32), LazyBinding>,
    /// Why a fetch for this collection could not reach its source. Absent means healthy.
    ///
    /// A lookup cannot report this: @C80 says a value read never raises, and
    /// answering `null` would make "no such person" and "the database is
    /// unreachable" the same answer — and an UNSTABLE one, since it changes with
    /// the network. So the failure lives on a channel the value cannot carry,
    /// asked deliberately (`store_lazy_error`), the way `#errors` and
    /// `store_verify` already work.
    ///
    /// STICKY, and cleared only by `store_lazy_clear`. A later success must NOT
    /// clear it: a traversal whose first lookup could not reach the source and
    /// whose second could is MISSING data, and reporting "healthy" afterwards is
    /// the silent-wrong-answer this channel exists to prevent. Reachability now
    /// says nothing about what an earlier failure already lost — which is why an
    /// absence does not clear it either.
    ///
    /// `(count, first reason)`: the count answers "how incomplete am I", and the
    /// FIRST reason is kept because it names the original cause; later ones are
    /// usually the same failure repeating.
    pub lazy_errors: HashMap<(u16, u32, u32), (u64, String)>,
    /// The reason the paged loader last REFUSED, or `None` when it merely
    /// missed. Set by [`Stores::refuse_paged`], read and cleared by the lazy
    /// fetch (loft#802).
    ///
    /// The loaders answer `false` / `0` for both outcomes, and those are
    /// different facts: a key that is absent is a stable truth about the data, a
    /// refused shape is a permanent truth about the BINDING. Without this the
    /// lazy fetch had only the loader's `false` to go on and reported the
    /// refusal as an absence — so `store_lazy_error` said `""`, whose documented
    /// meaning is "reachable, genuinely no such key". A trie bound to a paged
    /// source then looked healthy and answered null forever.
    pub(crate) paged_refusal: Option<String>,
    /// Every `on = 4` iteration scratch a loop is still walking, beside the collection it
    /// snapshots: `(collection, scratch header)`.  Registered by the scratch builders and
    /// dropped by [`Stores::free_iteration_scratch`].
    ///
    /// A snapshot walk holds record numbers, so a record removed from the collection ahead
    /// of the cursor was still yielded — a freed record read as data (loft#1710).  The
    /// removal consults this list and zeroes the record's entry in each scratch of that
    /// collection, and `vector::step_ordered` steps over a zeroed entry, so the walk sees
    /// the collection as it is at that step (`@FR-I-For`), as a `vector` or `sorted` walk
    /// already did.  Runtime-only, like `lazy_sources`: `clone` starts it empty.
    pub(crate) live_scratches: Vec<(DbRef, DbRef)>,
    /// `@FR-Col-Inline` — the last staged entry `record_finish` copied into an inline hash, and
    /// the entry it became ([`Stores::filed`]).
    pub(crate) last_filed: Option<(DbRef, DbRef)>,
    /// `@FR-H-RefHome` — the copies [`Stores::evacuate`] made while a store is about to be
    /// freed: `((the record copied, the store it was copied into), the copy)`, so two holders
    /// in one store that named one record name one copy.  Forgotten when the copied record's
    /// store is freed, right after its evacuations.  Runtime-only: `clone` starts it empty.
    pub(crate) evacuated: Vec<((DbRef, u16), DbRef)>,
    /// @PLN196 — what the last converting `store_load` still owes: the records whose added
    /// field has a computed default, which the program's drain fills right after the call.
    /// Runtime-only:
    /// `clone` starts it empty.
    pub(crate) owed: upgrade::Owed,
    /// The record a read with computed defaults answered, until the cast around it takes it
    /// ([`Stores::take_parsed`]).
    pub(crate) parsed: Option<DbRef>,
    /// @PLN196 step 9 — the `upgrade` routine of each record type, registered by the drain's
    /// wrapper before a converting load ([`Stores::upgrade_routine`]).
    pub(crate) upgrade_routines: upgrade::Routines,
    /// @PLN133 S8 — the stores created while a lazy DRIVER is running, or
    /// `None` when none is.
    ///
    /// A raise short-circuits the dispatch loop, so the scope-exit frees the
    /// compiler emitted never run. For a program about to exit that is
    /// harmless; for a CONTAINED fault the program continues, and this is what
    /// the containment frees instead of the teardown it could not run.
    pub(crate) lazy_driver_allocs: Option<Vec<u16>>,
    #[cfg(not(feature = "wasm"))]
    pub files: Vec<Option<loft_file::LoftFile>>,
    #[cfg(feature = "wasm")]
    pub files: Vec<()>,
    pub max: u16,
    /// Monotonic high-water mark of `max` over the whole run — the **store
    /// watermark** (the peak the `LOFT_STORES=log` trace prints as `max=`).
    /// Unlike `max`, which shrinks when a top slot frees (`allocation.rs` free
    /// path), `peak` only ever grows, so it survives to the end of execution as
    /// a single readable number for in-process store-confinement assertions.
    /// Reset to 0 on a fresh runtime.
    pub peak: u16,
    /// Monotonic count of `record_new` events (a logical record: struct value,
    /// nested-struct field, collection entry, including inline records). For
    /// store-slot heap allocations, read `stores_allocated` instead.
    pub records_created: u64,
    /// Monotonic count of store-SLOT allocations (every time a `Store` goes live).
    /// A reference struct's real cost is the per-construction SCRATCH store: a local struct
    /// loop x100 → ~102 store allocs; a `vector<P>` inlines its elements → ~4 (near the scalar
    /// baseline). A `value struct` built in place allocates none. `LOFT_ALLOC_REPORT=1` prints
    /// it; the pub field is read in-process for assertions.
    pub stores_allocated: u64,
    /// The next store [`Stores::database_named`] hands out is DEFINED (`Store::defined`):
    /// set by [`Stores::database_defined`], consumed by the allocation.
    pub(crate) want_defined: bool,
    /// Leak provenance: the bytecode position of the currently-executing op,
    /// republished per-op by the interpreter's dispatch loop. `database_named` stamps it
    /// into each freshly-allocated store's `created_at` so a leaked store's allocation
    /// site (`LOFT_LEAK_SITES` → source line) is populated for EVERY allocation path, not
    /// just `OpDatabase` (which stamps `code_pos` directly in `alloc_record_at`). Zero
    /// outside interpretation (native/tooling), which resolves to "line 0" harmlessly.
    pub alloc_pc: u32,
    /// S29: bitmap of free store slots — bit `i` is set when `allocations[i]`
    /// is free and eligible for reuse.  `database_named` finds the lowest set bit below `max`
    /// and reuses that slot instead of always growing `max`.  This eliminates the LIFO-order
    /// requirement on `free()` that the old cascade-based scan imposed.
    pub free_bits: Vec<u64>,
    /// Destination for the NEXT cdylib FFI text return.  Set by
    /// `n_set_bridge_dest` (emitted right before a dest-passed cdylib text call)
    /// and `take()`n by the bridge's text path (`bridge_push_str` /
    /// `push_loft_str`): when `Some`, the foreign `LoftStr` bytes are written
    /// directly into that store record, and the
    /// bridge pushes nothing (the record IS the result).  Transient — lives only
    /// across the two adjacent `OpStaticCall`s.
    pub bridge_text_dest: Option<crate::keys::DbRef>,
    /// `@PLN206 P4` — the table as a hosted C unit reads it (`host_abi::TableView`).
    pub hosted_view: crate::host_abi::TableView,
    /// `@PLN226` — the store contexts hosted C units keep for this `Stores`
    /// (`host_abi::HostedContexts`).
    pub hosted_cx: crate::host_abi::HostedContexts,
    /// `@PLN226` — the store-lifetime detectors' records of this run (`keys::StoreChecks`).
    pub(crate) checks: crate::keys::StoreChecks,
    /// `@PLN226` — the library index of the native call in flight, set by
    /// `State::invoke_native`: the only way a `fn(&mut Stores, &mut DbRef)` handler learns
    /// WHICH binding it serves (the `#c` and native auto-dispatchers, a missing native's stub).
    pub lib_idx: u16,
    /// `@PLN226` (loft#715) — `lib_idx + 1` while a shared-library bridge call is on this
    /// `Stores`' stack, 0 otherwise: a fault raised inside one names the bridge
    /// ([`crate::call_frames::shared_bridge_label`]).
    pub in_bridge: u16,
    /// `@PLN226` (@PLN199 C2) — the interpreter running the bridge call on this `Stores`, for
    /// a compiled library's call back into it (`HostTable::call_ref`); null outside one.  Set
    /// and restored around the call by `State::invoke_native`, so a nested bridge call leaves
    /// the outer one reachable.
    /// Untyped, as the core layer names no interpreter type: the readers cast it back.
    pub host_state: *mut std::ffi::c_void,
    /// `@PLN226` (loft#2227) — the records ONE bridge call claims in its pinned argument
    /// store: armed by `extensions::claim_log_begin`, noted by the claim and resize callbacks.
    pub(crate) claim_log: Option<(u16, Vec<u32>)>,
    /// `@PLN226` — the natives this program wired, by library index (`extensions::wire_*`):
    /// shared by `Arc` with the `par` workers, which read it and never write it.  Held without
    /// naming its type (the core layer names no higher one): `extensions::wired` reads it.
    pub(crate) wired: std::sync::Arc<dyn std::any::Any + Send + Sync>,
    /// loft#715 — the bridge symbol each shared-library slot dispatches to, so a fault raised
    /// while the bridge is on the stack can NAME it (`call_frames::shared_bridge_label`).
    pub(crate) bridge_labels: std::sync::Arc<Vec<Option<String>>>,
    /// `@PLN226` — this context's index-walk hints (`btree::WalkHints`).
    pub(crate) bt_hints: crate::btree::WalkHints,
    /// `@PLN226` — a generated program's shadow call stack and lazy-driver window
    /// (`call_frames::NativeFrames`); empty for an interpreted one.
    pub frames: crate::call_frames::NativeFrames,
    /// `@PLN226` — a generated program's generator frames and fn-ref return buffers
    /// (`coroutine_host::NativeRun`), the twins of the interpreter's `State` tables.
    pub(crate) native: crate::coroutine_host::NativeRun,
    /// `@PLN226` — the crash context of the interpreter that runs on these stores
    /// (`crash_report::CrashCx`): its last op, spans and store-trace names.
    pub crash: crate::crash_report::CrashCx,
    /// `@PLN226` — a debug session's capture of the program's output (`--rpc`, `serve`): while
    /// `Some`, the `print` builtin appends here instead of writing stdout
    /// ([`Stores::print_or_host`]).  The session sets it on every state it builds
    /// (`ReplSession::new_state`); a copy of the stores, a `par` worker's included, prints.
    pub output: Option<String>,
    /// `@PLN226` — the program's engine host (`engine_host::EngineCx`): its kernel, client,
    /// build swap and sync classes.
    pub(crate) engine: crate::engine_host::EngineCx,
    /// `@PLN226` — the program's web buffers (`web_bytes::WebCx`).
    pub(crate) web: crate::web_bytes::WebCx,
    /// The files a page handed the module (`wasm_entry`), for the program's own reads while
    /// the page's run lasts; `None` outside one.
    #[cfg(host_fs)]
    pub(crate) page_files: Option<std::sync::Arc<std::collections::HashMap<String, String>>>,
    /// The `par` worker tracer's lines (`LOFT_TRACE_PAR_WORKERS`), read with the program's
    /// output by the page that runs it (`par_pool::WorkerTrace::report`).
    #[cfg(feature = "wasm")]
    pub(crate) par_trace: std::cell::RefCell<String>,
    /// `@PLN226` — this context's store instruments (`LOFT_ALLOC_TRACE`, `LOFT_OP_CENSUS`),
    /// shared with every store it makes live (`Store::tap`).
    #[cfg(feature = "op-census")]
    pub tap: std::sync::Arc<crate::store_census::Tap>,
    /// `@PLN226` (`@FR-F-Read-Ref`) — what the top-level text read in progress knows about
    /// places and references; `None` outside one.
    read_refs: Option<structures::ReadRefs>,
    /// What the declaration says of the place a document's value is being read into, beside
    /// the type of its content ([`ReadSlot`]).
    pub(crate) read_slot: ReadSlot,
    /// `@PLN226` — what this run has reported once and its store timeline ([`RunDiagnostics`]).
    pub(crate) run: RunDiagnostics,
    /// `@PLN226` — the render in progress (`format::RenderState`).
    pub(crate) render: std::cell::RefCell<format::RenderState>,
    /// per-definition DbRef into the CONST_STORE for vector
    /// constants (e.g. `pub HEIGHT_STEP_LABELS: vector<text> = […]`).
    /// Indexed by `d_nr`; a null DbRef (store_nr = u16::MAX) means
    /// that definition isn't a constant.  Populated by
    /// `compile::build_const_vectors`.  Mirrors `State.const_refs` so
    /// [`Self::const_ref_at_runtime`] resolves from any function context
    /// that only has `&mut Stores`.
    pub const_refs: Vec<DbRef>,
    /// The records of the constant store that hold a long text (`gen_text`, a text of 256
    /// bytes or more), in the order they were written — what a run image carries of that
    /// store (`ir_store::run_image_consts`).
    pub const_texts: Vec<u32>,
    /// errors from the last `json_parse()` call, read via
    /// `json_errors()`.  Cleared on every successful `json_parse`;
    /// populated with `format!("{msg} (byte {pos})")` on parse failure.
    pub last_json_errors: Vec<String>,
    /// `@FR-L-OutOfLine` — the child records a copy has claimed and not yet walked, and how
    /// deep in [`Stores::copy_claims`] the copy is: the outermost call walks them as a loop,
    /// so a chain of any length takes no stack per link.
    pub child_copies: Vec<(DbRef, DbRef, u16)>,
    pub child_copy_depth: u32,
    /// How many records with group views the copy is inside: their elements are copied at
    /// once, not left to the loop ([`Stores::copy_claims`]).
    pub copy_eager: u32,
    /// `@FR-L-OutOfLine` / `@FR-F-Render-Child` — the release twin: the child records a release
    /// has reached and not yet torn down (the child, its content type, its record), and whether a
    /// release of one is already running — that outermost one walks them as a loop.
    pub child_releases: Vec<(DbRef, u16, u32)>,
    pub child_release_depth: u32,
    /// loft#2079 — the first non-null enum FIELD the running text parse left with no value
    /// (`Stores::write_absent_value`): `record_from_text` answers null for it.
    pub parse_unfilled: Option<String>,
    /// `@FR-N-Cast?` — the running text parse is `text as T?`: a name no variant has is a value
    /// that does not fit wherever it stands, and so is a null in an enum field that has none.
    pub parse_checked: bool,
    /// The interpreter's context while it executes (`parallel::ParallelCtx`: its bytecode,
    /// native table and program), set by `State::execute()` and read back by its `par`
    /// natives.  Opaque here: the store a compiled program links never reads it.
    pub parallel_ctx: Option<InterpreterCtx>,
    /// Plan-06 PRIORITY.md spine step 8a — stack of per-call result
    /// buffers populated by `n_parallel_queue` and consumed by
    /// `n_parallel_buf_get` / drained by `n_parallel_buf_drop`.  Each
    /// `Vec<u64>` holds one row's u64-encoded worker return value per
    /// element (in input order).  A stack — not a single buffer — is
    /// needed for nested fused for-par: an inner `par()` inside an
    /// outer par body pushes its own buffer; the outer keeps its
    /// buffer underneath.
    ///
    /// Step 8b is the first parser-side consumer; until then, the
    /// only writer is the `n_parallel_queue` native fn (exercised by
    /// Rust unit tests in `tests/threading.rs`).
    pub par_buffer_stack: Vec<Vec<u64>>,
    /// Plan-06 PRIORITY.md spine step 8c — sibling stack for text-
    /// returning par workers.  `n_parallel_queue_text` populates;
    /// `n_parallel_buf_get_text` reads (cloning into `scratch` for
    /// the standard text-return convention); `n_parallel_buf_drop_text`
    /// pops.  A separate stack from `par_buffer_stack` because text
    /// results are owned `String`s, not u64-encoded primitives —
    /// keeping the per-row read path tight (no enum match per
    /// element) is worth the duplication.
    pub par_text_buffer_stack: Vec<Vec<String>>,
    /// Plan-06 PRIORITY.md spine step 8d.1 — sibling stack for
    /// reference / struct-enum-payload / vector-returning par
    /// workers.  Each entry is `(refs, adopted_store_nrs)`:
    /// - `refs` — rebased `DbRef`s in input-row order, valid in the
    ///   parent's namespace after `Stores::adopt_worker_excess` +
    ///   `rebase_walk_record` (8d.0's `run_parallel_queue_ref`).
    /// - `adopted_store_nrs` — parent-side store_nrs that the queue
    ///   adopted from worker output stores.  `n_parallel_buf_drop_ref`
    ///   frees these at the body-tail to release the worker memory.
    ///
    /// Separate from `par_buffer_stack` and `par_text_buffer_stack`
    /// because ref returns own additional state (the adopted-store
    /// list) — keeping the per-row read path tight (no enum match
    /// per element) is worth the duplication.
    pub par_ref_buffer_stack: Vec<(Vec<DbRef>, Vec<u16>)>,
    /// Plan-06 ARC.md A3 — sibling stack for narrow-primitive
    /// (1, 2, or 4-byte) returning par workers.  `n_parallel_queue_narrow`
    /// populates a flat `Vec<u8>` of `n_rows * stride` bytes (little
    /// endian, packed); `n_parallel_buf_get_narrow` reads one row,
    /// sign-extending if signed.  `n_parallel_buf_drop_narrow` pops.
    /// 8-byte ints + Float keep using `par_buffer_stack` (their bit
    /// pattern fits in `u64`).
    ///
    /// Each entry is `(bytes, stride)`: stride is 1, 2, or 4.
    pub par_narrow_buffer_stack: Vec<(Vec<u8>, u8)>,
    /// Plan-06 ARC.md A6.b — sibling stack for fn-ref-returning par
    /// workers.  Each entry is a packed `Vec<u8>` of `n_rows * 20`
    /// bytes — one fn-ref per row in Rust's reordered `DbRef` layout
    /// (8B i64 d_nr + 12B closure DbRef where DbRef is rec u32 +
    /// pos u32 + store_nr u16 + 2B padding).  Workers write each
    /// row directly via `State::execute_at_raw_to`; readers pull
    /// 20 bytes via `n_parallel_buf_get_fn` and push them onto the
    /// operand stack as a fn-ref blob.
    ///
    /// Separate from `par_buffer_stack` (8-byte rows),
    /// `par_text_buffer_stack` (Vec<String>),
    /// `par_ref_buffer_stack` ((Vec<DbRef>, Vec<u16>)), and
    /// `par_narrow_buffer_stack` ((Vec<u8>, u8)) — fn-ref returns
    /// have a fixed 20-byte stride so no per-call width field is
    /// needed.
    pub par_fn_buffer_stack: Vec<Vec<u8>>,
    /// Native fn-ref-return Queue buffer — each row is the worker's native
    /// fn-ref value `(u32 d_nr, DbRef closure)`.  The native packer
    /// (`n_parallel_queue_fn_native`) and reader (`n_parallel_buf_get_fn_native`)
    /// agree on this typed shape, so the native path needs no 20-byte byte
    /// serialization (distinct from the interpreter's `par_fn_buffer_stack`).
    pub par_fn_native_buffer_stack: Vec<Vec<(u32, DbRef)>>,
    /// The run's logger, set by `main.rs` after the State is created and shared by every
    /// worker's `Stores`; what this context counted is `log`.
    pub logger: Option<Arc<crate::logger::Logger>>,
    /// This context's counts and log handle ([`crate::logger::LogContext`]).
    pub log: crate::logger::LogContext,
    /// Set to `true` when a loft `panic()` or failed `assert` fires in production mode
    /// (where the error is logged instead of aborting).  `main.rs` checks this after
    /// execution and exits with code 1 so shell scripts can detect failure.
    pub had_fatal: bool,
    /// The source line of the native fault being raised (`@FR-E-Report`): set by an
    /// `*_at_runtime` entry on its cold path only, read and cleared by
    /// [`Stores::raise_recoverable_runtime`], so the log names the statement and each site
    /// keeps its own rate-limit budget.  0 = the running frame's line.
    pub fault_line: u32,
    /// Typed runtime error captured by the most recent fault-site opcode or
    /// native fn.  Set by callers via [`crate::runtime_error::RuntimeError`]
    /// constructors plus `had_fatal = true`, through
    /// [`Stores::raise_runtime_error`] — the one place it is stored, so
    /// `dispatch_stop` is set with it; the interpreter dispatch loop in
    /// `src/state/mod.rs::execute_argv` sees the flag after the op and breaks
    /// out of execution by setting `code_pos = u32::MAX`.  `main.rs` then
    /// renders the error through the pretty renderer.  Boxed because the slot
    /// is rarely populated and the `RuntimeError` payload (kind enum + Position
    /// String + message String) is otherwise ~96 bytes per `Stores`.
    pub runtime_error: Option<Box<crate::runtime_error::RuntimeError>>,
    /// Directory of the main source file being executed.
    /// Set by `main.rs` after parsing; used by `source_dir()` built-in.
    pub source_dir: String,
    /// @PLN196 step 9 — the release this program's stores record ([`Release`]): set by a
    /// native build from the manifest it was compiled against, else read once from the
    /// `loft.toml` above `source_dir` ([`Stores::release`]).
    pub release: std::sync::OnceLock<Release>,
    /// #255 / @PLN9: when true, a *relative* program-supplied file path
    /// re-homes against `source_dir` (the program's own directory) instead of
    /// the process cwd.  Absolute paths are never touched.  Parse-time config:
    /// the default (set in `Stores::new`), overridable per-program by the
    /// `#cwd` directive and per-invocation by the `LOFT_PATHS` env var.  Read by
    /// `resolve_path`, the single home every file-op site routes through.
    pub program_relative: bool,
    /// FY.1: When true, the interpreter loop yields back to the caller.
    /// Set by `gl_swap_buffers` in WASM mode; cleared by `Game::resume_frame`.
    pub frame_yield: bool,
    /// `@FR-R-DispatchStop` — the interpreter's lean dispatch loop tests THIS after every op
    /// instead of each rare event that ends it: a runtime error ([`Stores::raise_runtime_error`]),
    /// a frame yield or a `par` worker's fatal (`State::invoke_native` after a native returns,
    /// the `parallel` block after its join), a debugger or profiler arming (`enable_debug`,
    /// `arm_profiler`).  A cache, never the truth: the loop's cold path re-derives it from the
    /// events themselves, so a nested loop never clears one its caller still needs.
    pub dispatch_stop: std::sync::atomic::AtomicBool,
    /// `@FR-H-SwapIn` — per type number, whether its tree keeps every pointer as a record
    /// number inside its own store: `0` not asked yet, `1` yes, `2` no.  The schema does not
    /// change once a program runs, so the answer is computed once per type.
    pub(crate) swap_safe_types: Vec<u8>,
    /// When true, `free_named` overwrites the freed store's buffer with a
    /// poison pattern (`0xDEADBEEF` i32 words) so subsequent reads through a
    /// stale DbRef hit recognisable garbage instead of whatever bytes the
    /// allocator leaves.  Enabled by `LOFT_LOG=poison_free` via
    /// `execute_log_impl` (or anywhere else that wires it).
    pub poison_free: bool,
    /// When true, `database_named`'s slot allocator skips `find_free_slot`
    /// and always pushes a new store at the end of `allocations`.  Set on
    /// workers spawned by `run_parallel_queue_ref` so each worker-created
    /// Result record lands at an index ≥ `parent_store_count`, where
    /// `adopt_worker_excess` can move it into the parent's namespace.
    /// Without this flag, workers reuse their own freed slots — each
    /// `transform()` call's local Result store gets freed at fn return and
    /// the next call picks the same slot, so the per-row `DbRef`s collected
    /// in the batch end up aliasing the LAST call's data.  Other dispatch
    /// paths (`run_parallel_direct` / `_text` / `_int` / `_discard` /
    /// `run_parallel_ref` consumed by `parallel_execute_and_collect`) leave
    /// this `false` because they don't rely on adoption — `copy_from_worker`
    /// reads through the graft swap regardless of slot reuse.
    pub disable_slot_reuse: bool,
    /// The store table's ceiling: a store numbered at or past it is the "store table
    /// exhausted" refusal.  65535 (the null sentinel) unless a test LOWERED it
    /// (`LOFT_STORE_LIMIT`, `// @STORE_LIMIT:`), so a guard crosses it in a few hundred
    /// evaluations instead of 65535.
    pub store_limit: u16,
    /// `LOFT_UAF` use-after-free detector: slots freed by the CURRENT op
    /// (`free_named` pushes; the dispatch loop drains + scans after the op).
    /// Always empty when the detector is off.  See `keys::uaf_check_enabled`.
    pub uaf_freed_this_op: Vec<u16>,
    /// Plan-06 ARC.md A2 — shared atomic dispenser of parent-namespace
    /// slot indices for `run_parallel_queue_ref` workers.  When
    /// `disable_slot_reuse == true` AND this is `Some`, every
    /// `database_named` call in worker context dispenses a unique index
    /// from the shared atomic counter, extends the worker's own
    /// `allocations` vec to that index, and records the index in
    /// `worker_allocated_indices`.  After thread join the dispatcher
    /// grows parent's `allocations` to fit and swaps each recorded
    /// slot back into parent at the recorded index.
    ///
    /// Replaces the 8d.3 fixed-range design (`worker_slot_offset` /
    /// `worker_slot_limit` + 16-slot cap) which panicked on workers
    /// that allocated more than `SLOTS_PER_THREAD` stores.  Per-thread
    /// indices remain disjoint because the atomic dispenses globally
    /// unique values; growth is unbounded.
    pub worker_slot_dispenser: Option<Arc<std::sync::atomic::AtomicU16>>,
    /// ARC.md A2 — per-worker list of parent-namespace indices the
    /// worker allocated via the shared dispenser.  The dispatcher
    /// iterates this Vec to swap each worker-owned slot back into
    /// parent at the recorded index after thread join (replacing
    /// 8d.3's `[off, off+SLOTS_PER_THREAD)` linear scan).
    pub worker_allocated_indices: Vec<u16>,
    /// When true, assert() reports results (pass/fail) to `assert_results`
    /// instead of panicking on failure.  Used by the WASM playground.
    pub report_asserts: bool,
    /// Structured assert results: (passed, message, file, line).
    pub assert_results: Vec<(bool, String, String, u32)>,
    /// Script-level arguments (set by the CLI after parsing its own flags).
    /// When non-empty, `os_arguments()` returns these instead of raw `std::env::args`.
    pub user_args: Vec<String>,
    /// `@FR-R-DecodeView` — the byte frame the running decode region's spans read: set by a
    /// region's root for the length of its call, null outside one.
    pub dv_frame: DbRef,
    /// Monotonic timestamp captured at `Stores::new()`.  Used by `ticks()` to return
    /// microseconds elapsed since program start; cloned into worker Stores unchanged so
    /// all threads share the same reference point.
    #[cfg(any(not(target_arch = "wasm32"), target_os = "wasi"))]
    pub start_time: Instant,
    /// Under any wasm32 target (both the `wasm` feature's host-bridge
    /// build and the `--html` no-feature build): milliseconds since
    /// Unix epoch at program start.  `n_ticks` uses this plus the
    /// host-imported `time_ticks` to compute elapsed time without
    /// `std::time::Instant`.  Instant is unavailable on wasm32 (for
    /// either feature variant), so we snapshot elapsed ms here.
    #[cfg(all(target_arch = "wasm32", not(target_os = "wasi")))]
    pub start_time_ms: i64,
    /// TR1.3: snapshot of (`fn_name`, file, line) for each call frame.
    /// Populated by `State::static_call` when `n_stack_trace` is invoked.
    pub call_stack_snapshot: Vec<(String, String, u32)>,
    /// TR1.4: per-frame variable snapshot.  Outer Vec is parallel to
    /// `call_stack_snapshot` (one entry per frame); inner Vec is the live
    /// variables in that frame as `(name, type_name, ArgValueSnapshot)`.
    /// Populated alongside `call_stack_snapshot` in `State::static_call`.
    pub variables_snapshot: Vec<Vec<VarSnapshot>>,
    /// Native-code closure store. Maps lambda d_nr → closure DbRef.
    /// Set by `OpStoreClosure` (native) immediately before calling the lambda;
    /// read by `OpGetClosure` in the match-dispatch arm.
    pub closure_map: HashMap<u32, DbRef>,
    /// Shared `JsonValue::JNull` sentinel record for `n_field` / `n_item`
    /// fallback paths.  Lazily allocated on first use (after JsonValue's
    /// `known_type` has been registered), kept for the process lifetime —
    /// its containing store is flagged `free = false` so `check_store_leaks`
    /// ignores it.
    pub jnull_sentinel: Option<DbRef>,
}

impl Default for Stores {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for Stores {
    /// Clone the type-schema portion of a `Stores`.
    /// Runtime-only fields (`allocations`, `files`, `parallel_ctx`)
    /// are reset to empty/None because they are only valid during execution.
    fn clone(&self) -> Self {
        Self {
            types: self.types.clone(),
            links: self.links.clone(),
            names: self.names.clone(),
            shown: self.shown.clone(),
            allocations: Allocations::new(),
            stack_store_at_zero: self.stack_store_at_zero,
            lazy_sources: HashMap::new(),
            lazy_errors: HashMap::new(),
            paged_refusal: None,
            live_scratches: Vec::new(),
            last_filed: None,
            evacuated: Vec::new(),
            owed: upgrade::Owed::default(),
            parsed: None,
            upgrade_routines: self.upgrade_routines.clone(),
            lazy_driver_allocs: None,
            files: Vec::new(),
            max: self.max,
            peak: 0,
            records_created: 0,
            stores_allocated: 0,
            want_defined: false,
            alloc_pc: 0,
            free_bits: Vec::new(),
            bridge_text_dest: None,
            hosted_view: crate::host_abi::TableView::default(),
            hosted_cx: crate::host_abi::HostedContexts::default(),
            checks: crate::keys::StoreChecks::default(),
            lib_idx: 0,
            in_bridge: 0,
            host_state: std::ptr::null_mut(),
            claim_log: None,
            read_refs: None,
            read_slot: ReadSlot::default(),
            wired: self.wired.clone(),
            bridge_labels: self.bridge_labels.clone(),
            bt_hints: crate::btree::WalkHints::default(),
            frames: crate::call_frames::NativeFrames::default(),
            native: crate::coroutine_host::NativeRun::default(),
            crash: crate::crash_report::CrashCx::default(),
            output: None,
            engine: crate::engine_host::EngineCx::default(),
            web: crate::web_bytes::WebCx::default(),
            #[cfg(host_fs)]
            page_files: None,
            #[cfg(feature = "wasm")]
            par_trace: std::cell::RefCell::default(),
            #[cfg(feature = "op-census")]
            tap: std::sync::Arc::new(self.tap.child()),
            run: RunDiagnostics::default(),
            render: std::cell::RefCell::default(),
            const_refs: Vec::new(),
            const_texts: Vec::new(),
            last_json_errors: Vec::new(),
            child_copies: Vec::new(),
            copy_eager: 0,
            child_copy_depth: 0,
            child_releases: Vec::new(),
            child_release_depth: 0,
            parse_unfilled: None,
            parse_checked: false,
            parallel_ctx: None,
            par_buffer_stack: Vec::new(),
            par_text_buffer_stack: Vec::new(),
            par_ref_buffer_stack: Vec::new(),
            par_narrow_buffer_stack: Vec::new(),
            par_fn_buffer_stack: Vec::new(),
            par_fn_native_buffer_stack: Vec::new(),
            logger: self.logger.clone(),
            log: self.log.for_worker(),
            had_fatal: false,
            fault_line: 0,
            runtime_error: None,
            dispatch_stop: std::sync::atomic::AtomicBool::new(false),
            swap_safe_types: Vec::new(),
            // #255: `source_dir` is parse-time CONFIG (the main source file's
            // directory), not runtime state — it must survive `clone()` so the
            // `source_dir()` builtin works after the test runner / native paths
            // rebuild a fresh `State` from a cloned schema db.  Resetting it to
            // empty here left source-relative asset resolution broken in those
            // contexts.
            source_dir: self.source_dir.clone(),
            release: self.release.clone(),
            // #255: parse-time config like source_dir — preserve across clone so
            // the path mode survives the per-test-function State rebuild.
            program_relative: self.program_relative,
            frame_yield: false,
            poison_free: self.poison_free,
            disable_slot_reuse: self.disable_slot_reuse,
            store_limit: self.store_limit,
            uaf_freed_this_op: Vec::new(),
            worker_slot_dispenser: None,
            worker_allocated_indices: Vec::new(),
            report_asserts: false,
            assert_results: Vec::new(),
            user_args: self.user_args.clone(),
            dv_frame: DbRef::NULL,
            #[cfg(any(not(target_arch = "wasm32"), target_os = "wasi"))]
            start_time: self.start_time,
            #[cfg(all(target_arch = "wasm32", not(target_os = "wasi")))]
            start_time_ms: self.start_time_ms,
            call_stack_snapshot: Vec::new(),
            variables_snapshot: Vec::new(),
            closure_map: HashMap::new(),
            jnull_sentinel: None,
        }
    }
}

// Safety: `Content::Str` raw pointers in type metadata point into parse-time
// source strings that live for the program duration and are never mutated.
// Workers only read this metadata.  `Store` is already `unsafe impl Send`.
// `Sync` is additionally required so that `OnceLock<(Data, Stores)>` can be
// used as a process-wide static; the same invariant (read-only after parse)
// makes concurrent shared access safe.
unsafe impl Send for Stores {}
unsafe impl Sync for Stores {}

/// Type-level proof that a [`Stores`] was produced by
/// [`Stores::clone_for_light_worker`] and belongs to exactly one worker thread.
///
/// `WorkerStores` is `Send` (movable to a worker thread) but intentionally not
/// `Sync` (cannot be shared across threads).  The `PhantomData<*mut ()>` field
/// suppresses the auto-derived `Sync` implementation; the explicit `Send`
/// implementation restores send-ability.  This ensures that passing a worker
/// snapshot to `State::new_worker` at the call site is a compile-time guarantee
/// rather than a runtime convention.
pub struct WorkerStores {
    pub(crate) stores: Stores,
    _not_sync: std::marker::PhantomData<*mut ()>,
}

// SAFETY: each worker thread receives exclusive ownership of its WorkerStores.
// The inner Stores is a locked snapshot of main-thread data; workers never
// access the main thread's mutable state through this value.
unsafe impl Send for WorkerStores {}

impl WorkerStores {
    pub(crate) fn new(stores: Stores) -> Self {
        WorkerStores {
            stores,
            _not_sync: std::marker::PhantomData,
        }
    }
}

impl std::ops::Deref for WorkerStores {
    type Target = Stores;
    fn deref(&self) -> &Stores {
        &self.stores
    }
}

impl std::ops::DerefMut for WorkerStores {
    fn deref_mut(&mut self) -> &mut Stores {
        &mut self.stores
    }
}

/// Marker telling the parent which slot in this worker's
/// `WorkerStores.allocations` to extract after join.
///
/// The output slot is a regular `Store` inside the worker's allocations
/// table, written via ordinary `OpSet*` opcodes addressed by a normal
/// `DbRef`.  After the worker thread joins, the parent calls
/// `WorkerStores::take_slot(slot.store_nr)` to extract the inner Store
/// and `Stores::adopt_store(store)` to install it into the parent's
/// allocations.
///
/// Just a `u16`; no Drop logic.  The worker's `WorkerStores` owns the
/// underlying Store until `take_slot` extracts it.  If the worker
/// panics, the `WorkerStores` is dropped and the slot's Store is
/// freed via `Store::Drop`.
#[derive(Debug, Clone, Copy)]
pub struct WorkerOutputSlot {
    pub store_nr: u16,
}

impl WorkerStores {
    /// Append a fresh empty Store to `allocations` and return the
    /// new slot's index as a `WorkerOutputSlot` marker.
    ///
    /// Called by the parallel dispatcher right after `clone_for_light_worker`,
    /// before handing the `WorkerStores` to the worker thread.  The
    /// worker writes its result into the slot via ordinary `OpSet*`
    /// opcodes addressed by a `DbRef { store_nr: slot.store_nr, .. }`.
    ///
    /// `slot_words` is the requested capacity in 8-byte words; the
    /// minimum is one word so the underlying allocator never sees zero.
    pub fn add_output_slot(&mut self, slot_words: u32) -> WorkerOutputSlot {
        let store_nr = self.stores.allocations.len() as u16;
        let mut store = Store::new(slot_words.max(1));
        // Worker output slots are writable (free=true→false handled by
        // the worker's first claim).  Mark non-free so debug invariants
        // don't think this is a freed slot.
        store.live = true;
        self.stores.allocations.push(store);
        if store_nr >= self.stores.max {
            self.stores.max = store_nr + 1;
        }
        WorkerOutputSlot { store_nr }
    }

    /// Move the inner `Store` out of the slot, replacing it with a
    /// freed sentinel so the worker's `Drop` is a no-op for the
    /// extracted slot.
    ///
    /// Called by the parent thread after the worker joins.  The
    /// returned `Store` retains its bytes — installation into the
    /// parent's allocations table happens via `Stores::adopt_store`.
    ///
    /// # Panics
    /// Panics if `slot_nr` is out of range or has already been taken
    /// (sentinel-replaced) — both indicate dispatcher bugs.
    pub fn take_slot(&mut self, slot_nr: u16) -> Store {
        let pos = slot_nr as usize;
        assert!(
            pos < self.stores.allocations.len(),
            "take_slot: slot {slot_nr} out of range",
        );
        crate::store::refuse_stack_buffer(self.stores.allocations[pos].stack_buffer, "take_slot");
        let sentinel = crate::store::Store::new_freed_sentinel();
        std::mem::replace(&mut self.stores.allocations[pos], sentinel)
    }

    /// Extract every worker-allocated Store (those at index ≥
    /// `parent_store_count`) for adoption by the parent.  Returns
    /// `(worker_local_store_nr, Store)` pairs in ascending store_nr order.
    ///
    /// Each returned slot is sentinel-replaced in the worker's
    /// allocations table, so the worker's `Drop` won't double-free
    /// adopted stores.  Slots that were freed by the worker during
    /// execution (free=true) are skipped.
    ///
    /// `parent_store_count` is the number of stores the parent had
    /// before the worker ran — these are clones of parent stores
    /// (the worker only read them) and must NOT be adopted.
    ///
    /// Used by the parent's stitch logic in conjunction with
    /// `Stores::adopt_store` and the `StoreRebase` rebase map (see
    /// `src/parallel.rs::StoreRebase`).
    pub fn take_all_owned(&mut self, parent_store_count: u16) -> Vec<(u16, Store)> {
        let mut out = Vec::new();
        for (nr, slot) in self
            .stores
            .allocations
            .iter_mut()
            .enumerate()
            .skip(parent_store_count as usize)
        {
            if !slot.live {
                continue;
            }
            let s = std::mem::replace(slot, crate::store::Store::new_freed_sentinel());
            out.push((nr as u16, s));
        }
        out
    }
}

/// A snapshot of the execution heap for the reverse-step ring: a writable deep
/// byte-copy of every store allocation, plus the store-table registers a step can move.  Built
/// by [`Stores::snapshot_heap`] and re-applied by [`Stores::restore_heap`]; correct by
/// construction (a byte copy, restored by copying back).
pub struct HeapSnapshot {
    allocations: Vec<Store>,
    stack_store_at_zero: bool,
    max: u16,
}

impl std::fmt::Debug for HeapSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HeapSnapshot({} stores)", self.allocations.len())
    }
}

impl Stores {
    /// Attach the run's logger — the ONE place a run does, so a production logger is also
    /// recorded where a refusal inside a single `Store` can reach it
    /// ([`crate::runtime_error::register_run_logger`]).
    pub fn set_logger(&mut self, logger: crate::logger::Logger) {
        let logger = Arc::new(logger);
        crate::runtime_error::register_run_logger(&logger);
        self.logger = Some(logger);
    }

    /// Whether this is a production run: a failed check or a panic is logged and the program
    /// goes on (@C66).
    #[must_use]
    pub fn in_production(&self) -> bool {
        self.logger.as_ref().is_some_and(|l| l.is_production())
    }

    /// Log a record from this context; without a logger, nothing.
    pub fn log(&mut self, sev: crate::logger::Severity, file: &str, line: u32, msg: &str) {
        if let Some(logger) = &self.logger {
            logger.log(&mut self.log, sev, file, line, msg);
        }
    }

    /// Whether a record of `sev` from `file` would be written; without a logger, none is.
    #[must_use]
    pub fn log_on(&self, sev: crate::logger::Severity, file: &str) -> bool {
        self.logger.as_ref().is_some_and(|l| l.enabled(sev, file))
    }

    /// Log a runtime fault from this context ([`crate::logger::Logger::log_runtime_kind`]).
    pub fn log_fault(
        &mut self,
        kind: &crate::runtime_error::RuntimeErrorKind,
        position: Option<&crate::lexer::Position>,
    ) {
        if let Some(logger) = &self.logger {
            logger.log_runtime_kind(&mut self.log, kind, position);
        }
    }

    /// Grow `allocations` to `high_water` slots (the `par` dispenser's
    /// one-past-last index) so every worker-allocated slot has a parent slot to
    /// swap into.  Paired with [`Self::swap_in_worker_slots`]; together they own
    /// the `par` worker-slot swap-back.
    pub(crate) fn grow_allocations_to(&mut self, high_water: usize) {
        while self.allocations.len() < high_water {
            self.allocations.push(crate::store::Store::new(100));
        }
    }

    /// H8 — swap each store slot `worker` allocated (`worker_allocated_indices`)
    /// into this parent by index, after a `par` worker batch joins.
    ///
    /// Store isolation — the load-bearing `par` memory-safety invariant — holds
    /// for ONE reason expressed HERE: each worker lists ONLY the slots it itself
    /// allocated, and the bounds guard skips out-of-range indices, so no two
    /// threads' slots ever alias through this swap.  Call [`Self::grow_allocations_to`]
    /// the dispenser high-water mark first, so every listed slot has a parent home.
    pub(crate) fn swap_in_worker_slots(&mut self, worker: &mut Stores) {
        for &slot_nr in &worker.worker_allocated_indices {
            let i = slot_nr as usize;
            if i < worker.allocations.len() && i < self.allocations.len() {
                std::mem::swap(&mut self.allocations[i], &mut worker.allocations[i]);
            }
        }
    }

    /// @PLN16.J — begin recording structural changes (claims / frees) on every heap
    /// store, for the debugger's edit journal.  Off by default (one branch on the cold
    /// alloc paths); turn on only for the duration of an edit, then drain with
    /// [`take_journal`](Self::take_journal).
    pub fn start_recording(&mut self) {
        for store in &mut self.allocations {
            store.start_recording();
        }
    }

    /// @PLN16.J — stop recording and drain every store's buffered changes into one
    /// `Journal`, tagging each with its `store_nr`.  An `Insert`'s `after` bytes are
    /// read from the store now (flush); a `Free`'s `before` was snapshotted at delete
    /// time.  The journal is ready to `apply` (cross-store / redo) or `revert` (undo).
    ///
    /// # Errors
    /// Returns the I/O error if writing the journal's blob fails.
    pub fn take_journal(&mut self) -> std::io::Result<Journal> {
        let mut journal = Journal::create()?;
        for sn in 0..self.allocations.len() {
            let Some(changes) = self.allocations[sn].take_recording() else {
                continue;
            };
            for change in changes {
                match change {
                    StoreChange::Insert { pos, size } => {
                        journal.record_insert(self, sn as u16, pos, size)?;
                    }
                    StoreChange::Free { pos, before } => {
                        journal.record_free(sn as u16, pos, &before)?;
                    }
                }
            }
        }
        Ok(journal)
    }

    /// Snapshot the execution heap for the reverse-step ring: a writable deep
    /// byte-copy of every store allocation plus the store-table registers execution mutates
    /// (`max`, `stack_store_at_zero`).  Returns `None` when a durable (file-backed) store is
    /// live — its on-disk state cannot be reversed, so RX refuses to snapshot it (an honest
    /// boundary; a normal debug session has only in-memory stores).  Compile-time schema
    /// (`types`, `names`) and cosmetic counters (`peak`, `records_created`) are execution-
    /// invariant / non-value, so they are not captured.
    #[must_use]
    pub fn snapshot_heap(&self) -> Option<HeapSnapshot> {
        if self.allocations.iter().any(Store::is_file_backed) {
            return None;
        }
        Some(HeapSnapshot {
            allocations: self.allocations.iter().map(Store::snapshot_copy).collect(),
            stack_store_at_zero: self.stack_store_at_zero,
            max: self.max,
        })
    }

    /// `@PLN206 P4d` — a whole second world for `LOFT_HOSTED_VERIFY`: the schema
    /// ([`Clone`]), a writable copy of every store, and the table's bookkeeping a call reads —
    /// the free-slot bitmap, the store counter, the constants — so a call run on the copy makes
    /// the stores the same call makes on `self`.  `None` with a file-backed store live, which no
    /// copy can stand for (as [`snapshot_heap`](Self::snapshot_heap) refuses).
    #[must_use]
    pub fn world_copy(&self) -> Option<Stores> {
        if self.allocations.iter().any(Store::is_file_backed) {
            return None;
        }
        let mut w = self.clone();
        w.allocations = self.allocations.iter().map(Store::exact_copy).collect();
        w.free_bits.clone_from(&self.free_bits);
        w.stores_allocated = self.stores_allocated;
        w.peak = self.peak;
        w.records_created = self.records_created;
        w.const_refs.clone_from(&self.const_refs);
        w.const_texts.clone_from(&self.const_texts);
        w.evacuated.clone_from(&self.evacuated);
        w.alloc_pc = self.alloc_pc;
        Some(w)
    }

    /// Restore a [`snapshot_heap`](Self::snapshot_heap): replace the live
    /// allocations with fresh writable copies of the snapshot's bytes (the old ones drop +
    /// free), so the heap is byte-identical to when the snapshot was taken.  The snapshot is
    /// left intact (copied, not moved) so the ring entry survives.
    pub fn restore_heap(&mut self, snap: &HeapSnapshot) {
        self.allocations = snap.allocations.iter().map(Store::snapshot_copy).collect();
        self.stack_store_at_zero = snap.stack_store_at_zero;
        self.max = snap.max;
    }

    /// **The materialize chokepoint**: give the value rooted at `value` (of type
    /// `tp`) its own home in `dest_store`, and return the stable [`DbRef`] that
    /// store now owns.
    ///
    /// This is the one primitive a store-resident binding environment writes
    /// through: a bind materializes its result here, and every later observe
    /// reads the returned ref.  The copy is a **deep, by-value** copy — nested
    /// structs, vectors, collections and text are re-allocated inside
    /// `dest_store`, so the result shares nothing with `value` and survives the
    /// source being mutated or freed (loft value semantics: `b = a` copies).
    ///
    /// It reuses the deep-copy walk `OpCopyRecord` runs
    /// ([`copy_block`](Self::copy_block) + [`copy_claims`](Self::copy_claims)),
    /// which already handles every container kind and copies **across** stores.
    /// That is why a value spanning several stores needs no store-number
    /// rebasing: `copy_claims` allocates each sub-record freshly in `dest_store`
    /// rather than re-pointing at the source's.
    ///
    /// A null / empty source (`store_nr == u16::MAX`, or record 0) materializes
    /// as null — a faulting bind records no value.
    ///
    /// # Panics
    /// Panics if `dest_store` is not a live store in this table.
    pub fn materialize(&mut self, value: &DbRef, tp: u16, dest_store: u16) -> DbRef {
        if value.store_nr == u16::MAX || value.rec == 0 || tp == u16::MAX {
            return self.null();
        }
        assert!(
            (dest_store as usize) < self.allocations.len()
                && self.allocations[dest_store as usize].live,
            "materialize: destination store #{dest_store} is not live"
        );
        // Byte size of the record, then the word count a record needs: one
        // header word plus the payload (the `claim(1 + size.div_ceil(8))` shape
        // the collection deep-copies use).
        let size = u32::from(self.size(tp));
        let rec = self.allocations[dest_store as usize].claim(1 + size.div_ceil(8));
        let to = DbRef {
            store_nr: dest_store,
            rec,
            pos: 8,
        };
        // The block copy overwrites the whole payload (so a reused free block
        // leaves no garbage behind), and `copy_claims` then re-homes every
        // nested allocation the raw bytes still point at in the source.
        self.copy_block(value, &to, size);
        self.copy_claims(value, &to, tp);
        to
    }

    /// Move a `Store` OUT of this table, leaving a freed sentinel behind, so it
    /// outlives the `Stores` it was running in.  The inverse of
    /// [`adopt_store`](Self::adopt_store), and the pair that lets the REPL's
    /// session store survive a throwaway per-eval `State`: adopt it for the run,
    /// take it back out afterwards.
    ///
    /// The returned `Store` keeps its bytes — no copy, no claim translation.
    ///
    /// # Panics
    /// Panics if `slot_nr` is out of range.
    pub fn take_store(&mut self, slot_nr: u16) -> Store {
        let pos = slot_nr as usize;
        assert!(
            pos < self.allocations.len(),
            "take_store: slot {slot_nr} out of range"
        );
        crate::store::refuse_stack_buffer(self.allocations[pos].stack_buffer, "take_store");
        let sentinel = crate::store::Store::new_freed_sentinel();
        std::mem::replace(&mut self.allocations[pos], sentinel)
    }

    /// Install an externally-allocated `Store` into this `Stores`'
    /// allocations table.  Returns the parent-side `store_nr`.
    ///
    /// The `print` builtin: into the debug session's capture when it captures
    /// ([`Self::output`]), else the host's stdout.  The stdlib's `print` template calls this, so
    /// neither the interpreter nor a generated program names the debug server that captures.
    pub fn print_or_host(&mut self, text: &str) {
        match self.output.as_mut() {
            Some(out) => out.push_str(text),
            None => crate::host_print::host_print(text),
        }
    }

    /// `LOFT_VERIFY_STACK`: did a record of a live store move since the last drain?  Asked
    /// after every op, so it is a scan of flags with no allocation.
    #[must_use]
    pub fn any_relocation(&self) -> bool {
        self.allocations.iter().any(|s| !s.relocated.is_empty())
    }

    /// `LOFT_VERIFY_STACK`: take the records that moved since the last drain, from every store.
    #[must_use]
    pub fn take_relocations(&mut self) -> Vec<crate::stack_verify::Relocation> {
        let mut moved = Vec::new();
        for s in &mut self.allocations {
            let nr = s.store_nr;
            moved.extend(s.relocated.drain(..).map(|(old, new)| (nr, old, new)));
        }
        moved
    }

    /// Used by the parent thread after `WorkerStores::take_slot`
    /// extracts a worker's output slot.  The `Store` keeps its bytes
    /// — no memcpy, no claim translation.  Phase 2's rebase walk
    /// rewrites cross-store DbRefs after every worker's slot is
    /// adopted.
    ///
    /// Reuses a free slot if one is available below `max`; otherwise
    /// pushes a new slot at the end.
    pub fn adopt_store(&mut self, mut store: Store) -> u16 {
        // Registration makes the store LIVE in both homes of that fact:
        // the slot's free **bit** (cleared below) and the store's own
        // `live` **flag** — `Store::new`/`Store::open` construct with
        // `live: false` until the database layer registers the slot, and
        // armed-build `validate()` asserts `store.live`.
        store.live = true;
        // The adopter's instruments from here on (`@FR-C-Boundary`).
        #[cfg(feature = "op-census")]
        {
            store.tap = Some(self.tap.clone());
        }
        // Inline the free-slot scan rather than calling allocation.rs's
        // private `find_free_slot` — keeping mod.rs from depending on
        // that private helper avoids cross-file plumbing for one
        // 5-line scan.
        let mut chosen: Option<u16> = None;
        for (wi, &word) in self.free_bits.iter().enumerate() {
            if word != 0 {
                let bit = word.trailing_zeros() as u16;
                let slot = wi as u16 * 64 + bit;
                if slot < self.max {
                    chosen = Some(slot);
                    break;
                }
            }
        }
        // With no reusable slot BELOW the watermark, take the one AT it — every
        // index from `max` up is unused by definition, so a slot the table
        // already holds there is free to overwrite.  Pushing instead (what this
        // did) grows `allocations` by one on every adoption that finds nothing
        // below `max`, because the Vec never shrinks while `max` does: a
        // borrow-and-release pair — @PLN119's call arena, once per placed call —
        // then walked the table upward forever, and under `LOFT_STRICT_STORES`
        // (which keeps `max` trimmed by never recycling) it exhausted all 65535
        // slots.  Same rule as `database_named`'s `find_free_slot`: reuse below
        // the watermark, else take the watermark, else grow.
        let store_nr = chosen.unwrap_or(self.max);
        if (store_nr as usize) < self.allocations.len() {
            self.allocations[store_nr as usize] = store;
        } else {
            while self.allocations.len() < store_nr as usize {
                self.allocations.push(Store::new_freed_sentinel());
            }
            self.allocations.push(store);
        }
        if store_nr >= self.max {
            self.max = store_nr + 1;
        }
        // Clear the free bit (slot is now active).
        let wi = store_nr as usize / 64;
        let bi = store_nr as usize % 64;
        if wi < self.free_bits.len() {
            self.free_bits[wi] &= !(1u64 << bi);
        }
        store_nr
    }

    /// Adopt all stores a worker allocated beyond `parent_store_count` and
    /// build a `StoreRebase` mapping worker-local `store_nr` → parent-side
    /// `store_nr` for each.
    ///
    /// `clone_for_light_worker` borrows every parent allocation into the
    /// worker (so worker's `allocations[0..parent_store_count]` are
    /// read-only views); any store the worker creates above that
    /// index is genuinely new.  This helper takes those new stores
    /// (replacing each with a freed sentinel so the worker's drop is
    /// a no-op for that slot) and adopts them into `self`.
    ///
    /// Returns the per-worker rebase map.  The caller uses
    /// `rebase.translate(db_ref)` to convert any worker-handed-out
    /// `DbRef` into a parent-side reference, and
    /// `rebase_walk_record(...)` to translate inner DbRef fields
    /// inside an adopted record.
    ///
    /// Self-tested in `tests/parallel_rebase.rs::adopt_worker_excess_*`.
    #[allow(dead_code)]
    pub fn adopt_worker_excess(
        &mut self,
        worker: &mut Stores,
        parent_store_count: u16,
    ) -> StoreRebase {
        let mut rebase = StoreRebase::with_parent_count(parent_store_count);
        for (nr, slot) in worker
            .allocations
            .iter_mut()
            .enumerate()
            .skip(parent_store_count as usize)
        {
            if !slot.live {
                continue;
            }
            let s = std::mem::replace(slot, crate::store::Store::new_freed_sentinel());
            let parent_nr = self.adopt_store(s);
            rebase.add(nr as u16, parent_nr);
        }
        rebase
    }

    /// ARC.md A2 — create a shared atomic dispenser for
    /// `run_parallel_queue_ref` workers.  The first dispensed index is
    /// `self.allocations.len() + 1` — the `+1` skips over the index
    /// each worker's stack store occupies in its own clone (every
    /// worker's `prog.new_state(ws)` push-at-ends a 1000-byte stack
    /// store at `parent_len`, so dispensing `parent_len` would try to
    /// reinitialise that stack as a user-data slot).
    ///
    /// Workers extend their own `allocations` clone to fit each
    /// dispensed index (filling skipped indices with empty
    /// `Store::new(100)` placeholders) and record the index in
    /// `worker_allocated_indices`; cross-worker collisions are
    /// impossible because the atomic dispenses globally-unique values.
    ///
    /// Replaces 8d.3's `reserve_worker_slots` / `release_worker_slots`
    /// pair (which pre-pushed `n_threads * SLOTS_PER_THREAD` fresh
    /// stores into parent and reclaimed the unused tail post-dispatch).
    /// The new design grows parent only after threads join, so we
    /// pay for exactly the slots workers actually allocated.
    pub fn make_worker_slot_dispenser(&self) -> Arc<std::sync::atomic::AtomicU16> {
        Arc::new(std::sync::atomic::AtomicU16::new(
            (self.allocations.len() as u16).saturating_add(1),
        ))
    }
}

#[cfg(test)]
mod slot_recycling_tests {
    use super::Stores;
    use crate::store::Store;

    /// @PLN123 B2 — `adopt_store` + `take_store` do NOT recycle the slot on
    /// their own, and a caller that borrows a scratch slot per operation has to
    /// know it.  `adopt_store` CLEARS the slot's free bit; `take_store` leaves a
    /// sentinel and leaves the bit clear, because it is written for a store
    /// handed out to outlive the table (the REPL session store), not for
    /// scratch.  `find_free_slot` only returns a slot whose bit is SET, so the
    /// number is burned until someone sets it back.
    ///
    /// `Stores::compact_slot` borrows a scratch slot on every load, so this is
    /// the difference between bounded and unbounded growth there — and it is
    /// invisible from loft, where the store report counts only LIVE stores and a
    /// sentinel is not one.
    #[test]
    fn a_taken_slot_is_reused_only_after_its_free_bit_is_restored() {
        let mut s = Stores::new();
        let first = s.adopt_store(Store::new_in_use(64));
        let _ = s.take_store(first);
        // Not recycled: the bit is still clear, so the next adopt lands elsewhere.
        let second = s.adopt_store(Store::new_in_use(64));
        assert_ne!(
            first, second,
            "take_store alone must not recycle the slot — if it starts to, \
             compact_slot's explicit release becomes a double-free of the slot \
             number and should be removed with it"
        );
        // Released explicitly, the number comes back.
        let _ = s.take_store(second);
        s.release_slot(second);
        let third = s.adopt_store(Store::new_in_use(64));
        assert_eq!(
            second, third,
            "a released scratch slot must be handed out again, or every \
             compaction burns one"
        );
    }
}

#[cfg(test)]
mod worker_output_slot_tests {
    use super::{Stores, WorkerStores};

    #[test]
    fn add_output_slot_returns_next_index() {
        let s = Stores::new();
        let initial = s.allocations.len();
        let mut ws = WorkerStores::new(s);
        let slot = ws.add_output_slot(64);
        assert_eq!(slot.store_nr as usize, initial);
        assert!(ws.stores.allocations[slot.store_nr as usize].capacity_words() >= 64);
    }

    #[test]
    fn add_output_slot_minimum_one_word() {
        let mut ws = WorkerStores::new(Stores::new());
        let slot = ws.add_output_slot(0);
        assert!(ws.stores.allocations[slot.store_nr as usize].capacity_words() >= 1);
    }

    #[test]
    fn take_slot_returns_owned_store_and_leaves_sentinel() {
        let mut ws = WorkerStores::new(Stores::new());
        let slot = ws.add_output_slot(32);
        let pos = slot.store_nr as usize;
        let cap = ws.stores.allocations[pos].capacity_words();
        let taken = ws.take_slot(slot.store_nr);
        assert_eq!(taken.capacity_words(), cap);
        // Sentinel left behind has tiny capacity (Store::new_freed_sentinel = 4 words)
        // and is marked free.
        assert!(!ws.stores.allocations[pos].live);
    }

    #[test]
    fn adopt_store_pushes_to_parent_allocations() {
        let mut parent = Stores::new();
        let initial_len = parent.allocations.len();
        let mut donor = WorkerStores::new(Stores::new());
        let slot = donor.add_output_slot(16);
        let store = donor.take_slot(slot.store_nr);
        let nr = parent.adopt_store(store);
        assert!((nr as usize) < parent.allocations.len() || (nr as usize) == initial_len);
        assert!(parent.allocations[nr as usize].live);
    }

    #[test]
    #[should_panic(expected = "take_slot: slot")]
    fn take_slot_out_of_range_panics() {
        let mut ws = WorkerStores::new(Stores::new());
        let _ = ws.take_slot(9999);
    }

    #[test]
    fn take_all_owned_skips_parent_clone_slots() {
        // Parent has 2 stores; worker will get 2 clones + add 1 output.
        let mut parent = Stores::new();
        parent.allocations.push(crate::store::Store::new(8));
        parent.allocations.push(crate::store::Store::new(8));
        parent.max = 2;
        let parent_count = parent.allocations.len() as u16;

        // Build a synthetic worker view with 2 cloned slots + 1 output.
        let mut ws_inner = Stores::new();
        ws_inner.allocations.push(crate::store::Store::new(8));
        ws_inner.allocations.push(crate::store::Store::new(8));
        ws_inner.max = 2;
        let mut ws = WorkerStores::new(ws_inner);
        let _slot = ws.add_output_slot(16);

        let owned = ws.take_all_owned(parent_count);
        assert_eq!(owned.len(), 1, "only worker-allocated slot is adopted");
        assert_eq!(owned[0].0, 2, "adopted slot is at parent_count");
    }

    #[test]
    fn take_all_owned_returns_multiple_in_order() {
        let mut ws = WorkerStores::new(Stores::new());
        let _s0 = ws.add_output_slot(8);
        let _s1 = ws.add_output_slot(16);
        let _s2 = ws.add_output_slot(32);
        let owned = ws.take_all_owned(0);
        assert_eq!(owned.len(), 3);
        assert_eq!(owned[0].0, 0);
        assert_eq!(owned[1].0, 1);
        assert_eq!(owned[2].0, 2);
    }

    #[test]
    fn take_all_owned_skips_freed_slots() {
        let mut ws = WorkerStores::new(Stores::new());
        let s0 = ws.add_output_slot(8);
        let _s1 = ws.add_output_slot(16);
        // Mark s0 as freed.
        ws.stores.allocations[s0.store_nr as usize].live = false;
        let owned = ws.take_all_owned(0);
        assert_eq!(owned.len(), 1, "freed slot skipped");
        assert_eq!(owned[0].0, 1);
    }
}

#[cfg(test)]
mod store_rebase_tests {
    use super::DbRef;
    use super::StoreRebase;

    #[test]
    fn translate_passes_through_unmapped() {
        // PARENT-SHARED pass-through (D11c row 2): unmapped but below the
        // parent store count.  An unmapped ref at/above the count is the
        // CROSS-WORKER row — debug-panic, not pass-through — covered by
        // `translate_cross_worker_is_a_debug_panic` below.
        let r = StoreRebase::with_parent_count(6);
        let db = DbRef {
            store_nr: 5,
            rec: 10,
            pos: 8,
        };
        let out = r.translate(&db);
        assert_eq!(out.store_nr, 5);
        assert_eq!(out.rec, 10);
        assert_eq!(out.pos, 8);
    }

    /// D11c row 3 — a DbRef that is neither mapped nor parent-shared is a
    /// codegen bug: debug builds panic at the fault, release builds log and
    /// pass through (graceful degradation).  Pin BOTH profiles.
    #[test]
    #[cfg_attr(debug_assertions, should_panic(expected = "cross-worker DbRef"))]
    fn translate_cross_worker_is_a_debug_panic() {
        let r = StoreRebase::new();
        let db = DbRef {
            store_nr: 5,
            rec: 10,
            pos: 8,
        };
        let out = r.translate(&db);
        // Only reached in release builds (debug_assertions off).
        assert_eq!(out.store_nr, 5, "release path passes through unchanged");
    }

    #[test]
    fn translate_rewrites_mapped() {
        let mut r = StoreRebase::new();
        r.add(2, 7);
        let db = DbRef {
            store_nr: 2,
            rec: 1,
            pos: 4,
        };
        let out = r.translate(&db);
        assert_eq!(out.store_nr, 7, "store_nr translated");
        assert_eq!(out.rec, 1, "rec preserved");
        assert_eq!(out.pos, 4, "pos preserved");
    }

    #[test]
    fn multiple_translations_disjoint() {
        let mut r = StoreRebase::new();
        r.add(2, 7);
        r.add(3, 8);
        r.add(4, 9);
        for (worker_nr, expected_parent) in [(2, 7), (3, 8), (4, 9)] {
            let db = DbRef {
                store_nr: worker_nr,
                rec: 0,
                pos: 0,
            };
            assert_eq!(r.translate(&db).store_nr, expected_parent);
        }
    }
}

#[allow(dead_code)]
/// #333 — armed (process-locally) by the generated native binary's `main`
/// so `raise_runtime` halts at the faulting op with the interpreter's exit
/// contract (render + exit 1).  Stays false inside a host interpreter that
/// loads auto-native cdylibs: each cdylib links its own copy of this static,
/// so a bridged fn's raise keeps the record-only behaviour and the host's
/// dispatch loop reports it.
pub static NATIVE_FAIL_FAST: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The type number of `text`: the sixth base type [`Stores::new`] registers, fixed for
/// every program.
pub const TEXT_TP: u16 = 5;
/// The base types `Stores::new` registers first, in the same order in every program: their
/// ids are the same everywhere.
pub const BASE_TYPES: u16 = 7;

impl Stores {
    #[must_use]
    #[expect(clippy::too_many_lines, reason = "one line per field of the stores")]
    pub fn new() -> Stores {
        let mut result = Stores {
            types: Vec::new(),
            links: ProgramLinks::default(),
            names: HashMap::new(),
            shown: HashMap::new(),
            allocations: Allocations::new(),
            stack_store_at_zero: false,
            lazy_sources: HashMap::new(),
            lazy_errors: HashMap::new(),
            paged_refusal: None,
            live_scratches: Vec::new(),
            last_filed: None,
            evacuated: Vec::new(),
            owed: upgrade::Owed::default(),
            parsed: None,
            upgrade_routines: upgrade::Routines::new(),
            lazy_driver_allocs: None,
            files: Vec::new(),
            max: 0,
            peak: 0,
            records_created: 0,
            stores_allocated: 0,
            want_defined: false,
            alloc_pc: 0,
            free_bits: Vec::new(),
            bridge_text_dest: None,
            hosted_view: crate::host_abi::TableView::default(),
            hosted_cx: crate::host_abi::HostedContexts::default(),
            checks: crate::keys::StoreChecks::default(),
            lib_idx: 0,
            in_bridge: 0,
            host_state: std::ptr::null_mut(),
            claim_log: None,
            read_refs: None,
            read_slot: ReadSlot::default(),
            wired: std::sync::Arc::new(()),
            bridge_labels: std::sync::Arc::default(),
            bt_hints: crate::btree::WalkHints::default(),
            frames: crate::call_frames::NativeFrames::default(),
            native: crate::coroutine_host::NativeRun::default(),
            crash: crate::crash_report::CrashCx::default(),
            output: None,
            engine: crate::engine_host::EngineCx::default(),
            web: crate::web_bytes::WebCx::default(),
            #[cfg(host_fs)]
            page_files: None,
            #[cfg(feature = "wasm")]
            par_trace: std::cell::RefCell::default(),
            #[cfg(feature = "op-census")]
            tap: std::sync::Arc::default(),
            run: RunDiagnostics::default(),
            render: std::cell::RefCell::default(),
            const_refs: Vec::new(),
            const_texts: Vec::new(),
            last_json_errors: Vec::new(),
            child_copies: Vec::new(),
            copy_eager: 0,
            child_copy_depth: 0,
            child_releases: Vec::new(),
            child_release_depth: 0,
            parse_unfilled: None,
            parse_checked: false,
            parallel_ctx: None,
            par_buffer_stack: Vec::new(),
            par_text_buffer_stack: Vec::new(),
            par_ref_buffer_stack: Vec::new(),
            par_narrow_buffer_stack: Vec::new(),
            par_fn_buffer_stack: Vec::new(),
            par_fn_native_buffer_stack: Vec::new(),
            logger: None,
            log: crate::logger::LogContext::default(),
            had_fatal: false,
            fault_line: 0,
            runtime_error: None,
            dispatch_stop: std::sync::atomic::AtomicBool::new(false),
            swap_safe_types: Vec::new(),
            source_dir: String::new(),
            release: std::sync::OnceLock::new(),
            // #255 / @PLN9: program-relative by default — a relative file path
            // re-homes against the program's own directory, so "program + assets"
            // is a portable bundle.  CLI tools opt back into cwd with `#cwd`.
            program_relative: true,
            frame_yield: false,
            poison_free: false,
            disable_slot_reuse: false,
            store_limit: crate::keys::store_limit(),
            uaf_freed_this_op: Vec::new(),
            worker_slot_dispenser: None,
            worker_allocated_indices: Vec::new(),
            report_asserts: false,
            assert_results: Vec::new(),
            user_args: Vec::new(),
            dv_frame: DbRef::NULL,
            #[cfg(any(not(target_arch = "wasm32"), target_os = "wasi"))]
            start_time: Instant::now(),
            // `Stores::new()` must not call `Instant::now()` or
            // `SystemTime::now()` on wasm32-unknown-unknown — both
            // trap as `(unreachable)` with no time source.  The
            // `--html` build (wasm32, no `wasm` feature) uses 0 as
            // the epoch stub; the full `wasm` feature build routes
            // through the host bridge.
            #[cfg(all(target_arch = "wasm32", not(target_os = "wasi"), feature = "wasm"))]
            start_time_ms: crate::wasm::host_time_now(),
            #[cfg(all(target_arch = "wasm32", not(target_os = "wasi"), not(feature = "wasm")))]
            start_time_ms: 0,
            call_stack_snapshot: Vec::new(),
            variables_snapshot: Vec::new(),
            closure_map: HashMap::new(),
            jnull_sentinel: None,
        };
        result.base_type("integer", 8); // 0  (Phase 2c: widened from 4)
        result.base_type("long", 8); // 1
        result.base_type("single", 4); // 2
        result.base_type("float", 8); // 3
        result.base_type("boolean", 1); // 4
        result.base_type("text", 4); // 5
        result.base_type("character", 4); // 6
        debug_assert_eq!(result.names.get("text").copied(), Some(TEXT_TP));
        result
    }

    /// The single home every file-op site routes a program-supplied path
    /// through (#255).  Absolute paths and the cwd-relative
    /// default pass through unchanged; under `program_relative` a *relative*
    /// path re-homes against `source_dir` — the program's own directory (the
    /// source dir under `--interpret` and under driver-mode native, where the
    /// driver hands it down via `LOFT_SOURCE_DIR`; the executable's dir for a
    /// standalone native bundle), so "program + assets" is a portable bundle
    /// that runs from any cwd.  Empty `source_dir` (no anchor) falls back to
    /// cwd, never to a wrong file.
    ///
    /// There is no lexical `..` or containment filter here: loft has
    /// no filesystem sandbox — admission is decided at load time and carries no
    /// runtime boundary checks (`SANDBOX.md`) — so `..` segments pass through
    /// to the filesystem rather than masquerading as missing or truncated data.
    ///
    /// It is also where a loft path MEANS the same on every platform (`formal/paths.md`):
    /// `\` separates as `/` does (`@FR-Path-Sep`), a name no platform could hold is refused
    /// (`@FR-Path-Name`), and a name that is another entry's spelling with a different case is
    /// refused (`@FR-Path-Case`).  `None` is the refusal: the caller answers its operation's
    /// own failure, and the one log line is written here (`@FR-Path-Refuse`).
    #[must_use]
    pub fn resolve_path(&self, raw: &str) -> Option<String> {
        let full = self.resolve_path_read(raw)?;
        // Where the file system folds case, the read has looked already.
        if !raw.is_empty()
            && !crate::file_access::folds_case()
            && let Err(why) = crate::file_access::case_clash(&full)
        {
            crate::file_access::log_refusal_once(raw, &why);
            return None;
        }
        Some(full)
    }

    /// [`Stores::resolve_path`] for a question or a read, which creates no name
    /// (`@FR-Path-Case`): where the file system keeps case apart a second spelling names
    /// nothing, so there is nothing to look for.
    #[must_use]
    pub fn resolve_path_read(&self, raw: &str) -> Option<String> {
        let anchored = self.program_relative && !self.source_dir.is_empty();
        if raw.is_empty() {
            // No name to judge: the anchor itself, or nothing.
            return Some(if anchored {
                crate::file_access::at(&self.source_dir)
                    .for_program()
                    .native()
            } else {
                String::new()
            });
        }
        let norm = match crate::file_access::PathText::program(raw) {
            Ok(norm) => norm,
            Err(why) => {
                crate::file_access::log_refusal_once(raw, &why);
                return None;
            }
        };
        // `norm` is in the spelling of the program's host, and so is the
        // anchor it joins.
        let full = if !anchored || norm.is_absolute() {
            norm.native()
        } else {
            crate::file_access::at(&self.source_dir)
                .for_program()
                .join(&norm.native())
                .native()
        };
        if crate::file_access::folds_case()
            && let Err(why) = crate::file_access::case_clash(&full)
        {
            crate::file_access::log_refusal_once(raw, &why);
            return None;
        }
        Some(full)
    }

    /// The Stores-side counterpart of `State::raise`, for code that has
    /// `&mut Stores` but no `&mut State` (the `*_runtime` helpers, store allocation).
    ///
    /// **Position is `None`**: there is no bytecode pc to look one up by, so the diagnostic
    /// omits `--> file:line:col` (rendered as just `error: <kind detail>`).
    ///
    /// Production-vs-development split mirrors `State::raise` per
    /// @C66`:
    /// - production logger attached → log via `log_runtime_kind` +
    ///   set `had_fatal` + return without populating `runtime_error`
    /// - development (no logger or non-production logger) → populate
    ///   `runtime_error` so the dispatch loop's short-circuit fires
    ///   and main.rs renders the typed error
    pub fn raise_runtime(&mut self, kind: crate::runtime_error::RuntimeErrorKind) {
        let production = self.in_production();
        // `--dev-soft-halt` mirror of the `State::raise` path: when the env var
        // is set, demote to log-and-continue regardless of `logger.production`
        // so a single run surfaces every fault site.
        let dev_soft_halt =
            std::env::var("LOFT_DEV_SOFT_HALT").is_ok_and(|v| v == "1" || v == "true");
        if production || dev_soft_halt {
            self.log_fault(&kind, None);
            if dev_soft_halt {
                crate::loft_eprintln!("soft-halt: {}", kind.describe());
            }
            self.had_fatal = true;
            return;
        }
        let message = kind.describe();
        let err = crate::runtime_error::RuntimeError {
            kind,
            position: None,
            op_pc: u32::MAX,
            message,
            // Stores-side raise (native codegen path) has no
            // access to call_stack; slice 2 of 4g.1 will thread
            // it through.
            call_chain: Vec::new(),
            crossed_placement: false,
        };
        // #333 — the standalone native binary mirrors the interpreter's
        // halt-at-the-op contract: render the error and exit 1 instead of
        // recording it for a check nobody runs (pre-fix, `5 / 0` printed
        // a wrong value and exited 0 on --native).
        if NATIVE_FAIL_FAST.load(std::sync::atomic::Ordering::Relaxed) {
            crate::loft_eprintln!("error: {}", err.message);
            std::process::exit(1);
        }
        self.raise_runtime_error(Box::new(err));
        self.had_fatal = true;
    }

    /// `@FR-R-DispatchStop` — store a runtime error: the ONE place `runtime_error` is set, so
    /// the dispatch loop's one per-op test sees it (`tests/dispatch_stop.rs` keeps every other
    /// assignment out of `src/`).
    pub fn raise_runtime_error(&mut self, err: Box<crate::runtime_error::RuntimeError>) {
        self.runtime_error = Some(err);
        self.dispatch_stop
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Remove `cur` from a tree-backed collection MID-ITERATION and answer the cursor that
    /// continues the walk: `None` when the walk is over, `Some(park)` when the caller should
    /// park the cursor at `park` so the next `OpStep` yields whatever followed `cur`.
    ///
    /// One home, because the two backends each had this and each had the same defect. The
    /// walk ends when the node REMOVED was the range's last (`cur == finish`) — not when its
    /// SUCCESSOR is. `finish` names the last node to VISIT: `step` yields it and only then
    /// marks the end. Ending a step early meant the successor was never visited, so removing
    /// consecutive elements skipped one — `for r in c[1..4] { r#remove; }` over 1..5 left
    /// `3` behind. It was invisible on an unbounded walk, where `finish` is `0` and the test
    /// could never fire, and that is the only shape the suite covered.
    ///
    /// The successor is read BEFORE the removal, while the tree pointers still stand, and the
    /// predecessor AFTER it, in the tree the removal left.
    pub fn remove_during_tree_iteration(
        &mut self,
        data: &DbRef,
        tp: u16,
        cur: u32,
        finish: u32,
        reverse: bool,
    ) -> Option<u32> {
        let keys = self.keys(tp).to_vec();
        let n_after = if reverse {
            crate::btree::previous_record(&self.bt_hints, data, &self.allocations, &keys, cur)
        } else {
            crate::btree::next_record(&self.bt_hints, data, &self.allocations, &keys, cur)
        };
        // Read before the removal: `cur` is about to stop being in the tree.
        let removed_the_last = cur == finish;
        let cur_ref = crate::keys::DbRef {
            store_nr: data.store_nr,
            rec: cur,
            pos: 8,
        };
        self.remove_owned(data, &cur_ref, tp);
        if n_after == 0 || removed_the_last {
            return None;
        }
        Some(if reverse {
            crate::btree::next_record(&self.bt_hints, data, &self.allocations, &keys, n_after)
        } else {
            crate::btree::previous_record(&self.bt_hints, data, &self.allocations, &keys, n_after)
        })
    }

    /// Did this run end on a fault?  The exit-code question, asked in one place because
    /// three exits ask it: the interpreter's `main`, and the two generated `fn main()`
    /// templates the native emitter writes.
    ///
    /// `had_fatal` alone does not answer it. An integer overflow surfaced by
    /// `--dev-soft-halt` is reported from `ops`, which has no `Stores` to mark (see
    /// `ops::note_integer_overflow`), so a run whose only fault was an overflow would
    /// print its `soft-halt:` line and still exit 0 — clean, to anything reading the
    /// status rather than the output.
    #[must_use]
    pub fn run_failed(&self) -> bool {
        self.had_fatal || crate::ops::overflow_surfaced()
    }

    /// Stores-side counterpart of `State::raise_recoverable`.  Logs a
    /// `Warn` and returns WITHOUT halting, so the native backend continues
    /// with the null sentinel — identical to the interpreter.
    /// `LOFT_DEV_SOFT_HALT` opts into fail-fast (delegates to `raise_runtime`).
    pub fn raise_recoverable_runtime(&mut self, kind: crate::runtime_error::RuntimeErrorKind) {
        let line = std::mem::take(&mut self.fault_line);
        let dev_soft_halt =
            std::env::var("LOFT_DEV_SOFT_HALT").is_ok_and(|v| v == "1" || v == "true");
        if dev_soft_halt {
            self.raise_runtime(kind);
            return;
        }
        if self.logger.is_some() {
            let position = self.frames.running_position().map(|mut p| {
                if line != 0 {
                    p.line = line;
                }
                p
            });
            self.log_fault(&kind, position.as_ref());
        }
    }

    /// [`Self::raise_recoverable_runtime`] for a fault at source line `line` — what a `#rust`
    /// template's `s.raise_recoverable(` becomes on `--native`.
    pub fn raise_recoverable_at_runtime(
        &mut self,
        line: u32,
        kind: crate::runtime_error::RuntimeErrorKind,
    ) {
        self.fault_line = line;
        self.raise_recoverable_runtime(kind);
    }

    /// [`Self::vec_get_or_raise_runtime`] for an index at source line `line`: the in-range
    /// path is the same inlined arithmetic, and only the raise learns the line.
    #[must_use]
    #[inline]
    pub fn vec_get_or_raise_at_runtime(
        &mut self,
        line: u32,
        db: &crate::keys::DbRef,
        size: u32,
        index: i64,
    ) -> crate::keys::DbRef {
        let (v_rec, len) = crate::vector::rec_and_len(db, &self.allocations);
        if let Some(f) = crate::vector::elem_index(index, len) {
            return crate::keys::DbRef {
                store_nr: db.store_nr,
                rec: v_rec,
                pos: crate::vector::checked_vec_pos(f, size),
            };
        }
        self.fault_line = line;
        self.vec_get_raise_cold(db, index, len)
    }

    /// [`Self::vec_ref_or_raise_runtime`] for an index at source line `line`.
    #[must_use]
    pub fn vec_ref_or_raise_at_runtime(
        &mut self,
        line: u32,
        db: &crate::keys::DbRef,
        index: i64,
    ) -> crate::keys::DbRef {
        let inner = self.vec_get_or_raise_at_runtime(line, db, 4, index);
        self.get_ref(&inner, 0)
    }

    /// [`Self::text_char_or_raise_runtime`] for an index at source line `line`.
    #[must_use]
    pub fn text_char_or_raise_at_runtime(&mut self, line: u32, val: &str, index: i64) -> char {
        self.fault_line = line;
        let c = self.text_char_or_raise_runtime(val, index);
        self.fault_line = 0;
        c
    }

    /// Nullable narrow-FIELD store with a dev-only sentinel-collision warning.
    ///
    /// `OpSetByteNullable` reserves the all-ones byte (255) for null, so a
    /// NON-null value that encodes onto it (`val - min == 255`) reads back as
    /// null — silent data loss the compile-time check can only catch for
    /// literals.  This logs a `Warn` through the attached logger, which is
    /// rate-limited + level-filtered: it points the developer at the field
    /// DURING development (interpreter, default `Warn`) and is silent in a
    /// shipped game (no dev logger attached, or a production config).  Behaviour
    /// is unchanged — the value still stores as the sentinel; only the
    /// diagnostic is added.  `val` is `i32::MIN` for an intentional null.
    pub fn set_byte_nullable(&mut self, db: &DbRef, pos: u32, min: i32, val: i32) {
        self.warn_narrow_sentinel(val, min, 0xFF, pos);
        // loft#984 — a value the field cannot represent takes the type's DEFAULT, and for
        // a NULLABLE field that default is `null`, not the bottom of the range: absence is
        // a value this type can hold, and it is the honest one for "this did not fit".
        // (The non-nullable setter defaults to `min` for the same reason — that is the
        // only default IT has.)
        let store = if crate::store::Store::byte_fits(min, val) {
            val
        } else {
            i32::MIN
        };
        self.store_mut(db).set_byte(db.rec, pos, min, store);
    }

    /// 2-byte twin of [`Self::set_byte_nullable`]: the all-ones code is 65535.
    pub fn set_short_nullable(&mut self, db: &DbRef, pos: u32, min: i32, val: i32) {
        self.warn_narrow_sentinel(val, min, 0xFFFF, pos);
        // See [`Self::set_byte_nullable`] — nullable defaults to `null` (loft#984).  The
        // `+1` encoding reserves raw 0, so `min + 65535` is the value that cannot be
        // stored here; it read back as null before by COLLIDING with the sentinel, and now
        // it is written as null deliberately.  Same observable answer, stated rather than
        // stumbled into — `loft-suite/attic/scripts/389-narrow-runtime-collision.loft` pins it.
        let store = if crate::store::Store::short_fits(min, val) {
            val
        } else {
            i32::MIN
        };
        self.store_mut(db).set_short(db.rec, pos, min, store);
    }

    /// Emit the dev-only warning when a non-null `val` encodes onto the all-ones
    /// null sentinel of a nullable narrow field.  The `logger.is_none()` guard
    /// collapses the shipped-game path to a single `Option` check; the rate
    /// limiter keys on the field offset (`pos`), so a loop writing one field
    /// warns once, not per iteration.
    fn warn_narrow_sentinel(&mut self, val: i32, min: i32, all_ones: i32, pos: u32) {
        // The stored byte/short is `(val - min) as uN`; it collides with the
        // all-ones sentinel when its low N bytes are all-ones.  MASK before
        // comparing — for a SIGNED type the sacrificed value is the bottom edge
        // (nullable i8 `-128`, i16 `-32768`), whose `val - min` is `-1`, not
        // `0xFF`/`0xFFFF`; `-1 & all_ones == all_ones` catches it, a bare `==`
        // does not.  (`val == i32::MIN` is the intentional-null short-circuit.)
        if self.logger.is_none()
            || val == i32::MIN
            || (val.wrapping_sub(min) & all_ones) != all_ones
        {
            return;
        }
        let usable_hi = i64::from(min) + i64::from(all_ones) - 1;
        self.log(
            crate::logger::Severity::Warn,
            "nullable-narrow-field",
            pos,
            &format!(
                "value {val} written to a nullable narrow field collides with the null \
                     sentinel and reads back as null (usable {min}..={usable_hi}); declare the \
                     field `not null`, or keep values within the usable range"
            ),
        );
    }

    /// Stores-side counterpart of `State::vec_get_or_raise`.  Same body, calls
    /// `self.raise_runtime(...)` on OOB.
    #[must_use]
    #[inline]
    pub fn vec_get_or_raise_runtime(
        &mut self,
        db: &crate::keys::DbRef,
        size: u32,
        index: i64,
    ) -> crate::keys::DbRef {
        // One header read; the in-range path is address arithmetic, inlined into the emitted
        // read, and `elem_index` is the in-range test `index_or_raise_runtime` applies, so
        // only an index it would raise on reaches the outlined raise (`@FR-R-Cold`).
        let (v_rec, len) = crate::vector::rec_and_len(db, &self.allocations);
        if let Some(f) = crate::vector::elem_index(index, len) {
            return crate::keys::DbRef {
                store_nr: db.store_nr,
                rec: v_rec,
                pos: crate::vector::checked_vec_pos(f, size),
            };
        }
        self.vec_get_raise_cold(db, index, len)
    }

    /// The out-of-range half of `vec_get_or_raise_runtime`: the raise, and `nullref`.
    #[cold]
    #[inline(never)]
    fn vec_get_raise_cold(
        &mut self,
        db: &crate::keys::DbRef,
        index: i64,
        len: u32,
    ) -> crate::keys::DbRef {
        // A collection in a place whose absence was reported adds no line (`@FR-E-Report`).
        if db.absence_reported() {
            return crate::keys::DbRef::NULL_REPORTED;
        }
        let _ = self.index_or_raise_runtime(index, len);
        // `nullref`, the one value spelling of absence (`DbRef::or_null`,
        // @FR-L-Null) — see `State::vec_get_or_raise`, its interpreter twin.
        crate::keys::DbRef::NULL_REPORTED
    }

    /// @FR-H-Index — the native half of the one normalisation, for a vector of `len`
    /// elements: negative counts from the end, and only a STILL-out-of-range index is out
    /// of bounds, which raises `NegativeIndex` or `IndexOutOfBounds` and answers `None`.
    /// Kept byte-for-byte with `State::vec_get_or_raise` because a divergence here is a
    /// different program, not a different speed; `vec_get_or_raise_runtime` shares it.
    pub fn index_or_raise_runtime(&mut self, index: i64, len: u32) -> Option<u32> {
        let normalized = if index < 0 {
            index + i64::from(len)
        } else {
            index
        };
        if normalized < 0 {
            self.raise_recoverable_runtime(crate::runtime_error::RuntimeErrorKind::NegativeIndex {
                idx: index,
            });
            return None;
        }
        if normalized >= i64::from(len) {
            self.raise_recoverable_runtime(
                crate::runtime_error::RuntimeErrorKind::IndexOutOfBounds { idx: index, len },
            );
            return None;
        }
        Some(normalized as u32)
    }

    /// `vec_get_or_raise_runtime` with the store resolution and the length load supplied
    /// by an already-derived [`crate::vector::VecHeader`] (loft#885).
    ///
    /// The in-range fast path is address arithmetic; every other index — negative,
    /// out-of-range, `i64::MIN` — falls through to [`Self::vec_get_or_raise_at_runtime`],
    /// so the raise it reports, the statement `line` it names (`@FR-E-Report`) and the
    /// sentinel it answers have only one definition.
    #[must_use]
    #[inline]
    pub fn vec_get_hoisted_or_raise_runtime<const VERIFY: bool>(
        &mut self,
        line: u32,
        h: &crate::vector::VecHeader,
        db: &crate::keys::DbRef,
        size: u32,
        index: i64,
    ) -> crate::keys::DbRef {
        if index >= 0 && index < i64::from(h.len) {
            crate::vector::get_vector_hoisted::<VERIFY>(h, db, size, index, &self.allocations)
        } else {
            self.vec_get_or_raise_at_runtime(line, db, size, index)
        }
    }

    /// [`Self::vec_set_hoisted_or_raise_runtime`]'s twin through a hoisted BASE
    /// (`@FR-R-Base`): the same bounds test, then one unaligned store at
    /// `base + index * size + fld`.  The cold path — an index outside the vector — is the
    /// same one, so `@FR-H-WriteOOB` holds here exactly as it does off the fast path.
    ///
    /// # Safety
    ///
    /// `base` must be [`crate::vector::vec_base`] of `h` taken while `h` described `db`,
    /// and no store may have been reallocated since — the growth-free proof the emitter
    /// makes for the loop that binds it (`@FR-R-Base`).  Under `VERIFY` both are checked.
    ///
    /// # Panics
    ///
    /// Under `VERIFY` (`LOFT_HOIST_VERIFY=1`), when the header or the base disagrees with a
    /// fresh derivation.  Never in the emitted default.
    // The eight arguments are `vec_set_hoisted_or_raise_runtime`'s seven plus the base,
    // and the emitter spells both calls from one site; a struct would name nothing.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn vec_set_at<T: crate::vector::HoistScalar, const VERIFY: bool>(
        &mut self,
        h: &crate::vector::VecHeader,
        base: *const u8,
        db: &crate::keys::DbRef,
        size: u32,
        index: i64,
        fld: u32,
        val: T,
    ) {
        // `@FR-H-WriteLocked` — a locked store has no writable element: the bound the
        // fast path tests is 0 for it, so the write takes the cold path, whose setter
        // refuses it.  One compare answers range and lock together, and the element write
        // carries no call.  The bound is the length held to the record (`@FR-R-Header`).
        let writable = if h.locked { 0 } else { h.elems(size) };
        if index >= 0 && index < i64::from(writable) {
            if VERIFY {
                assert_eq!(
                    *h,
                    crate::vector::vec_header(db, &self.allocations),
                    "hoisted vector header is stale — the loop wrote the vector it was hoisted for"
                );
                assert!(
                    std::ptr::eq(base, crate::vector::vec_base(h, &self.allocations)),
                    "hoisted vector base is stale — a store grew or moved under the loop"
                );
            }
            // SAFETY: as `get_elem_at` — a live record in a store the loop cannot grow,
            // the index bounded by the header's length; the pointer carries the store
            // buffer's own provenance (it was derived from the raw `ptr` field, not from a
            // shared reference to the data), so writing through it is the store's write.
            unsafe {
                base.cast_mut()
                    .add(index as usize * size as usize + fld as usize)
                    .cast::<T>()
                    .write_unaligned(val);
            }
        } else {
            self.vec_set_hoisted_cold::<T>(db, size, index, fld, val);
        }
    }

    /// The write twin of [`Self::vec_get_hoisted_or_raise_runtime`]: one
    /// indexed element WRITE against an already-derived [`crate::vector::VecHeader`] —
    /// in range, one bounds test and one typed store, with no `DbRef` built between
    /// them.  Every other index — negative, out-of-range, `i64::MIN` — falls through to
    /// `vec_get_or_raise_runtime` plus the template's `rec != 0` write, so the raise it
    /// reports and the null-element behaviour keep their one definition.
    ///
    /// `@FR-H-WriteOOB` — the fast path's own test admits only `0 <= index < len`, so a
    /// negative index (which names an element from the END, `@FR-H-Index`) and an absent one
    /// are BOTH the cold path's to decide; the fast path never writes what the twin would
    /// not.  The guard is `loft-suite/rules/heap/H-WriteOOB/a-write-to-a-place-that-names-nothing-lands-nowhere.loft`.
    ///
    /// # Panics
    ///
    /// Under `VERIFY` (`LOFT_HOIST_VERIFY=1`), when the header disagrees with `db` —
    /// the point of the switch.  Never in the emitted default.
    #[inline]
    pub fn vec_set_hoisted_or_raise_runtime<T: crate::vector::HoistScalar, const VERIFY: bool>(
        &mut self,
        h: &crate::vector::VecHeader,
        db: &crate::keys::DbRef,
        size: u32,
        index: i64,
        fld: u32,
        val: T,
    ) {
        if index >= 0 && index < i64::from(h.len) {
            if VERIFY {
                assert_eq!(
                    *h,
                    crate::vector::vec_header(db, &self.allocations),
                    "hoisted vector header is stale — the loop wrote the vector it was hoisted for"
                );
            }
            // `write`, not `addr_mut` — an element's offset is `index * stride + fld`, and a
            // record whose stride is not a multiple of the scalar's alignment puts every odd
            // element at a misaligned address (`Lay` in `157-scalar-hoist`: element 1's `i64`
            // lands at 34).  Minting a `&mut T` there is undefined behaviour, which is what
            // `Store::addr_mut`'s own assert says; `Store::write` is the pair made
            // for exactly this — a value write through `write_unaligned`, which is what the
            // layout guarantees and what this has always been.
            self.allocations[h.store_nr as usize].write::<T>(
                h.rec,
                crate::vector::checked_vec_pos(index as u32, size) + fld,
                val,
            );
        } else {
            self.vec_set_hoisted_cold::<T>(db, size, index, fld, val);
        }
    }

    /// `@FR-R-Fill` — the whole of `for i in lo..hi { v[base + i] = val }` as
    /// ONE range test and one slice fill, when every index lands: `[base + lo, base + last]`
    /// inside `[0, len)`, no overflow on the way, a non-empty range.  Answers `false` without
    /// writing anything otherwise — a negative index counts from the end, a partial range
    /// drops what falls outside, an empty range writes nothing — and the caller then runs the
    /// per-element loop, whose cold path spells every one of those exactly (`@FR-H-WriteOOB`:
    /// the fill never writes an index the loop would not have, and never skips one it would).
    /// `size` is the element stride and must be `size_of::<T>()`.
    ///
    /// # Panics
    ///
    /// Under `VERIFY` (`LOFT_HOIST_VERIFY=1`), when the header disagrees with `db` —
    /// the point of the switch.  Never in the emitted default.
    pub fn fill_hoisted<T: crate::vector::HoistScalar, const VERIFY: bool>(
        &mut self,
        h: &crate::vector::VecHeader,
        db: &crate::keys::DbRef,
        size: u32,
        span: crate::vector::FillSpan,
        val: T,
    ) -> bool {
        let crate::vector::FillSpan {
            base,
            lo,
            hi,
            inclusive,
        } = span;
        let Some(last) = (if inclusive {
            Some(hi)
        } else {
            hi.checked_sub(1)
        }) else {
            return false;
        };
        if lo > last || size != std::mem::size_of::<T>() as u32 {
            return false;
        }
        let (Some(first), Some(end)) = (base.checked_add(lo), base.checked_add(last)) else {
            return false;
        };
        if first < 0 || end >= i64::from(h.len) {
            return false;
        }
        let Ok(count) = u32::try_from(end - first + 1) else {
            return false;
        };
        if VERIFY {
            assert_eq!(
                *h,
                crate::vector::vec_header(db, &self.allocations),
                "hoisted vector header is stale — the loop wrote the vector it was hoisted for"
            );
        }
        self.allocations[h.store_nr as usize].fill::<T>(
            h.rec,
            crate::vector::checked_vec_pos(first as u32, size),
            count,
            val,
        );
        true
    }

    /// The off-fast-path half of [`Self::vec_set_hoisted_or_raise_runtime`]: an out-of-range or
    /// negative index, which routes back through the runtime so a negative one still addresses
    /// from the end and an out-of-range one still raises — and, `@FR-H-WriteNull`, writes
    /// nothing at all when the twin answered `nullref`: the `rec != 0` test below is the one
    /// every `OpSet*` template in `default/01_code.loft` opens with.
    ///
    /// Enforces `@FR-R-Cold` (formal/rewrites.md).
    /// `#[inline(never)]` is load-bearing rather than a hint, for the reason loft#1508 records on
    /// the READ side of the same pair.  The caller is generic and `#[inline]`, so rustc sees the
    /// whole body and decides on SIZE — and with this half folded in, the body carried another
    /// call and lost that decision, leaving every in-range element WRITE paying a call for a
    /// fast path that is a bounds test and a store.
    #[cold]
    #[inline(never)]
    fn vec_set_hoisted_cold<T: crate::vector::HoistScalar>(
        &mut self,
        db: &crate::keys::DbRef,
        size: u32,
        index: i64,
        fld: u32,
        val: T,
    ) {
        let elem = self.vec_get_or_raise_runtime(db, size, index);
        if elem.rec != 0 {
            T::set_in(self.store_mut(&elem), elem.rec, elem.pos + fld, val);
        }
    }

    /// ONE push through a hoisted [`crate::vector::PushHeader`] (`@FR-R-Push`, and the
    /// refresh `@FR-R-Refresh` asks for): when the element fits, a bounds test against the capacity, one
    /// typed store at the next slot and a length bump written to BOTH the header and the
    /// record (a runtime reader inside the loop — a callee's `len(v)` — sees every push);
    /// otherwise the runtime's own append (its growth ladder, its checks) and a fresh
    /// header, since the growth may have moved the record.  `size` is the element width
    /// the op carries.
    ///
    /// # Panics
    ///
    /// Under `VERIFY` (`LOFT_HOIST_VERIFY=1`), when the header disagrees with `db`
    /// at entry — the point of the switch.  Never in the emitted default.
    ///
    /// `#[inline(always)]` rather than `#[inline]`, measured (`@FR-R-Cold`): with the
    /// growth arm already outlined the body is a bounds test, two stores and a bump, yet
    /// rustc otherwise declines the cross-rlib inline.
    #[allow(clippy::inline_always)] // measured, not habitual — see the doc paragraph above
    #[inline(always)]
    pub fn push_hoisted<T: crate::vector::HoistScalar, const VERIFY: bool>(
        &mut self,
        p: &mut crate::vector::PushHeader,
        db: &crate::keys::DbRef,
        size: u32,
        val: T,
    ) {
        if p.h.rec != 0 && p.h.len.saturating_add(1).saturating_mul(size) <= p.cap {
            if VERIFY {
                assert_eq!(
                    *p,
                    crate::vector::push_header(db, &self.allocations),
                    "hoisted push header is stale — the loop moved the vector it pushes to"
                );
            }
            // `write` for the same reason as the hoisted element set above: the slot's offset
            // is `len * stride`, which a stride the scalar's alignment does not divide puts at
            // a misaligned address.  The length at offset 4 is aligned by construction and
            // takes the same verb, because one spelling for "store a scalar by value" is what
            // keeps the next slot from being written the other way (loft#1481).
            let store = &mut self.allocations[p.h.store_nr as usize];
            store.write::<T>(p.h.rec, crate::vector::checked_vec_pos(p.h.len, size), val);
            p.h.len += 1;
            store.write::<u32>(p.h.rec, 4, p.h.len);
        } else {
            self.push_hoisted_grow(p, db, val);
        }
    }

    /// The growth arm of [`Self::push_hoisted`], outlined (`@FR-R-Cold`): with the
    /// runtime's whole append ladder folded into the generic `#[inline]` caller, rustc
    /// declined to inline it across the rlib boundary, and every in-capacity push — a
    /// bounds test, one store and a length bump — paid a real call (23.8 % of the
    /// `lock_curved` row's self time sat in the helper).
    /// `@FR-R-PushFill` — push `count` copies of `val` in one step: the
    /// counted loop `for _ in lo..hi { v += [c] }` over a held push header.  Reserves the
    /// room once, fills the tail with one bounds check at each end (`Store::fill`), bumps
    /// the length once and re-derives the push header (the reserve may have moved the
    /// record).  Answers `false` — and does nothing — for a non-positive count, an element
    /// width that is not `T`'s, or an absent owner slot, so the caller's per-element loop
    /// runs instead and leaves every counter as it would.
    ///
    /// # Panics
    ///
    /// Under `VERIFY` (`LOFT_HOIST_VERIFY=1`), when the push header disagrees with
    /// `db` — the point of the switch.  Never in the emitted default.
    pub fn push_fill<T: crate::vector::HoistScalar, const VERIFY: bool>(
        &mut self,
        p: &mut crate::vector::PushHeader,
        db: &crate::keys::DbRef,
        size: u32,
        count: i64,
        val: T,
    ) -> bool {
        if count <= 0 || size != std::mem::size_of::<T>() as u32 {
            return false;
        }
        let Ok(n) = u32::try_from(count) else {
            return false;
        };
        if VERIFY {
            assert_eq!(
                *p,
                crate::vector::push_header(db, &self.allocations),
                "hoisted push header is stale — the loop moved the vector it fills"
            );
        }
        if db.is_null() || db.rec == 0 || db.pos == 0 {
            return false;
        }
        let len = p.h.len;
        let Some(total) = len.checked_add(n) else {
            return false;
        };
        crate::vector::reserve_vector(db, i64::from(total), size, &mut self.allocations);
        let h = crate::vector::vec_header(db, &self.allocations);
        if h.rec == 0 {
            return false;
        }
        let store = &mut self.allocations[h.store_nr as usize];
        store.fill::<T>(h.rec, crate::vector::checked_vec_pos(len, size), n, val);
        store.write::<u32>(h.rec, 4, total);
        *p = crate::vector::push_header(db, &self.allocations);
        true
    }

    #[cold]
    #[inline(never)]
    fn push_hoisted_grow<T: crate::vector::HoistScalar>(
        &mut self,
        p: &mut crate::vector::PushHeader,
        db: &crate::keys::DbRef,
        val: T,
    ) {
        T::append_in(self, db, val);
        *p = crate::vector::push_header(db, &self.allocations);
    }

    /// `@FR-R-PushFill`'s window clause — ONE push through an open
    /// [`crate::vector::PushWindow`]: when the element fits, a comparison, one store through
    /// the held base and a bump of the window's length; the record's own length is written
    /// by [`Self::push_window_close`], or by the growth arm before it appends.  `p` stays
    /// the header as of the last of those, so it keeps describing the record exactly.
    ///
    /// # Safety
    ///
    /// `w` must be [`crate::vector::push_window`] of `p` with no store reallocated since,
    /// and nothing but these pushes may read or write the vector while the window is open
    /// — the emitter's proof (`hoist::push_window_ok`).
    ///
    /// # Panics
    ///
    /// Under `VERIFY` (`LOFT_HOIST_VERIFY=1`), when the header disagrees with `db` or
    /// the window's base and capacity are not what a fresh derivation answers.  Never in
    /// the emitted default.
    #[allow(clippy::inline_always)] // as `push_hoisted`: the body is a test, a store and a bump
    #[inline(always)]
    pub unsafe fn push_windowed<T: crate::vector::HoistScalar, const VERIFY: bool>(
        &mut self,
        p: &mut crate::vector::PushHeader,
        w: &mut crate::vector::PushWindow,
        db: &crate::keys::DbRef,
        size: u32,
        val: T,
    ) {
        if w.len < w.cap {
            if VERIFY {
                self.push_window_verify(p, *w, db, size);
            }
            // SAFETY: `len < cap` elements of `size` bytes fit the record the base was
            // derived from, and the caller's contract keeps that record where it is; the
            // pointer carries the store buffer's own provenance, as `vec_set_at`'s does.
            unsafe {
                w.base
                    .add(w.len as usize * size as usize)
                    .cast::<T>()
                    .write_unaligned(val);
            }
            w.len += 1;
        } else {
            *w = self.push_window_grow::<T>(p, w.len, db, size, val);
        }
    }

    /// The growth arm of [`Self::push_windowed`], outlined (`@FR-R-Cold`).  The window's
    /// length comes in BY VALUE and the fresh window goes out by value: a window whose
    /// address reached this call would live in memory for the whole loop.
    #[cold]
    #[inline(never)]
    fn push_window_grow<T: crate::vector::HoistScalar>(
        &mut self,
        p: &mut crate::vector::PushHeader,
        len: u32,
        db: &crate::keys::DbRef,
        size: u32,
        val: T,
    ) -> crate::vector::PushWindow {
        // The record's length first: the runtime's append reads it to find the next slot.
        self.push_window_sync(p, len);
        T::append_in(self, db, val);
        *p = crate::vector::push_header(db, &self.allocations);
        crate::vector::push_window(p, size, &self.allocations)
    }

    /// Close a [`crate::vector::PushWindow`]: the length the loop reached is written to
    /// the header and to the record.  Takes the length by value for the reason
    /// [`Self::push_window_grow`] does.
    ///
    /// # Panics
    ///
    /// Under `VERIFY`, when the closed header is not what a fresh derivation answers.
    pub fn push_window_close<const VERIFY: bool>(
        &mut self,
        p: &mut crate::vector::PushHeader,
        len: u32,
        db: &crate::keys::DbRef,
    ) {
        self.push_window_sync(p, len);
        if VERIFY {
            assert_eq!(
                *p,
                crate::vector::push_header(db, &self.allocations),
                "push window closed on a header that no longer describes its vector"
            );
        }
    }

    #[inline]
    fn push_window_sync(&mut self, p: &mut crate::vector::PushHeader, len: u32) {
        p.h.len = len;
        if p.h.rec != 0 {
            self.allocations[p.h.store_nr as usize].write::<u32>(p.h.rec, 4, len);
        }
    }

    /// The `LOFT_HOIST_VERIFY=1` half of [`Self::push_windowed`]: while a window is open
    /// the header is frozen at its last sync and so is the record, so the two must still
    /// agree — and the base and capacity must be what that header answers.
    fn push_window_verify(
        &self,
        p: &crate::vector::PushHeader,
        w: crate::vector::PushWindow,
        db: &crate::keys::DbRef,
        size: u32,
    ) {
        assert_eq!(
            *p,
            crate::vector::push_header(db, &self.allocations),
            "push window's header is stale — something else wrote the vector it pushes to"
        );
        let fresh = crate::vector::push_window(p, size, &self.allocations);
        assert!(
            std::ptr::eq(w.base, fresh.base) && w.cap == fresh.cap && w.len >= fresh.len,
            "push window is stale — a store grew or moved under the loop"
        );
    }

    /// A RECORD append's slot through a hoisted [`crate::vector::PushHeader`]
    /// (`@FR-R-PushRec`): when the element fits, the slot is the header's next position —
    /// no `record_new` dispatch and no default prefill, because the group that follows
    /// writes every field of the element explicitly (the IR's literal lowering emits the
    /// omitted fields' defaults and sentinels itself, and a declined delivery lands as a
    /// whole-record copy).  Otherwise the runtime's own append grows the record and the
    /// header is re-derived, since the growth may have moved it.  The length is NOT bumped
    /// here — [`Self::push_record_finish`] is the visibility step, matching `record_finish`.
    ///
    /// # Panics
    ///
    /// Under `VERIFY` (`LOFT_HOIST_VERIFY=1`), when the header disagrees with `db`
    /// at entry.  Never in the emitted default.
    pub fn push_record_hoisted<const VERIFY: bool>(
        &mut self,
        p: &mut crate::vector::PushHeader,
        db: &crate::keys::DbRef,
        size: u32,
    ) -> crate::keys::DbRef {
        self.records_created += 1;
        if p.h.rec != 0 && p.h.len.saturating_add(1).saturating_mul(size) <= p.cap {
            if VERIFY {
                assert_eq!(
                    *p,
                    crate::vector::push_header(db, &self.allocations),
                    "hoisted record-push header is stale — the loop moved the vector it appends to"
                );
            }
            crate::keys::DbRef {
                store_nr: p.h.store_nr,
                rec: p.h.rec,
                pos: crate::vector::checked_vec_pos(p.h.len, size),
            }
        } else {
            let e = crate::vector::vector_append(db, size, &mut self.allocations);
            *p = crate::vector::push_header(db, &self.allocations);
            e
        }
    }

    /// `@FR-R-PushRec`'s heap clause — [`Self::push_record_hoisted`] for an element that
    /// OWNS heap: the slot is ZEROED before it is handed out, which is the whole of what the
    /// default prefill did for its handles (a vector, text or nested-record handle of 0 is
    /// the empty one), so the group's writes land on a slot no stale handle can be walked
    /// from.  One range write against the per-field type walk the prefill was.
    pub fn push_record_hoisted_zero<const VERIFY: bool>(
        &mut self,
        p: &mut crate::vector::PushHeader,
        db: &crate::keys::DbRef,
        size: u32,
    ) -> crate::keys::DbRef {
        let e = self.push_record_hoisted::<VERIFY>(p, db, size);
        if e.rec != 0 {
            self.allocations[e.store_nr as usize].zero_range(e.rec, e.pos, size);
        }
        e
    }

    /// `@FR-R-PushFill`'s record clause — [`Self::push_record_hoisted`] through an open
    /// [`crate::vector::PushWindow`]: the fresh element is the window's next slot, addressed
    /// off the held base with no store resolved, zeroed there when `ZERO` (the heap and
    /// struct-enum clauses' prefill), and the window's length is bumped by the group's
    /// FINISH, not here — the element is invisible until then, as with the header form.
    /// A window at capacity takes the growth arm: the record's length synced, the runtime's
    /// append, a fresh header and window.
    ///
    /// # Safety
    /// The window's base addresses element 0 of the vector `p` describes, in a store the
    /// loop cannot grow but through this call (the emitter's admission).
    ///
    /// # Panics
    /// Under `VERIFY`, when the frozen header disagrees with the vector.
    ///
    /// `#[inline(always)]` is load-bearing (`@FR-R-Cold`'s inverse): the fast path is a
    /// compare, a zero and three stores, yet left to LLVM it stayed a call per mint —
    /// measured 23.4 µs against 21.0 with the body inlined on the consumer bench's
    /// `enum_match` (3 000 mints).  The growth arm is outlined beside it.
    #[allow(clippy::inline_always)] // measured, not habitual — see the doc paragraph above
    #[inline(always)]
    pub unsafe fn push_record_windowed<const ZERO: bool, const VERIFY: bool>(
        &mut self,
        p: &mut crate::vector::PushHeader,
        w: &mut crate::vector::PushWindow,
        db: &crate::keys::DbRef,
        size: u32,
    ) -> crate::keys::DbRef {
        // An absent vector's window has capacity 0 (`push_window`), so one test covers it.
        if w.len >= w.cap {
            *w = self.push_record_window_grow(p, w.len, db, size);
        }
        if VERIFY {
            self.push_window_verify(p, *w, db, size);
        }
        self.records_created += 1;
        if ZERO {
            // SAFETY: `len < cap` slots of `size` bytes fit the record the base addresses.
            unsafe {
                std::ptr::write_bytes(w.base.add(w.len as usize * size as usize), 0, size as usize)
            };
        }
        // The slot's position needs no overflow test: `len < cap` after the test above,
        // and `cap` elements of `size` bytes are the record's own extent, a `u32`.
        crate::keys::DbRef {
            store_nr: p.h.store_nr,
            rec: p.h.rec,
            pos: w.len * size + 8,
        }
    }

    /// The growth arm of [`Self::push_record_windowed`], outlined (`@FR-R-Cold`): the
    /// record's length synced first (the reservation reads it), one element's room claimed
    /// through the runtime's own growth, and a fresh header and window answered by value.
    #[cold]
    #[inline(never)]
    fn push_record_window_grow(
        &mut self,
        p: &mut crate::vector::PushHeader,
        len: u32,
        db: &crate::keys::DbRef,
        size: u32,
    ) -> crate::vector::PushWindow {
        self.push_window_sync(p, len);
        crate::vector::reserve_more(db, 1, size, &mut self.allocations);
        *p = crate::vector::push_header(db, &self.allocations);
        crate::vector::push_window(p, size, &self.allocations)
    }

    /// The finish half of [`Self::push_record_hoisted`]: the length bump, written to BOTH
    /// the header and the record — the one step that makes the element visible, matching
    /// `record_finish`'s `vector_finish` for the unfused group.
    ///
    /// # Panics
    ///
    /// Under `VERIFY`, when the header disagrees with `db` at the bump — a builder
    /// between the slot and the finish that moved the vector is caught here.
    pub fn push_record_finish<const VERIFY: bool>(
        &mut self,
        p: &mut crate::vector::PushHeader,
        db: &crate::keys::DbRef,
    ) {
        if VERIFY {
            // At entry the length has not been bumped yet, so a fresh derivation still reads
            // the current length — header and record agree on every field here unless something
            // between the slot and the finish moved the vector.
            assert_eq!(
                *p,
                crate::vector::push_header(db, &self.allocations),
                "hoisted record-push header is stale at the finish — the element's builder moved the vector"
            );
        }
        // An ABSENT owner — the append answered the null element, because the record that
        // holds the vector field is itself null (`m.ps += […]` through a null `m`) — has no
        // length to bump: `vector_finish` returns on it, and so does this.  A header whose
        // record is 0 here can be nothing else, since a growth step that claimed a record
        // re-derived the header with it.
        if p.h.rec == 0 {
            return;
        }
        p.h.len += 1;
        self.allocations[p.h.store_nr as usize].write::<u32>(p.h.rec, 4, p.h.len);
    }

    /// [`Self::clear_vector_release`] for a vector whose element owns no heap, which the
    /// emitter knows from the type (`@FR-H-ClearRelease`): a foreign view dropped as there,
    /// otherwise the length reset that clear arrives at after asking the type table.
    #[inline]
    pub fn clear_vector_plain(&mut self, db: &crate::keys::DbRef) {
        if !db.is_null()
            && (db.store_nr as usize) < self.allocations.len()
            && self.allocations[db.store_nr as usize].is_foreign()
        {
            self.allocations[db.store_nr as usize].release_foreign();
            return;
        }
        crate::vector::clear_vector(db, &mut self.allocations);
    }

    /// @PLN157 / loft's oldest deferred TODO (`@FR-H-ClearRelease`, formal/heap.md) — the
    /// clear a REUSED vector owes: `vector::clear_vector` is a LENGTH RESET, sound
    /// wherever the vector's store dies right after (every use it was written for) and
    /// unsound for a vector that OUTLIVES the clear — the shape-A return buffer the ABI
    /// reuses across calls, or a long-lived local cleared per frame — where each clear
    /// strands the previous elements' owned heap in a store that never dies (~357 KB per
    /// `fronds` call, unbounded; measured on both architectures).
    ///
    /// The release arm exists for the STORE-ROOT vector (`rec == 1 && pos == 8`, the
    /// shape `OpDatabase` mints): it is the one shape that outlives calls, and its
    /// element type is readable from the store's own `known_type`.  A FIELD vector
    /// keeps the plain reset — its store dies with its owner (the recorded residual).
    /// A placed § V-j buffer is never record 1 (the host's own vector is), so it keeps
    /// the reset too: its elements are moved out (zeroed) or record-level freed.
    /// The gate is the ELEMENT TYPE, read from the layout (`owns_heap`), so there is no
    /// predicate to drift: scalar and no-heap elements pay exactly the old reset.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub fn clear_vector_release(&mut self, db: &crate::keys::DbRef) {
        // @PLN174 F4b — a local bound to a VIEW of foreign bytes: the clear drops the view
        // and the store is an ordinary, writable, empty one again, so the rebind or the
        // literal that follows `s = m[a..b]` never meets the foreign refusal.  Nothing else
        // to release: a view holds no record.
        if !db.is_null()
            && (db.store_nr as usize) < self.allocations.len()
            && self.allocations[db.store_nr as usize].is_foreign()
        {
            self.allocations[db.store_nr as usize].release_foreign();
            return;
        }
        // `LOFT_NO_CLEAR_RELEASE=1` restores the pre-fix pure length reset — the bisect
        // step for a double free or a wrong value at a cleared vector on either backend.
        // `LOFT_NO_ARRAY_CLEAR_RELEASE=1` keeps that reset for a by-reference vector alone,
        // whose element records it then leaves in the store (`@FR-H-ClearRelease`).
        fn array_clear_release() -> bool {
            static F: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            *F.get_or_init(|| !std::env::var("LOFT_NO_ARRAY_CLEAR_RELEASE").is_ok_and(|v| v != "0"))
        }
        fn release_enabled() -> bool {
            static F: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            *F.get_or_init(|| !std::env::var("LOFT_NO_CLEAR_RELEASE").is_ok_and(|v| v != "0"))
        }
        if !release_enabled() {
            crate::vector::clear_vector(db, &mut self.allocations);
            return;
        }
        // A vector already empty — no record, or a record of length 0 — has nothing to release
        // and its clear is nothing: no store reset, no record made again (`loft_vec_clear_release`,
        // STORE_MODEL.md D19f).  An absent slot still takes the clear, which makes it present.
        // `LOFT_NO_EMPTY_CLEAR_SKIP=1` resets the store again: the before-half of the A/B.
        if crate::keys::empty_clear_skip_enabled()
            && !db.is_null()
            && (db.store_nr as usize) < self.allocations.len()
            && db.pos != 0
        {
            let store = &self.allocations[db.store_nr as usize];
            let cur = store.get_u32_raw(db.rec, db.pos);
            if cur == 0 {
                return;
            }
            if cur != u32::MAX {
                let rec = store.collection_rec(db.rec, db.pos);
                if rec != 0 && store.get_u32_raw(rec, 4) == 0 {
                    return;
                }
            }
        }
        // Cached like the switch above: this runs on every clear of a reused vector,
        // avoiding an uncached `getenv` on the hot clear path.
        fn trace_enabled() -> bool {
            static F: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            *F.get_or_init(|| std::env::var("LOFT_TRACE_CLEAR").is_ok())
        }
        // The vector's element type, derived ONCE here for the trace and the release alike —
        // so what the trace prints is what the release acts on.  Only a ROOT record (rec 1)
        // of a live store can be placed: a record that is not the root carries no type word.
        let root = !db.is_null() && db.rec == 1 && (db.store_nr as usize) < self.allocations.len();
        // `by_ref`: an `array<T>` / `ordered<T[k]>` (a linked element laid out by reference,
        // `@C145`) — its slots name records of their own in this store, so as the store's
        // one-field root it owns heap whatever its element type holds, and its store is reset
        // like any other; a slot is a 4-byte record number.
        let (kt, one_field_vector, elem, by_ref) = if root {
            let kt = self.allocations[db.store_nr as usize].known_type;
            let one_field_vector = kt != u16::MAX
                && (kt as usize) < self.types.len()
                && matches!(&self.types[kt as usize].parts,
                        crate::database::Parts::Struct(f) if f.len() == 1);
            // The vector's type: the wrapper's one field, or — on any other struct ROOT —
            // the field whose position `db` names, so clearing a vector field of a multi-field
            // root record releases its elements' owned heap inside the store.  A record that
            // is not the root carries no type word, so a vector field of a NESTED record keeps
            // the plain reset.
            let vec_tp = if one_field_vector {
                self.field_type(kt, 0)
            } else if kt != u16::MAX
                && (kt as usize) < self.types.len()
                && let crate::database::Parts::Struct(fields) = &self.types[kt as usize].parts
                && let Ok(pos) = u16::try_from(db.pos)
            {
                // A field's position is relative to the record's data, which begins after
                // the 8-byte record header (the type word at offset 4) — the same `8` the
                // element walk below adds to reach a vector's first element.
                (0..fields.len())
                    .map(|i| i as u16)
                    .find(|&i| self.field_position(kt, i).checked_add(8) == Some(pos))
                    .map_or(u16::MAX, |i| self.field_type(kt, i))
            } else {
                u16::MAX
            };
            let parts = (vec_tp != u16::MAX && (vec_tp as usize) < self.types.len())
                .then(|| &self.types[vec_tp as usize].parts);
            let is_vector = matches!(parts, Some(crate::database::Parts::Vector(_)));
            let by_ref = array_clear_release()
                && matches!(
                    parts,
                    Some(crate::database::Parts::Array(_) | crate::database::Parts::Ordered(..))
                );
            let elem = if is_vector || by_ref {
                self.content(vec_tp)
            } else {
                u16::MAX
            };
            (kt, one_field_vector, elem, by_ref)
        } else {
            (u16::MAX, false, u16::MAX, false)
        };
        if trace_enabled() {
            // On a multi-field root the positions the schema gives its fields, beside
            // `db.pos`, so a field the clear cannot place is visible as such.
            let fields: Vec<(u16, u16)> = match kt {
                u16::MAX => Vec::new(),
                _ => match &self.types[kt as usize].parts {
                    crate::database::Parts::Struct(f) if f.len() > 1 => (0..f.len() as u16)
                        .map(|i| (self.field_position(kt, i), self.field_type(kt, i)))
                        .collect(),
                    _ => Vec::new(),
                },
            };
            eprintln!(
                "[clear] store={} rec={} pos={} kt={} elem={} owns_heap={} fields(pos,tp)={fields:?}",
                db.store_nr,
                db.rec,
                db.pos,
                kt,
                elem,
                elem != u16::MAX && self.owns_heap(elem)
            );
        }
        if root {
            // The shape, not a byte offset: the store's root record is a
            // `main_vector<T>` WRAPPER — one field, and that field is the vector — which
            // is exactly what `OpDatabase` mints for a vector local or a return buffer,
            // and the only shape that outlives a call.  The wrapper's field is at `pos` 8
            // on every backend (`@FR-H-ClearRelease`, one position).  Any other root —
            // a user struct with collection fields, a placed § V-j buffer (never record
            // 1) — keeps the plain reset.

            if one_field_vector
                && elem != u16::MAX
                && (by_ref || self.owns_heap(elem))
                && crate::keys::store_reset_clear_enabled()
                && self.allocations[db.store_nr as usize].root_owns_extent()
            {
                // @PLN157 § V-ag — the vector is this store's ROOT, so everything in the
                // store was claimed inside it (`@FR-H-RootExtent`) and the whole extent is
                // dead here.  Reset the store and re-establish the two records the
                // element walk would have left:
                // the root wrapper, and the vector's own record at length zero.  A cleared
                // vector must stay PRESENT — an absent heap value is falsy where an empty
                // one is true — so dropping the record instead would change what `if v`
                // answers.  Both claims bump on a fresh store, so this is O(1) against the
                // walk's delete per element.
                let elem_size = if by_ref {
                    4
                } else {
                    u32::from(self.size(elem))
                };
                let words = 1 + u32::from(self.size(kt)).div_ceil(8);
                // The reset skips the element walk, and with it each element's death: a
                // `File` among them releases its handle here (`@FR-H-Handle`).
                #[cfg(not(host_fs))]
                self.release_file_leases(db);
                // @PLN157 § V-ai — the capacity the previous fill reached, read off the
                // record the reset is about to drop.  The buffer is reused across calls
                // (`@FR-R-Reuse`) and the store already holds this extent
                // (`@FR-H-RootExtent`), so starting the re-established vector there
                // runs the growth ladder once per buffer rather than once per call.
                // Each rung of that ladder frees a block into the store, and one freed
                // block takes every later claim off `bump_tail` and into the free tree.
                // Switched off, the fresh vector's room instead: the START room its first push
                // would take (`@FR-Col-Capacity`, `vector::grown_elems`).
                let reached = if crate::keys::reset_capacity_enabled() {
                    crate::vector::reached_capacity(db, elem_size, &self.allocations)
                } else {
                    crate::vector::grown_elems(1, elem_size)
                };
                crate::walks::cleared_mode(db, &mut self.allocations, true);
                {
                    let store = &mut self.allocations[db.store_nr as usize];
                    // `@FR-H-Removed` — a record a stored reference named is removed with the
                    // rest, and its position stays out of every later claim, as the reset of
                    // a store `OpDatabase` makes again keeps it.
                    let kept = store.kept_positions();
                    store.init();
                    let root = store.claim(words);
                    debug_assert_eq!(root, 1, "a fresh store's first claim is its root record");
                    store.zero_fill(root);
                    store.set_u32_raw(root, 4, u32::from(kt));
                    store.entomb_kept(&kept);
                }
                // The vector's own record comes back through its one constructor, so the
                // capacity ladder and the length word are not re-spelled here.
                crate::vector::pre_alloc_vector(db, reached, elem_size, &mut self.allocations);
                if trace_enabled() {
                    eprintln!(
                        "[clear] reset store={} size={elem_size} cap={}",
                        db.store_nr,
                        crate::vector::reached_capacity(db, elem_size, &self.allocations)
                    );
                }
                return;
            }
            // A by-reference vector anywhere else keeps the plain reset: as a field beside
            // another collection over its element it is a member of a linked group
            // (`@FR-Col-Group`), whose records the other members still hold.
            if !by_ref && elem != u16::MAX && self.owns_heap(elem) {
                let len = crate::vector::length_vector(db, &self.allocations);
                let size = u32::from(self.size(elem));
                let v_rec = self.store(db).collection_rec(db.rec, db.pos);
                if v_rec != 0 {
                    for i in 0..len {
                        let e = crate::keys::DbRef {
                            store_nr: db.store_nr,
                            rec: v_rec,
                            pos: 8 + i * size,
                        };
                        self.remove_claims(&e, elem);
                    }
                }
            }
        }
        crate::vector::clear_vector(db, &mut self.allocations);
    }

    /// Free a PLACED buffer record inside a store that lives on: the deep release of what the record still owns (elements the loop did not
    /// move — a `break` leaves them), then the record's own block.  The free `OpFreeRef`
    /// performed for a fresh-store buffer released the whole STORE; a placed buffer's store
    /// is the destination's and must survive.
    pub fn free_record_in(&mut self, db: &crate::keys::DbRef, db_tp: u16) {
        if db.store_nr == u16::MAX
            || db.rec == 0
            || (db.store_nr as usize) >= self.allocations.len()
        {
            return;
        }
        // @PLN164 B2 (`@FR-R-Place`) — a record at 1@8 is a store's ROOT, the shape
        // `OpDatabase` mints and the one a placed buffer never is (the host's own root
        // holds it).  It arrives here from `OpFreeRecordIn` when the placing host was
        // absent at the call and the buffer took a store of its own instead; releasing
        // the block alone would strand that store, so the whole store goes.
        if db.rec == 1 && db.pos == 8 {
            self.free(db);
            return;
        }
        self.remove_claims(db, db_tp);
        self.allocations[db.store_nr as usize].delete(db.rec);
    }

    /// The element type of the collection a store's ROOT record wraps — the one-field
    /// shape `OpDatabase` mints for a vector local or a return buffer, which a user struct
    /// of one vector field shares — or `None` for any other root.  `@FR-H-RootExtent` is a
    /// claim about exactly these stores.
    fn root_vector_element(&self, store_nr: u16) -> Option<u16> {
        self.root_vector_element_of(self.allocations.get(store_nr as usize)?.known_type)
    }

    /// [`root_vector_element`](Stores::root_vector_element) for a store whose root is minted
    /// as `kt` — what the C backend asks of a placement's host when it writes the program.
    pub(crate) fn root_vector_element_of(&self, kt: u16) -> Option<u16> {
        let crate::database::Parts::Struct(fields) = &self.types.get(kt as usize)?.parts else {
            return None;
        };
        if fields.len() != 1 {
            return None;
        }
        let vec_tp = self.field_type(kt, 0);
        match self.types.get(vec_tp as usize)?.parts {
            crate::database::Parts::Vector(_) => Some(self.content(vec_tp)),
            _ => None,
        }
    }

    /// @PLN164 B2 (`@FR-R-Place`) — claim a `db_tp` RECORD inside `host`'s store as the
    /// return buffer of a call whose result will live in a field of a record in that
    /// store, prefilled exactly as `OpDatabase` prefills a fresh-store buffer (the type
    /// tag, a zeroed span, the declared defaults through the `@FR-R-Prefill` image).  The
    /// callee then writes its literal into it through the "caller offered a record" guard
    /// and the later store into the destination is a relocation within one store
    /// (`move_record_out`).  Answers a fresh-STORE buffer when the host is absent: the
    /// placement is an optimisation of where the record lives, never of whether the call
    /// gets a buffer, and `free_record_in` releases that shape whole.
    #[must_use]
    pub fn place_record_prefilled(
        &mut self,
        host: &crate::keys::DbRef,
        db_tp: u16,
    ) -> crate::keys::DbRef {
        let size = self.enum_parent_size(db_tp);
        let words = 1 + u32::from(size).div_ceil(8);
        let r = if host.store_nr == u16::MAX
            || host.rec == 0
            || (host.store_nr as usize) >= self.allocations.len()
        {
            let fresh = self.null();
            self.clear(&fresh);
            let r = self.claim(&fresh, words);
            self.allocations[r.store_nr as usize].set_known_type(db_tp);
            self.store_mut(&r).zero_fill(r.rec);
            r
        } else {
            let r = self.claim(host, words);
            self.store_mut(&r).zero_range(r.rec, 8, u32::from(size));
            // `@FR-H-RootExtent` — a record that is not an element of the host store's root
            // collection breaks "the root's extent is the store's" while it lives, so a clear
            // must not reset the store under it.
            if self
                .root_vector_element(host.store_nr)
                .is_some_and(|elem| elem != db_tp)
            {
                self.allocations[r.store_nr as usize].note_placed_foreign(r.rec);
            }
            r
        };
        self.store_mut(&r).set_u32_raw(r.rec, 4, u32::from(db_tp));
        self.set_default_value(db_tp, &r);
        if crate::keys::trace_db() {
            eprintln!(
                "[db] OpPlaceRecord host=#{}@{} db_tp={db_tp} placed=#{}@{},{} size={size}",
                host.store_nr, host.rec, r.store_nr, r.rec, r.pos
            );
        }
        r
    }

    /// `(R-ExitVector)` — the exit literal takes a local vector by a HANDLE MOVE: the
    /// vector's record number leaves the wrapper's slot for the literal's field slot and the
    /// source slot is zeroed, so nothing an element owns moves.  Same store only, and only
    /// into an EMPTY slot; otherwise it is the element copy the rule replaced (`vector_add`),
    /// with the source left for its wrapper's release.  A null or empty source moves nothing.
    ///
    /// # Panics
    ///
    /// Under `LOFT_HOIST_VERIFY=1` when the two slots do not share a store — the placement
    /// that put the wrapper in the buffer's store did not happen.  Never otherwise.
    pub fn move_vector(&mut self, dst: &crate::keys::DbRef, src: &crate::keys::DbRef, tp: u16) {
        if src.store_nr == u16::MAX
            || src.rec == 0
            || dst.store_nr == u16::MAX
            || dst.rec == 0
            || (src.store_nr as usize) >= self.allocations.len()
            || (dst.store_nr as usize) >= self.allocations.len()
        {
            return;
        }
        let h = self.allocations[src.store_nr as usize].collection_rec(src.rec, src.pos);
        if h == 0 {
            return;
        }
        let d = self.allocations[dst.store_nr as usize].collection_rec(dst.rec, dst.pos);
        if src.store_nr == dst.store_nr && d == 0 {
            let store = &mut self.allocations[src.store_nr as usize];
            store.set_u32_raw(dst.rec, dst.pos, h);
            store.set_u32_raw(src.rec, src.pos, 0);
            return;
        }
        assert!(
            !crate::keys::hoist_verify(),
            "vector move across stores (#{}→#{}) or into a filled slot — the wrapper was not placed in the buffer's store",
            src.store_nr,
            dst.store_nr
        );
        self.vector_add(dst, src, tp);
    }

    /// @PLN164 B2 (`@FR-R-MoveLast`) — the last-use store of an OWNED record local into a
    /// field, CONSUMING the source: when source and destination share a store the record's
    /// bytes RELOCATE — its heap handles keep their claims because a handle never names a
    /// store — and the source's block is released on the spot, one O(1) delete; nothing is
    /// zeroed, because the IR sets the local to null right after this op and its exit free
    /// is null-guarded, so no later walk ever reads the block.  Across stores it is
    /// `OpCopyRecord`'s deep copy, which is what the rule says a cross-store move already
    /// costs, and the source is then released whole (it is a store-root buffer: the only
    /// cross-store source the placement produces is the fresh store a null host fell back
    /// to).  A null place on either side is nothing to do, as it is for the copy
    /// (`@FR-L-Null`).
    ///
    /// # Panics
    ///
    /// Under `LOFT_HOIST_VERIFY=1`, when a PLACED source and its destination do NOT share
    /// a store — the placement's whole claim, so the verifying build says so.
    /// `OpMoveField` (`@FR-R-MoveLast`'s field clause): the `tp` record's bytes at `src`
    /// relocate into `dst` and the source bytes are zeroed — the heap handles keep their
    /// claims, and the record that held them (a placed buffer refilled on the next turn, a
    /// wrapper whose scalars are read after) keeps its block and owns nothing of what moved.
    /// Across stores the handles cannot travel: the copy is deep and the source's heap is
    /// released, the same end state by the longer road.  Null-guarded like every record op.
    /// `OpDemoteRec` — `@FR-R-Demote` in one step: `r`'s record bytes go into a fresh child
    /// record of `r`'s store (its heap handles with them: the same store, nothing re-claimed),
    /// `r`'s record is zeroed, and the out-of-line field at `fld` names the child.
    pub fn demote_rec(&mut self, r: &crate::keys::DbRef, fld: u16, tp: u16) {
        if r.store_nr == u16::MAX || r.rec == 0 || (r.store_nr as usize) >= self.allocations.len() {
            return;
        }
        let size = u32::from(self.size(tp));
        let words = self.child_rec_words(tp);
        let c = self.allocations[r.store_nr as usize].claim(words);
        let child = crate::keys::DbRef {
            store_nr: r.store_nr,
            rec: c,
            pos: 8,
        };
        self.copy_block(r, &child, size);
        self.allocations[r.store_nr as usize].zero_range(r.rec, r.pos, size);
        self.store_mut(r)
            .set_u32_raw(r.rec, r.pos + u32::from(fld), c);
    }

    /// `OpStoreBuf` ([`crate::keys::store_buf`]).
    #[must_use]
    pub fn store_buf(&self, host: &crate::keys::DbRef) -> crate::keys::DbRef {
        crate::keys::store_buf(host)
    }

    /// `OpStoreBufOnly` (`@FR-R-HostStore`'s result clause): `buf` when it names a store and
    /// no record, else null — a record a caller offered is never written.
    pub fn store_buf_only(&self, buf: &crate::keys::DbRef) -> crate::keys::DbRef {
        if crate::keys::is_store_buf(buf) {
            *buf
        } else {
            crate::keys::DbRef::NULL
        }
    }

    /// `OpReleaseRecIfDistinct` (`@FR-R-HostStore`'s result clause) — `rec` is a result its
    /// function drops.  In a store of its own it goes whole, as `OpFreeRefIfDistinct` frees it;
    /// in the answer's store it is released with what it owns and the store lives on for the
    /// answer.  Null, a store buffer and the answer itself release nothing.
    pub fn release_rec_if_distinct(
        &mut self,
        rec: &crate::keys::DbRef,
        answer: &crate::keys::DbRef,
        tp: u16,
    ) {
        if rec.store_nr == u16::MAX
            || rec.rec == 0
            || (rec.store_nr as usize) >= self.allocations.len()
        {
            return;
        }
        if rec.store_nr != answer.store_nr {
            self.free_displaced(rec, answer);
            return;
        }
        if rec.rec == answer.rec {
            return;
        }
        self.remove_claims(rec, tp);
        self.store_mut(rec).delete(rec.rec);
    }

    /// `OpDatabase` on a store buffer (`@FR-R-HostStore`): a `tp` record claimed in the
    /// buffer's store, its bytes the type's defaults.
    pub fn claim_in_store_buf(&mut self, buf: &crate::keys::DbRef, tp: u16) -> crate::keys::DbRef {
        let words = self.child_rec_words(tp);
        let rec = self.allocations[buf.store_nr as usize].claim(words);
        let r = crate::keys::DbRef {
            store_nr: buf.store_nr,
            rec,
            pos: 8,
        };
        self.set_default_value(tp, &r);
        r
    }

    /// `OpAdoptChildRec` — `field` takes `value` by its number when `value` is a record of the
    /// field's store (the callee claimed it in the buffer, or it is the child already held,
    /// which is left as it is); any other value is `set_child_rec`'s copy.
    pub fn adopt_child_rec(
        &mut self,
        field: &crate::keys::DbRef,
        value: &crate::keys::DbRef,
        tp: u16,
    ) {
        if field.store_nr == u16::MAX
            || field.rec == 0
            || value.store_nr != field.store_nr
            || value.rec == 0
            || value.pos != 8
        {
            self.set_child_rec(field, value, tp);
            return;
        }
        let old = self.store(field).get_u32_raw(field.rec, field.pos);
        if old == value.rec {
            return;
        }
        self.store_mut(field)
            .set_u32_raw(field.rec, field.pos, value.rec);
        if old != 0 {
            let o = crate::keys::DbRef {
                store_nr: field.store_nr,
                rec: old,
                pos: 8,
            };
            self.remove_claims(&o, tp);
            self.store_mut(field).delete(old);
        }
    }

    /// `OpMoveChildRec` — `field` takes the child record the field `src` names by its number;
    /// `src` lies inside the record `field` holds, and is cleared, so the release of that
    /// record — what it still owns — leaves the moved subtree alone.
    pub fn move_child_rec(
        &mut self,
        field: &crate::keys::DbRef,
        src: &crate::keys::DbRef,
        tp: u16,
    ) {
        if field.store_nr == u16::MAX || field.rec == 0 {
            return;
        }
        let old = self.store(field).get_u32_raw(field.rec, field.pos);
        let moved = if src.store_nr == u16::MAX || src.rec == 0 {
            0
        } else {
            self.store(src).get_u32_raw(src.rec, src.pos)
        };
        if moved != 0 {
            self.store_mut(src).set_u32_raw(src.rec, src.pos, 0);
        }
        self.store_mut(field)
            .set_u32_raw(field.rec, field.pos, moved);
        if old != 0 && old != moved {
            let o = crate::keys::DbRef {
                store_nr: field.store_nr,
                rec: old,
                pos: 8,
            };
            self.remove_claims(&o, tp);
            self.store_mut(field).delete(old);
        }
    }

    /// `OpChildRecInPlace` — the child record a literal is written into: the present child,
    /// what it owns released and its bytes reset to `tp`'s defaults (its number kept), else a
    /// fresh child where the field is absent.
    pub fn child_rec_in_place(
        &mut self,
        field: &crate::keys::DbRef,
        tp: u16,
    ) -> crate::keys::DbRef {
        if field.store_nr == u16::MAX || field.rec == 0 {
            return crate::keys::DbRef::NULL;
        }
        let old = self.store(field).get_u32_raw(field.rec, field.pos);
        if old == 0 {
            return self.new_child_rec(field, tp);
        }
        let o = crate::keys::DbRef {
            store_nr: field.store_nr,
            rec: old,
            pos: 8,
        };
        self.remove_claims(&o, tp);
        self.set_default_value(tp, &o);
        o
    }

    pub fn move_field_out(&mut self, src: &crate::keys::DbRef, dst: &crate::keys::DbRef, tp: u16) {
        if src.store_nr == u16::MAX
            || src.rec == 0
            || dst.store_nr == u16::MAX
            || dst.rec == 0
            || (src.store_nr as usize) >= self.allocations.len()
            || (dst.store_nr as usize) >= self.allocations.len()
        {
            return;
        }
        let size = u32::from(self.size(tp));
        if src.store_nr == dst.store_nr {
            self.copy_block(src, dst, size);
            self.allocations[src.store_nr as usize].zero_range(src.rec, src.pos, size);
            return;
        }
        self.copy_block(src, dst, size);
        self.copy_claims(src, dst, tp);
        self.remove_claims(src, tp);
        self.allocations[src.store_nr as usize].zero_range(src.rec, src.pos, size);
    }

    /// `(R-MoveLast)` — the last-use store of an owned record local into a field: a
    /// relocation within one store, the deep copy across two.
    ///
    /// # Panics
    ///
    /// Under `LOFT_HOIST_VERIFY=1` when a placed buffer that is not a store root is moved
    /// across stores — the placement that should have put it in the destination's store did
    /// not happen.  Never otherwise.
    pub fn move_record_out(&mut self, src: &crate::keys::DbRef, dst: &crate::keys::DbRef, tp: u16) {
        if src.store_nr == u16::MAX
            || src.rec == 0
            || dst.store_nr == u16::MAX
            || dst.rec == 0
            || (src.store_nr as usize) >= self.allocations.len()
            || (dst.store_nr as usize) >= self.allocations.len()
        {
            return;
        }
        let size = u32::from(self.size(tp));
        if src.store_nr != dst.store_nr {
            fn verify_enabled() -> bool {
                static F: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
                *F.get_or_init(|| std::env::var("LOFT_HOIST_VERIFY").is_ok_and(|v| v != "0"))
            }
            assert!(
                !verify_enabled() || src.rec == 1,
                "OpMoveRecord across stores: a placed buffer #{}@{} moved into #{}@{}",
                src.store_nr,
                src.rec,
                dst.store_nr,
                dst.rec
            );
            self.remove_claims(dst, tp);
            self.copy_block(src, dst, size);
            self.copy_claims(src, dst, tp);
            self.free_record_in(src, tp);
            return;
        }
        self.remove_claims(dst, tp);
        self.copy_block(src, dst, size);
        self.allocations[src.store_nr as usize].delete(src.rec);
    }

    /// Stores-side counterpart of `State::vec_ref_or_raise`.  Same body; native
    /// rewriter translates `s.vec_ref_or_raise(...)` →
    /// `stores.vec_ref_or_raise_runtime(...)`.
    #[must_use]
    pub fn vec_ref_or_raise_runtime(
        &mut self,
        db: &crate::keys::DbRef,
        index: i64,
    ) -> crate::keys::DbRef {
        let inner = self.vec_get_or_raise_runtime(db, 4, index);
        // `get_ref` already short-circuits to a null DbRef when
        // `inner.rec == 0`, so no extra guard is needed.
        self.get_ref(&inner, 0)
    }

    /// Stores-side counterpart of `State::text_char_or_raise`.  Same body; native
    /// rewriter translates `s.text_char_or_raise(...)` →
    /// `stores.text_char_or_raise_runtime(...)`.
    #[must_use]
    pub fn text_char_or_raise_runtime(&mut self, val: &str, index: i64) -> char {
        let len = val.len() as i64;
        let normalized = if index < 0 { index + len } else { index };
        if normalized < 0 {
            self.raise_recoverable_runtime(crate::runtime_error::RuntimeErrorKind::NegativeIndex {
                idx: index,
            });
            return char::from(0);
        }
        if normalized >= len {
            self.raise_recoverable_runtime(
                crate::runtime_error::RuntimeErrorKind::IndexOutOfBounds {
                    idx: index,
                    len: len as u32,
                },
            );
            return char::from(0);
        }
        crate::ops::text_character(val, index)
    }

    /// Return a `Str` pointing into the constant store.  Native-mode counterpart
    /// to `State::string_from_const_store`, which pushes the `Str` onto the
    /// bytecode interpreter's stack.  Native code reads the value directly via
    /// the `#rust"…"` template substitution `s.string_from_const_store` →
    /// `stores.string_from_const_store`.
    #[must_use]
    pub fn string_from_const_store(&self, rec: u32, _pos: u32) -> crate::keys::Str {
        let store = &self.allocations[CONST_STORE as usize];
        let len = store.get_u32_raw(rec, 4);
        let ptr = unsafe { store.ptr.offset(rec as isize * 8 + 8) };
        crate::keys::Str { ptr, len }
    }

    /// `_runtime` peer of [`Self::string_from_const_store`] — the
    /// native codegen substitution rewrites
    /// `s.string_from_const_store(` to `stores.string_from_const_store_runtime(`
    /// to break the substring chain (see `const_ref_at_runtime`).
    #[must_use]
    pub fn string_from_const_store_runtime(&self, rec: u32, pos: u32) -> crate::keys::Str {
        self.string_from_const_store(rec, pos)
    }

    /// `const_refs[d_nr]` for code that only has `&mut Stores` — the counterpart of
    /// `State::const_ref_at`.
    #[must_use]
    pub fn const_ref_at_runtime(&self, d_nr: usize) -> DbRef {
        self.const_refs[d_nr]
    }

    #[must_use]
    pub fn get<T: 'static + Copy>(&mut self, stack: &mut DbRef) -> T {
        // Pop the value's STEPPED span (8-rounded in aligned mode) so a native
        // arg occupying a stepped slot is reached at its aligned offset;
        // identity (real `size_of`) when aligned mode is off.
        let step = crate::call_frames::aligned_stack_step(size_of::<T>() as u32);
        debug_assert!(
            stack.pos >= step,
            "Stack underflow in get<{}>: stack.pos={} but need {} bytes",
            std::any::type_name::<T>(),
            stack.pos,
            step,
        );
        stack.pos -= step;
        let r = self.store(stack).read::<T>(stack.rec, stack.pos);
        #[cfg(debug_assertions)]
        {
            if std::any::TypeId::of::<T>() == std::any::TypeId::of::<DbRef>() {
                let db: &DbRef = unsafe { &*(std::ptr::from_ref(&r).cast::<DbRef>()) };
                debug_assert!(
                    db.store_nr == u16::MAX || (db.store_nr as usize) < self.allocations.len(),
                    "get<DbRef>: OOB store_nr={} (allocations.len()={}) \
                     rec={} pos={} — corrupt DbRef on stack",
                    db.store_nr,
                    self.allocations.len(),
                    db.rec,
                    db.pos,
                );
            }
        }
        r
    }

    pub fn put<T: 'static>(&mut self, stack: &mut DbRef, val: T) {
        #[cfg(debug_assertions)]
        {
            if std::any::TypeId::of::<T>() == std::any::TypeId::of::<DbRef>() {
                let db: &DbRef = unsafe { &*(&val as *const T as *const DbRef) };
                debug_assert!(
                    db.store_nr == u16::MAX || (db.store_nr as usize) < self.allocations.len(),
                    "put<DbRef>: OOB store_nr={} (allocations.len()={}) \
                     rec={} pos={} — corrupt DbRef being pushed",
                    db.store_nr,
                    self.allocations.len(),
                    db.rec,
                    db.pos,
                );
            }
        }
        let m = self.store_mut(stack).addr_mut::<T>(stack.rec, stack.pos);
        *m = val;
        // Push the value's STEPPED span so a native result lands at the aligned
        // slot the caller's codegen expects; identity when aligned mode is off.
        stack.pos += crate::call_frames::aligned_stack_step(size_of::<T>() as u32);
    }

    /// Look up a type by index, panicking with a diagnostic if the index is out of range.
    ///
    /// # Panics
    /// Panics if `nr` is out of range for the types table.
    #[must_use]
    pub fn get_type(&self, nr: u16) -> &Type {
        self.types.get(nr as usize).unwrap_or_else(|| {
            panic!(
                "type index {} out of range (total: {})",
                nr,
                self.types.len()
            )
        })
    }
}

/// The single record renderer — one schema walk, four output modes selected by the
/// flags below.  Each mode shares the traversal (the `Parts` dispatch, the null-skipping
/// field loop, the `next()` vector loop) and differs only at the emission points:
///
/// - **loft** — re-parseable native source (`TypeName{field: value}`, `Enum.Variant`,
///   quoted+escaped text, forced-decimal floats).  Backs `Stores::show_loft`, the
///   round-tripping own-format serializer (@PLN12 REPL.X / live data migration).
/// - **json** — RFC 8259 JSON.  Backs `T.to_json()`.
/// - debug (neither flag) — bare `{ field: value }`, the pretty inspector form.
/// - **dump** — the structured trace form with `#store.rec` references, `compact`
///   single-line option, and depth/element **limits** (the old `DumpDb`).  Backs the
///   `LOFT_LOG` execution trace + `tests/dumps/*.txt`.
///
/// `max_depth` / `max_elements` (default `u16::MAX` = unlimited) bound *any* mode — so
/// the loft form can be rendered bounded too (`show_loft_bounded`), the `{clean, bounded}`
/// the debugger's variables panel needs.  `indent` doubles as the nesting depth (it
/// increments exactly once per level), so the limit guards key off it directly.
// The flags are orthogonal output toggles (`pretty` modifies, `json`/`loft`/`dump` select
// the format, `compact` is a dump-only modifier), not a packed state — a mode enum would
// just re-spell the same set while churning every `if self.json/loft/dump` site.
#[allow(clippy::struct_excessive_bools)]
pub struct ShowDb<'a> {
    pub stores: &'a Stores,
    pub store: u16,
    pub rec: u32,
    pub pos: u32,
    pub known_type: u16,
    pub pretty: bool,
    pub json: bool,
    pub loft: bool,
    /// Trace form: `#store.rec` references, `compact`, and the depth/element limits below
    /// are the truncation markers (`{...}` / `...N more`).  Mutually exclusive with
    /// `loft`/`json` (it is the old `DumpDb` mode).
    pub dump: bool,
    /// Single-line dump (spaces instead of newlines) — only meaningful with `dump`.
    pub compact: bool,
    /// Maximum nesting depth before `{...}` / `[N items...]` (`u16::MAX` = unlimited).
    pub max_depth: u16,
    /// Maximum array/vector elements before `...N more` (`u16::MAX` = unlimited).
    pub max_elements: u16,
}

/// `get_type()` with an out-of-range index must panic with a helpful message.
#[test]
#[should_panic(expected = "type index 999 out of range")]
fn get_type_out_of_range_panics() {
    let stores = Stores::new();
    let _ = stores.get_type(999);
}

// These values are for amd64 or arm64 systems.
// It's not possible to test these continuously as these will fail on 32-bit systems.
#[test]
fn sizes() {
    /*
    assert_eq!(size_of::<DbRef>(), 12);
    assert_eq!(size_of::<String>(), 24);
    assert_eq!(size_of::<&str>(), 16);
    */
}
