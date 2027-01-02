// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I61 — Stack slot allocator

//! Per-function variable table and stack slot assignment.
//!
//! Each function being compiled gets a [`Function`] that tracks every
//! variable (name, type, scope, liveness interval, stack slot) and every
//! iterator/loop in the function body.
//!
//! ## Dependency tracking
//!
//! The `dep` field on [`Type`](crate::data::Type) controls ownership:
//! - **empty** → the variable *owns* its heap value (freed at scope exit).
//! - **non-empty** → the variable *borrows* from a parameter listed by
//!   attribute index (not freed — the caller owns the store).
//!
//! [`Function::depend`] adds a dependency when the parser discovers that a
//! local variable borrows from a parameter (e.g. field access on a reference
//! argument).
//!
//! ## Slot assignment
//!
//! After scope analysis, [`assign_slots`] assigns each variable a byte
//! offset on the stack using a two-zone layout:
//! - **Zone 1** (pre-claimed): small types (≤ 16 bytes) packed per-block.
//! - **Zone 2** (sequential): large types (text, references) allocated in
//!   the order they first appear.
//!
//! See `slots.rs` for the algorithm.

mod intervals;
mod slots_v2;
mod validate;
pub(crate) mod walk_replace;

pub use intervals::compute_intervals;
// The aligned V2 allocator is the only allocator; scopes.rs drives
// it directly via `assign_slots_v2` + `apply_v2_result`.
#[allow(unused_imports)]
pub use slots_v2::{AllocatorResult, SlotAssignment, SlotKind, apply_v2_result, assign_slots_v2};
pub use validate::{dump_var_tables, dump_variables};
// Plan-04 Phase 2e: ungate validate_slots so LOFT_SLOT_V2=validate
// shadow mode can invoke it from any build profile (integration
// tests compile against loft without debug_assertions).  The
// call site in state/codegen.rs remains gated on
// `#[cfg(any(debug_assertions, test))]` — validate_slots is
// unconditionally *compiled*, but only *called* automatically
// during unit tests; shadow mode opts in at runtime via env var.
// The profile.dev.package.loft override disables debug_assertions
// in the hot interpreter path; clippy sees no in-crate caller and
// would otherwise flag this re-export.
#[allow(unused_imports)]
pub use validate::{validate_alignment, validate_slots};

use crate::data::{Context, Data, Deps, Type, Value};
use crate::diagnostics::{Level, diagnostic_format};
use crate::keys::DbRef;
use crate::lexer::Lexer;

/// True iff `name` contains at least one uppercase letter and no
/// lowercase letters.  Used by `warn_upper_case_locals` (P246
/// follow-up): `_`, `_foo`, and `123` should NOT trip the warning,
/// but `FOO`, `MAX_SIZE`, `X` should.  Distinct from the parser's
/// `is_upper`, which accepts pure-numeric names like `42` (no
/// lowercase chars at all but also no uppercase).
fn is_upper_case_name(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let mut has_upper = false;
    for c in name.chars() {
        if c.is_lowercase() {
            return false;
        }
        if c.is_uppercase() {
            has_upper = true;
        }
    }
    has_upper
}
/**
This administrates variables and scopes for a specific function.
- The first scope (0) is for function arguments.
- Variables might exist in multiple scopes but not with different types.
- We allow for variables to move to a higher scope.
*/
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::{Display, Formatter};

// Iterator details on each for loop inside the current function
#[derive(Debug, Clone)]
struct Iterator {
    inside: u16,       // iterator number or MAX when top level loop
    variable: u16,     // variable number
    on: u8,            // structure type and direction
    db_tp: u16,        // database type of this structure
    value: Box<Value>, // code to gain the structure or Value::Null for a range
    /// The original user-written collection variable number being iterated.
    /// For vector loops the iterator works on a unique temp copy; this field
    /// stores the original var so mutation of the original can be detected.
    /// `u16::MAX` when the iterated expression is not a simple variable
    /// (e.g. a struct-field access like `db.map`).
    coll_var: u16,
    /// The ordered snapshot a `hash` / `spatial` / `trie` loop walks (`keyed_snapshot`'s
    /// scratch variable), or `u16::MAX`.  Apart from `coll_var` because the two answer
    /// different questions: an append is refused against the collection the program wrote
    /// (`coll_var`), a `#remove` is lowered against the collection, not this snapshot.
    snapshot_var: u16,
    /// The database type of the collection a snapshot walk reads (the `tp` its builder was
    /// handed), or `u16::MAX`: `x#remove` removes `x` from that collection (`@FR-I-Remove`).
    snapshot_tp: u16,
    /// `@FR-I-Cursor` — the cursor VARIABLE this loop steps in place (`for x in c`), or
    /// `u16::MAX`: `c#break` names the loop by it, and a call handed `c` may end it.
    cursor: u16,
    counter: u16, // variable number or MAX when it is not used
    /// @PLN102 strict-index lint — for a `for i in 0..len(X)` range, the `VecKey` of `X`
    /// (the vector whose length bounds this loop). `Some` only when the range's upper bound
    /// is a bare `len(<addressable vector>)`; `None` for `0..n`, slices, or collection loops.
    /// Read by the gated `LOFT_LINT_STRICT_INDEX` warning to flag `w[i]` where `w != X`.
    len_bound: Option<VecKey>,
    /// `@FR-I-For` — the PLACES this loop's source reads: a variable, or a field path rooted
    /// at one, in a range's bounds or as a text source.  The loop reads them once, before the
    /// first round, so a write to one inside the body cannot change what the loop walks;
    /// `loop-source-written` says so.
    source_places: Vec<Value>,
    /// The I64 local holding this loop's packed iterator state (`cur << 32 | finish`), the
    /// one `OpStep` steps and `OpRemove` rewinds. `u16::MAX` when the loop has none (a
    /// range, a vector walk, a custom iterator).
    ///
    /// Recorded by whoever CREATES the cursor, because there are two lowerings of a keyed
    /// iteration and they name it differently: an unbounded walk builds `{loop}#iter_state`
    /// (parser/collections.rs) while a bounded RANGE builds `_iter_N`
    /// (parser/fields.rs::parse_key). `#remove` used to rebuild the first spelling by hand
    /// and fall back to `{loop}#index` when it missed — and for a range that fallback names
    /// a local the lowering ELIDES, so the operand was measured against a slot that does not
    /// exist and the compile ended in an arithmetic overflow.
    state_var: u16,
    /// `@FR-I-LoopNoAssign`, `@FR-B-Ref-Source` — the element this loop's variable stands
    /// for, spelled as a place of the program's (`units[u#index]`, or by its key
    /// `h[u.k]`), which the refusals of `u = …` and of a link to `u` name; `None` where the
    /// walk has no element of the program's own (a range, a text, an iterator).
    element_place: Option<String>,
    /// The loop variable, from its filter on: `variable` names it in the body only.
    filter_var: u16,
    /// `@FR-I-Item` — the compiler-only `{id}#cur` local that receives `iter_next` so a
    /// disturbed loop variable can copy out of it without turning an undisturbed loop variable
    /// into a copy; `u16::MAX` until minted.
    step_var: u16,
}

/// Borrowed view of the codegen-read fields of one `Variable`,
/// produced by [`Function::snapshot_var`] for the snapshot encoder.
#[allow(clippy::struct_excessive_bools)] // mirrors `Variable`'s codegen-read flags
pub(crate) struct VarSnapshot<'a> {
    pub name: &'a str,
    pub type_def: &'a Type,
    pub stack_pos: u16,
    pub uses: u16,
    pub argument: bool,
    pub stack_allocated: bool,
    pub skip_free: bool,
    pub captured: bool,
    pub caller_hidden_buf: bool,
    /// @PLN157 § V-g — the copy from a borrowing call is elided; read by both emitters.
    pub view_elided: bool,
    /// A hidden return buffer minted at its first use (`@FR-O-LazyBuffer`); read by both emitters.
    pub lazy_buffer: bool,
    /// The one bind after an `if`'s pre-init is a first bind (`@FR-O-Move`); read by both emitters.
    pub deferred_first_bind: bool,
    /// A `&` names this narrow local, which holds its field encoding (@PLN167 decision 1).
    pub linked_narrow: bool,
    /// A `&text` link to a text field or element — the store kind (@PLN167 decision 2).
    pub store_text_link: bool,
    /// A user identifier names it (loft#1834); `is_compiler_generated` reads it.
    pub user_named: bool,
    /// C23-R7 — the compiler made it.
    pub made: bool,
    /// The program's own `+=` wrote into it (loft#1840); the `lost-write` lint reads it.
    pub user_appended: bool,
    /// A whole-value bind COPIED a place into it (`(B-Copy)`, loft#1840); the lint reads it.
    pub copy_bound: bool,
    /// A construction work-ref still names its store (loft#1522), so no rebind frees it.
    pub buffer_witnessed: bool,
    /// `const` before the type (loft#2034): the literal hoist's alias gate, the use analysis
    /// and library placement read it after parsing.
    pub value_const: bool,
    /// The owner witness of a mixed-ownership local (`@FR-O-Witness`), `u16::MAX` for none.
    pub owner_witness: u16,
    /// A rebound parameter's entry witness (@PLN87 P2.1), `u16::MAX` for none.
    pub rebind_orig: u16,
    /// The scope that declares it; the yield emitter reads it (loft#1676).
    pub scope: u16,
}

/// Owned codegen-read fields of one `Variable`, consumed by
/// [`Function::from_snapshot`] on the decode path.
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct RestoredVar {
    pub name: String,
    pub type_def: Type,
    pub stack_pos: u16,
    pub uses: u16,
    pub argument: bool,
    pub stack_allocated: bool,
    pub skip_free: bool,
    pub captured: bool,
    pub caller_hidden_buf: bool,
    pub view_elided: bool,
    pub lazy_buffer: bool,
    pub deferred_first_bind: bool,
    pub linked_narrow: bool,
    pub store_text_link: bool,
    pub user_named: bool,
    /// C23-R7 — the compiler made it: the restored variable's kind.
    pub made: bool,
    pub user_appended: bool,
    pub copy_bound: bool,
    pub buffer_witnessed: bool,
    pub value_const: bool,
    pub owner_witness: u16,
    pub rebind_orig: u16,
    pub scope: u16,
}

impl Variable {
    /// [`Function::reads`] for one variable.
    fn reads(&self) -> u16 {
        self.uses.saturating_sub(self.target_mentions)
    }
}

// This is created for every variable instance, even if those are of the same name.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)]
pub struct Variable {
    name: String,
    /// C23-R7 — whose name `name` is: the program's or the compiler's.
    kind: NameKind,
    type_def: Type,
    source: (u32, u32),
    /// Did the delivery of a `return` mint this work ref ([`Function::delivery_work_ref`])?  It
    /// stands where the call it delivers was read, and is another site all the same.
    delivers: bool,
    /// The line of the first assignment that gave this variable a nullable value, or 0: what
    /// a warning about the variable being `τ?` names as the place to change (WARNING_FIXES.md).
    nullable_line: u32,
    /// loft#2326 — a match capture pass 1 bound at `Unknown` (its subject's enum not declared
    /// yet): pass 2 types it by its field ([`Function::unique`]).  On the variable, which is
    /// what carries over between the passes.
    blind_capture: bool,
    /// `@FR-O-Borrow-Final` — the dependency list this variable ENDED pass 1 with, kept apart from its type
    /// ([`Function::strip_carried_deps`]).  Pass 2 types each bind with its own deps; this is
    /// the LOOKAHEAD pass 1 gives it: a bind that must know whether a LATER statement makes the
    /// variable a view (`r = Lit {}` … `r = b.tp` further down) reads
    /// [`Function::viewed_in_pass_one`], never the type.
    pass1_deps: Vec<u16>,
    /// `@FR-O-Borrow-Final` — pass 1 bound this variable to a value it could not build (a read
    /// through a receiver whose type was not resolved yet), so its pass-1 list cannot say
    /// whether that bind is a view: [`Function::viewed_in_pass_one`] answers yes.
    unresolved_pass1_read: bool,
    scope: u16,
    /// The deps each earlier bind of this variable ENDED with on pass 2 ([`Function::note_bind`])
    /// — each store a bind left it viewing.  The type keeps only the LAST bind's deps (a rebind
    /// replaces them), but a read after `v = a[0]; if c { v = b[0]; }` may be either, so the
    /// question "which variables may view this store here?" ([`Function::store_viewers`],
    /// `@FR-O-Complete`: per binding, per path) reads this beside the current deps.  Taken at
    /// the END of a bind, not at each retype: one statement's deps pass through states its
    /// end replaces (`b = d.buf` views `d`, then materialises into a copy of its own).
    viewed: Vec<u16>,
    stack_pos: u16,
    uses: u16,
    uses_at_write: u16,
    write_source: (u32, u32),
    /// `@FR-H-RefHome` — a stored reference in a holder declared in an enclosing block names a
    /// record of this store, so the store lives to the holder's block: store confinement and
    /// last-use reclaim leave it alone.  Set by `Parser::check_reshape_under_reference` from
    /// `scopes::stored_reference_homes`; read by the scope pass only.
    ref_home: bool,
    /// `@FR-H-RefHome` — a call's return buffer claimed in a stored reference's holder's store
    /// (`OpPlaceRecord`): the record the call writes into it lives in that store, so a variable
    /// the scope pass binds the call's result to is not freed.  Set by
    /// `Parser::check_reshape_under_reference`; read by `scopes::keep_placed_results`.
    place_buffer: bool,
    /// Mentions counted in `uses` that were the TARGET of an `=` (loft#1816), which the lints
    /// do not count as reads; see [`Function::reads`].
    target_mentions: u16,
    /// A user identifier names this variable (loft#1834): written in a signature or mentioned
    /// in a body.  The compiler's own temporaries are `_`-prefixed, and so may a user's name
    /// be (`_b` is the spelling the lints suggest for an unused one), so the prefix alone
    /// cannot tell them apart; see [`Function::is_compiler_generated`].
    user_named: bool,
    /// The program's own `+=` wrote into this local's content (loft#1840).  The IR cannot
    /// say so on its own: the copy-fill a whole-value bind lowers to (`d = s.f`) is the same
    /// `OpAppendVector` a user's `d += other` is, and a literal append's pushes are what a
    /// slice copy's fill is made of — so the `lost-write` lint, which must not read a copy's
    /// own fill as a mutation, asks this mark instead of the ops.
    user_appended: bool,
    /// A whole-value bind COPIED a place into it — the `(B-Copy)` verdict, recorded where the
    /// copy is lowered (loft#1840).  An append into a fresh collection is how one is BUILT,
    /// so the `lost-write` lint reports an append only into a copy; the IR cannot tell the two
    /// apart, because a literal's fill and a copy's fill are the same ops.
    copy_bound: bool,
    argument: bool,
    defined: bool,
    /// Binding-const (`const` PREFIX): `const x` local, `const p: T` param, and the
    /// field twin `Attribute.const_field`.  The slot is write-once — a rebind (`=`)
    /// is rejected — but the value it holds stays mutable (`+=` / element write are
    /// allowed).  @PLN40 const-model phase 1; see doc/claude/plans/40-const-fields/.
    const_binding: bool,
    /// `@FR-I-LoopWord` — the local behind a loop word a program read (`x#index`, `x#count`,
    /// a text's `x#after`): a look at the loop's state, never a place.  Set where the word is
    /// read ([`Function::mark_loop_word`]); a write, a `&` argument and a `&` bind of it are
    /// refused by the const guards, which ask [`Function::is_loop_word`].
    loop_word: bool,
    /// Value-const (`const` before the TYPE): `p: const T` param, `x: const T` local.
    /// A read-only borrow of the value — every mutation THROUGH this name (`+=`,
    /// element, field, nested) is rejected, but a rebind (`=`) that re-points the
    /// slot is allowed.  The sibling of the `&T` mutable borrow.  @PLN40 phase 1.
    value_const: bool,
    /// @PLN157 § V-g — bound from a call whose return borrows an argument, and only ever
    /// read: the copy `(O-Move)` asks for is unobservable, so the local keeps the VIEW and
    /// releases only the callee's per-execution minted store, by identity at scope exit.
    /// Set by `scopes::scan_set`, read by both backends' copy arms (`is_view_elided`).
    view_elided: bool,
    /// `@FR-R-TextBorrow` — a text loop variable that BORROWS its element: its
    /// slot holds a 16-byte `Str` view, as a `text` parameter's does, not an owned `String`.
    /// Set when the function is compiled to bytecode, from the native generator's own
    /// predicate, so it is never stored with the IR.  A reader of the slot's layout asks
    /// [`Function::holds_str`].
    text_view: bool,
    /// A hidden return buffer whose store is minted at its first use on the path that runs
    /// (`@FR-O-LazyBuffer`), always behind `OpRefIsNull(v)`.  For a VECTOR buffer the entry
    /// null-init writes the null sentinel and the later `Set(v, Null)` is the mint (both
    /// backends' null-init arms read this); for a RECORD buffer the mint is an explicit
    /// `OpDatabase`, which the native hoist gate reads this to admit.  Set by
    /// `scopes::lazy_buffer_mints` and `scopes::reuse_record_buffers`.
    lazy_buffer: bool,
    /// @PLN164 B1 behind a null-init (`@FR-O-Move`) — a local first bound inside an `if`
    /// gets a null pre-init in front of it (`scopes::scan_if`), which turns its bind into a
    /// REBIND on both backends; when that bind is its only one and adopts the callee's
    /// minted record (`use_analysis::adopts_minted_at_bind`), the local holds the sentinel
    /// there on every path and the bind is its first.  Set by `scan_if`, read by both
    /// backends' bind arms.
    deferred_first_bind: bool,
    /// @PLN130 F9 — this binding was spelled with `&` at a STRUCT-typed projection
    /// (`c = &v[0]`, `c = &o.inner`).  Such a projection is already a VIEW under B-View,
    /// so both spellings lower to byte-identical IR and the `&` used to be dropped as
    /// redundant.  It stopped being redundant when F2 made a view MATERIALISE on a
    /// reshape: from then on `&` also means *"and do not silently copy it"*, which is
    /// information the IR no longer carries.  A marker rather than `Type::RefVar` on
    /// purpose — RefVar would re-route every read and write through the double
    /// indirection parameters use, slowing every access to carry a compile-time fact.
    /// See `@FR-B-Ref-Reshape`.
    amp_link: bool,
    /// This work-ref carries a PLACE handed to a `&` parameter (`bump(v[0])`, `bump(s.h)`):
    /// it holds the place's reference for the call, and the parameter links to it
    /// (`@FR-B-Ref-Lvalue`).  Its bind names the place, so it is no bind that copies: the
    /// value-struct copy pass leaves it a view, as it leaves a `&` local (`amp_link`).  Set on
    /// the second pass only, where `skip_free` is, for the same reason: the carrier's
    /// name is counter-numbered per pass, so a pass-1 mark could land on another temp.
    place_argument_link: bool,
    /// Does a `&` name this narrow integer local — a `&` bind, a `&` argument or a re-point?
    ///
    /// Such a local holds its type's FIELD encoding (`data::NarrowSlot`, @PLN167 decision 1),
    /// so the `&u8` that names it is the byte pointer that names a field too.  Set on the
    /// second pass at the `&`; read by both emitters, which run after the parse, so a use
    /// written before the `&` in the body is emitted with the fact as well.
    linked_narrow: bool,
    /// Is this a `&text` link to a text FIELD or ELEMENT — the store kind (@PLN167 decision 2)?
    ///
    /// Such a link holds the `DbRef` of the record's text slot, and every mention of it is
    /// parsed as that field (`OpGetText(OpVarRef(t), 0)`): its read is the field read and its
    /// write the field's setter.  A link to a text VARIABLE (the stack kind) holds a pointer
    /// to the variable's `String` and is unchanged.  The kind belongs to the VARIABLE, never
    /// to a path: one link cannot name a stack text and a store text (`(B-Ref-Repoint)`).
    /// Set on both passes at the bind, so a use on pass 2 already sees it; read by both
    /// emitters.
    store_text_link: bool,
    /// `@FR-B-Ref-Lvalue`, `@FR-O-Borrow-Scalar` — the `&` LINK variable that names this local
    /// as its place, or
    /// `u16::MAX`.  Recorded on the TARGET rather than on the link, because a re-point
    /// (`c = &x; c = &y`) gives one link two places and both must outlive it, while each
    /// place is bound by a `&` once.
    ///
    /// A HEAP link publishes the same relation as a dep on its own type, because the borrow
    /// fact rides `deps` (`@FR-O-Borrow`) and the free decision derives from it.  A SCALAR
    /// link owns no store, has no free decision and so carries NO dep — which left the
    /// relation with no channel at all for exactly the types the slot allocator needed it
    /// for.  One question (who frees this) was answering for two; the second (how long must
    /// the place live) is this field, kept apart so a scalar link does not read as a heap
    /// borrow to every reader of `owns = dep.is_empty()`.
    amp_linked_by: u16,
    /// More than one `&` link named this local.  `amp_linked_by` then holds the last, so the
    /// live range is extended conservatively to the widest link range in the function
    /// instead — it can only EXTEND, so the answer stays sound where it is not tight.
    amp_linked_many: bool,
    /// Was this bound with an explicit `&` at a COLLECTION — `d = &cv.data`, `a = &s.h`?
    ///
    /// The collection sibling of `amp_link`, kept apart from it because their READERS are
    /// different shapes — `is_amp_container_link` says why.  `(B-Ref-Alias)` makes such a bind
    /// a live link to the container, and the view-materialise walk has to know: a plain
    /// collection bind off a borrowed base aliases identically, and `(B-View)` says THAT one
    /// must still be copied when its container is disturbed (loft#1543).
    amp_container_link: bool,
    /// Bound with `&` to an element of a keyed collection (`e = &h[k]`, a hash, a sorted or an
    /// index lookup): the place sits under its key, so a whole write through the link keeps
    /// the key fields (`@FR-Col-Assign`), and a callee that writes the place whole is refused
    /// it.  `is_keyed_link`.
    keyed_link: bool,
    /// Is this the temp a `for` loop holds its iteration SOURCE in?
    ///
    /// A vector-valued `for … in <expr>` binds the source to a temp and iterates THAT
    /// (`Parser::parse_for` and the comprehension's twin), so the iteration depends on the
    /// temp's identity: give it a store of its own and the loop walks a copy while the body's
    /// `#remove` empties the original, which does not terminate.
    ///
    /// So the view-materialise walk skips it.  A NAME test would not do — the parser renames
    /// author bindings too, and a `match` payload (`_mv_inner_N`) is a view the author wrote
    /// and must still materialise — which is why this is a marker set where the temp is made.
    iteration_source: bool,
    /// `@FR-I-Replace`, `@FR-I-Item` — the scratch a keyed walk steps (`_hash_scratch_N`, its
    /// list of the collection's records, `Parser::keyed_snapshot`): the walk's hold on the
    /// collection, as `iteration_source` is a vector's.  Read by `is_walk_hold` only; set where
    /// the scratch is made, for the reason `iteration_source` is (a name test would not do).
    walk_scratch: bool,
    /// Whether this variable's stack storage has been initialised by codegen.
    /// Set to `true` when the first-allocation init opcodes are emitted (A6.3).
    /// Arguments are pre-allocated by the caller, so they start as `true`.
    pub stack_allocated: bool,
    /// When true, `get_free_vars` must not emit `OpFreeRef` for this variable.
    /// Set by `clean_work_refs` for work-ref temporaries that have been re-purposed
    /// and must not be freed at scope exit (A14 replacement for type-mutation hack).
    pub skip_free: bool,
    /// Variable is captured by a closure.  Suppresses the "never read"
    /// warning in `test_used` without affecting the dead-assignment uses counter.
    pub captured: bool,
    /// `@FR-H-RefHome` — a stored reference names this local's record, so every write to the
    /// local is seen through it (in place, or a null that ends the record): no write is dead.
    /// Read by the dead-assignment lints only.
    pub observed: bool,
    /// `@FR-B-OutOfLine`, C18 step 3 (@PLN236) — the head-node struct this local lives in, or
    /// `u32::MAX`.  A local of a type on a size cycle whose link is taken, or that is handed to
    /// a `&τ?` parameter, is stored as field `f` of a record of its own, so every place a link
    /// can name is a field (`Parser::head_cell_read`).  Set between pass 1 and its layout.
    pub head_cell: u32,
    /// `@C183` — the head-node local was declared dense (`τ`, not `τ?`): its field is `τ?`, but a
    /// read of the local is typed `τ`, as declared (`Parser::head_cell_read`).
    pub head_dense: bool,
    /// Sequence number of the first `Value::Set` node for this variable; `u32::MAX` = never defined.
    pub first_def: u32,
    /// Sequence number of the last `Value::Var` (or implicit `OpFreeText`/`OpFreeRef`) for this variable.
    pub last_use: u32,
    /// Slot assigned by `assign_slots` before codegen may override it via `set_stack_pos`.
    /// `u16::MAX` means `assign_slots` has not run yet.  Shown as `pre:` in `validate_slots`
    /// diagnostics when it differs from the final `stack_pos`.
    pub pre_assigned_pos: u16,
    /// If this variable is a shadow local promoted from a text argument,
    /// `promoted_from` holds the var_nr of the original argument. `u16::MAX` = not promoted.
    pub promoted_from: u16,
    /// C61.local: set by `loop_var()` when this variable has served as
    /// the body variable of a `for <id> in …` loop.  Survives slot reuse
    /// across sequential loops in the same function, letting
    /// `parse_for_iter_setup` distinguish a safe sequential reuse from
    /// an outer-local shadow.
    pub was_loop_var: bool,
    /// The loop this variable was FIRST created inside, or `u16::MAX` for one created at
    /// function scope.
    ///
    /// loft#1145 — loft#915 gave a `for` loop's VARIABLE its own binding per loop so two
    /// loops may spell one name at their own element types.  A local declared in the BODY
    /// had no such split, so the second loop's `e = y` re-typed the first loop's slot and
    /// was refused.  Telling the two apart needs the loop a variable BELONGS to, which no
    /// other field carries: `was_loop_var` answers a different question (did it ever serve
    /// as a loop's own variable), and `scope` is the block nesting, which two sibling loops
    /// share.
    pub created_in_loop: u16,
    /// Set by `add_defaults` when it synthesises a
    /// caller-side work-ref for a callee's hidden return-buffer arg.
    /// These work-refs are allocated by the parser as call-site placeholders
    /// (the caller pre-allocates the buffer, the callee writes into it),
    /// so they need a leading `Set(r, Null)` IR so the slot allocator sees
    /// a `first_def` and assigns a stack slot.  Without the null-init, vars
    /// whose typedef has a non-empty dep list (e.g. `Reference(td, [arg_idx])`
    /// for if-tail / recursion shapes) skip the dep-empty guard in
    /// `parse_code` and end up SKIP'd by `assign_slots` ("no first_def") —
    /// codegen then panics with "Incorrect var __ref_N[65535]" when it tries
    /// to emit the call's arg.
    pub caller_hidden_buf: bool,
}

/// C23-R7 — whose a variable name is.  A name the program wrote and a label the compiler made
/// are two namespaces: `__work_1` written by a program is a variable of the program's, never
/// the compiler's text buffer.  Every constructor, rebinding and lookup says which it means.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NameKind {
    /// An identifier the program wrote (a local, a parameter, a loop or pattern variable).
    Written,
    /// A label the compiler made (`__work_N`, `_elm_N`, `__ref_N`, a hidden parameter).
    Made,
    /// Not decided yet: the name comes from a store that does not carry its kind (a parameter's
    /// attribute, a capture list), and is placed by its spelling as before.  Each one is owed
    /// a kind (C23-R7); the count of `VarName::spelled` sites only shrinks.
    Spelled,
}

/// A variable name and whose it is (C23-R7).
#[derive(Clone, Copy, Debug)]
pub struct VarName<'a> {
    pub text: &'a str,
    pub kind: NameKind,
}

impl<'a> VarName<'a> {
    /// A name of a kind decided elsewhere (a variable's own, an attribute's).
    #[must_use]
    pub const fn new(text: &'a str, kind: NameKind) -> Self {
        VarName { text, kind }
    }
    /// A name the program wrote.
    #[must_use]
    pub const fn written(text: &'a str) -> Self {
        VarName {
            text,
            kind: NameKind::Written,
        }
    }
    /// A label the compiler made.
    #[must_use]
    pub const fn made(text: &'a str) -> Self {
        VarName {
            text,
            kind: NameKind::Made,
        }
    }
    /// A name whose kind is not carried to this site yet: placed by its spelling (see
    /// [`NameKind::Spelled`]).
    #[must_use]
    pub const fn spelled(text: &'a str) -> Self {
        VarName {
            text,
            kind: NameKind::Spelled,
        }
    }
    /// The same kind for another text (a key derived from this name, `x#bind`).
    #[must_use]
    pub const fn with_text<'b>(&self, text: &'b str) -> VarName<'b> {
        VarName {
            text,
            kind: self.kind,
        }
    }
    /// Whether this name lives in the compiler's table: the compiler made it.
    #[must_use]
    pub fn is_made(&self) -> bool {
        match self.kind {
            NameKind::Written => false,
            NameKind::Made => true,
            NameKind::Spelled => self.text.starts_with('_'),
        }
    }
}

/// `LOFT_NAME_KIND=1` (C23-R7): report every lookup or bind that found its name in the
/// other kind's table — a site that names the wrong kind — with the site that asked.
pub(crate) fn name_kind_check() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_NAME_KIND").is_some_and(|v| v != "0"))
}

#[track_caller]
fn name_kind_crossed(n: VarName, what: &str) {
    if n.kind != NameKind::Spelled && name_kind_check() {
        let at = std::panic::Location::caller();
        eprintln!(
            "name-kind: {what} {:?} `{}` at {}:{}",
            n.kind,
            n.text,
            at.file(),
            at.line()
        );
    }
}

/// The name an author WROTE for a compiler-renamed binding, for a message the author reads.
///
/// A `match`/`is` payload binding is lowered to `_mv_<field>_<n>`, and a second loop or arm
/// binding of one name to `<name>#<n>` ([`Function::loop_binding`]); the author wrote `<field>`
/// and `<name>`.  Every other name is answered as it is.
#[must_use]
pub fn author_spelling(name: &str) -> String {
    let name = without_binding_number(name);
    match name.strip_prefix("_mv_") {
        Some(rest) => rest
            .rsplit_once('_')
            .map_or_else(|| rest.to_string(), |(n, _)| n.to_string()),
        None => name.to_string(),
    }
}

/// `f#1` → `f`: the numeric suffix [`Function::loop_binding`] gives a second binding of one
/// name, or the `f#b1` of [`Function::body_local_binding`].  Only those: `f#index` and `f#count`
/// are names the author writes themselves.
fn without_binding_number(name: &str) -> &str {
    match name.rsplit_once('#') {
        Some((written, nr)) => {
            let nr = nr.strip_prefix('b').unwrap_or(nr);
            let numbered = !nr.is_empty() && nr.bytes().all(|b| b.is_ascii_digit());
            if numbered && !written.is_empty() {
                written
            } else {
                name
            }
        }
        None => name,
    }
}

/// Identity of a "vector" a bounds guard can prove safe.  Either a bare
/// local/parameter (`Var`) or a struct field read
/// `OpGetField(Var(base), off, tp)`.  Skip-pattern 5 matches the guard's
/// vec against the indexing's vec by this key, so
/// `if i < len(self.v) { self.v[i] }` is proven exactly like the
/// bare-local `if i < len(loc) { loc[i] }` form.  (A struct vector-field
/// read COPIES post-@PLN85 #415, so the old `loc = self.v` alias trick is
/// gone and value-correct code indexes the field directly.)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum VecKey {
    Var(u16),
    Field(u16, i32, i32),
    /// A field of an OPEN instance (@PLN165 D5), read through a deferred
    /// `Parser::TV_FIELD`: `(base variable, open instance, field)`.
    OpenField(u16, i32, i32),
}

/// What a body's closure BUILDS say about the locals they capture.
///
/// Two facts, one walk, because both are read off the same `OpSetDbRef(___clos_N, …, capture)`
/// point and a second walk would be a copy of an ordering that has drifted before.
#[derive(Default, Debug, Clone)]
pub(crate) struct CaptureBuilds {
    /// The backing local a capture named AT THE BUILD — the store the record actually holds.
    /// A capture that owns its store outright (a struct) has no backing root and is absent.
    pub(crate) backing: crate::fxhash::FxHashMap<u16, u16>,
    /// Every backing a capture named at ANY of its builds: `backing` keeps the last, while a
    /// record built before a reassignment still holds the earlier one (`@FR-O-Latest`).
    pub(crate) backings_at_builds: crate::fxhash::FxHashMap<u16, Vec<u16>>,
    /// `(record local, capture)` → the backing that record's own build took: a second closure over
    /// a local bound again in between holds another buffer than the first (loft#3120).
    pub(crate) built_backing: crate::fxhash::FxHashMap<(u16, u16), u16>,
    /// `(record local, capture)` → the ROOT local whose store the capture named at that build,
    /// and the root's assignment count when the capture was bound to it: a capture bound as a
    /// view of another local (`p = s.inner`) or as a fn alias (`pick = fwd`) names that local's
    /// store, so two captures over one root adopt ONE store (`@FR-L-CapOne`).  A capture that
    /// is its own root is absent.
    pub(crate) adopted_root: crate::fxhash::FxHashMap<(u16, u16), (u16, u32)>,
    /// `(record local, capture)` for each build at which the capture was JOIN-bound
    /// (`join_arms_at_build` keeps the arms per capture, whichever build saw them).
    pub(crate) join_bound_builds: crate::fxhash::FxHashSet<(u16, u16)>,
    /// Locals whose store the record adopted and which were ASSIGNED AGAIN afterwards, so the
    /// local no longer names the adopted store and the frame still owes its own free.
    pub(crate) reassigned_after_build: crate::fxhash::FxHashSet<u16>,
    /// Captures whose closure BUILD sits inside a loop, so the record's slot is rewritten on
    /// every pass and only the LAST adoption is the one it still holds.
    pub(crate) rebuilt_in_loop: crate::fxhash::FxHashSet<u16>,
    /// loft#3079 — the closure record LOCALS a build inside a loop fills.  Any other is built
    /// once, and holds the store its captures had then however often a loop binds them again.
    pub(crate) records_built_in_loop: crate::fxhash::FxHashSet<u16>,
    /// loft#2352 — the captures among `rebuilt_in_loop` that are also ASSIGNED inside a loop
    /// holding their build, so each pass's record may adopt a different store.  A capture
    /// assigned only outside the loop hands every pass's record the same store.
    pub(crate) rebound_in_loop: crate::fxhash::FxHashSet<u16>,
    /// loft#1610, `@FR-L-CapOwn` — the closure record TYPES confined to one pass of a loop: built
    /// inside a loop body into a fn-ref local that appears nowhere outside that loop and there
    /// only as a call's callee, so no value of it survives the pass.  Such a record cannot
    /// outlive what it captured, so it BORROWS every capture and the frame keeps its release,
    /// at the local's own scope end ([`pass_confined_records`]).
    pub(crate) pass_confined: crate::fxhash::FxHashSet<u32>,
    /// loft#2929, `@FR-L-CapOne` — `(closure record type, capture)` for each fn-ref capture that
    /// borrows because a branch may have given it a closure another record captures as well
    /// (`scopes::capture_builds::borrow_branch_shared`).
    pub(crate) branch_shared: crate::fxhash::FxHashSet<(u32, u16)>,
    /// loft#2885, `@FR-L-CapOwn` — the closure record TYPES this frame builds IN a fn field of
    /// a local struct it then hands to a call (`scopes::capture_adoption::handed_host_records`).  The callee can write
    /// the field again and release the record it replaces, so that record ends before the frame
    /// that owns what it captured: it BORROWS its captures and the frame keeps their release.
    pub(crate) handed_host: crate::fxhash::FxHashSet<u32>,
    /// loft#3642 — the closure record LOCALS the body never builds a record in: what the first
    /// reading of a literal the parser reads twice left behind.  They took no store over.
    pub(crate) never_built: crate::fxhash::FxHashSet<u16>,
    /// `(record, capture)`: a record that stays in the frame over a local that another record,
    /// which may leave, captured too (`scopes::capture_adoption::stays_beside_a_leaver`).
    pub(crate) stays_beside_a_leaver: crate::fxhash::FxHashSet<(u32, u16)>,
    /// loft#3736 — the `(record local, capture)` pairs whose store the frame keeps, because a write
    /// of the closure's field finds the local still naming it (`displaced_owner`).
    pub(crate) named_when_displaced: crate::fxhash::FxHashSet<(u16, u16)>,
    /// Those among them that take the store over where the local is given another value.
    pub(crate) handed_at_rebind: crate::fxhash::FxHashSet<(u16, u16)>,
    /// Those of them that borrow because a name of the frame holds them beside a call's closure
    /// (`scopes::mixed_names`).
    pub(crate) named_beside_a_call: crate::fxhash::FxHashSet<u32>,
    /// loft#2889, `@FR-L-CapOwn` — the closure record LOCALS this frame builds in a fn field of
    /// a struct it hands to a call and that leaves the frame (its answer, or an argument): per
    /// record local, the field's place (`OpGetField(host, …)`) and the field's record type.
    /// Their record types are in [`Self::handed_host`] as well, so they borrow; each capture's
    /// release hands the store to the record the field holds then
    /// (`scopes::capture_builds::exit_handover`).
    pub(crate) exit_hands: crate::fxhash::FxHashMap<u16, (crate::data::Value, u16)>,
    /// loft#2961 — by a struct built on each pass that leaves by a `return` inside the loop: its
    /// closure records, each with the slots of what they captured, which outlives the pass.
    pub(crate) pass_hosts: crate::fxhash::FxHashMap<u16, Vec<(u16, crate::data::Value)>>,
    /// loft#2504, `@FR-L-CapOwn` — every local this body ASSIGNS somewhere.  A variable of a
    /// capture's name that is not among them is no binding of this frame: a lambda nested in a
    /// lambda relays the capture out of its own closure record, and a write through it
    /// (`ok[0] = …`) leaves an unassigned variable of the name behind.  The record its build
    /// makes borrows that capture (`scopes::capture_adoption::record_adopts_capture`).
    pub(crate) assigned: crate::fxhash::FxHashSet<u16>,
    /// Captures whose closure BUILD does not DOMINATE the scope exit — it sits inside an `if`
    /// arm, a `match` arm or a loop body, so on some runs no record is ever built.
    ///
    /// `(L-CapOwn)` hands the release to the record's cascade, and the cascade only happens if
    /// the build EXECUTES.  The suppression is a static fact about the function and the thing
    /// it trades away is a per-RUN one, so where the two can disagree the frame's free is kept
    /// and made conditional on the record existing (loft#1464).
    pub(crate) built_conditionally: crate::fxhash::FxHashSet<u16>,
    /// Per closure-record local: the `(capture local, generation)` pairs it adopted at ITS
    /// build, where the generation counts assignments to that local before the build.
    ///
    /// This is the STORE identity `(L-CapOwn)`'s "freed once" needs.  Two records may name one
    /// local and hold two different stores — `s = S{…}; k1 = |…| s.a; s = S{…}; k2 = |…| s.a`
    /// — so the capture NAME cannot decide which of them owns, and grouping by it made one
    /// borrow a store the other never held (measured as a leaked `S`).
    pub(crate) adopted: crate::fxhash::FxHashMap<u16, Vec<(u16, u32)>>,
    /// `@FR-L-CapOwn` — `(record local, byte position)` of each slot a build in a lambda fills
    /// from the lambda's OWN closure record (`OpGetDbRef(__closure, off)`): a capture relayed
    /// from further out, which no local of this frame names.
    pub(crate) relayed: Vec<(u16, i32)>,
    /// Per literal BUFFER: the `(closure record, capture local)` pairs that adopted the store
    /// THAT buffer minted.
    ///
    /// `adopted` above answers "which store" with a generation, which is the right currency
    /// between two builds; the frame's scope-exit free needs the store itself, because the
    /// thing it is about to release is a buffer and a buffer names exactly one store for its
    /// whole life.  A capture local does not: reassign it and the name covers two stores, so
    /// asking about the NAME answers about whichever the local happens to hold last
    /// (loft#1446).  `@FR-O-Witness` is the same currency for a mixed-ownership local.
    pub(crate) buffer_adopted: crate::fxhash::FxHashMap<u16, Vec<(u16, u16)>>,
    /// Per capture: the stores its value could be AT THE BUILD when that value was a JOIN
    /// ([`join_arm_stores`]).  The local's own deps cannot say it once the local is assigned
    /// again — a type's dep list is the whole body's, and the reassignment's store is on it —
    /// so the arms are read off the assignment that reached the build.  loft#1725.
    pub(crate) join_arms_at_build: crate::fxhash::FxHashMap<u16, Vec<u16>>,
    /// Captures bound from a value branch.  An arm that names a place takes a copy of its own
    /// where the bind needs one (`@FR-B-Copy`), made by the scope pass, so no arm at the build
    /// says it yet; the owner slot of such a capture stays the record's, empty where no arm
    /// took a copy.
    pub(crate) branch_bound: crate::fxhash::FxHashSet<u16>,
    /// The function's captured locals, ascending, listed where these facts are gathered: only
    /// the parser marks a local captured, and a local made after it starts uncaptured, so the
    /// list holds for every later question.  `None` where the facts were made otherwise.
    pub(crate) captured: Option<Vec<u16>>,
}

impl CaptureBuilds {
    /// The captured locals of `function`, ascending: the gathered list, or a scan of every
    /// local where there is none.
    pub(crate) fn captured_locals(&self, function: &Function) -> std::borrow::Cow<'_, [u16]> {
        match &self.captured {
            Some(list) => std::borrow::Cow::Borrowed(list.as_slice()),
            None => std::borrow::Cow::Owned(
                (0..function.next_var())
                    .filter(|&c| function.is_captured(c))
                    .collect(),
            ),
        }
    }
}

/// The values a fn local may have been assigned, one per arm of a branch.
#[derive(Clone, Default, Debug)]
pub struct FnSources {
    /// The fn locals named.
    pub named: Vec<u16>,
    /// The assignments counted here.
    pub binds: u32,
    /// A lambda that captures nothing: it has no closure to release.
    pub plain: bool,
    /// A value with a closure and no name of its own: a capturing lambda, a call's answer.
    pub unnamed: bool,
    /// The functions named or built.
    pub made: Vec<u32>,
    /// A value whose function the text does not say: a call's answer, an element, a field.
    pub opaque: bool,
}

/// One place of `Function::place_literals`: the byte offset the place starts at (`ANY_FIELD`
/// for the whole parameter), the element reads on the way, and the type row of what it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaceLiteral {
    pub field: u32,
    pub depth: u8,
    pub row: u16,
}

#[derive(Debug, Clone)]
pub struct Function {
    /// The closure-build facts the scope pass's free emitter decided on, kept for the static
    /// leak mirrors that read the function after it (`scopes::FrameReleases`).  Absent on a
    /// function restored from the IR cache.
    capture_builds: Option<CaptureBuilds>,
    /// The literal buffers the scope pass's free emitter left without an exit free because an
    /// owning local assigned more than once releases their store (`Scopes::pair_literal_buffers`),
    /// kept for the static leak mirrors.  Empty on a function restored from the IR cache.
    adopter_released: std::collections::HashSet<u16>,
    /// `@FR-N-Guard` — every `&` bind of this function as `(link, target)`, kept whole where
    /// `Variable::amp_linked_by` keeps one per target: the names that may be one place are
    /// the connected component of these pairs ([`Function::same_place_names`]).
    amp_link_edges: Vec<(u16, u16)>,
    /// Links typed `E?` for their index, which may be past the end, at a place declared `E`.
    dense_links: Vec<u16>,
    /// loft#1466 — the locals whose borrow list pass 2 has already rebuilt.
    ///
    /// A CALL RESULT's deps are the CALLEE's answer and pass 1 has not read the callee's body,
    /// so the list it publishes for one is a guess.  Pass 2 re-derives every assignment, so its
    /// union is the whole answer: the binding's list is cleared at its FIRST pass-2 assignment
    /// from a call and rebuilt from there.  This records which locals that has happened to, so
    /// the clear happens once and the later assignments union onto it — clearing at every one
    /// would keep only the last, and a dep list is flow-INsensitive.
    ///
    /// Lives on the `Function` rather than on the parser because a var number is unique per
    /// FUNCTION, and the parser swaps this whole table for a lambda's.
    pass2_rebuilt: std::collections::HashSet<u16>,
    /// @C168 — the locals a `=` bound on pass 1 to a value whose type that pass could not
    /// know (a call of a function declared further down).  Read by the append that follows
    /// such a bind, which must not type the local in its place.
    untyped_binds: std::collections::HashSet<u16>,
    /// The undeclared locals whose latest PASS-1 bind had no type yet (a call to a function
    /// defined further down): pass 1 cannot say what they hold there, so a read of one answers
    /// `Unknown` as a fresh local's would (`Parser::parse_var`) — its type from an earlier bind
    /// is stale, and checking against it reports errors pass 2 would never make, before pass 2
    /// can report the bind's own retype.  Cleared by the local's next typed bind.
    pass1_untyped_bind: std::collections::HashSet<u16>,
    /// loft#1616 — the `text?` locals `text_return` promoted to a hidden `&text` work buffer.
    /// Set on pass 1 and read on pass 2, where such a local's own declaration
    /// (`a: text? = null`) stores into the buffer.
    nullable_text_buffers: std::collections::HashSet<u16>,
    /// The pass-1 capture placeholders (`Parser::parse_var_inner`'s capture arm): a lambda's
    /// read of a capture before its closure record exists makes a variable of the capture's
    /// name.  Set on pass 1 and read once the lambda's pass 2 is parsed
    /// ([`Self::retire_capture_placeholders`]).
    capture_placeholders: std::collections::HashSet<u16>,
    /// loft#1721 — a `??` temp (`__ncc_N`) mapped to the stores its DEFAULT arm may deliver.
    /// The `??` result names the temp alone (its type deps; naming the default's store there
    /// too made store confinement free that store at its own block's exit), so a closure
    /// capture of the result learns the other arm here: `scopes::capture_join_candidates`.
    join_owners: HashMap<u16, Vec<u16>>,
    /// `@FR-H-Move` — the `??` temps (`__ncc_N`) whose join has no BORROWED arm: the subject
    /// is an owned call's store the temp holds, and every default is a store this frame mints
    /// (a literal's buffer, a call default's owner, a nested such join, `null`).  A local bound
    /// to such a join owns what it holds on every path, so returning it MOVES (loft#2737).
    owned_joins: std::collections::HashSet<u16>,
    /// `@FR-H-Move` — the owned-join `??` temps whose store a BIND took: the bound local owns
    /// it, so the temp is reset behind that bind and releases nothing of its own there
    /// (`scopes::scan_set`).  Set by the parser where it binds a local to such a join.
    moved_joins: std::collections::HashSet<u16>,
    /// `@FR-H-RefHome` — the stored references to copy out before a local's store is freed:
    /// `[holder, field offset, owner, record type]`, the holder a parameter whose field may
    /// name a record of the store `owner` owns.  Set by `Parser::check_reshape_under_reference`
    /// from `scopes::stored_reference_homes`; read by `scopes::insert_evacuations` after the
    /// scope pass has placed the frees.
    ref_evacuations: Vec<[u16; 4]>,
    /// `@FR-H-RefHome` — the locals whose store holds a record a stored reference names,
    /// however long the holder lasts (`scopes::StoredRefs::named`).  Set by
    /// `Parser::check_reshape_under_reference`; read by the rewrites that would move such a
    /// store's records into another value (`literal_host`, loft#2118).
    ref_named: Vec<u16>,
    pub name: String,
    /// C23-R7 — the definition this is the body of is the compiler's (`Definition::made`):
    /// [`crate::data::Data::fn_def_nr`] finds it by its kind, so a program's function of the
    /// same name is never taken for it.
    pub made_def: bool,
    /// The file that declares the definition this is the body of ([`Definition::source`]),
    /// `u16::MAX` while the table belongs to none: a pass reads the body of a library's function
    /// with the program's own file active, where the bare name finds nothing or another function.
    ///
    /// [`Definition::source`]: crate::data::Definition::source
    pub def_source: u16,
    pub file: String,
    /// Per-prefix counters for `unique()` temp names (`_<prefix>_<n>`).
    /// Per-PREFIX (not one shared counter) so a temp family created on only
    /// one parser pass (e.g. a second-pass-only lowering temp) cannot shift
    /// the numbering of every OTHER family between passes — a shifted name
    /// re-resolves to a pass-1 var of a different TYPE in `add_variable`
    /// (#320's frame-drift: an integer-typed `__ncc_N` holding a DbRef).
    unique: HashMap<String, u16>,
    /// Per-name counters for [`Function::loop_binding`] — how many `for` loops in this
    /// function have already bound each source name.
    ///
    /// Counting occurrences in PARSE ORDER is what makes the extra bindings pass-stable.
    /// The sequence reads no type and consults no table, so pass 2 regenerates it exactly
    /// and `add_variable` re-finds each loop's slot under the same key; a verdict that
    /// MINTS has to come out identical on both passes or every slot number after it
    /// shifts.  Cleared by `append`, beside `unique`, for that reason.
    loop_binds: HashMap<String, u16>,
    /// C23-R7 — the loop variables' names the compiler minted (a destructuring `for`'s
    /// `__destructure_t_<line>_<pos>`), so [`Self::loop_name`] gives them their kind.  A
    /// label is its source position, the same on both passes, so it is never cleared.
    made_loop_labels: HashSet<String>,
    /// The number pass 1 gave each SITE's temp (`_match_subj_N`, `_hole_subject_N`), keyed by
    /// the temp's family and the lexer position where it was minted ([`Function::site_temp`]).
    /// Carried by `append`: pass 2 reads it to hand each site pass 1's name back.
    subject_sites: HashMap<(&'static str, u32, u32), u16>,
    /// loft#1160 — the field access each variant-payload BINDING in this function was
    /// projected from (`_mv_<field> = OpGetField(subject, off, tp)`), with the type that
    /// names the variant, by the binding's variable number.
    ///
    /// A write spelled through the binding has to mean the same as the write spelled through
    /// the FIELD, and resolving it back needs the projection.  It lives HERE, on the
    /// function's own variable table, because a variable NUMBER is only unique within a
    /// function: held on the parser instead, a binding registered in one function made an
    /// unrelated variable with the same number in the NEXT one look like a binding, and the
    /// `i490_enum_field_return_inline` leak case then read a store the substitution had
    /// redirected.  Regenerated by the binding sites on every pass, like `unique`.
    pub mv_field_origin: HashMap<u16, (Value, Type)>,
    /// @PLN110 3a — locals currently holding a `len(X)` result (`n = len(s)`), so `for i in
    /// 0..n` carries the same strict-index bound as the inline `for i in 0..len(s)`.  Any other
    /// assignment to the local drops its entry: an unclear binding is a miss, never a false
    /// warning.  This and the two below are the FUNCTION's, as the numbers they hold are: a
    /// lambda's locals are numbered from 0 again.
    pub(crate) len_bound_locals: HashMap<u16, VecKey>,
    /// The locals that hold a count of a text's characters: assigned from a `len(text)` or a
    /// sum with one (`n = len(p)`, `i += len(pat)`).  A text bound read from one lands short on
    /// multi-byte text (`Parser::counts_text_chars`).
    pub(crate) char_count_locals: HashSet<u16>,
    /// Their mirror: the locals that hold a byte offset into a text, a text loop's `#index` and
    /// `#after` among them.  A bound of `char_slice` read from one lands too far
    /// (`Parser::holds_byte_offset`).
    pub(crate) byte_offset_locals: HashSet<u16>,
    /// The tuple member each `_tuphold_N` in this function was projected from — its base
    /// variable, and the member index when the projection named one.
    ///
    /// A nested tuple's whole-value copy reads each heap leaf through such a HOLD
    /// ([`crate::parser::Parser::tuple_member_owned_copy`]), so the copy's source names the
    /// hold and the tuple whose type carries the leaf/work-ref pairing is one or more holds
    /// further up: `u = t` over `t = ((s, 1), 2)` copies from `_tuphold_1.0` where
    /// `_tuphold_1 = t.0`.  A hold's own type cannot say which member it is — its dep list
    /// names the base variable and nothing else — so `scopes::tuple_member_backing` reads
    /// the path from here.
    ///
    /// Lives on the variable table because a variable NUMBER is only unique within a
    /// function, the same reason `mv_field_origin` above does; regenerated by the hold site
    /// on every pass, like `unique`.
    pub tuphold_origin: HashMap<u16, (u16, Option<u16>)>,
    /// `@FR-I-Item`, `@FR-B-View` — for each `{id}#cur@line:col` loop-step variable, the
    /// `(container_place, depth)` pairs the step reads out of, read by `scopes::places` so
    /// `ViewWalk` opens `for_var = {id}#cur` as a view of the walked collection.
    pub loop_step_views: HashMap<u16, Vec<((u16, u32), u8)>>,
    /// `@FR-I-Replace` — pass-2 walk/cursor sites and `=` replacement writes recorded for
    /// `Parser::isolate_replaced_walk_sources`.  `None` on functions without collection walks,
    /// cursors or non-scalar `=` writes so ordinary functions allocate nothing.
    pub(crate) walk_replace: Option<Box<walk_replace::WalkReplaceFn>>,
    /// The `match`/`is` payload bindings of a `text` field whose writes the parser MIRRORS
    /// back into the subject's field (#673): each write to one is followed by an
    /// `OpSetText(subject, offset, binding)` wrapped in a `text_mirror` block.  Such a binding
    /// is a VIEW of that field for `(B-View)` — the mirror is its write-through — so the
    /// disturbance walk opens it like a record view, and where the subject is disturbed while
    /// it is still used the scope pass drops its mirrors, which is what materialising a text
    /// view means (loft#1665).  Carried like `tuphold_origin`: the scope pass reads it after
    /// parsing.
    pub text_payload_views: std::collections::HashSet<u16>,
    /// The bindings a PATTERN made: a slice element (`[first, ..]`), a struct field or a
    /// struct-enum payload field captured in a `match` arm.  A capture is a view of the
    /// subject's place (`@FR-P-Cap-View`), not a bind, so the copy rule (`@FR-B-Copy`) leaves
    /// it out (`scopes::view_walk`).  A slice capture keeps the author's name, so no naming
    /// convention tells it from a bind.  Carried like `text_payload_views`.
    pub pattern_captures: std::collections::HashSet<u16>,
    /// The captures an `if x is V { f }` binds (`bind_single_is_captures`,
    /// `bind_multi_is_captures`): a pattern's capture for `@FR-P-CapNoAssign`, kept apart from
    /// `pattern_captures` because the copy rule's walk reads that set and does not take these.
    pub is_captures: std::collections::HashSet<u16>,
    /// Per parameter, the places reached through it that a record literal is written into field
    /// by field (`@FR-R-InPlaceLiteral`): a whole new value no single statement gives, which ends
    /// a caller's captures there (`@FR-P-Cap-View`, `scopes::disturbance`).  Stored with the
    /// variable, so a function read back keeps it.
    pub place_literals: HashMap<u16, Vec<PlaceLiteral>>,
    /// The compiler temporaries that stand for an author's `=` (`@FR-B-Copy`): a staged record
    /// update binds each named value to one before any field is written
    /// (`Parser::parse_object_update`), and the update means the copy the author's own
    /// `s = u.j` would take.  So the copy rule covers them as it covers a named bind, where
    /// every other `_` temporary is the lowering's own (`scopes::view_walk::plain_bind`).
    /// Carried like `text_payload_views`.
    pub author_binds: std::collections::HashSet<u16>,
    /// The locals a plain bind made a VIEW of a keyed collection PROJECTION (`g = n.inn.h`,
    /// `g = vs[0].h` — `@FR-B-View-Depth`).  The disturbance walk opens each like a
    /// keyed payload view, and where its container is disturbed while it is still used the
    /// scope pass copies it with `OpReplaceKeyed` (`(H-Materialise)`).  A `&` link is not
    /// here: it is refused at the disturbance, never copied.  Carried like
    /// `text_payload_views`.
    pub keyed_views: std::collections::HashSet<u16>,
    /// The VIEW bindings the scope pass materialises (`@FR-B-Disturb`: their container is
    /// disturbed while they are in use), set where it decides so (`run_scan_phase`).  A
    /// closure capture of one owns the copy, not the container it was bound from, so the
    /// capture analysis (`capture_builds::bind_views_root`) reads it as no view (loft#2245).
    pub materialised_views: std::collections::HashSet<u16>,
    /// The anchors a read of a top-level CONSTANT depends on (`Parser`'s `OpConstRef` use
    /// site): the constant store, read-only, that every value read out of the constant borrows.
    /// The read's IR root is the `OpConstRef` call, which names no variable, so the copy rule's
    /// walk opens a bind whose deps name one of these as a view of it (`@FR-B-View-Base`).
    /// Carried like `text_payload_views`.
    pub const_views: std::collections::HashSet<u16>,
    /// The names of write places whose address stands while the operands beside them move elements of
    /// another list (`scopes::held_places`, `@FR-E-Place`): a copy would take the write.
    pub standing_places: std::collections::HashSet<u16>,
    /// A payload binding onto a VECTOR member of a linked group whose writes the parser spells
    /// against the ORIGIN FIELD (`Parser::resolved_group_write`, `(Col-Group)`), with the
    /// collection type the binding's own spelling passes.  The field spelling does not name the
    /// binding, so where `(B-View)` materialises it the scope pass rewrites those writes back to
    /// the binding and this type (loft#1664).  Carried like `text_payload_views`.
    pub group_write_views: HashMap<u16, u16>,
    /// The backing work-ref of each HEAP LEAF of a tuple variable, in the same pre-order
    /// `scopes::tuple_leaf_at` walks — `u16::MAX` for a leaf whose backing this table cannot
    /// name.
    ///
    /// A tuple carries no dep list of its own (`Type::with_deps`), so a tuple variable's deps
    /// live in its MEMBERS, and giving the variable a dep spreads the whole union into every
    /// one of them.  Each member then reads as borrowing what its neighbours borrow, and the
    /// pairing a member's own dep carried — *this* work-ref backs *this* member — is gone.
    /// Recovering it by counting fails in both directions: a `text` or a value-enum member
    /// contributes a dep without being a heap leaf, and a text LITERAL member has a dep SLOT
    /// that stays empty, so neither the leaf count nor the dep-slot count is the number of
    /// deps the union holds.
    ///
    /// So the pairing is CARRIED rather than inferred, recorded by
    /// [`Self::depend_on_all`] — the one site that overwrites it — from the type as the
    /// members still spell it.  `scopes::tuple_member_backing` reads it.
    ///
    /// Lives on the variable table because a variable NUMBER is only unique within a
    /// function, the same reason `tuphold_origin` above does.
    pub tuple_backings: HashMap<u16, Vec<u16>>,
    /// The tuple variables [`Self::tuple_backings`] has already recorded THIS pass.
    ///
    /// The map above is a join over the assignments of one parse, and the two passes do not
    /// spell a tuple member the same way: on pass 1 a heap member still names the LOCAL it was
    /// built from, and only on pass 2 is it copied into a backing of its own
    /// (`Parser::tuple_member_owned_copy` is pass-2 only).  Joined across the passes, every
    /// entry would read as two assignments disagreeing.  So the first record of a pass
    /// REPLACES what the previous one left and the rest join onto it — the shape
    /// [`Self::pass2_rebuilt`] has for the same reason, kept separate because a shared set
    /// would make two unrelated decisions move together.  Reset per pass, in `copy`.
    tuple_backings_seen: std::collections::HashSet<u16>,
    /// The locals some bind gave a dep on an ARGUMENT this pass, whatever their type says now.
    ///
    /// A type's dep list is the LAST bind's: `code = if c { body } else { … }; if d { code = fresh(code) }` leaves
    /// `code` typed with no dep, while on the path where the `if` does not run it IS the
    /// caller's argument.  The return-buffer rename asks whether the local views an argument
    /// (`Parser::classify_ret_promotion`): renamed, the caller's buffer would be its own
    /// argument store and the caller frees it twice.  So that question is asked of every bind
    /// of the pass, not of the type it ended with.  Recorded where a dep enters
    /// ([`Self::depend`], [`Self::depend_on_all`]); reset per pass, in `copy`.
    viewed_argument: std::collections::HashSet<u16>,
    /// loft#1145 — a per-PASS ordinal for the loop now being parsed, and the body locals
    /// each loop binds.
    ///
    /// Loop NUMBERS (`current_loop`) are not stable across the two passes: `Function::copy`
    /// carries pass 1's `loops` and pass 2's `start_loop` pushes on top of them.  The
    /// ordinal is, because it is cleared per pass and `start_loop` is called exactly once
    /// per loop in parse order — the same property `loop_binds` relies on.  So the ordinal
    /// is what a body local's cross-pass identity is keyed by, and the plain `names` map,
    /// which `Function::append` clones from pass 1, is re-pointed at each loop's own
    /// bindings when that loop is entered.
    loop_ord: u16,
    loop_ord_of: HashMap<u16, u16>,
    /// Each body binding's variable and the kind of its name (C23-R7).
    body_binds: HashMap<(u16, String), (u16, NameKind)>,
    /// The dead-assignment lint's pending writes as each open loop found them (`start_loop`):
    /// a loop body may run zero times, so a write before the loop is never shown dead by one
    /// inside it, and the state comes back at `finish_loop` (loft#2676).
    loop_writes: Vec<Vec<(u16, (u32, u32))>>,
    /// The variables of the `x#fields` walks whose bodies are being parsed, outermost first.
    field_walks: Vec<u16>,
    pub(crate) current_loop: u16,
    loops: Vec<Iterator>,
    variables: Vec<Variable>,
    /// Variables whose type came from an EXPLICIT `: Type` annotation (not inferred
    /// from an assignment).  An annotated narrow integer (`x: u8`) stays constrained;
    /// an INFERRED local widens to the join of its assignments — the `(I-Join)` rule
    /// that closes the #433-residual (see `parse_assign_op`).
    annotated: HashSet<u16>,
    work_text: u16,
    /// Separate counter for the caller-allocated `&text` out-param buffers
    /// `caller_text_buf()` mints — the text twin of `work_vdb` below, and for
    /// the same reason (loft#662).  A call only needs one once the callee's
    /// `&text` ABI exists, which for a self-/forward-recursive callee is not
    /// until pass 1 has promoted it; sharing `work_text` would shift the
    /// `__work_N` names relative to pass 1 and break `text_return`'s name-based
    /// attr matching.
    work_ctext: u16,
    /// loft#665 piece 2 — the PASS-2-ONLY `__work` sequence.  A mint site that can
    /// only fire on pass 2 must not draw from `work_text`: doing so shifts every
    /// later `__work_N` relative to pass 1, and because the variable tables persist
    /// BY NAME, pass 2's buffers then re-find pass 1's variables under the wrong
    /// roles (loft#662).  Pass-availability is a STATIC property of each mint site
    /// (measured: 19 both-pass sites, 15 pass-2-only, none mixed), so the split is
    /// decidable at the call site.
    work_text_p2: u16,
    work_ref: u16,
    /// loft#848 — the PASS-2-ONLY `__ref` sequence, the reference twin of
    /// `work_text_p2`, and for the same reason: the variable tables persist across
    /// passes BY NAME while the counter restarts, so a mint that fires on only one
    /// pass shifts every later name in that function by one.
    ///
    /// What makes the reference sequence's version of that a WRONG VALUE rather than
    /// a mismatched buffer is where the shifted name lands.  `ref_return` promotes
    /// the returned work-ref to an ARGUMENT on pass 1, so the `__ref_N` it leaves
    /// behind denotes the function's RETURN BUFFER — and a shifted pass-2 site is
    /// handed that buffer as scratch.  It then writes a value that must stay live
    /// into the buffer the return re-mints with `OpDatabase`, and the copy at the
    /// return reads the destroyed store: `null`, no diagnostic.  In loft#848 a
    /// value-block's result and an enum variant's payload both died that way.
    ///
    /// Pass-availability is a STATIC property of each mint site (every site routed
    /// here sits under a `!self.first_pass` guard), so the split is decidable at the
    /// call site — `work_refs_p2`.
    ///
    /// Routed here are the pass-2-only sites whose value is bound to something that
    /// OUTLIVES the statement — a block's value, a named local's construction.  A
    /// pass-2-only site whose value is consumed inside its own expression can share
    /// the buffer harmlessly, and the value-position construction that cannot
    /// (`fn h() -> vector<E> { g(Filled { … }) }`, where the subject must outlive the
    /// call) is already defended one layer later, by @PLN90 A1b's promotion-skip in
    /// `classify_ret_promotion`.  Moving that one here too would work and would make
    /// A1b's materialise redundant for the shape — but it also takes away what
    /// `oracle_flags_the_a1b_wrong_plan` proves, so it is a deliberate choice and not
    /// an oversight (loft#848).
    ///
    /// The name stays `__ref_p2_N` and does not become its own stem: every
    /// downstream work-ref rule keys on the `__ref_` prefix (the scope-exit free
    /// emission in `scopes.rs`, `use_analysis`, `emit.rs`), and these ARE ordinary
    /// work-refs — only their numbering is separate.  `sync_work_counters`
    /// self-disambiguates, since `p2_1` does not parse as a number.
    work_ref_p2: u16,
    // Separate counter for vector-db work-refs created by `vector_db()`.
    // `vector_db` only runs on the second pass (first_pass guard), so it cannot
    // use the shared `work_ref` counter: that would shift the counter relative to
    // the first pass and break `ref_return`'s name-based attr matching.
    work_vdb: u16,
    /// loft#703 — separate counter for the work-ref a KEYED collection literal in value
    /// position builds into.  Its own namespace for two reasons: `__ref_N` is reserved
    /// for return buffers, whose name-based `ref_return` match a shared counter would
    /// shift; and `__vdb_N` means "a WRAPPER record holding a vector field", which
    /// `store_confinement` reads as "some other local backs this store, confine both to
    /// that local's block".  A keyed collection has no wrapper — the accumulator IS the
    /// value — so the only local depending on it is an ELEMENT inside it, and confining
    /// the store to the element's block left the block's own result unfreed.
    work_kvb: u16,
    /// @PLN124 — separate counter for the accumulator a format string BUILDS when
    /// its target type implements the interpolation contract (`"…{x}…"` into a
    /// `SqlText` rather than into text).
    ///
    /// Its own namespace for the same reason every counter above has one: the
    /// variable tables persist across passes BY NAME, so a mint that fires on
    /// only some strings must not shift anyone else's numbering (loft#662).  It
    /// is not a `__work_N` because it is not a text buffer, and not a `__ref_N`
    /// because that stem is reserved for return buffers whose `ref_return` match
    /// is name-based.  Like `__kvb_N`, the accumulator IS the value — no wrapper
    /// record backs its store — so it is function-scoped and the exit sweep frees
    /// it.
    work_fmt: u16,
    // Work variables for texts
    work_texts: BTreeSet<u16>,
    // Work variables for stores
    work_refs: BTreeSet<u16>,
    /// The work refs in the order this pass claimed them — the source order of their sites,
    /// which the number pass 1 gave can disagree with (@PLN253 B7, [`Self::work_claim`]).
    work_claims: Vec<u16>,
    /// `@FR-R-WorkBuffer` — the subset of `work_refs` a caller mints for a callee's WORK
    /// BUFFER parameter rather than its result.  Parse-time only, read by the scope pass's
    /// null control; nothing at codegen tells the two apart, because nothing needs to.
    work_buffer_refs: BTreeSet<u16>,
    /// Vars the return-delivery materializer CONSUMED inside a branch arm
    /// (free-after-append on every path, incl. cross-arm frees).  Gates
    /// `insert_free`'s reads-filter: a pre-return free is dropped ONLY when
    /// the returned tail still reads the var AND an in-arm free covers it —
    /// dropping on reads alone leaks any read-but-unconsumed buffer (the
    /// `?? call()` hidden __ref, gate-ON elem_accumulate).
    arm_consumed: BTreeSet<u16>,
    // Subset of work_refs: inline-ref temporaries created by parse_part to capture
    // the result of a ref-returning method call that is immediately chained (e.g.
    // `p.shifted(1.0, 0.0).x`).  These need their preamble null-init inserted
    // AFTER the first user statement so they appear after user-scope vars in var_order
    // and are therefore freed BEFORE them — satisfying the database LIFO invariant.
    inline_ref_vars: BTreeSet<u16>,
    /// Locals assigned a BORROW on one path and an owned value on another (loft#1333).
    borrow_arm_vars: BTreeSet<u16>,
    /// Locals that hold the CALLER's record on every path — see [`Self::mark_caller_record`].
    caller_record_vars: BTreeSet<u16>,
    /// Locals whose store may still be named by the work-ref that CONSTRUCTED it
    /// (loft#1522) — see [`Self::mark_buffer_witnessed`].
    buffer_witnessed_vars: BTreeSet<u16>,
    /// Call buffers that release the collection they hold through THEMSELVES — see
    /// [`Self::mark_self_dropping_buffer`].  Set and read by the scope pass only.
    self_dropping_buffers: BTreeSet<u16>,
    /// The variables that hold a row of a `par` loop whose end runs a hook — see
    /// [`Self::mark_par_row`].  Set and read by the scope pass only.
    par_rows: BTreeSet<u16>,
    // The names store only the last known instance of this variable in the function.
    /// C23-R7 — the names the program wrote, each bound to its variable.
    names: HashMap<String, u16>,
    /// C23-R7 — the labels the compiler made, each bound to its variable.
    made_names: HashMap<String, u16>,
    // Scope numbers that correspond to loop bodies (Value::Loop), i.e. scopes whose
    // variables are freed by OpFreeStack when the loop exits.  If-block scopes
    // (Value::Block) are NOT in this set; their variables live until function return.
    // Used by assign_slots to compute the physical TOS accurately.
    loop_scopes: HashSet<u16>,
    // Maps each loop-body scope number → (seq_start, seq_end) where seq_start / seq_end
    // are the `compute_intervals` sequence counters immediately before / after the loop
    // body is traversed.  assign_slots uses this to decide whether a dead loop-scope
    // variable j is still physically present at i.first_def:
    //   - If i.first_def < seq_end(j.scope): the loop's FreeStack fires AFTER i.first_def
    //     → j's bytes are still on the physical stack at i.first_def (include in tos_estimate).
    //   - If i.first_def >= seq_end(j.scope): the loop exited before i.first_def
    //     → j's bytes were freed by FreeStack (exclude from tos_estimate).
    loop_seq_ranges: HashMap<u16, (u32, u32)>,
    // Maps each scope number to the source construct that introduced it: "block", "for", "if", etc.
    scope_origins: HashMap<u16, &'static str>,
    pub done: bool,
    pub logging: bool,
    // maps fn_ref_var_nr → closure_var_nr for native codegen.
    closure_var_map: HashMap<u16, u16>,
    /// fn-ref local → the one capturing lambda it is assigned (`u32::MAX`: several, or another
    /// value) — [`Function::note_fn_lambda`], loft#1869.
    fn_lambda_map: HashMap<u16, u32>,
    /// fn-ref local → what its assignments so far may have given it
    /// ([`Function::note_fn_sources`], loft#2929).
    fn_sources: HashMap<u16, FnSources>,
    /// `(x, name)`: a second name for the closure fn-ref local `x` was given first, before another
    /// local's closure took its place ([`Function::name_first_closure`], loft#2929).
    first_closures: Vec<(u16, u16)>,
    /// @PLN87 P2.1 — reassignment-locality.  Maps a user-visible heap PARAMETER
    /// (whole-binding-reassigned in the body) → its `__orig` witness var, a
    /// skip-free work-ref holding the param's caller-supplied DbRef captured at
    /// function entry.  A rebind frees the param's CURRENT store only when it
    /// differs from this witness (`OpFreeRefIfDistinct`), so the caller's
    /// original store is never freed by the callee and a fresh rebind store is.
    /// Parse-time only: on a snapshot load `scopes::check` is skipped (the frees
    /// are already in `code`), so this map is not part of the snapshot.
    /// Ordered, because `rebind_params` is iterated to EMIT the scope-exit releases of every
    /// rebound parameter, and a `std` hash map handed them out in a different order on every
    /// run — the same program dumped to different IR and bytecode run to run (loft#1685).
    rebind_orig: BTreeMap<u16, u16>,
    /// A heap-record LOCAL whose assignments MIX ownership — one hands it a store of its
    /// own, another a view — maps to its OWNER WITNESS `__own_<name>`: a hidden reference
    /// that names the store the local minted for as long as the local still holds it, and
    /// the null sentinel otherwise.  The local itself is never freed (`skip_free`); every
    /// release goes through the witness, which `scopes` maintains per RUN in the IR so both
    /// backends translate one fact (`@FR-O-Witness`).  Set by `scopes::check`; read by the
    /// two emitters to pick the arm that COPIES into a store the local owns, and by the
    /// native generator to leave such a local to the IR rather than its own tracker.
    owner_witness: HashMap<u16, u16>,
}

/// @PLN104 — swap membership of two indices in a set (for `Function::swap_variables`).
/// An index in the set moves to the other; if both or neither are present, no change.
/// The label of the variable left at a number [`Function::move_to_end`] moved one away from.
const MOVED_LABEL: &str = "__moved_";

fn swap_in_bset(s: &mut BTreeSet<u16>, a: u16, b: u16) {
    let (ha, hb) = (s.contains(&a), s.contains(&b));
    if ha != hb {
        if ha {
            s.remove(&a);
            s.insert(b);
        } else {
            s.remove(&b);
            s.insert(a);
        }
    }
}

fn swap_in_hset(s: &mut HashSet<u16>, a: u16, b: u16) {
    let (ha, hb) = (s.contains(&a), s.contains(&b));
    if ha != hb {
        if ha {
            s.remove(&a);
            s.insert(b);
        } else {
            s.remove(&b);
            s.insert(a);
        }
    }
}

/// Swap `a`/`b` in BOTH the keys and the values of a var→var map.
fn swap_map_indices<M>(m: &mut M, a: u16, b: u16)
where
    M: Default + IntoIterator<Item = (u16, u16)> + FromIterator<(u16, u16)>,
{
    let swap1 = |x: u16| {
        if x == a {
            b
        } else if x == b {
            a
        } else {
            x
        }
    };
    *m = std::mem::take(m)
        .into_iter()
        .map(|(k, v)| (swap1(k), swap1(v)))
        .collect();
}

impl Display for Function {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        for v in &self.variables {
            f.write_fmt(format_args!("{v:?}\n"))?;
        }
        Ok(())
    }
}

impl Function {
    pub(crate) fn set_capture_builds(&mut self, builds: CaptureBuilds) {
        self.capture_builds = Some(builds);
    }

    pub(crate) fn capture_builds(&self) -> Option<&CaptureBuilds> {
        self.capture_builds.as_ref()
    }

    pub(crate) fn set_adopter_released(&mut self, buffers: std::collections::HashSet<u16>) {
        self.adopter_released = buffers;
    }

    /// Does an owning local's rebinds and free release this literal buffer's store, so the
    /// free emitter gave the buffer no exit free (`Scopes::pair_literal_buffers`)?
    #[cfg(debug_assertions)]
    pub(crate) fn adopter_released(&self, v: u16) -> bool {
        self.adopter_released.contains(&v)
    }

    pub fn new(name: &str, file: &str) -> Self {
        Function {
            capture_builds: None,
            adopter_released: std::collections::HashSet::new(),
            amp_link_edges: Vec::new(),
            dense_links: Vec::new(),
            pass2_rebuilt: std::collections::HashSet::new(),
            untyped_binds: std::collections::HashSet::new(),
            pass1_untyped_bind: std::collections::HashSet::new(),
            nullable_text_buffers: std::collections::HashSet::new(),
            capture_placeholders: std::collections::HashSet::new(),
            join_owners: HashMap::new(),
            owned_joins: std::collections::HashSet::new(),
            moved_joins: std::collections::HashSet::new(),
            ref_evacuations: Vec::new(),
            ref_named: Vec::new(),
            name: name.to_string(),
            made_def: false,
            def_source: u16::MAX,
            file: file.to_string(),
            unique: HashMap::new(),
            loop_binds: HashMap::new(),
            made_loop_labels: HashSet::new(),
            subject_sites: HashMap::new(),
            mv_field_origin: HashMap::new(),
            len_bound_locals: HashMap::new(),
            char_count_locals: HashSet::new(),
            byte_offset_locals: HashSet::new(),
            tuphold_origin: HashMap::new(),
            loop_step_views: HashMap::new(),
            walk_replace: None,
            text_payload_views: std::collections::HashSet::new(),
            pattern_captures: std::collections::HashSet::new(),
            is_captures: std::collections::HashSet::new(),
            place_literals: HashMap::new(),
            author_binds: std::collections::HashSet::new(),
            keyed_views: std::collections::HashSet::new(),
            materialised_views: std::collections::HashSet::new(),
            const_views: std::collections::HashSet::new(),
            standing_places: std::collections::HashSet::new(),
            group_write_views: HashMap::new(),
            tuple_backings: HashMap::new(),
            tuple_backings_seen: std::collections::HashSet::new(),
            viewed_argument: std::collections::HashSet::new(),
            loop_ord: 0,
            loop_ord_of: HashMap::new(),
            body_binds: HashMap::new(),
            loop_writes: Vec::new(),
            field_walks: Vec::new(),
            current_loop: u16::MAX,
            loops: Vec::new(),
            work_text: 0,
            work_ctext: 0,
            work_text_p2: 0,
            work_ref: 0,
            work_ref_p2: 0,
            work_vdb: 0,
            work_kvb: 0,
            work_fmt: 0,
            variables: Vec::new(),
            annotated: HashSet::new(),
            work_texts: BTreeSet::new(),
            work_refs: BTreeSet::new(),
            work_claims: Vec::new(),
            work_buffer_refs: BTreeSet::new(),
            arm_consumed: BTreeSet::new(),
            inline_ref_vars: BTreeSet::new(),
            borrow_arm_vars: BTreeSet::new(),
            caller_record_vars: BTreeSet::new(),
            buffer_witnessed_vars: BTreeSet::new(),
            self_dropping_buffers: BTreeSet::new(),
            par_rows: BTreeSet::new(),
            names: HashMap::new(),
            made_names: HashMap::new(),
            loop_scopes: HashSet::new(),
            loop_seq_ranges: HashMap::new(),
            scope_origins: HashMap::new(),
            logging: false,
            done: false,
            closure_var_map: HashMap::new(),
            fn_lambda_map: HashMap::new(),
            fn_sources: HashMap::new(),
            first_closures: Vec::new(),
            rebind_orig: BTreeMap::new(),
            owner_witness: HashMap::new(),
        }
    }

    // ─── Startup-cache snapshot seam ─────────────────────────────────────
    //
    // The variable table is stored in the snapshot as DEBUG SYMBOLS plus the
    // FINAL `stack_pos`.  The codec lives in `src/ir_schema.rs`; these
    // `pub(crate)` accessors give it field access without exposing the private
    // struct internals project-wide.  Only the fields codegen READS are
    // stored (`name`/`type_def`/`stack_pos`/`uses`/`argument`/
    // `stack_allocated`/`skip_free`/`captured`/`caller_hidden_buf`, plus the
    // `names` map and `inline_ref_vars` set).  Fields codegen never reads
    // (`scope`, the slot scratch `pre_assigned_pos`/`first_def`/`last_use`,
    // the parse-time `work_*` counters) are NOT stored — `scopes::check` is
    // skipped on load (it ran before the snapshot, and re-running would
    // double-insert the free-ops already in `code`).

    /// Number of variables (snapshot encode helper).
    #[must_use]
    pub(crate) fn snapshot_len(&self) -> usize {
        self.variables.len()
    }

    /// The codegen-read fields of variable `i`, for the snapshot encoder.  A fact the
    /// EMITTERS read belongs here whatever map carries it at parse time: `owner_witness`
    /// was maintained in the IR and restored nowhere, so a warm program-cache run copied
    /// into the record a witnessed local was viewing (`@FR-O-Witness`).
    #[must_use]
    pub(crate) fn snapshot_var(&self, i: usize) -> VarSnapshot<'_> {
        let v = &self.variables[i];
        VarSnapshot {
            name: &v.name,
            type_def: &v.type_def,
            stack_pos: v.stack_pos,
            uses: v.uses,
            argument: v.argument,
            stack_allocated: v.stack_allocated,
            skip_free: v.skip_free,
            captured: v.captured,
            caller_hidden_buf: v.caller_hidden_buf,
            view_elided: v.view_elided,
            lazy_buffer: v.lazy_buffer,
            deferred_first_bind: v.deferred_first_bind,
            linked_narrow: v.linked_narrow,
            store_text_link: v.store_text_link,
            user_named: v.user_named,
            made: Self::made_var(v),
            user_appended: v.user_appended,
            copy_bound: v.copy_bound,
            buffer_witnessed: self.is_buffer_witnessed(i as u16),
            value_const: v.value_const,
            owner_witness: self.owner_witness(i as u16).unwrap_or(u16::MAX),
            rebind_orig: self.rebind_orig(i as u16).unwrap_or(u16::MAX),
            scope: v.scope,
        }
    }

    /// The `names` map entries (name → var_nr), for the snapshot encoder, in a
    /// STABLE total order (by `var_nr`, then name).
    ///
    /// `self.names` is a `HashMap`, so iterating it raw yields a run-to-run
    /// varying order — which made the serialized variable-name list, and thus the
    /// cached `Data` (the store codec) AND the JSON codec, **non-reproducible**:
    /// two names sharing a `var_nr` (a text param and its `__tp_` first-mutation
    /// promotion shadow) flipped order between runs, so a fresh parse and a
    /// store/JSON round-trip of the same program disagreed.  Sorting here is the
    /// chokepoint — both codecs encode from this, so both become deterministic.
    /// The order is non-load-bearing (debug symbols, looked up by name), so the
    /// sort is free of behaviour change.
    #[must_use]
    pub(crate) fn snapshot_names(&self) -> Vec<(&str, u16, bool)> {
        let mut out: Vec<(&str, u16, bool)> = self
            .names
            .iter()
            .map(|(k, &v)| (k.as_str(), v, false))
            .chain(self.made_names.iter().map(|(k, &v)| (k.as_str(), v, true)))
            .collect();
        out.sort_unstable_by(|a, b| {
            a.1.cmp(&b.1)
                .then_with(|| a.0.cmp(b.0))
                .then_with(|| a.2.cmp(&b.2))
        });
        out
    }

    /// The `inline_ref_vars` set, for the snapshot encoder.
    #[must_use]
    pub(crate) fn snapshot_inline_refs(&self) -> Vec<u16> {
        self.inline_ref_vars.iter().copied().collect()
    }

    /// Reconstruct a `Function` from a snapshot (C4 decode).  Every field
    /// codegen does not read is filled with its post-parse default — harmless
    /// because `scopes::check` is not re-run on the load path.
    #[must_use]
    pub(crate) fn from_snapshot(
        name: &str,
        file: &str,
        vars: Vec<RestoredVar>,
        names: Vec<(String, u16, bool)>,
        inline_refs: Vec<u16>,
    ) -> Function {
        let mut f = Function::new(name, file);
        for (i, r) in vars.iter().enumerate() {
            if r.owner_witness != u16::MAX {
                f.owner_witness.insert(i as u16, r.owner_witness);
            }
            if r.rebind_orig != u16::MAX {
                f.rebind_orig.insert(i as u16, r.rebind_orig);
            }
            if r.buffer_witnessed {
                f.buffer_witnessed_vars.insert(i as u16);
            }
        }
        f.variables = vars
            .into_iter()
            .map(|r| Variable {
                name: r.name,
                kind: if r.made {
                    NameKind::Made
                } else {
                    NameKind::Written
                },
                type_def: r.type_def,
                stack_pos: r.stack_pos,
                uses: r.uses,
                argument: r.argument,
                stack_allocated: r.stack_allocated,
                skip_free: r.skip_free,
                captured: r.captured,
                observed: false,
                head_cell: u32::MAX,
                head_dense: false,
                caller_hidden_buf: r.caller_hidden_buf,
                view_elided: r.view_elided,
                text_view: false,
                lazy_buffer: r.lazy_buffer,
                deferred_first_bind: r.deferred_first_bind,
                linked_narrow: r.linked_narrow,
                store_text_link: r.store_text_link,
                user_named: r.user_named,
                user_appended: r.user_appended,
                copy_bound: r.copy_bound,
                value_const: r.value_const,
                scope: r.scope,
                viewed: Vec::new(),
                // codegen-irrelevant post-parse defaults (not stored):
                source: (0, 0),
                delivers: false,
                uses_at_write: 0,
                ref_home: false,
                place_buffer: false,
                target_mentions: 0,
                write_source: (0, 0),
                nullable_line: 0,
                blind_capture: false,
                pass1_deps: Vec::new(),
                unresolved_pass1_read: false,
                defined: false,
                const_binding: false,
                loop_word: false,
                amp_link: false,
                place_argument_link: false,
                amp_linked_by: u16::MAX,
                amp_linked_many: false,
                amp_container_link: false,
                keyed_link: false,
                iteration_source: false,
                walk_scratch: false,
                first_def: u32::MAX,
                last_use: 0,
                pre_assigned_pos: u16::MAX,
                promoted_from: u16::MAX,
                was_loop_var: false,
                created_in_loop: u16::MAX,
            })
            .collect();
        for (n, v, made) in names {
            let kind = if made {
                NameKind::Made
            } else {
                NameKind::Written
            };
            // A variable takes the kind of the entry that binds its own name.
            if let Some(var) = f.variables.get_mut(v as usize)
                && var.name == n
            {
                var.kind = kind;
            }
            f.bind(VarName::new(&n, kind), v);
        }
        f.inline_ref_vars = inline_refs.into_iter().collect();
        // A snapshot is taken AFTER `scopes::check` ran (the stored `code`
        // already carries its free-ops); mark the reconstructed function
        // `done` so a load-path `scopes::check` skips it and does not
        // double-insert those frees.
        f.done = true;
        f
    }

    /// `@FR-O-Borrow-Final`: take the dependency lists pass 1 left on every local of the table pass 2 starts
    /// from OUT of their types, so pass 2 derives each list itself, and keep each as the
    /// variable's lookahead record (`pass1_deps`).  A parameter keeps its list: that is the
    /// signature's, not pass 1's analysis.  Unioned into pass 2 instead, a caller typed against a
    /// callee's pass-1 return kept a borrow of a store it owned, and never freed it (loft#2660).
    pub fn strip_carried_deps(&mut self) {
        for v in &mut self.variables {
            // A type with no list anywhere is already pass 2's: left as it is, it costs nothing.
            if !v.argument && v.type_def.carries_deps() {
                v.pass1_deps = v.type_def.depend();
                v.type_def = v.type_def.without_deps();
            }
        }
    }

    /// `@FR-O-Borrow-Final` — whether pass 1 ended with `var_nr` borrowing a store other than its own: the
    /// LOOKAHEAD a bind reads when a later statement may turn an owner into a view (a literal
    /// bound to `r` that `r = b.tp` rebinds further down): [`Self::is_independent`]'s question,
    /// asked of pass 1's final list.  Empty on pass 1 and wherever the lists stay in the types;
    /// such a caller reads the type as before.
    #[must_use]
    pub fn viewed_in_pass_one(&self, var_nr: u16) -> bool {
        let Some(v) = self.variables.get(var_nr as usize) else {
            return false;
        };
        if v.unresolved_pass1_read {
            return true;
        }
        let d = &v.pass1_deps;
        !(d.is_empty()
            || (d.len() == 1
                && d[0] == var_nr
                && !matches!(
                    v.type_def.base(),
                    Type::Reference(_, _) | Type::Enum(_, true, _)
                )))
    }

    pub fn append(&mut self, other: &mut Function) {
        self.current_loop = u16::MAX;
        self.logging = other.logging;
        self.unique.clear();
        other.unique.clear();
        self.loop_binds.clear();
        other.loop_binds.clear();
        self.mv_field_origin.clear();
        other.mv_field_origin.clear();
        // CARRIED, not cleared, unlike the per-pass counters above: the reader is
        // `scopes::tuple_member_backing`, which runs AFTER parsing, so an entry that did not
        // survive the hand-back to the definition would be an empty table by the time it is
        // asked.  Idempotent to carry — a hold gets the same variable number on both passes,
        // so pass 2 re-inserts what pass 1 put there.
        self.tuphold_origin.clear();
        self.tuphold_origin.clone_from(&other.tuphold_origin);
        self.loop_step_views.clear();
        self.loop_step_views.clone_from(&other.loop_step_views);
        self.walk_replace = other.walk_replace.take();
        self.text_payload_views
            .clone_from(&other.text_payload_views);
        self.pattern_captures.clone_from(&other.pattern_captures);
        self.is_captures.clone_from(&other.is_captures);
        self.place_literals.clone_from(&other.place_literals);
        self.author_binds.clone_from(&other.author_binds);
        self.keyed_views.clone_from(&other.keyed_views);
        self.materialised_views
            .clone_from(&other.materialised_views);
        self.const_views.clone_from(&other.const_views);
        self.standing_places.clone_from(&other.standing_places);
        self.group_write_views.clone_from(&other.group_write_views);
        // CARRIED for the same reason, and read by the same pass.
        self.tuple_backings.clear();
        self.tuple_backings.clone_from(&other.tuple_backings);
        // CARRIED for the same reason: `scopes::capture_join_candidates` reads it after
        // parsing (loft#1721).
        self.join_owners.clear();
        self.join_owners.clone_from(&other.join_owners);
        self.owned_joins.clone_from(&other.owned_joins);
        self.moved_joins.clone_from(&other.moved_joins);
        self.ref_evacuations.clone_from(&other.ref_evacuations);
        self.ref_named.clone_from(&other.ref_named);
        // CARRIED: pass 1 promotes a `text?` local to a hidden work buffer and pass 2 reads
        // the mark at that local's own declaration (loft#1616).
        self.nullable_text_buffers.clear();
        self.nullable_text_buffers
            .clone_from(&other.nullable_text_buffers);
        // CARRIED: pass 1 makes the capture placeholders and the lambda's pass 2 retires them.
        self.capture_placeholders.clear();
        self.capture_placeholders
            .clone_from(&other.capture_placeholders);
        self.loop_ord = 0;
        other.loop_ord = 0;
        self.loop_ord_of.clear();
        self.loop_ord_of.clone_from(&other.loop_ord_of);
        // CARRIED, not cleared: this is exactly the map pass 2 reads to hand each loop the
        // binding pass 1 gave it (loft#1145).  The ordinal keys it, and the ordinal restarts
        // per pass, so the entries line up.
        self.body_binds.clear();
        self.body_binds.clone_from(&other.body_binds);
        // CARRIED: pass 2 hands each match site the subject name pass 1 gave it.
        self.subject_sites.clear();
        self.subject_sites.clone_from(&other.subject_sites);
        self.loops.clear();
        self.loops.append(&mut other.loops);
        self.variables.clear();
        self.variables.append(&mut other.variables);
        for v in &mut self.variables {
            v.uses = 0;
            v.target_mentions = 0;
        }
        self.work_text = 0;
        self.work_ctext = 0;
        self.work_text_p2 = 0;
        self.work_ref = 0;
        self.work_ref_p2 = 0;
        self.work_vdb = 0;
        self.work_kvb = 0;
        self.work_fmt = 0;
        self.work_texts.clear();
        self.work_refs.clear();
        self.work_claims.clear();
        self.arm_consumed.clear();
        self.arm_consumed.clone_from(&other.arm_consumed);
        self.inline_ref_vars.clear();
        self.inline_ref_vars.clone_from(&other.inline_ref_vars);
        self.names.clear();
        self.names.clone_from(&other.names);
        other.names.clear();
        self.made_names.clear();
        self.made_names.clone_from(&other.made_names);
        other.made_names.clear();
        self.loop_scopes.clear();
        self.loop_scopes.clone_from(&other.loop_scopes);
        self.loop_seq_ranges.clear();
        self.loop_seq_ranges.clone_from(&other.loop_seq_ranges);
        self.scope_origins.clear();
        self.scope_origins.clone_from(&other.scope_origins);
        self.closure_var_map.clear();
        self.closure_var_map.clone_from(&other.closure_var_map);
        other.closure_var_map.clear();
        self.fn_lambda_map.clear();
        self.fn_lambda_map.clone_from(&other.fn_lambda_map);
        other.fn_lambda_map.clear();
        // What an assignment gave a local is what the text above a lambda says: each pass collects it
        // anew, or the second would capture a closure assigned further down.
        self.fn_sources.clear();
        other.fn_sources.clear();
        self.first_closures = std::mem::take(&mut other.first_closures);
        // @PLN87 P2.1 — carry the parsed pass's rebind-witness map into the
        // stored function so `scopes::check` can emit the function-exit
        // `OpFreeRefIfDistinct`.  Cleared first so a re-parse can't leave a
        // stale param→witness entry.
        self.rebind_orig.clear();
        self.rebind_orig.clone_from(&other.rebind_orig);
        self.owner_witness.clear();
        self.owner_witness.clone_from(&other.owner_witness);
        // CARRIED: the `&` binds' pairs are what `same_place_names` reads, and `(M-Fixed)`'s
        // guard check asks it after parsing.  Dropped here, a stack link to a plain value
        // (`l = &c`, whose type carries no dependency) named no place once the body was
        // stored, and a guard that wrote `c` through `l` was not refused (P7's f02).
        self.amp_link_edges.clear();
        self.amp_link_edges.clone_from(&other.amp_link_edges);
        self.dense_links.clone_from(&other.dense_links);
    }

    /// The highest `N` among this table's `<prefix><N>` names — the number a work counter must
    /// start past so a new mint cannot re-claim a name something already depends on.  Matches
    /// `<prefix>` followed by digits ONLY, so `__ref_` does not read `__ref_p2_1` as its own.
    fn highest_minted(table: &Function, prefix: &str) -> u16 {
        table
            .names
            .keys()
            .chain(table.made_names.keys())
            .filter_map(|n| n.strip_prefix(prefix))
            .filter(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
            .filter_map(|rest| rest.parse::<u16>().ok())
            .max()
            .unwrap_or(0)
    }

    pub fn copy(other: &Function) -> Self {
        Function {
            // The build facts belong to one finished scope pass, and a copy starts another.
            capture_builds: None,
            adopter_released: std::collections::HashSet::new(),
            amp_link_edges: other.amp_link_edges.clone(),
            dense_links: other.dense_links.clone(),
            pass2_rebuilt: std::collections::HashSet::new(),
            untyped_binds: std::collections::HashSet::new(),
            pass1_untyped_bind: std::collections::HashSet::new(),
            nullable_text_buffers: other.nullable_text_buffers.clone(),
            capture_placeholders: other.capture_placeholders.clone(),
            join_owners: other.join_owners.clone(),
            owned_joins: other.owned_joins.clone(),
            moved_joins: other.moved_joins.clone(),
            ref_evacuations: other.ref_evacuations.clone(),
            ref_named: other.ref_named.clone(),
            name: other.name.clone(),
            made_def: other.made_def,
            def_source: other.def_source,
            file: other.file.clone(),
            current_loop: u16::MAX,
            unique: HashMap::new(),
            loop_binds: HashMap::new(),
            made_loop_labels: HashSet::new(),
            subject_sites: other.subject_sites.clone(),
            mv_field_origin: HashMap::new(),
            len_bound_locals: HashMap::new(),
            char_count_locals: HashSet::new(),
            byte_offset_locals: HashSet::new(),
            // Carried for the same reason `append` carries it: the scope pass reads this map
            // off the copy it works on, long after parsing.
            tuphold_origin: other.tuphold_origin.clone(),
            loop_step_views: other.loop_step_views.clone(),
            walk_replace: other.walk_replace.clone(),
            text_payload_views: other.text_payload_views.clone(),
            pattern_captures: other.pattern_captures.clone(),
            is_captures: other.is_captures.clone(),
            place_literals: other.place_literals.clone(),
            author_binds: other.author_binds.clone(),
            keyed_views: other.keyed_views.clone(),
            materialised_views: other.materialised_views.clone(),
            const_views: other.const_views.clone(),
            standing_places: other.standing_places.clone(),
            group_write_views: other.group_write_views.clone(),
            tuple_backings: other.tuple_backings.clone(),
            tuple_backings_seen: std::collections::HashSet::new(),
            viewed_argument: std::collections::HashSet::new(),
            // loft#1145 — the ordinal RESTARTS per pass (it is what makes the key stable),
            // but the maps it keys are CARRIED: they are how pass 2 hands each loop the
            // binding pass 1 gave it.  Cleared here, pass 2's third loop found the second
            // loop's binding through the plain `names` map and re-typed it — the failure
            // this pair of clones is the fix for.
            loop_ord: 0,
            loop_ord_of: other.loop_ord_of.clone(),
            body_binds: other.body_binds.clone(),
            loop_writes: Vec::new(),
            field_walks: Vec::new(),
            loops: other.loops.clone(),
            variables: other.variables.clone(),
            annotated: other.annotated.clone(),
            arm_consumed: other.arm_consumed.clone(),
            // Every work COUNTER starts past the names the table already carries — derived from
            // the NAMES, not copied, because the stored number is not trustworthy at every
            // instantiation (a monomorph built from a pass-1 body, a reset between the passes).
            // The live sets below do not carry.
            // A monomorph is this table plus passes that MINT (a boxed tuple return, a text
            // return buffer, a par lowering), and a name is a SITE only within one pass:
            // `work_refs` reuses an existing `__ref_N` by name when the counter is behind it.
            // Starting at 0 here handed `promote_monomorph_tuple_return` the `__ref_1` the
            // template's tuple-member copy had already claimed, retyping the member's backing
            // into the return record while `t` still depended on it — the caller read zeroes
            // (the join of the tuple-member copy and the @FR-F-Ret walk).  Past the carried
            // names, a monomorph-time mint is always new; the empty sets keep the before/after
            // snapshots the passes take (`work_texts()`) meaning "minted here".
            work_text: Self::highest_minted(other, "__work_"),
            work_ctext: Self::highest_minted(other, "__work_c"),
            work_text_p2: Self::highest_minted(other, "__work_p2_"),
            work_ref: Self::highest_minted(other, "__ref_"),
            work_ref_p2: Self::highest_minted(other, "__ref_p2_"),
            work_vdb: Self::highest_minted(other, "__vdb_"),
            work_kvb: Self::highest_minted(other, "__kvb_"),
            work_fmt: Self::highest_minted(other, "__fmt_"),
            work_texts: BTreeSet::new(),
            work_refs: BTreeSet::new(),
            work_claims: Vec::new(),
            work_buffer_refs: other.work_buffer_refs.clone(),
            inline_ref_vars: other.inline_ref_vars.clone(),
            borrow_arm_vars: other.borrow_arm_vars.clone(),
            caller_record_vars: other.caller_record_vars.clone(),
            buffer_witnessed_vars: other.buffer_witnessed_vars.clone(),
            self_dropping_buffers: other.self_dropping_buffers.clone(),
            par_rows: other.par_rows.clone(),
            names: other.names.clone(),
            made_names: other.made_names.clone(),
            loop_scopes: other.loop_scopes.clone(),
            loop_seq_ranges: other.loop_seq_ranges.clone(),
            scope_origins: other.scope_origins.clone(),
            logging: other.logging,
            done: other.done,
            closure_var_map: other.closure_var_map.clone(),
            fn_lambda_map: other.fn_lambda_map.clone(),
            fn_sources: other.fn_sources.clone(),
            first_closures: other.first_closures.clone(),
            rebind_orig: other.rebind_orig.clone(),
            owner_witness: other.owner_witness.clone(),
        }
    }

    /// How many loops this pass has opened in this table: two readings that differ hold a loop
    /// between them, whatever its lowering kept of it.
    #[must_use]
    pub fn loops_opened(&self) -> u32 {
        u32::from(self.loop_ord)
    }

    pub fn start_loop(&mut self) -> u16 {
        // loft#1145 — give this loop its per-PASS ordinal, then re-point every name whose
        // body-local binding belongs to it.  On pass 1 the map is empty here and fills as
        // the body parses; on pass 2 the entries are pass 1's, so each loop is handed the
        // binding it had — without this, `names` (cloned from pass 1 by `Function::append`)
        // starts pass 2 pointing at whichever loop bound the name LAST, and the FIRST loop
        // re-typed that slot instead of its own.  The same act `loop_variable` performs for
        // the loop's own variable, at the same moment.
        let ord = self.loop_ord;
        self.loop_ord = self.loop_ord.saturating_add(1);
        let rebind: Vec<(String, u16, NameKind)> = self
            .body_binds
            .iter()
            .filter(|((o, _), _)| *o == ord)
            .map(|((_, n), &(v, k))| (n.clone(), v, k))
            .collect();
        for (n, v, kind) in rebind {
            self.bind(VarName { text: &n, kind }, v);
        }
        self.loop_ord_of.insert(self.loops.len() as u16, ord);
        self.loops.push(Iterator {
            inside: self.current_loop,
            variable: u16::MAX,
            on: 0,
            db_tp: u16::MAX,
            value: Box::new(Value::Null),
            coll_var: u16::MAX,
            snapshot_var: u16::MAX,
            snapshot_tp: u16::MAX,
            cursor: u16::MAX,
            counter: u16::MAX,
            len_bound: None,
            source_places: Vec::new(),
            state_var: u16::MAX,
            step_var: u16::MAX,
            element_place: None,
            filter_var: u16::MAX,
        });
        self.current_loop = self.loops.len() as u16 - 1;
        // loft#2676, `@F100` — the body may run zero times, so a write the loop's code makes
        // is never what shows a write before it dead: `hit = false; while … { hit = true; } hit`
        // reads the `false` on an empty run.  Every loop form opens here (`while`, `for`, a
        // comprehension), which is why the reset lives here and not at each of them.
        self.loop_writes.push(self.save_and_clear_write_state());
        self.clear_write_state();
        self.current_loop
    }

    pub fn loop_var(&mut self, variable: u16) {
        self.loops[self.current_loop as usize].variable = variable;
        // C61.local: track that this variable has served as a for-loop
        // variable at some point in the function.  Used to distinguish
        // a sequential for-loop reuse (safe) from an outer-local shadow
        // (silent clobber) at parse-for time.
        if (variable as usize) < self.variables.len() {
            self.variables[variable as usize].was_loop_var = true;
        }
    }

    /// The loops a jump of `level` ends: the current one and the `level` around it.
    pub(crate) fn loops_out(&self, level: u16) -> Vec<u16> {
        let mut at = self.current_loop;
        let mut out = Vec::new();
        for _ in 0..=level {
            let Some(l) = self.loops.get(at as usize) else {
                break;
            };
            out.push(at);
            at = l.inside;
        }
        out
    }

    /// Record that `variable` serves as a loop's variable WITHOUT making a loop current — the
    /// compile-time `for f in x#fields` walk, which unrolls into one block per field and has no
    /// run-time loop for a `break` to leave.  Unrecorded, a later `for f` over anything was
    /// refused as shadowing "a local named 'f'" (loft#1717).
    pub fn served_as_loop_var(&mut self, variable: u16) {
        if (variable as usize) < self.variables.len() {
            self.variables[variable as usize].was_loop_var = true;
        }
    }

    /// Has this variable served as a `for` loop's variable anywhere in this function?
    ///
    /// Read by `scopes.rs`'s dep-init prefix (loft#1135): a loop variable is assigned
    /// unconditionally by its own header, inside its own loop, so it never needs a slot
    /// reserved for it somewhere else — and reserving one registers it in the scope of
    /// whatever dep list happened to name it first, which is not where it lives.
    ///
    /// C61.local also reserved this for a future liveness-aware diagnostic that would reject
    /// `x = 5; for x in …` when the outer `x` has a live read after the loop.
    #[must_use]
    pub fn was_loop_var(&self, var_nr: u16) -> bool {
        if var_nr == u16::MAX || (var_nr as usize) >= self.variables.len() {
            return false;
        }
        self.variables[var_nr as usize].was_loop_var
    }

    pub fn set_loop(&mut self, on: u8, db_tp: u16, value: &Value) {
        // D-key-1: a keyed range / partial-key subscript used in a VALUE position (not a
        // `for`/comprehension iterable) reaches `fill_iter` with no active loop.  Skip the
        // loop-slot write instead of indexing `loops[u16::MAX]` and panicking — `parse_key`
        // emits a clean "keyed slice is a for-only iterator" diagnostic that aborts the
        // compile before this never-consumed loop state could matter.
        if self.current_loop == u16::MAX || self.current_loop as usize >= self.loops.len() {
            return;
        }
        let l = &mut self.loops[self.current_loop as usize];
        l.on = on;
        l.db_tp = db_tp;
        *l.value = value.clone();
        // Auto-extract coll_var when the iterated expression is a plain variable.
        // For vector loops this will be overridden by set_coll_var() because the
        // iterator works on a unique temp copy, not the original user variable.
        l.coll_var = if let Value::Var(v) = value {
            *v
        } else {
            u16::MAX
        };
    }

    /// Record the local holding this loop's packed iterator state — see `Iterator::state_var`.
    /// Called from the site that CREATES the cursor, so the two keyed lowerings cannot drift
    /// in what they call it. No-op when there is no active loop, matching `set_loop`.
    pub(crate) fn set_loop_state_var(&mut self, var_nr: u16) {
        if self.current_loop == u16::MAX || self.current_loop as usize >= self.loops.len() {
            return;
        }
        self.loops[self.current_loop as usize].state_var = var_nr;
    }

    /// Override the iterated collection variable after `set_loop`.
    /// Called from `parse_for` for vector loops where a unique temp copy is created:
    /// the iterator runs over the copy, but the user-visible variable is `orig_var`.
    pub fn set_coll_var(&mut self, orig_var: u16) {
        self.loops[self.current_loop as usize].coll_var = orig_var;
    }

    /// Record the snapshot variable the current loop walks (see `Loop::snapshot_var`).
    pub fn set_snapshot_var(&mut self, var_nr: u16, db_tp: u16) {
        let l = &mut self.loops[self.current_loop as usize];
        l.snapshot_var = var_nr;
        l.snapshot_tp = db_tp;
    }

    /// Override the iterated collection `value` expression after `set_loop`.
    /// Called from `parse_for` for vector loops so that `is_iterated_value` can compare
    /// the original user-written expression (e.g. `db.items`) instead of the internal
    /// temp-copy variable that `set_loop` records.
    pub fn set_coll_value(&mut self, orig_value: Value) {
        *self.loops[self.current_loop as usize].value = orig_value;
    }

    /// @PLN102 strict-index lint — record the vector whose `len(...)` bounds the current
    /// loop's range (`for i in 0..len(X)` → `X`'s `VecKey`). No-op when there is no active
    /// loop. Set from `parse_in_range_body` right after the range's upper bound is parsed.
    pub(crate) fn set_loop_len_bound(&mut self, vk: VecKey) {
        if self.current_loop != u16::MAX && (self.current_loop as usize) < self.loops.len() {
            self.loops[self.current_loop as usize].len_bound = Some(vk);
        }
    }

    /// The variable the loop now being parsed binds, or `u16::MAX` outside a loop or before
    /// the header has bound it.
    pub(crate) fn current_loop_variable(&self) -> u16 {
        if self.current_loop == u16::MAX || self.current_loop as usize >= self.loops.len() {
            return u16::MAX;
        }
        self.loops[self.current_loop as usize].variable
    }

    /// `@FR-I-For` — record a place the current loop's source reads (see
    /// `Iterator::source_places`).  No-op when there is no active loop.
    pub(crate) fn add_loop_source_place(&mut self, place: &Value) {
        if self.current_loop == u16::MAX || self.current_loop as usize >= self.loops.len() {
            return;
        }
        let places = &mut self.loops[self.current_loop as usize].source_places;
        let place = place.unspan().clone();
        if !places.contains(&place) {
            places.push(place);
        }
    }

    /// `@FR-I-For` — the place an ACTIVE loop's source reads that a write to `target` changes:
    /// `target` is that place, or a place it lies inside (`st` holds `st.n`).  A write INTO a
    /// place (`w[0] = …` under a `len(w)` bound) changes no value the source read.  The flag
    /// says whether that loop is the innermost one open.
    pub(crate) fn loop_source_written(&self, target: &Value) -> Option<(Value, bool)> {
        let target = target.unspan();
        let mut c = self.current_loop;
        while c != u16::MAX {
            for place in &self.loops[c as usize].source_places {
                let mut p = place;
                loop {
                    if p.unspan() == target {
                        return Some((place.clone(), c == self.current_loop));
                    }
                    match p.unspan() {
                        Value::Call(_, args) if !args.is_empty() => p = &args[0],
                        // A field of an OPEN instance: its receiver, as `OpGetField`'s.
                        Value::Block(bl) if bl.name == crate::data::TV_FIELD => {
                            match bl.operators.get(2) {
                                Some(r) => p = r,
                                None => break,
                            }
                        }
                        _ => break,
                    }
                }
            }
            c = self.loops[c as usize].inside;
        }
        None
    }

    /// `counter`, a loop's `x#index` just made: a later loop of the same name takes the same
    /// local over, so what an earlier one counted in ends here (`byte_offset_locals`; a text
    /// walk says it again).
    pub(crate) fn renew_counter(&mut self, counter: u16) -> u16 {
        self.byte_offset_locals.remove(&counter);
        counter
    }

    /// @PLN102 strict-index lint — the `len(...)` bound recorded for the active for-loop
    /// whose variable is `var_nr` (walks the active-loop chain like `is_active_loop_var`).
    /// `None` when `var_nr` is not an active loop var or the loop wasn't a `0..len(X)` range.
    pub(crate) fn loop_len_bound(&self, var_nr: u16) -> Option<VecKey> {
        if var_nr == u16::MAX {
            return None;
        }
        let mut c = self.current_loop;
        while c != u16::MAX {
            if self.loops[c as usize].variable == var_nr {
                return self.loops[c as usize].len_bound;
            }
            c = self.loops[c as usize].inside;
        }
        None
    }

    /// C61: returns true when `var_nr` is the loop *variable* (the `<id>`
    /// bound by `for <id> in …`) of any currently active for-loop,
    /// including outer loops.  Used to detect nested same-name loops.
    pub fn is_active_loop_var(&self, var_nr: u16) -> bool {
        if var_nr == u16::MAX {
            return false;
        }
        let mut c = self.current_loop;
        while c != u16::MAX {
            if self.loops[c as usize].variable == var_nr {
                return true;
            }
            c = self.loops[c as usize].inside;
        }
        false
    }

    /// Returns true when `var_nr` is the collection variable of any currently active
    /// for-loop (including outer loops).  Used to detect unsafe mutation during iteration.
    pub fn is_iterated_var(&self, var_nr: u16) -> bool {
        if var_nr == u16::MAX {
            return false;
        }
        let mut c = self.current_loop;
        while c != u16::MAX {
            if self.loops[c as usize].coll_var == var_nr {
                return true;
            }
            c = self.loops[c as usize].inside;
        }
        false
    }

    /// Returns true when `val` structurally matches the iterated-collection expression of
    /// any currently active for-loop.  Catches field-access cases like `db.items` where
    /// `coll_var` is `u16::MAX` (no single variable covers the expression).
    pub fn is_iterated_value(&self, val: &Value) -> bool {
        if matches!(val, Value::Null) {
            return false;
        }
        // Plan-07 phase 1: compare via unspan() so the iterated-collection
        // expression `db.items` (parsed once for the for-loop) and the
        // mutating expression `db.items` (parsed again at the `+=` site)
        // — each potentially wrapped at a different source position —
        // still compare equal.
        let unspanned = val.unspan();
        let mut c = self.current_loop;
        while c != u16::MAX {
            if *self.loops[c as usize].value.unspan() == *unspanned {
                return true;
            }
            c = self.loops[c as usize].inside;
        }
        false
    }

    /// How many loops enclose the code being parsed now: 0 at a function's top level.
    #[must_use]
    pub fn loop_depth(&self) -> u16 {
        let mut depth = 0;
        let mut l = self.current_loop;
        while l != u16::MAX {
            depth += 1;
            l = self.loops[l as usize].inside;
        }
        depth
    }

    /// Whether a statement in loop `a` and one in loop `b` stand in one loop together: some
    /// loop is `a` or around it, and `b` or around it.  `u16::MAX` stands in no loop.
    pub(crate) fn loops_meet(&self, a: u16, b: u16) -> bool {
        let mut x = a;
        while x != u16::MAX {
            let mut y = b;
            while y != u16::MAX {
                if x == y {
                    return true;
                }
                y = self.loops[y as usize].inside;
            }
            x = self.loops[x as usize].inside;
        }
        false
    }

    /**
    Stop the current loop.
    # Panics
    When this loop is not started.
    */
    pub fn finish_loop(&mut self, loop_nr: u16) {
        assert_eq!(self.current_loop, loop_nr, "Incorrect loop finish");
        self.current_loop = self.loops[self.current_loop as usize].inside;
        if let Some(writes) = self.loop_writes.pop() {
            self.restore_write_state(&writes);
        }
    }

    /// Register `count_var` as the `#count` of the loop whose iteration variable
    /// is `loop_var` — searched OUTWARD from the current loop, not assumed to be
    /// it.
    ///
    /// loft#794 — `#count` vars are minted on first READ, and a read of an OUTER
    /// loop's `#count` happens while the parser sits in an INNER loop. Stamping
    /// the current loop then re-pointed the inner loop's counter at the outer
    /// loop's variable: with only the outer one read the inner loop silently
    /// incremented the WRONG counter, and with both read in the same body the
    /// inner loop's own count var was left with no init and no stack slot, which
    /// aborted the compiler ("Incorrect var q#count[65535]") on both backends.
    ///
    /// `false` where `loop_var` is the variable of no enclosing loop: it has no passes to count
    /// (loft#3461), and the caller refuses the word.
    pub fn loop_count_of(&mut self, loop_var: u16, count_var: u16) -> bool {
        if self.field_walks.contains(&loop_var) {
            return true;
        }
        let mut c = self.current_loop;
        while c != u16::MAX {
            if self.loops[c as usize].variable == loop_var {
                self.loops[c as usize].counter = count_var;
                return true;
            }
            c = self.loops[c as usize].inside;
        }
        false
    }

    pub fn loop_counter(&mut self) -> u16 {
        self.loops[self.current_loop as usize].counter
    }

    /// The body of an unrolled `x#fields` walk over `var` starts.  The walk is no runtime loop and
    /// numbers its passes itself, so no loop's counter is asked for `var#count`.
    pub fn enter_field_walk(&mut self, var: u16) {
        self.field_walks.push(var);
    }

    pub fn leave_field_walk(&mut self) {
        self.field_walks.pop();
    }

    /// How many loops out `variable` names, counting from the innermost — the depth
    /// `#break` / `#continue` jump — or `None` when it names no enclosing loop.
    ///
    /// Matched on the BINDING the name currently denotes, not on the spelling: two `for i`
    /// loops in one function are two variables and only one of them is bound to `i` here
    /// (loft#915).  Comparing names would walk past a loop whose variable is `i#1` and
    /// answer the chain length, which is a jump out of the wrong loop.
    ///
    /// `Option` because "not found" and "the outermost loop" are different answers and
    /// this used to give them the same one: the walk exited on its CONDITION, so falling
    /// off the end returned the chain length — one past the deepest valid level, with no
    /// signal. `Scopes::scan` then indexed `loops.len() - lv - 1` and underflowed a
    /// `usize`, so naming any declared non-loop local in `k#break` was an internal
    /// compiler error reporting index 18446744073709551615 (loft#998). Returning on the
    /// MATCH instead is what makes the missing case impossible to fall out of.
    ///
    /// An unbound name is `None` too — it names no loop, which is the same answer as a
    /// bound one that names no loop.
    /// `@FR-I-Cursor` — the current loop steps the cursor variable `v` in place.
    pub fn set_loop_cursor(&mut self, v: u16) {
        if self.current_loop != u16::MAX {
            self.loops[self.current_loop as usize].cursor = v;
        }
    }

    /// `@FR-I-Remove` — the cursor variable stepped by the enclosing loop whose binder is
    /// `for_var`, or `u16::MAX` when `for_var` does not walk a cursor.
    #[must_use]
    pub fn loop_cursor_of_var(&self, for_var: u16) -> u16 {
        let mut c = self.current_loop;
        while c != u16::MAX {
            if self.loops[c as usize].variable == for_var {
                return self.loops[c as usize].cursor;
            }
            c = self.loops[c as usize].inside;
        }
        u16::MAX
    }

    /// The break level of the nearest enclosing loop that steps cursor `v`, or `None`.
    #[must_use]
    pub fn loop_of_cursor(&self, v: u16) -> Option<u16> {
        let mut c = self.current_loop;
        let mut nr = 0;
        while c != u16::MAX {
            if self.loops[c as usize].cursor == v {
                return Some(nr);
            }
            c = self.loops[c as usize].inside;
            nr += 1;
        }
        None
    }

    #[track_caller]
    pub fn loop_nr(&self, variable: VarName) -> Option<u16> {
        let target = self.var(variable);
        if target == u16::MAX {
            return None;
        }
        let mut c = self.current_loop;
        let mut nr = 0;
        while c != u16::MAX {
            if self.loops[c as usize].variable == target {
                return Some(nr);
            }
            c = self.loops[c as usize].inside;
            nr += 1;
        }
        None
    }

    /// The variable names of the enclosing loops, innermost first — what `x#break` may
    /// legally name here. For the diagnostic when it names something else.
    #[must_use]
    pub fn enclosing_loop_names(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut c = self.current_loop;
        while c != u16::MAX {
            let v = self.loops[c as usize].variable;
            if v != u16::MAX {
                let n = self.shown_name(v);
                if !n.is_empty() && !out.iter().any(|s: &String| s == n) {
                    out.push(n.to_string());
                }
            }
            c = self.loops[c as usize].inside;
        }
        out
    }

    /// The filter of the current loop is about to be read, whose variable is `var_nr`.
    pub(crate) fn set_filter_var(&mut self, var_nr: u16) {
        if let Some(l) = self.loops.get_mut(self.current_loop as usize) {
            l.filter_var = var_nr;
        }
    }

    /// Is `var_nr` the variable of an open loop, in its body or in its filter?
    pub(crate) fn names_loop_element(&self, var_nr: u16) -> bool {
        let mut c = self.current_loop;
        while c != u16::MAX {
            let l = &self.loops[c as usize];
            if var_nr != u16::MAX && (l.variable == var_nr || l.filter_var == var_nr) {
                return true;
            }
            c = l.inside;
        }
        false
    }

    /// Record the place of the element the current loop's variable stands for
    /// (`Iterator::element_place`).  No-op when there is no active loop, matching `set_loop`.
    pub(crate) fn set_loop_element_place(&mut self, place: Option<String>) {
        if self.current_loop == u16::MAX || self.current_loop as usize >= self.loops.len() {
            return;
        }
        self.loops[self.current_loop as usize].element_place = place;
    }

    /// The place of the element the active loop variable `var_nr` stands for.
    pub(crate) fn loop_element_place(&self, var_nr: u16) -> Option<&str> {
        let mut c = self.current_loop;
        while c != u16::MAX {
            if self.loops[c as usize].variable == var_nr
                || self.loops[c as usize].filter_var == var_nr
            {
                return self.loops[c as usize].element_place.as_deref();
            }
            c = self.loops[c as usize].inside;
        }
        // A loop already closed — a `-> &τ` exit is checked after the body: the last loop that
        // had this variable, as the self-host's `loop_places` list answers.
        self.loops
            .iter()
            .rev()
            .find(|l| l.variable == var_nr)
            .and_then(|l| l.element_place.as_deref())
    }

    pub fn loop_on(&self, var_nr: u16) -> u8 {
        let mut c = self.current_loop;
        while c != u16::MAX {
            if self.loops[c as usize].variable == var_nr {
                return self.loops[c as usize].on;
            }
            c = self.loops[c as usize].inside;
        }
        0
    }

    /// The collection the active loop iterates whose COUNTER is `var_nr` — `x#index` of
    /// `for x in v` — or `Value::Null` when `var_nr` counts no active loop.
    #[must_use]
    pub fn loop_value_of_index(&self, var_nr: u16) -> &Value {
        if var_nr == u16::MAX || (var_nr as usize) >= self.variables.len() {
            return &Value::Null;
        }
        let Some(binder) = self.variables[var_nr as usize].name.strip_suffix("#index") else {
            return &Value::Null;
        };
        let mut c = self.current_loop;
        while c != u16::MAX {
            let l = &self.loops[c as usize];
            if l.variable != u16::MAX && self.variables[l.variable as usize].name == binder {
                return &l.value;
            }
            c = l.inside;
        }
        &Value::Null
    }

    /// The walk of the current loop reads its source `from` out of the local `held` from here on.
    pub fn hold_loop_value(&mut self, from: &Value, held: u16) {
        if let Some(l) = self.loops.get_mut(self.current_loop as usize)
            && *l.value == *from
        {
            *l.value = Value::Var(held);
        }
    }

    pub fn loop_value(&self, var_nr: u16) -> &Value {
        let mut c = self.current_loop;
        while c != u16::MAX {
            if self.loops[c as usize].variable == var_nr {
                return &self.loops[c as usize].value;
            }
            c = self.loops[c as usize].inside;
        }
        &Value::Null
    }

    /// The local holding the iterator state of the active loop whose variable is `var_nr`,
    /// or `u16::MAX` when that loop keeps none. Walks the active-loop chain like `loop_on`.
    #[must_use]
    pub fn loop_state_var(&self, var_nr: u16) -> u16 {
        let mut c = self.current_loop;
        while c != u16::MAX {
            if self.loops[c as usize].variable == var_nr {
                return self.loops[c as usize].state_var;
            }
            c = self.loops[c as usize].inside;
        }
        u16::MAX
    }

    pub fn loop_db_tp(&self, var_nr: u16) -> u16 {
        let mut c = self.current_loop;
        while c != u16::MAX {
            if self.loops[c as usize].variable == var_nr {
                return self.loops[c as usize].db_tp;
            }
            c = self.loops[c as usize].inside;
        }
        u16::MAX
    }

    /// `@FR-I-Item` — mint (or reuse) the `{name}#cur@line:col` step variable for the open loop
    /// whose user variable is `var_nr`, or return `var_nr` if no open loop matches.
    pub fn ensure_loop_step_var(&mut self, var_nr: u16, lexer: &mut Lexer) -> u16 {
        let mut c = self.current_loop;
        while c != u16::MAX {
            if self.loops[c as usize].variable == var_nr {
                if self.loops[c as usize].step_var != u16::MAX {
                    return self.loops[c as usize].step_var;
                }
                let tp = self.tp(var_nr).clone();
                if tp.base().heap_def_nr().is_none() || matches!(tp.base(), Type::RefVar(_)) {
                    return var_nr;
                }
                let at = *lexer.pos();
                let name = format!("__cur_{}#@{}:{}", self.name(var_nr), at.line, at.pos);
                let step = self.add_variable(VarName::made(&name), &tp, lexer);
                self.defined(step);
                self.set_skip_free(step);
                self.served_as_loop_var(step);
                self.loops[c as usize].step_var = step;
                return step;
            }
            c = self.loops[c as usize].inside;
        }
        var_nr
    }

    /// `@FR-I-Item` — the step variable already minted for `loop_nr`, or `u16::MAX` if none.
    #[must_use]
    pub fn loop_step_var(&self, loop_nr: u16) -> u16 {
        self.loops
            .get(loop_nr as usize)
            .map_or(u16::MAX, |l| l.step_var)
    }

    /// `@FR-I-Item` — whether `var_nr` is a `__cur_{id}#@line:col` step view (read off its persisted
    /// name so cached IR snapshots answer identically to a fresh parse).
    #[must_use]
    pub fn is_loop_step_view(&self, var_nr: u16) -> bool {
        (var_nr as usize) < self.variables.len()
            && self.label(var_nr).starts_with("__cur_")
            && self.label(var_nr).contains("#@")
    }

    /// `@FR-I-Item`, `@FR-B-View` — the `(container_place, depth)` pairs a loop-step view reads.
    #[must_use]
    pub fn loop_step_view_places(&self, var_nr: u16) -> Option<&[((u16, u32), u8)]> {
        self.loop_step_views.get(&var_nr).map(Vec::as_slice)
    }

    /// `@FR-I-Item`, `@FR-B-View` — record the container places `step_var` reads out of.
    pub fn register_loop_step_view(&mut self, step_var: u16, places: Vec<((u16, u32), u8)>) {
        self.loop_step_views.insert(step_var, places);
    }

    /// Return the iterated-collection variable for the loop whose index
    /// variable is `var_nr`, or `u16::MAX` when the loop iterates an
    /// expression that isn't a plain variable.  For a vector or keyed loop this
    /// is the collection the program wrote, not the copy or snapshot it walks.
    #[must_use]
    pub fn loop_coll_var(&self, var_nr: u16) -> u16 {
        let mut c = self.current_loop;
        while c != u16::MAX {
            if self.loops[c as usize].variable == var_nr {
                return self.loops[c as usize].coll_var;
            }
            c = self.loops[c as usize].inside;
        }
        u16::MAX
    }

    /// The snapshot variable of the loop whose loop variable is `var_nr`, or `u16::MAX` when
    /// that loop walks its collection directly, with the database type of the collection the
    /// snapshot was built from (`u16::MAX` when the builder was handed none).  Used by `#remove`
    /// to remove from that collection rather than the snapshot.
    #[must_use]
    pub fn loop_snapshot_var(&self, var_nr: u16) -> (u16, u16) {
        let mut c = self.current_loop;
        while c != u16::MAX {
            let l = &self.loops[c as usize];
            if l.variable == var_nr {
                return (l.snapshot_var, l.snapshot_tp);
            }
            c = l.inside;
        }
        (u16::MAX, u16::MAX)
    }

    /// Number of variables declared in this function (arguments + locals).
    #[must_use]
    pub fn count(&self) -> u16 {
        self.variables.len() as u16
    }

    /// Plan-04 Phase B.3: frame high-water mark — max slot end across
    /// all non-argument placed locals.  Used by `def_code` (B.3.i) to
    /// emit a single `OpReserveFrame(frame_hwm)` at function entry,
    /// which replaces the N per-block `OpReserveFrame(block.var_size)`
    /// paired with `OpFreeStack`.  Returns 0 if no local is placed.
    ///
    /// Dead code until B.3.i wires the caller — kept `pub` because
    /// `Function` is exported.
    #[must_use]
    #[allow(dead_code)]
    pub fn frame_hwm(&self, context: &Context) -> u16 {
        let mut hwm: u16 = 0;
        for v in &self.variables {
            if v.argument || v.stack_pos == u16::MAX {
                continue;
            }
            let end = v.stack_pos.saturating_add(size(&v.type_def, context));
            if end > hwm {
                hwm = end;
            }
        }
        hwm
    }

    /// C23-R7 — variable `var_nr`'s own name with its kind, to bind or look it up again.
    #[must_use]
    pub fn var_name(&self, var_nr: u16) -> VarName<'_> {
        let v = &self.variables[var_nr as usize];
        VarName {
            text: &v.name,
            kind: v.kind,
        }
    }

    /// `@FR-P-Cap-View` — the captures of a pattern a name in scope stands for.
    pub fn captures_in_scope(&self) -> impl std::iter::Iterator<Item = u16> + '_ {
        self.names.values().copied().filter(|&v| self.is_capture(v))
    }

    /// `@FR-P-Cap-View` — did a pattern bind `v`, in a `match` arm or behind an `is`?  An `is`
    /// keeps its captures apart ([`Self::is_captures`]), and its names say so (`_mv_`).
    #[must_use]
    pub fn is_capture(&self, v: u16) -> bool {
        self.pattern_captures.contains(&v) || self.label(v).starts_with("_mv_")
    }

    /// C23-R7 — whose name variable `var_nr` has.
    #[must_use]
    pub fn name_kind(&self, var_nr: u16) -> NameKind {
        self.variables[var_nr as usize].kind
    }

    pub fn name(&self, var_nr: u16) -> &str {
        if var_nr as usize >= self.variables.len() {
            return "??";
        }
        &self.variables[var_nr as usize].name
    }

    /// `@FR-B-Name` — what the compiler asks of variable `var_nr`'s name: its label when the
    /// compiler made it, empty when the program wrote it (C23-R7, C23-R12).  Every test of a
    /// compiler prefix (`__ref_`, `_elm_`, a bare `_`) or of a compiler name (`__retbuf`) reads
    /// this, so a program's `_e` or `__ref_1` matches none of them; a message reads [`Self::name`].
    /// A `Spelled` variable, whose kind no site gave, is the compiler's by its spelling.
    #[must_use]
    pub fn label(&self, var_nr: u16) -> &str {
        match self.variables.get(var_nr as usize) {
            Some(var) if Self::made_var(var) => &var.name,
            _ => "",
        }
    }

    /// C23-R7 — did the compiler make variable `var_nr`?  What a parameter copied from it
    /// carries as `Attribute::name_made`.
    #[must_use]
    pub fn made(&self, var_nr: u16) -> bool {
        self.variables
            .get(var_nr as usize)
            .is_some_and(Self::made_var)
    }

    /// Did the compiler make `var`?  Its kind says; a `Spelled` one is read from its `_` and
    /// from `user_named`, the debt C23-R7's build order counts.  A made one the compiler marked
    /// [`Self::mark_user_named`] is the program's to every pass after: the discard of a fresh
    /// droppable value is `{ _q = value; }`, scoped and released as a local the program wrote.
    /// It stays in the made table, so no name the program writes reaches it.
    fn made_var(var: &Variable) -> bool {
        match var.kind {
            NameKind::Written => false,
            NameKind::Made => !var.user_named,
            NameKind::Spelled => var.name.starts_with('_') && !var.user_named,
        }
    }

    /// The name as the author wrote it — for text a person reads (a diagnostic, an editor
    /// edit).  A second loop over one name binds `f#1` ([`Self::loop_binding`]) because the
    /// native backend declares a local per name; the author wrote `f`, and `f` is what they
    /// can type back.  Only that numeric suffix is removed: `f#index` and `f#count` are
    /// names the author writes themselves.
    #[must_use]
    pub fn written_name(&self, var_nr: u16) -> &str {
        without_binding_number(self.name(var_nr))
    }

    /// The own name of the `&` link whose record local `v` holds (`Parser::hold_group_record`).
    #[must_use]
    pub fn holds_record_of(&self, v: u16) -> Option<&str> {
        let (link, nr) = self.label(v).strip_prefix("_held_")?.rsplit_once('_')?;
        nr.bytes().all(|b| b.is_ascii_digit()).then_some(link)
    }

    /// [`Self::written_name`], and for the result of a `par` loop the name its clause gives it:
    /// the loop's local is `_r_par1` where the author wrote `par(r = …)`.  For a message only.
    #[must_use]
    pub fn shown_name(&self, var_nr: u16) -> &str {
        if let Some(link) = self.holds_record_of(var_nr) {
            return without_binding_number(link);
        }
        let name = self.written_name(var_nr);
        // Asked of the KIND: the row stands for the author's name, so it counts as named by them.
        if self
            .variables
            .get(var_nr as usize)
            .is_none_or(|v| v.kind == NameKind::Written)
        {
            return name;
        }
        name.strip_prefix('_')
            .and_then(|rest| rest.rsplit_once("_par"))
            .filter(|(written, nr)| {
                !written.is_empty() && !nr.is_empty() && nr.bytes().all(|b| b.is_ascii_digit())
            })
            .map_or(name, |(written, _)| written)
    }

    /// Move `var_nr`, which has a scope already, to `scope` — for a pass that hoists the
    /// variable's declaration out of a loop (`opt::loop_record`), whose intervals and slots it
    /// then lays out again.
    pub fn move_scope(&mut self, var_nr: u16, scope: u16) {
        assert!((var_nr as usize) < self.variables.len(), "Unknown variable");
        self.variables[var_nr as usize].scope = scope;
    }

    pub fn set_scope(&mut self, var_nr: u16, scope: u16) {
        assert!((var_nr as usize) < self.variables.len(), "Unknown variable");
        assert_eq!(
            self.variables[var_nr as usize].scope,
            u16::MAX,
            "Variable has a scope"
        );
        self.variables[var_nr as usize].scope = scope;
        self.done = true;
    }

    /// Mark a scope number as corresponding to a loop body (`Value::Loop`).
    /// Variables in loop scopes are freed by `OpFreeStack` when the loop exits;
    /// if-block scopes (`Value::Block`) are NOT marked and live until function return.
    pub fn mark_loop_scope(&mut self, scope: u16) {
        self.loop_scopes.insert(scope);
    }

    /// Returns true if `scope` is a loop-body scope (variables freed by `OpFreeStack`).
    #[allow(dead_code)] // used from integration tests (tests/testing.rs)
    pub fn is_loop_scope(&self, scope: u16) -> bool {
        self.loop_scopes.contains(&scope)
    }

    /// Record the seq-number range [`seq_start`, `seq_end`) for a loop-body scope.
    /// Called by `compute_intervals` when it finishes traversing a `Value::Loop`.
    pub fn record_loop_range(&mut self, scope: u16, seq_start: u32, seq_end: u32) {
        self.loop_seq_ranges.insert(scope, (seq_start, seq_end));
    }

    #[allow(dead_code)] // used from integration tests (tests/testing.rs)
    pub fn loop_seq_range(&self, scope: u16) -> Option<(u32, u32)> {
        self.loop_seq_ranges.get(&scope).copied()
    }

    pub fn record_scope_origin(&mut self, scope: u16, name: &'static str) {
        let short = match name {
            "For block" => "for",
            "For loop" | "Slice materialise" | "For comprehension" => "loop",
            "Formatted string" => "fmt",
            "" => "if",
            o => o,
        };
        self.scope_origins.entry(scope).or_insert(short);
    }

    #[allow(dead_code)] // used from integration tests (tests/testing.rs)
    pub fn scope_origin(&self, scope: u16) -> &'static str {
        self.scope_origins.get(&scope).copied().unwrap_or("block")
    }

    #[allow(dead_code)] // used from integration tests (tests/testing.rs)
    pub fn first_def(&self, var_nr: u16) -> u32 {
        self.variables[var_nr as usize].first_def
    }

    #[allow(dead_code)] // used from integration tests (tests/testing.rs)
    pub fn last_use(&self, var_nr: u16) -> u32 {
        self.variables[var_nr as usize].last_use
    }

    /// Keep `var_nr` live at least as long as `other`: for a variable an emitter reads at
    /// `other`'s sites without the IR naming it there (a promoted buffer's entry witness).
    pub fn extend_last_use_to(&mut self, var_nr: u16, other: u16) {
        let until = self.variables[other as usize].last_use;
        let v = &mut self.variables[var_nr as usize];
        v.last_use = v.last_use.max(until);
    }

    /// Record that `link` was bound `&target`, a LOCAL.  Called at the one `&`-bind
    /// lowering; a re-point calls it again for the second place and both are kept, because
    /// the fact lives on the TARGET.
    pub fn record_amp_link(&mut self, link: u16, target: u16) {
        if link == u16::MAX || target == u16::MAX || link == target {
            return;
        }
        if !self.amp_link_edges.contains(&(link, target)) {
            self.amp_link_edges.push((link, target));
        }
        let Some(t) = self.variables.get_mut(target as usize) else {
            return;
        };
        if t.amp_linked_by != u16::MAX && t.amp_linked_by != link {
            t.amp_linked_many = true;
        }
        t.amp_linked_by = link;
    }

    /// Each `&` bind as (the link, the name it was bound through).  A HEAP link publishes its
    /// target as a dep on its own type rather than through `record_amp_link` (`amp_linked_by`
    /// says why): those pairs are edges too.
    fn link_edges(&self) -> Vec<(u16, u16)> {
        let mut edges = self.amp_link_edges.clone();
        for (l, var) in self.variables.iter().enumerate() {
            let l = l as u16;
            if var.amp_link || var.amp_container_link {
                for t in var.type_def.depend() {
                    if t != l && !edges.contains(&(l, t)) {
                        edges.push((l, t));
                    }
                }
            }
        }
        edges
    }

    /// The names `v` was linked to (`v = &a`), each bind's.
    #[must_use]
    pub fn linked_names(&self, v: u16) -> Vec<u16> {
        let edges = self.link_edges().into_iter();
        edges
            .filter(|&(link, target)| link == v && target < self.count())
            .map(|(_, target)| target)
            .collect()
    }

    /// `@FR-B-Ref-Alias` — may the place the link `v` names be one that another link, or a `&`
    /// parameter, names (`q = &p`)?  That place is not this frame's to replace: the record in it
    /// belongs to whoever holds the place.
    #[must_use]
    pub fn links_a_link(&self, v: u16) -> bool {
        self.linked_names(v)
            .iter()
            .any(|&t| self.is_amp_link(t) || matches!(self.tp(t).base(), Type::RefVar(_)))
    }

    /// `@FR-N-Guard`, `@FR-B-Ref-Lvalue` — the links made through `v`, and through those.
    /// `v = &E` points `v` elsewhere and writes no place, so of the names beside `v` only
    /// these may read otherwise after it.
    pub fn links_through(&self, v: u16) -> Vec<u16> {
        let edges = self.link_edges();
        let mut out: Vec<u16> = Vec::new();
        let mut todo = vec![v];
        while let Some(n) = todo.pop() {
            for &(link, through) in &edges {
                if through == n && link != v && !out.contains(&link) {
                    out.push(link);
                    todo.push(link);
                }
            }
        }
        out
    }

    /// `@FR-N-Guard` — the other names that may be the place `v` names, so a write by any of
    /// them ends a proof made under another: the locals joined to `v` by `&` binds, either way
    /// and through a link to a link, and — for a `&` parameter — every other `&` parameter
    /// whose declared type can be the same place, since a caller may hand one variable to
    /// both (`(F-ParamHeap)`; validity is read from the declared types, not the callers).
    /// A name too many only ends a proof early and warns; a name too few lets a type that
    /// says non-null hold null.
    pub fn same_place_names(&self, v: u16) -> Vec<u16> {
        let mut out: Vec<u16> = Vec::new();
        let mut todo = vec![v];
        let edges = self.link_edges();
        while let Some(n) = todo.pop() {
            for &(a, b) in &edges {
                let other = if a == n {
                    b
                } else if b == n {
                    a
                } else {
                    continue;
                };
                if other != v && !out.contains(&other) {
                    out.push(other);
                    todo.push(other);
                }
            }
        }
        if (v as usize) < self.variables.len()
            && self.is_argument(v)
            && let Type::RefVar(inner) = self.tp(v).base()
        {
            let place = |t: &Type| match t.base() {
                Type::Reference(d, _) | Type::Enum(d, _, _) => {
                    (std::mem::discriminant(t.base()), *d)
                }
                b => (std::mem::discriminant(b), u32::MAX),
            };
            let mine = place(inner);
            for p in 0..self.variables.len() as u16 {
                if p != v
                    && self.is_argument(p)
                    && !out.contains(&p)
                    && matches!(self.tp(p).base(), Type::RefVar(t) if place(t) == mine)
                {
                    out.push(p);
                }
            }
        }
        out
    }

    /// A `&` LINK's target lives at least as long as the link — `@FR-B-Ref-Lvalue`, whose
    /// whole content is that the link names a PLACE, and a place whose slot has been handed
    /// to another local is not that place any more.
    ///
    /// `compute_intervals` ends a local's range at its last use BY NAME, and after `c = &x`
    /// every read and write goes through `c`, so `x` looked dead at its bind.  `assign_slots`
    /// then gave `x`'s slot to a later local and the interpreter read — and WROTE — the
    /// usurper's bytes through the link: `c` answered `7` for `250`, and `c = 99` silently
    /// changed the unrelated live local that had taken the slot.  Native was correct
    /// throughout, because a link there is a raw pointer to a Rust local the compiler keeps
    /// alive, so this was an `@FR-O-NoDiverge` divergence as well as a wrong answer.
    ///
    /// Two channels answer "which link names this local": a HEAP link's own dep list, read
    /// the way `opt::body_writes::link_targets` reads it, and — for a SCALAR link, which
    /// carries no dep — `Variable::amp_linked_by`, recorded on the target at the `&` bind.
    /// The walk is transitive and runs to a fixpoint, because a link may name a link.  It
    /// only ever EXTENDS a range, so a local nothing links to is untouched and ordinary slot
    /// reuse is unaffected.
    pub fn extend_links_to_their_targets(&mut self) {
        // The widest range any `&` link in this function has, for the rare local named by
        // more than one link (`amp_linked_many`): the exact answer would need the set, and a
        // range that is too WIDE only declines a slot reuse, where one too narrow is the
        // defect this exists to close.
        let broadest = self
            .variables
            .iter()
            .filter(|v| matches!(v.type_def.base(), Type::RefVar(_)))
            .map(|v| v.last_use)
            .max()
            .unwrap_or(0);
        // At most one round per link in the chain, and a round that moves nothing stops.
        for _ in 0..self.variables.len().max(1) {
            let mut moved = false;
            // The scalar channel: each target names its link, so read the link's range.
            for t in 0..self.variables.len() {
                let (by, many) = (
                    self.variables[t].amp_linked_by,
                    self.variables[t].amp_linked_many,
                );
                if by == u16::MAX {
                    continue;
                }
                let want = if many {
                    broadest
                } else {
                    self.variables.get(by as usize).map_or(0, |l| l.last_use)
                };
                if self.variables[t].last_use < want {
                    self.variables[t].last_use = want;
                    moved = true;
                }
            }
            // The heap channel: each link names its targets in its own dep list.
            for v in 0..self.variables.len() {
                if !matches!(self.variables[v].type_def.base(), Type::RefVar(_)) {
                    continue;
                }
                let (first, last) = (self.variables[v].first_def, self.variables[v].last_use);
                for d in self.variables[v].type_def.depend() {
                    let Some(t) = self.variables.get_mut(d as usize) else {
                        continue;
                    };
                    if t.last_use < last {
                        t.last_use = last;
                        moved = true;
                    }
                    // A link bound before its target is written holds the target's slot from
                    // the link's own bind, so the two ranges cannot be disjoint at either end.
                    if first != u32::MAX && (t.first_def == u32::MAX || t.first_def > first) {
                        t.first_def = first;
                        moved = true;
                    }
                }
            }
            if !moved {
                break;
            }
        }
    }

    pub fn scope(&self, var_nr: u16) -> u16 {
        if var_nr as usize >= self.variables.len() {
            return u16::MAX;
        }
        self.variables[var_nr as usize].scope
    }

    #[allow(dead_code)] // used from integration tests (tests/testing.rs)
    pub fn size(&self, var_nr: u16, context: &Context) -> u16 {
        size(&self.variables[var_nr as usize].type_def, context)
    }

    pub fn tp(&self, var_nr: u16) -> &Type {
        if var_nr as usize >= self.variables.len() {
            &Type::Null
        } else {
            &self.variables[var_nr as usize].type_def
        }
    }

    /// Point every `Type::Unknown(stub)` in this function's variable types at `target`.
    ///
    /// Sibling of [`Function::substitute_type`], for adoption rather than instantiation.
    /// The two-pass parser pre-populates the whole variable table in pass 1, so a local
    /// whose declared type named a forward reference is stored as `Unknown(stub)` — and
    /// pass 2, which resolves the name correctly, then meets the pass-1 slot and reports
    /// `cannot change type from (integer, unknown) to (integer, Q)` (loft#944). Run after
    /// pass 1, once the declaration has adopted the stub.
    ///
    /// Returns whether anything changed, so the caller can skip the tracing work.
    pub fn resolve_unknown_stub(&mut self, stub_nr: u32, target: &Type) -> bool {
        let mut changed = false;
        for v in &mut self.variables {
            if let Some(new_tp) = Self::rewrite_unknown(&v.type_def, stub_nr, target) {
                v.type_def = new_tp;
                changed = true;
            }
        }
        changed
    }

    /// `Some(rewritten)` when the subtree named `stub`, `None` when it is unchanged.
    /// Walks children through [`Type::for_each_child`]'s variant list, kept in step with
    /// `Data::rewrite_type_opt` — the same question asked of a variable's type.
    fn rewrite_unknown(t: &Type, stub: u32, target: &Type) -> Option<Type> {
        match t {
            Type::Unknown(n) if *n == stub => Some(target.clone()),
            Type::Vector(inner, deps) => Self::rewrite_unknown(inner, stub, target)
                .map(|new| Type::Vector(Box::new(new), deps.clone())),
            Type::RefVar(inner) => {
                Self::rewrite_unknown(inner, stub, target).map(|new| Type::RefVar(Box::new(new)))
            }
            Type::Rewritten(inner) => {
                Self::rewrite_unknown(inner, stub, target).map(|new| Type::Rewritten(Box::new(new)))
            }
            // The idempotent former, for the reason `Data::rewrite_type_opt` gives (@FR-N-Idem).
            Type::Optional(inner) => Self::rewrite_unknown(inner, stub, target).map(Type::optional),
            Type::Tuple(elems) => {
                let mut changed = false;
                let new_elems: Vec<Type> = elems
                    .iter()
                    .map(|e| match Self::rewrite_unknown(e, stub, target) {
                        Some(new_e) => {
                            changed = true;
                            new_e
                        }
                        None => e.clone(),
                    })
                    .collect();
                changed.then_some(Type::Tuple(new_elems))
            }
            _ => None,
        }
    }

    /// Replace all occurrences of `Type::Reference(tv_nr, _)` with `concrete`
    /// in every variable's type definition.  Used when instantiating a generic template.
    /// @FR-G-Mono — once a template's variables are substituted, a dependency that names
    /// nothing is dropped.  The template recorded it because a variable was still the type
    /// variable's placeholder, a record — `acc = f(acc, x)` made `acc` depend on `x`.  At an
    /// instance binding `x` to a scalar, nothing can be borrowed from it; bound to a `text`,
    /// only a text can view it.  Kept, the dependency made an owning local read as a borrow:
    /// `acc` at `vector<integer>` (or `vector<text>`) was given no store of its own, and the
    /// copy of `init` into it reached a NULL vector, where the twin (`acc` depending on
    /// itself) folds.
    pub fn drop_scalar_deps(&mut self) {
        // What each variable can lend: nothing (a scalar), a text's characters (a text), or a
        // store (anything else).
        let lends: Vec<u8> = self
            .variables
            .iter()
            .map(|v| {
                if crate::data::is_scalar(&v.type_def) {
                    0
                } else if matches!(v.type_def.base(), Type::Text(_)) {
                    1
                } else {
                    2
                }
            })
            .collect();
        for v in &mut self.variables {
            let is_text = matches!(v.type_def.base(), Type::Text(_));
            let meaningful = |d: &u16| match lends.get(*d as usize) {
                Some(0) => false,
                Some(1) => is_text,
                _ => true,
            };
            let deps = v.type_def.depend();
            if !deps.iter().all(meaningful) {
                let kept: Vec<u16> = deps.into_iter().filter(meaningful).collect();
                v.type_def = v.type_def.with_deps(&crate::data::Deps::frame(kept));
            }
        }
    }

    pub fn substitute_type(&mut self, tv_nr: u32, concrete: &Type) {
        let trace_target = crate::log_config::type_timeline_target();
        for (i, v) in self.variables.iter_mut().enumerate() {
            let new_tp = Self::subst_type(v.type_def.clone(), tv_nr, concrete);
            if let Some(target) = &trace_target
                && v.name == *target
                && new_tp != v.type_def
            {
                eprintln!(
                    "[type_timeline] {name} (v_nr={v_nr}) {old:?} -> {new:?}  origin=substitute_type(tv_nr={tv_nr})",
                    name = v.name,
                    v_nr = i,
                    old = v.type_def,
                    new = new_tp,
                );
            }
            v.type_def = new_tp;
        }
        if let Some(wr) = self.walk_replace.as_mut() {
            wr.substitute_types(tv_nr, concrete);
        }
    }

    /// `[T ↦ C]` over one type — @FR-G-Mono's *"applied throughout"*, for the variable
    /// table.  Its twin for the signature is `Parser::substitute_type`.
    pub(crate) fn subst_type(tp: Type, tv_nr: u32, concrete: &Type) -> Type {
        if let Some((payload, stored)) = concrete.stored_element(tv_nr) {
            return tp.store_elements(payload, &stored);
        }
        match tp {
            Type::Reference(d, deps) if d == tv_nr => {
                // preserve the original deps when substituting T → concrete.
                // The deps carry vector-element borrowing info needed by get_free_vars
                // to suppress FreeRef on loop element variables.
                let mut result = concrete.clone();
                if !deps.is_empty() {
                    for dep in deps {
                        result = result.depending(dep);
                    }
                }
                result
            }
            // `τ?` over a substituted `τ` stays `τ?` (@FR-N-Shape: the arm the catch-all
            // below would take, named so the shape test sees the wrapper) — through the
            // idempotent former, because `T? [T ↦ integer?]` is `integer?`, never `integer??`
            // (@FR-N-Idem).
            Type::Optional(inner) => Type::optional(Self::subst_type(*inner, tv_nr, concrete)),
            // An open instance of a generic ENUM (@PLN165 D8), as `Type::substitute` reads it.
            Type::Enum(d, mixed, deps) if d == tv_nr => match concrete.base() {
                Type::Reference(b, _) | Type::Enum(b, _, _) => Type::Enum(*b, mixed, deps),
                _ => concrete.clone(),
            },
            // The shape is the keystone's to decide; only the LEAF above differs from
            // the `Parser::substitute_type` twin this mirrors (that one drops the deps,
            // this one carries them).  Written as four hand-spelled formers the two
            // twins drifted apart from a third copy that had all seven, so a `T` under
            // a `fn(T) -> T` was rewritten in the type table and left parametric in the
            // signature — the same variable with two types.
            other => other.map_children(&mut |c| Self::subst_type(c.clone(), tv_nr, concrete)),
        }
    }

    pub fn is_independent(&self, var_nr: u16) -> bool {
        // No such variable — e.g. the `u16::MAX` sentinel a file-scope construction
        // carries when there is no destination slot.  Such a var is not an in-place
        // target; report `false` so the caller allocates fresh (mirrors `tp`, which
        // returns `Type::Null` for the same out-of-range index).  Guarding here keeps
        // `P p = P{}` at module scope from indexing an empty var table and panicking.
        if var_nr as usize >= self.variables.len() {
            return false;
        }
        let d = self.variables[var_nr as usize].type_def.depend();
        // A lone SELF dep is the owned-keyed-local marker (a keyed local's `s = []` re-init),
        // and an owner marker for every kind but a RECORD.  On a record local it is the
        // self-projection rebind (`x = x.next`): the binding VIEWS the store it displaces, and
        // reading that as ownership admitted the in-place literal build for
        // `x: Node? = Node { … }` with no site left to release the displaced store — one
        // leaked record per walk, both backends (loft#2017).  Not owning, such a local takes
        // the work-reference road a foreign dep (`x = p.inner`) already takes, which frees at
        // scope exit (@FR-O-Owner: a view is never owned; @FR-N-Road: the dense twin's road).
        d.is_empty()
            || (d.len() == 1
                && d[0] == var_nr
                && !matches!(
                    self.variables[var_nr as usize].type_def.base(),
                    Type::Reference(_, _) | Type::Enum(_, true, _)
                ))
    }

    /// Remove a lifetime dependency for this variable.
    /// Remove a lifetime dependency for this variable.
    ///
    /// Traced under `LOFT_LOG=type_timeline:<var>` like its `depend` sibling, and naming the
    /// caller. Without that, the timeline recorded deps being ADDED and never REMOVED — so a
    /// borrow that gets promoted to an owner looked like a variable that was born owned, and
    /// the promotion site could only be found by reading every `make_independent` call by
    /// hand. That is exactly how one container-destroying free had to be tracked down: it came
    /// from a dep strip the instrument could not show.
    #[track_caller]
    pub fn make_independent(&mut self, var_nr: u16, remove: u16) {
        if crate::log_config::type_timeline_target().is_some() {
            let mut after = self.variables[var_nr as usize].type_def.clone();
            if let Some(to) = after.deps_mut()
                && let Some(pos) = to.iter().position(|x| x == &remove)
            {
                to.remove(pos);
            }
            self.trace_type_change(var_nr, &after, "make_independent");
        }
        // `Type::deps_mut` is the one home for the list, and it peels the dep-transparent
        // wrappers the READ side (`Type::depend`) already peels. Spelled inline here, this
        // arm list had drifted behind that one by an `Optional`: a `S?` local's dep could
        // be read and set but never removed, so no nullable heap local could be made an
        // owner and the store it held at scope exit was freed by nobody (loft#1106).
        if let Some(to) = self.variables[var_nr as usize].type_def.deps_mut()
            && let Some(pos) = to.iter().position(|x| x == &remove)
        {
            to.remove(pos);
        }
    }

    /// Is `incoming` the placeholder `declared` with its stubs RESOLVED — the same shape at
    /// every constructor, where a stub in `declared` accepts whatever `incoming` has there?
    ///
    /// The question the declared-placeholder arm of [`Self::change_var_type`] asks: a
    /// declaration still carrying a forward stub must be kept against an ASSIGNMENT that would
    /// overwrite it with an unrelated type (`x: Maybe? = 5` must not become `integer`), and
    /// must be REPLACED by pass 2's re-declaration of the same type with the name resolved
    /// (`c: (integer, Q)` over `(integer, Unknown)`).  Shape, not identity: `Optional(Unknown)`
    /// against `Integer` is not a refinement; `Tuple[Int, Unknown]` against
    /// `Tuple[Int, Reference]` is.  Walks the same variant families
    /// [`crate::data::Type::for_each_child`] names; a leaf compares by `is_equal`.
    fn refines(declared: &Type, incoming: &Type) -> bool {
        use crate::data::Type as T;
        if declared.is_unknown() {
            return true;
        }
        match (declared, incoming) {
            (T::Optional(a), T::Optional(b))
            | (T::RefVar(a), T::RefVar(b))
            | (T::Rewritten(a), T::Rewritten(b))
            | (T::Vector(a, _), T::Vector(b, _)) => Self::refines(a, b),
            (T::Tuple(xs), T::Tuple(ys)) => {
                xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| Self::refines(x, y))
            }
            (T::Function(xa, xr, ..), T::Function(ya, yr, ..)) => {
                xa.len() == ya.len()
                    && xa.iter().zip(ya).all(|(x, y)| Self::refines(x, y))
                    && Self::refines(xr, yr)
            }
            // `@FR-I-Keep` — a binding is a place a generator is made to keep its attributes,
            // so a declared type's attributes do not refine the incoming one's.
            (T::Iterator(a1, a2, _), T::Iterator(b1, b2, _)) => {
                Self::refines(a1, b1) && Self::refines(a2, b2)
            }
            _ => declared.is_equal(incoming),
        }
    }

    /// [`Self::make_independent`] one level down: strip `remove` from the deps of each
    /// ELEMENT of a tuple-typed variable, and say whether anything moved.
    ///
    /// A tuple carries no deps of its own — each element carries its own backing — so
    /// `make_independent` cannot reach them: `deps_mut` on a `Type::Tuple` is `None`, and
    /// asking it would quietly do nothing.  The caller is loft#1365's monomorph pass, which
    /// removes a tuple-member copy the instantiation does not need and has to take the
    /// element's dep on that copy's backing with it; a dep left naming a backing nothing
    /// fills makes the element look owned by an empty variable, and the store the member
    /// really holds is then freed by nobody.
    pub fn make_tuple_members_independent(&mut self, var_nr: u16, remove: &[u16]) -> bool {
        self.retarget_tuple_member_deps(var_nr, remove, None)
    }

    /// [`Self::make_tuple_members_independent`] with a destination: every dep on a member of
    /// `remove` is replaced by a dep on `to` when given, or dropped when not.  The replacement
    /// is what a collapsed copy needs — a member unwrapped to a plain LOCAL is a VIEW of that
    /// local (`(B-View)`), and a tuple whose element depends on nothing is read as OWNING it,
    /// which freed the aliased argument's store at the callee's exit (the keyed tuple-via-local
    /// cell of the @FR-F-Ret guard, both backends, 2026-09-05).
    pub fn retarget_tuple_member_deps(
        &mut self,
        var_nr: u16,
        remove: &[u16],
        to: Option<u16>,
    ) -> bool {
        fn retarget(tp: &mut crate::data::Type, remove: &[u16], to: Option<u16>) -> bool {
            match tp {
                crate::data::Type::Optional(inner) => return retarget(inner, remove, to),
                crate::data::Type::Tuple(elems) => {
                    let mut any = false;
                    for e in elems.iter_mut() {
                        any |= retarget(e, remove, to);
                    }
                    return any;
                }
                _ => {}
            }
            let Some(deps) = tp.deps_mut() else {
                return false;
            };
            let held = deps.len();
            deps.retain(|x| !remove.contains(x));
            if deps.len() == held {
                return false;
            }
            if let Some(t) = to
                && !deps.contains(&t)
            {
                deps.push(t);
            }
            true
        }
        let mut tp = self.variables[var_nr as usize].type_def.clone();
        if !matches!(tp.base(), crate::data::Type::Tuple(_)) {
            return false;
        }
        let moved = retarget(&mut tp, remove, to);
        if moved {
            self.trace_type_change(var_nr, &tp, "retarget_tuple_member_deps");
            self.variables[var_nr as usize].type_def = tp;
        }
        moved
    }

    /// Give `var_nr` EVERY dep the incoming type carries.
    ///
    /// ⚠ Not a loop over [`Self::depend`], and that distinction is the whole point:
    /// `depend` REPLACES the list (`Type::depending` → `with_deps(Deps::frame1(on))`), so
    /// iterating it keeps only the LAST dep.  A value borrowing two sources — the arms of
    /// `pick = if c { a } else { b }` — then records one of them and loses the other, and
    /// the lost source is not known to be borrowed by anything.
    ///
    /// An EMPTY incoming list is a no-op rather than a clear, which is what the loop it
    /// replaces did: "the types agree, adopt the deps" never meant "and drop what you had".
    fn depend_all(&mut self, var_nr: u16, type_def: &Type) {
        // `type_def` is the only place the tuple's members still spell their OWN deps: what
        // goes on the variable is the UNION, written into every member (`Type::with_deps` —
        // a tuple has no dep list of its own), and the leaf/work-ref pairing does not survive
        // that.  Record it here, where both halves are in hand (`Self::tuple_backings`).
        if var_nr != u16::MAX
            && let Some(b) = crate::data::tuple_own_backings(type_def)
        {
            self.join_tuple_backings(var_nr, &b);
        }
        let on = type_def.depend();
        // `@FR-O-Complete` — a value that borrows only `var_nr` itself (`w = if c { f() } else
        // { w }`) names no other store: on that path the variable holds the one it had.  Written
        // over the backing it names, the self-dep read as "has no store", and the next append
        // minted an empty one in its place.  @FR-O-Proxy asks alloc: a list that names a
        // backing is what keeps the append from making one.
        if on.as_slice() == [var_nr]
            && crate::keys::opaque_call_tail_lift()
            && var_nr != u16::MAX
            && !self.tp(var_nr).depend().is_empty()
        {
            return;
        }
        self.depend_on_all(var_nr, &on);
    }

    /// Give `var_nr` every dep in `on`, for a caller that already holds the list.
    ///
    /// The slice-taking half of [`Self::depend_all`] — same contract, same reason to exist.
    /// Reach for it wherever a loop would otherwise call [`Self::depend`] once per element:
    /// the SAVE side of a save/restore pair loops correctly over the whole list, and a
    /// restore that collapses to the last element is the asymmetry to look for.
    pub(crate) fn depend_on_all(&mut self, var_nr: u16, on: &[u16]) {
        if var_nr == u16::MAX {
            return;
        }
        // `u16::MAX` is a real entry in a dep list — the #328 share-marker — and [`Self::depend`]
        // has always skipped it, so the loops this replaces dropped it too.  Keep dropping it:
        // two downstream decisions read the marker's PRESENCE (`deps.contains(&u16::MAX)` for a
        // struct field's layout, `deps == [u16::MAX]` as its own predicate), so preserving it
        // here would change answers well outside the collapse this fixes.
        let incoming: Vec<u16> = on.iter().copied().filter(|d| *d != u16::MAX).collect();
        match incoming.len() {
            0 => (),
            1 => self.depend(var_nr, incoming[0]),
            _ => {
                if incoming.iter().any(|&d| self.is_argument_nr(d)) {
                    self.viewed_argument.insert(var_nr);
                }
                let cur = &self.variables[var_nr as usize].type_def;
                let new_tp = cur.with_deps(&crate::data::Deps::frame(incoming));
                self.trace_type_change(var_nr, &new_tp, "depend_on_all");
                self.variables[var_nr as usize].type_def = new_tp;
            }
        }
    }

    /// Join `b` into what [`Self::tuple_backings`] already holds for `var_nr`, keeping only
    /// the leaves every assignment agrees about.
    ///
    /// The table is keyed by the VARIABLE, and `scopes::drop_bearing_source` reads it with
    /// nothing but that key — it runs after parsing and does not know which assignment the
    /// copy in front of it belongs to.  So a variable assigned two different tuples has no
    /// single answer, and taking the latest one is not a smaller error than taking none: a
    /// copy of the FIRST tuple then hands off the SECOND tuple's backing, which suppresses a
    /// drop that has to happen and releases nothing in its place.  Measured — `t = (s, w);
    /// u = t; t = (s2, w2);` lost `s2`'s release entirely, where declining costs only the
    /// hand-off the whole table exists to recover.
    ///
    /// `u16::MAX` is that decline, marked per LEAF rather than for the whole variable, so a
    /// tuple whose other members are minted the same way both times keeps its answers.
    fn join_tuple_backings(&mut self, var_nr: u16, b: &[u16]) {
        if self.tuple_backings_seen.insert(var_nr) {
            // The first record of this pass replaces the previous pass's spelling.
            self.tuple_backings.insert(var_nr, b.to_vec());
            return;
        }
        let Some(cur) = self.tuple_backings.get_mut(&var_nr) else {
            self.tuple_backings.insert(var_nr, b.to_vec());
            return;
        };
        if cur.len() != b.len() {
            // A different SHAPE is a different tuple; no leaf of it is addressed by the
            // ordinals recorded here.
            for e in cur.iter_mut() {
                *e = u16::MAX;
            }
            return;
        }
        for (e, n) in cur.iter_mut().zip(b) {
            if *e != *n {
                *e = u16::MAX;
            }
        }
    }

    #[track_caller]
    pub fn depend(&mut self, var_nr: u16, on: u16) {
        if on != u16::MAX {
            if self.is_argument_nr(on) {
                self.viewed_argument.insert(var_nr);
            }
            let new_tp = self.variables[var_nr as usize].type_def.depending(on);
            self.trace_type_change(var_nr, &new_tp, "depend");
            self.variables[var_nr as usize].type_def = new_tp;
        }
    }

    /// Is `d` a variable of this function that is an argument?  (`false` past the table.)
    fn is_argument_nr(&self, d: u16) -> bool {
        (d as usize) < self.variables.len() && self.variables[d as usize].argument
    }

    /// Did some bind of `v` give it a dep on an argument this pass — see
    /// [`Self::viewed_argument`].
    #[must_use]
    pub fn has_viewed_argument(&self, v: u16) -> bool {
        self.viewed_argument.contains(&v)
    }

    /// Undo [`Self::has_viewed_argument`]'s record for `v`, for a caller whose bind gave the
    /// dep only for the length of the statement (a vector `+=`, which restores its own backing).
    pub fn forget_viewed_argument(&mut self, v: u16) {
        self.viewed_argument.remove(&v);
    }

    pub fn uses(&self, var_nr: u16) -> u16 {
        self.variables[var_nr as usize].uses
    }

    /// Number of variables in this function's table (for the dead-store walk).
    #[must_use]
    pub fn var_count(&self) -> usize {
        self.variables.len()
    }

    pub fn is_defined(&self, var_nr: u16) -> bool {
        self.variables[var_nr as usize].defined
    }

    pub fn stack(&self, var_nr: u16) -> u16 {
        self.variables[var_nr as usize].stack_pos
    }

    /// Return the lowest byte offset at which a new variable slot can safely be placed —
    /// i.e. the maximum end-byte of all variables that already have an assigned slot.
    ///
    /// Currently unused in production code.  The linear-scan slot assignment
    /// (`assign_slots`) could use it to find the next free position when no expired slot
    /// is available for reuse.
    ///
    /// Note: a naive guard that advances `stack.position` to this value inside
    /// `generate_set` was attempted and reverted — it broke the bridging invariant
    /// (compile-time `stack.position` diverged from the runtime stack pointer).  This
    /// function is correct; the problem was the call site, not the computation.
    pub fn set_stack(&mut self, var_nr: u16, pos: u16) {
        self.variables[var_nr as usize].stack_pos = pos;
    }

    /// The mentions of `var_nr` that READ it: `uses` minus the times it was named as the
    /// target of an `=` on a route that left that mention counted (loft#1816).  What the
    /// dead-store and never-read lints ask; code generation keeps reading `uses`.
    #[must_use]
    pub fn reads(&self, var_nr: u16) -> u16 {
        self.variables[var_nr as usize].reads()
    }

    pub fn add_target_mention(&mut self, var_nr: u16) {
        let v = &mut self.variables[var_nr as usize];
        v.target_mentions = v.target_mentions.saturating_add(1);
    }

    /// `var_nr`'s use count and taken-back target mentions — saved and put back with
    /// [`Self::restore_mentions`] around an assignment the parser builds itself, whose target
    /// was never parsed as an expression: the assignment path takes a target's mention back
    /// (one way or the other), and with none counted that took back a REAL read.
    pub fn save_mentions(&self, var_nr: u16) -> (u16, u16) {
        let v = &self.variables[var_nr as usize];
        (v.uses, v.target_mentions)
    }

    pub fn restore_mentions(&mut self, var_nr: u16, (uses, mentions): (u16, u16)) {
        let v = &mut self.variables[var_nr as usize];
        v.uses = uses;
        v.target_mentions = mentions;
    }

    pub fn in_use(&mut self, var_nr: u16, plus: bool) {
        if plus {
            self.variables[var_nr as usize].uses += 1;
        } else {
            self.variables[var_nr as usize].uses -= 1;
        }
    }

    pub fn defined(&mut self, var_nr: u16) {
        self.variables[var_nr as usize].defined = true;
    }

    /// Check for dead assignment (overwritten before read) and update write tracking.
    /// Call this on every `=` assignment to a user variable during the second pass.
    pub fn track_write(&mut self, var_nr: u16, lexer: &mut Lexer) {
        let var = &self.variables[var_nr as usize];
        // A `text` parameter's promoted shadow is the parameter (`lint_name`), not a temporary.
        // C23-R12 — a `_` name is unused on purpose, the program's or the compiler's.
        if (var.name.starts_with('_') && var.promoted_from == u16::MAX)
            || without_binding_number(&var.name).contains('#')
            || var.const_binding
            || var.value_const
        {
            return;
        }
        // #625 — the warning below seeks the lexer BACK to the previous write so it
        // reports there, but `to()` moves only the reporting line/pos and never
        // rewinds the read cursor: the tokenizer keeps incrementing that line for
        // every physical line it goes on to pull.  Left unrestored, the seek shifts
        // EVERY later diagnostic in the file back by its own distance — and, because
        // `write_source` below is then captured from the seeked position, each further
        // reassignment stacks another shift (`c = 1; c = 2; c = f();` misreported by
        // two lines).  Hold the true cursor and put it back; the seek is for REPORTING
        // only.  `definitions.rs` does the same around the end-of-function warning
        // passes — this one runs DURING the body parse, which is why it reaches user
        // code that has not been parsed yet.
        let here = lexer.at();
        // A CLOSURE CAPTURE is a read, and it is deliberately not counted in `uses`
        // (the capture site in `parser/vectors.rs` says so, to keep this check from
        // seeing a capture as an ordinary use).  So a captured variable's earlier
        // write can never be shown dead here: `s = 10; f = fn() { s }; s = 20;`
        // hands `f` the 10, and reporting that write as dead advertises a deletion
        // that changes the answer.  Silence on a captured variable is the safe
        // direction for a lint that must never make a program wrong.
        if var.write_source != (0, 0)
            && var.reads() == var.uses_at_write
            && !var.captured
            && !var.observed
        {
            // Variable was written before but not read since — dead assignment
            let name = without_binding_number(self.lint_name(var_nr)).to_string();
            let prev_source = var.write_source;
            lexer.to(prev_source);
            diagnostic!(
                lexer,
                Level::Warning,
                code = "dead-assignment",
                "Dead assignment — '{}' is overwritten before being read",
                name,
            );
            lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: "delete the assignment, or read it before the next one".to_string(),
                condition: Some("nothing between the two writes needs the first value".to_string()),
                edit: None,
                concept: "dead-code lint",
                concept_ref: "@F100",
            });

            lexer.to(here);
        }
        let var = &mut self.variables[var_nr as usize];
        var.uses_at_write = var.reads();
        var.write_source = here;
    }

    /// The type the author DECLARED for `v`: a promoted `text` shadow's is its parameter's.
    /// loft#1837 — when the function returns that text the shadow IS the return buffer, a
    /// hidden `&text` argument, and the `&` there is the buffer's, never the author's.
    pub fn declared_type(&self, v: u16) -> &Type {
        let var = &self.variables[v as usize];
        if var.promoted_from == u16::MAX {
            &var.type_def
        } else {
            &self.variables[var.promoted_from as usize].type_def
        }
    }

    /// The name the dead-store lints speak of `v` by: a `text` parameter's promoted shadow
    /// (`__tp_<name>`, the local its first write makes) IS that parameter to the author.
    fn lint_name(&self, v: u16) -> &str {
        let var = &self.variables[v as usize];
        if var.promoted_from == u16::MAX {
            &var.name
        } else {
            &self.variables[var.promoted_from as usize].name
        }
    }

    /// Save write-tracking state for all variables, then clear pending writes.
    /// Call before entering a branch — the branch should not see pre-branch writes
    /// as "unread" because the branch might not execute.
    pub fn save_and_clear_write_state(&self) -> Vec<(u16, (u32, u32))> {
        self.variables
            .iter()
            .map(|v| (v.uses_at_write, v.write_source))
            .collect()
    }

    /// Restore write-tracking state for all variables (call after leaving a branch).
    pub fn restore_write_state(&mut self, state: &[(u16, (u32, u32))]) {
        for (i, (uses_at_write, write_source)) in state.iter().enumerate() {
            if i < self.variables.len() {
                self.variables[i].uses_at_write = *uses_at_write;
                self.variables[i].write_source = *write_source;
            }
        }
    }

    /// Clear all pending write tracking (no variable has an "unread write").
    pub fn clear_write_state(&mut self) {
        for v in &mut self.variables {
            v.write_source = (0, 0);
        }
    }

    pub fn exists(&self, var_nr: u16) -> bool {
        var_nr < self.variables.len() as u16
    }

    /// The two tables, the one `n` names first (C23-R7).
    fn tables(&self, n: VarName) -> (&HashMap<String, u16>, &HashMap<String, u16>) {
        if n.is_made() {
            (&self.made_names, &self.names)
        } else {
            (&self.names, &self.made_names)
        }
    }

    /// `@FR-B-Name` — the variable `n` is bound to, in its own kind's table only (C23-R7): a
    /// program's identifier never finds the compiler's variable of that spelling, nor the
    /// reverse.  A `Spelled` name, whose kind no site carries yet, still looks in both.  Under
    /// `LOFT_NAME_KIND` a miss the other table would have answered is reported: a site that
    /// names the wrong kind.
    #[track_caller]
    fn find(&self, n: VarName) -> Option<u16> {
        let (own, other) = self.tables(n);
        if let Some(&v) = own.get(n.text) {
            return Some(v);
        }
        let v = *other.get(n.text)?;
        if n.kind == NameKind::Spelled {
            return Some(v);
        }
        name_kind_crossed(n, "missed");
        None
    }

    /// Bind `n` to `v` in its own kind's table, answering what the name was bound to there.
    /// The same text in the other table is another variable and stays (C23-R7).
    fn bind(&mut self, n: VarName, v: u16) -> Option<u16> {
        let own = if n.is_made() {
            &mut self.made_names
        } else {
            &mut self.names
        };
        own.insert(n.text.to_string(), v)
    }

    /// The variable a text names in `n`'s table, else in the other: for a reader that asks
    /// which variable a spelling names whatever its kind (capture analysis).
    fn find_quiet(&self, n: VarName) -> Option<u16> {
        let (own, other) = self.tables(n);
        own.get(n.text).or_else(|| other.get(n.text)).copied()
    }

    /// Unbind `n` in its own kind's table; a `Spelled` name missing there is unbound in the
    /// other, as [`Self::find`] would have found it there.
    #[track_caller]
    fn unbind(&mut self, n: VarName) {
        let made = n.is_made();
        let own = if made {
            &mut self.made_names
        } else {
            &mut self.names
        };
        if own.remove(n.text).is_some() {
            return;
        }
        let other = if made {
            &mut self.names
        } else {
            &mut self.made_names
        };
        if n.kind == NameKind::Spelled {
            other.remove(n.text);
        } else if other.contains_key(n.text) {
            name_kind_crossed(n, "missed unbinding");
        }
    }

    #[track_caller]
    pub fn name_exists(&self, name: VarName) -> bool {
        self.find(name).is_some()
    }

    pub fn arguments(&self) -> Vec<u16> {
        let mut arg = Vec::new();
        for (v_nr, v) in self.variables.iter().enumerate() {
            if v.argument {
                arg.push(v_nr as u16);
            }
        }
        arg
    }

    #[track_caller]
    pub fn var(&self, name: VarName) -> u16 {
        self.find(name).unwrap_or(u16::MAX)
    }

    /// `@FR-B-Scope` — the program's local whose own name is `own` (`q`, `q#300091`), whichever
    /// variable the spelling reaches now; a parameter whose name passed to a local is that local.
    pub fn var_by_own_name(&self, own: &str) -> u16 {
        let named = self.var(VarName::written(own));
        if named != u16::MAX && self.name(named) == own {
            return named;
        }
        (0..self.next_var())
            .find(|&v| !self.is_argument(v) && self.name(v) == own)
            .unwrap_or(named)
    }

    /// `@FR-L-CapScalar` / `@FR-L-CapHeap` — every variable a lambda may capture, under the
    /// SPELLING that reaches it.  Only the program's (`@FR-B-Name`): a lambda's body names what
    /// the program wrote, so the compiler's buffers are no capture, and a program's
    /// `__work_1` beside the compiler's text buffer of that label is the one offered.
    ///
    /// A name bound more than once — a second `for e` loop (`e#1`), a bind after its block
    /// ended (loft#1700), a pattern's name — is several variables, and the spelling names
    /// one of them at a time.  Offered under their own names, the first variable won the
    /// spelling: a capture of `e` took the ENDED binding's type while the value came from
    /// the live one, and the closure record read an integer slot as text (a panic on the
    /// interpreter, a type error natively).  So a `#`-suffixed variable is offered as its
    /// spelling when the spelling names it, and a plain one only when no other binding
    /// has taken its spelling.  In variable order, so the answer is the same on every run.
    pub fn program_names_and_types(&self) -> Vec<(String, Type)> {
        let mut out: Vec<(String, Type)> = self
            .variables
            .iter()
            .enumerate()
            .filter(|(_, v)| !Self::made_var(v))
            .filter_map(|(i, v)| {
                let spelling = v.name.split('#').next().unwrap_or(&v.name);
                // The binding of the spelling, in the variable's own table first: a variable
                // given a name of the other kind (`set_name`) is still the one it names.
                let current = self
                    .find_quiet(VarName::new(spelling, v.kind))
                    .map(|n| n as usize);
                let offered = if spelling.len() == v.name.len() {
                    current.is_none_or(|n| n == i)
                } else {
                    current == Some(i)
                };
                offered.then(|| (spelling.to_string(), v.type_def.clone()))
            })
            .collect();
        let mut aliases: Vec<(u16, String)> = self
            .names
            .iter()
            .filter_map(|(alias, &idx)| {
                let v = self.variables.get(idx as usize)?;
                let spelling = v.name.split('#').next().unwrap_or(&v.name);
                (alias != spelling).then(|| (idx, alias.clone()))
            })
            .collect();
        aliases.sort_unstable();
        for (idx, alias) in aliases {
            if !out.iter().any(|(n, _)| n == &alias) {
                out.push((alias, self.variables[idx as usize].type_def.clone()));
            }
        }
        out
    }

    pub fn next_var(&self) -> u16 {
        self.variables.len() as u16
    }

    /// Set a name→variable mapping, returning the previous mapping (if any).
    /// Used by match arm bindings (S15) to alias a user-visible field name
    /// to a per-arm unique variable.
    #[track_caller]
    pub fn set_name(&mut self, name: VarName, var_nr: u16) -> Option<u16> {
        self.bind(name, var_nr)
    }

    /// Remove a name→variable mapping.
    #[track_caller]
    pub fn remove_name(&mut self, name: VarName) {
        self.unbind(name);
    }

    /// The name the `for` loop now being parsed binds its variable under (loft#915).
    ///
    /// A loop variable is scoped to its loop's body — `i` after the loop is
    /// `local-out-of-scope` (LOFT.md, the `for` loop) — and each LOOP gets its own binding,
    /// so a second loop may spell one name at a different element type instead of
    /// re-typing the first loop's slot.  That is also what keeps loft#690 fixed by
    /// construction rather than by diagnostic: the second loop can no longer inherit the
    /// first's type, dep or storage, which is what made it read B's records through A's
    /// layout.
    ///
    /// The FIRST loop to use a name binds the name itself, so a program with no repeat
    /// spells every loop variable exactly as it did before — dumps, the debugger frame and
    /// every diagnostic are untouched.  A second loop over the same name binds `i#1`, a
    /// third `i#2`.  The suffix is on the NAME and not only on a lookup key because the
    /// native backend names a local `var_<name>`, and two locals spelling one name declare
    /// it twice — the same constraint loft#928 hit for a generator's fields.  `#` cannot
    /// occur in a loft identifier, so a suffixed name cannot collide with a variable the
    /// program declared itself.
    ///
    /// `_` and `$` are exempt: both already take a fresh slot per loop through `unique`,
    /// and both must keep working across different element types in one function.
    /// The name a destructuring `for` gives the loop's own variable, from where its pattern
    /// stands: the compiler's (C23-R7), so its loop variable is bound as [`NameKind::Made`].
    pub fn destructure_label(&mut self, line: u32, pos: u32) -> String {
        let label = format!("__destructure_t_{line}_{pos}");
        self.made_loop_labels.insert(label.clone());
        label
    }

    /// `name` (a loop binding, `#`-suffixed or not) as the kind its loop gave it: the
    /// compiler's when [`Self::destructure_label`] minted it, the program's otherwise.
    #[must_use]
    pub fn loop_name<'n>(&self, name: &'n str) -> VarName<'n> {
        let base = name.split('#').next().unwrap_or(name);
        if self.made_loop_labels.contains(base) {
            VarName::made(name)
        } else {
            VarName::written(name)
        }
    }

    pub fn loop_binding(&mut self, id: &str) -> String {
        if id == "_" || id == "$" {
            return id.to_string();
        }
        let ctr = self.loop_binds.entry(id.to_string()).or_insert(0);
        let nr = *ctr;
        *ctr += 1;
        if nr == 0 {
            id.to_string()
        } else {
            format!("{id}#{nr}")
        }
    }

    /// Add a `for` loop's variable under `name`, keyed for cross-pass identity by the
    /// LOOP rather than by the name (loft#915).
    ///
    /// `add_variable` reuses by name, and that is what normally gives one variable one slot
    /// across both parser passes.  A loop variable cannot use its own name as that key: the
    /// name is re-pointed at every loop that binds it, so `names["i"]` ends pass 1 holding
    /// the LAST loop's slot, and pass 2's FIRST loop would then be handed it — a text
    /// binding reusing an integer one, which is the shape the whole split exists to stop.
    ///
    /// The key is `<name>#bind`.  `name` is already unique per loop (`loop_binding` gives
    /// the second `for i` the name `i#1`), nothing re-points a `#`-suffixed name, and `#`
    /// cannot occur in a loft identifier — so the key denotes exactly this loop on both
    /// passes.
    #[track_caller]
    pub fn loop_variable(&mut self, name: VarName, type_def: &Type, lexer: &mut Lexer) -> u16 {
        // Binding the name is part of creating the loop's variable, on BOTH the create and
        // the reuse path.  Pass 2 opens with the name pointing wherever pass 1 left it —
        // at the LAST loop that bound it — so a reuse that only answered the slot number
        // would leave this loop's body reading the last loop's variable.
        let key = format!("{}#bind", name.text);
        if let Some(nr) = self.find(name.with_text(&key)) {
            // loft#950 — adopt pass 2's type when it carries DEPS the stored one lacks, not
            // only when pass 1 left the slot unknown.
            //
            // A binding over a collection that is itself a view must depend on it, or scope
            // exit frees a store the binding does not own.  `for_type` derives that dep from
            // the collection's own — but the collection may only acquire it on PASS 2 (see
            // `collections.rs`: "on the second pass in_type may carry __vdb_N dependencies
            // that were not present on the first pass"), and a known-but-depless pass-1 type
            // is not `is_unknown`, so the better answer was discarded.
            //
            // In moros' client that left `wc` in `for wc in st.tcams` marked OWNS with its
            // DbRef carrying `st`'s store_nr: the loop's exit freed the CLIENT store, whose
            // slot the next allocation reused, and every later `st.field` read float data.
            // A smaller program was green only because pass 1 happened to know the dep
            // already — the rule held by luck, which is why this reproduced in one program
            // and not in a copy of the same function.
            let stored_bare = self.variables[nr as usize]
                .type_def
                .deps_ref()
                .is_none_or(|d| d.is_empty());
            // `@FR-L-Null-Tag` — a loop over `v.map(f)` walks the list pass 1 predicts and the
            // cursor pass 2 has: the element of the one is tagged, an item of the other is `S?`.
            let untagged = matches!(self.variables[nr as usize].type_def, Type::Enum(_, true, _))
                && matches!(type_def, Type::Optional(inner)
                    if matches!(inner.as_ref(), Type::Reference(..)));
            if self.variables[nr as usize].type_def.is_unknown()
                || untagged
                || (stored_bare && type_def.deps_ref().is_some_and(|d| !d.is_empty()))
            {
                self.trace_type_change(nr, type_def, "loop_variable(reuse)");
                self.variables[nr as usize].type_def = type_def.clone();
            }
            self.bind(name, nr);
            return nr;
        }
        let v = self.new_var(name, type_def, lexer);
        self.bind(name, v);
        self.bind(name.with_text(&key), v);
        v
    }

    /// The per-PASS ordinal of the loop now being parsed (loft#1145), `None` outside any —
    /// the loop's identity that both passes agree on, where the loop NUMBER is not.
    #[must_use]
    pub fn current_loop_ord(&self) -> Option<u16> {
        self.loop_ord_of.get(&self.current_loop).copied()
    }

    /// The loop now being parsed, or `u16::MAX` outside any.
    #[must_use]
    pub fn current_loop(&self) -> u16 {
        self.current_loop
    }

    /// Was `var_nr` first created inside the innermost loop being parsed now — a local its
    /// body binds, bound afresh on every pass?  Asked by the loop's per-pass ORDINAL: a loop's
    /// number differs between the two parser passes (`loop_ord`), and the variable was
    /// created on the first.
    #[must_use]
    pub fn created_in_current_loop(&self, var_nr: u16) -> bool {
        self.current_loop != u16::MAX
            && match (
                self.loop_ord_of.get(&self.created_in_loop(var_nr)),
                self.loop_ord_of.get(&self.current_loop),
            ) {
                (Some(a), Some(b)) => a == b,
                _ => false,
            }
    }

    /// The loop a variable was first created inside, or `u16::MAX` at function scope.
    #[must_use]
    pub fn created_in_loop(&self, var_nr: u16) -> u16 {
        self.variables
            .get(var_nr as usize)
            .map_or(u16::MAX, |v| v.created_in_loop)
    }

    /// Does a bind of `type_def` to the inferred `var_nr` differ from its type ONLY in
    /// absence — one of the two is `τ?`, the other `τ`?  `change_var_type` accepts both
    /// directions (`@FR-N-Join` widens the variable; a non-null write into a `τ?` keeps it),
    /// so this is a question about a retype that would be ACCEPTED: its caller asks it of a
    /// binding whose block has ended (`@FR-B-Scope`), where the write starts a new binding
    /// and must not move the ended one's type.
    #[must_use]
    pub fn rebind_differs_in_absence(&self, var_nr: u16, type_def: &Type) -> bool {
        let Some(v) = self.variables.get(var_nr as usize) else {
            return false;
        };
        if self.is_argument(var_nr) {
            return false;
        }
        match (&v.type_def, type_def) {
            (Type::Optional(_), Type::Optional(_)) => false,
            (Type::Optional(inner), other) | (other, Type::Optional(inner)) => {
                !matches!(other.base(), Type::Null | Type::RefVar(_))
                    && !other.is_unknown()
                    && inner.is_equal(other)
            }
            _ => false,
        }
    }

    /// `@FR-B-Scope`, loft#2627 — does a bind after `var_nr`'s block ended VIEW a different
    /// value than the ended binding did?  Both are views (each names a base in its deps) and
    /// the two dep sets share no base: `bl = block[0]` under one `match` over `b`, and again
    /// under a later `match` over `code`.  The rule makes them two bindings, each with its
    /// own type, and a dep list is part of the type.  Bound onto one variable, that variable
    /// kept the LAST bind's deps, so the first `bl` read as a view of `code`, and a rebind of
    /// `b` released the store `bl` still viewed.
    pub fn rebind_views_another_base(&self, var_nr: u16, type_def: &Type) -> bool {
        let Some(v) = self.variables.get(var_nr as usize) else {
            return false;
        };
        if self.is_argument(var_nr) {
            return false;
        }
        let old = v.type_def.depend();
        let new = type_def.depend();
        !old.is_empty() && !new.is_empty() && !old.iter().any(|d| new.contains(d))
    }

    /// Would storing `type_def` into `var_nr` be REFUSED as a type change?
    ///
    /// Deliberately CONSERVATIVE: it answers `true` only where the two types stand in
    /// neither direction of `decl_accepts` and neither is a shape some other arm of
    /// [`Self::change_var_type`] accepts.  Everything it is unsure about it calls `false`,
    /// so every case it claims is one that is refused today — which is what lets its only
    /// caller (loft#1145's per-loop rebind) be strictly ADDITIVE: it can turn a refusal
    /// into an acceptance and can never change a program that compiles.
    ///
    /// It is not a second opinion about `change_var_type`'s verdict and must not become
    /// one.  Widening it past that guarantee means extracting the real verdict from
    /// `change_var_type` instead, which is a refactor of a 300-line mutating function and
    /// wants its own before/after IR proof.
    #[must_use]
    pub fn retype_would_be_refused(&self, var_nr: u16, type_def: &Type, data: &Data) -> bool {
        let Some(v) = self.variables.get(var_nr as usize) else {
            return false;
        };
        // A parameter's type belongs to the signature, and its binding does not end.  A local
        // written with a type keeps it for its own binding, which is the one that ended
        // (loft#3661).
        if self.is_argument(var_nr) {
            return false;
        }
        let cur = &v.type_def;
        // Unknown is a pass-1 placeholder that pass 2 REFINES, and `Null` is the inferred
        // start of a `(N-Join)` widen.  Both are accepted; neither is a type change.
        if cur.is_unknown()
            || type_def.is_unknown()
            || matches!(cur, Type::Null)
            || matches!(type_def, Type::Null)
        {
            return false;
        }
        // Shapes other arms accept: element-wise tuples, the iterator→vector materialise, a
        // list literal clearing a keyed collection, and the two spellings of one nullable
        // struct.  Each pairs a collection-shaped type with ANOTHER collection-shaped one, so
        // a vector against a scalar, a text or a record is refused by every arm (loft#1700).
        let shaped = |t: &Type| {
            matches!(t, Type::Tuple(_) | Type::Vector(_, _) | Type::Iterator(..))
                || crate::data::is_collection(t)
        };
        // (Two whose parts are all known are told apart below, loft#3661.)
        let open =
            |t: &Type| matches!(t, Type::Iterator(..)) || t.any_node(&mut |n| n.is_unknown());
        if (shaped(cur) && shaped(type_def) && (open(cur) || open(type_def)))
            || data.same_nullable_struct(cur, type_def).is_some()
        {
            return false;
        }
        !cur.is_equal(type_def)
            && !Self::decl_accepts(cur, type_def)
            && !Self::decl_accepts(type_def, cur)
    }

    /// Give the loop now being parsed its OWN binding for a body local named `name`
    /// (loft#1145) — the body-local twin of [`Self::loop_variable`].
    ///
    /// A body local stays FUNCTION-scoped, exactly as loft#915 left the loop variable:
    /// `for x in xs { e = x } print(e.v)` reads the loop's last value and programs rely on
    /// that.  What each loop gets is its own BINDING, so the second loop cannot inherit the
    /// first's type — which is the whole of loft#690's cure, by construction rather than by
    /// diagnostic.
    ///
    /// The cross-pass key is `(loop ordinal, name)`, NOT a counter over rebinds.
    /// `loop_variable` can key off `loop_binding`'s counter because it runs at EVERY loop
    /// header; a body-local rebind runs only where a retype is refused, so the counter's
    /// sequence differs between the passes and keyed that way pass 2 handed loop 1 loop 2's
    /// binding — measured, and it reported the refusal with its two types the wrong way
    /// round.  The ordinal is stable because `start_loop` runs once per loop in parse order
    /// and the counter is cleared per pass.
    ///
    /// The BINDING NAME carries the ordinal too (`e#b1`), because native codegen names a
    /// local `var_<name>` and two locals spelling one name declare it twice — the same
    /// constraint loft#915 met.  `#` cannot occur in a loft identifier, so it cannot collide
    /// with a name the program wrote.
    /// ⚠ The registry is populated ONLY here, so it is EMPTY for a program in which no loop
    /// ever needs a split — and `start_loop`'s re-point is then a no-op over an empty map.
    /// Registering every body local as it is minted was tried and is much too wide: it
    /// captured loop variables and generated temps (`i#index`, `_elm_2`, `_vector_1`) and
    /// re-pointed their names at every loop entry, which is `loop_variable`'s job and not
    /// this one's.
    #[track_caller]
    pub fn body_local_binding(
        &mut self,
        name: VarName,
        old_var: u16,
        type_def: &Type,
        lexer: &mut Lexer,
    ) -> u16 {
        let Some(&ord) = self.loop_ord_of.get(&self.current_loop) else {
            return self.add_variable(name, type_def, lexer);
        };
        // The binding being SPLIT FROM is registered under its own loop's ordinal at the
        // same moment, because that is the first time anything needs to remember it: pass 2
        // has to be able to hand loop 1 its own binding back, and until a split happens
        // there is nothing to distinguish.
        let old_loop = self.created_in_loop(old_var);
        if let Some(&old_ord) = self.loop_ord_of.get(&old_loop) {
            self.body_binds
                .entry((old_ord, name.text.to_string()))
                .or_insert((old_var, name.kind));
        }
        let key = (ord, name.text.to_string());
        if let Some(&(nr, _)) = self.body_binds.get(&key) {
            if self.variables[nr as usize].type_def.is_unknown() {
                self.trace_type_change(nr, type_def, "body_local_binding(reuse)");
                self.variables[nr as usize].type_def = type_def.clone();
            }
            self.bind(name, nr);
            return nr;
        }
        let split = format!("{}#b{ord}", name.text);
        let v = self.new_var(name.with_text(&split), type_def, lexer);
        self.bind(name, v);
        self.body_binds.insert(key, (v, name.kind));
        v
    }

    pub fn unique(&mut self, name: &str, type_def: &Type, lexer: &mut Lexer) -> u16 {
        let ctr = self.unique.entry(name.to_string()).or_insert(0);
        *ctr += 1;
        let nr = *ctr;
        let full = format!("_{name}_{nr}");
        // An ELEMENT temp is minted by some sites in pass 2 only (a slice, `map`, `filter`, a
        // whole-vector copy), so its number names a different site in each pass and pass 2's
        // `_elm_5` can meet pass 1's `_elm_5` at another element SHAPE.  Pass 1's code is
        // discarded, so that type is no fact: pass 2's wins.  Kept the old way, a correct
        // program was refused — `c = v` on a `vector<vector<integer>>` followed by a deeper
        // literal: "Variable '_elm_5' cannot change type".  Only
        // a SHAPE conflict, and only these families: another family can mint the same site
        // twice on purpose and read pass 1's type (a multi-pattern capture keeps its local `τ?`).
        // loft#2340 — a value literal's accumulator `_vec_N` is the same case: a literal written
        // into a field whose type pass 1 does not know yet (its holder comes from a function
        // declared below) is built as a VALUE there, minting a `_vec_N`, and as the field on
        // pass 2, minting none, so a literal nested inside it takes the outer one's number at
        // another element shape.  Or at the SAME shape with pass 1's borrows: a chain temp
        // typed as viewing its left operand met by a literal pass 2 minted one site later took
        // that view, so the literal minted no store and its records went nowhere (loft#2406) —
        // an accumulator's borrows are this pass's too.
        // An accumulator is minted before its literal's items say its element, so its type
        // here may still be unknown — and that is still this pass's, not pass 1's other site's.
        // A match CAPTURE pass 1 bound BLIND is the same: at `Unknown`, because the subject's
        // enum was not declared yet (`bind_forward_capture_list`, loft#2326), after which the
        // arm's body gave it whatever its first write says — `items += [121]` made a
        // `vector<u8>` field's capture `vector<integer>`, and an append through it wrote 8-byte
        // elements into the byte vector it views.  Only those: a capture pass 1 typed from a
        // known enum keeps pass 1's type, which the arm refines (`Pt?` over the field's
        // `__nullable<Pt>` layout).
        if (name == "elm"
            || name == "discard"
            || name == "vec"
            || name == "_vplace"
            || (name.starts_with("mv_")
                && self
                    .find(VarName::made(&full))
                    .is_some_and(|v| self.variables[v as usize].blind_capture)))
            && let Some(v) = self.find(VarName::made(&full))
            && (name == "vec" || name == "_vplace" || !type_def.is_unknown())
            && (if name == "vec" || name == "_vplace" {
                self.variables[v as usize].type_def != *type_def
            } else {
                self.variables[v as usize].type_def.without_deps() != type_def.without_deps()
            })
        {
            self.trace_type_change(v, type_def, "unique(elm)");
            self.variables[v as usize].type_def = type_def.clone();
        }
        self.adopt_remint_deps(&full, type_def);
        // `@FR-H-Move` — a `??` temp's moved mark is the bind's of THIS pass.  Pass 1 may mint
        // `??` temps pass 2 does not (and the reverse), so the name `__ncc_3` that held a
        // moved record join there can be an integer join here: kept, the mark had the scope
        // pass reset and free an integer slot as a reference, over the next local's bytes.
        if name == "_ncc"
            && let Some(v) = self.find(VarName::made(&full))
        {
            self.moved_joins.remove(&v);
        }
        self.add_variable(VarName::made(&full), type_def, lexer)
    }

    /// `@FR-O-Borrow-Final`: a temp re-minted at the SAME shape takes this pass's borrows.  A temp's name is
    /// minted once per pass (`unique`'s counter restarts in `append`; a match subject is keyed by
    /// its site), so an existing entry is pass 1's, and its dependency list is no fact about
    /// pass 2's value: a match subject `(a, k)` or `t.parts[0]!` borrows parameter `a` / `t`
    /// because pass 2's subject type says so, not because pass 1 did (stripped, the temp read as
    /// an owner and freed the parameter's store twice).  Only the deps are adopted: a shape that
    /// differs stays pass 1's, which the families in `unique` rely on (a capture's local `τ?`).
    fn adopt_remint_deps(&mut self, full: &str, type_def: &Type) {
        if let Some(v) = self.find(VarName::made(full))
            && !type_def.is_unknown()
            && self.variables[v as usize].type_def != *type_def
            && self.variables[v as usize].type_def.without_deps() == type_def.without_deps()
        {
            self.trace_type_change(v, type_def, "re-mint(deps)");
            self.variables[v as usize].type_def = type_def.clone();
        }
    }

    /// The temp a `match` evaluates its subject into once (`@FR-M-Match`), named for its SITE.
    ///
    /// Whether a match mints this temp depends on its subject's type: a plain enum, a scalar,
    /// a vector or a struct-enum that is not a place mints one; a struct-enum place does not.
    /// Pass 1 cannot type a subject that comes from a function declared lower in the file, so
    /// it mints nothing there, and pass 2 does.  Numbered by a counter, pass 2's extra temp took
    /// the NEXT site's pass-1 name and type, and every later site moved one name along: a
    /// struct-enum read into pass 1's `integer` temp (loft#2520).  So the number is pass 1's
    /// for the site (`site`, the lexer position at the mint, identical on both passes), and a
    /// site pass 1 did not mint at gets a name of its own family, `_match_subj_late_N`, which
    /// only pass 2 counts.
    pub fn match_subject(
        &mut self,
        site: (u32, u32),
        first_pass: bool,
        type_def: &Type,
        lexer: &mut Lexer,
    ) -> u16 {
        self.site_temp(
            ("match_subj", "match_subj_late"),
            site,
            first_pass,
            type_def,
            lexer,
        )
    }

    /// A temp of `family` named for its SITE, as [`Self::match_subject`] names a match's: the
    /// number is pass 1's for the site, and a site pass 1 did not mint at gets a name of the
    /// `late` family, which only pass 2 counts.  For any temp whose minting depends on a type
    /// pass 1 may not know — a format hole's subject is minted only once the hole's type is
    /// known to have an `operator to_text`, and a struct literal or a call to a function
    /// declared lower is not, on pass 1.
    pub fn site_temp(
        &mut self,
        (family, late): (&'static str, &'static str),
        site: (u32, u32),
        first_pass: bool,
        type_def: &Type,
        lexer: &mut Lexer,
    ) -> u16 {
        let key = (family, site.0, site.1);
        if first_pass {
            let v = self.unique(family, type_def, lexer);
            if let Some(&nr) = self.unique.get(family) {
                self.subject_sites.entry(key).or_insert(nr);
            }
            return v;
        }
        match self.subject_sites.get(&key) {
            Some(&nr) => {
                let full = format!("_{family}_{nr}");
                self.adopt_remint_deps(&full, type_def);
                self.add_variable(VarName::made(&full), type_def, lexer)
            }
            None => self.unique(late, type_def, lexer),
        }
    }

    /// The local that holds the vector a slice reads out of a call, named for its SITE as
    /// [`Self::site_temp`] names a temp.  `slice#source1` starts with no `_`: it stands for a
    /// local the program could have written (`v = made(); v[0..2]`), and owns as one does.
    pub fn slice_source(&mut self, site: (u32, u32), tp: &Type, lexer: &mut Lexer) -> u16 {
        const FAMILY: &str = "slice#source";
        let count = self.subject_sites.keys().filter(|k| k.0 == FAMILY).count() as u16;
        let nr = *self
            .subject_sites
            .entry((FAMILY, site.0, site.1))
            .or_insert(count + 1);
        self.add_variable(VarName::written(&format!("{FAMILY}{nr}")), tp, lexer)
    }

    /// loft#2326 — `v` is a match capture pass 1 bound at `Unknown` (its subject's enum not
    /// declared yet); pass 2 types it by its field ([`Self::unique`]).
    pub fn mark_blind_capture(&mut self, v: u16) {
        if let Some(var) = self.variables.get_mut(v as usize) {
            var.blind_capture = true;
        }
    }

    /// Mark a variable as carrying an EXPLICIT `: Type` annotation (vs an inferred type).
    /// An annotated narrow integer stays constrained; an inferred one widens (`widen_int`).
    pub fn set_annotated(&mut self, var_nr: u16) {
        self.annotated.insert(var_nr);
    }

    /// Whether the variable's type came from an explicit annotation.
    #[must_use]
    pub fn is_annotated(&self, var_nr: u16) -> bool {
        self.annotated.contains(&var_nr)
    }

    /// Is this binding's type a COMMITMENT the author wrote down — an explicit `: τ`
    /// annotation, or a parameter, whose type belongs to the signature?
    ///
    /// The one home for the declared / inferred split the storage rules turn on: a declared
    /// slot keeps its type and a wider write is `@FR-N-Decl`'s (and `@FR-N-Store`'s)
    /// question, where an inferred one widens to the join of its writes (`@FR-N-Join`,
    /// `(I-Join)`).  Every site that asks "may this binding's type move?" reads this rather
    /// than spelling `argument || annotated` for itself.
    #[must_use]
    pub fn is_declared(&self, var_nr: u16) -> bool {
        self.variables
            .get(var_nr as usize)
            .is_some_and(|v| v.argument || self.annotated.contains(&var_nr))
    }

    /// Widen an INFERRED integer variable's type directly to `type_def` (the `(I-Join)`
    /// join target).  Bypasses `change_var_type`, which no-ops on integers because
    /// `is_equal` collapses all integer widths to one type.
    pub fn widen_int(&mut self, var_nr: u16, type_def: &Type) {
        if let Some(v) = self.variables.get_mut(var_nr as usize) {
            v.type_def = type_def.clone();
        }
    }

    #[track_caller]
    pub fn add_variable(&mut self, var_name: VarName, type_def: &Type, lexer: &mut Lexer) -> u16 {
        // Due to 2 passes through the code, we will add the same variable a second time.
        if let Some(nr) = self.find(var_name) {
            let label = self.label(nr);
            let generated = label.starts_with("__") || is_discharge_hoist_name(label);
            let existing = &self.variables[nr as usize].type_def;
            // Refine an unknown; and for GENERATED temps (`__`-prefixed) let PASS 2 WIN
            // on a type CONFLICT: the `__ncc_N`/`__work_N` counters can diverge across
            // the two passes (a `??` that stays trivial in pass 1 materialises a temp in
            // pass 2), so the same NAME can denote a DIFFERENT site per pass. Keeping
            // pass 1's type then hands pass-2 code a contradicting temp — the routing
            // `add_tile` corruption: `txs as integer ?? -1`'s temp kept a pass-1
            // `ref(Img)` type, mis-emitting native AND mis-reading
            // interp (a silent wrong value). A user variable keeps the old behaviour
            // (its name IS its cross-pass identity; type evolution has its own checks).
            // A discharge hoist is a generated temp under either spelling
            // (`is_discharge_hoist_name`): `_ncr_N` lacks the `__`, and keeping its pass-1
            // type dropped the subject's deps, so the view freed its container's store.
            if existing.is_unknown()
                || (generated && !type_def.is_unknown() && existing != type_def)
            {
                self.trace_type_change(nr, type_def, "add_variable(reuse)");
                self.variables[nr as usize].type_def = type_def.clone();
            }
            return nr;
        }
        self.new_var(var_name, type_def, lexer)
    }

    /// Create a temporary variable during scope analysis (no Lexer needed).
    /// Reuses an existing variable if the name already exists (two-pass stability).
    /// Used to lift inline struct-returning call arguments.
    #[track_caller]
    pub fn add_temp_var(&mut self, name: &str, type_def: &Type) -> u16 {
        if let Some(nr) = self.find(VarName::made(name)) {
            let generated = self.label(nr).starts_with("__");
            let existing = &self.variables[nr as usize].type_def;
            // Same pass-2-wins rule as `add_variable` (see there): a generated
            // temp's cross-pass identity is name+type, so a conflicting re-add
            // re-types instead of handing back a contradicting temp.
            if existing.is_unknown()
                || (generated && !type_def.is_unknown() && existing != type_def)
            {
                self.trace_type_change(nr, type_def, "add_temp_var(reuse)");
                self.variables[nr as usize].type_def = type_def.clone();
            }
            return nr;
        }
        let v = self.variables.len() as u16;
        self.bind(VarName::made(name), v);
        self.variables.push(Variable {
            name: name.to_string(),
            kind: NameKind::Made,
            type_def: type_def.clone(),
            source: (0, 0),
            delivers: false,
            scope: u16::MAX,
            viewed: Vec::new(),
            stack_pos: u16::MAX,
            uses: 1,
            uses_at_write: 0,
            ref_home: false,
            place_buffer: false,
            target_mentions: 0,
            user_named: false,
            user_appended: false,
            copy_bound: false,
            write_source: (0, 0),
            nullable_line: 0,
            blind_capture: false,
            pass1_deps: Vec::new(),
            unresolved_pass1_read: false,
            argument: false,
            defined: false,
            const_binding: false,
            loop_word: false,
            value_const: false,
            view_elided: false,
            text_view: false,
            lazy_buffer: false,
            deferred_first_bind: false,
            amp_link: false,
            place_argument_link: false,
            linked_narrow: false,
            store_text_link: false,
            amp_linked_by: u16::MAX,
            amp_linked_many: false,
            amp_container_link: false,
            keyed_link: false,
            iteration_source: false,
            walk_scratch: false,
            stack_allocated: false,
            skip_free: false,
            captured: false,
            observed: false,
            head_cell: u32::MAX,
            head_dense: false,
            first_def: u32::MAX,
            last_use: 0,
            pre_assigned_pos: u16::MAX,
            promoted_from: u16::MAX,
            was_loop_var: false,
            created_in_loop: u16::MAX,
            caller_hidden_buf: false,
        });
        v
    }

    /// A temporary of type `tp` with the name `v` has in `of`, whoever spelled it: a capture is
    /// looked up by that name.
    pub fn add_named_as(&mut self, of: &Function, v: u16, tp: &Type) -> u16 {
        let nr = self.add_temp_var(&format!("copied {v}"), tp);
        self.made_names.remove(&format!("copied {v}"));
        let named = &of.variables[v as usize];
        self.variables[nr as usize].name.clone_from(&named.name);
        self.variables[nr as usize].kind = named.kind;
        self.bind(of.var_name(v), nr);
        nr
    }

    /// Create an exact copy of a variable, used to duplicate them when reused in later scopes.
    pub fn copy_variable(&mut self, var: u16) -> u16 {
        let v = self.variables.len() as u16;
        self.variables.push(Variable {
            name: self.variables[var as usize].name.clone(),
            kind: self.variables[var as usize].kind,
            type_def: self.variables[var as usize].type_def.clone(),
            source: self.variables[var as usize].source,
            delivers: self.variables[var as usize].delivers,
            scope: u16::MAX,
            viewed: Vec::new(),
            stack_pos: u16::MAX,
            // The copy carries the ORIGINAL's use count, never a fresh `1`.  The parser
            // counted every use of the name — both scopes' — on the one variable, and a
            // count of 1 means "used once, by this bind" to the interpreter's last-use
            // MOVE (`gen_set_first_ref_var_copy`): a record bound from a split variable
            // was handed the source's `DbRef` instead of a copy, the block's stack
            // bookkeeping drifted by one ref per iteration, and every value read after
            // the loop was garbage — on `--interpret` only, silently (`r = Lr {…}` in two
            // sibling loops, the second bound to `c = r`).  The inherited total is an
            // over-count for either half, which only ever withholds a move (`@FR-B-Copy`
            // asks a copy; the move is an optimisation).
            uses: self.variables[var as usize].uses,
            uses_at_write: self.variables[var as usize].uses_at_write,
            ref_home: false,
            place_buffer: false,
            target_mentions: 0,
            user_named: self.variables[var as usize].user_named,
            // A split is a second place: an append into the first wrote nothing here.
            user_appended: false,
            copy_bound: false,
            // A SPLIT of a linked local is a second place, and the `&` names the original;
            // the copy is not the place the link holds, so it inherits no link.
            amp_linked_by: u16::MAX,
            amp_linked_many: false,
            write_source: (0, 0),
            nullable_line: 0,
            blind_capture: false,
            pass1_deps: Vec::new(),
            unresolved_pass1_read: false,
            argument: false,
            defined: self.variables[var as usize].defined,
            const_binding: self.variables[var as usize].const_binding,
            loop_word: self.variables[var as usize].loop_word,
            value_const: self.variables[var as usize].value_const,
            view_elided: false,
            text_view: false,
            lazy_buffer: false,
            deferred_first_bind: false,
            amp_link: self.variables[var as usize].amp_link,
            place_argument_link: self.variables[var as usize].place_argument_link,
            linked_narrow: self.variables[var as usize].linked_narrow,
            store_text_link: self.variables[var as usize].store_text_link,
            amp_container_link: self.variables[var as usize].amp_container_link,
            keyed_link: self.variables[var as usize].keyed_link,
            iteration_source: self.variables[var as usize].iteration_source,
            walk_scratch: self.variables[var as usize].walk_scratch,
            stack_allocated: false,
            // The never-free mark is the binding's, set before the scope pass splits it: a
            // `??` temp whose block value views it is the same temp in a sibling scope.
            // Dropped, the copy took a scope-exit free inside its own `??` block, before the
            // consumer read the value — the second alternative of a tuple or-pattern read
            // freed text (loft#2175).
            skip_free: self.variables[var as usize].skip_free,
            captured: false,
            observed: false,
            head_cell: u32::MAX,
            head_dense: false,
            first_def: u32::MAX,
            last_use: 0,
            pre_assigned_pos: u16::MAX,
            promoted_from: u16::MAX,
            was_loop_var: false,
            created_in_loop: u16::MAX,
            caller_hidden_buf: false,
        });
        v
    }

    #[track_caller]
    fn new_var(&mut self, var_name: VarName, type_def: &Type, lexer: &mut Lexer) -> u16 {
        let name = var_name.text;
        let v = self.variables.len() as u16;
        if self.find(var_name).is_none() {
            self.bind(var_name, v);
        }
        let in_loop = self.current_loop;
        self.variables.push(Variable {
            name: name.to_string(),
            kind: var_name.kind,
            type_def: type_def.clone(),
            source: lexer.at(),
            delivers: false,
            scope: u16::MAX,
            viewed: Vec::new(),
            stack_pos: u16::MAX,
            uses: 1,
            uses_at_write: 0,
            ref_home: false,
            place_buffer: false,
            target_mentions: 0,
            user_named: false,
            user_appended: false,
            copy_bound: false,
            write_source: (0, 0),
            nullable_line: 0,
            blind_capture: false,
            pass1_deps: Vec::new(),
            unresolved_pass1_read: false,
            argument: false,
            defined: false,
            const_binding: false,
            loop_word: false,
            value_const: false,
            view_elided: false,
            text_view: false,
            lazy_buffer: false,
            deferred_first_bind: false,
            amp_link: false,
            place_argument_link: false,
            linked_narrow: false,
            store_text_link: false,
            amp_linked_by: u16::MAX,
            amp_linked_many: false,
            amp_container_link: false,
            keyed_link: false,
            iteration_source: false,
            walk_scratch: false,
            stack_allocated: false,
            skip_free: false,
            captured: false,
            observed: false,
            head_cell: u32::MAX,
            head_dense: false,
            first_def: u32::MAX,
            last_use: 0,
            pre_assigned_pos: u16::MAX,
            promoted_from: u16::MAX,
            was_loop_var: false,
            created_in_loop: in_loop,
            caller_hidden_buf: false,
        });
        v
    }

    /// A fresh local `_<prefix>_<n>` in `scope`, for a pass that adds one after parsing
    /// (`value_record::literals_to_tuples` staging a literal's values in the order it wrote
    /// them).  Its interval and slot come from the frame layout that pass re-runs.
    pub fn add_unique(&mut self, prefix: &str, type_def: &Type, scope: u16) -> u16 {
        let v = self.variables.len() as u16;
        self.variables.push(Variable {
            name: format!("_{prefix}_{v}"),
            kind: NameKind::Made,
            type_def: type_def.clone(),
            source: (0, 0),
            delivers: false,
            scope,
            viewed: Vec::new(),
            stack_pos: u16::MAX,
            uses: 1,
            uses_at_write: 0,
            ref_home: false,
            place_buffer: false,
            target_mentions: 0,
            user_named: false,
            user_appended: false,
            copy_bound: false,
            write_source: (0, 0),
            nullable_line: 0,
            blind_capture: false,
            pass1_deps: Vec::new(),
            unresolved_pass1_read: false,
            argument: false,
            defined: true,
            const_binding: false,
            loop_word: false,
            value_const: false,
            view_elided: false,
            text_view: false,
            lazy_buffer: false,
            deferred_first_bind: false,
            amp_link: false,
            place_argument_link: false,
            linked_narrow: false,
            store_text_link: false,
            amp_linked_by: u16::MAX,
            amp_linked_many: false,
            amp_container_link: false,
            keyed_link: false,
            iteration_source: false,
            walk_scratch: false,
            stack_allocated: false,
            skip_free: false,
            captured: false,
            observed: false,
            head_cell: u32::MAX,
            head_dense: false,
            first_def: u32::MAX,
            last_use: 0,
            pre_assigned_pos: u16::MAX,
            promoted_from: u16::MAX,
            was_loop_var: false,
            created_in_loop: u16::MAX,
            caller_hidden_buf: false,
        });
        v
    }

    /// loft#1616 — record that `var_nr`, a local the author declared `text?`, is now the
    /// hidden `&text` work buffer `text_return` promoted it to.  `@FR-N-Shape`: the promotion
    /// changes the local's CHANNEL and never its nullability, so a `null` stored into it stays
    /// legal — it is the null text in the buffer's own slot.  Only a nullable local is marked:
    /// a buffer promoted from a non-null `text` keeps `@FR-N-Store`'s refusal of `null`.
    pub fn mark_nullable_text_buffer(&mut self, var_nr: u16) {
        if matches!(self.tp(var_nr), Type::Optional(_)) {
            self.nullable_text_buffers.insert(var_nr);
        }
    }

    /// The mark read back from an image, where the buffer's type is already the promoted one.
    pub(crate) fn restore_nullable_text_buffer(&mut self, var_nr: u16) {
        self.nullable_text_buffers.insert(var_nr);
    }

    /// Can `var_nr` hold an absent value: a `τ?`, a link to one, or the return buffer a `text?`
    /// local is held in, whose own type is a plain `text` (`Function::mark_nullable_text_buffer`)?
    #[must_use]
    pub fn may_be_absent(&self, var_nr: u16) -> bool {
        self.tp(var_nr).link_nullable() || self.is_nullable_text_buffer(var_nr)
    }

    /// Record that `??` temp `tmp` may instead deliver the stores `owners` hold — its DEFAULT
    /// arm's (loft#1721, see the field).
    pub fn add_join_owners(&mut self, tmp: u16, owners: &[u16]) {
        let entry = self.join_owners.entry(tmp).or_default();
        for &o in owners {
            if o != tmp && o != u16::MAX && !entry.contains(&o) {
                entry.push(o);
            }
        }
    }

    /// Record whether the `??` temp `tmp`'s join has no borrowed arm (see `owned_joins`).  Both
    /// passes set it, and the pass that sees the default decides.
    pub fn set_owned_join(&mut self, tmp: u16, owned: bool) {
        if owned {
            self.owned_joins.insert(tmp);
        } else {
            self.owned_joins.remove(&tmp);
        }
    }

    /// Is `var_nr` a `??` temp whose join has no borrowed arm?
    #[must_use]
    pub fn is_owned_join(&self, var_nr: u16) -> bool {
        self.owned_joins.contains(&var_nr)
    }

    /// Record that a bind took the owned-join `??` temp `tmp`'s store (see `moved_joins`).
    pub fn set_join_moved(&mut self, tmp: u16) {
        self.moved_joins.insert(tmp);
    }

    /// Did a bind take the store of the owned-join `??` temp `var_nr`?
    #[must_use]
    pub fn is_join_moved(&self, var_nr: u16) -> bool {
        self.moved_joins.contains(&var_nr)
    }

    /// The other stores `var_nr` — a `??` temp — may deliver; empty for every other local.
    #[must_use]
    pub fn join_owners(&self, var_nr: u16) -> &[u16] {
        self.join_owners.get(&var_nr).map_or(&[], Vec::as_slice)
    }

    /// Is `var_nr` a hidden work buffer promoted from a `text?` local (see
    /// [`Self::mark_nullable_text_buffer`])?
    #[must_use]
    pub fn is_nullable_text_buffer(&self, var_nr: u16) -> bool {
        self.nullable_text_buffers.contains(&var_nr)
    }

    /// The join of an inferred local's type `cur` with a new assignment's `new` where the two
    /// differ only in which VARIANT of one enum they name: the enum (`@FR-C-Var`), optional
    /// when either side is (`@FR-N-Join`), and element-wise through a tuple.  `None` when the
    /// two differ in anything else, or not at all, so the caller's other arms still decide.
    fn variant_join(cur: &Type, new: &Type, data: &Data) -> Option<Type> {
        let enum_of = |t: &Type| match t.base() {
            Type::Reference(d, _)
                if matches!(data.def_type(*d), crate::data::DefType::EnumValue)
                    && data.def(*d).parent != u32::MAX =>
            {
                Some(data.def(*d).parent)
            }
            _ => None,
        };
        let joined = match (cur.base(), new.base()) {
            (Type::Tuple(ca), Type::Tuple(na)) if ca.len() == na.len() => {
                let mut widened = false;
                let mut out = Vec::with_capacity(ca.len());
                for (c, n) in ca.iter().zip(na.iter()) {
                    if let Some(j) = Self::variant_join(c, n, data) {
                        widened = true;
                        out.push(j);
                    } else if c.is_equal(n) {
                        out.push(c.clone());
                    } else {
                        return None;
                    }
                }
                if !widened {
                    return None;
                }
                Type::Tuple(out)
            }
            (Type::Reference(a, deps), Type::Reference(b, _)) if a != b => {
                let e = enum_of(cur.base())?;
                if enum_of(new.base()) != Some(e) {
                    return None;
                }
                Type::Enum(e, true, deps.clone())
            }
            (Type::Reference(_, deps), Type::Enum(f, true, _)) => {
                if enum_of(cur.base()) != Some(*f) {
                    return None;
                }
                Type::Enum(*f, true, deps.clone())
            }
            // Already the enum: a variant joins into it unchanged (a tuple member needs the
            // answer; a whole local takes the `lhs_shape` acceptance below either way).
            (Type::Enum(e, true, _), Type::Reference(..)) if enum_of(new.base()) == Some(*e) => {
                cur.base().clone()
            }
            _ => return None,
        };
        Some(
            if matches!(cur, Type::Optional(_)) || matches!(new, Type::Optional(_)) {
                Type::optional(joined)
            } else {
                joined
            },
        )
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub fn change_var_type(
        &mut self,
        var_nr: u16,
        type_def: &Type,
        data: &Data,
        lexer: &mut Lexer,
    ) -> bool {
        // A `u16::MAX` / out-of-range `var_nr` is the "no variable" sentinel — nothing to
        // retype (matches the guards in `tp`/`name`/`set_type`). Without it, malformed input
        // whose assignment LHS never resolved to a real variable (`Foo x = 5` with an unknown
        // type `Foo`) panics here instead of being diagnosed.
        if var_nr == u16::MAX || (var_nr as usize) >= self.variables.len() {
            return false;
        }
        // Every bind passes here: one that hands the local an argument's store is recorded
        // whatever later binds leave in its type (`Self::viewed_argument`).
        if type_def.depend().iter().any(|&d| self.is_argument_nr(d)) {
            self.viewed_argument.insert(var_nr);
        }
        if self.variables[var_nr as usize].nullable_line == 0
            && matches!(type_def, Type::Optional(_))
        {
            self.variables[var_nr as usize].nullable_line = lexer.at().0;
        }
        let var_tp = &self.variables[var_nr as usize].type_def;
        // `_` is the universal unused variable — allow type changes silently.
        if self.variables[var_nr as usize].name == "_" && !type_def.is_unknown() {
            self.trace_type_change(var_nr, type_def, "change_var_type(_)");
            self.variables[var_nr as usize].type_def = type_def.clone();
            return self.is_new(var_nr);
        }
        // loft#663 — an integer-element vector's element WIDTH is layout-bearing: it
        // IS the store's stride.  `is_equal` deliberately collapses every integer
        // width to one type, so the equality early-return below keeps whichever
        // element type the variable was given FIRST.  When pass 1 could not resolve
        // the callee — a FORWARD-declared or recursive function — that first type
        // carries no declared width; pass 2 resolves the real one, and the collapse
        // then discards it.  The append writes 8-byte elements into a 1-byte-strided
        // store and they read back as 0.  Adopt a declared width over none; the
        // reverse (declared → undeclared) is left to the collapse, so an annotated
        // variable is never widened out from under its declaration.
        let adopt_elem_width = matches!(
            (var_tp, type_def),
            (Type::Vector(cur, _), Type::Vector(new, _))
                if matches!(
                    (&**cur, &**new),
                    (Type::Integer(c), Type::Integer(n))
                        if c.forced_size.is_none() && n.forced_size.is_some()
                )
        );
        if adopt_elem_width {
            self.trace_type_change(var_nr, type_def, "change_var_type(#663 element width)");
            self.variables[var_nr as usize].type_def = type_def.clone();
            self.depend_all(var_nr, type_def);
            return self.is_new(var_nr);
        }
        // A fn-ref slot ADOPTS a refined RETURN dep, for the reason the element width above
        // is adopted: `is_equal` collapses deps, and the two passes do not know the same
        // thing.  Pass 1 has not parsed the lambda's body, so the type it publishes says the
        // result is owned; pass 2 knows the body hands back what it CAPTURED and says so.
        // Keeping the first answer is what left the call site with an empty dep for a store
        // the outer scope still owns — the bind adopted it and scope exit released it, while
        // `@FR-L-CapHeap` says a captured heap value is shared.  Same base type
        // either way, so the frame the two passes lay out is unchanged.
        let adopt_fnref_ret = matches!(
            (var_tp, type_def),
            (Type::Function(_, cur, ..), Type::Function(_, new, ..))
                if cur.is_equal(new) && cur.depend() != new.depend()
        );
        if adopt_fnref_ret {
            self.trace_type_change(var_nr, type_def, "change_var_type(fn-ref return deps)");
            self.variables[var_nr as usize].type_def = type_def.clone();
            self.depend_all(var_nr, type_def);
            return self.is_new(var_nr);
        }
        // loft#1540 — a fn-ref local assigned functions whose parameters differ in `const` holds
        // whichever ran last, so a parameter is `const` for the local only when it is for every
        // function assigned to it.  `is_equal` compares by shape and would keep the first mask.
        if let (Some(cur), Some(new)) = (
            self.variables[var_nr as usize].type_def.function_consts(),
            type_def.function_consts(),
        ) && self.variables[var_nr as usize].type_def.is_equal(type_def)
            && cur.common(new) != cur
        {
            let met = self.variables[var_nr as usize]
                .type_def
                .with_function_consts(cur.common(new));
            self.trace_type_change(var_nr, &met, "change_var_type(fn-ref const parameters)");
            self.variables[var_nr as usize].type_def = met;
        }
        // Assigning the `Never` poison (an errored struct construction,
        // pass 2) to an as-yet-`Unknown` variable must OVERWRITE it to `Never`,
        // NOT take the early-return below.  `is_equal(Unknown, Never)` is true,
        // so without this guard the poison is dropped, the variable stays
        // `Unknown`, and the typo cascades (`p.name` → "Field of unknown
        // variable" → format-string fatal).  Falling through re-types it to
        // `Never`, which field access / format interpolation / the unknown-type
        // sweep all skip — leaving the single `unknown type '…'` diagnostic.
        let var_tp = &self.variables[var_nr as usize].type_def;
        let never_into_unknown = matches!(type_def, Type::Never) && var_tp.is_unknown();
        if !never_into_unknown && (type_def.is_unknown() || var_tp.is_equal(type_def)) {
            self.depend_all(var_nr, type_def);
            return self.is_new(var_nr);
        }
        // loft#1073 — the same rule as the `type_def.is_unknown()` arm above, one level
        // in.  A bare `Unknown` source is accepted there as "pass 1 has not resolved this
        // yet"; the same fact inside a composite is not, because `is_unknown()` does not
        // see through a `Tuple`.  So `t: (fn(integer) -> integer, integer) = (later, 1)`
        // with `later` declared BELOW measured pass 1's placeholder `(unknown, integer)`
        // against the declared type and rejected a program pass 2 resolves perfectly —
        // while the same forward reference in every other position (a plain local, a call
        // argument, a member ASSIGNMENT) was accepted, because there the placeholder is a
        // bare `Unknown`.
        //
        // The mirror of loft#944, which made the same statement about `var_tp`: a type
        // carrying an unresolved component is not a baseline a change can be measured
        // against, and it is no more a MEASUREMENT than it is a baseline.  Restricted to a
        // resolved current type, so the declared type is KEPT rather than overwritten by
        // the placeholder — pass 2 re-derives the value's type either way, and an
        // unresolvable name has its own diagnostic (`Unknown variable`) to report it.
        if !var_tp.is_unknown()
            && !crate::data::Data::type_has_unresolved(var_tp)
            && crate::data::Data::type_has_unresolved(type_def)
        {
            self.depend_all(var_nr, type_def);
            return self.is_new(var_nr);
        }
        // The mirror once more, now for the DECLARED side (@PLN153 phase 0): a declared type
        // still carrying a stub under a wrapper — `x: Maybe? = 5` with `type Maybe = integer?`
        // declared below — is a placeholder pass 1 has not resolved, not a baseline the
        // assignment's type may overwrite.  Overwriting it dropped the annotation's `?`: the
        // slot read `integer`, `resolve_unknown_stub` found no stub left to fill, and pass 2's
        // `integer?` was refused as a type change.  Kept instead; the stub rewrite fills it
        // once the declaration adopts the stub, and pass 2 re-derives the value's type.
        // A BARE `Unknown` declaration is not this case — `is_unknown()` — and keeps the
        // pass-1 inference it always had.
        // …unless the incoming type is the placeholder RESOLVED — pass 2 re-declaring
        // `c: (integer, Q)` as `(integer, Reference(Q))` over pass 1's `(integer, Unknown)` is
        // exactly the write this must let through (loft#944's own guard, c1: keeping the
        // placeholder there left the member unresolved for good).  `refines` tells the two
        // apart by SHAPE: same constructors down to the stubs, and a stub accepts anything.
        if !var_tp.is_unknown()
            && crate::data::Data::type_has_unresolved(var_tp)
            && !crate::data::Data::type_has_unresolved(type_def)
            && !Self::refines(var_tp, type_def)
        {
            self.depend_all(var_nr, type_def);
            return self.is_new(var_nr);
        }
        // @PLN25 `@FR-N-Decl`: `Optional(τ)` and `τ` share sentinel storage, so storing a
        // non-null `τ` into a nullable `τ?` slot is NOT a type change — accept and KEEP the
        // nullable slot type (do not narrow it to non-null). This is what makes nullable
        // LOCALS usable (`x: integer? = 5`); without it `change_var` rejected the assignment
        // as "cannot change type from integer? to integer". The reverse (an explicit non-null
        // target ← `τ?`) is the `(N-Store)` violation, caught at the store site before here.
        // Gate-OFF inert: the postfix `?` is a no-op so `var_tp` is never `Optional`.
        if let Type::Optional(inner) = var_tp
            // @PLN25 `@FR-N-Idem`: peel the SOURCE too — `Optional(τ) ← Optional(τ)` (e.g. a
            // `text?` local reassigned from a `text?`-typed if-join whose frame-deps differ)
            // is not a type change. Without `.base()` the source's `Optional` wrapper made
            // `inner.is_equal` fail and change_var wrongly rejected `text? ← text?`.
            && (inner.is_equal(type_def.base()) || matches!(type_def, Type::Null))
        {
            self.depend_all(var_nr, type_def);
            return self.is_new(var_nr);
        }
        // `@FR-N-Decl` one link in: a local link that may name an absent place is bound to one a
        // guard proved there (`if v[i] != null { t = &v[i].n; }`; pass 1 has no proof of an
        // element).  It keeps its type, as the plain bind above does.
        if let (Type::RefVar(cur), Type::RefVar(new)) = (var_tp.base(), type_def.base())
            && let Type::Optional(inner) = &**cur
            && inner.is_equal(new)
            && !self.is_declared(var_nr)
            && !self.is_argument(var_nr)
        {
            self.depend_all(var_nr, type_def);
            return self.is_new(var_nr);
        }
        // @PLN25 `@FR-N-Decl` composed with a TUPLE — element-wise (loft#1034).
        //
        // The rule above says storing a non-null `τ` into a `τ?` slot is not a type change.
        // It peels ONE `Optional`, at the top, so it never saw `(text?, integer) ← (text,
        // integer)`: the variable's type is a `Tuple`, and `is_equal` compares the elements
        // exactly, where `text?` and `text` differ.  `(text?, integer)` was therefore
        // refused as a declared LOCAL while the identical type was accepted as a RETURN —
        // two sites disagreeing about one type, which is the shape `formal/tuples.md`
        // D-tup-1 collapsed once already.
        //
        // This is the TYPING half only — "is the declaration legal".  Making the VALUE
        // match is a separate step and lives at the assignment site, where a tuple target
        // now reaches `convert` so a `null` element becomes the element type's sentinel.
        // Both are needed and neither subsumes the other: this answers on pass 1, before
        // any lowering has happened, and refusing here stops the declaration outright.
        //
        // Sound on the same premise the scalar rule rests on: `Optional(τ)` shares `τ`'s
        // sentinel storage, and `variables::size` peels `Optional` before measuring, so a
        // `text?` element occupies exactly what a `text` element does and the tuple's
        // layout is unchanged.  The declared type is KEPT, never narrowed to the literal's
        // — the slot stays able to hold null, which is what the annotation asked for.
        //
        // One direction only.  `(text, integer) ← (text?, integer)` is the `(N-Store)`
        // violation and still rejects, because `decl_accepts` widens `τ → τ?` and never
        // the reverse.
        if let (Type::Tuple(want), Type::Tuple(got)) = (var_tp, type_def)
            && want.len() == got.len()
            && want
                .iter()
                .zip(got.iter())
                .all(|(w, g)| Self::decl_accepts(w, g))
        {
            self.depend_all(var_nr, type_def);
            return self.is_new(var_nr);
        }
        // `@FR-T-Absent` — the same declaration meeting the value's IN-FLIGHT spelling.  A tuple
        // that ARRIVES absent (`v[i]` by a variable index, a keyed miss, a generic `T?`) is
        // `Optional` around either tuple home — the stack tuple, or the `__tuple<…>` record a
        // heap-carrying one is boxed into — and the type an author DECLARES for that value is the
        // member-nullable tuple the rule names, `optional((τ₁, …, τₙ)) ≡ (τ₁?, …, τₙ?)`.  Refusing
        // it told the author their own declaration could not hold the read the compiler had just
        // typed for them.  Admitted when every declared member admits its own `τᵢ?`, so a member
        // declared non-null still earns `(N-Store)`'s refusal (`D-tup-10`).
        if let (Type::Tuple(want), Type::Optional(_)) = (var_tp, type_def)
            && let Some(got) = Self::absent_tuple_elems(type_def, data)
            && want.len() == got.len()
            && want
                .iter()
                .zip(got.iter())
                .all(|(w, g)| Self::decl_accepts(w, &Type::optional(g.clone())))
        {
            self.depend_all(var_nr, type_def);
            return self.is_new(var_nr);
        }
        // @FR-N-Join — an inferred local's type is the JOIN of its assignments, made optional
        // when any of them may be null; a declared one is @FR-N-Decl's and never widens.
        // @PLN25 DN6 (N-Join): an INFERRED local first assigned a bare `null`, then a `τ`,
        // widens to `Null ⊔ τ = τ?` instead of erroring — `a = null; a = 5` makes `a` an
        // `integer?`, so a later `b: integer = a` still requires a discharge.  `var_tp == Null`
        // is INHERENTLY the inferred-from-null case: a variable cannot be ANNOTATED `null`.
        // The other order, `a = 5; a = null`, is widened at the assignment seam, which tells
        // an inferred local from a declared one (`parse_assign_op_inner`).
        //
        // Every kind whose `τ?` is declarable: an inline scalar, `text`, and a heap handle.
        // `text` and the heap kinds were once held out on a fear for the slot the first
        // `= null` allocates and `fn_return`'s discard accounting; measured over a text tail,
        // a `return` from an arm, a loop rebuild, a `??` tail, a vector append and a record
        // rebuilt per pass, on both backends under `LOFT_STRICT_STORES`, every cell held.
        // The source may itself be nullable — `a = null; a = v[i]` — and the join is the same
        // `τ?`, so the arm reads the source through `base()`.
        if crate::keys::pln25_dn1_enabled()
            && matches!(var_tp, Type::Null)
            && (matches!(
                type_def.base(),
                Type::Integer(_)
                    | Type::Text(_)
                    | Type::Boolean
                    | Type::Float
                    | Type::Single
                    | Type::Character
            ) || crate::data::is_dbref(type_def.base()))
        {
            let widened = Type::optional(type_def.base().clone());
            self.trace_type_change(var_nr, &widened, "change_var_type(N-Join)");
            self.variables[var_nr as usize].type_def = widened;
            self.depend_all(var_nr, type_def);
            return self.is_new(var_nr);
        }
        // @PLN25 — the SAME nullable struct, spelled two ways, and the two spellings arrive
        // in DIFFERENT PASSES.  A field written `f: S?` reaches the parser as
        // `Optional(Reference(S))`, and `typedef::synth_nullable_struct_fields` rewrites the
        // declared field type to the synthetic `Enum(__nullable<S>, true)` — in `fill_all`,
        // which runs BETWEEN the two parser passes.  So `s = o.f` infers the Optional on pass
        // 1 and the synth on pass 2, and refusing that reported a legal program as a type
        // change between one type and itself ("cannot change type from S? to __nullable<S>"),
        // naming cures — a new name, an `as` cast — that cannot reach it.
        //
        // The SYNTH wins, because the value really is a `__nullable<S>` record: absence needs
        // the discriminant, and a payload sub-reference cannot be null (its record is the
        // holder's — loft#1071).  Both spellings occupy a `DbRef` slot, so the frame the two
        // passes lay out is the same either way.
        if data.same_nullable_struct(var_tp, type_def).is_some() {
            self.trace_type_change(var_nr, type_def, "change_var_type(nullable-synth)");
            self.variables[var_nr as usize].type_def = type_def.clone();
            self.depend_all(var_nr, type_def);
            return self.is_new(var_nr);
        }
        // @FR-N-Join — the nullable half of the join: an INFERRED local whose next write may
        // be null widens to `τ?` — `a = 2; a = v[i]` makes `a` an `integer?` — exactly as
        // `(I-Join)` widens an inferred narrow integer.  A DECLARED binding never takes this
        // arm: its type is a commitment (`@FR-N-Decl`), so the nullable write is
        // `@FR-N-Store`'s question and the assignment seam asks it through the store face
        // BEFORE the retype ever reaches here (`parse_assign_op_inner`).
        //
        // Sound for the same reason `@FR-N-Decl`'s arm above is: `Optional(τ)` shares `τ`'s
        // slot, so the binding's frame layout is unchanged and only the type record moves.
        // The join of two integer widths is the WIDER one, so `a = 2 as u8; a = v[i]` widens
        // to `integer?`, not `u8?` — a narrower slot would spend a value on the null.  A
        // `RefVar` binding is a link to another place and keeps its own peel below.
        if !self.is_declared(var_nr)
            && !matches!(var_tp, Type::Optional(_) | Type::Null | Type::RefVar(_))
            && let Type::Optional(inner) = type_def
            && inner.is_equal(var_tp)
        {
            let wider_source = matches!((var_tp, &**inner), (Type::Integer(cur), Type::Integer(new))
                if new.byte_width(true) > cur.byte_width(true));
            let base = if wider_source {
                (**inner).clone()
            } else {
                var_tp.clone()
            };
            let widened = Type::optional(base);
            self.trace_type_change(var_nr, &widened, "change_var_type(N-Join nullable)");
            self.variables[var_nr as usize].type_def = widened;
            self.depend_all(var_nr, type_def);
            return self.is_new(var_nr);
        }
        // @FR-I-Join with @FR-C-Var — an INFERRED local assigned two different variants of one
        // enum, or a variant and the enum, has the ENUM for its type: that is their join, since
        // `(C-Var)` licenses `Reference(S) ⤳ Enum(E)` for each variant and nothing between two
        // of them.  `x = Circle {…}; x = Square {…}` was refused as a type change, and so was an
        // `if`/`match` whose arms name two variants, because pass 1 types such an arm join by
        // its first arm and pass 2 by the enum.  Element-wise through a tuple, as the arm join
        // is (`join_tuple_arms`).  A DECLARED binding never widens (`@FR-N-Decl`).
        if !self.is_declared(var_nr)
            && let Some(joined) = Self::variant_join(var_tp, type_def, data)
        {
            self.trace_type_change(var_nr, &joined, "change_var_type(C-Var join)");
            self.variables[var_nr as usize].type_def = joined;
            self.depend_all(var_nr, type_def);
            return self.is_new(var_nr);
        }
        // Allow assigning an iterator (vector slice) to a vector variable
        // when element types are compatible — the iterator is materialised.
        if let (Type::Vector(_, _), Type::Iterator(..)) = (var_tp, type_def) {
            return self.is_new(var_nr);
        }
        if let (Type::Vector(tp, _), Type::Vector(to, _)) = (var_tp, type_def) {
            if to.is_unknown() {
                return self.is_new(var_nr);
            }
            // loft#944 — the element's own unresolved MEMBER counts too, not just a bare
            // unresolved element.  `vector<(integer, unknown)>` is the pass-1 placeholder
            // for `vector<(integer, Q)>`, and rejecting the refinement made pass 2 refuse
            // the literal it had just resolved.
            if !crate::data::Data::type_has_unresolved(tp) {
                self.reject_retype(var_nr, type_def, data, lexer);
            }
        } else if !var_tp.is_unknown()
            // `&unknown` → `&T` (#375): a `&` parameter whose pointee was an
            // unresolved forward / cross-package reference on pass 1 carries the
            // type `RefVar(Unknown)`, which the outer `is_unknown()` does not see
            // through.  Treat it as unknown here so pass 2's resolved `&T`
            // refines it (falling through to the type update below) instead of
            // erroring "cannot change type from &unknown to &T".
            && !matches!(var_tp, Type::RefVar(in_tp) if in_tp.is_unknown())
            // `Never` → `T` (#376): an errored-construction poison (or dead
            // post-divergence code) is the BOTTOM type — re-typeable to anything.
            // Lets pass 2 re-resolve a forward `c = Cell{…}` (poisoned `Never`
            // in pass 1) to its real type instead of erroring "cannot change
            // type from never to Cell".
            && !matches!(var_tp, Type::Never)
            // …and the general form of both of those (loft#944).  A type carrying an
            // unresolved component ANYWHERE is not a baseline a change can be measured
            // against: pass 2 resolving it is a refinement, not a retype.  `is_unknown()`
            // sees through `Vector` alone, which is why `&unknown` and then
            // `(integer, unknown)` each had to be discovered as their own bug —
            // `t: (integer, Q) = (71, q)` with `Q` declared below reported "cannot change
            // type from (integer, unknown) to (integer, unknown)", naming one type twice
            // because both spellings render the unresolved member the same way.
            && !crate::data::Data::type_has_unresolved(var_tp)
        {
            // @PLN25 DN1: peel an `Optional` source — `&text ← text?` is the hoisted
            // work-buffer local (control.rs return-deps hoist) re-assigned from a
            // nullable call result; `Optional(τ)` shares `τ`'s sentinel storage, so the
            // buffer carries the null text without a type change.
            // And the other direction, `&τ? ← τ`: the link's SLOT is what a write
            // through it has to fit, and whether that slot may be absent is `@FR-N-Store`'s
            // question, asked where the value lands, not a RETYPE of the link.  Both sides
            // peel, so `&integer? = 7` and `&integer? = null` are admitted exactly as
            // `x: integer? = 7` and `= null` are on the slot itself; unpeeled, the write
            // through a nullable link was refused as *"cannot change type from `&integer?`
            // to `integer`"*, which is @FR-B-Ref-Intro's `&τ` for every τ not holding.
            // loft#1616 — and a bare `null` into the hidden work buffer a `text?` local was
            // promoted to (`a: text? = null; return a ?? "d"`).  `@FR-N-Shape`: the `?` is a
            // marker over τ's own storage and never selects a road, so the nullable local takes
            // the same promotion as its dense twin and its null is the null text in the same
            // slot.  An author's `&text`, and a buffer promoted from a non-null `text`, keep
            // `@FR-N-Store`'s refusal (`fn g(s: &text) { s = null; }`).
            // `@C182`, C18 step 5b — and a re-point to a field that links a tagged record
            // (`slot = &slot.left`, the field spelled `__nullable<S>`): the place holds an `S?`,
            // which is what a `&S?` or `&S` link names.
            if let Type::RefVar(in_tp) = var_tp.base()
                && let Type::Reference(s_d, _) = in_tp.base()
                && data.nullable_struct_payload(type_def.base()) == Some(*s_d)
            {
                return self.is_new(var_nr);
            }
            if let Type::RefVar(in_tp) = var_tp
                && (in_tp.is_equal(type_def.base())
                    || in_tp.base().is_equal(type_def.base())
                    || (matches!(**in_tp, Type::Optional(_)) && matches!(type_def, Type::Null))
                    || (self.is_nullable_text_buffer(var_nr)
                        && matches!(in_tp.base(), Type::Text(_))
                        && matches!(type_def.base(), Type::Null)))
            {
                return self.is_new(var_nr);
            }
            // annotated LHS struct-enum accepts a variant of
            // that enum as RHS.  `let k: Kind = Alpha { x: 1 };` is
            // idiomatic — the struct-literal constructor types the
            // variant as `Reference(variant_d, _)`, but the parent
            // relationship (`def(variant_d).parent == enum_d`)
            // proves subtype compatibility with `Enum(enum_d, true, _)`.
            // loft#1065 — through `base()`, so a NULLABLE struct-enum accepts a variant
            // too.  `s: Shape? = Shape::Circle { r: 7 }` was refused ("cannot change type
            // from Shape? to Circle") while the bare `Shape` beside it was accepted, and
            // a no-payload `Shape::Dot` was accepted either way — because only a variant
            // carrying a RECORD arrives typed as its own `Reference`.  Whether the slot
            // may be absent says nothing about which variants it can hold.
            // loft#1292 — through `RefVar` for the same reason loft#1065 went through
            // `base()`: whether the slot is a live LINK to its source says nothing about
            // which variants it can hold.  `fn f(x: &Shape) { x = Circle { r: 9 }; }` is the
            // write-back `&` exists for, and it was refused ("cannot change type from &Shape
            // to Circle") while the emitter already had an arm for it.
            let lhs_shape = match var_tp {
                Type::RefVar(inner) => inner.base(),
                other => other.base(),
            };
            // Through the RIGHT side's `?` too: a branch joining `null` with a variant is that
            // variant, optional (`@FR-N-Join`), and whether it may be absent says no
            // more about which enum it belongs to than the left side's `?` did.  A non-null
            // destination is still told by `(N-Store)` at the store.
            if let (Type::Enum(parent_d, true, _), Type::Reference(rhs_d, _)) =
                (lhs_shape, type_def.base())
                && data.def(*rhs_d).parent == *parent_d
            {
                return self.is_new(var_nr);
            }
            // @PLN25 (N-Decl / DN6) — a `null` ↔ non-null transition that reaches here is
            // the NULLABILITY case, not a generic type mismatch.  A declared full-width
            // local and every inferred join are answered at the assignment seam before this
            // (`@FR-N-Store` warns, `@FR-N-Join` widens); what is left is the join that has
            // no `τ?` of its own — an inferred NARROW integer meeting `null`.  Name the real
            // fix (`τ?`) and NEVER suggest `as` — `x as integer` would LAUNDER the null into
            // the non-null slot (the DN5 hole).  DN1-gated so gate-OFF stays byte-identical:
            // gate-OFF the bare `null` is coerced to the scalar sentinel before here, so
            // `Type::Null` never reaches `change_var` and this branch is unreachable.
            let is_null_scalar = |t: &Type| {
                matches!(
                    t,
                    Type::Integer(_)
                        | Type::Text(_)
                        | Type::Boolean
                        | Type::Float
                        | Type::Single
                        | Type::Character
                )
            };
            // The same transition for a HEAP type — a struct, a vector, a keyed collection —
            // whose `τ?` is as declarable as a scalar's (`(N-Opt)`, `data::has_null`).  It was
            // refused as a TYPE CHANGE instead, *"cannot change type from P to null; use a new
            // variable name or cast with 'as'"*, naming two cures that do not work and not the
            // one that does.  Kept apart from the scalar sentence so that wording stays as it is.
            let is_null_heap = |t: &Type| {
                !is_null_scalar(t)
                    && crate::data::has_null(t)
                    && !matches!(
                        t,
                        Type::Null
                            | Type::Void
                            | Type::Never
                            | Type::Unknown(_)
                            | Type::Optional(_)
                            | Type::RefVar(_)
                    )
            };
            let heap_mix = crate::keys::pln25_dn1_enabled()
                && ((is_null_heap(var_tp) && matches!(type_def, Type::Null))
                    || (matches!(var_tp, Type::Null) && is_null_heap(type_def)));
            let nullable_mix = crate::keys::pln25_dn1_enabled()
                && ((is_null_scalar(var_tp) && matches!(type_def, Type::Null))
                    || (matches!(var_tp, Type::Null) && is_null_scalar(type_def)));
            if heap_mix {
                let heap = if is_null_heap(var_tp) {
                    var_tp
                } else {
                    type_def
                };
                let heap_name = heap.source_name(data);
                diagnostic!(
                    lexer,
                    Level::Error,
                    "Variable '{}' cannot hold both `null` and the non-null type `{}` — declare it `{}?` to allow null",
                    self.name(var_nr),
                    heap_name,
                    heap_name
                );
            } else if nullable_mix {
                let scalar = if is_null_scalar(var_tp) {
                    var_tp
                } else {
                    type_def
                };
                let scalar_name = scalar.source_name(data);
                diagnostic!(
                    lexer,
                    Level::Error,
                    "Variable '{}' cannot hold both `null` and the non-null scalar type `{}` — declare it `{}?` to allow null (do NOT cast with `as`: `null as {}` would store null into a non-null slot)",
                    self.name(var_nr),
                    scalar_name,
                    scalar_name,
                    scalar_name
                );
            } else {
                self.reject_retype(var_nr, type_def, data, lexer);
            }
        }
        self.trace_type_change(var_nr, type_def, "change_var_type");
        // Refining the generic `Reference(0, …)` placeholder ("some record, shape not known
        // yet") keeps the borrows already recorded on it: they say which store the variable
        // lives in, and learning its SHAPE changes nothing about that.  Replaced wholesale, an
        // element slot `unique_elm_var` had tied to its container lost the tie when the literal
        // built into it named its type, and the empty dep list then read as "owns no store"
        // (`@FR-O-Proxy`), so a fresh backing was minted and the element's contents went there:
        // after a `.map` over one inline `vector<vector<integer>>` literal, the next such
        // literal's first element read EMPTY, silently, on both backends.
        let placeholder_deps = match self.variables[var_nr as usize].type_def.base() {
            Type::Reference(0, deps) if !deps.is_empty() => Some(Type::Reference(0, deps.clone())),
            _ => None,
        };
        self.variables[var_nr as usize].type_def = type_def.clone();
        if let Some(old) = placeholder_deps {
            self.depend_all(var_nr, &old);
        }
        true
    }

    /// May a value of type `got` be stored into a slot DECLARED `want` without that
    /// counting as a type change?
    ///
    /// This is @PLN25 `(N-Decl)` — "`Optional(τ)` and `τ` share sentinel storage, so
    /// storing a non-null `τ` into a nullable `τ?` slot is NOT a type change" — written so
    /// it can be asked about a nested position instead of only the top one.  A tuple is
    /// checked element by element, so `(text?, integer)` admits `(text, integer)` for the
    /// same reason `text?` admits `text` (loft#1034), and recursively for a tuple inside a
    /// tuple.
    ///
    /// Deliberately asymmetric: it widens `τ → τ?` and never the reverse, so the
    /// `(N-Store)` direction — a non-null slot fed something nullable — keeps rejecting.
    /// The element types of a tuple in either home — the stack tuple, or the synthetic
    /// `__tuple<…>` record a heap-carrying one is boxed into — read through any `?` it arrived
    /// with.  `None` for a type that is no tuple.
    ///
    /// `@FR-T-Absent` — an absent tuple is spelled `Optional` around whichever home the value
    /// lives in, and a site that resolved only one of them refused the other for a reason that
    /// has nothing to do with the question it was asking (`D-tup-10`).
    fn absent_tuple_elems(t: &Type, data: &Data) -> Option<Vec<Type>> {
        match t.base() {
            Type::Tuple(elems) => Some(elems.clone()),
            Type::Reference(d, _) if data.def(*d).name().starts_with("__tuple<") => Some(
                data.def(*d)
                    .attributes()
                    .iter()
                    .map(|a| a.typedef.clone())
                    .collect(),
            ),
            _ => None,
        }
    }

    pub(crate) fn decl_accepts(want: &Type, got: &Type) -> bool {
        if want.is_equal(got) {
            return true;
        }
        match (want, got) {
            (Type::Tuple(w), Type::Tuple(g)) => {
                w.len() == g.len()
                    && w.iter()
                        .zip(g.iter())
                        .all(|(a, b)| Self::decl_accepts(a, b))
            }
            // `@FR-T-Absent` — the two spellings of one notion meeting: a tuple that ARRIVES
            // absent (`v[i]` by a variable index) carries the in-flight `Optional(Tuple)`, and
            // the DECLARED form of that same value is the member-nullable tuple the rule names,
            // `optional((τ₁, …, τₙ)) ≡ (τ₁?, …, τₙ?)`.  So the slot admits it exactly when every
            // member admits its own `τᵢ?` — which keeps `(N-Store)` rejecting a member declared
            // non-null, element by element, and is why this asks `decl_accepts` again rather
            // than testing the shapes here (`D-tup-10`).
            (Type::Tuple(w), Type::Optional(inner)) => match inner.as_ref() {
                Type::Tuple(g) => {
                    w.len() == g.len()
                        && w.iter()
                            .zip(g.iter())
                            .all(|(a, b)| Self::decl_accepts(a, &Type::optional(b.clone())))
                }
                _ => false,
            },
            // The scalar rule, unchanged: a `τ?` slot takes a non-null `τ` or a bare null.
            (Type::Optional(inner), _) => inner.is_equal(got.base()) || matches!(got, Type::Null),
            _ => false,
        }
    }

    /// Report a rejected re-type of `var_nr`, choosing the advice by WHICH property
    /// of the type changed.
    ///
    /// A `τ` → `τ?` rejection is about nullability, and none of the cures the general
    /// message names get a user out of it: `as τ` is refused by the cast checker for
    /// exactly the reason the store was refused (the value may be null), `as τ?` lands
    /// back on this same rejection, and a fresh variable name only moves the store one
    /// line down. What works is discharging the null at the value — `?` for the type's
    /// default, or `?? <default>` — or widening the variable to `τ?`, and the general
    /// message mentions neither, so following it went in a circle (loft#859).
    ///
    /// Only the ADVICE half differs. The diagnosis — "cannot change type from τ to τ?"
    /// — is right as it stands and stays word for word, so the two messages remain one
    /// diagnostic to anyone reading, grepping or testing for it.
    ///
    /// Everything else keeps the general message: for a genuine type change (`sorted<…>`
    /// → `T`) `as` is the right instrument, which is what it was written for.
    pub(crate) fn reject_retype(
        &self,
        var_nr: u16,
        type_def: &Type,
        data: &Data,
        lexer: &mut Lexer,
    ) {
        let var_tp = &self.variables[var_nr as usize].type_def;
        // `Never` is the POISON an already-reported expression leaves behind, not
        // a type the author wrote — there is no source spelling for it, so "cannot change
        // type from integer to never; use a new variable name or cast with 'as'" advertises
        // a cure (`as never`) that cannot be written and buries the root error under it.
        // `y: integer = qqq` earned both lines; only the first one is the author's
        // (loft#934).
        if matches!(type_def, Type::Never) || matches!(var_tp, Type::Never) {
            return;
        }
        let widened_to_nullable = matches!(type_def, Type::Optional(_))
            && !matches!(var_tp, Type::Optional(_))
            && var_tp.is_equal(type_def.base());
        if widened_to_nullable {
            // The SOURCE spelling, not the schema key: this message names a type back to the
            // author four times, and `name` re-spells a keyed payload (`hash<It,["k"]>` for
            // what they wrote as `hash<It[k]>`).
            let base = var_tp.source_name(data);
            diagnostic!(
                lexer,
                Level::Error,
                "Variable '{}' cannot change type from {} to {}; discharge the null where it is produced: `?` (the type's default) or `?? <default>`, or declare it `{}?` to let it hold null (do NOT cast with `as`: `as {}` is refused for the same reason this store is, and `as {}?` returns here)",
                self.name(var_nr),
                base,
                type_def.source_name(data),
                base,
                base,
                base
            );
            return;
        }
        // loft#1146 — `single` ← `float` is the one pairing where "use a new variable name"
        // is not merely incomplete but WRONG: the name is not the problem, and a second
        // variable earns the same rejection.  What a bare `1.5` is missing is the `f`
        // suffix, which `LOFT.md` calls the first cure and names three times — so the
        // refusal knew the answer and offered the other one.  Only the ADVICE half differs,
        // for the same reason the nullable arm above gives: the diagnosis stays word for
        // word, so the three messages remain one diagnostic to anyone grepping for it.
        if matches!(var_tp, Type::Single) && matches!(type_def, Type::Float) {
            diagnostic!(
                lexer,
                Level::Error,
                "Variable '{}' cannot change type from single to float; a bare decimal literal is `float` — write it with the `f` suffix (`1.5f`), or cast the value with `as single`",
                self.name(var_nr)
            );
            return;
        }
        // A DECLARED scalar keeps its type (`@FR-N-Decl`), so "a new variable name" is no cure
        // there — the author asked for this type — and the cast that is one is spelled out,
        // as the author would write it (`as u8`, not the unparseable `as integer(0, 255)`).
        // The diagnosis half stays word for word, for the reason the arms above give.
        if self.annotated.contains(&var_nr)
            && crate::data::is_scalar(var_tp)
            && crate::data::is_scalar(type_def)
        {
            let declared = data.written_type_name(var_tp);
            diagnostic!(
                lexer,
                Level::Error,
                "Variable '{}' cannot change type from {} to {}; it is declared `{declared}` — cast the value with `as {declared}`",
                self.name(var_nr),
                declared,
                data.written_type_name(type_def)
            );
            return;
        }
        let cure = data.fewer_parameters_cure(type_def, var_tp);
        if !cure.is_empty() {
            diagnostic!(
                lexer,
                Level::Error,
                "Variable '{}' cannot change type from {} to {}{cure}",
                self.name(var_nr),
                data.written_type_name(var_tp),
                data.written_type_name(type_def)
            );
            return;
        }
        diagnostic!(
            lexer,
            Level::Error,
            "Variable '{}' cannot change type from {} to {}; use a new variable name or cast with 'as'",
            self.name(var_nr),
            data.written_type_name(var_tp),
            data.written_type_name(type_def)
        );
    }

    fn is_new(&self, var_nr: u16) -> bool {
        self.variables[var_nr as usize].uses == 0
    }

    pub fn become_argument(&mut self, var_nr: u16) {
        self.variables[var_nr as usize].argument = true;
        self.variables[var_nr as usize].defined = true;
        self.variables[var_nr as usize].stack_allocated = true;
    }

    /// No variable is a parameter: what a function made of a part of this one's body starts from.
    pub fn no_arguments(&mut self) {
        for v in &mut self.variables {
            if v.argument {
                v.argument = false;
                v.stack_allocated = false;
            }
        }
    }

    /// @PLN104 — renumber a FRAME variable `from` → `to` through every variable's
    /// TYPEDEF deps (frame space).  The variable-table companion to the IR walker
    /// (`Parser::renumber_frame_var`) and `swap_variables`: a var swap must move the
    /// deps a typedef holds on OTHER vars too, or the type table desyncs.
    pub fn renumber_frame_in_types(&mut self, from: u16, to: u16) {
        for v in &mut self.variables {
            v.type_def.renumber_frame_deps(from, to);
        }
    }

    /// @PLN104 — swap variable slots `a` and `b`, updating EVERY index-keyed table
    /// that references them (the variable-numbering namespace is a shared medium).
    /// Relocates a late-promoted text retbuf (minted after an inherited body local,
    /// so its variable index exceeds its attribute index) into the slot matching its
    /// attribute index — the `a == v` the returned-type dep needs (loft-lang/loft#568).
    /// SCOPE-keyed tables (`loop_scopes`, `loop_seq_ranges`, `scope_origins`) are left
    /// alone — they key on scope numbers, not variable numbers.  The CALLER must
    /// renumber the IR body and the typedef deps in tandem (`renumber_frame_var` +
    /// `renumber_frame_in_types`), or the code and the table desync.
    pub fn swap_variables(&mut self, a: u16, b: u16) {
        self.variables.swap(a as usize, b as usize);
        // name → index: the two names now resolve to the swapped slots.
        let na = self.variables[a as usize].name.clone();
        let nb = self.variables[b as usize].name.clone();
        self.rebind_own_name(&na, a);
        self.rebind_own_name(&nb, b);
        swap_in_bset(&mut self.work_texts, a, b);
        swap_in_bset(&mut self.work_refs, a, b);
        swap_in_bset(&mut self.work_buffer_refs, a, b);
        swap_in_bset(&mut self.arm_consumed, a, b);
        swap_in_bset(&mut self.inline_ref_vars, a, b);
        swap_in_hset(&mut self.annotated, a, b);
        swap_map_indices(&mut self.closure_var_map, a, b);
        // Only the KEY is a variable here; the value is a definition.
        self.fn_lambda_map = std::mem::take(&mut self.fn_lambda_map)
            .into_iter()
            .map(|(k, l)| {
                (
                    if k == a {
                        b
                    } else if k == b {
                        a
                    } else {
                        k
                    },
                    l,
                )
            })
            .collect();
        swap_map_indices(&mut self.rebind_orig, a, b);
        swap_map_indices(&mut self.owner_witness, a, b);
    }

    /// Give variable `v` a new number at the end of the table and answer it.  Its old number
    /// goes to a variable nothing names ([`MOVED_LABEL`]), which no backend writes.  The
    /// CALLER renumbers the IR and the types' deps (`Parser::past_arguments`).
    pub fn move_to_end(&mut self, v: u16, lexer: &mut Lexer) -> u16 {
        let name = format!("{MOVED_LABEL}{}", self.count());
        let new = self.new_var(VarName::made(&name), &Type::Boolean, lexer);
        self.swap_variables(v, new);
        for c in &mut self.work_claims {
            if *c == v {
                *c = new;
            }
        }
        new
    }

    /// Is `v` the number a variable moved away from ([`Self::move_to_end`])?
    #[must_use]
    pub fn is_moved_from(&self, v: u16) -> bool {
        self.made(v) && self.label(v).starts_with(MOVED_LABEL)
    }

    /// Drop a var from the argument set — used to retire the
    /// signature-time `__retbuf` placeholder when `ref_return` promotes a
    /// real local into the buffer role (the promoted local takes the
    /// placeholder's attribute; `arguments()` then yields the promoted var
    /// in the same last position by number order).
    pub fn retire_argument(&mut self, var_nr: u16) {
        self.variables[var_nr as usize].argument = false;
    }

    /// Take back [`Self::become_argument`]: the variable is a local again, with the two other
    /// flags that call sets restored to what they held before it.
    pub fn undo_become_argument(&mut self, var_nr: u16, defined: bool, stack_allocated: bool) {
        let var = &mut self.variables[var_nr as usize];
        var.argument = false;
        var.defined = defined;
        var.stack_allocated = stack_allocated;
    }

    /// The record a whole-value bind `v = src` COPIES (`@FR-B-Copy`), or `None` where it copies
    /// no whole record.  The one question both emitters' record-copy arms and their ownership
    /// screens ask, so the copy and the free that owns it cannot disagree.
    ///
    /// The copy it answers is of the VALUE, and the value may be absent whatever the two are
    /// typed (`@FR-N-Store`, `@FR-N-Road`): a source typed non-null can hold `nullref` — a keyed
    /// miss or an element overrun answers it (`DbRef::or_null`, @FR-L-Null), and a `null` handed
    /// to a dense record parameter is held by it.  `OpCopyRecord` from `nullref` reads nothing
    /// and would leave the destination holding the record allocated for it, emptiness standing
    /// in for absence, so both emitters TEST the source and bind an absent one as the null it
    /// is; the `?` is a compile-time marker and does not select the copy.
    ///
    /// A `&S` source reads as its `S` (`@FR-C-Ref`), so `v = e` with `e = &z` copies `z`'s
    /// record — but only into a destination that OWNS what it holds.  `@FR-O-Proxy` asks copy:
    /// an empty dep list on `v` is the parser's verdict that `v` is an owner (a user's `y = e`
    /// peels to one, `binding.md` D-bind-52), while a compiler view of the link — a tuple
    /// unbox's `__ref_N = t`, which keeps `["t"]` — is an alias that frees nothing, and a copy
    /// into it is a store nobody releases.
    ///
    /// A `??` hoist or a payload binding the parser mints as a VIEW
    /// ([`Self::is_overwritten_view`]) copies nothing either, for the same reason: it releases
    /// nothing, so `__ncc_N = s` copied on `--native` into a store nobody freed while the
    /// interpreter bound the view (loft#1752).  A destination that must be independent of such
    /// a hoist gets its copy where it binds the hoist (`Scopes::arm_bind`).
    ///
    /// A destination declared as a DIFFERENT record than its source copies nothing either
    /// (`Data::copies_as`): the bind a variant cast's hoisted `__ncc` temp receives
    /// (`__ncc: Circle = t`, `t: Shape`) is the compiler's view of the operand.  The interpreter
    /// asked that half at its arm and native did not, so native deep-copied into the view and
    /// nothing freed the copy — one record per hit of `(t as Circle?) ?? d`.
    #[must_use]
    pub fn record_copy_source(&self, data: &Data, v: u16, src: u16) -> Option<u32> {
        if self.is_overwritten_view(v) {
            return None;
        }
        let src_tp = self.tp(src);
        let src_d = if matches!(src_tp.base(), Type::RefVar(_)) || self.is_loop_step_view(src) {
            // @FR-O-Proxy asks copy — a destination with deps views the link or loop step
            // (`@FR-I-Item`); only an owner copies.
            if !self.tp(v).depend().is_empty() {
                return None;
            }
            src_tp.peel_link().heap_def_nr()?
        } else {
            src_tp.heap_def_nr()?
        };
        match self.tp(v).base().heap_def_nr() {
            Some(dst_d) if !data.copies_as(dst_d, src_d) => None,
            _ => Some(src_d),
        }
    }

    /// `var_nr` stops being a parameter: the definition dropped the attribute it received
    /// (`value_record::rewrite_program` removing a return buffer the function no longer
    /// writes).  It stays in the table as a local nothing mentions.
    pub fn drop_argument(&mut self, var_nr: u16) {
        self.variables[var_nr as usize].argument = false;
    }

    pub fn is_argument(&self, var_nr: u16) -> bool {
        (var_nr as usize) < self.variables.len() && self.variables[var_nr as usize].argument
    }

    /// `@FR-B-Ref-Write` × `@FR-O-Owner` — does a whole write through the `&` variable `var`
    /// replace a place that OWNS its store, so the store it displaces is released?  A `&`
    /// parameter names its caller's place, which owns.  A local link writes the variable it
    /// names (`B-OutOfLine`), and only an owner's store is its to release: a link whose every
    /// target borrows — a view (`v = h.next; c = &v`) — leaves the store it showed with its
    /// owner.  A by-value parameter is never linked whole (`@FR-B-Ref-Source`).  Every
    /// backend's write-back asks this.
    #[must_use]
    pub fn link_target_owns(&self, var: u16) -> bool {
        if self.is_argument(var) {
            return true;
        }
        let Type::RefVar(inner) = self.tp(var).base() else {
            return true;
        };
        let deps = inner.depend();
        deps.is_empty()
            || deps.iter().any(|&d| {
                // @FR-O-Proxy asks free — does the place the link names own the store a
                // write through the link displaces?
                matches!(self.tp(d).base(), Type::RefVar(_))
                    || (!self.is_argument(d) && self.proxy_says_owned(d))
            })
    }

    /// The variables `v` LINKS to: a `g = &e` local's type is a `RefVar` whose deps name its
    /// target, and a link to a link follows through.  Empty for a variable that is no link.
    #[must_use]
    pub fn link_targets(&self, v: u16) -> Vec<u16> {
        let mut out: Vec<u16> = Vec::new();
        let mut todo = vec![v];
        while let Some(x) = todo.pop() {
            if x >= self.count() || !matches!(self.tp(x).base(), Type::RefVar(_)) {
                continue;
            }
            for d in self.tp(x).depend() {
                if d != v && !out.contains(&d) {
                    out.push(d);
                    todo.push(d);
                }
            }
        }
        out
    }

    /// `@FR-B-Ref-Write` — does a whole write through the link `v` release the store it
    /// displaces?  Only where the place the link names OWNS the store (`link_target_owns`: a
    /// view behind the link borrows).  Asked by all three writers, so they agree
    /// (`@FR-O-NoDiverge`).  A link never reaches a by-value parameter whole
    /// (`@FR-B-Ref-Source`).
    #[must_use]
    pub fn link_write_releases(&self, v: u16) -> bool {
        self.link_target_owns(v)
    }

    /// The variables that may VIEW a store `root` lives in — every variable a read of which
    /// can see a write through `root`, or be moved by a growth of it.
    ///
    /// A rewrite that reorders a write through `root` against a read asks this, and it has two
    /// such readers: `(R-InPlaceLiteral)`'s staging, which writes a literal's fields into a
    /// place before its later fields are read, and `(R-ElemFirst)`'s window, which grows a
    /// collection before the statements that follow read it.  Two shapes hold such a view:
    ///
    /// - a local whose deps CLOSE over a store `root` lives in — through any number of views,
    ///   so a loop variable (`p` → the iterated copy → `v`) counts as well as a direct `p = v[0]`,
    ///   and through the deps of EVERY bind it had on this pass, not only the last
    ///   ([`Variable::viewed`]): after `p = v[0]; if c { p = w[0]; }` it may view either;
    /// - where one of those stores is a CALLER's, every heap-typed parameter, and the locals
    ///   that view one.  A caller may pass an element in beside its container
    ///   (`sw(v, v[0])`), and nothing in this frame can tell.
    ///
    /// It is an upper bound on purpose.  A variable that is left out costs the VALUE (the read
    /// sees the written or moved place), while one that is included costs its reader a stack
    /// temp or a declined rewrite.  A local that owns its store (its deps are empty) and is not
    /// a parameter is never in the set.  Neither is a `text`, which a bind copies (`B-Copy`).
    /// A user assignment to `var_nr` has finished on pass 2: remember the deps it ended with
    /// ([`Variable::viewed`]), which a later rebind on one path only leaves live on the other.
    pub fn note_bind(&mut self, var_nr: u16) {
        let Some(v) = self.variables.get_mut(var_nr as usize) else {
            return;
        };
        for d in v.type_def.depend() {
            if d != u16::MAX && !v.viewed.contains(&d) {
                v.viewed.push(d);
            }
        }
    }

    #[must_use]
    pub fn store_viewers(&self, root: u16) -> HashSet<u16> {
        self.viewers_of(root, true)
    }

    /// `@FR-R-Rebind`, `@FR-F-ParamValue` — the variables that may read parameter `p`'s record
    /// when a caller hands that record in as the return buffer: `p`, its store viewers, and a
    /// shadow of `p` (`__tp_<name>`) with its viewers.  A value-struct shadow is a copy while
    /// the scope pass runs, but `opt::param_value_copy` drops the copy where no call can write
    /// a store, and from then on its reads are reads of `p`'s record — of the buffer itself.
    /// The parser stages these reads (`rebind_safe_literal`) and the scope pass declines a
    /// site whose literal leaves one unstaged (`rebind_place`): both ask this one set.
    #[must_use]
    pub fn param_record_readers(&self, p: u16) -> HashSet<u16> {
        let mut readers = self.store_viewers(p);
        readers.insert(p);
        for v in 0..self.count() {
            if self.variables[v as usize].promoted_from == p {
                readers.insert(v);
                readers.extend(self.store_viewers(v));
            }
        }
        readers
    }

    /// [`Self::store_viewers`] for a pass that runs AFTER the scope pass (`(R-Rebind)`): by the
    /// deps the variables carry now, without [`Variable::viewed`].  Those are the parse's view
    /// of each bind, and the scope pass has since materialised every view it had to — a call
    /// answering `Doc["d"]` delivers a copy into its buffer (`materialized_view_return`), so the
    /// local it binds owns that copy.  Counted, they declined zttext's `delete_op` rebind
    /// (`do_d = delete_range(d, 0, 0)`) for a view no run can have.  A bind that does leave a
    /// view is the caller's own check (`rebind_place`: "a binding of the local views a place").
    #[must_use]
    pub fn store_viewers_now(&self, root: u16) -> HashSet<u16> {
        self.viewers_of(root, false)
    }

    fn viewers_of(&self, root: u16, earlier_binds: bool) -> HashSet<u16> {
        let closure = |start: u16| -> HashSet<u16> {
            let mut seen: HashSet<u16> = HashSet::new();
            let mut stack = vec![start];
            while let Some(v) = stack.pop() {
                // The current deps and every earlier bind's (`Variable::viewed`): a rebind on
                // one path leaves the other path's view live at the read.
                let earlier = self
                    .variables
                    .get(v as usize)
                    .filter(|_| earlier_binds)
                    .map_or(&[][..], |x| &x.viewed[..]);
                for d in self
                    .tp(v)
                    .depend()
                    .into_iter()
                    .chain(earlier.iter().copied())
                {
                    if d < self.count() && seen.insert(d) {
                        stack.push(d);
                    }
                }
            }
            seen
        };
        let mut roots = closure(root);
        roots.insert(root);
        let from_caller = roots.iter().any(|r| self.is_argument(*r));
        let foreign: HashSet<u16> = if from_caller {
            (0..self.count())
                .filter(|w| *w != root && self.is_argument(*w) && self.tp(*w).heap_dep().is_some())
                .collect()
        } else {
            HashSet::new()
        };
        (0..self.count())
            .filter(|&w| w != root)
            .filter(|&w| {
                foreign.contains(&w)
                    || closure(w)
                        .iter()
                        .any(|d| roots.contains(d) || foreign.contains(d))
            })
            .collect()
    }

    /// Mark `var_nr` binding-const (`const` PREFIX): its slot is write-once.
    pub fn set_const_binding(&mut self, var_nr: u16) {
        self.variables[var_nr as usize].const_binding = true;
    }

    /// Whether `var_nr` is binding-const — a rebind (`=`) is rejected, but the
    /// value it holds stays mutable.
    pub fn is_const_binding(&self, var_nr: u16) -> bool {
        (var_nr as usize) < self.variables.len() && self.variables[var_nr as usize].const_binding
    }

    /// `@FR-I-LoopWord` — mark `var_nr` as the local behind a loop word the program read.
    pub fn mark_loop_word(&mut self, var_nr: u16) {
        if let Some(var) = self.variables.get_mut(var_nr as usize) {
            var.loop_word = true;
        }
    }

    /// `@FR-I-LoopWord` — is `var_nr` the local behind a loop word (read, never written)?
    pub fn is_loop_word(&self, var_nr: u16) -> bool {
        self.variables
            .get(var_nr as usize)
            .is_some_and(|v| v.loop_word)
    }

    /// Mark `var_nr` value-const (`const` before the TYPE): the value is a
    /// read-only borrow — mutation through this name is rejected.
    #[track_caller]
    pub fn set_value_const(&mut self, var_nr: u16) {
        self.trace_flag("value_const", var_nr);
        self.variables[var_nr as usize].value_const = true;
    }

    /// Whether `var_nr` is value-const — every mutation THROUGH it (`+=`, element,
    /// field, nested) is rejected; a rebind (`=`) that re-points the slot is allowed.
    pub fn is_value_const(&self, var_nr: u16) -> bool {
        (var_nr as usize) < self.variables.len() && self.variables[var_nr as usize].value_const
    }

    /// @PLN157 § V-g — mark `var_nr` as a read-only local bound from a borrowing call whose
    /// copy is elided: it keeps its dep (a view) and both backends deliver the call's
    /// result to it directly.  Decided once, in `scopes::scan_set`
    /// (`use_analysis::view_elision_bind`), so the strip and the two copy arms name the
    /// same binds.
    pub fn mark_view_elided(&mut self, var_nr: u16) {
        self.variables[var_nr as usize].view_elided = true;
    }

    /// `@FR-H-RefHome` — see the field's own doc.
    pub fn mark_ref_home(&mut self, var_nr: u16) {
        self.variables[var_nr as usize].ref_home = true;
    }

    #[must_use]
    pub fn is_ref_home(&self, var_nr: u16) -> bool {
        (var_nr as usize) < self.variables.len() && self.variables[var_nr as usize].ref_home
    }

    /// `@FR-H-RefHome` — does any variable of this function hold a moved-out home?
    #[must_use]
    pub fn has_ref_home(&self) -> bool {
        self.variables.iter().any(|v| v.ref_home)
    }

    /// `@FR-H-RefHome` — see the field's own doc.
    pub fn add_ref_evacuation(&mut self, holder: u16, fld: u16, owner: u16, tp: u16) {
        let e = [holder, fld, owner, tp];
        if !self.ref_evacuations.contains(&e) {
            self.ref_evacuations.push(e);
        }
    }

    #[must_use]
    pub fn ref_evacuations(&self) -> &[[u16; 4]] {
        &self.ref_evacuations
    }

    /// `@FR-H-RefHome` — see the field's own doc.
    pub fn mark_ref_named(&mut self, var_nr: u16) {
        if !self.ref_named.contains(&var_nr) {
            self.ref_named.push(var_nr);
        }
    }

    /// Does a stored reference name a record of `var_nr`'s store (`ref_named`), or has
    /// its store moved out as a home (`ref_home`)?
    #[must_use]
    pub fn is_ref_named(&self, var_nr: u16) -> bool {
        self.ref_named.contains(&var_nr) || self.is_ref_home(var_nr)
    }

    /// `@FR-H-RefHome` — see the field's own doc.
    pub fn mark_place_buffer(&mut self, var_nr: u16) {
        self.variables[var_nr as usize].place_buffer = true;
    }

    #[must_use]
    pub fn is_place_buffer(&self, var_nr: u16) -> bool {
        (var_nr as usize) < self.variables.len() && self.variables[var_nr as usize].place_buffer
    }

    /// Mark `var_nr` as a hidden return buffer minted at its first use — see the
    /// field's own doc (`@FR-O-LazyBuffer`).
    pub fn mark_lazy_buffer(&mut self, var_nr: u16) {
        self.variables[var_nr as usize].lazy_buffer = true;
    }

    /// Mark `var_nr`'s one bind after its `if` pre-init as its first — see the field's own
    /// doc (`@FR-O-Move`).
    pub fn mark_deferred_first_bind(&mut self, var_nr: u16) {
        self.variables[var_nr as usize].deferred_first_bind = true;
    }

    /// Whether `var_nr`'s bind after its `if` pre-init is its first — see
    /// [`Self::mark_deferred_first_bind`].
    #[must_use]
    pub fn is_deferred_first_bind(&self, var_nr: u16) -> bool {
        (var_nr as usize) < self.variables.len()
            && self.variables[var_nr as usize].deferred_first_bind
    }

    /// Whether `var_nr`'s entry null-init is the sentinel and its store is minted at its
    /// first use — see [`Self::mark_lazy_buffer`].
    #[must_use]
    pub fn is_lazy_buffer(&self, var_nr: u16) -> bool {
        (var_nr as usize) < self.variables.len() && self.variables[var_nr as usize].lazy_buffer
    }

    /// Mark text loop variable `var_nr` as a view of its element
    /// ([`Self::is_text_view`]).
    pub fn mark_text_view(&mut self, var_nr: u16) {
        self.variables[var_nr as usize].text_view = true;
    }

    /// Whether `var_nr` is a text loop variable that borrows its element.
    #[must_use]
    pub fn is_text_view(&self, var_nr: u16) -> bool {
        (var_nr as usize) < self.variables.len() && self.variables[var_nr as usize].text_view
    }

    /// Does `var_nr`'s frame slot hold a 16-byte `Str` — a `text` parameter, or a text view
    /// — rather than a 24-byte `String`?  The one question every reader of a text
    /// slot's LAYOUT asks; `is_argument` alone answered it until a local could be a view.
    #[must_use]
    pub fn holds_str(&self, var_nr: u16) -> bool {
        self.is_argument(var_nr) || self.is_text_view(var_nr)
    }

    /// Whether `var_nr`'s copy from its borrowing call is elided — see
    /// [`Self::mark_view_elided`].
    #[must_use]
    pub fn is_view_elided(&self, var_nr: u16) -> bool {
        (var_nr as usize) < self.variables.len() && self.variables[var_nr as usize].view_elided
    }

    /// Mark `var_nr` as bound with an explicit `&` at a struct-typed projection —
    /// the author asked for a live link, not a view loft may quietly copy.
    /// Mark `var_nr` as a `for` loop's iteration SOURCE holder — see the field's own doc.
    pub fn set_iteration_source(&mut self, var_nr: u16) {
        self.variables[var_nr as usize].iteration_source = true;
    }

    /// Does the loop iterate THIS variable, so that its identity is load-bearing?
    #[must_use]
    pub fn is_iteration_source(&self, var_nr: u16) -> bool {
        self.variables[var_nr as usize].iteration_source
    }

    /// Mark `var_nr` as the scratch a keyed walk steps — see the field's own doc.
    pub fn set_walk_scratch(&mut self, var_nr: u16) {
        self.variables[var_nr as usize].walk_scratch = true;
    }

    #[must_use]
    pub fn is_walk_scratch(&self, var_nr: u16) -> bool {
        self.variables[var_nr as usize].walk_scratch
    }

    /// `@FR-I-Replace`, `@FR-I-Item` — `var_nr` is a walk's hold on its collection: the local
    /// a `for` (or a comprehension) binds its source to before the first step and reads at
    /// every step — a vector walk's source temp, a held ordered source, a keyed walk's scratch.
    /// It is scoped to the walk, so every way out of the loop (its end, `break`, `return`)
    /// ends the hold, and the collection it holds is its type's deps.  A walk over an ordered
    /// collection named by a local or a pure projection holds no temp: its `OpIterate` and
    /// every `OpStep` take the collection itself.  For a checker; nothing that emits code
    /// reads it.
    pub fn is_walk_hold(&self, var_nr: u16) -> bool {
        let v = &self.variables[var_nr as usize];
        v.iteration_source || v.walk_scratch
    }

    /// `@FR-B-Copy` — did the view walk MATERIALISE `var_nr`: does the copy rule copy its
    /// projection binds (`scopes::view_walk::collect_views_to_materialise`)?  Kept through the
    /// IR cache, so the copy arms both backends lower and the owner witness the scope pass
    /// built read one fact on every run.
    #[must_use]
    pub fn is_materialised(&self, var_nr: u16) -> bool {
        self.materialised_views.contains(&var_nr)
    }

    /// `@FR-B-Copy`, `@FR-L-CapHeap` — does a projection bound into captured local `var_nr`
    /// COPY into a store of its own?  So for a capture the copy rule materialised: the capture
    /// shares the store the local names at the build, so the bind's value cannot be the
    /// container's.  The one answer the interpreter's first-bind and rebind copy arms
    /// (`bind_lowering`), the C writer's `element_copy` and the owner witness's reading of the
    /// bind as a mint (`scopes::witness::witness_set_kind`) all take, so the two backends
    /// and the witness never disagree on what the bind left in the local.
    /// `LOFT_NO_CAPTURED_ELEMENT_COPY=1` answers no everywhere: the bind stays the view the
    /// witness then reads it as.
    #[must_use]
    pub fn copies_captured_projection(&self, var_nr: u16) -> bool {
        self.is_captured(var_nr)
            && self.is_materialised(var_nr)
            && !crate::keys::env_set("LOFT_NO_CAPTURED_ELEMENT_COPY")
    }

    pub fn set_amp_link(&mut self, var_nr: u16) {
        self.variables[var_nr as usize].amp_link = true;
    }

    /// Record that the link `var_nr`, typed `E?`, names a place declared `E`: its index may be
    /// past the end, and the element it names holds no null.
    pub fn set_dense_link(&mut self, var_nr: u16) {
        if !self.dense_links.contains(&var_nr) {
            self.dense_links.push(var_nr);
        }
    }

    #[must_use]
    pub fn is_dense_link(&self, var_nr: u16) -> bool {
        self.dense_links.contains(&var_nr)
    }

    /// Record that work-ref `var_nr` carries a place handed to a `&` parameter
    /// (`Variable::place_argument_link`).
    pub fn set_place_argument_link(&mut self, var_nr: u16) {
        self.variables[var_nr as usize].place_argument_link = true;
    }

    /// Whether work-ref `var_nr` carries a place handed to a `&` parameter: its bind links the
    /// place and copies nothing (`@FR-B-Ref-Lvalue`).
    pub fn is_place_argument_link(&self, var_nr: u16) -> bool {
        (var_nr as usize) < self.variables.len()
            && self.variables[var_nr as usize].place_argument_link
    }

    /// Whether `var_nr` was spelled `&` at a struct-typed projection.  The `&` is
    /// otherwise invisible after parsing: `c = &v[0]` and `c = v[0]` emit the same IR.
    pub fn is_amp_link(&self, var_nr: u16) -> bool {
        (var_nr as usize) < self.variables.len() && self.variables[var_nr as usize].amp_link
    }

    /// Is `var_nr` a `&` the author wrote: to a scalar's place, a record's or a whole collection's?
    pub fn is_written_link(&self, var_nr: u16) -> bool {
        matches!(self.tp(var_nr).base(), Type::RefVar(_))
            || self.is_amp_link(var_nr)
            || self.is_amp_container_link(var_nr)
    }

    /// Record that a `&` names narrow local `var_nr` (see `Variable::linked_narrow`).  A local
    /// whose type is not narrow takes no flag: it links as the 8-byte slot it is.
    pub fn set_linked_narrow(&mut self, var_nr: u16) {
        if (var_nr as usize) < self.variables.len()
            && crate::data::NarrowSlot::of_type(self.tp(var_nr)).is_some()
        {
            self.variables[var_nr as usize].linked_narrow = true;
        }
    }

    /// Record that `var_nr` is a `&text` link to a text field or element (see
    /// `Variable::store_text_link`).
    pub fn set_store_text_link(&mut self, var_nr: u16) {
        if (var_nr as usize) < self.variables.len() {
            self.variables[var_nr as usize].store_text_link = true;
        }
    }

    /// Is `var_nr` a `&text` link to a text field or element (the store kind)?
    #[must_use]
    pub fn is_store_text_link(&self, var_nr: u16) -> bool {
        (var_nr as usize) < self.variables.len() && self.variables[var_nr as usize].store_text_link
    }

    /// The field encoding `var_nr` holds, when it is a linked narrow local — or every narrow
    /// local under `LOFT_LINK_ALL_NARROW=1`, the generation-time switch that makes the whole
    /// corpus exercise the linked shape (@PLN167 A1's instrument).  `None` for every other
    /// variable: the 8-byte slot, read and written as today.
    #[must_use]
    pub fn linked_narrow_slot(&self, var_nr: u16) -> Option<crate::data::NarrowSlot> {
        // @FR-L-Narrow-Linked — the per-variable fact the rule's two shapes are picked by:
        // `Some(kind)` means this local holds the FIELD encoding, so a link can reach it and
        // every reader of its slot owes a decode.
        if (var_nr as usize) >= self.variables.len() {
            return None;
        }
        // The switch stands for "as if a `&` named it", which only a variable the author can
        // write a `&` to can be: a compiler temp (a `??` or `as τ?` lowering's `__ncc_N`,
        // `__dn4_N`) never is, and several lowerings declare their temps on paths of their
        // own, so treating one as linked measures nothing the rule can produce.
        let as_if_linked = link_all_narrow() && !self.is_compiler_generated(var_nr);
        if !self.variables[var_nr as usize].linked_narrow && !as_if_linked {
            return None;
        }
        crate::data::NarrowSlot::of_type(self.tp(var_nr))
    }

    /// Mark `var_nr` as bound with an explicit `&` at a COLLECTION — `d = &cv.data`,
    /// `a = &s.h` — which `(B-Ref-Alias)` makes a live link to the container.
    pub fn set_amp_container_link(&mut self, var_nr: u16) {
        self.variables[var_nr as usize].amp_container_link = true;
    }

    /// Mark `var_nr` as a link to an element of a keyed collection (`e = &h[k]`).
    pub fn set_keyed_link(&mut self, var_nr: u16) {
        self.variables[var_nr as usize].keyed_link = true;
    }

    /// `@FR-Col-Assign` — whether `var_nr` was bound with `&` to an element of a keyed
    /// collection, whose key fields a whole write through it must leave as the key it sits
    /// under.
    pub fn is_keyed_link(&self, var_nr: u16) -> bool {
        (var_nr as usize) < self.variables.len() && self.variables[var_nr as usize].keyed_link
    }

    /// Whether `var_nr` was spelled `&` at a COLLECTION bind.
    ///
    /// The sibling of [`Self::is_amp_link`] and deliberately NOT the same flag, because the
    /// two have different readers: that one is scoped to a struct-typed projection, and the
    /// routes reading it — the whole-record write in `parser/collections.rs`, the re-key
    /// refusal, `(B-Ref-Reshape)`'s refusal — would decline different programs if a
    /// collection bind joined its population.
    ///
    /// The `&` is as invisible here as it is there, and for a sharper reason: `d = &cv.data`
    /// and `d = cv.data` off a BORROWED base emit identical ops AND both alias, so no reader
    /// downstream can tell the live link from the plain view `(B-View)` may quietly copy.
    /// Measured — a plain `c = b.vecf` over a loop variable materialises today, and must keep
    /// doing so, while the `&` link beside it must not (loft#1543).
    pub fn is_amp_container_link(&self, var_nr: u16) -> bool {
        (var_nr as usize) < self.variables.len()
            && self.variables[var_nr as usize].amp_container_link
    }

    /// Whether `var_nr` carries EITHER const axis — used by the guards that apply to
    /// any const binding (`d#lock` unlock, text-arg auto-promotion, dead-store and
    /// UPPER_CASE lints) regardless of which immutability it is.
    pub fn is_const_any(&self, var_nr: u16) -> bool {
        self.is_const_binding(var_nr) || self.is_value_const(var_nr)
    }

    pub fn is_captured(&self, var_nr: u16) -> bool {
        (var_nr as usize) < self.variables.len() && self.variables[var_nr as usize].captured
    }

    /// Mark this variable as a caller-side work-ref
    /// synthesised by `add_defaults` for a callee's hidden return-buffer.
    /// Used by `parse_code`'s preamble null-init loop to ensure these
    /// work-refs receive a `Set(r, Null)` IR regardless of their typedef's
    /// dep list — without it, the slot allocator skips them ("no first_def")
    /// and codegen panics with "Incorrect var __ref_N[65535]".
    /// #319 — add an existing var to the work-ref set so `parse_code`'s
    /// preamble null-init reserves its stack slot.  Used for heap-DbRef
    /// `__ncc_N` temps: their only `Set` lives inside the ncc block (an
    /// operand position the Zone-2 slot scan does not walk), so without a
    /// hoisted `Set(v, Null)` the slot allocator skips them ("no first_def")
    /// and codegen panics with "Incorrect var __ncc_N[65535]".
    pub fn register_work_ref(&mut self, var_nr: u16) {
        self.note_work_ref(var_nr);
    }

    /// Whether `var_nr` is a registered work-ref temporary (a generated
    /// preamble-allocated buffer such as a vector-literal `_vec_N`) — the
    /// discriminator the return-delivery materializer uses to CONSUME an
    /// owned-fresh arm local: a plain param/user var is also deps-empty but
    /// is caller-owned and must never be freed by the arm.
    #[must_use]
    pub fn is_work_ref(&self, var_nr: u16) -> bool {
        self.work_refs.contains(&var_nr)
    }

    /// Mark a var as consumed in-arm by the return-delivery materializer.
    pub fn set_arm_consumed(&mut self, var_nr: u16) {
        self.arm_consumed.insert(var_nr);
    }

    /// Whether the return-delivery materializer consumed this var in-arm.
    #[must_use]
    pub fn is_arm_consumed(&self, var_nr: u16) -> bool {
        self.arm_consumed.contains(&var_nr)
    }

    /// Retire a work-ref the one-buffer binding substituted out of the IR
    /// (`ref_return`'s chain leg): every use now names the return buffer, so the
    /// variable names no storage at all.  Without this the orphan still gets a
    /// `Set(v, Null)` preamble and a scope-exit free; the presence of FREES then
    /// flips the tail-`If` emission into the discarded-statement + `Return(Null)`
    /// shape that returns the null sentinel on native.
    ///
    /// Dropping it from the registry is not the whole retirement, because a
    /// producer other than the bare-call site can have minted it: the `inline ref
    /// copy` projection materialiser marks its ref `inline_ref` as well, and the
    /// null-init for THOSE is inserted from a separate sweep that has already run by
    /// the time a return site substitutes.  `skip_free` is the flag that actually
    /// says "names no storage" — it is what suppresses a free and what tells
    /// `check_ref_leaks` this is a dead declaration rather than a leaked store.
    /// Without it, a `??` over a field reached through a call tripped that assert
    /// under `-C debug-assertions=on` (loft#906): the two parser passes materialise
    /// such a chain at DIFFERENT sites, so pass 2's ref is always the one substituted
    /// out, and it stayed declared, unassigned and unfreed.  The `= null` the earlier
    /// sweep already emitted for it stays behind as a dead store.
    ///
    /// `skip_free` cannot mask a real leak here, and that rests on something the
    /// compiler checks rather than on care: `substitute_work_ref` lists every `Value`
    /// variant explicitly (no wildcard arm), so the rewrite is TOTAL — a surviving use
    /// of `var_nr` is not possible, and a variable with no uses holds no store.
    pub fn unregister_work_ref(&mut self, var_nr: u16) {
        self.work_refs.remove(&var_nr);
        if (var_nr as usize) < self.variables.len() {
            self.set_skip_free(var_nr);
        }
    }

    #[track_caller]
    pub fn mark_caller_hidden_buf(&mut self, var_nr: u16) {
        self.trace_flag("caller_hidden_buf", var_nr);
        if (var_nr as usize) < self.variables.len() {
            self.variables[var_nr as usize].caller_hidden_buf = true;
        }
    }

    /// @PLN87 P2.1 — record that visible heap parameter `param` is
    /// whole-binding-reassigned in the body and `orig` is its caller-store
    /// witness (see [`Function::rebind_orig`]).  Idempotent — keyed on `param`.
    /// Forget `param`'s rebind witness — a generic instance whose parameter is not a heap
    /// type undoes the rebind its template lowered (`Parser::strip_scalar_instance_rebinds`).
    pub fn clear_rebind_orig(&mut self, param: u16) {
        self.rebind_orig.remove(&param);
    }

    pub fn set_rebind_orig(&mut self, param: u16, orig: u16) {
        self.rebind_orig.insert(param, orig);
    }

    /// @PLN87 P2.1 — the witness var for a rebindable heap param, or `None` if
    /// `param` is never wholesale-reassigned (the common case).
    #[must_use]
    pub fn rebind_orig(&self, param: u16) -> Option<u16> {
        self.rebind_orig.get(&param).copied()
    }

    /// @PLN87 P2.1 — every (param, witness) pair, for the entry stash and the
    /// function-exit `OpFreeRefIfDistinct`, in parameter order (`rebind_orig` is ordered,
    /// loft#1685).
    #[must_use]
    pub fn rebind_params(&self) -> Vec<(u16, u16)> {
        self.rebind_orig.iter().map(|(&p, &o)| (p, o)).collect()
    }

    /// Record that local `v` releases its stores through the owner witness `w`
    /// (see [`Function::owner_witness`]).  Idempotent — keyed on `v`.
    pub fn set_owner_witness(&mut self, v: u16, w: u16) {
        self.owner_witness.insert(v, w);
    }

    /// `v` releases nothing through a witness any more (`(R-CopyView)`'s walk clause made it a
    /// view of what it walks).
    pub fn clear_owner_witness(&mut self, v: u16) {
        self.owner_witness.remove(&v);
    }

    /// The owner witness of local `v`, or `None` when `v`'s ownership is static and the
    /// ordinary free placement applies (the common case).
    #[must_use]
    pub fn owner_witness(&self, v: u16) -> Option<u16> {
        self.owner_witness.get(&v).copied()
    }

    /// The name of the ENTRY WITNESS of a promoted return buffer `buf` — see
    /// [`Self::entry_witness`].  One spelling, read by the scope pass that mints it and by
    /// every emitter that asks for it, so the name is the fact and survives the IR cache.
    #[must_use]
    pub fn entry_witness_name(buf: &str) -> String {
        format!("__rbw_{buf}")
    }

    /// `@FR-O-Buffer` — the variable holding the store the CALLER handed as `v`'s return
    /// buffer, snapshotted at function entry, or `None` when the scope pass minted none.
    ///
    /// A local promoted onto the hidden return buffer IS that parameter, so it holds either
    /// the caller's store (never this frame's to free) or one this frame minted when the
    /// caller handed the null sentinel.  No static bit tells the two apart; the snapshot
    /// does, per run, which is what native's `_rb_w_<buf>` prologue has always compared.
    /// Every free of `v` this frame emits declines when `v` still names the snapshot's store.
    ///
    /// It builds the witness's NAME on every call, so a per-assignment condition asks it last:
    /// asked first in two scope-pass tests it cost the front end 5 063 allocations on the
    /// medium corpus (`tests/frontend_counts.rs`).
    #[must_use]
    pub fn entry_witness(&self, v: u16) -> Option<u16> {
        if (v as usize) >= self.variables.len() {
            return None;
        }
        let w = self.var(VarName::made(&Self::entry_witness_name(self.name(v))));
        (w != u16::MAX).then_some(w)
    }

    pub fn is_caller_hidden_buf(&self, var_nr: u16) -> bool {
        (var_nr as usize) < self.variables.len()
            && self.variables[var_nr as usize].caller_hidden_buf
    }

    /// The variable a const-modification diagnostic should name.  A mutated text
    /// argument is promoted to a `__tp_` local (so a rebind has a slot to write); that
    /// synthetic local carries the const axis but not a user-facing name, so report
    /// against the ORIGINAL parameter it was promoted from.  Non-promoted vars map to
    /// themselves.
    pub fn const_report_var(&self, var_nr: u16) -> u16 {
        let origin = self.variables[var_nr as usize].promoted_from;
        if origin == u16::MAX { var_nr } else { origin }
    }

    /// Returns the appropriate error noun for a const-modification diagnostic.
    /// Parameters say "const parameter"; local variables say "const variable".
    ///
    /// `argument` alone is not the question.  It marks a variable that OCCUPIES an argument
    /// slot, and a heap-typed LOCAL that supplies the function's return value occupies one
    /// too: `ref_return` promotes it to the hidden destination parameter, so
    /// `fn f() -> text { const u: text = "abc"; u = "z"; u }` reported a "const PARAMETER"
    /// about a function that has none (loft#1252).
    ///
    /// `promoted` is the caller's half and has to be passed rather than derived here, because
    /// the fact lives on the DEFINITION: `text_return` / `ref_return` mark the hidden
    /// destination as `attributes[…].hidden` at the same moment they call `become_argument`,
    /// and a variable table cannot see its own definition's attributes.
    /// [`Parser::const_noun`] is the one place that joins the two.
    ///
    /// Do not try to read it off the TYPE.  The promoted local is a `RefVar` and that looked
    /// like a free discriminator — until the shipped suite produced `fn f(a: &const integer)`,
    /// a DECLARED parameter that is also a `RefVar`, and the noun flipped the other way for
    /// it.  (`const &integer` is what does not parse; the `&` goes first.)
    ///
    /// Deliberately NOT a split of the `argument` flag, which is what the issue proposed:
    /// `is_argument` has 141 readers across the parser, codegen, the LSP and introspection,
    /// and `ir_schema` / `ir_store` persist the field — so splitting it is a serialised-format
    /// change, and this question needs no new state to answer.
    pub fn const_kind(&self, var_nr: u16, promoted: bool) -> &'static str {
        if (var_nr as usize) < self.variables.len()
            && self.variables[var_nr as usize].argument
            && !promoted
        {
            "const parameter"
        } else {
            "const variable"
        }
    }

    // text argument auto-promotion helpers

    pub fn set_promoted_from(&mut self, shadow: u16, original: u16) {
        self.variables[shadow as usize].promoted_from = original;
    }

    pub fn promoted_from(&self, v: u16) -> u16 {
        self.variables[v as usize].promoted_from
    }

    /// Returns (shadow_var_nr, original_arg_var_nr) pairs for promoted text arguments.
    pub fn promoted_text_args(&self) -> Vec<(u16, u16)> {
        self.variables
            .iter()
            .enumerate()
            .filter(|(_, v)| v.promoted_from != u16::MAX)
            .map(|(i, v)| (i as u16, v.promoted_from))
            .collect()
    }

    #[track_caller]
    pub fn remap_name(&mut self, name: VarName, new_var: u16) {
        self.bind(name, new_var);
    }

    /// `@FR-F-ParamValue` — bind parameter `param`'s own name to it again, once
    /// `opt::param_value_copy` has dropped the shadow the parse remapped it to.
    pub fn rebind_param_name(&mut self, param: u16) {
        let text = self.variables[param as usize].name.clone();
        self.rebind_own_name(&text, param);
    }

    /// Bind variable `v`'s own name, in its kind's table (C23-R7).
    fn rebind_own_name(&mut self, text: &str, v: u16) {
        let kind = self.variables[v as usize].kind;
        self.bind(VarName::new(text, kind), v);
    }

    pub fn rename(&mut self, v: u16, new_name: &str) {
        self.variables[v as usize].name = new_name.to_string();
    }

    /// Rename variable `v` AND the binding that finds it: the old name then names nothing, so
    /// the next bind of it makes a new variable (`Parser::withdraw_written_text_buffer`).
    #[track_caller]
    pub fn rename_binding(&mut self, v: u16, new_name: VarName) {
        let old = self.variables[v as usize].name.clone();
        if self.names.get(&old) == Some(&v) {
            self.names.remove(&old);
        }
        if self.made_names.get(&old) == Some(&v) {
            self.made_names.remove(&old);
        }
        self.bind(new_name, v);
        self.variables[v as usize].name = new_name.text.to_string();
        self.variables[v as usize].kind = new_name.kind;
    }

    pub fn mark_used(&mut self, v: u16) {
        self.variables[v as usize].uses += 1;
    }

    pub fn clear_uses(&mut self, v: u16) {
        self.variables[v as usize].uses = 0;
    }

    pub fn var_source(&self, var_nr: u16) -> (u32, u32) {
        self.variables[var_nr as usize].source
    }

    /// Does the signature of `d_nr` declare a visible parameter `name`?
    fn declared_parameter(data: &Data, d_nr: u32, name: &str) -> bool {
        (d_nr as usize) < data.definitions.len()
            && data.definitions[d_nr as usize]
                .attributes()
                .iter()
                .any(|a| !a.hidden && !a.name_made && a.name == name)
    }

    pub fn test_used(&self, lexer: &mut Lexer, data: &Data, body: &Value, d_nr: u32) {
        for (nr, var) in self.variables.iter().enumerate() {
            // A `#` marks a name the compiler made (`i#index`), except the per-occurrence
            // binding `name#N` — a second `for i`, a pattern's `e` — which is the user's `i`
            // or `e` and is reported under that spelling.
            let spelled = self.written_name(u16::try_from(nr).unwrap_or(u16::MAX));
            // A `text` parameter's promoted shadow carries the parameter's writes, and a
            // parameter is never the target of `=` (`@FR-F-ParamNoAssign`): nothing to report.
            if var.promoted_from != u16::MAX {
                continue;
            }
            // C23-R12 — a leading `_` is the one meaning that spelling has to a program: "unused
            // on purpose", on any name it writes.  The compiler's names are spelled so too.
            // A name with a space is one no program can write (`arm closure …`): nothing the
            // author could read or delete.
            if var.name.starts_with('_') || spelled.contains(['#', ' ']) {
                continue;
            }
            // A parameter that another parameter's DEFAULT reads is read — the body is
            // simply not where it happens.  `fn window(rows: integer, height: integer =
            // rows * 10)` counted no use of `rows`, because the default is parsed against
            // temporary variables that are dropped again before the real parameter slots
            // exist (see `definitions.rs`, the `injected` mapping).  So the lint told the
            // author to "drop the parameter `rows` — and its callers' argument", and
            // taking that advice deletes what the default reads: the same shape as a
            // closure capture reading a variable the check could not see.
            if var.argument && Self::read_by_a_parameter_default(data, d_nr, &var.name) {
                continue;
            }
            // A variable the emitted body never even NAMES is a pass-1 leftover, not an
            // unread local (loft#661's class, second half).  Pass 1 could not resolve the
            // match subject — a forward-declared callee is enough — so it bound the arm to
            // a plain variable; pass 2, with the callee resolved, bound the arm to its
            // `_mv_<field>` variable and read THAT.  Variables persist across passes, so
            // the abandoned pass-1 binding survives with `uses == 0` and warns about a
            // name the program does read.  The `Unknown`-type test below catches the
            // leftovers that never got a type; this catches the ones that did.
            //
            // It cannot silence a genuine unused local: `reads_var` counts `Set` TARGETS,
            // so `x = 5` with no read still names `x` and still warns.  Only a LOCAL
            // absent from the body entirely is skipped — a local that is not in the code
            // cannot be one the user failed to read.
            //
            // ARGUMENTS are exempt from the exemption, and that is not a detail: a
            // parameter is declared in the SIGNATURE, so "never appears in the body" is
            // exactly what an unread parameter looks like.  Skipping those silenced
            // `Parameter b is never read` outright — caught by keeping an unused-parameter
            // case in the matrix rather than only unused-local ones.
            if !var.argument && u16::try_from(nr).is_ok_and(|n| !body.reads_var(n)) {
                continue;
            }
            // A variable still typed `Unknown` after pass 2 is a pass-1 LEFTOVER, not
            // something the user wrote and failed to read (loft#661).  Pass 1 parses a
            // `match` whose subject type is not resolvable yet — e.g. a field whose type
            // is declared later in the file — and binds each arm pattern to a plain
            // variable; pass 2, with the enum resolved, binds the arm to its `_mv_<field>`
            // variable instead and reads THAT.  Variables persist across passes, so the
            // abandoned pass-1 binding survives with `uses == 0` and warned about a name
            // the program does read.  Every variable pass 2 actually lowered has a
            // resolved type, so this cannot silence a genuine unused local.
            if matches!(var.type_def, Type::Unknown(_)) {
                continue;
            }
            // @PLN125 arc B — a value held ONLY for its scope-end hook is never read by
            // construction, and that is the idiom the hook exists for:
            //
            //   t = begin(conn);      // nothing reads `t`; the closing brace rolls back
            //
            // So the lint contradicted the feature: the one shape it fires on hardest is
            // the correct one.  A type that declares `OpDrop` says the BINDING is the
            // point, so holding it unread is a use.
            if !var.argument
                && let Type::Reference(d, _) = var.type_def.base()
                && *d < data.definitions()
                && data.drop_hook_nr(*d) != u32::MAX
            {
                continue;
            }
            // A method's receiver is exempt: the name `self` is what makes the function a
            // method, so the lint's cures (drop it, name it `_self`) both turn the method into
            // a free function and break every `x.m()` call.  A dispatch default or an
            // interface implementation that answers without its receiver is correct as written.
            // The name of an arm's closure is not one the program wrote.
            if var.reads() == 0
                && !var.captured
                && !spelled.starts_with("arm closure ")
                && (!var.argument || spelled != "self")
                && data.def_nr(spelled) == u32::MAX
            {
                lexer.to(var.source);
                diagnostic!(
                    lexer,
                    Level::Warning,
                    code = "never-read",
                    "{} {} is never read",
                    if var.argument {
                        "Parameter"
                    } else {
                        "Variable"
                    },
                    spelled,
                );
                // A parameter and a local are the same lint but not the same fix: deleting
                // a parameter changes the signature every caller wrote, so that one is the
                // author's call in a way deleting a local is not.
                lexer.fix_last(crate::diagnostics::Fix {
                    kind: crate::diagnostics::FixKind::Conditional,
                    title: if var.argument {
                        format!("drop the parameter `{spelled}` — and its callers' argument")
                    } else {
                        format!("delete `{spelled}`")
                    },
                    condition: Some(if var.argument {
                        "the parameter is not part of a signature you must keep".to_string()
                    } else {
                        "computing it has no effect you are relying on".to_string()
                    }),
                    edit: None,
                    concept: "dead-code lint",
                    concept_ref: "@F100",
                });
            }
        }
    }

    /// `@FR-T-Record` — a tuple's type is its members' types, and a written `null` names none.
    /// Where a context gives one (a parameter, another arm, a declared local) the member has it;
    /// a value the body still holds at `(null, integer)` has no layout, so it is refused here,
    /// once, and the cure is to write the type.  Asked of what the body holds rather than of the
    /// literal, which may still meet its context after it is parsed.
    pub fn refuse_untyped_members(&self, lexer: &mut Lexer, data: &Data, body: &Value) {
        for (nr, var) in self.variables.iter().enumerate() {
            let nr = u16::try_from(nr).unwrap_or(u16::MAX);
            if var.argument
                || !Self::holds_untyped_member(data, &var.type_def, false)
                || !body.reads_var(nr)
            {
                continue;
            }
            let spelled = self.written_name(nr);
            let holder = if spelled.starts_with('_') || spelled.contains(['#', ' ']) {
                "this tuple".to_string()
            } else {
                format!("the tuple in `{spelled}`")
            };
            lexer.to(var.source);
            let said = Self::untyped_member_message(&holder);
            diagnostic!(lexer, Level::Error, "{said}");
            return;
        }
    }

    /// What `refuse_untyped_members` says of `holder`, and a list literal of its element.
    pub(crate) fn untyped_member_message(holder: &str) -> String {
        format!(
            "a member of {holder} is `null` and has no type — write the type of the tuple, \
             as in `r: (text?, integer) = (null, 5)`"
        )
    }

    /// Is a member of a tuple in `tp` typed by nothing but a written `null`?
    pub(crate) fn holds_untyped_member(data: &Data, tp: &Type, member: bool) -> bool {
        match tp.base() {
            Type::Null => member,
            Type::Tuple(elems) => elems
                .iter()
                .any(|e| Self::holds_untyped_member(data, e, true)),
            Type::Vector(inner, _) => Self::holds_untyped_member(data, inner, false),
            Type::Reference(d, _) => data
                .boxed_tuple(*d)
                .is_some_and(|t| Self::holds_untyped_member(data, &t, false)),
            _ => false,
        }
    }

    /// Does any parameter's stored default read the parameter called `name`?
    ///
    /// A default is held on the SIGNATURE and replayed in the caller's frame, so it
    /// refers to earlier parameters by ARGUMENT INDEX rather than by this function's
    /// var numbering (`definitions.rs` remaps them for exactly that reason). The
    /// lookup therefore goes name → index → every attribute's default, which also
    /// covers a default that was lifted into a function of its own: its arguments are
    /// the same indices.
    fn read_by_a_parameter_default(data: &Data, d_nr: u32, name: &str) -> bool {
        if d_nr == u32::MAX {
            return false;
        }
        let count = data.attributes(d_nr);
        let Some(idx) = (0..count).find(|&a| data.attr_name(d_nr, a) == name) else {
            return false;
        };
        let Ok(idx) = u16::try_from(idx) else {
            return false;
        };
        (0..count).any(|a| data.attr_value(d_nr, a).reads_var(idx))
    }

    /// Print one `dead-store-dbg:` line per user-named local: its `uses` beside the
    /// `(reads, write_targets)` [`crate::use_analysis::debug_dead_store_dump`] classified.
    pub(crate) fn print_dead_store_accesses(&self, fn_name: &str, acc: &[(u16, u16)]) {
        for (i, var) in self.variables.iter().enumerate() {
            if Self::made_var(var)
                || without_binding_number(&var.name).contains('#')
                || var.argument
            {
                continue;
            }
            let (reads, write_targets) = acc.get(i).copied().unwrap_or((0, 0));
            eprintln!(
                "dead-store-dbg: fn={fn_name} var={} uses={} reads={reads} write_targets={write_targets}",
                var.name, var.uses,
            );
        }
    }

    /// Warn on UPPER_CASE non-const locals (P246 follow-up).  The
    /// UPPER_CASE convention is reserved for constants — file-scope
    /// `const NAME = expr;` / `NAME = expr;` and in-fn `const FOO =
    /// expr;`.  A LOCAL written `FOO = …` without the `const` keyword
    /// violates the convention and confuses readers — they expect
    /// UPPER_CASE to mean "compiler-checked immutable" but the
    /// variable can be reassigned.  Emits a Warning telling the user
    /// to either add `const` or rename to lower_case.  Skips
    /// arguments (the `const T` parameter modifier already handles
    /// const-ness on parameters), `_`-prefixed names, and synthetic
    /// names containing `#`.
    pub fn warn_upper_case_locals(&self, lexer: &mut Lexer, body: &Value) {
        for (nr, var) in self.variables.iter().enumerate() {
            if var.argument
                || var.const_binding
                || var.value_const
                || var.name.starts_with('_')
                || without_binding_number(&var.name).contains('#')
            {
                continue;
            }
            if !is_upper_case_name(without_binding_number(&var.name)) {
                continue;
            }
            // A variable the emitted body never NAMES is a pass-1 leftover, not a local —
            // the same peel `test_used` takes, and it was missing here (loft#921).  A
            // constant used ABOVE its own `const NAME = …` cannot resolve in pass 1, so
            // the name is parked as a placeholder variable; pass 2 has the declaration
            // and pastes the constant's value, leaving that placeholder unread.  The
            // stale entry then advised that a CONSTANT is a local variable — the one
            // message whose whole job is to say a name is *not* a constant — and it fired
            // only when the declaration sat below the use, so the same constant advised
            // or stayed silent depending on where in the file it was declared.
            //
            // It cannot silence a real UPPER_CASE local: `reads_var` counts `Set` TARGETS
            // too, so `FOO = 1;` names `FOO` whether or not anything reads it back.
            if u16::try_from(nr).is_ok_and(|n| !body.reads_var(n)) {
                continue;
            }
            lexer.to(var.source);
            diagnostic!(
                lexer,
                Level::Advice,
                code = "upper-case-local",
                "Variable '{}' is UPPER_CASE — that style is reserved for constants",
                without_binding_number(&var.name),
            );
            lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: "declare it `const` to make it immutable".to_string(),
                condition: Some("the value never changes after this point".to_string()),
                edit: None,
                concept: "const",
                concept_ref: "@F18",
            });
            lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Mechanical,
                title: "rename it to lower_case".to_string(),
                condition: None,
                edit: None,
                concept: "const",
                concept_ref: "@F18",
            });
        }
    }

    /// Advance EVERY pooled work-name counter past the names already in `names`, so the
    /// next mint yields a genuinely-fresh variable instead of aliasing a live one.
    ///
    /// A mint helper reuses the name it finds in `names`.  That pooling is deliberate
    /// during a parse — it is what lets pass 2 re-find pass 1's buffer in the same role.
    /// Re-entering an ALREADY-PARSED function is where the reuse turns into aliasing: the
    /// counters were reset to 0 when the function was stored (`append`), so the first mint
    /// hands back the buffer the parse already gave to something still live.
    ///
    /// Call this at every such re-entry.  @PLN104 Phase B (`patch_tret_callers`) is the
    /// one today, and the buffer it aliased went to a callee AS ITS OWN ARGUMENT:
    /// `wrap(s())` gave `s`'s result buffer to `wrap` to build its return in, so `wrap`
    /// overwrote the bytes it was reading — `[hi]` came out `[[i]`, and `--native` dropped
    /// the backing `String` while a `&str` still pointed into it, a null-pointer copy
    /// (loft#671).
    ///
    /// **Every sequence belongs in this list.**  Syncing only `__work_N` is what left that
    /// hole: the caller retbuf moved to its own `__work_cN` counter (loft#662) and silently
    /// stopped being covered.  The shared `__work` stem self-disambiguates — `strip_prefix`
    /// leaves `c1` / `p2_1`, which do not parse as a number.
    pub fn sync_work_counters(&mut self) {
        fn index(name: &str, prefix: &str) -> Option<u16> {
            name.strip_prefix(prefix)?.parse::<u16>().ok()
        }
        let (mut text, mut ctext, mut p2, mut refs, mut refs_p2, mut vdb, mut kvb, mut fmt) = (
            self.work_text,
            self.work_ctext,
            self.work_text_p2,
            self.work_ref,
            self.work_ref_p2,
            self.work_vdb,
            self.work_kvb,
            self.work_fmt,
        );
        for name in self.names.keys().chain(self.made_names.keys()) {
            if let Some(k) = index(name, "__work_") {
                text = text.max(k);
            }
            if let Some(k) = index(name, "__work_c") {
                ctext = ctext.max(k);
            }
            if let Some(k) = index(name, "__work_p2_") {
                p2 = p2.max(k);
            }
            if let Some(k) = index(name, "__ref_") {
                refs = refs.max(k);
            }
            if let Some(k) = index(name, "__ref_p2_") {
                refs_p2 = refs_p2.max(k);
            }
            if let Some(k) = index(name, "__vdb_") {
                vdb = vdb.max(k);
            }
            if let Some(k) = index(name, "__kvb_") {
                kvb = kvb.max(k);
            }
            if let Some(k) = index(name, "__fmt_") {
                fmt = fmt.max(k);
            }
        }
        self.work_text = text;
        self.work_ctext = ctext;
        self.work_text_p2 = p2;
        self.work_ref = refs;
        self.work_ref_p2 = refs_p2;
        self.work_vdb = vdb;
        self.work_kvb = kvb;
        self.work_fmt = fmt;
    }
    #[track_caller]
    pub fn work_text(&mut self, lexer: &mut Lexer) -> u16 {
        let n = format!("__work_{}", self.work_text + 1);
        self.work_text += 1;
        let v = if let Some(nr) = self.find(VarName::made(&n)) {
            nr
        } else {
            self.add_variable(VarName::made(&n), &Type::Text(Deps::none()), lexer)
        };
        self.work_texts.insert(v);
        v
    }

    /// [`Function::work_text`] for a text built from what a PLACE of type `place` holds: absent
    /// where the place may be, and typed so.  A write that is allowed only into a present text
    /// (`@FR-R-FormatAppend`) reads the type, so a buffer typed plain hid the absent text.
    #[track_caller]
    pub fn work_text_of(&mut self, place: &Type, lexer: &mut Lexer) -> u16 {
        let v = self.work_text(lexer);
        // One the first pass promoted to the return buffer keeps that type: the promotion
        // recorded the absence (`mark_nullable_text_buffer`).
        if place.link_nullable() && !matches!(self.tp(v), Type::RefVar(_)) {
            self.set_type(v, Type::Optional(Box::new(Type::Text(Deps::none()))));
        }
        v
    }

    /// The pass-2-only twin of [`Function::work_text`] — same buffer, own sequence.
    ///
    /// Use it at any mint site that cannot fire on pass 1 (typically one gated
    /// `!first_pass`, or one that needs a callee signature pass 1 has not promoted
    /// yet).  Such a site drawing from `work_text` shifts every later `__work_N`
    /// relative to pass 1; since the variable tables persist BY NAME, pass 2 then
    /// re-finds pass 1's variables under the wrong roles — loft#662.  Drawing from
    /// its own sequence, a pass-2-only mint cannot perturb anyone else's numbering,
    /// and its own names simply have no pass-1 counterpart to collide with.
    ///
    /// The name keeps the `__work` prefix so the free/scope/coroutine/introspect
    /// passes that key on it are unaffected; only `sync_work_text_counter`'s
    /// `__work_<N>` parse skips it, as it does for `__work_c<N>`.
    #[track_caller]
    pub fn work_text_p2(&mut self, lexer: &mut Lexer) -> u16 {
        let n = format!("__work_p2_{}", self.work_text_p2 + 1);
        self.work_text_p2 += 1;
        let v = if let Some(nr) = self.find(VarName::made(&n)) {
            nr
        } else {
            self.add_variable(VarName::made(&n), &Type::Text(Deps::none()), lexer)
        };
        self.work_texts.insert(v);
        v
    }

    /// A buffer the CALLER allocates for a callee's hidden `&text` out-param —
    /// the text twin of `work_refs`' `__ref_N` retbuf for a vector/enum callee.
    ///
    /// It gets its own `__work_c<N>` counter rather than sharing `work_text`'s
    /// `__work_<N>` because the two are minted on different schedules, and the
    /// variable tables persist across passes BY NAME (loft#662).  A call to a
    /// text-returning function only needs this buffer once the callee's `&text`
    /// ABI exists — which for a SELF- or forward-recursive callee is not until
    /// pass 1 has promoted it.  Sharing one counter therefore let a pass-2-only
    /// mint shift every later `__work_N` by one, so pass 2's format buffers
    /// re-found pass 1's variables under the wrong roles: the return buffer
    /// landed on a fresh name (growing the signature — "Too few parameters") and
    /// a plain local landed on the variable pass 1 had promoted to a `&text`
    /// parameter.  Separate counters keep `__work_N` driven only by the body's
    /// format sites, which ARE pass-stable.
    ///
    /// The name keeps the `__work` prefix: the free/scope/coroutine/introspect
    /// passes that key on it treat this buffer identically, and only
    /// `sync_work_text_counter`'s `__work_<N>` parse is deliberately skipped.
    #[track_caller]
    pub fn caller_text_buf(&mut self, lexer: &mut Lexer) -> u16 {
        let n = format!("__work_c{}", self.work_ctext + 1);
        self.work_ctext += 1;
        let v = if let Some(nr) = self.find(VarName::made(&n)) {
            nr
        } else {
            self.add_variable(VarName::made(&n), &Type::Text(Deps::none()), lexer)
        };
        self.work_texts.insert(v);
        v
    }

    pub fn work_ref(&self) -> u16 {
        self.work_ref
    }

    pub fn work_ref_p2(&self) -> u16 {
        self.work_ref_p2
    }

    pub fn clean_work_refs(&mut self, work_ref: u16) {
        for w in work_ref..self.work_ref {
            let n = format!("__ref_{}", w + 1);
            self.mark_skip_free_by_name(&n);
        }
    }

    /// `clean_work_refs` for the pass-2-only sequence — the caller saves both marks
    /// (`work_ref()` and `work_ref_p2()`) and cleans both, since one abandoned
    /// construction can have minted from either.
    pub fn clean_work_refs_p2(&mut self, work_ref_p2: u16) {
        for w in work_ref_p2..self.work_ref_p2 {
            let n = format!("__ref_p2_{}", w + 1);
            self.mark_skip_free_by_name(&n);
        }
    }

    fn mark_skip_free_by_name(&mut self, n: &str) {
        let v_nr = self.var(crate::variables::VarName::made(n));
        // A name inside the abandoned range can belong to the return-buffer ARGUMENT
        // that `work_refs` stepped over rather than to a work-ref of this construction.
        // The caller owns that buffer, so its free discipline is not ours to change.
        if v_nr == u16::MAX || self.is_argument(v_nr) {
            return;
        }
        // Mark skip_free so get_free_vars does not emit OpFreeRef for this variable.
        // with this explicit flag, keeping the type_def intact for downstream passes.
        // Through the one setter, so `LOFT_SKIPFREE_TRACE` sees this writer like every other.
        self.set_skip_free(v_nr);
    }

    /// A fresh function-scoped work-ref (`__ref_N`), reusing the same variable across
    /// passes when the name is already taken.
    ///
    /// **A work-ref is function SCRATCH, and the return buffer is not scratch.**  On
    /// pass 1 `ref_return` promotes the returned work-ref to an ARGUMENT — so the
    /// `__ref_N` name it leaves behind now denotes the function's return buffer.  The
    /// variable tables persist across passes BY NAME while the counter restarts, and
    /// the sequence is NOT pass-stable (many mint sites can only fire on pass 2, once
    /// types and layouts are known — that is why `__vdb_N` / `__kvb_N` / `__work_p2_N`
    /// have their own counters).  A shifted pass-2 site was therefore handed the
    /// return buffer, and wrote a live value into the buffer the return re-mints with
    /// `OpDatabase`: in loft#848 a value-block's result and an enum variant's payload
    /// both died that way, and the copy at the return read the destroyed store as
    /// `null`.
    ///
    /// So a name that resolves to an argument is STEPPED OVER rather than reused.
    /// Nothing needs that reuse: `__retbuf` is reserved at signature time, so
    /// `ref_return` no longer re-finds the buffer by work-ref name, and a
    /// return site handed a fresh local is delivered into the buffer by the same
    /// `Bind`/substitute leg that already serves every site whose numbering shifted.
    #[track_caller]
    pub fn work_refs(&mut self, tp: &Type, lexer: &mut Lexer) -> u16 {
        self.mint_work_ref(tp, lexer, false)
    }

    /// The work ref a `return` copies its value into.  The reader stands at the same place for it
    /// as for the buffer of a call the `return` ends in (`return pass(x);`), and the two are
    /// different sites: taken for one, the second pass handed the call the caller's buffer and
    /// the copy a store of this frame, and both released the answer (`@FR-H-FreeTwice`).
    #[track_caller]
    pub fn delivery_work_ref(&mut self, tp: &Type, lexer: &mut Lexer) -> u16 {
        self.mint_work_ref(tp, lexer, true)
    }

    #[track_caller]
    fn mint_work_ref(&mut self, tp: &Type, lexer: &mut Lexer, delivers: bool) -> u16 {
        let v = loop {
            if let Some(nr) = self.promoted_at_this_site(tp, lexer, delivers) {
                self.set_type(nr, tp.clone());
                break nr;
            }
            let n = format!("__ref_{}", self.work_ref + 1);
            self.work_ref += 1;
            let Some(nr) = self.find(VarName::made(&n)) else {
                break self.add_variable(VarName::made(&n), tp, lexer);
            };
            if self.retypes_argument(nr, tp) || self.argument_of_another_site(nr, lexer, delivers) {
                continue;
            }
            self.set_type(nr, tp.clone());
            self.variables[nr as usize].source = lexer.at();
            break nr;
        };
        // A `__ref_N` name identifies a SITE, and only within one pass.  The two passes
        // claim the names in different orders — a callee declared later in the file has
        // no known return type on pass 1, so the call mints no buffer, and on pass 2 it
        // does — so the same name is a different site each time.  `add_variable` states
        // the same thing for the TYPE and lets pass 2 win; the per-site FLAGS follow the
        // same rule, and this mint is where the new site claims them.
        //
        // `skip_free` is the one that carries: `unregister_work_ref` sets it to record
        // that a ref has no uses left, and a freshly minted buffer is by definition a ref
        // that has one.  Leaving it set says "borrows, needs no store" to
        // `gen_set_first_vector_null`, and the callee then receives `DbRef::NULL` where
        // its return buffer belongs (loft#1082).
        //
        // `inline_ref` and `caller_hidden_buf` carry the same way, and each site that wants
        // one marks it after this mint.  A slice's subject named on pass 1 (`inline_ref`: it
        // borrows) left that mark on the pass-2 return buffer of the same name, a nullable
        // vector one nothing then minted: the callee wrote into no store and the call
        // answered null (`b: vector<integer>? = later(k); b![1..]`, `@FR-R-WorkBuffer`).
        self.variables[v as usize].delivers = delivers;
        self.variables[v as usize].skip_free = false;
        self.variables[v as usize].caller_hidden_buf = false;
        self.inline_ref_vars.remove(&v);
        self.trace_work_ref(v, tp);
        self.note_work_ref(v);
        v
    }

    /// `LOFT_TRACE_WORKREF=1` — one line per work-ref mint: the function, the variable
    /// it resolved to, its type, and the SITE that asked for it (`#[track_caller]`).
    ///
    /// Reach for it when a buffer holds the wrong thing and the var table
    /// (`LOFT_VAR_TABLE`) shows the right names in the wrong roles: the table is the
    /// end state, and what a collision needs is the ORDER the names were claimed in,
    /// which differs between the two parser passes.  That is what showed `__ref_1`
    /// being minted for a call's out-param on pass 2 after pass 1 had promoted the
    /// same name to the return-buffer argument (loft#872) — the table alone said only
    /// that one variable was both.
    #[track_caller]
    fn trace_work_ref(&self, v: u16, tp: &Type) {
        if crate::env_once!(std::env::var_os("LOFT_TRACE_WORKREF").is_none()) {
            return;
        }
        // `arg=` is the half that decides whether a reuse is harmless or a collision, and
        // the trace could not say it — including for its own headline example (loft#872's
        // out-param landing on a promoted return buffer).  A work-ref name is scratch, so
        // pass 2 re-resolving it to the same scratch slot is the intended reuse; the same
        // name resolving to an ARGUMENT means `ref_return` promoted it to the return buffer
        // on pass 1 and a different role is now being handed the buffer.  Filtering a corpus
        // sweep on `arg=yes` is what separates the two: 138 same-name-two-sites hits across
        // `tests/scripts` are almost all the benign kind (loft#1078).
        eprintln!(
            "[workref] fn={} -> v{} {} arg={} tp={tp:?} at {}",
            self.name,
            v,
            self.variables[v as usize].name,
            if self.is_argument(v) { "yes" } else { "no" },
            std::panic::Location::caller()
        );
    }

    /// A work-ref for a mint site that can fire ONLY on pass 2 (every caller sits
    /// under a `!self.first_pass` guard) — see [`work_ref_p2`](Self::work_ref_p2) for
    /// why such a site must not draw from the shared `__ref_N` sequence (loft#848).
    /// Otherwise identical to [`work_refs`](Self::work_refs): the variable is an
    /// ordinary work-ref, so it gets the null-init preamble and the scope-exit free.
    #[track_caller]
    pub fn work_refs_p2(&mut self, tp: &Type, lexer: &mut Lexer) -> u16 {
        let v = loop {
            let n = format!("__ref_p2_{}", self.work_ref_p2 + 1);
            self.work_ref_p2 += 1;
            let Some(nr) = self.find(VarName::made(&n)) else {
                break self.add_variable(VarName::made(&n), tp, lexer);
            };
            if self.retypes_argument(nr, tp) {
                continue;
            }
            self.set_type(nr, tp.clone());
            self.variables[nr as usize].source = lexer.at();
            break nr;
        };
        // The site claims the per-site flags here, as `work_refs` says for `__ref_N`: the
        // two passes number this sequence in different orders too (an update's `..base`
        // types late), so a `skip_free` pass 1 set for the site that held this name — the
        // outer literal built into the return buffer — would leave a nested literal's own
        // store unfreed.  The return buffer this sequence re-finds is an argument: its
        // flags are the caller's and stay.
        if !self.is_argument(v) {
            self.variables[v as usize].skip_free = false;
        }
        self.trace_work_ref(v, tp);
        self.note_work_ref(v);
        v
    }

    /// Did the compiler already make a variable called `name`?
    #[must_use]
    pub fn has_made(&self, name: &str) -> bool {
        self.find(VarName::made(name)).is_some()
    }

    /// A `__ref_p2_N` of its own for a call through a function value, minted by the scope pass:
    /// the parser's sequence is done, so the next free name is this site's (loft#2984).
    pub fn value_call_buffer(&mut self, tp: &Type) -> u16 {
        let name = loop {
            self.work_ref_p2 += 1;
            let n = format!("__ref_p2_{}", self.work_ref_p2);
            if self.find(VarName::made(&n)).is_none() {
                break n;
            }
        };
        let v = self.add_temp_var(&name, tp);
        self.mark_inline_ref(v);
        v
    }

    /// A vector backing (`__vdb_N`) of type `tp` the scope pass makes (loft#2983).  The number is the
    /// next free one: the parser's sequence is done.
    pub fn vector_backing(&mut self, tp: &Type) -> u16 {
        let name = loop {
            self.work_vdb += 1;
            let n = format!("__vdb_{}", self.work_vdb);
            if self.find(VarName::made(&n)).is_none() {
                break n;
            }
        };
        let v = self.add_temp_var(&name, tp);
        self.mark_inline_ref(v);
        v
    }

    /// Would handing `v` to a mint asking for `tp` CHANGE the type of an argument?
    ///
    /// An argument's type is frozen at the signature: the caller allocates by it and
    /// passes what it allocated.  A work-ref name that resolves to one belongs to the
    /// return buffer `ref_return` promoted on pass 1, and pass 2 re-minting the SAME
    /// name for the SAME role is how the buffer is re-found — that reuse is required
    /// (a lambda's return site grows its attribute from it, and stepping over grows a
    /// second one: "grew a pass-2-only attribute").
    ///
    /// What must not happen is a mint for a DIFFERENT role landing on that name, since
    /// the only signal it has is the type it asked for.  In loft#872 a call's out-param
    /// buffer asked for `vector<StoredHex>` and got the record buffer of the function it
    /// was inside: the callee then cleared the caller's record as a vector and built into
    /// it, so the value arrived empty and the write that followed landed out of bounds —
    /// silently on the interpreter, as a `store_nr == 65535` panic on native.  Deps are
    /// not part of the question (`without_deps`): they say where a value came from, not
    /// what storage it is.
    fn retypes_argument(&self, v: u16, tp: &Type) -> bool {
        crate::keys::work_ref_stepover_enabled()
            && self.is_argument(v)
            && self.tp(v).without_deps() != tp.without_deps()
    }

    /// Unless `LOFT_NO_RENUMBER_VARS` is set, the argument pass 1 promoted from the work ref THIS site
    /// minted: the same source position, the same storage, not claimed yet on this pass.
    /// Pass 2 finds it by its name only where both passes minted as many refs before the
    /// site, and a callee declared below mints none on pass 1.  A build that knows the callee
    /// from its header mints it on both, so the site read as the buffer in one build and as a
    /// local bound to it in the other (@PLN253, `el_ex_cast`).
    fn promoted_at_this_site(&self, tp: &Type, lexer: &Lexer, delivers: bool) -> Option<u16> {
        if !crate::keys::renumber_vars_enabled() || !crate::keys::work_ref_stepover_enabled() {
            return None;
        }
        let at = lexer.at();
        (0..self.variables.len() as u16).find(|&u| {
            let var = &self.variables[u as usize];
            self.is_argument(u)
                && var.source == at
                && var.delivers == delivers
                && at != (0, 0)
                && var.name.starts_with("__ref_")
                && !self.work_claims.contains(&u)
                && self.tp(u).without_deps() == tp.without_deps()
        })
    }

    /// Was argument `v` promoted from a work-ref that ANOTHER site minted on pass 1?
    ///
    /// The type is not enough to tell the roles apart: a call to a function declared later in
    /// the file mints no buffer on pass 1 and one on pass 2, so it can claim the name pass 1
    /// left on the return buffer while asking for the very type that buffer has.  The call was
    /// then handed the caller's record as its own out-buffer, and the local it answered —
    /// freed once read — freed the caller's store with it (`cc = condition(c)` before a
    /// `return ex(…)` in the elaborator's `if_expr`).  A mint is the same site on both passes
    /// exactly when it stands at the same source position, which `source` holds from the
    /// pass-1 mint.
    fn argument_of_another_site(&self, v: u16, lexer: &Lexer, delivers: bool) -> bool {
        let var = &self.variables[v as usize];
        crate::keys::work_ref_stepover_enabled()
            && self.is_argument(v)
            && var.source != (0, 0)
            && (var.source != lexer.at() || var.delivers != delivers)
    }

    /// Work-ref for `vector_db()` — uses a separate `__vdb_N` counter/namespace.
    /// `vector_db` only runs on the second pass (it is guarded by `!first_pass`),
    /// so it must NOT share the `work_ref` / `__ref_N` counter with `add_defaults`.
    /// Using a distinct counter prevents the name-shift that would cause
    /// `ref_return` to fail its name-based attr match and add a spurious attr.
    /// These variables are inserted into `work_refs` so they receive null-inits.
    /// loft#703 — a function-scoped work-ref that OWNS a keyed collection's store, for a
    /// keyed literal standing in VALUE position (a return, a call argument).  See the
    /// `work_kvb` field for why it is neither a `__ref_N` nor a `__vdb_N`.
    #[track_caller]
    pub fn work_keyed(&mut self, tp: &Type, lexer: &mut Lexer) -> u16 {
        // The accumulator OWNS the store it builds — that is the whole reason this
        // namespace is function-scoped, so the exit sweep frees it.  It therefore takes
        // the target's SHAPE and none of its borrows: `tp` is an expected type read off
        // the context, and in a `??` default that context is the JOIN, whose deps name the
        // holder the other arm reads.  Adopting them made the accumulator read as a
        // borrow, so no free leg claimed it and every keyed `h ?? […]` retained one store
        // per evaluation — unbounded in a loop, while the `vector` twin, whose default is
        // a dep-free function-scoped temp, was clean.
        let tp = &tp.without_deps();
        let n = format!("__kvb_{}", self.work_kvb + 1);
        self.work_kvb += 1;
        let v = if let Some(nr) = self.find(VarName::made(&n)) {
            self.set_type(nr, tp.clone());
            nr
        } else {
            self.add_variable(VarName::made(&n), tp, lexer)
        };
        self.note_work_ref(v);
        v
    }

    /// @PLN124 — the accumulator a format string builds when its target type
    /// implements the interpolation contract, in its own `__fmt_N` namespace.
    ///
    /// Function-scoped, like [`Function::work_keyed`] and for the same reason:
    /// the accumulator IS the value the expression produces, so no wrapper
    /// record backs its store, and a block-local temp would leave one in an
    /// argument position unfreed.
    #[track_caller]
    pub fn work_format(&mut self, tp: &Type, lexer: &mut Lexer) -> u16 {
        let n = format!("__fmt_{}", self.work_fmt + 1);
        self.work_fmt += 1;
        let v = if let Some(nr) = self.find(VarName::made(&n)) {
            self.set_type(nr, tp.clone());
            nr
        } else {
            self.add_variable(VarName::made(&n), tp, lexer)
        };
        self.note_work_ref(v);
        v
    }

    #[track_caller]
    pub fn work_vec_db(&mut self, tp: &Type, lexer: &mut Lexer) -> u16 {
        let n = format!("__vdb_{}", self.work_vdb + 1);
        self.work_vdb += 1;
        let v = self.add_variable(VarName::made(&n), tp, lexer);
        self.note_work_ref(v);
        v
    }

    /// Mark `v` as an inline-ref temporary (created by `parse_part` for chained
    /// ref-returning calls).  These get their null-init inserted AFTER the first
    /// user statement in `parse_code` so they appear in `var_order` after user-scope
    /// reference variables, giving the correct LIFO-reversed free order.
    #[track_caller]
    pub fn mark_inline_ref(&mut self, v: u16) {
        self.trace_flag("inline_ref", v);
        self.inline_ref_vars.insert(v);
    }

    /// Record that `v` is assigned a BORROW on at least one path and an owned value on
    /// another — the MIXED binding whose single ownership fact cannot be right for both.
    ///
    /// `deps` is empty for such a local (the owned arm contributed none and the join dropped
    /// the borrow's), so @FR-O-Proxy answers "owned" and a displacement free releases the
    /// store the borrow arm only borrowed.  @FR-O-Complete is the rule — the fact is per
    /// BINDING and per PATH — and where one static site cannot separate the paths, erring
    /// toward NOT owned is the direction it names: a leak is recoverable, a premature free is
    /// not.
    pub fn mark_borrow_arm(&mut self, v: u16) {
        self.borrow_arm_vars.insert(v);
    }

    /// Record that the store `v` holds may still be NAMED by the work-ref that constructed
    /// it — the adoption pairing (`Scopes::witness_buffer`), where an inner-scoped
    /// binding adopts a literal built in a work-ref of an outer scope.
    ///
    /// Two names, one store.  The scope-exit free already asks about it at run time
    /// (`OpFreeRefIfDistinct(v, buffer)`, declined while they alias, so the buffer keeps its
    /// store and frees it once); the DISPLACEMENT free had no such pairing, and @FR-O-Proxy
    /// reads `v`'s empty dep list as ownership, so a rebind released the buffer's store while
    /// the buffer kept naming it.  The next pass then re-minted through `OpDatabase`, which
    /// reuses the slot's store IN PLACE — a number the free had handed back to the allocator
    /// and another record had since taken (loft#1522).
    ///
    /// @FR-O-Complete is the rule: the ownership fact is per BINDING and per PATH, and where
    /// one static site cannot separate them it names the direction — a leak is recoverable, a
    /// premature free is not.  So this vetoes [`Self::owns_displaced_store`] rather than
    /// refining its condition.
    pub fn mark_buffer_witnessed(&mut self, v: u16) {
        self.buffer_witnessed_vars.insert(v);
    }

    /// `@FR-O-Owner` — call buffer `b` holds, at any moment, either the whole value of the one
    /// local its calls deliver to or the sentinel, and it is repointed at that local after each
    /// call (`Scopes::producer_owned_rebind`).  So its own record IS the value, and its hook
    /// runs over `b` rather than over the local, which may name another producer's store by
    /// then (a literal backing, after a loop that ran no pass).
    pub fn mark_self_dropping_buffer(&mut self, b: u16) {
        self.self_dropping_buffers.insert(b);
    }

    /// `@FR-H-Drop` — `v` is the programmer's result variable of a `par` loop under the
    /// name the lowering gave it, and its loop owns the rows: `v`'s round runs the row's hook, and
    /// a move out of `v` takes that hook with it, as for any local the programmer wrote.
    pub fn mark_par_row(&mut self, v: u16) {
        self.par_rows.insert(v);
    }

    /// Is `v` a `par` loop's row whose round runs its hook — see [`Self::mark_par_row`]?
    #[must_use]
    pub fn is_par_row(&self, v: u16) -> bool {
        self.par_rows.contains(&v)
    }

    /// Does buffer `b` release through itself — see [`Self::mark_self_dropping_buffer`]?
    #[must_use]
    pub fn is_self_dropping_buffer(&self, b: u16) -> bool {
        self.self_dropping_buffers.contains(&b)
    }

    /// Does `v` adopt a construction work-ref's store — see
    /// [`Self::mark_buffer_witnessed`]?
    #[must_use]
    pub fn is_buffer_witnessed(&self, v: u16) -> bool {
        self.buffer_witnessed_vars.contains(&v)
    }

    /// Is `v` a mixed binding, borrowed on some path?  Read by ONE site — the fn-ref
    /// collection-delivery strip in `scopes.rs` (loft#1333), which then leaves the binding's
    /// dep in place.  Neither backend's displacement free reads this flag: both read the DEPS
    /// (`Self::owns_displaced_store`), and a dep the strip no longer empties is what keeps them
    /// from freeing on the proxy — agreeing, as @FR-O-NoDiverge requires, through the one fact
    /// they share rather than through this one.  A record-typed mixed local is covered by a
    /// different route again, its owner witness (`owner_witness_locals`, @FR-O-Witness).
    #[must_use]
    pub fn has_borrow_arm(&self, v: u16) -> bool {
        self.borrow_arm_vars.contains(&v)
    }

    /// Record that `v` holds the CALLER's record on every path: each assignment that binds a
    /// store is a whole-value copy off a parameter or off another such local, and nothing writes
    /// through `v`.  `(H-Drop)` gives a copy off a parameter no release to move, and a copy of
    /// that copy is still the caller's record, so `scopes::copy_moves_drop_from` answers `v` as it
    /// answers a parameter.
    pub fn mark_caller_record(&mut self, v: u16) {
        self.caller_record_vars.insert(v);
    }

    /// Does `v` hold the caller's record on every path — see [`Self::mark_caller_record`]?
    #[must_use]
    pub fn holds_caller_record(&self, v: u16) -> bool {
        self.caller_record_vars.contains(&v)
    }

    /// May the store `v` DISPLACES at `v = value` be freed — the fact-reading half of the
    /// displacement free, asked identically by both backends?
    ///
    /// `v` names a store-backed kind (a record, a record enum, a vector or a keyed collection,
    /// read through `base()` so the nullable spelling is the same binding); its dep list says it
    /// OWNS — empty (@FR-O-Proxy), the same answer for `τ` and `τ?` (@FR-N-Road); it is not never-free
    /// (@FR-O-Override, the veto the proxy needs) and not captured (a closure holds its
    /// capture-time `DbRef`, @FR-L-CapHeap); and the assignment is not a DETACH, which
    /// displaces a store without claiming to have owned it (`is_null_sentinel_detach`).
    ///
    /// Enforces @FR-O-NoDiverge: one predicate for `state/codegen.rs`'s `owned_ref` and the C's
    /// `displacing_rebind`, rather than two lists kept in step by hand.  What stays per backend is only what IS per
    /// backend: the interpreter excludes the hidden buffer ARGUMENT (the caller owns that
    /// store), native asks that the right-hand side produce a store, and that a retbuf-attr local carry an entry-buffer witness.
    #[must_use]
    pub fn owns_displaced_store(&self, v: u16, value: &Value, data: &Data) -> bool {
        // A bare `null` is a pass's LET-GO, never a user's write (`a = null` reaches the IR as
        // `OpNullRefSentinel()`): the local hands its record on — `(R-HostStore)` writes it
        // after `OpAdoptChildRec` gave the record to a field — and displaces nothing it owns.
        // The C emitter frees only on a store-producing right-hand side, so this is the
        // interpreter agreeing with it (`@FR-O-NoDiverge`).  `LOFT_NULL_LETGO_FREES=1`
        // reads it as a rebind again, which restores the re-free of a store already let go.
        (!matches!(value.unspan(), Value::Null) || crate::keys::null_letgo_frees())
            && self.owns_its_binding(v, value, data)
            // loft#1522 — and the store is not one a construction work-ref still NAMES.  The
            // proxy answers "owned" for such a local because the adoption leaves its dep list
            // empty, so without this the rebind released the buffer's store out from under it;
            // the buffer's own scope-exit free is what releases it, once.
            && !self.rebind_keeps_displaced(v)
    }

    /// Is `v` an OWNER at `v = value` — [`Self::owns_displaced_store`] without loft#1522's
    /// veto?  The veto decides only who releases the displaced store; a local it applies to is
    /// still an owner, and its bind still copies a borrowed answer (@FR-B-Copy does not depend
    /// on who frees).  A VIEW is not one: its dep list names what it views.
    #[must_use]
    pub fn owns_its_binding(&self, v: u16, value: &Value, data: &Data) -> bool {
        (matches!(
            self.tp(v).base(),
            Type::Reference(_, _) | Type::Enum(_, true, _) | Type::Vector(_, _)
        ) || crate::data::is_keyed(self.tp(v).base()))
            // @FR-O-Proxy asks free — the displacement free follows on this answer, so the
            // @FR-O-Override veto is consulted right after it, as every free on the proxy must.
            && self.proxy_says_owned(v)
            && !self.is_captured(v)
            && !crate::data::is_null_sentinel_detach(v, value, data, self)
    }

    /// Does a rebind of `v` release NOTHING it displaces, whatever the right-hand side?  The
    /// loft#1522 veto: `v` adopted a construction work-ref's store, and the buffer frees it
    /// once at function exit.  The one spelling of the veto, read by
    /// [`Self::owns_displaced_store`] and by the record-buffer pool, whose only objection to a
    /// local bound twice is the store such a rebind would release (`@FR-O-LazyBuffer`).
    #[must_use]
    pub fn rebind_keeps_displaced(&self, v: u16) -> bool {
        self.is_buffer_witnessed(v) && crate::keys::buffer_veto_enabled()
    }

    /// The node whose answer `value` delivers: an insert's or a block's last operator, and,
    /// where that reads a local the same block binds, the value it is bound to (`f()!` checks
    /// the call's answer in a temp and hands the temp on).
    fn delivering_node(value: &Value) -> &Value {
        let steps = match value.unspan() {
            Value::Insert(steps) => steps,
            Value::Block(b) => &b.operators,
            other => return other,
        };
        let Some(last) = steps.last() else {
            return value.unspan();
        };
        if let Value::Var(t) = last.unspan()
            && let Some(bound) = steps.iter().rev().find_map(|s| match s.unspan() {
                Value::Set(x, rhs) if x == t => Some(&**rhs),
                _ => None,
            })
        {
            return Self::delivering_node(bound);
        }
        Self::delivering_node(last)
    }

    /// `@FR-O-Buffer` — the compiler-built buffer the CALL in `value` is handed for its result,
    /// when `v = value` reassigns `v`: the one store the displaced free must never release.
    ///
    /// A POOLED buffer (one store per call site per activation, cleared on re-entry) comes back
    /// as the call's result whenever the callee adopts it, so `v` holds the buffer's store from
    /// the previous pass.  When this pass's call answers another store, the displaced store IS
    /// the buffer, and releasing it freed the store the next pass hands the call again.  Both
    /// backends ask this one question (@FR-O-NoDiverge): the interpreter guards its pre-`Set`
    /// free with it, native its post-call `_old_` free.  `None` where the right-hand side is not
    /// such a call, where its buffer is not a compiler local, or where the buffer is `v` itself.
    #[must_use]
    pub fn displaced_buffer_witness(&self, v: u16, value: &Value, data: &Data) -> Option<u16> {
        let Value::Call(f, args) = Self::delivering_node(value) else {
            return None;
        };
        if (*f as usize) >= data.definitions.len() || data.is_native_callee(*f) {
            return None;
        }
        data.def(*f)
            .hidden_return_buffer_attr()
            .and_then(|b| args.get(b))
            .and_then(|a| match a.unspan() {
                Value::Var(w) if *w != v && self.is_compiler_generated(*w) => Some(*w),
                _ => None,
            })
    }

    pub fn is_inline_ref(&self, v: u16) -> bool {
        self.inline_ref_vars.contains(&v)
    }

    /// Every local other than `roots` whose deps reach one of `roots`, directly or through
    /// another such local.
    pub fn views_of(&self, roots: &[u16]) -> Vec<u16> {
        self.views_reaching(roots, false)
    }

    /// [`Self::views_of`] through the deps of every bind each local had on this pass
    /// ([`Variable::viewed`]) beside its type's: an upper bound, like [`Self::store_viewers`],
    /// for a question whose miss costs the value — a rebind on one path leaves the other
    /// path's view live at the read.
    pub fn views_of_any_bind(&self, roots: &[u16]) -> Vec<u16> {
        self.views_reaching(roots, true)
    }

    fn views_reaching(&self, roots: &[u16], earlier_binds: bool) -> Vec<u16> {
        let mut reach: Vec<u16> = roots.to_vec();
        let mut views = Vec::new();
        loop {
            let before = views.len();
            for w in 0..self.count() {
                let earlier = self
                    .variables
                    .get(w as usize)
                    .filter(|_| earlier_binds)
                    .map_or(&[][..], |x| &x.viewed[..]);
                if !reach.contains(&w)
                    && (self.tp(w).depend().iter().any(|d| reach.contains(d))
                        || earlier.iter().any(|d| reach.contains(d)))
                {
                    reach.push(w);
                    views.push(w);
                }
            }
            if views.len() == before {
                return views;
            }
        }
    }

    /// @PLN91 — `v`'s [`Variable::viewed`], for the image (`ir_store`).
    #[must_use]
    pub(crate) fn viewed_of(&self, v: u16) -> &[u16] {
        self.variables
            .get(v as usize)
            .map_or(&[][..], |x| &x.viewed[..])
    }

    /// @PLN91 — `v`'s [`Variable::viewed`] read back from the image (`ir_read`).
    pub(crate) fn set_viewed(&mut self, v: u16, list: Vec<u16>) {
        if let Some(x) = self.variables.get_mut(v as usize) {
            x.viewed = list;
        }
    }

    /// The locals `v` views, directly or through another: its deps, their deps, and so on.
    pub fn viewed_by(&self, v: u16) -> Vec<u16> {
        let mut out: Vec<u16> = Vec::new();
        let mut stack = vec![v];
        while let Some(w) = stack.pop() {
            for d in self.tp(w).depend() {
                if d != v && !out.contains(&d) && d < self.count() {
                    out.push(d);
                    stack.push(d);
                }
            }
        }
        out
    }

    /// Is `v` a temporary the scope pass LIFTED a call argument into (`Scopes::new_lift_var`,
    /// named `__lift_N` there, as its other readers recognise it)?  Each evaluation binds it
    /// afresh and its block's exit frees it, so nothing reuses its store past that free.
    pub fn is_lift_temp(&self, v: u16) -> bool {
        (v as usize) < self.variables.len() && self.label(v).starts_with("__lift_")
    }

    /// Must no ownership-derived free ever be emitted for `v` — in ANY of a free's five
    /// spellings (`OpSets::frees`), from the scope-exit sweep, a transition free, a pre-`Set`
    /// free or a move alike?  Its contract is that sentence, and nothing weaker; the one
    /// admissible free of a marked binding is the release its marking pass PLACES itself, on
    /// a consumption fact ([`Self::is_staged_text_temp`]); the store records report what
    /// any other releases.
    ///
    /// Enforces @FR-O-Override — the never-free veto.
    ///
    /// ⚠ It exists because @FR-O-Proxy is unsound alone.  The way sites read `deps` for
    /// ownership is `tp.depend().is_empty()` — which is only a PROXY: it
    /// answers "owned" for a borrow whose dep list was never populated (loft#723).  A `??`
    /// subject of `Reference` type is exactly that shape — the parser materialises it into
    /// `__ncc_N` and marks it here, while its type keeps empty deps.  So this flag has to
    /// VETO the proxy at every site that frees on it, not only at the scope-exit sweep in
    /// `Scopes::get_free_vars`.
    ///
    /// Consulting it only at scope exit is what left an unconditional pre-Set free
    /// reachable in a loop body: the free landed on the NEXT iteration's store — stale
    /// bytes without `LOFT_POISON`, SIGSEGV with it.
    ///
    /// Set by `clean_work_refs` for work-ref temporaries re-purposed after use, and by the
    /// `??` lowering for a borrowed subject.
    /// Is `v` a BORROWED VIEW the parser mints and OVERWRITES before any read — a match /
    /// `is` payload binding (`_mv_<field>_N`) or a `??` coalesce subject (`__ncc_N`)?
    ///
    /// Distinct from [`Self::is_skip_free`], whose only contract is *"emit no `OpFreeRef`"* — a
    /// free-time fact that an OWNED keyed return-local also carries.  Reading `skip_free` as
    /// this question is what @PLN85 A.1 de-conflated at `gen_keyed_null`, correctly: a keyed
    /// return-local that owns its store was left at the `u16::MAX` sentinel and OOB-panicked
    /// the next record op.
    ///
    /// ⚠ But the de-conflation dropped this half rather than renaming it, and the KEYED site
    /// then allocated a store for every match binding and orphaned it the moment the arm
    /// overwrote the slot with its projection — one store per call, unbounded in a loop
    /// (loft#1155).  The vector twin kept the broad gate and stayed clean, which is exactly
    /// why `vector` was the control in that issue's own measurements.
    ///
    /// Both facts are required: the PREFIX says which kind of temp this is, and `skip_free`
    /// confirms the parser marked it as a view rather than an owner.  A capture that has the
    /// name the program wrote (`Box { h } =>` over a plain struct) is the same binding.
    #[must_use]
    pub fn is_overwritten_view(&self, v: u16) -> bool {
        if !self.is_skip_free(v) {
            return false;
        }
        let n = self.label(v);
        n.starts_with("_mv_") || n.starts_with("__ncc_") || self.pattern_captures.contains(&v)
    }

    pub fn is_skip_free(&self, v: u16) -> bool {
        self.variables[v as usize].skip_free
    }

    /// Does the deps PROXY say `v` owns its store, with the never-free veto discharged?
    ///
    /// The two obligations @FR-O-Proxy names, travelling together — which is the only way
    /// that rule permits the proxy to be read at a site that frees. `tp(v).depend().is_empty()`
    /// is the cheap stand-in for *"this binding owns its store"* and is unsound alone: a
    /// borrow whose dep list was never populated reads empty too, and answers "owner" for a
    /// borrower (loft#723). [`Self::is_skip_free`] is the veto that makes it safe, and its
    /// contract is *no ownership-derived free, in any spelling, for this binding*.
    ///
    /// **One home because the conjunction was written out at six free sites** — the arm's
    /// backing-store release in `parser/control.rs`, three ownership-TRANSITION frees and the
    /// drop-cascade hook in `scopes.rs`, and the move-elision shortcut in `state/codegen.rs`
    /// — each of which had to be found and taught the veto separately. That is how the
    /// pre-`Set` free in a loop body came to read the proxy without it, landing on the next
    /// iteration's store.
    ///
    /// ⚠ This is the PROXY, not the oracle. @FR-O-Oracle's independent derivation is
    /// `use_analysis::ownership_of`, which never consults `deps` — so the two can disagree,
    /// and 8.0 % of emitted frees rest on this predicate with the oracle having nothing to
    /// say (`make licence-census`).
    ///
    /// ⚠ Three sites that free on `deps` do NOT ask this question, and each is marked at its
    /// own site. `Scopes::tuple_owned_elem_frees` reads the proxy off a tuple ELEMENT's type
    /// and the veto off the CONTAINER binding — two subjects, which no predicate over one
    /// `v` can express. The two dep-STRIPPING sites in `Scopes::scan_set` read
    /// `!depend().is_empty()` as *"is there a dep list to strip"* rather than as an
    /// ownership answer; only their veto is this rule's obligation. Merging those onto this
    /// predicate would couple three questions that must stay free to differ.
    /// Is `v` a VECTOR the parser marked never-free that still carries deps — a borrowed view
    /// it holds rather than a store it owns?
    ///
    /// The complement of [`Self::proxy_says_owned`], and a notion in its own right: the veto
    /// says nobody frees this binding on an ownership derivation, and the non-empty dep list
    /// says there is something it still views.  A `_mv_` match-field binding is the shape.
    ///
    /// One home because two sites asked it independently — `Parser::ref_return`, deciding
    /// which arms need their borrow copied before the return, and
    /// `Parser::jo_copy_borrowed_arm_yield`, deciding whether to build the owned `mvcopy` —
    /// and both had to name three conditions to say one thing.
    #[must_use]
    pub fn is_marked_vector_borrow(&self, v: u16) -> bool {
        // @FR-O-Proxy asks free — read as the COMPLEMENT: a true answer says this binding is
        // a marked borrow, so no ownership-derived free is emitted for it.
        self.is_skip_free(v)
            // @FR-N-Shape — a SHAPE question answers alike for `τ` and `τ?`, and "is this a
            // vector" is one.  Both folded sites matched bare; peeling is measured
            // byte-identical over the corpus, so the fold keeps its meaning and the rule gets
            // its answer in the same step.
            && matches!(self.tp(v).base(), Type::Vector(_, _))
            && !self.tp(v).depend().is_empty()
    }

    #[must_use]
    pub fn proxy_says_owned(&self, v: u16) -> bool {
        // @FR-O-Proxy asks free — this IS the free question, and @FR-O-Override is the
        // conjunct beside it, which is the whole point of the predicate.
        //
        // loft#1486 — and a dep naming a GUARDED BACKING is not a borrow.  Derived rather than
        // stored: the append's conditional mint marks its backing `skip_free` (nobody frees it
        // but the local) and `inline_ref` (its null-init allocates nothing, because the mint
        // may not run), and those two together say the local owns whatever it NAMES on either
        // path.  Folded in HERE rather than at the free sites for the reason this predicate
        // exists — the conjunction was written out at six of them and each had to be taught
        // the veto separately, so a second spelling of the ownership half would drift the same
        // way.
        (self.tp(v).has_no_deps() || self.deps_are_guarded_backings(v)) && !self.is_skip_free(v)
    }

    /// Is `v` a text temp that STAGES a value across the statement or the return that reads
    /// it — a `??` coalesce subject (`__ncc_N`) or a return-delivery stage (`__ret_N`,
    /// `__ret_text_N`)?
    ///
    /// Such a temp is never-free for the scope-exit sweep — its value outlives the block the
    /// sweep would free it in — and is released by the pass that staged it, at the site that
    /// pass chose: the ncc-orphan pass right after the consuming statement, the return delivery
    /// once the bytes have moved into the caller's buffer.  @FR-O-Override names this as the ONE
    /// admissible free of a never-free binding — a release placed on a CONSUMPTION fact, never
    /// on the ownership proxy.
    /// Both facts are required, as in [`Self::is_overwritten_view`]: the PREFIX says which pass
    /// staged it, and `skip_free` that the pass did mark it.
    #[must_use]
    pub fn is_staged_text_temp(&self, v: u16) -> bool {
        if !self.is_skip_free(v) || !matches!(self.tp(v).base(), Type::Text(_)) {
            return false;
        }
        let n = self.label(v);
        n.starts_with("__ncc_") || n.starts_with("__ret_")
    }

    /// `@FR-O-Override`'s second admissible free: the IDENTITY-GUARDED release a pass places for
    /// a never-free binding it made — `OpFreeRefIfDistinct(v, witness)`, which releases `v`'s
    /// store only when it is not the one the witness holds.  Four passes place one: the
    /// owner witness (`__own_<v>`, `@FR-O-Witness`), a rebind parameter (one with a
    /// `__rbw_<v>` witness), the call-site snapshot of a local a `&` parameter may rebind (`__lift_N`)
    /// and the write-back of a call's result into an out-of-line field
    /// (`_written_back_N`, `@FR-B-OutOfLine`).  Like [`Self::is_staged_text_temp`], the name
    /// says which pass made the binding and `skip_free` that the pass did mark it.
    #[must_use]
    pub fn is_placed_identity_release(&self, v: u16, witness: u16) -> bool {
        if !self.is_skip_free(v) || witness == v {
            return false;
        }
        let n = self.name(v);
        let label = self.label(v);
        let w = self.label(witness);
        w.strip_prefix("__own_") == Some(n)
            // A rebind parameter's release sits under its witness's guard and names the
            // returned store as its own (`v` is freed unless it is what the call hands back).
            || self.find(VarName::made(&format!("__rbw_{n}"))).is_some()
            || label.starts_with("__lift_")
            || label.starts_with("_written_back_")
    }

    /// Mark a variable so that `get_free_vars` will not emit `OpFreeRef` for it.
    /// Used for borrowed references (e.g. par-loop result variables that point
    /// into the result vector store).
    /// Lift the never-free mark — the binding has stopped being the borrow it was marked for.
    ///
    /// Two callers, and they are the same fact in two passes: a view that is given a store of
    /// ITS OWN stops being a view, and a binding that owns a store must free it.
    /// `@FR-O-Override`'s contract is that a MARKED binding is never freed; this retires the
    /// marking rather than freeing around it.
    ///
    /// * `(B-View)`'s materialise — a view live across a disturbance of its container.
    ///   Stripping the deps without lifting the mark left a materialised `_mv_<field>_N`
    ///   holding a record nothing released: one leaked record per call on `--native`.
    /// * @PLN101's value-struct copy (`value_struct_copy`) — a view into a TAINTED local is
    ///   materialised for the same reason, and it inherited the same omission: the parser marks
    ///   the `??` temp `skip_free` because its subject is a borrowed place read, that pass makes
    ///   it an owner, and the stale mark suppressed the free.  `(v[0] ?? d)` on a value struct
    ///   leaked one record per evaluation, both backends (loft#1472).
    ///
    /// ⚠ The DEP LIST and this MARK are two spellings of one question — *does this variable own
    /// its store?* — so a site that changes the first owes the second.  Two passes have now
    /// learned that separately; a third that strips deps should call this rather than rediscover
    /// it.
    ///
    /// **Audited 2026-09-08, and the class is CONTAINED — measured, not assumed.**  24 sites in
    /// `src/` make a binding an owner (`make_independent`, or a `set_type` to `Deps::none()`).
    /// A source scan cannot judge them: most act on a variable that was never marked, so it
    /// reports 21 undischarged and cries wolf.  Nor can a state check at free time — "marked AND
    /// dep-empty" is a LEGITIMATE resting state, a borrow whose dep list nobody populated, which
    /// is the same proxy weakness `scripts/o_proxy_check.py` exists for.
    ///
    /// The decidable signal is the TRANSITION: a variable losing a dep while still marked.
    /// Instrumented at `make_independent` — its one home, so every caller is covered — 14 corpus
    /// files reach it (`_mv_*` from `(B-View)`'s materialise, `__ncc_*` from @PLN101's), and
    /// NONE of them leaks under `LOFT_STORES=warn`.  Every live transition is already followed by
    /// the clear.  So the two callers below are the whole of it today, and the instrument to
    /// re-run if a third pass starts stripping deps is that one: probe the transition, then ask
    /// the corpus whether it leaks.
    pub fn clear_skip_free(&mut self, v: u16) {
        self.variables[v as usize].skip_free = false;
    }

    #[track_caller]
    /// loft#1486 — does every dep of `v` name a GUARDED BACKING rather than a store somebody
    /// else owns?
    ///
    /// A guarded mint attaches its backing so the element writes can resolve it, and the mint
    /// itself may not run — so the dep list has to keep naming the backing while the OWNERSHIP
    /// answer is *yes on both paths*.  The two marks the guarded mint already sets are what
    /// separate the cases: `skip_free` says nobody but this local releases the backing, and
    /// `inline_ref` says its null-init allocates nothing because the mint is conditional.  A
    /// plain borrow's dep has neither.
    fn deps_are_guarded_backings(&self, v: u16) -> bool {
        // A REBOUND PARAMETER's backing carries the same two marks — `vector_db_init`'s rebind
        // arm sets them for its own reason — and its release is already emitted, as the
        // param's `OpFreeRefIfDistinct(v, witness)`.  Answering yes there is a SECOND free of
        // one store: measured on `87-p2-reassign-locality`, whose repeated-rebind cell read a
        // length of 0 where 3 is right.  The marks are the same; the mechanism is not, and
        // `rebind_orig` is what says which one set them.
        if self.rebind_orig(v).is_some() {
            return false;
        }
        let deps = self.tp(v).depend();
        !deps.is_empty()
            && deps.iter().all(|&d| {
                (d as usize) < self.variables.len()
                    && self.variables[d as usize].skip_free
                    && self.inline_ref_vars.contains(&d)
                    && self.label(d).starts_with("__vdb")
            })
    }

    #[track_caller]
    pub fn set_skip_free(&mut self, v: u16) {
        self.trace_flag("skip_free", v);
        if let Some(want) =
            crate::env_once!(@value Option<String>, std::env::var("LOFT_SKIPFREE_TRACE").ok())
            && (want == "*" || self.variables[v as usize].name == *want)
        {
            eprintln!(
                "[skip_free] {} (var={v}) in {} @ {}",
                want,
                self.name,
                std::panic::Location::caller()
            );
        }
        self.variables[v as usize].skip_free = true;
    }

    /// Mark a variable as captured by a closure.
    /// Suppresses the "never read" warning without affecting dead-assignment tracking.
    ///
    /// ⚠ This flag is LOAD-BEARING FOR CODEGEN as well as for diagnostics:
    /// [`rebind_must_mint`](Self::rebind_must_mint) reads it to deny in-place store reuse
    /// on a rebind (loft#1447).  Narrowing where it is set to quiet a warning would
    /// silently restore a wrong VALUE, not just a lint.
    #[track_caller]
    pub fn set_captured(&mut self, v: u16) {
        self.trace_flag("captured", v);
        self.variables[v as usize].captured = true;
    }

    /// No closure of this function keeps `v`: the one that does went to another function with a
    /// part of the body (`scopes::arm_bodies`).
    pub fn not_captured(&mut self, v: u16) {
        self.variables[v as usize].captured = false;
    }

    /// `LOFT_TRACE_VARFLAGS=<name>|*` — which line set a variable flag the image carries
    /// (`skip_free`, `value_const`, `inline_ref`, `captured`, `user_named`, `user_appended`,
    /// `copy_bound`): the flags `LOFT_REPORT_STATE` compares.  The function enclosing the
    /// printed line is the flag's REASON, which the reimplementation contract compares
    /// (`elab_gate.py` resolves it; the loft-written front end prints the name of the rule it
    /// mirrors in its place) — so every setter here is `#[track_caller]`, and a new writer of
    /// one of these flags goes through its setter.
    #[track_caller]
    fn trace_flag(&self, flag: &str, v: u16) {
        if let Some(want) =
            crate::env_once!(@value Option<String>, std::env::var("LOFT_TRACE_VARFLAGS").ok())
            && let Some(var) = self.variables.get(v as usize)
            && (want == "*" || var.name == *want)
        {
            eprintln!(
                "[varflag] {flag} {} (var={v}) in {} @ {}",
                var.name,
                self.name,
                std::panic::Location::caller()
            );
        }
    }

    /// `@FR-H-RefHome` — a stored reference names `v`'s record: its writes are seen through it.
    pub fn set_observed(&mut self, v: u16) {
        self.variables[v as usize].observed = true;
    }

    /// C18 step 3 — the head-node struct `v` lives in (`Variable::head_cell`), `u32::MAX` for none.
    #[must_use]
    pub fn head_cell(&self, v: u16) -> u32 {
        self.variables
            .get(v as usize)
            .map_or(u32::MAX, |x| x.head_cell)
    }

    /// C18 step 3 — store `v` as field `f` of a `cell` record from here on.
    pub fn set_head_cell(&mut self, v: u16, cell: u32, dense: bool) {
        if let Some(x) = self.variables.get_mut(v as usize) {
            x.head_cell = cell;
            x.head_dense = dense;
        }
    }

    /// `@C183` — head-node local `v` was declared dense (`Variable::head_dense`).
    #[must_use]
    pub fn head_dense(&self, v: u16) -> bool {
        self.variables.get(v as usize).is_some_and(|x| x.head_dense)
    }

    /// Undo [`Self::set_captured`]: every record that captured `v` took a copy instead
    /// (loft#1676, a yielded lambda's own stores), so the frame owns `v` again.
    pub fn clear_captured(&mut self, v: u16) {
        self.variables[v as usize].captured = false;
    }

    /// Register an existing variable as a work-reference so that `parse_code`
    /// inserts `Set(v, Null)` at the function body start.  This pre-reserves v
    /// in the outer scope, ensuring its frame slot survives inner-block FreeStack.
    /// `v` joins the work refs; its first claim this pass is its place in [`Self::work_claim`].
    fn note_work_ref(&mut self, v: u16) {
        self.work_refs.insert(v);
        if !self.work_claims.contains(&v) {
            self.work_claims.push(v);
        }
    }

    /// Move work ref `v`'s claim to just after `after`'s (to the front for `None`): a buffer a
    /// later step adds takes the place its site has among the claims the parse made
    /// (@PLN253 B7, `patch_callers_in`).
    pub fn reclaim_after(&mut self, v: u16, after: Option<u16>) {
        self.work_claims.retain(|&u| u != v);
        let at = after
            .and_then(|a| self.work_claims.iter().position(|&u| u == a))
            .map_or(0, |i| i + 1);
        self.work_claims.insert(at, v);
    }

    /// Where this pass claimed work ref `v` among the others: the source order of the sites,
    /// the same whichever callees pass 1 had declared, so a buffer's place follows its site
    /// in a build of the whole program and in a build of its file alone (@PLN253 B7).  `None`
    /// for a ref this pass never claimed.
    #[must_use]
    pub fn work_claim(&self, v: u16) -> Option<usize> {
        self.work_claims.iter().position(|&u| u == v)
    }

    pub fn add_to_work_refs(&mut self, v: u16) {
        self.note_work_ref(v);
    }

    /// Return true if `v` is a compiler-generated temporary — its
    /// name starts with `_`, which `Function::unique` reserves for
    /// the `_<kind>_<counter>` prefix (e.g. `_elm_N`, `_for_result_N`,
    /// `_vector_N`, `__ref_N`, `__vdb_N`).  User-declared loft
    /// variables cannot start with `_` (parser rejects such names),
    /// so this reliably distinguishes owned user locals from aliases
    /// and internal scratch slots that borrow storage from an
    /// enclosing container.
    #[must_use]
    /// Is `v` one of the compiler's own temporaries?  They are all `_`-prefixed, but a user's
    /// name may be too, so a variable a user identifier names is never one (loft#1834) — read
    /// as one, `fn f(_b: Box)` was handled as a temporary and a `_x` literal reading `_x` read the
    /// record its re-init had cleared.  A value-struct parameter's shadow (`__tp_<n>`,
    /// `@FR-F-ParamValue`) is not one either: it IS the parameter's value under another name,
    /// a user's variable to every bind that reads it.
    pub fn is_compiler_generated(&self, v: u16) -> bool {
        self.label(v).starts_with('_') && !self.is_value_param_shadow(v)
    }

    /// `@FR-H-Drop` — does temporary `v` hold the whole list a call answers while a part
    /// of it is read (`f()[0]!.l`)?  It views the call's buffer, `__ref_N`, and nothing else, so it
    /// is released where its scope ends, as a local the program wrote (`v = f()`) is.
    #[must_use]
    pub fn holds_answer(&self, v: u16) -> bool {
        let deps = self.tp(v).depend();
        crate::keys::answer_holder_enabled()
            && self.label(v).starts_with("__ref_p2_")
            && matches!(self.tp(v).base(), Type::Vector(_, _))
            && !deps.is_empty()
            && deps
                .iter()
                .all(|&d| d < self.count() && self.label(d).starts_with("__ref_"))
    }

    /// `@FR-B-Disturb` — is `v` a container no statement of the author's can name?  A temp of
    /// the lowering is; the `__closure` parameter is not: what a lambda reads through it are
    /// the places of the variables it captured, which its body writes by name.
    #[must_use]
    pub fn is_hidden_container(&self, v: u16) -> bool {
        self.is_compiler_generated(v) && !(self.is_argument(v) && self.label(v) == "__closure")
    }

    /// `@FR-F-ParamValue` (@C198) — is `v` a value-struct parameter's shadow: the local
    /// seeded with a copy of the parameter, read under the parameter's name
    /// (`Parser::value_param_seed`)?
    #[must_use]
    pub fn is_value_param_shadow(&self, v: u16) -> bool {
        // (A text or tuple shadow is `__tp_` too, of its own type; a boxed scalar's is `__bx_`.)
        let var = &self.variables[v as usize];
        var.promoted_from != u16::MAX
            && var.name.starts_with("__tp_")
            && matches!(var.type_def.base(), Type::Reference(_, _))
    }

    /// A hoisted write PLACE (`__place_N`): the address `@FR-E-Asgn-Compound` binds ONCE and
    /// reads and writes through, or a local's place borrowing its holder.  It names the record
    /// the write lands in, so it is never a value a bind may copy.
    #[must_use]
    pub fn is_place_temp(&self, v: u16) -> bool {
        self.is_compiler_generated(v) && self.label(v).starts_with("__place_")
    }

    /// `@FR-B-Ref-Write` — is `v` bound to a PLACE, which a write through `v` must reach: a `&`
    /// link the author wrote, the temp that carries a place to a `&` parameter, or a hoisted
    /// write place?  What it is bound to is then never read out of a copy.
    #[must_use]
    pub fn names_a_place(&self, v: u16) -> bool {
        self.is_place_temp(v)
            || self.is_amp_link(v)
            || self.is_amp_container_link(v)
            || self.is_place_argument_link(v)
            || (!self.is_argument(v) && matches!(self.tp(v).base(), Type::RefVar(_)))
    }

    /// The temp the parser holds a body's tail value in while the body's releases run.
    #[must_use]
    pub fn is_return_tail(&self, v: u16) -> bool {
        self.is_compiler_generated(v) && self.label(v).starts_with("__ret_tail_")
    }

    /// `@FR-T-Record` — does tuple variable `v`'s frame slot OWN its `text` members — each the
    /// tuple's own `String`, as a text local is?  A tuple the AUTHOR named and that is not a
    /// parameter does (`data::TUPLE_LOCAL_TEXT_OWNED`).  A by-value parameter borrows its
    /// members, as a text argument does; a compiler temp carries a tuple value through a
    /// lowering and keeps the borrowed layout that lowering was built for (a null-coalesce
    /// temp yields its value past its own scope).  The one answer both halves ask: the
    /// interpreter's slot layout and the scope pass's member frees.
    #[must_use]
    pub fn tuple_owns_text(&self, v: u16) -> bool {
        crate::data::TUPLE_LOCAL_TEXT_OWNED
            && (v as usize) < self.variables.len()
            && !self.is_argument(v)
            // A parameter's promoted copy (`__tp_<name>`) is the author's parameter, copied:
            // it owns its text like any tuple local the author named.  Recognised by its
            // NAME, which the IR store carries, not by `promoted_from`, which it does not —
            // a decoded program has to lay the copy out as its parse did.
            && (!self.is_compiler_generated(v) || self.label(v).starts_with("__tp_"))
            && matches!(self.tp(v).base(), Type::Tuple(_))
    }

    /// The parameters the signature of `d_nr` declares are named by the user (loft#1834) —
    /// including one the body never mentions.
    pub fn mark_declared_parameters(&mut self, data: &Data, d_nr: u32) {
        for v in 0..self.variables.len() {
            let var = &self.variables[v];
            if var.argument && Self::declared_parameter(data, d_nr, &var.name) {
                self.trace_flag("user_named", v as u16);
                self.variables[v].user_named = true;
            }
        }
    }

    /// The program's own `+=` wrote into `v`'s content (loft#1840) — see
    /// [`Variable::user_appended`].
    #[track_caller]
    pub fn mark_user_appended(&mut self, v: u16) {
        self.trace_flag("user_appended", v);
        if let Some(var) = self.variables.get_mut(v as usize) {
            var.user_appended = true;
        }
    }

    /// Did the program's own `+=` write into `v`'s content (loft#1840)?
    #[must_use]
    pub fn user_appended(&self, v: u16) -> bool {
        self.variables
            .get(v as usize)
            .is_some_and(|var| var.user_appended)
    }

    /// A whole-value bind copied a place into `v` (loft#1840) — see [`Variable::copy_bound`].
    #[track_caller]
    pub fn mark_copy_bound(&mut self, v: u16) {
        self.trace_flag("copy_bound", v);
        if let Some(var) = self.variables.get_mut(v as usize) {
            var.copy_bound = true;
        }
    }

    /// Did a whole-value bind copy a place into `v` (loft#1840)?  Never for a `&` link: an `=`
    /// through one writes the place it names (`(B-Ref)`), so the local holds no copy whatever
    /// its spelling, and an append through it lands where the link points.
    #[must_use]
    pub fn copy_bound(&self, v: u16) -> bool {
        self.variables.get(v as usize).is_some_and(|var| {
            var.copy_bound && !var.amp_link && !var.amp_container_link && !var.store_text_link
        })
    }

    /// `@FR-F-ParamValue` (@C198) — the value-struct parameter `v` is the shadow of: the local
    /// (`__tp_<name>`) a plain value-struct parameter's uses are renamed to, seeded with a copy
    /// of the argument at entry.  A question about what the body does with the parameter is
    /// asked of this local.  `None` for any other variable, a tuple's or a text's shadow included.
    #[must_use]
    pub fn param_copy_of(&self, v: u16, data: &Data) -> Option<u16> {
        let param = self.promoted_from(v);
        (param != u16::MAX
            && param < self.count()
            && self.is_argument(param)
            && matches!(self.tp(v).base(), Type::Reference(d, _) if data.is_value_struct(*d)))
        .then_some(param)
    }

    /// `@FR-B-Copy` — does `v` hold a COPY of the place it was bound from?  The parser's verdict
    /// ([`Self::copy_bound`]) or the scope pass's ([`Self::is_materialised`]): under the copy
    /// rule a plain bind the view walk could not prove unobservable is copied there, after the
    /// parser kept its dep.  The question the lost-write lints ask before they judge a write
    /// lost — a local neither answers for is a view, whose write reaches its source.
    #[must_use]
    pub fn holds_a_copy(&self, v: u16) -> bool {
        self.copy_bound(v) || self.is_materialised(v)
    }

    /// `v` is a pass-1 capture placeholder ([`Self::capture_placeholders`]).
    pub fn mark_capture_placeholder(&mut self, v: u16) {
        if (v as usize) < self.variables.len() {
            self.capture_placeholders.insert(v);
        }
    }

    /// Is `v` a pass-1 capture placeholder ([`Self::mark_capture_placeholder`])?
    #[must_use]
    pub fn is_capture_placeholder(&self, v: u16) -> bool {
        self.capture_placeholders.contains(&v)
    }

    /// Retire the capture placeholders the lambda's pass-2 `code` does not name.  On pass 2 a
    /// capture is read through the closure record, so such a placeholder names no storage and
    /// no code; the variable table keeps it only because the table carries over from pass 1.
    /// It keeps its index (nothing renumbers) and loses every flag its pass-1 reads gave it:
    /// `user_named`, `user_appended`, `value_const` and its deps.  The image then carries no
    /// conclusion about a variable nothing uses (@PLN91 R1: the self-hosted front end makes no
    /// placeholder).
    ///
    /// Each cleared flag is traced as `-<flag>` (`LOFT_TRACE_VARFLAGS`), so the reasons the
    /// contract compares are the rules behind the flags the image still carries: a reader
    /// drops the set it recorded for that variable.
    pub fn retire_capture_placeholders(&mut self, code: &Value) {
        let mut retired: Vec<u16> = self.capture_placeholders.iter().copied().collect();
        retired.sort_unstable();
        for v in retired {
            if code.reads_var(v) {
                continue;
            }
            if let Some(var) = self.variables.get(v as usize) {
                // The names and the flags in two lists: a code scanner taints a tuple whole by
                // a field named like a user name (`user_named`, a boolean), and then reports
                // the printed flag name as a logged secret.
                let names = ["-user_named", "-user_appended", "-value_const"];
                let was_set = [var.user_named, var.user_appended, var.value_const];
                for (flag, set) in names.into_iter().zip(was_set) {
                    if set {
                        self.trace_flag(flag, v);
                    }
                }
            }
            if let Some(var) = self.variables.get_mut(v as usize) {
                var.user_named = false;
                var.user_appended = false;
                var.value_const = false;
                var.type_def = var.type_def.without_deps();
            }
        }
    }

    /// The locals `code` does not name went with a part of the body to another function
    /// (`scopes::arm_bodies`), and what the parser marked on them went too: the table keeps their
    /// numbers alone.
    pub fn retire_unnamed(&mut self, code: &Value) {
        let mut named = vec![false; self.variables.len()];
        code.walk(&mut |n| {
            if let Some(v) = n.frame_var()
                && let Some(slot) = named.get_mut(v as usize)
            {
                *slot = true;
            }
        });
        for (var, named) in self.variables.iter_mut().zip(named) {
            if !named && !var.argument {
                var.user_named = false;
                var.user_appended = false;
                var.value_const = false;
                // (No pass may take it for a local of its type: a closure record nothing here
                // builds reads as one that borrows its captures.)
                var.type_def = crate::data::I32.clone();
            }
        }
    }

    /// A user identifier names `v` (loft#1834).
    #[track_caller]
    pub fn mark_user_named(&mut self, v: u16) {
        self.trace_flag("user_named", v);
        if let Some(var) = self.variables.get_mut(v as usize) {
            var.user_named = true;
        }
    }

    /// Does the program name `v` ([`Self::mark_user_named`])?
    #[must_use]
    pub fn is_user_named(&self, v: u16) -> bool {
        self.variables
            .get(v as usize)
            .is_some_and(|var| var.user_named)
    }

    /// Does `v` own the store it points at — i.e. may a site allocate into its
    /// slot and free it independently?
    ///
    /// ONE home for a fact three different derivations used to answer separately
    /// (loft#664): an empty dep list, an `_elm` NAME prefix match,
    /// and the structural "defined by `OpNewRecord`" scan.  Deps alone cannot
    /// carry it — a dep names the borrow SOURCE, so a borrow with no source
    /// VARIABLE (a vector inside an enum payload is addressed by a field DbRef)
    /// came back with an empty list and read as OWNING, which is a wrong answer
    /// rather than an unknown one.  So the two markers are read first and the deps
    /// only decide what they do not cover:
    ///
    /// - `inline_ref` — "borrow, don't allocate", set at every producer of a
    ///   non-owning slot (a vector-literal element, a lift temp, a rebind backing);
    /// - `skip_free` — the free-time half of the same fact;
    /// - otherwise a non-empty dep list means the value is a view of something
    ///   else, and a lone SELF dep is the owned-keyed-local marker.
    #[must_use]
    pub fn owns_store(&self, v: u16) -> bool {
        // `u16::MAX` reaches here from a file-scope construction with no destination
        // slot; report "does not own" so the caller allocates fresh, as `is_independent`
        // does for the same sentinel.
        if v as usize >= self.variables.len() {
            return false;
        }
        !self.is_inline_ref(v) && !self.is_skip_free(v) && self.is_independent(v)
    }

    /// @FR-L-CapHeap — must a whole-value REBIND of this local mint a FRESH store,
    /// rather than re-mint the one its slot already holds?
    ///
    /// Deliberately a separate predicate from [`owns_store`](Self::owns_store) rather
    /// than a widening of it.  `owns_store` answers who owes the FREE and is shared with
    /// the C backend (`c::body::generator`) so parser and codegen cannot drift (loft#664); changing what
    /// it means changes the free path.  This one asks only whether in-place REUSE is
    /// licensed, and the two answers differ for exactly one population: a captured heap
    /// local still owns its store, so `owns_store` is true, while a closure record built
    /// over it is a SECOND holder and in-place reuse is not licensed.
    ///
    /// `(L-CapHeap)` says the closure answers the value it was BUILT with, so re-minting
    /// the same store in place makes it answer the rebind instead — loft#1447, where a
    /// captured `d: C = C{5}` read 9 after `d = C{9}` while its nullable twin read 5.
    ///
    /// Every rebind, not only one after the build: `set_captured` runs when the closure
    /// BODY is parsed, so on pass 2 this is known for the whole function, and minting for
    /// a rebind that precedes the build is semantically identical to re-minting (nothing
    /// observes the store yet) at the cost of one allocation on a path that is, by
    /// construction, already building a closure.
    pub fn rebind_must_mint(&self, v: u16) -> bool {
        (v as usize) < self.variables.len()
            && self.is_captured(v)
            && crate::data::is_dbref(self.tp(v).base())
    }

    /// `@FR-R-InPlaceLiteral` `@FR-R-Demote` — did an earlier bind of `v` on this pass leave it VIEWING
    /// another variable's store ([`Variable::viewed`])?  The type keeps only the last bind's
    /// deps, so after `if c { r = b.tp; } else { r = fresh(); }` the slot reads as owning while
    /// on one path it still names `b`'s record: re-minting it in place (`r = T { … }`, and the
    /// demote's move, `(R-Demote)`) writes into `b`.  An upper bound, like `store_viewers`: a
    /// bind that is dead by the rebind still counts, which costs a fresh store, never a value.
    pub fn viewed_by_an_earlier_bind(&self, v: u16) -> bool {
        self.variables
            .get(v as usize)
            .is_some_and(|x| x.viewed.iter().any(|&d| d != v && d != u16::MAX))
    }

    /// Record that fn_ref variable `fn_ref` has its closure stored in `clos`.
    pub fn set_closure_var_of(&mut self, fn_ref: u16, clos: u16) {
        self.closure_var_map.insert(fn_ref, clos);
    }

    /// Return the closure variable number for a fn_ref variable, if any.
    /// loft#1869 — note that fn-ref local `fn_ref` is assigned `lambda` (a capturing lambda's
    /// definition), or `None` for any other value.  A local assigned one lambda only, in every
    /// assignment, keeps it; any other mix marks it as holding no one known lambda.
    pub fn note_fn_lambda(&mut self, fn_ref: u16, lambda: Option<u32>) {
        let l = lambda.unwrap_or(u32::MAX);
        self.fn_lambda_map
            .entry(fn_ref)
            .and_modify(|x| {
                if *x != l {
                    *x = u32::MAX;
                }
            })
            .or_insert(l);
    }

    /// loft#2929 — add what one more assignment may give fn-ref local `fn_ref`.  Asked while the
    /// body is parsed (`Parser::capture_chosen_closures`), so the numbers are the parser's.
    pub fn note_fn_sources(&mut self, fn_ref: u16, given: FnSources) {
        let entry = self.fn_sources.entry(fn_ref).or_default();
        for n in given.named {
            if n != fn_ref && !entry.named.contains(&n) {
                entry.named.push(n);
            }
        }
        for d in given.made {
            if !entry.made.contains(&d) {
                entry.made.push(d);
            }
        }
        entry.binds += 1;
        entry.opaque |= given.opaque;
        entry.plain |= given.plain;
        entry.unnamed |= given.unnamed;
    }

    /// Fn local `fn_ref` is handed on by `&`: it may hold any function.
    pub fn note_linked_fn(&mut self, fn_ref: u16) {
        self.fn_sources.entry(fn_ref).or_default().opaque = true;
    }

    /// What the assignments of `fn_ref` so far may have given it.
    pub fn fn_sources(&self, fn_ref: u16) -> Option<&FnSources> {
        self.fn_sources.get(&fn_ref)
    }

    /// loft#2929 — `name` holds the closure `fn_ref` was given first.  `fn_ref` was chosen from it
    /// then, as from any other local's.
    pub fn name_first_closure(&mut self, fn_ref: u16, name: u16) {
        let first = self.fn_sources.insert(
            fn_ref,
            FnSources {
                named: vec![name],
                binds: 1,
                ..Default::default()
            },
        );
        self.fn_sources.insert(name, first.unwrap_or_default());
        if !self.first_closures.contains(&(fn_ref, name)) {
            self.first_closures.push((fn_ref, name));
        }
    }

    /// loft#3007, `@FR-L-CapOne` — the locals of this frame that hold the values local `v` names a
    /// place in: `o` for `q = &o.i`, and `o` and `p` for `q = if c { o.i } else { p.i }` where the
    /// place owns a droppable.  None for a value of its own, which a plain bind of anything that can
    /// be copied is (`@FR-B-Copy`); `droppable` says what cannot.  A parameter's value is the
    /// caller's, and a hidden local is no name a lambda can capture, so it is walked through: a
    /// loop variable reads the walked vector through the loop's own name for it, and the value is
    /// the one that name holds (loft#3055, `Parser::name_loop_source`).
    pub fn viewed_values(&self, v: u16, droppable: &dyn Fn(&Type) -> bool, out: &mut Vec<u16>) {
        let named = |v: u16| -> Vec<u16> {
            // A loop variable over records is a place in the walked vector whatever it holds.
            let walks = self.was_loop_var(v) && matches!(self.tp(v).base(), Type::Reference(..));
            if !self.is_amp_link(v)
                && !self.is_amp_container_link(v)
                && !walks
                && !droppable(self.tp(v))
            {
                return Vec::new();
            }
            let mut deps = Vec::new();
            let mut hidden = self.tp(v).depend();
            let mut at = 0;
            while let Some(&r) = hidden.get(at) {
                at += 1;
                if r == v || r >= self.count() || self.is_argument(r) {
                    continue;
                }
                if self.label(r).starts_with('_') {
                    // The loop's own name for what it walks: the value is what that one names.
                    for d in self.tp(r).depend() {
                        if !hidden.contains(&d) {
                            hidden.push(d);
                        }
                    }
                } else if !matches!(self.tp(r).base(), Type::Function(..)) {
                    deps.push(r);
                }
            }
            deps
        };
        let mut seen = vec![v];
        let mut work = named(v);
        while let Some(r) = work.pop() {
            if seen.contains(&r) {
                continue;
            }
            seen.push(r);
            let through = named(r);
            if through.is_empty() && !out.contains(&r) {
                out.push(r);
            }
            work.extend(through);
        }
    }

    /// The pairs [`Function::name_first_closure`] made.
    pub fn first_closures(&self) -> &[(u16, u16)] {
        &self.first_closures
    }

    /// An instance's copy of the variable table names the instance's lambda where the template
    /// named `from` (`instantiate_template_lambda`): the fact follows the node it describes.
    pub fn remap_fn_lambda(&mut self, from: u32, to: u32) {
        for l in self.fn_lambda_map.values_mut() {
            if *l == from {
                *l = to;
            }
        }
    }

    /// The one capturing lambda fn-ref local `fn_ref` is ever assigned, if that is all it holds.
    pub fn fn_lambda_of(&self, fn_ref: u16) -> Option<u32> {
        self.fn_lambda_map
            .get(&fn_ref)
            .copied()
            .filter(|l| *l != u32::MAX)
    }

    pub fn closure_var_of(&self, fn_ref: u16) -> Option<u16> {
        self.closure_var_map.get(&fn_ref).copied()
    }

    pub fn inline_ref_references(&self) -> Vec<u16> {
        self.inline_ref_vars.iter().copied().collect()
    }

    /// Every `__ref_N` work-ref this table holds, in number order.
    pub fn work_ref_vars(&self) -> Vec<u16> {
        self.work_refs.iter().copied().collect()
    }

    /// `@FR-R-WorkBuffer` — `v` is a work-ref this caller mints for a callee's work buffer.
    pub fn mark_work_buffer_ref(&mut self, v: u16) {
        self.work_buffer_refs.insert(v);
    }

    /// `@FR-R-WorkBuffer`'s transitive clause — work-ref `v` became this function's own
    /// work-buffer parameter, so it leaves the sets of refs this frame mints for its callees.
    pub fn retire_work_buffer_ref(&mut self, v: u16) {
        self.work_buffer_refs.remove(&v);
        self.work_refs.remove(&v);
        self.variables[v as usize].caller_hidden_buf = false;
    }

    pub fn is_work_buffer_ref(&self, v: u16) -> bool {
        self.work_buffer_refs.contains(&v)
    }

    pub fn work_texts(&self) -> Vec<u16> {
        let mut res = Vec::new();
        for v in &self.work_texts {
            res.push(*v);
        }
        res
    }

    pub fn work_references(&self) -> Vec<u16> {
        let mut res = Vec::new();
        for v in &self.work_refs {
            res.push(*v);
        }
        res
    }

    /// Set the pre-assigned stack position for `var`.  Called once per argument during
    /// argument layout in `def_code`; the caller advances `stack.position` separately.
    pub fn set_stack_pos(&mut self, var: u16, pos: u16) {
        // After assign_slots has run (pre_assigned_pos != u16::MAX),
        // interpreter codegen should not move variables to a different slot.
        // Native codegen has its own slot management and may legitimately adjust.
        // This assertion is a diagnostic — it logs but does not block.
        #[cfg(debug_assertions)]
        {
            let v = &self.variables[var as usize];
            if v.pre_assigned_pos != u16::MAX
                && v.pre_assigned_pos != pos
                && !v.argument
                && crate::env_once!(std::env::var("LOFT_SLOT_LOG").is_ok())
            {
                eprintln!(
                    "[set_stack_pos] '{}' scope={}: assign_slots placed at {} but \
                     codegen is moving to {}",
                    v.name, v.scope, v.pre_assigned_pos, pos,
                );
            }
        }
        self.variables[var as usize].stack_pos = pos;
    }

    /// Plan-22 02d-vii follow-up — `LOFT_LOG=type_timeline:<varname>`
    /// trace.  Called from every site that mutates a variable's
    /// `type_def` field; logs to stderr when the env var matches the
    /// variable's name.  No-op fast path when the env var is unset
    /// or has a different value (one `env::var` read per call;
    /// type-mutations are rare).
    /// `#[track_caller]` so the timeline names the SOURCE LINE that rewrote the type.
    /// A dep list is overwritten, not merged (`Type::depending`), so "who wrote this
    /// dep last" is the whole question when a borrow points at the wrong variable
    /// (loft#666) — and the origin word alone ("depend") cannot answer it.
    #[track_caller]
    fn trace_type_change(&self, var_nr: u16, new_tp: &Type, origin: &str) {
        // `LOFT_AUDIT_RETYPE=1` — every retype on PASS 2 of a variable pass 1 had already typed
        // as a different SHAPE.  Pass 2 starts from pass 1's variable table, so such a retype
        // means pass 1 synthesised another type for the same expression (`@FR-T-Syn` asks for
        // one): the inferred join of `if c { Circle {…} } else { Sq {…} }` was typed by its
        // first arm on pass 1 and by the enum on pass 2 (D-types-22).  Not a user diagnostic —
        // it reports the compiler, like `LOFT_AUDIT_PASS1`.  `is_equal` keeps the refinements
        // pass 2 exists for quiet: an integer width, a borrow list.
        if crate::env_once!(std::env::var_os("LOFT_AUDIT_RETYPE").is_some())
            && !crate::diagnostics::IN_FIRST_PASS.load(std::sync::atomic::Ordering::Relaxed)
            && let Some(v) = self.variables.get(var_nr as usize)
            && !v.type_def.is_unknown()
            && !matches!(v.type_def.base(), Type::Null | Type::Never)
            && !crate::data::Data::type_has_unresolved(&v.type_def)
            && !v.type_def.is_equal(new_tp)
            // `is_equal` still compares a borrow list inside a tuple; a borrow is not a shape.
            && v.type_def.without_deps() != new_tp.without_deps()
            // A work buffer promoted to a `&` link of its own type is a lowering, not a retype.
            && !matches!(new_tp.base(), Type::RefVar(inner) if inner.is_equal(v.type_def.base()))
        {
            eprintln!(
                "[audit_retype] {origin} {file} {func}::{var}  {old:?}  ->  {new:?}",
                file = self.file,
                func = self.name,
                var = v.name,
                old = v.type_def,
                new = new_tp,
            );
        }
        let Some(target) = crate::log_config::type_timeline_target() else {
            return;
        };
        if (var_nr as usize) >= self.variables.len() {
            return;
        }
        let v = &self.variables[var_nr as usize];
        if !target.split(',').any(|t| t == v.name) {
            return;
        }
        eprintln!(
            "[type_timeline] fn={func} {name} (v_nr={v_nr}) {old:?} -> {new:?}  origin={origin} at {site}",
            func = self.name,
            name = v.name,
            v_nr = var_nr,
            old = v.type_def,
            new = new_tp,
            site = std::panic::Location::caller(),
        );
        // `LOFT_TIMELINE_BT=1` adds the stack behind that line.  The immediate caller is
        // often a shared helper (`change_var_type`'s adopt-deps branch rewrites a dep list
        // on behalf of whoever assigned), and the question is always which PARSE site is
        // behind it.
        if crate::env_once!(std::env::var_os("LOFT_TIMELINE_BT").is_some()) {
            eprintln!("{}", std::backtrace::Backtrace::force_capture());
        }
    }

    /// Record that pass 2 has rebuilt `var_nr`'s borrow list — `true` the FIRST time only.
    ///
    /// @C168: see [`Self::untyped_binds`].
    pub(crate) fn mark_untyped_bind(&mut self, var_nr: u16) {
        self.untyped_binds.insert(var_nr);
    }

    /// `@FR-O-Borrow-Final`: see [`Variable::unresolved_pass1_read`].
    pub(crate) fn mark_unresolved_pass1_read(&mut self, var_nr: u16) {
        if let Some(v) = self.variables.get_mut(var_nr as usize) {
            v.unresolved_pass1_read = true;
        }
    }

    /// @C168: was `var_nr` bound on pass 1 to a value of unknown type?
    pub(crate) fn is_untyped_bind(&self, var_nr: u16) -> bool {
        self.untyped_binds.contains(&var_nr)
    }

    /// loft#1466: see [`Self::pass2_rebuilt`].
    pub(crate) fn mark_pass2_rebuilt(&mut self, var_nr: u16) -> bool {
        self.pass2_rebuilt.insert(var_nr)
    }

    /// Record a pass-1 bind of `var_nr`: `untyped` when its value had no type yet while the
    /// local had one ([`Self::pass1_untyped_bind`]).
    pub(crate) fn note_pass1_bind(&mut self, var_nr: u16, untyped: bool) {
        if untyped {
            self.pass1_untyped_bind.insert(var_nr);
        } else {
            self.pass1_untyped_bind.remove(&var_nr);
        }
    }

    /// Whether `var_nr`'s latest pass-1 bind had no type yet.
    #[must_use]
    pub(crate) fn is_pass1_untyped_bind(&self, var_nr: u16) -> bool {
        self.pass1_untyped_bind.contains(&var_nr)
    }

    #[track_caller]
    /// The line of the first assignment that gave `var_nr` a nullable value, or 0.
    #[must_use]
    pub fn nullable_line(&self, var_nr: u16) -> u32 {
        self.variables
            .get(var_nr as usize)
            .map_or(0, |v| v.nullable_line)
    }

    /// Record `line` as the assignment that gave `var_nr` a nullable value, unless one did
    /// already ([`Self::nullable_line`]).
    pub(crate) fn note_nullable_line(&mut self, var_nr: u16, line: u32) {
        if let Some(v) = self.variables.get_mut(var_nr as usize)
            && v.nullable_line == 0
        {
            v.nullable_line = line;
        }
    }

    /// The signature's share of this table: the first `n` arguments, which lead it, under their
    /// numbers and names — what a caller reads of a function whose body another file holds
    /// (`headers::declaration`, @PLN249 B10).
    #[must_use]
    pub fn leading_arguments(&self, n: usize) -> Function {
        let n = self
            .variables
            .iter()
            .take_while(|v| v.argument)
            .count()
            .min(n);
        let mut f = Function::new(&self.name, &self.file);
        f.variables = self.variables[..n].to_vec();
        let keep = |m: &HashMap<String, u16>| -> HashMap<String, u16> {
            m.iter()
                .filter(|&(_, &v)| usize::from(v) < n)
                .map(|(k, &v)| (k.clone(), v))
                .collect()
        };
        f.names = keep(&self.names);
        f.made_names = keep(&self.made_names);
        f
    }

    /// Every variable's type, to renumber what the types name (`headers::map_definition`).
    pub fn for_each_type_mut(&mut self, mut f: impl FnMut(&mut Type)) {
        for v in &mut self.variables {
            f(&mut v.type_def);
        }
    }

    #[track_caller]
    pub fn set_type(&mut self, var_nr: u16, tp: Type) {
        self.trace_type_change(var_nr, &tp, "set_type");
        self.variables[var_nr as usize].type_def = tp;
    }

    /// Forget every variable's live interval, so `compute_intervals` can read a body that
    /// changed after it last ran (`value_record::rewrite_program`).  The walk only ever
    /// widens an interval, so a second walk over stale ones would keep the old extent.
    pub fn reset_intervals(&mut self) {
        for v in &mut self.variables {
            v.first_def = u32::MAX;
            v.last_use = 0;
        }
    }

    /// Reset every non-argument variable's `stack_pos` and
    /// `pre_assigned_pos` to `u16::MAX`.  Called by V1's
    /// `assign_slots` inline; V2's caller calls this explicitly
    /// before invoking `assign_slots_v2` so a stale state from
    /// an earlier pass does not leak.
    #[allow(dead_code)]
    pub fn reset_local_slots(&mut self) {
        for v in &mut self.variables {
            if !v.argument {
                v.stack_pos = u16::MAX;
                v.pre_assigned_pos = u16::MAX;
            }
        }
    }

    pub fn var_type(&self, var_nr: u16) -> &Type {
        &self.variables[var_nr as usize].type_def
    }

    /// Returns `true` when codegen has already emitted the first-allocation init opcodes
    /// for this variable (e.g. `OpText`, `OpConvRefFromNull`).  Used by A6.3 to replace
    /// the `stack_pos == u16::MAX` first-assignment guard in `generate_set`.
    pub fn is_stack_allocated(&self, var_nr: u16) -> bool {
        self.variables[var_nr as usize].stack_allocated
    }

    /// Mark `var_nr` as having been allocated on the stack (call once per variable,
    /// when the first-allocation init opcodes are emitted in `generate_set`).
    pub fn set_stack_allocated(&mut self, var_nr: u16) {
        self.variables[var_nr as usize].stack_allocated = true;
    }
}

pub fn size(tp: &Type, context: &Context) -> u16 {
    match tp {
        // @PLN25 slice (b): `Optional(τ)` shares its base's sentinel storage — same size.
        Type::Optional(inner) => size(inner, context),
        // A declared `size(N)` on an integer alias wins over the range heuristic
        // below, which only knows a 1 / 2 / 8 ladder and so has no way to express
        // 4.  For every alias that existed before this arm the two agree (`u8` /
        // `i8` force 1 and range to 1; `u16` / `i16` force 2 and range to 2; plain
        // `integer` forces nothing), so reading the declaration changes no
        // constant that was already being emitted — verified by a byte-identical
        // `loft introspect` over a corpus of all of them.  It is what makes a
        // 4-byte constant expressible at all, which the jump displacement needs.
        Type::Integer(s) if context == &Context::Constant && s.forced_size.is_some() => {
            u16::from(s.forced_size.expect("checked by the guard").get())
        }
        Type::Integer(s) if context == &Context::Constant && s.range() - 1 <= 256 => 1,
        Type::Integer(s) if context == &Context::Constant && s.range() - 1 <= 65536 => 2,
        Type::Boolean | Type::Enum(_, false, _) => 1,
        Type::Single | Type::Character => 4,
        Type::Integer(_) | Type::Float => 8,
        Type::Function(..) => 20, // Phase 2c: 8B d_nr (i64) + 12B closure DbRef
        Type::Text(_) if context == &Context::Variable => size_of::<String>() as u16,
        Type::Text(_) => size_of::<&str>() as u16,
        Type::RefVar(_)
        | Type::Reference(_, _)
        | Type::Vector(_, _)
        | Type::Index(_, _, _)
        | Type::Hash(_, _, _)
        | Type::Sorted(_, _, _)
        | Type::Enum(_, true, _)
        | Type::Radix(_, _, _)
        | Type::Trie(_, _, _)
        | Type::Iterator(..) => size_of::<DbRef>() as u16,
        // A tuple LOCAL's slot holds its own text members (`data::TUPLE_LOCAL_TEXT_OWNED`).
        Type::Tuple(elems) => crate::data::element_stack_size_in(
            &Type::Tuple(elems.clone()),
            crate::data::TUPLE_LOCAL_TEXT_OWNED && context == &Context::Variable,
        ) as u16,
        _ => 0,
    }
}

/// Stack alignment (in bytes) a value of type `tp` requires so that an
/// `addr`/`addr_mut::<T>` into the eval stack / frame slot forms a sound,
/// aligned reference.
///
/// Unlike [`size`], this is **not** context-dependent: stack `text` is
/// either an align-8 `String` (Variable context) or an align-8 `Str`
/// (otherwise) — both contain a raw pointer, so 8 either way.  This is
/// deliberately STRONGER than `data::element_align` (which aligns the
/// record-stored `Str` to 4); records keep their own weaker layout on
/// the `element_align` path and are unaffected.  Not meaningful for
/// `Context::Constant` (byte-packed bytecode operands) — callers only
/// use it for stack/frame layout.
// S3: called by the aligned V2 allocator (`slots_v2::assign_slots_v2`).
pub fn align(tp: &Type) -> u8 {
    match tp {
        // @PLN25: `Optional(τ)` shares its base's sentinel storage — same align as the
        // base (mirrors `size`, which already peels). Missing this aligned an `integer?`
        // stack slot to 1 instead of 8 → misaligned i64 reference → UB/SIGSEGV.
        Type::Optional(inner) => align(inner),
        Type::Boolean | Type::Enum(_, false, _) => 1,
        Type::Single | Type::Character => 4,
        Type::Integer(_) | Type::Float | Type::Function(..) => 8,
        // String (Variable) and Str (otherwise) both hold a raw pointer → align 8.
        Type::Text(_) => 8,
        Type::RefVar(_)
        | Type::Reference(_, _)
        | Type::Vector(_, _)
        | Type::Index(_, _, _)
        | Type::Hash(_, _, _)
        | Type::Sorted(_, _, _)
        | Type::Enum(_, true, _)
        | Type::Radix(_, _, _)
        | Type::Trie(_, _, _)
        | Type::Iterator(..) => 4, // DbRef = u16 + u32 + u32 → align 4
        // @PLN114 — a stack tuple's alignment is the strongest alignment ITS OWN
        // elements need on the stack, so recurse through THIS function rather than
        // the record table.  `data::element_stack_align` gives `Text` 4 (the record's
        // weaker `Str` rule); on the stack a `Str` holds a raw pointer and needs 8, as
        // the doc above says.  Taking the record answer left `(P, text)` locals
        // 4-aligned and landed the `Str` on a 4-mod-8 address — real UB, caught by
        // `stack_align_guard` once the matrices joined its sweep.
        Type::Tuple(elems) => elems.iter().map(align).max().unwrap_or(1),
        _ => 1,
    }
}

pub use crate::call_frames::aligned_stack_step;

#[cfg(test)]
mod align_tests {
    use super::*;

    // The stack-alignment table.  Text is align-8
    // (both `String` and `Str` hold a raw pointer); small types stay tight
    // (align 1/4) so they pack into the holes alignment leaves.
    #[test]
    fn align_values_for_stack_layout() {
        assert_eq!(align(&Type::Text(Deps::none())), 8);
        assert_eq!(align(&Type::Boolean), 1);
        assert_eq!(align(&Type::Character), 4);
        assert_eq!(align(&Type::Single), 4);
        assert_eq!(align(&Type::Float), 8);
        assert_eq!(align(&crate::data::I64), 8);
    }

    // The eval-TOS step — every advance rounds up to
    // the 8-byte max-alignment so typed writes always land on their boundary.
    #[test]
    fn aligned_stack_step_contract() {
        assert_eq!(aligned_stack_step(1), 8);
        assert_eq!(aligned_stack_step(4), 8);
        assert_eq!(aligned_stack_step(8), 8);
        assert_eq!(aligned_stack_step(12), 16);
        assert_eq!(aligned_stack_step(16), 16);
        assert_eq!(aligned_stack_step(0), 0);
    }
}

#[cfg(test)]
mod loop_binding_dep_tests {
    use super::Function;
    use crate::data::{Deps, Type};
    use crate::lexer::Lexer;

    /// loft#950 — a `for` binding whose type pass 1 got RIGHT-SHAPED but DEPLESS must adopt
    /// pass 2's dep-carrying answer.
    ///
    /// The binding is a view into the collection it iterates, so the dep is what stops scope
    /// exit freeing a store it does not own.  `loop_variable` used to adopt only when pass 1
    /// left the slot `Unknown`, and a known-but-depless type is not unknown — so the right
    /// answer was computed on pass 2 and discarded, and moros' client freed its `Client`
    /// store at the exit of `for wc in st.tcams`.
    ///
    /// ⚠ Asserted on the PREDICATE rather than through a program, deliberately.  Whether
    /// pass 1 knows the dep is a property of the whole program — every reduction of the
    /// reported function stayed green because pass 1 happened to know it there — so a
    /// script-level guard would be pinning the luck, not the rule.
    #[test]
    fn a_depless_pass1_binding_adopts_pass2s_dep() {
        let mut lexer = Lexer::default();
        let mut f = Function::new("t", "t.loft");
        let bare = Type::Reference(7, Deps::none());
        let with_dep = Type::Reference(7, Deps::frame1(3));

        let first = f.loop_variable(crate::variables::VarName::written("wc"), &bare, &mut lexer);
        let again = f.loop_variable(
            crate::variables::VarName::written("wc"),
            &with_dep,
            &mut lexer,
        );
        assert_eq!(first, again, "the same loop must reuse its binding slot");
        assert!(
            f.tp(again).deps_ref().is_some_and(|d| !d.is_empty()),
            "a binding over a view must carry the collection's dep, or its scope exit frees              a store it only borrows (loft#950)"
        );
    }

    /// The other direction, so the adoption cannot be written as "always take the newer
    /// type": a binding that already carries a dep keeps it when a depless type arrives.
    #[test]
    fn a_binding_that_has_a_dep_does_not_lose_it() {
        let mut lexer = Lexer::default();
        let mut f = Function::new("t", "t.loft");
        let with_dep = Type::Reference(7, Deps::frame1(3));
        let bare = Type::Reference(7, Deps::none());

        let v = f.loop_variable(
            crate::variables::VarName::written("wc"),
            &with_dep,
            &mut lexer,
        );
        let again = f.loop_variable(crate::variables::VarName::written("wc"), &bare, &mut lexer);
        assert_eq!(v, again);
        assert!(
            f.tp(again).deps_ref().is_some_and(|d| !d.is_empty()),
            "a dep already established must not be dropped by a later depless type"
        );
    }

    /// D-own-8 — a value that borrows TWO sources must record BOTH.
    ///
    /// `pick = if c { a } else { b }` aliases whichever arm runs, so the binding's dep list
    /// is the union.  `Function::change_var_type` used to adopt it with
    /// `for on in type_def.depend() { self.depend(var_nr, on); }`, and `depend` REPLACES
    /// the list (`Type::depending` → `with_deps(Deps::frame1(on))`) — so the loop kept only
    /// the LAST dep and the other source was recorded nowhere.
    ///
    /// ⚠ Asserted on the predicate, not through a program, for the reason the two tests
    /// above give and one more of its own: the collapse has no observable symptom.  Probed
    /// with the dropped source going out of scope first, under `LOFT_POISON` and
    /// `LOFT_STRICT_STORES`, the answer is correct — something downstream keeps it alive.
    /// A script-level guard would therefore assert nothing, while the FACT is plainly
    /// wrong, and the fact is what every free-placement decision reads.
    #[test]
    fn a_binding_that_borrows_two_sources_records_both() {
        let mut lexer = Lexer::default();
        let mut f = Function::new("t", "t.loft");
        let one = Type::Vector(Box::new(Type::Float), Deps::frame1(3));
        let v = f.loop_variable(crate::variables::VarName::written("pick"), &one, &mut lexer);

        // The join's union: this value borrows BOTH 3 and 4.
        let both = Type::Vector(Box::new(Type::Float), Deps::frame(vec![3, 4]));
        f.change_var_type(v, &both, &crate::data::Data::new(), &mut lexer);

        let deps = f.tp(v).depend();
        assert!(
            deps.contains(&3) && deps.contains(&4),
            "a two-source borrow must keep both deps, got {deps:?} — the lost one is a \
             store nothing records as borrowed"
        );
    }

    /// The complement, so the fix cannot be written as "always widen": an EMPTY incoming
    /// dep list leaves the established deps alone.  The loop this replaced did nothing for
    /// an empty list, and "the types agree, adopt the deps" never meant "and drop what you
    /// had" — clearing here would free a store the binding still views.
    #[test]
    fn an_empty_incoming_dep_list_does_not_clear_the_established_ones() {
        let mut lexer = Lexer::default();
        let mut f = Function::new("t", "t.loft");
        let with_dep = Type::Vector(Box::new(Type::Float), Deps::frame1(3));
        let v = f.loop_variable(
            crate::variables::VarName::written("held"),
            &with_dep,
            &mut lexer,
        );

        let bare = Type::Vector(Box::new(Type::Float), Deps::none());
        f.change_var_type(v, &bare, &crate::data::Data::new(), &mut lexer);

        assert!(
            f.tp(v).depend().contains(&3),
            "a depless incoming type must not clear an established dep"
        );
    }
}

/// Does this compiler-internal local OWN the store of the literal it accumulates?
///
/// `__vdb_N` (a vector literal's backing record) and `__kvb_N` (loft#703's keyed twin) are
/// both FUNCTION-scoped for the same reason: the accumulator owns the store it builds, so
/// the function-exit sweep is what frees it.  Every other `__` local either owns nothing or
/// has its own emission path.
///
/// One home because a coroutine asks it TWICE — which locals become struct fields that
/// survive a resume, and which are pre-declared at method scope — and both sites spelled it
/// as a bare `starts_with("__vdb")`.  A keyed literal could not reach a generator at all
/// until `yield` was given its expected type, and the moment it could, the local it
/// mints was declared inside one `match` arm and read from another (rustc E0425).
#[must_use]
pub fn owns_literal_backing_store(name: &str) -> bool {
    name.starts_with("__vdb") || name.starts_with("__kvb")
}

/// Is `name` the temp a null DISCHARGE hoists its subject into — `__ncc_N` for `e ?? d` and
/// `e?`, `_ncr_N` for `e!`, `e ?? panic(…)` and `e ?? return|break|continue`?
///
/// The temp is the subject's value wearing a compiler name, so its type is the subject's as
/// pass 2 types it, deps included (`@FR-B-View`: a struct element read through a discharge
/// is a view of the container).  The two families are one notion with two spellings, and
/// only `__ncc_` carries the `__` prefix [`Function::add_variable`] reads as "generated":
/// asked by spelling alone, a `_ncr_` temp kept pass 1's type — `Unknown(S)` where `S` was
/// declared below its holder, resolved to a dep-less `ref(S)` between the passes — and so
/// was read as an OWNER, and its scope-exit free released the store of the struct whose
/// vector it views.
#[must_use]
pub fn is_discharge_hoist_name(name: &str) -> bool {
    name.starts_with("__ncc_") || name.starts_with("_ncr_")
}

/// `LOFT_LINK_ALL_NARROW=1`: treat every narrow integer local as linked, so the linked
/// representation is exercised by every program rather than by the few that write a `&` to
/// one.  Read once per process.
pub(crate) fn link_all_narrow() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        crate::env_once!(std::env::var("LOFT_LINK_ALL_NARROW").is_ok_and(|v| v == "1"))
    })
}
