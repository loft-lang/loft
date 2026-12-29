// Copyright (c) 2022 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I62 — IR data model (Value/Type/Data)

//! Hold all definitions
//! Those are the combinations of types, records, and routines.
//! Many definitions can hold fields of their own, a routine
//! has parameters that behave very similarly to fields.

// These structures are rather inefficient right now, but they are the basis
// for a far more efficient database design later.
#![allow(dead_code)]

use crate::diagnostics::{Diagnostics, Level, diagnostic_format};
use crate::keys::Key;
use crate::lexer::Lexer;

// Re-export Position so external consumers (tests, integrations) can
// construct / pattern-match positions without depending on the private
// `lexer` module.
pub use crate::lexer::Position;
use crate::variables::Function;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::{Debug, Display, Formatter};
use std::io::{Result, Write};
use std::num::NonZeroU8;

/// [`Data`]'s definition index: a NAME → every definition bound under it, one per source.
///
/// Keyed by the name alone, so a lookup hashes once and reads the bound sources off a
/// short inline list.  `def_nr` asks for the current source and falls back to the stdlib,
/// and under a `(name, source)` key that fallback was a second hash and probe for every
/// stdlib name a program uses — 1.7 M lookups per compile of the large front-end corpus,
/// 8 % of its instructions (@PLN166 B6).  Most names are bound in exactly one source;
/// `rest` allocates only for a name an import aliases into a second one.
pub(crate) struct DefIndex {
    by_name: crate::fxhash::FxHashMap<String, DefSources>,
    /// Bumped by every mutation; a remembered answer is valid only under the generation
    /// it was read in, which invalidates the whole memo in O(1).
    generation: u32,
    /// The answers `get_or_std` gave last, direct-mapped by the asked name's ADDRESS.
    /// The passes after the parse ask for the same literal names once per node they
    /// visit (`data.def_nr("OpCopyRecord")` — 163 distinct literals over 795 sites, 1.2 M
    /// of the 1.7 M lookups per compile), and by then the index does not change again, so an
    /// address-keyed memo answers without hashing or probing.  A slot keeps the name's
    /// bytes and compares them on a hit, so a heap buffer freed and reused at the same
    /// address with other contents cannot be mistaken for the name it held.
    remembered: Box<[Slot]>,
}

impl Clone for DefIndex {
    /// A clone starts with a cold memo: the slots are per-index scratch, never state.
    fn clone(&self) -> Self {
        DefIndex {
            by_name: self.by_name.clone(),
            generation: self.generation,
            remembered: Self::empty_memo(),
        }
    }
}

/// One remembered answer of [`DefIndex::get_or_std`]; `nr` is `u32::MAX` for "unbound".
#[derive(Clone, Copy, PartialEq, Eq)]
struct Remembered {
    generation: u32,
    nr: u32,
    source: u16,
    len: u8,
    name: [u64; REMEMBERED_WORDS],
}

/// A memo slot any thread may read or write without a lock — a `Data` is shared read-only
/// across threads (`fuzz_oracle`'s parsed stdlib), so the memo cannot be a `Cell`.  Word 0 is
/// a sequence, odd while a write is in progress; words 1–6 are the payload.  A reader that
/// sees the sequence odd, or moved between its two reads, has read a torn slot and treats
/// it as a miss; a writer that finds another write in progress skips its own.
struct Slot([std::sync::atomic::AtomicU64; 1 + 2 + REMEMBERED_WORDS]);

/// The longest name a slot remembers, in `u64` words; a longer one is looked up every time.
const REMEMBERED_WORDS: usize = 4;
const REMEMBERED_NAME: usize = REMEMBERED_WORDS * 8;
/// Slots in the memo — a power of two, so the slot of an address is a mask.
const REMEMBERED_SLOTS: usize = 1024;

impl Slot {
    fn empty() -> Self {
        // Generation `u32::MAX` is never current (`mutated` skips it), so an empty slot
        // cannot hit.
        Slot(std::array::from_fn(|i| {
            std::sync::atomic::AtomicU64::new(if i == 1 { u64::from(u32::MAX) << 32 } else { 0 })
        }))
    }

    fn read(&self) -> Option<Remembered> {
        use std::sync::atomic::Ordering::{Acquire, Relaxed};
        let sequence = self.0[0].load(Acquire);
        if sequence & 1 == 1 {
            return None;
        }
        let w1 = self.0[1].load(Relaxed);
        let w2 = self.0[2].load(Relaxed);
        let name = std::array::from_fn(|i| self.0[3 + i].load(Relaxed));
        std::sync::atomic::fence(Acquire);
        if self.0[0].load(Relaxed) != sequence {
            return None;
        }
        Some(Remembered {
            generation: (w1 >> 32) as u32,
            nr: w1 as u32,
            source: (w2 >> 32) as u16,
            len: w2 as u8,
            name,
        })
    }

    fn write(&self, r: Remembered) {
        use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
        let sequence = self.0[0].load(Relaxed);
        if sequence & 1 == 1
            || self.0[0]
                .compare_exchange(sequence, sequence + 1, Acquire, Relaxed)
                .is_err()
        {
            return;
        }
        self.0[1].store((u64::from(r.generation) << 32) | u64::from(r.nr), Relaxed);
        self.0[2].store((u64::from(r.source) << 32) | u64::from(r.len), Relaxed);
        for (i, w) in r.name.iter().enumerate() {
            self.0[3 + i].store(*w, Relaxed);
        }
        self.0[0].store(sequence + 2, Release);
    }
}

/// The sources one name is bound in, each with its definition number.
#[derive(Clone)]
struct DefSources {
    first: (u16, u32),
    rest: Vec<(u16, u32)>,
}

impl DefSources {
    fn get(&self, source: u16) -> Option<u32> {
        if self.first.0 == source {
            return Some(self.first.1);
        }
        self.rest
            .iter()
            .find(|(s, _)| *s == source)
            .map(|&(_, nr)| nr)
    }

    fn slot(&mut self, source: u16) -> Option<&mut u32> {
        if self.first.0 == source {
            return Some(&mut self.first.1);
        }
        self.rest
            .iter_mut()
            .find(|(s, _)| *s == source)
            .map(|(_, nr)| nr)
    }

    fn iter(&self) -> impl Iterator<Item = (u16, u32)> + '_ {
        std::iter::once(self.first).chain(self.rest.iter().copied())
    }
}

impl Default for DefIndex {
    fn default() -> Self {
        DefIndex {
            by_name: crate::fxhash::FxHashMap::default(),
            generation: 0,
            remembered: Self::empty_memo(),
        }
    }
}

impl DefIndex {
    fn empty_memo() -> Box<[Slot]> {
        (0..REMEMBERED_SLOTS).map(|_| Slot::empty()).collect()
    }

    /// Every remembered answer is stale from here on.
    fn mutated(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if self.generation == u32::MAX {
            // The wrap-around would let a slot written 4 billion mutations ago read as
            // current again; a fresh memo costs nothing at that rate.
            self.remembered = Self::empty_memo();
            self.generation = 0;
        }
    }

    /// The definition `name` is bound to in `source`, exactly that source.
    pub(crate) fn get(&self, name: &str, source: u16) -> Option<u32> {
        self.by_name.get(name)?.get(source)
    }

    /// `source` first, then the stdlib — one hash of the name for both, and none at all
    /// for a name asked again from the same address since the index last changed.
    pub(crate) fn get_or_std(&self, name: &str, source: u16) -> Option<u32> {
        let bytes = name.as_bytes();
        if bytes.len() > REMEMBERED_NAME {
            return self.lookup_or_std(name, source);
        }
        let slot = &self.remembered[Self::slot_of(bytes.as_ptr(), source)];
        let mut copy = [0u8; REMEMBERED_NAME];
        copy[..bytes.len()].copy_from_slice(bytes);
        let asked = std::array::from_fn(|i| {
            u64::from_ne_bytes(copy[i * 8..i * 8 + 8].try_into().expect("eight bytes"))
        });
        if let Some(seen) = slot.read()
            && seen.generation == self.generation
            && seen.source == source
            && seen.len as usize == bytes.len()
            && seen.name == asked
        {
            return (seen.nr != u32::MAX).then_some(seen.nr);
        }
        let nr = self.lookup_or_std(name, source);
        slot.write(Remembered {
            generation: self.generation,
            nr: nr.unwrap_or(u32::MAX),
            source,
            len: bytes.len() as u8,
            name: asked,
        });
        nr
    }

    fn slot_of(at: *const u8, source: u16) -> usize {
        // A literal's address is 8- or 16-byte aligned more often than not, so the low
        // bits carry nothing; the multiply spreads the rest over the slots.
        let mixed = ((at as usize) >> 3).wrapping_mul(0x9E37_79B9) ^ (source as usize);
        mixed & (REMEMBERED_SLOTS - 1)
    }

    fn lookup_or_std(&self, name: &str, source: u16) -> Option<u32> {
        let bound = self.by_name.get(name)?;
        bound.get(source).or_else(|| {
            if source == STD_SOURCE {
                None
            } else {
                bound.get(STD_SOURCE)
            }
        })
    }

    pub(crate) fn contains(&self, name: &str, source: u16) -> bool {
        self.get(name, source).is_some()
    }

    /// The definition `name` was FIRST bound to, in whichever source.
    pub(crate) fn first_bound(&self, name: &str) -> Option<u32> {
        self.by_name.get(name).map(|b| b.first.1)
    }

    /// Every definition `name` is bound to, whichever source binds it.
    pub(crate) fn every(&self, name: &str) -> impl Iterator<Item = u32> + '_ {
        self.by_name
            .get(name)
            .into_iter()
            .flat_map(|b| b.iter().map(|(_, nr)| nr))
    }

    /// Bound in ANY source.
    pub(crate) fn contains_name(&self, name: &str) -> bool {
        self.by_name.contains_key(name)
    }

    /// Bind `name` in `source`, replacing an existing binding; answers what it replaced.
    pub(crate) fn insert(&mut self, name: &str, source: u16, nr: u32) -> Option<u32> {
        self.mutated();
        if let Some(bound) = self.by_name.get_mut(name) {
            if let Some(slot) = bound.slot(source) {
                return Some(std::mem::replace(slot, nr));
            }
            bound.rest.push((source, nr));
        } else {
            self.by_name.insert(
                name.to_string(),
                DefSources {
                    first: (source, nr),
                    rest: Vec::new(),
                },
            );
        }
        None
    }

    /// Bind `name` in `source` unless it already is: an existing binding stays.
    pub(crate) fn insert_if_absent(&mut self, name: &str, source: u16, nr: u32) {
        if !self.contains(name, source) {
            self.insert(name, source, nr);
        }
    }

    pub(crate) fn remove(&mut self, name: &str, source: u16) -> Option<u32> {
        self.mutated();
        let bound = self.by_name.get_mut(name)?;
        let removed = if bound.first.0 == source {
            let nr = bound.first.1;
            if bound.rest.is_empty() {
                self.by_name.remove(name);
                return Some(nr);
            }
            bound.first = bound.rest.remove(0);
            nr
        } else {
            let at = bound.rest.iter().position(|(s, _)| *s == source)?;
            bound.rest.remove(at).1
        };
        Some(removed)
    }

    pub(crate) fn clear(&mut self) {
        self.mutated();
        self.by_name.clear();
    }

    /// Every binding as `(name, source, def_nr)`, in no particular order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, u16, u32)> + '_ {
        self.by_name
            .iter()
            .flat_map(|(name, bound)| bound.iter().map(move |(s, nr)| (name.as_str(), s, nr)))
    }
}

static OPERATORS: &[&str] = &[
    "OpAdd", "OpMin", "OpMul", "OpDiv", "OpRem", "OpPow", "OpNot", "OpBitNot", "OpLand", "OpLor",
    "OpEor", "OpSLeft", "OpSRight", "OpEq", "OpNe", "OpLt", "OpLe", "OpGt", "OpGe", "OpAppend",
    "OpConv", "OpCast",
];

/// Is the operator definition `name` a member of the family `op` (`OpNe` → `OpNeInt`, `OpNeRef`)?
/// A member is the family's name followed by its type's, which starts with a capital letter, or
/// the family's name alone.  A plain prefix test also took `OpNewRecord` into `!=`, `OpRemove…`
/// into `%`, `OpLength…` into `<=` and `OpGet…` into `>=`, where an operand that fitted their
/// first parameters reached them: `p != 1` built a record.
fn op_family_member(name: &str, op: &str) -> bool {
    name.strip_prefix(op)
        .is_some_and(|rest| rest.chars().next().is_none_or(char::is_uppercase))
}

pub static I32: Type = Type::Integer(IntegerSpec::signed32());

/// Full-width integer (post-2c, 8 bytes, i64 range up to u32::MAX bound).
/// Produced by the parser when it sees `long`, `integer limit(..., > i32::MAX)`,
/// or an integer literal whose magnitude exceeds i32::MAX.  At rest: i64.
///
/// Phase 2c round 10c — replaces the former `Type::Long` variant.  The `max`
/// field can't hold full i64::MAX (it's u32), so u32::MAX is used as a
/// "wide" sentinel; all downstream code just observes "max - min >= 256"
/// and picks 8-byte storage.
pub static I64: Type = Type::Integer(IntegerSpec::wide());

/// @PLN22 Phase 2 — source numbering: `STD_SOURCE` (0) = the stdlib prelude AND
/// the home of program-global synthetic wrappers (`__tuple<…>`, `__fn_ref`,
/// `main_vector<…>`); `MAIN_SOURCE` (1) = the user's main program; 2.. = imported
/// libraries.  The main file gets its OWN source (not the prelude's) so a user
/// definition can shadow a prelude name — bare names resolve current-source-first
/// with a fallback to `STD_SOURCE`, while `std::Name` reaches the prelude.
pub const STD_SOURCE: u16 = 0;
/// See [`STD_SOURCE`] for the full source-numbering scheme.
pub const MAIN_SOURCE: u16 = 1;
/// The block name of a field read of an OPEN generic instance (`Parser::TV_FIELD`, @PLN165
/// D5): `[Int(open instance), Int(field), receiver]`, lowered per instance.  Named here so a
/// lower layer can recognise one without naming the parser.
pub const TV_FIELD: &str = "tvfield";
/// The block of a call to an overload set that each generic's instance decides
/// (`Parser::TV_SELECT`).
pub(crate) const TV_SELECT: &str = "tvselect";

/// One source's name-visibility summary, for `--show-resolution`.
pub struct SourceView {
    pub nr: u16,
    /// Display name: the file the source's definitions came from, or the library
    /// name a `use` bound it under.
    pub name: String,
    /// Definitions whose own source this is.
    pub defined: usize,
    /// Names REACHABLE from this source — its own plus every import alias.  The gap
    /// between the two columns is what an import buys, and an import fault shows up
    /// here as the gap closing.
    pub visible: usize,
}

/// One import alias: a name reachable from `into_source` whose definition lives in
/// `from_source`.  Derived from `def_names` rather than from the import log, so the
/// section reports what the table ACTUALLY holds — which is the thing that went
/// missing when a rebuild could not reproduce it.
pub struct AliasView {
    pub name: String,
    pub into_source: u16,
    pub from_source: u16,
    pub def_nr: u32,
}

/// One applied import, retained so a `def_names` rebuild can replay it.
/// `name` is `None` for a wildcard `use lib;` / `use lib::*`, or
/// `Some((name, bind))` for a selective `use lib::name [as bind]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppliedImport {
    pub lib_source: u16,
    pub into_source: u16,
    pub name: Option<(String, String)>,
    /// `pub use`: what this import binds passes on to whoever imports
    /// `into_source`.  A plain `use` binds for `into_source`'s own use only (@C98).
    pub public: bool,
}

pub use crate::narrow::{IntegerSpec, NarrowIntKind};

#[derive(Debug, PartialEq, Clone)]
pub struct Block {
    pub name: &'static str,
    pub operators: Vec<Value>,
    pub result: Type,
    pub scope: u16,
    /// Bytes to pre-claim for small variables (≤ 8 B) at block entry via `OpReserveFrame`.
    /// Computed by `assign_slots`; 0 until then.
    pub var_size: u16,
}

/// A value that can be assigned to attributes on a definition of instance
#[derive(Debug, PartialEq, Clone)]
pub enum Value {
    Null,
    /// Line number inside the source file
    Line(u32),
    /// Source span wrapper (plan-07 phase 1, decision A).
    /// Wraps a single fault-prone IR node with its source `Position`.
    /// Walkers should treat this as a transparent passthrough that
    /// updates the walker's `current_span` so diagnostics raised
    /// while recursing into `inner` carry the correct file:line:col.
    /// Codegen mirrors the entry pc into `Definition.source_spans`
    /// so phase 3's pc→span lookup can run.
    ///
    /// Both `Position` and the inner `Value` are heap-boxed together
    /// to keep `size_of::<Value>()` at 32 bytes — `Position` carries a
    /// `String` and would otherwise grow the enum by 8 bytes,
    /// affecting every `Vec<Value>` allocation in the IR.
    Span(Box<(Position, Value)>),
    Int(i32),
    /// Enum value and database type
    Enum(u8, u16),
    Boolean(bool),
    /// A range
    Float(f64),
    Long(i64),
    Single(f32),
    Text(String),
    /// Call an outside routine with values.
    Call(u32, Vec<Value>),
    /// Call a function through a runtime function reference stored in a local variable.
    CallRef(u16, Vec<Value>),
    /// Call a closure function that allows access to the original stack
    // CCall(Box<Value>, Vec<Value>),
    /// Block with steps and last variable claimed before it.
    Block(Box<Block>),
    /// A block that will be inserted in the outer block and thus not form its own scope.
    /// A block that will be inserted in the outer block and thus not form its own scope.
    Insert(Vec<Value>),
    /// Read variable or parameter from stack (nr relative to current function start).
    Var(u16),
    /// Set a variable with an expressions
    Set(u16, Box<Value>),
    // / Read a variable from the closure stack instead of the current function
    // CVar(u32),
    // / Set a closure variable outside the current function
    // CSet(u32, Box<Value>),
    /// Return from a routine with optionally a Value
    Return(Box<Value>),
    /// Break out of the n-th loop
    Break(u16),
    /// Continue the n-th loop
    Continue(u16),
    /// Conditional statement
    If(Box<Value>, Box<Value>, Box<Value>),
    /// Loop through the block till Break is encountered
    Loop(Box<Block>),
    // / Closure function value with a def-nr and
    // Closure(u32, u32),
    /// Drop the returned value of a call
    Drop(Box<Value>),
    /// An iterator (name, create, next, `extra_init`)
    /// `extra_init` is `Value::Null` for non-text loops, or `v_set(index_var`, 0) for text loops.
    Iter(u16, Box<Value>, Box<Value>, Box<Value>),
    /// Key structure
    Keys(Vec<Key>),
    /// T1.2: Tuple literal — elements are evaluated left-to-right onto contiguous stack slots.
    Tuple(Vec<Value>),
    // T1.4: Read element idx of tuple variable var_nr.
    TupleGet(u16, u16),
    // T1.4: Write value to element idx of tuple variable var_nr.
    TuplePut(u16, u16, Box<Value>),
    // CO1.3c: Yield a value from a generator function.
    Yield(Box<Value>), // @F34 — coroutines / generators (yield, yield from)
    // Construct a 16-byte fn-ref on the stack: push d_nr (4B via OpConstInt)
    // then push the closure DbRef (12B via OpVarRef of clos_var_nr). No new opcode.
    FnRef(i32, u16, Box<Type>), // @F23 — function references as first-class values
    // P215: project the d_nr (i64, first 8B of slot) from a fn-ref Var.
    // Used when writing a captured non-capturing fn-ref into a 4B-int
    // field (closure record) — the source's closure DbRef is the null
    // sentinel and is dropped, so only the d_nr needs writing.
    // - Interp codegen: `OpVarInt(var_pos)` — the dispatcher
    //   (`fill.rs::var_int`) reads 8B from the slot regardless of the
    //   variable's declared type.
    // - Native codegen: `(var_<name>.0 as i64)` — projects the u32
    //   d_nr from the (u32, DbRef) tuple and widens to i64.
    FnRefDnr(u16),
    /// Parallel { arm1; arm2; } — each arm runs concurrently.
    Parallel(Vec<Value>),
    /// A "raw expression": a pre-emitted expression string a code
    /// generator would splice in verbatim.
    ///
    /// **Not produced by the parser** nor by any pass; the walkers
    /// (scopes.rs liveness, pre_eval.rs, parser passes) cover it with
    /// their catch-all `_ =>` arms.
    RawExpr(String),
}

#[allow(dead_code)]
impl Value {
    #[must_use]
    pub fn str(s: &str) -> Value {
        Value::Text(s.to_string())
    }

    /// @PLN88 keystone — turn a user integer VALUE into an IR constant with the
    /// compact-or-wide encoding: a value that fits i32 stays the compact 4-byte
    /// `Value::Int`, a larger one routes to `Value::Long` (i64) instead of silently
    /// truncating via `as i32`.  This is "i32 in the IR, outside the i64": the runtime
    /// is already i64 and every reader widens `Int` via `i64::from`, so only the
    /// CONSTRUCTION of a user value can truncate — use this at every such site
    /// (const-fold results, `float as integer`, computed bounds/defaults).
    ///
    /// Do NOT use it for compiler METADATA emitted as `Value::Int` (def / type / field
    /// numbers, sizes, line numbers, char codes): those are inherently small and stay
    /// the compact `Int` — widening them is the IR bloat @PLN88 deliberately avoids.
    /// Mirrors the lexer's `ret_number` literal selection (`src/lexer.rs`).
    #[must_use]
    pub fn int_const(v: i64) -> Value {
        match i32::try_from(v) {
            Ok(n) => Value::Int(n),
            Err(_) => Value::Long(v),
        }
    }

    #[must_use]
    pub fn is_op(&self, op: u32) -> bool {
        if let Value::Call(func, _) = self {
            return *func == op;
        }
        false
    }

    /// Plan-07 phase 1 — wrap a fault-prone IR construction with its
    /// source position.  Walkers see `Span(box (pos, inner))` and
    /// recurse into `inner` while remembering `pos` as the
    /// `current_span` for any diagnostic raised inside.  Codegen
    /// records the entry pc → pos mapping in `Definition.source_spans`
    /// (phase-1 step 1.D), which phase 3's pc→span table consumes.
    ///
    /// Caller must capture `pos` from the lexer at the *exact* token
    /// the diagnostic should point to (e.g. the `/` of a binary
    /// division), not at whatever the lexer drifted to while parsing
    /// the inner construct.
    #[must_use]
    pub fn with_span(pos: Position, inner: Value) -> Value {
        Value::Span(Box::new((pos, inner)))
    }

    /// Read a `Value::Span`'s `Position`.  Returns `None` for any
    /// other variant.  Convenience for codegen / renderer that asks
    /// "what's the span of the IR node I'm about to lower?".
    #[must_use]
    pub fn span_pos(&self) -> Option<&Position> {
        if let Value::Span(b) = self {
            Some(&b.0)
        } else {
            None
        }
    }

    /// Renumber frame variable `from` to `to` throughout this IR: every `Var`, `Set`,
    /// `CallRef`, tuple and iterator variable, and the frame deps of every block's result type.
    /// A `Call`'s first field is a definition, not a variable, and is left alone.  The caller
    /// renumbers the variable table's own type deps in tandem.
    /// The frame variables this IR names, each once, in the order a walk of it meets them —
    /// the nodes [`Self::renumber_frame_var`] renumbers.  A function's variables in this order are
    /// numbered by its code alone, whatever order its passes created them in (@PLN253 B7).
    pub fn frame_vars_in_order(&self, seen: &mut Vec<bool>, out: &mut Vec<u16>) {
        self.frame_vars_walk(seen, out, false, &[]);
    }

    /// [`Self::frame_vars_in_order`] passing over a `Set` of a value that names no variable —
    /// the null inits the scope pass puts at a body's head in variable-number order, which would
    /// number every variable by that order again: such a variable is met where the body first
    /// uses it.  A call of one of `frees` (the releases, `scopes::buffers::free_ops`) names no
    /// use either: the releases stand in an order of their own.
    pub fn frame_vars_by_use(&self, seen: &mut Vec<bool>, out: &mut Vec<u16>, frees: &[u32]) {
        self.frame_vars_walk(seen, out, true, frees);
    }

    fn names_no_var(&self) -> bool {
        let mut seen = Vec::new();
        let mut out = Vec::new();
        self.frame_vars_walk(&mut seen, &mut out, false, &[]);
        out.is_empty()
    }

    fn frame_vars_walk(
        &self,
        seen: &mut Vec<bool>,
        out: &mut Vec<u16>,
        skip_inits: bool,
        frees: &[u32],
    ) {
        let mut note = |v: u16| {
            let i = v as usize;
            if i >= seen.len() {
                seen.resize(i + 1, false);
            }
            if !seen[i] {
                seen[i] = true;
                out.push(v);
            }
        };
        match self {
            Value::Var(n) => note(*n),
            Value::Set(_, inner) if skip_inits && inner.names_no_var() => {}
            Value::Call(d, _) if frees.contains(d) => {}
            Value::Set(v, inner) => {
                note(*v);
                inner.frame_vars_walk(seen, out, skip_inits, frees);
            }
            Value::CallRef(v, xs) => {
                note(*v);
                for x in xs {
                    x.frame_vars_walk(seen, out, skip_inits, frees);
                }
            }
            Value::Call(_, xs) | Value::Insert(xs) | Value::Tuple(xs) | Value::Parallel(xs) => {
                for x in xs {
                    x.frame_vars_walk(seen, out, skip_inits, frees);
                }
            }
            Value::Block(bl) | Value::Loop(bl) => {
                for op in &bl.operators {
                    op.frame_vars_walk(seen, out, skip_inits, frees);
                }
            }
            Value::If(c, t, e) => {
                c.frame_vars_walk(seen, out, skip_inits, frees);
                t.frame_vars_walk(seen, out, skip_inits, frees);
                e.frame_vars_walk(seen, out, skip_inits, frees);
            }
            Value::Return(inner) | Value::Drop(inner) | Value::Yield(inner) => {
                inner.frame_vars_walk(seen, out, skip_inits, frees);
            }
            Value::Span(b) => b.1.frame_vars_walk(seen, out, skip_inits, frees),
            Value::Iter(v, a, b, c) => {
                note(*v);
                a.frame_vars_walk(seen, out, skip_inits, frees);
                b.frame_vars_walk(seen, out, skip_inits, frees);
                c.frame_vars_walk(seen, out, skip_inits, frees);
            }
            Value::TupleGet(v, _) | Value::FnRef(_, v, _) => note(*v),
            Value::TuplePut(v, _, inner) => {
                note(*v);
                inner.frame_vars_walk(seen, out, skip_inits, frees);
            }
            _ => {}
        }
    }

    /// The result type of each block this value comes out of as its tail: the block, then its
    /// last operation, through both arms of an `if`.
    pub fn tail_results(&mut self, f: &mut dyn FnMut(&mut Type)) {
        match self {
            Value::Block(bl) => {
                f(&mut bl.result);
                if let Some(last) = bl.operators.last_mut() {
                    last.tail_results(f);
                }
            }
            Value::If(_, t, e) => {
                t.tail_results(f);
                e.tail_results(f);
            }
            Value::Insert(xs) => {
                if let Some(last) = xs.last_mut() {
                    last.tail_results(f);
                }
            }
            Value::Return(inner) => inner.tail_results(f),
            Value::Span(b) => b.1.tail_results(f),
            _ => {}
        }
    }

    /// The local the node itself names, its children apart: a walk reaches the node under a
    /// `Span` by itself, and every other node names none, or only through a child.  A function
    /// value that keeps nothing (`FnRef` at `u16::MAX`) names no local either.
    #[must_use]
    pub fn frame_var(&self) -> Option<u16> {
        match self {
            Value::FnRef(_, u16::MAX, _) => None,
            Value::Var(v)
            | Value::Set(v, _)
            | Value::CallRef(v, _)
            | Value::FnRef(_, v, _)
            | Value::FnRefDnr(v)
            | Value::TupleGet(v, _)
            | Value::TuplePut(v, _, _)
            | Value::Iter(v, ..) => Some(*v),
            _ => None,
        }
    }

    pub fn renumber_frame_var(&mut self, from: u16, to: u16) {
        match self {
            Value::Var(n) if *n == from => *n = to,
            Value::Set(v, inner) => {
                if *v == from {
                    *v = to;
                }
                inner.renumber_frame_var(from, to);
            }
            // `CallRef`'s first field is the fn-ref VARIABLE (remap it); `Call`'s is a
            // def_nr (a definition, NOT a variable — leave it). Missing the CallRef var
            // desyncs it from the swapped variable table → codegen's `generate_call_ref`
            // reads a non-`Function` slot and panics (loft-lang/loft#568 default-on).
            Value::CallRef(v, xs) => {
                if *v == from {
                    *v = to;
                }
                for x in xs {
                    x.renumber_frame_var(from, to);
                }
            }
            Value::Call(_, xs) | Value::Insert(xs) | Value::Tuple(xs) | Value::Parallel(xs) => {
                for x in xs {
                    x.renumber_frame_var(from, to);
                }
            }
            Value::Block(bl) | Value::Loop(bl) => {
                bl.result.renumber_frame_deps(from, to);
                for op in &mut bl.operators {
                    op.renumber_frame_var(from, to);
                }
            }
            Value::If(c, t, e) => {
                c.renumber_frame_var(from, to);
                t.renumber_frame_var(from, to);
                e.renumber_frame_var(from, to);
            }
            Value::Return(inner) | Value::Drop(inner) | Value::Yield(inner) => {
                inner.renumber_frame_var(from, to);
            }
            Value::Span(b) => b.1.renumber_frame_var(from, to),
            Value::Iter(v, a, b, c) => {
                if *v == from {
                    *v = to;
                }
                a.renumber_frame_var(from, to);
                b.renumber_frame_var(from, to);
                c.renumber_frame_var(from, to);
            }
            Value::TupleGet(v, _) | Value::FnRefDnr(v) => {
                if *v == from {
                    *v = to;
                }
            }
            Value::TuplePut(v, _, inner) => {
                if *v == from {
                    *v = to;
                }
                inner.renumber_frame_var(from, to);
            }
            Value::FnRef(_, v, ty) => {
                if *v == from {
                    *v = to;
                }
                ty.renumber_frame_deps(from, to);
            }
            _ => {}
        }
    }

    /// Plan-07 phase 1, step 1.B.0 — see through any number of nested
    /// `Value::Span` wrappers and return the inner non-Span node.
    ///
    /// Every second-pass site that pattern-matches a specific Value
    /// variant (`if let Value::Call(...) = code`, etc.) must call
    /// `code.unspan()` first.  Without this, the per-site wraps in
    /// 1.B.1+ silently break optimisations that rely on the unwrapped
    /// shape.  See the plan doc for the audit list.
    ///
    /// `Span` may nest in principle (e.g. a nested struct field
    /// access wrapped at multiple parser layers); the recursion
    /// flattens any depth.  In practice depth is 1.
    #[must_use]
    pub fn unspan(&self) -> &Value {
        if let Value::Span(b) = self {
            b.1.unspan()
        } else {
            self
        }
    }

    /// The variable a call through a FUNCTION VALUE goes through, where this node is one: `a(1)`, or
    /// the same call of a value read off a field or an element (`h.go(1)`, `v[0]!(1)`), which is
    /// held in a temporary of its own ahead of the call (`fn_call_tmp`).  The one question every
    /// reader of such a call asks, so that neither spelling is missed (loft#2984).
    #[must_use]
    pub fn value_call(&self) -> Option<u16> {
        match self.unspan() {
            Value::CallRef(f, _) => Some(*f),
            Value::Block(bl) if bl.name == "fn_call_tmp" => match bl.operators.last()?.unspan() {
                Value::CallRef(f, _) => Some(*f),
                _ => None,
            },
            _ => None,
        }
    }

    /// Mutable counterpart of `unspan()` — returns `&mut` to the inner
    /// non-Span node, for sites that need to rewrite the wrapped value
    /// in place (e.g. compound-assignment LHS rewrites).
    #[must_use]
    pub fn unspan_mut(&mut self) -> &mut Value {
        if let Value::Span(b) = self {
            b.1.unspan_mut()
        } else {
            self
        }
    }

    /// Pass-2 keystone (STABILITY_PASS2.md): the ONE place that knows
    /// `Value`'s tree shape.  Calls `f` once per direct child expression.
    /// Every traversal derives from this — the match is exhaustive on
    /// purpose (no wildcard), so a new `Value` variant forces a decision
    /// here and every walker inherits the edge.
    pub fn for_each_child<'a>(&'a self, f: &mut impl FnMut(&'a Value)) {
        match self {
            Value::Span(b) => f(&b.1),
            Value::Call(_, items)
            | Value::CallRef(_, items)
            | Value::Insert(items)
            | Value::Tuple(items)
            | Value::Parallel(items) => items.iter().for_each(&mut *f),
            Value::Block(bl) | Value::Loop(bl) => bl.operators.iter().for_each(&mut *f),
            Value::Set(_, inner)
            | Value::Return(inner)
            | Value::Drop(inner)
            | Value::Yield(inner)
            | Value::TuplePut(_, _, inner) => f(inner),
            Value::If(c, t, e) => {
                f(c);
                f(t);
                f(e);
            }
            Value::Iter(_, a, b, c) => {
                f(a);
                f(b);
                f(c);
            }
            // Leaves — no child expressions.
            Value::RawExpr(_)
            | Value::Null
            | Value::Line(_)
            | Value::Int(_)
            | Value::Enum(_, _)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Long(_)
            | Value::Single(_)
            | Value::Text(_)
            | Value::Var(_)
            | Value::Break(_)
            | Value::Continue(_)
            | Value::Keys(_)
            | Value::TupleGet(_, _)
            | Value::FnRef(_, _, _)
            | Value::FnRefDnr(_) => {}
        }
    }

    /// Pre-order search: does `pred` hold on this node or any descendant?
    /// `Span` wrappers are transparent — `pred` never sees them, so node
    /// predicates match on the bare variants.
    pub fn any_node<'a>(&'a self, pred: &mut impl FnMut(&'a Value) -> bool) -> bool {
        if let Value::Span(b) = self {
            return b.1.any_node(pred);
        }
        if pred(self) {
            return true;
        }
        let mut found = false;
        self.for_each_child(&mut |c| {
            if !found && c.any_node(pred) {
                found = true;
            }
        });
        found
    }

    /// Mutable twin of [`Value::for_each_child`] — the same exhaustive
    /// child-edge enumeration, kept adjacent so the two matches cannot
    /// drift (a new variant breaks both).
    pub fn for_each_child_mut(&mut self, f: &mut impl FnMut(&mut Value)) {
        match self {
            Value::Span(b) => f(&mut b.1),
            Value::Call(_, items)
            | Value::CallRef(_, items)
            | Value::Insert(items)
            | Value::Tuple(items)
            | Value::Parallel(items) => items.iter_mut().for_each(&mut *f),
            Value::Block(bl) | Value::Loop(bl) => bl.operators.iter_mut().for_each(&mut *f),
            Value::Set(_, inner)
            | Value::Return(inner)
            | Value::Drop(inner)
            | Value::Yield(inner)
            | Value::TuplePut(_, _, inner) => f(inner),
            Value::If(c, t, e) => {
                f(c);
                f(t);
                f(e);
            }
            Value::Iter(_, a, b, c) => {
                f(a);
                f(b);
                f(c);
            }
            // Leaves — no child expressions.
            Value::RawExpr(_)
            | Value::Null
            | Value::Line(_)
            | Value::Int(_)
            | Value::Enum(_, _)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Long(_)
            | Value::Single(_)
            | Value::Text(_)
            | Value::Var(_)
            | Value::Break(_)
            | Value::Continue(_)
            | Value::Keys(_)
            | Value::TupleGet(_, _)
            | Value::FnRef(_, _, _)
            | Value::FnRefDnr(_) => {}
        }
    }

    /// Pre-order mutable visitor: calls `f` on this node, then on every
    /// descendant of whatever the node is AFTER `f` ran (so a node `f`
    /// replaces wholesale gets its replacement's children visited).
    /// Unlike the read-side walkers, `f` SEES `Span` nodes (it may want to
    /// replace them); descent still enters the wrapped value.
    pub fn map_nodes(&mut self, f: &mut impl FnMut(&mut Value)) {
        f(self);
        self.for_each_child_mut(&mut |c| c.map_nodes(f));
    }

    /// Is this expression tree deeper than `limit`, every node counted — `Span` wrappers too,
    /// because the recursive passes after the parser descend through them one call each?  The
    /// descent stops at `limit`, so a tree too deep for those passes is answered with at most
    /// `limit` small frames and no allocation (the parser asks this of every body).
    #[must_use]
    pub fn deeper_than(&self, limit: usize) -> bool {
        if limit == 0 {
            return true;
        }
        let mut deeper = false;
        self.for_each_child(&mut |c| {
            if !deeper && c.deeper_than(limit - 1) {
                deeper = true;
            }
        });
        deeper
    }

    /// Pre-order visitor: calls `f` on this node and every descendant.
    /// `Span` wrappers are transparent, matching [`Value::any_node`].
    pub fn walk<'a>(&'a self, f: &mut impl FnMut(&'a Value)) {
        if let Value::Span(b) = self {
            return b.1.walk(f);
        }
        f(self);
        self.for_each_child(&mut |c| c.walk(f));
    }

    /// Does this expression read (or name) variable `v` anywhere?  The ONE
    /// reads-var predicate — it replaced `scopes::value_reads_var` and two
    /// `value_mentions_var` copies whose hand-rolled descents had drifted
    /// apart (#330's predicate hole).  Deliberately conservative: `Set` /
    /// `TuplePut` targets count, a `FnRef`'s closure work var counts, a
    /// `CallRef`'s callee var counts — every consumer fails safe on a
    /// too-wide answer (a suppressed free), never on a too-narrow one (a
    /// premature free of a store the RHS still reads).
    pub fn reads_var(&self, v: u16) -> bool {
        self.any_node(&mut |n| n.names_var_here(v))
    }

    /// Does THIS node name variable `v` — the node itself, not its subtree?
    ///
    /// The arm list is the one [`Value::reads_var`] asks over the whole subtree, and it lives
    /// here so the two cannot drift: a walk that needs to know WHERE a naming stands (under a
    /// loop, inside a particular call position) cannot use the recursive form, and writing
    /// the arms a second time is how a spelling gets missed — a `Set` names its target with
    /// no `Var` child, and so do `TupleGet`, `TuplePut`, `CallRef`, `Iter` and the two
    /// fn-ref forms.
    #[must_use]
    pub fn names_var_here(&self, v: u16) -> bool {
        self.var_named_here() == Some(v)
    }

    /// The variable THIS node names, if any — the same arm list, answered as the variable
    /// rather than asked about one, for a walk that collects every variable a subtree names.
    #[must_use]
    pub fn var_named_here(&self) -> Option<u16> {
        match self {
            Value::Var(x)
            | Value::Set(x, _)
            | Value::TupleGet(x, _)
            | Value::TuplePut(x, _, _)
            | Value::FnRefDnr(x)
            | Value::CallRef(x, _)
            | Value::Iter(x, _, _, _)
            | Value::FnRef(_, x, _) => Some(*x),
            _ => None,
        }
    }

    /// The TAIL expression of this value: descends `Span` wrappers and the
    /// last operator of `Block` / `Insert` sequences (skipping trailing
    /// `Line` position markers, which are never values).  Stops at `If` —
    /// branch policy belongs to the caller.  Pass-3 keystone: the tail
    /// walkers in scopes / emit / control each hand-rolled this descent
    /// with drifted arm sets (one missed `Insert`, two missed `Span`, none
    /// skipped `Line`).
    pub fn tail(&self) -> &Value {
        match self {
            Value::Span(b) => b.1.tail(),
            Value::Block(bl) => bl
                .operators
                .iter()
                .rev()
                .find(|v| !matches!(v.unspan(), Value::Line(_)))
                .map_or(self, Value::tail),
            Value::Insert(ops) => ops
                .iter()
                .rev()
                .find(|v| !matches!(v.unspan(), Value::Line(_)))
                .map_or(self, Value::tail),
            _ => self,
        }
    }

    /// The frame variable an accessor expression is rooted at: `Var(h)`
    /// itself, or the first argument of an accessor chain
    /// (`OpGetField(OpGetField(h, …), …)`).  `None` for shapes with no
    /// single var root (literals, fresh allocations inside blocks).
    pub fn base_var(&self) -> Option<u16> {
        match self.unspan() {
            Value::Var(v) => Some(*v),
            Value::Call(_, args) => args.first().and_then(Value::base_var),
            _ => None,
        }
    }

    /// Is this a PLACE that produces a heap `DbRef` — a variable, or an
    /// accessor chain (`OpGetField` / `OpGetVector` / `OpVectorRef`) rooted at
    /// one?  Such an expression is pure address arithmetic over a store
    /// somebody else owns: it allocates nothing and delivers into no return
    /// buffer, so its value lives only on the evaluation stack.  The `&`
    /// argument check and the loft#754 tail hoist both ask this question.
    pub fn is_place_read(&self, data: &Data) -> bool {
        match self.unspan() {
            Value::Var(_) => true,
            Value::Call(d_nr, args) => {
                let def = data.def(*d_nr);
                if def.returned_ref {
                    // @FR-B-RefType-Return — a place-returning call produces a caller DbRef.
                    return true;
                }
                let name = def.name();
                (name == "OpGetField" || name == "OpGetVector" || name == "OpVectorRef")
                    && args.first().is_some_and(|a| a.is_place_read(data))
            }
            Value::CallRef(v_nr, _) => {
                // @FR-B-RefType-Return — a call through a `fn(...) -> &T` value produces a DbRef.
                let _ = v_nr;
                false
            }
            Value::Block(bl) if bl.name == "place_ref_call" || bl.name == "place_ref_ret" => {
                Self::place_ref_call_inner(self).is_some_and(|c| c.is_place_read(data))
            }
            _ => false,
        }
    }

    /// `@FR-C-Var`, `@FR-B-Ref-Lvalue` — the receiver of a variant-guarded field access, the
    /// shape `Parser::guard_variant_receiver` puts on a receiver whose variant is not proven:
    /// `if <tag test> { recv } else { OpNullRefSentinel() }`.  Only the receiver changes, so
    /// the access is still a place: on the declaring variants it is `recv`'s field, on any
    /// other a null receiver, which reads as null and swallows a write.  `None` for every
    /// other value — an `if` whose else side is anything but the bare sentinel is a value
    /// branch, which names no single place.
    #[must_use]
    pub fn variant_guarded_receiver(&self, data: &Data) -> Option<&Value> {
        if let Value::If(_, recv, absent) = self.unspan()
            && let Value::Call(d, args) = absent.unspan()
            && args.is_empty()
            && data.def(*d).name() == "OpNullRefSentinel"
        {
            Some(recv)
        } else {
            None
        }
    }

    /// `@FR-B-RefType-Return` — the underlying `Call` or `CallRef` inside a `place_ref_call` or
    /// `place_ref_ret` block, scanning setup statements in reverse past any `slot_tag_repoint`.
    #[must_use]
    pub fn place_ref_call_inner(&self) -> Option<&Value> {
        let Value::Block(bl) = self.unspan() else {
            return None;
        };
        if (bl.name != "place_ref_call" && bl.name != "place_ref_ret") || bl.operators.len() < 2 {
            return None;
        }
        bl.operators[..bl.operators.len() - 1]
            .iter()
            .rev()
            .find_map(|op| match op.unspan() {
                Value::Set(_, c) if matches!(c.unspan(), Value::Call(..) | Value::CallRef(..)) => {
                    Some(c.unspan())
                }
                _ => None,
            })
    }

    /// @PLN87 P2.2 — the terminal/result variable of a value expression: a bare
    /// `Var`, the target of a tail `Set`, or the last non-`Line` operator of a
    /// `Block`/`Insert` (recursively, unspanning at each level).  Used to
    /// recognise a TRANSFERRED construction temp — `o = Obj{..}` lowers to a
    /// `Block` whose result is the owned `__ref_N` — at the RefVar-set site.
    /// `u16::MAX` when there is no single terminal var (the SAFE default: the
    /// caller then skips the displaced-free, never frees the wrong store).
    #[must_use]
    pub fn result_var(&self) -> u16 {
        let last_non_line = |ops: &[Value]| -> u16 {
            ops.iter()
                .rev()
                .find(|o| !matches!(o.unspan(), Value::Line(_)))
                .map_or(u16::MAX, Value::result_var)
        };
        match self.unspan() {
            Value::Var(v) => *v,
            Value::Set(v, _) => *v,
            Value::Block(bl) => last_non_line(&bl.operators),
            Value::Insert(ops) => last_non_line(ops),
            Value::Return(inner) | Value::Drop(inner) => inner.result_var(),
            _ => u16::MAX,
        }
    }
}

/// The NULL of a base type — the sentinel that reads back as `null`.
///
/// Enforces @FR-L-Null's second half: absence is a SENTINEL inside the slot's own bytes,
/// never an extra byte or a moved offset.  Each `OpConv…FromNull` is that type's sentinel
/// (`i64::MIN`, `255` for the tri-state boolean, `char::from(0)`, a null text handle), and
/// they are the same values `Stores::set_default_value_nullable` writes on the runtime
/// store-init path — so a record built by a literal and one filled by a `#read` answer the
/// question the same way.
///
/// ⚠ `Value::Null` is NOT this.  A bare `Value::Null` carries no type, so native codegen
/// renders it as unit `()` into the slot and rustc rejects the write.  The typed
/// op is what makes a null default expressible at all.
///
/// Peel `Optional` before calling: this answers for the BASE type.
///
/// Only the bases whose zero is a genuine VALUE need an op; for the rest the zero already
/// is the null, so this delegates to [`to_default`] rather than keeping a second table.
#[must_use]
pub fn to_null(tp: &Type, data: &Data) -> Value {
    let op = match tp.base() {
        Type::Integer(_) => "OpConvIntFromNull",
        Type::Float => "OpConvFloatFromNull",
        Type::Single => "OpConvSingleFromNull",
        Type::Boolean => "OpConvBoolFromNull",
        Type::Character => "OpConvCharacterFromNull",
        Type::Text(_) => "OpConvTextFromNull",
        // An enum's variants are 1-based, so 0 is its absence.
        Type::Enum(tp, _, _) => return Value::Enum(0, data.def(*tp).known_type),
        // Everything else is HANDLE-carried (a store reference, a collection), and for those
        // the zero IS the null: a 0 handle reads back as null.
        // [`to_default`] already produces that, and produces it WITHOUT allocating —
        // which is the operative difference: `OpConvRefFromNull` reserves a frame, so
        // using it here hands a nullable collection field a store nothing ever frees.
        _ => return to_default(tp, data),
    };
    Value::Call(data.def_nr(op), Vec::new())
}

/// Whether a value of type `tp` is, or holds as a member, a function that has to be named: a
/// function type has no null and no value of its own (`@FR-D-Function`).
#[must_use]
pub fn holds_bare_function(tp: &Type) -> bool {
    match tp {
        Type::Function(..) => true,
        Type::Tuple(members) => members.iter().any(holds_bare_function),
        // An optional one has null to start at.
        Type::Optional(_) => false,
        _ => false,
    }
}

/// The value a type takes when nothing chooses one — `S {}`'s omitted fields, a
/// default-initialised local, a struct literal that names only some fields.
///
/// This is `construct_default` from `formal/types.md`, and the one home for it: enforces
/// @FR-D-Scalar (every integer width, float and single are zero), @FR-D-Text (`""`),
/// @FR-D-Coll (`[]`, likewise every keyed collection), @FR-D-Enum and @FR-D-Rec (a record
/// is its fields' defaults, recursively).  [`Data::has_default`] is the twin that answers
/// whether a default EXISTS at all — @FR-D-NoRef is a refusal and lives there, not here.
///
/// Enforces @FR-D-Opt: a nullable's default IS null, so an `Optional` field with no
/// `= expr` starts at its base type's null SENTINEL via [`to_null`] — not at the base
/// type's zero, which is a VALUE for every base whose zero is not already its null.
#[must_use]
pub fn to_default(tp: &Type, data: &Data) -> Value {
    match tp {
        Type::Boolean => Value::Boolean(false),
        // @FR-D-Enum — a plain enum's default is a variant.  A struct enum's is a RECORD of its
        // variant, which only a construction site can build (`Parser::emit_variant_value`): the
        // null tag stands for the value it has not built.
        Type::Enum(tp, payload, _) => {
            let tag = match data.default_variant(*tp) {
                Some(v) if !payload => v as u8 + 1,
                _ => 0,
            };
            Value::Enum(tag, data.def(*tp).known_type)
        }
        // @FR-E-Uncomp-NN — an integer's default is its RANGE's, not a flat zero.  A
        // declared range that excludes zero made this answer a value the type does not have:
        // an omitted `integer limit(10, 20)` field held `0`, outside its own declaration.
        // `IntegerSpec::default_value` is the one home, shared with the parser's range guard
        // and the native generator (loft#1254).
        // `default_value` answers `0`, or `min` when the range lies wholly above zero — both
        // i32-representable, since `min` IS an i32 (the `max` arm cannot fire: a `u32` max is
        // never negative).  The fallback is unreachable and takes the neutral value.
        Type::Integer(spec) => Value::Int(i32::try_from(spec.default_value()).unwrap_or(0)),
        // A collection's zero is an EMPTY one, which is what a zero record number means here
        // — not an integer default, and it does not go through the range home.
        Type::Vector(_, _)
        | Type::Sorted(_, _, _)
        | Type::Index(_, _, _)
        | Type::Hash(_, _, _)
        | Type::Radix(_, _, _)
        | Type::Trie(_, _, _) => Value::Int(0),
        Type::Single => Value::Single(0.0),
        Type::Float => Value::Float(0.0),
        // @PLN116 — `character`'s zero is the NUL codepoint `'\0'`, stored (like every
        // character value) as a 4-byte `Value::Int(0)`.  Previously `character` fell to
        // the `_ => Value::Null` arm, so an omitted `character` field defaulted to `null`
        // (interpret) / `()` (native `() as u32`) instead of `'\0'` — the runtime
        // `set_default_value` (content-type 6 → codepoint 0) already produced `'\0'`, so
        // this aligns the compile-time builder with the store-init path.
        Type::Character => Value::Int(0),
        Type::Text(_) => Value::Text(String::new()),
        // Plan-06 phase 4d (P193): null fn-ref defaults are needed
        // when a struct with a fn-ref field is default-initialised.
        // `Value::FnRef(0, u16::MAX, …)` produces 8B `OpConstInt(0)`
        // + 12B null DbRef in the interpreter, and `(0_u32,
        // null_DbRef)` natively — both shapes the downstream
        // `set_field_check::Type::Function` arm reduces to a 4-byte
        // d_nr=0 storage write.
        Type::Function(..) => Value::FnRef(0, u16::MAX, Box::new(tp.clone())),
        // Plan-06 phase 4d (P193): tuple struct fields default to
        // per-element defaults so `Pair {}` with `v: (text,
        // integer)` lands as `("", 0)`.  Recurses through nested
        // tuples and other compound element types.
        Type::Tuple(elems) => Value::Tuple(elems.iter().map(|e| to_default(e, data)).collect()),
        // @FR-D-Opt — a nullable's default is its base type's null SENTINEL, which is what
        // [`to_null`] builds.  Answering the base's ZERO instead is wrong for every base
        // whose zero is a legitimate value (`integer? → 0`, `bool? → false`, `text? → ""`)
        // and right only for the ones whose zero already IS their null (enum, reference) —
        // so the old shortcut looked correct exactly where it could not be told apart.
        Type::Optional(inner) => to_null(inner, data),
        _ => Value::Null,
    }
}

/// The debug-only address-space tag carried by [`Deps`] — which index
/// space its entries live in.  See [DEPS_INVENTORY](../doc/claude/DEPS_INVENTORY.md).
#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DepSpace {
    /// Not yet classified (codec round-trips, tests, legacy plumbing).
    /// Asserts nothing.
    #[default]
    Unknown,
    /// Entries are caller FRAME variable numbers (variable-table and
    /// expression types).
    Frame,
    /// Entries are callee ATTRIBUTE indices (`Definition.returned`,
    /// attribute typedefs).
    Attr,
}

/// A decoded def-space dep entry (H2 step 5,
/// [DEPS_INVENTORY](../doc/claude/DEPS_INVENTORY.md)): an attribute index,
/// or a callee-internal FRAME-var note tagged in-band with
/// [`Deps::CALLEE_FRAME_BIT`].  Being a VALUE tag (not a debug-only field)
/// it survives the IR codecs and the startup cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepEntry {
    /// Callee attribute index — "the result borrows from parameter N".
    Attr(u16),
    /// Callee frame var — "the result carries this callee-LOCAL's store"
    /// (the closure work var of a returned fn-ref).  Meaningless to
    /// callers (`resolve_deps` skips it); read only inside the defining
    /// function (`scopes` keeps the local alive through the return).
    CalleeFrame(u16),
}

impl DepEntry {
    /// Decode one raw def-space dep value.  THE single decoder — used by
    /// [`Deps::entries`] and by readers that only have flattened values
    /// (e.g. tuple-union deps from [`Type::depend`]).  The `u16::MAX`
    /// markers decode as `Attr(u16::MAX)` (their readers check
    /// [`Deps::is_pointer_marker`] before iterating).
    #[must_use]
    pub fn decode(raw: u16) -> DepEntry {
        if raw != u16::MAX && raw & Deps::CALLEE_FRAME_BIT != 0 {
            DepEntry::CalleeFrame(raw & !Deps::CALLEE_FRAME_BIT)
        } else {
            DepEntry::Attr(raw)
        }
    }
}

/// H2 ([DEPS_INVENTORY](../doc/claude/DEPS_INVENTORY.md)): the dependency list
/// carried by heap-backed `Type` variants.  An entry is an index into one
/// of TWO address spaces depending on where the `Type` lives — caller
/// frame VAR numbers (variable-table / expression types) or callee ATTR
/// indices (`Definition.returned` / attr typedefs) — plus marker
/// overloads (`u16::MAX` pointer/share markers, `[self]` ownership,
/// empty = owned).  `resolve_deps` (def→frame, at call sites) and
/// `ref_return` (frame→def, at promotion) are the only legitimate space
/// converters.
///
/// Construction goes through the NAMED constructors so every creation
/// site states its meaning; reads go through `Deref<[Vec<u16>]>` (the
/// space-agnostic ones) or the space-asserting accessors.  In debug
/// builds each value carries its [`DepSpace`]; the tag is excluded from
/// equality and absent in release builds.
/// The ownership fact of @FR-O-Deps: every store-lifetime decision — free placement,
/// adopt-vs-copy, move-vs-clone, drop — is meant to derive from THIS and nothing else, and
/// a decision re-derived from a codegen condition is by that rule a bug.
///
/// @FR-O-Borrow is what the list carries: a value aliasing another (a parameter, a field,
/// an element, an explicit `&τ`) names its source here, and a binding that names a source
/// is a borrower — skip-free, with the single owner freeing once.  An EMPTY list therefore
/// reads as "owner".
///
/// ⚠ That reading is @FR-O-Proxy, and it is NOT the oracle: a borrow whose dep
/// list was never populated also has an empty list, and reads as an owner.  @FR-O-Oracle
/// (`use_analysis::ownership_of`) is the real derivation and does not consult this list at
/// all.  A site that FREES on the empty-list proxy must also consult @FR-O-Override
/// ([`crate::variables::Function::is_skip_free`]), which is the veto that makes the proxy
/// safe at a free site.
#[derive(Clone, Debug, Default)]
pub struct Deps {
    items: Vec<u16>,
    #[cfg(debug_assertions)]
    space: DepSpace,
}

/// Which parameters of a function TYPE are `const` (C124, formal/binding.md D-bind-45): bit `i`
/// set means parameter `i` is value-const — a value-const argument may be handed to it, and a
/// function standing behind the reference cannot write it.
///
/// Carried BESIDE the parameter types, not as a wrapper on them: plan 40 rules out a
/// `Type::Const`, because `Type` is matched in hundreds of places that would each have to peel it.
/// Like the dep list it is not part of a function type's SHAPE — [`Type::is_equal`] ignores it —
/// and the one question it answers, whether a function may stand where another signature is
/// expected, is asked in one direction by [`ConstParams::stands_for`].
#[derive(Clone, Copy, Default)]
pub struct ConstParams {
    bits: u32,
    ret_ref: bool,
    ret_const: bool,
    /// The type was read off a sibling arm or element rather than written or held
    /// (`@FR-F-Default-Fit`).  A mark on the expectation alone: two types that differ in it
    /// are the same type.
    of_sibling: bool,
}

impl PartialEq for ConstParams {
    fn eq(&self, other: &Self) -> bool {
        self.encode_i64() == other.encode_i64()
    }
}

impl Eq for ConstParams {}

impl std::fmt::Debug for ConstParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ConstParams({})", self.encode_i64())
    }
}

impl ConstParams {
    /// No parameter is `const`, and the return is by value.
    pub const NONE: ConstParams = ConstParams {
        bits: 0,
        ret_ref: false,
        ret_const: false,
        of_sibling: false,
    };
    /// A function type spells `const` on its first `LIMIT` parameters only.
    pub const LIMIT: usize = 32;

    /// The mask of a parameter list, one flag per parameter in order.  A flag past
    /// [`Self::LIMIT`] is dropped, so such a parameter reads as plain.
    #[must_use]
    pub fn from_flags(flags: impl IntoIterator<Item = bool>) -> Self {
        let mut bits = 0u32;
        for (i, f) in flags.into_iter().enumerate() {
            if f && i < Self::LIMIT {
                bits |= 1 << i;
            }
        }
        ConstParams {
            bits,
            ret_ref: false,
            ret_const: false,
            of_sibling: false,
        }
    }

    #[must_use]
    pub fn from_bits(bits: u32) -> Self {
        ConstParams {
            bits,
            ret_ref: false,
            ret_const: false,
            of_sibling: false,
        }
    }

    #[must_use]
    pub fn bits(self) -> u32 {
        self.bits
    }

    /// `@FR-B-RefType-Return` — mark whether the function type returns a place (`-> &T`).
    #[must_use]
    pub fn with_ret_ref(mut self, ret_ref: bool, ret_const: bool) -> Self {
        self.ret_ref = ret_ref;
        self.ret_const = ret_const;
        self
    }

    /// `@FR-B-RefType-Return` — does this function type return a place (`-> &T`)?
    #[must_use]
    pub fn ret_ref(self) -> bool {
        self.ret_ref
    }

    /// Does this function type declare `-> const ...`?
    #[must_use]
    pub fn ret_const(self) -> bool {
        self.ret_const
    }

    /// The same type, as a sibling arm or element says it (`@FR-F-Default-Fit`).
    #[must_use]
    pub fn from_sibling(mut self) -> Self {
        self.of_sibling = true;
        self
    }

    #[must_use]
    pub fn is_from_sibling(self) -> bool {
        self.of_sibling
    }

    /// Clear parameter `const` flags while preserving return `ret_ref` / `ret_const`.
    #[must_use]
    pub fn without_param_consts(mut self) -> Self {
        self.bits = 0;
        self
    }

    /// Encode into 64-bit integer for IR store / JSON (`bits` in `0..32`, `ret_ref` at bit 32,
    /// `ret_const` at bit 33).
    #[must_use]
    pub fn encode_i64(self) -> i64 {
        i64::from(self.bits) | (i64::from(self.ret_ref) << 32) | (i64::from(self.ret_const) << 33)
    }

    /// Decode from [`Self::encode_i64`].
    #[must_use]
    pub fn decode_i64(raw: i64) -> Self {
        let u = raw as u64;
        ConstParams {
            bits: u as u32,
            ret_ref: (u & (1u64 << 32)) != 0,
            ret_const: (u & (1u64 << 33)) != 0,
            of_sibling: false,
        }
    }

    /// Is parameter `i` declared `const`?
    #[must_use]
    pub fn is(self, i: usize) -> bool {
        i < Self::LIMIT && self.bits & (1 << i) != 0
    }

    /// May a function whose parameters are `self` stand where `expected` is asked for?  Every
    /// parameter the expected signature promises is `const` must be `const` here too, or a caller
    /// trusting that promise hands a read-only value to a function that may write it.  The other
    /// direction is free: a `const` parameter can take any value a plain one can.
    /// `@FR-B-RefType-Return`: `-> &T` and `-> T` never stand for one another (`self.ret_ref ==
    /// expected.ret_ref`), and a `-> const &T` producer cannot stand where writable `-> &T` is
    /// expected (`!self.ret_const || expected.ret_const`).
    #[must_use]
    pub fn stands_for(self, expected: ConstParams) -> bool {
        expected.bits & !self.bits == 0
            && self.ret_ref == expected.ret_ref
            && (!self.ret_const || expected.ret_const)
    }

    /// The parameters `const` in BOTH masks: what a slot that may hold either function can
    /// promise about a parameter.
    #[must_use]
    pub fn common(self, other: ConstParams) -> ConstParams {
        ConstParams {
            bits: self.bits & other.bits,
            ret_ref: self.ret_ref && other.ret_ref,
            ret_const: self.ret_const || other.ret_const,
            of_sibling: false,
        }
    }
}

impl Type {
    /// loft#1540 — the `const` parameters of a function type, read through a nullable wrapper
    /// (`@FR-N-Shape`: a `fn(…)?` is a function type too); `None` for any other type.
    #[must_use]
    pub fn function_consts(&self) -> Option<ConstParams> {
        match self.base() {
            Type::Function(.., consts) => Some(*consts),
            _ => None,
        }
    }

    /// This type with its function `const` parameters replaced — a nullable function stays
    /// nullable — and any other type unchanged.  The one way a join sets the mask it decided.
    #[must_use]
    pub fn with_function_consts(&self, consts: ConstParams) -> Type {
        match self {
            Type::Optional(inner) => Type::optional(inner.with_function_consts(consts)),
            Type::Function(p, r, d, _) => Type::Function(p.clone(), r.clone(), d.clone(), consts),
            other => other.clone(),
        }
    }

    /// `@FR-B-RefType-Return` — the parameter indices (in attr space) that a `Type::Function`'s
    /// return type borrows.
    #[must_use]
    pub fn fn_return_deps_attrs(&self) -> Option<Vec<usize>> {
        match self.base() {
            Type::Function(_, ret, ..) => ret
                .borrow_deps()
                .map(|d| d.as_attr_indices().iter().map(|&i| i as usize).collect()),
            _ => None,
        }
    }
}

impl PartialEq for Deps {
    fn eq(&self, other: &Self) -> bool {
        self.items == other.items
    }
}

impl std::ops::Deref for Deps {
    type Target = Vec<u16>;
    fn deref(&self) -> &Vec<u16> {
        &self.items
    }
}

impl std::ops::DerefMut for Deps {
    /// Mutation inherits the construction-site space tag.
    fn deref_mut(&mut self) -> &mut Vec<u16> {
        &mut self.items
    }
}

impl<'a> IntoIterator for &'a Deps {
    type Item = &'a u16;
    type IntoIter = std::slice::Iter<'a, u16>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.iter()
    }
}

impl IntoIterator for Deps {
    type Item = u16;
    type IntoIter = std::vec::IntoIter<u16>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter()
    }
}

#[cfg(debug_assertions)]
macro_rules! deps_new {
    ($items:expr, $space:expr) => {
        Deps {
            items: $items,
            space: $space,
        }
    };
}
#[cfg(not(debug_assertions))]
macro_rules! deps_new {
    ($items:expr, $space:expr) => {{
        let _ = $space; // tag only exists in debug builds
        Deps { items: $items }
    }};
}

#[allow(dead_code)]
impl Deps {
    /// OWNED — no borrow, either space.  The most load-bearing convention
    /// in the codebase (`is_empty()` gates the free logic).
    #[must_use]
    /// Carries @FR-O-Borrow's representation: EMPTY means owned, non-empty names what the
    /// value aliases.  The distinction the whole model rests on — `is_empty()` is what
    /// @FR-O-Derived reads to place a free.
    pub fn none() -> Deps {
        #[cfg(debug_assertions)]
        {
            deps_new!(Vec::new(), DepSpace::Unknown)
        }
        #[cfg(not(debug_assertions))]
        {
            deps_new!(Vec::new(), ())
        }
    }

    /// Caller FRAME variable numbers.
    #[must_use]
    pub fn frame(items: Vec<u16>) -> Deps {
        #[cfg(debug_assertions)]
        {
            deps_new!(items, DepSpace::Frame)
        }
        #[cfg(not(debug_assertions))]
        {
            deps_new!(items, ())
        }
    }

    /// One caller frame variable.
    #[must_use]
    pub fn frame1(v: u16) -> Deps {
        Self::frame(vec![v])
    }

    /// Callee ATTRIBUTE indices (`Definition.returned` / attr typedefs).
    #[must_use]
    pub fn attrs(items: Vec<u16>) -> Deps {
        #[cfg(debug_assertions)]
        {
            deps_new!(items, DepSpace::Attr)
        }
        #[cfg(not(debug_assertions))]
        {
            deps_new!(items, ())
        }
    }

    /// #328 — the `reference<T>` POINTER-field marker (struct-field
    /// typedefs; def space).
    #[must_use]
    pub fn pointer_marker() -> Deps {
        Self::attrs(vec![u16::MAX])
    }

    /// Closure auto-Reference share-sentinel (`vectors.rs` — a stand-in
    /// for a not-yet-known OUTER var; frame space).  Says TWO things: the
    /// attribute stores a 12-byte `DbRef` rather than inline bytes, AND the
    /// closure record ADOPTS the captured store — `free_named`'s cascade
    /// reclaims it when the record dies (which is what lets an escaping
    /// factory closure outlive the frame that minted the capture, #323).
    #[must_use]
    pub fn share_sentinel() -> Deps {
        Self::frame(vec![u16::MAX])
    }

    /// The BORROWED half of [`Deps::share_sentinel`] (#682): identical 12-byte
    /// `DbRef` storage, but the captured store stays owned by whoever owned it
    /// — a parameter's caller, or the vector a projection local views into — so
    /// the record's cascade must NOT reclaim it.  Adoption is only available
    /// when the defining frame owned the capture in the first place; without
    /// this second marker the one sentinel had to mean both, and a captured
    /// parameter was freed out from under its caller.
    #[must_use]
    pub fn borrowed_share_sentinel() -> Deps {
        Self::frame(vec![u16::MAX, u16::MAX])
    }

    /// Does this closure-record attribute carry the BORROWED share marker
    /// ([`Deps::borrowed_share_sentinel`]) rather than the adopting one?  The
    /// two layout producers — `typedef::fill_database` (interpreter) and
    /// `generation` (native) — ask this to pick the storage shape, so both
    /// backends agree on which captures the cascade may free.
    #[must_use]
    pub fn is_borrowed_share(&self) -> bool {
        self.items == [u16::MAX, u16::MAX]
    }

    /// In-band per-entry tag (H2 step 5): marks a callee-internal
    /// FRAME-var note inside a def-space list.  No definition has 0x8000
    /// attributes, so a tagged value can never read as a real attr index;
    /// the constructor rejects var 0x7FFF so the `u16::MAX`
    /// pointer/share markers stay unambiguous.
    const CALLEE_FRAME_BIT: u16 = 0x8000;

    /// The frame-var note a CALLER sees (`@FR-O-Borrow-Final`): to a caller the note only says
    /// "the returned fn-ref owns a closure record minted in the callee"; the callee's frame
    /// number names nothing in the caller's frame.  Pass 1, which builds no closure record,
    /// writes this placeholder where pass 2 writes the work var, so both passes hand a caller
    /// lowered above the same type.  `0x7FFE` is no real frame variable.
    #[must_use]
    pub fn callee_frame_seen() -> Deps {
        Self::callee_frame1(0x7FFE)
    }

    /// One callee-internal frame-var note for a def-space list — the
    /// closure-factory shape: a returned fn-ref carries its closure work
    /// var so the defining function's scope analysis keeps the record
    /// alive through the return (the ONLY writer is the lambda
    /// propagation in `parser/vectors.rs`).  Decode with [`Deps::entries`].
    ///
    /// # Panics
    /// When `v >= 0x7FFF` — the tagged value would collide with the
    /// `u16::MAX` pointer/share markers (no real frame ever holds 32 767
    /// variables).
    #[must_use]
    pub fn callee_frame1(v: u16) -> Deps {
        assert!(
            v < Self::CALLEE_FRAME_BIT - 1,
            "callee-frame dep var {v} would collide with the u16::MAX markers"
        );
        let items = vec![Self::CALLEE_FRAME_BIT | v];
        #[cfg(debug_assertions)]
        {
            deps_new!(items, DepSpace::Attr)
        }
        #[cfg(not(debug_assertions))]
        {
            deps_new!(items, ())
        }
    }

    /// Decode a DEF-space list per entry — attr indices vs tagged
    /// callee-frame notes (see [`DepEntry::decode`]).
    pub fn entries(&self) -> impl Iterator<Item = DepEntry> + '_ {
        self.items.iter().map(|&it| DepEntry::decode(it))
    }

    /// Unclassified — codec round-trips, tests, plumbing that merely
    /// copies entries through.  Asserts nothing in debug builds.
    #[must_use]
    pub fn unknown(items: Vec<u16>) -> Deps {
        #[cfg(debug_assertions)]
        {
            deps_new!(items, DepSpace::Unknown)
        }
        #[cfg(not(debug_assertions))]
        {
            deps_new!(items, ())
        }
    }

    /// The entries read as caller frame variable numbers.
    /// Debug builds panic when the value is tagged as attr indices —
    /// the cross-space read #306 was made of.
    #[must_use]
    pub fn frame_vars(&self) -> &[u16] {
        #[cfg(debug_assertions)]
        debug_assert_ne!(
            self.space,
            DepSpace::Attr,
            "dep-space violation: attr-index deps read as frame vars ({:?})",
            self.items
        );
        &self.items
    }

    /// The entries read as callee attribute indices.
    /// Debug builds panic when the value is tagged as frame vars.
    #[must_use]
    pub fn as_attr_indices(&self) -> &[u16] {
        #[cfg(debug_assertions)]
        debug_assert_ne!(
            self.space,
            DepSpace::Frame,
            "dep-space violation: frame-var deps read as attr indices ({:?})",
            self.items
        );
        &self.items
    }

    /// #328: is this the pointer-field marker?
    #[must_use]
    pub fn is_pointer_marker(&self) -> bool {
        self.items.contains(&u16::MAX)
    }

    /// @PLN104 — renumber FRAME-variable entries in place for a variable swap:
    /// every plain entry equal to `from` becomes `to`.  Skips the `u16::MAX`
    /// pointer/share markers (they name no frame var).  FRAME-space only: a
    /// variable renumber never relocates attribute indices, so an attr-space list is
    /// left as it is — renumbering it would corrupt it.  A walk over a whole body
    /// meets such lists (a function body's result type names its PARAMETERS), and
    /// cannot tell them apart from frame lists itself.  Only a debug build carries the space
    /// tag; a release build renumbers every list, which leaves an attr list as it was for a
    /// LOCAL's renumber — a local numbers after the arguments, so no attribute index equals
    /// it.  Used by the text-return retbuf renumber and `@FR-R-LiftReuse`, which renumbers
    /// lifts, locals all (`Type::renumber_frame_deps`).
    pub fn renumber_frame(&mut self, from: u16, to: u16) {
        #[cfg(debug_assertions)]
        if self.space == DepSpace::Attr {
            return;
        }
        for e in &mut self.items {
            if *e != u16::MAX && *e == from {
                *e = to;
            }
        }
    }

    /// A copy carrying every entry of `other` that is not already here, appended
    /// in `other`'s order; inherits THIS value's space.
    ///
    /// The join rule for a branch whose arms disagree about ownership: a value
    /// that is a fresh record on one arm and a view into `b` on the other can
    /// alias `b` at run time, so the merged type must say so.  An empty list is
    /// the OWNED reading, and owned-∪-borrowed is borrowed — which is why the
    /// union is taken over the arms rather than the intersection.
    #[must_use]
    pub fn union(&self, other: &Deps) -> Deps {
        #[cfg(debug_assertions)]
        debug_assert!(
            self.items.is_empty()
                || other.items.is_empty()
                || self.space == other.space
                || self.space == DepSpace::Unknown
                || other.space == DepSpace::Unknown,
            "dep-space violation: union of {:?} deps with {:?} deps",
            self.space,
            other.space
        );
        let mut items = self.items.clone();
        for e in &other.items {
            if !items.contains(e) {
                items.push(*e);
            }
        }
        #[cfg(debug_assertions)]
        {
            let space = if self.items.is_empty() {
                other.space
            } else {
                self.space
            };
            Deps { items, space }
        }
        #[cfg(not(debug_assertions))]
        {
            Deps { items }
        }
    }

    /// A copy extended with `on` at the front (the `depending()` shape);
    /// inherits this value's space.
    #[must_use]
    pub fn extended(&self, on: u16) -> Deps {
        let mut v = vec![on];
        if !self.items.contains(&on) {
            v.append(&mut self.items.clone());
        }
        let items = v;
        #[cfg(debug_assertions)]
        {
            Deps {
                items,
                space: self.space,
            }
        }
        #[cfg(not(debug_assertions))]
        {
            Deps { items }
        }
    }
}

/// `@FR-I-Keep` — the attributes a cursor's type lists after its element type,
/// `iterator<T[#count, #last, #break]>`.  `#count` and `#last` are KEPT by the cursor: a holder
/// reads them only through a type that keeps them, and a cursor keeping more passes where less
/// is asked, never the reverse.  `#break` is a parameter's declaration that the function may
/// end the loop walking it; nothing is kept for it, so it takes no part in that order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct CursorKeeps(pub u8);

impl CursorKeeps {
    pub const NONE: CursorKeeps = CursorKeeps(0);
    pub const COUNT: u8 = 1;
    pub const LAST: u8 = 2;
    pub const BREAK: u8 = 4;
    pub const REMOVE: u8 = 8;
    pub const INDEX: u8 = 16;
    /// The attribute names in their written order, with their bit.
    pub const NAMES: [(&'static str, u8); 5] = [
        ("count", Self::COUNT),
        ("index", Self::INDEX),
        ("last", Self::LAST),
        ("break", Self::BREAK),
        ("remove", Self::REMOVE),
    ];

    #[must_use]
    pub fn has(self, bit: u8) -> bool {
        self.0 & bit != 0
    }

    #[must_use]
    pub fn with(self, bit: u8) -> CursorKeeps {
        CursorKeeps(self.0 | bit)
    }

    /// The kept attributes `self` lacks that `asked` needs: `#count` (state kept from creation),
    /// `#index` (position kept from a positioned `as` source), and `#remove` (capability granted
    /// only by `as` over a mutable collection).  `#break` is the parameter's, and `#last` looks
    /// ahead when read (`@FR-I-Peek`).
    #[must_use]
    pub fn missing_for(self, asked: CursorKeeps) -> CursorKeeps {
        CursorKeeps(asked.0 & !self.0 & (Self::COUNT | Self::REMOVE | Self::INDEX))
    }

    /// `[#count, #last]`, or the empty text when nothing is kept.
    #[must_use]
    pub fn render(self) -> String {
        if self.0 == 0 {
            return String::new();
        }
        let names: Vec<String> = Self::NAMES
            .iter()
            .filter(|(_, b)| self.has(*b))
            .map(|(n, _)| format!("#{n}"))
            .collect();
        format!("[{}]", names.join(", "))
    }
}

#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)]
/// Static type of a parsed expression or variable.
///
/// Several variants carry a `Vec<u16>` **dependency list** (`dep`):
/// - **Empty** → the value is *owned* — freed by `OpFreeRef` at scope exit.
/// - **Non-empty** → the value *borrows* from the parameters listed by
///   attribute index — NOT freed (the caller owns the store).
///
/// This governs the freeing logic in [`crate::scopes`].  See also
/// [`Function::depend`](crate::variables::Function) which adds entries.
// @F3 — primitive scalar types (integer/float/single/boolean/character) — the static Type model
pub enum Type {
    /// The type of this parse result is unknown, possibly linked to a yet unknown type (if != 0).
    Unknown(u32),
    /// The type of this result is specifically undefined.
    Null,
    /// Result of a function without return type.
    Void,
    /// Divergent expression (return/break/continue) — compatible with any type.
    Never,
    /// Integer type carrying bounds, null-flag, and optional forced
    /// storage width.  See [`IntegerSpec`].
    Integer(IntegerSpec),
    /// A store with the given base record type. (nullable)
    Boolean,
    Float,
    Single,
    Character,
    /// A text with the linked variables.
    Text(Deps),
    /// Description of the possible keys on a structure (hash, index, spatial, sorted)
    Keys,
    /// An enum, named by its own definition.  The flag is true for a STRUCT-ENUM — one where
    /// some variant carries a payload, so a value of it is a record — and false for a plain
    /// value enum, which is a discriminant and nothing else.  `parse_enum_values` sets it on
    /// the parent the moment any variant is written with braces (`typedef.rs` reads it that
    /// way to give unit variants their discriminant field), and the synthetic `__nullable<S>`
    /// is built with it true.  It does NOT say the value is held by reference: a struct-enum
    /// FIELD is stored inline in its host's bytes like any embedded record (@FR-L-Null-Tag).
    Enum(u32, bool, Deps),
    /// A readonly reference to a record instance in a store.
    Reference(u32, Deps),
    /// A reference to a variable on stack.
    RefVar(Box<Type>),
    /// A dynamic vector of a specific type
    Vector(Box<Type>, Deps), // @F6 — vector<T> (dynamic array + comprehensions + aggregates)
    /// A dynamic routine, from a routine definition without code.
    /// The actual code is a routine with this routine as a parent or just a Block for a lambda function.
    Routine(u32),
    /// Iterator with a certain result, the first type is the result per step.
    /// The second is the internal iterator value or `Type::Null` for structure iterator: `(i32,i32)`
    /// The third is what the cursor keeps (`@FR-I-Keep`): `iterator<T[#count, #last, #break]>`.
    Iterator(Box<Type>, Box<Type>, CursorKeeps), // @F10 — iterator<T> values
    /// An ordered vector on a record, second is the key [field name, ascending]
    Sorted(u32, Vec<(String, bool)>, Deps), // @F8 — sorted<T[keys]> collection
    /// An index towards other records. The key is [field name, ascending]
    Index(u32, Vec<(String, bool)>, Deps), // @F9 — index<T[keys]> B-tree (asc/desc, multi-key)
    /// An index towards other records. The second is [field name]
    Radix(u32, Vec<String>, Deps),
    /// A trie: a radix tree over ONE `text` key, answering exact lookup, key order
    /// and PREFIX.  The runtime twin of `Parts::Trie`.
    ///
    /// Separate from `Radix` because `spatial` is geometric — Morton interleave,
    /// bounding boxes, near/within/nearest — and none of that means anything for a
    /// word.  One key name, not a `Vec`, so a two-key trie is unrepresentable rather
    /// than rejected.  See doc/claude/plans/text-keyed-trie.md.
    Trie(u32, String, Deps),
    /// A hash table towards other records. The second is the hash function per [field name].
    Hash(u32, Vec<String>, Deps), // @F7 — hash<T[keys]> keyed collection
    /// A function reference allowing for closures. Argument types, result, and deps.
    /// The dep list tracks ownership of the closure record embedded in the fn-ref slot.
    Function(Vec<Type>, Box<Type>, Deps, ConstParams),
    /// A rewritten type into append statements (mostly Text or structures)
    Rewritten(Box<Type>),
    /// T1.1: stack-allocated fixed-arity compound type, e.g. `(integer, text)`.
    Tuple(Vec<Type>), // @F11 — tuples (anonymous fixed-arity)
    /// @PLN25 — a nullable wrapper over any base type (`τ?`). **Compile-time only:**
    /// `Optional(τ)` and `τ` share the same sentinel-based runtime layout (no wrapper
    /// alloc, no `__nullable` synth for scalars). Build it with [`Type::optional`] (kept
    /// idempotent — no `Optional(Optional)` — and normalising `Optional(Never|Null)`); read
    /// the bit with [`Type::peel_optional`]. A new variant — not a `nullable: bool` flag — so
    /// every exhaustive `match Type` is a COMPILE ERROR until it handles nullability (loud
    /// omission). See plans/25-nullable-sequences/scalar-optional-representation.md.
    Optional(Box<Type>),
}

/// What peeling a `?` off a return type means for the promotion pass.
///
/// The two peeled cases are NOT interchangeable, which is the whole point of naming them:
/// a nullable collection is delivered through the caller's buffer like its non-null twin,
/// while a nullable struct already has loft#896's `__nullable<S>` delivery and must keep
/// it. Both still owe the caller the same SIGNATURE fact — which parameter the returned
/// value borrows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetPeel {
    /// No `?` was peeled — the return type is the shape itself.
    None,
    /// A `?` was peeled off a shape the delivery machinery peels too (`Optional(Vector)`):
    /// the full promotion pass applies.
    Delivered,
    /// A `?` was peeled off a shape delivery does NOT peel (`Optional(Reference)`,
    /// `Optional(Enum)`): record the borrow the signature owes the caller, and make no
    /// placement decision — the shape already has a delivery, and a second one leaks.
    SignatureOnly,
}

/// Is this a keyed collection — `hash`, `sorted`, `index`, `radix` or `trie` — by its
/// base type.  `parser::vectors` names the shape and ownership questions built on it.
pub(crate) fn is_keyed(tp: &Type) -> bool {
    matches!(
        tp.base(),
        Type::Hash(_, _, _)
            | Type::Sorted(_, _, _)
            | Type::Index(_, _, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _)
    )
}

/// Does this type name any collection a `[…]` literal can build — keyed or vector?
///
/// Enforces @FR-Col-Store, whose store-backed set is exactly
/// `Parts::{Vector, Hash, Sorted, Radix, Trie}`.  Checklist #4 in
/// doc/claude/formal/IMPLEMENTATIONS.md: this is the `is_keyed` set plus `Vector`, and the
/// two differ by that one variant BY DESIGN — not a drifted copy of each other.
///
/// That "one variant" is the whole difference, which is why the `Vector` arm reads
/// `tp.base()` exactly as [`is_keyed`] does.  While it matched bare, the two predicates
/// disagreed on a second axis nothing documented: a `vector<τ>?` was the one collection this
/// answered "no" for, so `towards_set`'s collection interception — asked in PASS 1, before
/// any `!first_pass` route can claim the statement — let a nullable vector append fall
/// through to the generic operator lookup and be refused as *"No matching operator 'Add'"*.
pub(crate) fn is_collection(tp: &Type) -> bool {
    is_keyed(tp) || matches!(tp.peel_link(), Type::Vector(_, _))
}

impl Type {
    /// @PLN104 — renumber a FRAME-variable index (`from` → `to`) through every
    /// [`Deps`] this type carries, recursing into nested element / argument / return
    /// types.  Frame-space only (expression + variable-table types); the
    /// attribute-space `Definition.returned` must NOT be passed here.  Companion to
    /// the `Value`-tree walker (`Parser::renumber_frame_var`): together they move a
    /// variable's every reference — IR nodes AND embedded type deps — in tandem, which
    /// a `Function::swap_variables` needs so the body and the variable table stay in
    /// sync (loft-lang/loft#568; the `remap_var_deep`-only swap desynced the cref
    /// buffer's `Block.result` dep).
    pub fn renumber_frame_deps(&mut self, from: u16, to: u16) {
        match self {
            Type::Text(d)
            | Type::Reference(_, d)
            | Type::Enum(_, _, d)
            | Type::Sorted(_, _, d)
            | Type::Index(_, _, d)
            | Type::Radix(_, _, d)
            | Type::Trie(_, _, d)
            | Type::Hash(_, _, d) => d.renumber_frame(from, to),
            Type::Vector(inner, d) => {
                inner.renumber_frame_deps(from, to);
                d.renumber_frame(from, to);
            }
            // A fn type's OWN dep is caller-side (the closure / work-buffer note this
            // frame holds), so it renumbers.  Its `args` and `ret` are the CALLEE's
            // declared signature, which lives in DEF space — attribute indices — and a
            // caller's variable swap never relocates those: `Deps::renumber_frame`'s own
            // contract says applying it to an attr-space list corrupts it.  Descending
            // was inert in practice (measured: it changed nothing across 1210 corpus
            // scripts) and became a fault the moment the text-return promotion started
            // tagging that list correctly.
            Type::Function(_args, _ret, d, ..) => {
                d.renumber_frame(from, to);
            }
            Type::RefVar(inner) | Type::Rewritten(inner) | Type::Optional(inner) => {
                inner.renumber_frame_deps(from, to);
            }
            Type::Iterator(step, state, _) => {
                step.renumber_frame_deps(from, to);
                state.renumber_frame_deps(from, to);
            }
            Type::Tuple(items) => {
                for t in items {
                    t.renumber_frame_deps(from, to);
                }
            }
            // scalar / dep-free variants
            Type::Unknown(_)
            | Type::Null
            | Type::Void
            | Type::Never
            | Type::Integer(_)
            | Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Keys
            | Type::Routine(_) => {}
        }
    }

    /// @PLN25 — the idempotent `τ?` former. `Optional(Optional(τ)) → Optional(τ)`
    /// (N-Idem); `Optional(Never|Null) → Never|Null` (no junk optional over a non-value).
    /// Everything else becomes `Optional(Box::new(inner))`.
    /// The one home of @FR-N-Opt and @FR-N-Idem: every `τ` admits `?`, and the former is
    /// idempotent — a `τ??` cannot be built here, and the phase-0 census of @PLN153
    /// measured that no other route builds one over the corpus.
    pub fn optional(inner: Type) -> Type {
        match inner {
            Type::Optional(_) | Type::Never | Type::Null => inner,
            // `Rewritten` is a signal to the expression that parsed the value (built in place),
            // peeled where the value lands — so it stays OUTERMOST.  A branch joining `null`
            // with an in-place struct literal widened to `Optional(Rewritten(τ))`, which the
            // landing site's peel no longer reached.
            Type::Rewritten(t) => Type::Rewritten(Box::new(Type::optional(*t))),
            other => Type::Optional(Box::new(other)),
        }
    }

    /// @PLN25 — split a type into its base and whether it was `Optional`. The
    /// nullability-agnostic majority of `match Type` sites peel through this; only the
    /// discharge / store / cast checks (N-Store/N-Decl/N-Coal/N-Match) read the bool.
    ///
    /// `@FR-N-Shape` — this is that rule's HOME, and the sentence above is the rule: a SHAPE
    /// question answers alike for `τ` and `τ?`, a NULLABILITY question reads the bool.  The
    /// `Optional` VARIANT exists so an omission is a compile error, but that covers an
    /// EXHAUSTIVE `match Type` only — `matches!`, `if let` and a catch-all arm are where the
    /// guarantee does not fire, and `scripts/ir_walker_audit.py optional` counts them.
    pub fn peel_optional(&self) -> (&Type, bool) {
        match self {
            Type::Optional(inner) => (inner, true),
            other => (other, false),
        }
    }

    /// @FR-N-Store, (E-Truthy-1) — can a value read from a NON-nullable slot of this type be
    /// null?  The one home for the question every "this is never null" lint asks
    /// (`redundant-null-negation`, `redundant-null-check`, `redundant-coalesce`,
    /// `redundant-default-fallback`, `constant-condition`).
    ///
    /// Yes for every kind that spells absence IN BAND — a wide integer, `boolean`, `float`,
    /// `single`, `character`, `text` and an enum: `(N-Store)` lets a null into such a slot with
    /// a warning and the slot then holds it, and an overflow reaches a plain `integer` with no
    /// warning at all (@C85).  No for a declared narrow range (C127: an unfitting value takes
    /// the default) and for a dense record or a collection, whose slot has no room for absence
    /// and reads a record or an empty collection instead.
    #[must_use]
    pub fn non_null_slot_reads_null(&self) -> bool {
        match self {
            // Asked of a `τ?` the answer is trivially yes; spelled so the question is total.
            Type::Optional(_) => true,
            Type::Integer(spec) => spec.non_null_reads_null(),
            Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Text(_)
            | Type::Enum(..) => true,
            _ => false,
        }
    }

    /// `@FR-N-Shape` — the NULLABILITY question, spelled once: is this `τ?` as written?  A
    /// shape question peels ([`Self::base`]); a site that asks this one is asking about the
    /// bit, not the shape.
    #[must_use]
    pub fn is_optional(&self) -> bool {
        matches!(self, Type::Optional(_))
    }

    /// @PLN25 — the base type with any `Optional` wrapper removed (the agnostic peel).
    pub fn base(&self) -> &Type {
        self.peel_optional().0
    }

    /// The type's DATA SHAPE — `base()` with every `&` link peeled as well.
    ///
    /// @FR-C-Ref — a reference reads through to its referent, so a `&τ` is accepted
    /// wherever a `τ` is.  @FR-B-Ref-Uniform — a `&τ` variable is used EXACTLY like a `τ`
    /// variable, because the linkage lives in the TYPE and no operation is special-cased.
    /// Together they make this the question every site asks that wants to know *what a
    /// value IS* rather than *how it is reached*: the `&` records the route, never the
    /// shape.
    ///
    /// Reach for it in preference to `base()` at any site that discriminates on a
    /// CONTAINER kind — `Type::Vector`, the keyed collections, `Type::Reference(File)` —
    /// because such a site is asking the shape question, and a bare `matches!` against
    /// the un-peeled type silently answers "no" for every `&` spelling.  That miss is not
    /// hypothetical: it has now cost the whole `File` surface through a `&File`,
    /// and `insert` / `reverse` / `sort` / `reserve` / `sum` / `min_of` /
    /// `max_of` plus a keyed `+=` through a `&` parameter.
    ///
    /// The loop is a loop rather than one peel because the wrappers nest: a `&τ?` and a
    /// `&&τ` both reach the shape only by peeling until neither wrapper is on top.
    ///
    /// The `Rewritten` marker is peeled too: it says a literal was built in place (#319), a
    /// signal to the expression that parsed it and never part of the shape
    /// (`Type::unrewritten`).  A struct or variant literal carries it on the FIRST pass, so a
    /// shape test that did not peel it dispatched nowhere there — `(Vn { rs: 7 }) is Vn { rs }`
    /// left its capture list unparsed ("Expect token ;"), and a `match` on such a literal typed
    /// `void`.
    #[must_use]
    pub fn peel_link(&self) -> &Type {
        let mut tp = self.base();
        while let Type::RefVar(inner) | Type::Rewritten(inner) = tp {
            tp = inner.base();
        }
        tp
    }

    /// `@FR-N-Shape`'s NULLABILITY question asked through a `&` link: is this `τ?`, or a link to
    /// one?  [`Type::peel_link`] answers the SHAPE and reads through the `?`, so a site that
    /// accepts the shape and must refuse the `?` (`rev()` over a `sorted<…>?`, `@FR-I-NullSrc`)
    /// asks this first.
    #[must_use]
    pub fn link_nullable(&self) -> bool {
        match self {
            Type::Optional(_) => true,
            Type::RefVar(inner) | Type::Rewritten(inner) => inner.link_nullable(),
            _ => false,
        }
    }

    /// Is this a `&` parameter whose whole-value write-back INSTALLS a store the callee
    /// minted and DISPLACES whatever the caller's binding named?
    ///
    /// Every site that asks whether a `&` argument's store may be displaced by the call asks it
    /// here (`scopes::scan_args`, the return-buffer and nested-reference checks), so the answers
    /// cannot disagree: a site that said yes while another said no would either free a store
    /// belonging to a frame below or leak the fresh one — one home rather than several
    /// `matches!` arms, which is how the keyed kinds came to be missing.
    ///
    /// The set is every HEAP kind a binding can be repointed at: a struct, a struct-enum, a
    /// vector, and the five keyed collections.  A scalar is copied and a `&`-tuple's elements
    /// are stack values, so neither displaces a store.
    #[must_use]
    pub fn is_amp_rebindable_heap(&self) -> bool {
        let Type::RefVar(inner) = self else {
            return false;
        };
        matches!(
            inner.base(),
            Type::Reference(_, _)
                | Type::Enum(_, true, _)
                | Type::Vector(_, _)
                | Type::Hash(_, _, _)
                | Type::Sorted(_, _, _)
                | Type::Index(_, _, _)
                | Type::Radix(_, _, _)
                | Type::Trie(_, _, _)
        )
    }

    /// The type the return-buffer machinery should treat this return as (loft#938).
    ///
    /// `Optional(τ)` peels to `τ` for every shape that takes the buffer — a collection, a
    /// record, a record enum: the `?` is a compile-time marker over τ's own storage (C90), so a
    /// nullable return lays out exactly like the bare one and takes the same hidden `__retbuf`
    /// (`@FR-N-Road`, loft#1934).  A `null` answer is a value the caller reads, never a buffer
    /// it fails to receive.  Every other `Optional` stays wrapped.
    ///
    /// Gated on [`keys::nullable_ret_buffer`] (default on, `LOFT_NO_NULLABLE_RETBUF=1` turns it
    /// off): with the switch off this is the IDENTITY, and a nullable return takes no buffer.
    #[must_use]
    pub fn ret_promo_base(&self) -> &Type {
        self.buffered_payload().unwrap_or(self)
    }

    /// The `τ` a `τ?` return looks through its `?` to, when `τ` takes the buffer — `None` for
    /// every other type.  The one answer the peels below share, so "which shapes peel"
    /// cannot drift between them.
    fn buffered_payload(&self) -> Option<&Type> {
        match self {
            Type::Optional(inner)
                if crate::keys::nullable_ret_buffer()
                    && matches!(
                        inner.as_ref(),
                        Type::Vector(_, _) | Type::Reference(_, _) | Type::Enum(_, true, _)
                    ) =>
            {
                Some(inner)
            }
            _ => None,
        }
    }

    /// Does a function returning this type take the caller-allocated hidden `__retbuf`?
    ///
    /// One home for the three sites that reserve one — the signature, the between-passes
    /// sweep and a generic method's stub — so they cannot disagree on a function's arity.
    /// Read through [`ret_promo_base`](Self::ret_promo_base), so `τ?` answers as `τ` does.
    #[must_use]
    pub fn takes_ret_buffer(&self) -> bool {
        matches!(
            self.ret_promo_base(),
            Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
        )
    }

    /// How `ref_return` reads this return type: the heap shape whose DEPS it carries, and
    /// what peeling to reach it means.
    ///
    /// A `τ?` that takes the buffer ([`ret_promo_base`](Self::ret_promo_base)) is
    /// `Delivered`: its base is placed as τ's is.  A nullable KEYED return keeps its own
    /// delivery and is `SignatureOnly`.
    ///
    /// The SIGNATURE half is true whatever the delivery is: *does the returned value borrow a
    /// parameter, and which?* `fn get(b: Bag, k: text) -> Item? { b.items[k] }` hands back a
    /// view into `b` whether or not a `?` is wrapped around it, and losing it makes the CALLER
    /// type the result owned and free the caller's own record at scope exit.
    ///
    /// One function answers both halves, so "which shapes peel" and "did it peel" cannot
    /// drift apart the way two `matches!` did.
    #[must_use]
    pub fn ret_dep_shape(&self) -> (&Type, RetPeel) {
        match self {
            Type::Optional(_) if let Some(inner) = self.buffered_payload() => {
                (inner, RetPeel::Delivered)
            }
            Type::Optional(inner)
                if matches!(
                    inner.as_ref(),
                    Type::Reference(_, _) | Type::Enum(_, true, _)
                ) || is_keyed(inner) =>
            {
                (inner, RetPeel::SignatureOnly)
            }
            other => (other, RetPeel::None),
        }
    }

    /// Does [`ret_promo_base`](Self::ret_promo_base) peel a `?` off this return type?
    ///
    /// The companion to it, so a caller that must RE-WRAP after rebuilding the base asks the
    /// same question instead of re-deriving the rule. `false` whenever the switch is off.
    #[must_use]
    pub fn ret_promo_peels(&self) -> bool {
        self.buffered_payload().is_some()
    }

    /// This type with the `Rewritten` marker removed.
    ///
    /// `Rewritten(τ)` says a value was built in place (a struct literal constructed
    /// straight into its destination slot, #319) — it is a signal to the expression that
    /// PARSED it, not a type any slot can hold.  Once the value is stored anywhere it
    /// outlives that signal, so peel it before the type is recorded as a variable's, a
    /// vector element's, or a tuple member's.  Leaving it on makes every `matches!` over
    /// the type constructor miss (loft#943), which reads as an unsupported operation
    /// rather than a wrapper.
    #[must_use]
    pub fn unrewritten(&self) -> Type {
        self.peel_rewritten().clone()
    }

    /// The type under every `Rewritten` marker, borrowed — [`Type::unrewritten`] without the
    /// clone, for a site asked on every operator of a program, which must not allocate.
    #[must_use]
    pub fn peel_rewritten(&self) -> &Type {
        let mut t = self;
        while let Type::Rewritten(inner) = t {
            t = inner;
        }
        t
    }

    /// Whether this value wears the `Rewritten` marker — it was BUILT IN PLACE (a first-pass
    /// struct literal).  It is a fact about one expression: a join or an adopted expected type
    /// keeps it only when every input carries it (`joined_deps`, `with_deps_of`).
    #[must_use]
    pub fn built_in_place(&self) -> bool {
        match self {
            Type::Rewritten(_) => true,
            // `Type::optional` keeps the marker OUTERMOST, so a `τ?` never wears
            // it — and `unrewritten`, which the callers peel with, peels only the outside.
            Type::Optional(_) => false,
            _ => false,
        }
    }

    /// Pass-2 keystone, the `Type` twin of `Value::for_each_child`
    /// (STABILITY_PASS2.md): the ONE place that knows which `Type`
    /// variants carry child types.  Exhaustive on purpose — a new
    /// variant forces a decision here and every walker inherits it.
    pub fn for_each_child(&self, f: &mut impl FnMut(&Type)) {
        match self {
            Type::RefVar(t) | Type::Vector(t, _) | Type::Rewritten(t) | Type::Optional(t) => f(t),
            Type::Iterator(a, b, _) => {
                f(a);
                f(b);
            }
            Type::Function(args, ret, ..) => {
                args.iter().for_each(&mut *f);
                f(ret);
            }
            Type::Tuple(ts) => ts.iter().for_each(&mut *f),
            // Leaves — def-nr heads carry no child `Type`.
            Type::Unknown(_)
            | Type::Null
            | Type::Void
            | Type::Never
            | Type::Integer(_)
            | Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Text(_)
            | Type::Keys
            | Type::Enum(_, _, _)
            | Type::Reference(_, _)
            | Type::Routine(_)
            | Type::Sorted(_, _, _)
            | Type::Index(_, _, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _)
            | Type::Hash(_, _, _) => {}
        }
    }

    /// The SET twin of [`Type::for_each_child`]: rebuild this type with every child
    /// type replaced by `f(child)`.  Leaves come back unchanged.
    ///
    /// Exhaustive for the same reason its GET twin is — a new `Type` variant must
    /// force a decision here, so that a rewrite which descends a type tree cannot
    /// quietly stop at the variant nobody remembered.  Every hand-rolled descent this
    /// replaces knew a different subset: the two `substitute_type` twins knew four
    /// formers, the unifier knew one, and `Data::rewrite_type_opt` knew all seven —
    /// so a type variable under a `fn(T) -> T` was rewritten by one of them and left
    /// parametric by the others.
    ///
    /// `f` decides the LEAVES; this decides the SHAPE.  A caller that must also
    /// rewrite a leaf (`Reference(tv) ↦ C`) tests for it before recursing.
    #[must_use]
    pub fn map_children(&self, f: &mut impl FnMut(&Type) -> Type) -> Type {
        match self {
            Type::RefVar(t) => Type::RefVar(Box::new(f(t))),
            Type::Vector(t, deps) => Type::Vector(Box::new(f(t)), deps.clone()),
            Type::Rewritten(t) => Type::Rewritten(Box::new(f(t))),
            // `Type::optional` rather than the bare constructor: it is idempotent and
            // normalises `Optional(Never|Null)`, so mapping a `τ?` cannot mint a
            // double wrapper the rest of the compiler does not expect.
            Type::Optional(t) => Type::optional(f(t)),
            // BOTH halves of an iterator are mapped.  The state half mentions the same
            // type the step half does, and `retarget_parametric_coroutine_next` reads the
            // PAIR to decide a generator's yield channel — a step rewritten without its
            // state leaves the accessor on the 12-byte DbRef channel for an 8-byte scalar.
            Type::Iterator(a, b, k) => Type::Iterator(Box::new(f(a)), Box::new(f(b)), *k),
            Type::Function(args, ret, deps, consts) => Type::Function(
                args.iter().map(&mut *f).collect(),
                Box::new(f(ret)),
                deps.clone(),
                *consts,
            ),
            Type::Tuple(ts) => Type::Tuple(ts.iter().map(&mut *f).collect()),
            // Leaves — def-nr heads carry no child `Type`.
            Type::Unknown(_)
            | Type::Null
            | Type::Void
            | Type::Never
            | Type::Integer(_)
            | Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Text(_)
            | Type::Keys
            | Type::Enum(_, _, _)
            | Type::Reference(_, _)
            | Type::Routine(_)
            | Type::Sorted(_, _, _)
            | Type::Index(_, _, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _)
            | Type::Hash(_, _, _) => self.clone(),
        }
    }

    /// `[holder ↦ bound]` over this type — the one home for substituting a type variable (or
    /// an associated type) wherever it sits.  Every former descends through
    /// [`Type::map_children`], so `vector<T>`, `(T, T)`, `T?`, `iterator<T>` and `fn(T) -> T`
    /// are all reached, and a new former fails the build there rather than staying parametric.
    #[must_use]
    pub fn substitute(self, holder: u32, bound: &Type) -> Type {
        if let Some((payload, stored)) = bound.stored_element(holder) {
            return self.store_elements(payload, &stored);
        }
        match self {
            // `reference<X>` at a substituted `X` stays a POINTER: the marker lives in the
            // replaced reference's deps, and a record bound in its place keeps it — without
            // it `reference<Node<T>>?` in `Node<integer>` became an inline self field.
            Type::Reference(d, deps) if d == holder && deps.is_pointer_marker() => match bound {
                Type::Reference(b, _) => Type::Reference(*b, deps),
                Type::Optional(inner) => match inner.base() {
                    Type::Reference(b, _) => Type::Optional(Box::new(Type::Reference(*b, deps))),
                    _ => bound.clone(),
                },
                other => other.clone(),
            },
            Type::Reference(d, _) if d == holder => bound.clone(),
            // An open instance of a generic ENUM is `Enum(holder, …)`: it becomes the bound
            // instance and keeps its own form (@PLN165 D8).
            Type::Enum(d, mixed, deps) if d == holder => match bound.base() {
                Type::Reference(b, _) | Type::Enum(b, _, _) => Type::Enum(*b, mixed, deps),
                _ => bound.clone(),
            },
            // `T?` at a nullable bound is that bound, not `τ??` (@FR-N-Idem): the
            // wrapper is rebuilt through its idempotent former, which `map_children` is not.
            Type::Optional(inner) => Type::optional(inner.substitute(holder, bound)),
            other => other.map_children(&mut |c| c.clone().substitute(holder, bound)),
        }
    }

    /// The bound of the pair `(__nullable<S>, …)` by which an instance's bindings say how a list
    /// stores the `S?` its variable is bound to (`Data::element_bindings`): `payload` is `S`, or
    /// (`template`) the variable of the template the call stands in, whose list stores a holder.
    #[must_use]
    pub(crate) fn stored_element_rule(payload: u32, template: bool) -> Type {
        let record = Type::Reference(payload, Deps::none());
        Type::Rewritten(Box::new(if template {
            Type::optional(record)
        } else {
            record
        }))
    }

    /// The `S` of such a bound and the element a list stores `S?` as, where `wrapper` is what the
    /// bound is paired with; `None` for every other bound.  A type variable is never bound to a
    /// `Rewritten` type: the unifier strips the marker.
    #[must_use]
    pub(crate) fn stored_element(&self, wrapper: u32) -> Option<(u32, Type)> {
        let Type::Rewritten(rule) = self else {
            return None;
        };
        match rule.as_ref() {
            Type::Reference(record, _) => Some((*record, Type::Enum(wrapper, true, Deps::none()))),
            Type::Optional(var) => match var.as_ref() {
                Type::Reference(var, _) => Some((*var, Type::Reference(wrapper, Deps::none()))),
                _ => None,
            },
            _ => None,
        }
    }

    /// Is this bound such a rule?
    #[must_use]
    pub(crate) fn is_stored_element_rule(&self) -> bool {
        self.stored_element(0).is_some()
    }

    /// `@FR-L-Null-Tag` — this type with each `vector<S?>` in it spelled as it is stored:
    /// `stored` is the element that holds the `S?` of the record `payload`.
    #[must_use]
    pub(crate) fn store_elements(self, payload: u32, stored: &Type) -> Type {
        match self {
            Type::Vector(elem, deps) => match *elem {
                Type::Optional(inner)
                    if matches!(inner.as_ref(), Type::Reference(d, at)
                        if *d == payload && !at.is_pointer_marker()) =>
                {
                    let Type::Reference(_, at) = *inner else {
                        unreachable!("the guard read a record");
                    };
                    Type::Vector(Box::new(stored.with_deps(&at)), deps)
                }
                other => Type::Vector(Box::new(other.store_elements(payload, stored)), deps),
            },
            other => other.map_children(&mut |c| c.clone().store_elements(payload, stored)),
        }
    }

    /// Every `(holder, bound)` pair at once: a bound is never substituted again.  Where one
    /// pair's bound names another pair's holder — the variables of `Pair<V, K>` inside
    /// `Pair<K, V>`, `[K ↦ V, V ↦ K]` — [`Type::substitute_all`]'s fold turned `k: K` into
    /// `V` and back into `K` (@PLN165 D10).
    #[must_use]
    pub fn substitute_simultaneous(self, bindings: &[(u32, Type)]) -> Type {
        bindings
            .iter()
            .filter(|(_, b)| b.is_stored_element_rule())
            .fold(self.substitute_at_once(bindings), |t, (holder, rule)| {
                t.substitute(*holder, rule)
            })
    }

    fn substitute_at_once(self, bindings: &[(u32, Type)]) -> Type {
        let names = |(x, b): &&(u32, Type), h: u32| *x == h && !b.is_stored_element_rule();
        match self {
            Type::Optional(inner) => Type::optional(inner.substitute_at_once(bindings)),
            Type::Reference(h, _) | Type::Enum(h, _, _)
                if bindings.iter().any(|b| names(&b, h)) =>
            {
                let bound = bindings
                    .iter()
                    .find(|b| names(b, h))
                    .map_or(Type::Unknown(0), |(_, b)| b.clone());
                self.substitute(h, &bound)
            }
            other => other.map_children(&mut |c| c.clone().substitute_at_once(bindings)),
        }
    }

    /// [`Type::substitute`] for every `(holder, bound)` pair.  A bound that names another
    /// pair's holder (`A := B, B := A`, a generic calling one whose variables share its names)
    /// is not substituted again.
    #[must_use]
    pub fn substitute_all(self, bindings: &[(u32, Type)]) -> Type {
        let names_a_holder = |b: &Type| {
            b.any_node(
                &mut |t| matches!(t.base(), Type::Reference(d, _) if bindings.iter().any(|(h, _)| h == d)),
            )
        };
        if bindings.len() > 1 && bindings.iter().any(|(_, b)| names_a_holder(b)) {
            return self.substitute_simultaneous(bindings);
        }
        bindings
            .iter()
            .fold(self, |t, (holder, bound)| t.substitute(*holder, bound))
    }

    /// Pair this type's children with `other`'s, for a walk that descends TWO type
    /// trees at once — the unifier's shape of the question `for_each_child` answers
    /// for one tree.
    ///
    /// `None` when the two wear different formers, or the same former with a
    /// different arity: there is nothing to pair, and a caller that unifies reads
    /// that as *"these types do not relate"*.  A leaf pairs with anything and yields
    /// an empty list, so a caller distinguishes *"no children"* from *"no match"*.
    ///
    /// Exhaustive on the same principle as its siblings.
    pub fn zip_children<'a>(&'a self, other: &'a Type) -> Option<Vec<(&'a Type, &'a Type)>> {
        match (self, other) {
            (Type::RefVar(a), Type::RefVar(b))
            | (Type::Vector(a, _), Type::Vector(b, _))
            | (Type::Rewritten(a), Type::Rewritten(b))
            | (Type::Optional(a), Type::Optional(b)) => Some(vec![(&**a, &**b)]),
            (Type::Iterator(a1, a2, _), Type::Iterator(b1, b2, _)) => {
                Some(vec![(&**a1, &**b1), (&**a2, &**b2)])
            }
            (Type::Function(a_args, a_ret, ..), Type::Function(b_args, b_ret, ..)) => {
                (a_args.len() == b_args.len()).then(|| {
                    a_args
                        .iter()
                        .zip(b_args.iter())
                        .chain(std::iter::once((&**a_ret, &**b_ret)))
                        .collect()
                })
            }
            (Type::Tuple(a), Type::Tuple(b)) => {
                (a.len() == b.len()).then(|| a.iter().zip(b.iter()).collect::<Vec<_>>())
            }
            // A leaf pairs with anything: it has no children to disagree about, and
            // whether the two leaves are the same type is the caller's question.
            _ if !self.has_child_types() => Some(Vec::new()),
            // Same tree, different shape.
            _ => None,
        }
    }

    /// Does this type carry child types at all — the predicate
    /// [`Type::zip_children`] uses to tell a LEAF from a former that failed to pair.
    pub fn has_child_types(&self) -> bool {
        let mut any = false;
        self.for_each_child(&mut |_| any = true);
        any
    }

    /// Pre-order search: does `pred` hold on this type or any nested type?
    pub fn any_node(&self, pred: &mut impl FnMut(&Type) -> bool) -> bool {
        if pred(self) {
            return true;
        }
        let mut found = false;
        self.for_each_child(&mut |c| {
            if !found && c.any_node(pred) {
                found = true;
            }
        });
        found
    }

    /// Does this type mention definition `d_nr` anywhere — as a struct /
    /// enum reference, routine, keyed-collection record, or unresolved
    /// forward ref?  Unified from the parser's `type_contains_def` /
    /// `type_contains_tv` twins, whose hand-rolled descents missed the
    /// Tuple / Function / Iterator children that `substitute_type` DOES
    /// rewrite (the GET-side predicate had drifted behind the SET side).
    pub fn contains_def(&self, d_nr: u32) -> bool {
        self.any_node(&mut |t| {
            matches!(t,
                Type::Unknown(d)
                | Type::Enum(d, _, _)
                | Type::Reference(d, _)
                | Type::Routine(d)
                | Type::Sorted(d, _, _)
                | Type::Index(d, _, _)
                | Type::Radix(d, _, _) | Type::Trie(d, _, _)
                | Type::Hash(d, _, _) if *d == d_nr)
        })
    }

    /// Returns the dep list if this is a heap-allocated, store-backed type
    /// (Reference, Vector, struct-enum with is_ref=true, or any keyed
    /// collection: Sorted/Hash/Index/Radix — each `gen_set_first_keyed_null`
    /// allocates a fresh store via `OpDatabase` that needs scope-exit
    /// `OpFreeRef` cleanup).
    /// Use this instead of manual pattern matches to avoid forgetting an arm.
    ///
    /// `@FR-N-Shape` — through `base()`, because a `τ?` has `τ`'s storage and therefore
    /// `τ`'s store-lifetime question.  Four callers in `scopes.rs` peel by hand for exactly
    /// this reason; asking here is what makes a lowering that mints into
    /// a nullable local directly covered by existing rather than by the next walk.
    #[must_use]
    pub fn heap_dep(&self) -> Option<&Vec<u16>> {
        match self.base() {
            Type::Reference(_, dep)
            | Type::Vector(_, dep)
            | Type::Enum(_, true, dep)
            | Type::Sorted(_, _, dep)
            | Type::Hash(_, _, dep)
            | Type::Index(_, _, dep)
            | Type::Radix(_, _, dep)
            | Type::Trie(_, _, dep) => Some(dep),
            _ => None,
        }
    }

    /// The dep list this type carries, for a WRITE — reached through the dep-TRANSPARENT
    /// wrappers.
    ///
    /// `Optional` and `RefVar` do not change what a value aliases, which is why
    /// [`Type::depend`] reads through them and [`Type::with_deps`] writes through them.
    /// This is the third face of that one fact, the one a caller needs to REMOVE a dep,
    /// and it has to peel in lockstep with the other two: while it did not, a nullable
    /// heap local's dep could be read and set but never cleared, so `Function::make_independent`
    /// silently no-opped on `S?` and no `S?` could ever be made an owner — the store it
    /// held at scope exit had nobody to free it.
    ///
    /// `None` for a type that carries no dep list of its own. `Text` is deliberately
    /// absent: it is not in the set the remove side has ever acted on.
    pub fn deps_mut(&mut self) -> Option<&mut Deps> {
        match self {
            Type::RefVar(inner) | Type::Optional(inner) => inner.deps_mut(),
            // `Text` and `Function` are here because [`Self::depend`] READS a dep from both,
            // and a face that can be read and not cleared is a silent no-op at whichever site
            // asks the other question — the shape that once cost an `Optional` its free.  No caller
            // reaches them today: `Function::make_independent` was counted over the 881-file
            // corpus at **13 926 calls, none of them on a `Text` or `Function` variable**, and
            // twelve hand-written text / fn-ref shapes added none.  So the arms are inert now
            // and correct when a caller does arrive, which is the only ordering that does not
            // require someone to debug the no-op first.  `dep_faces_agree` is the gate.
            Type::Text(to)
            | Type::Function(_, _, to, ..)
            | Type::Reference(_, to)
            | Type::Enum(_, _, to)
            | Type::Vector(_, to)
            // Keyed collections carry a lifetime dep list too (`Sorted`/`Hash`/
            // `Index`/`Radix`'s last field). Without these arms `s = ns` left `s`
            // depending on `ns`, so scope analysis suppressed `s`'s own `OpFreeRef`
            // (treating it as a borrow) and deferred `ns`'s free.
            | Type::Sorted(_, _, to)
            | Type::Hash(_, _, to)
            | Type::Index(_, _, to)
            | Type::Radix(_, _, to)
            | Type::Trie(_, _, to) => Some(to),
            _ => None,
        }
    }

    /// True if this type owns a heap store (heap_dep is Some and dep is empty).
    #[must_use]
    pub fn is_heap_owned(&self) -> bool {
        self.heap_dep().is_some_and(Vec::is_empty)
    }

    /// The definition number for struct-like heap types (Reference or struct-enum).
    ///
    /// The one home for *"is this a heap RECORD?"* — the shape a plain whole-value bind
    /// copies (`@FR-B-Copy`), on both backends.  A site that spells `Type::Reference` bare
    /// instead answers "no" for a struct-enum and lets its bind alias.
    ///
    /// `@FR-N-Shape` — and through `base()` for the same reason one step further out: `S?` is
    /// `Optional(Reference(S))`, the same record behind a nullability marker, so a bind off a
    /// nullable local aliased where its dense twin copied.  That was cured at the
    /// local-to-local site by peeling AT the caller; the call-result and fn-ref-result sites
    /// were left bare, which is the drift this answers once.
    #[must_use]
    pub fn heap_def_nr(&self) -> Option<u32> {
        match self.base() {
            Type::Reference(d, _) | Type::Enum(d, true, _) => Some(*d),
            _ => None,
        }
    }

    #[must_use]
    pub fn is_unknown(&self) -> bool {
        if let Type::Vector(tp, _) = self {
            return tp.is_unknown();
        }
        matches!(self, Type::Unknown(_)) || matches!(self, Type::Reference(0, _))
    }

    /// Does an unresolved stub sit ANYWHERE in this type — under an `Optional`, a `RefVar`, a
    /// tuple member, a function's parameter?  [`Self::is_unknown`] answers only for the top and
    /// for a vector's element, which is the right question at a settledness guard (a wrapper
    /// over a stub is a type that has been WRITTEN, and must not be overwritten by a guess);
    /// this is the right question wherever a stub anywhere means "not yet decidable" — the
    /// pass-1 operator deferral, which used to read `Optional(Unknown)` as settled, resolve the
    /// operator against `unknown?`, and report *"No matching operator"* for a forward-declared
    /// alias that pass 2 would have resolved (@PLN153 phase 0).  Walks the keystone, so a new
    /// `Type` variant is covered here by construction.
    pub fn has_unknown(&self) -> bool {
        if self.is_unknown() {
            return true;
        }
        let mut found = false;
        self.for_each_child(&mut |c| found |= c.has_unknown());
        found
    }

    /// Does [`Self::without_deps`] change this type — does it carry a dependency list anywhere it
    /// strips one?  The same arms, asked without building the stripped copy, so a caller that
    /// strips many types (`Function::strip_carried_deps`, every local on every pass 2) allocates
    /// only for the ones that carry a list.
    #[must_use]
    pub fn carries_deps(&self) -> bool {
        match self {
            Type::Text(d)
            | Type::Reference(_, d)
            | Type::Enum(_, _, d)
            | Type::Index(_, _, d)
            | Type::Radix(_, _, d)
            | Type::Trie(_, _, d)
            | Type::Hash(_, _, d)
            | Type::Sorted(_, _, d)
            | Type::Function(_, _, d, _) => !d.is_empty(),
            Type::Vector(t, d) => !d.is_empty() || t.carries_deps(),
            Type::RefVar(t) | Type::Optional(t) => t.carries_deps(),
            Type::Tuple(elems) => elems.iter().any(Type::carries_deps),
            _ => false,
        }
    }

    /// The same type with every dep list emptied — an OWNED reading of the shape.
    ///
    /// For a type used as a HINT (what shape is expected here?) rather than as a
    /// place. A hint is copied out of `Definition.returned` or an attribute typedef,
    /// so its deps are ATTRIBUTE indices; any caller that reads them as caller frame
    /// variables silently borrows from an unrelated local. The shape is
    /// the only part of a hint that means anything, so this keeps exactly that.
    #[must_use]
    pub fn without_deps(&self) -> Type {
        match self {
            Type::Text(_) => Type::Text(Deps::none()),
            Type::Reference(t, _) => Type::Reference(*t, Deps::none()),
            Type::Enum(t, is_ref, _) => Type::Enum(*t, *is_ref, Deps::none()),
            Type::Index(t, keys, _) => Type::Index(*t, keys.clone(), Deps::none()),
            Type::Radix(t, keys, _) => Type::Radix(*t, keys.clone(), Deps::none()),
            Type::Trie(t, key, _) => Type::Trie(*t, key.clone(), Deps::none()),
            Type::Hash(t, keys, _) => Type::Hash(*t, keys.clone(), Deps::none()),
            Type::Sorted(t, keys, _) => Type::Sorted(*t, keys.clone(), Deps::none()),
            Type::Vector(t, _) => Type::Vector(Box::new(t.without_deps()), Deps::none()),
            Type::Function(params, ret, _, consts) => {
                Type::Function(params.clone(), ret.clone(), Deps::none(), *consts)
            }
            Type::RefVar(tp) => Type::RefVar(Box::new(tp.without_deps())),
            Type::Optional(tp) => Type::optional(tp.without_deps()),
            Type::Tuple(elems) => Type::Tuple(elems.iter().map(Type::without_deps).collect()),
            _ => self.clone(),
        }
    }

    /**
    Return the same type but with an additional variable in the dependency list.
    # Panics
    When this extra variable doesn't exist.
    */
    #[must_use]
    /// Rebase this type's borrow onto frame var `on`.
    ///
    /// H2 finding (DEPS_INVENTORY § findings): the original per-arm bodies
    /// carried a dead merge guard — `let mut v = vec![on]; if !v.contains(&on)
    /// { v.append(&mut dep.clone()) }` can never append (`v` always contains
    /// `on`), so `depending()` has ALWAYS meant "deps := [on]" (replace, not
    /// extend); the `Index` arm would even have double-appended had it ever
    /// run.  This rewrite keeps the replace semantics and deletes the fossil.
    /// Every caller passes a frame var (the assert has always rejected the
    /// `u16::MAX` markers).
    pub fn depending(&self, on: u16) -> Type {
        assert_ne!(on, u16::MAX, "Unknown depended on variable");
        self.with_deps(&Deps::frame1(on))
    }

    /// The same type carrying `deps` as ITS OWN borrow list — the one place that
    /// says which variants hold a dep list, so [`Type::depending`] and the branch
    /// join below cannot drift apart about it.
    ///
    /// SHALLOW: a vector's ELEMENT type is left alone, because a container's own
    /// borrow and its elements' are different axes ([`Type::without_deps`] is the
    /// deep, hint-shaped rule and stays separate for that reason).  `Optional` and
    /// `RefVar` are dep-transparent — deps are a lifetime property and a
    /// nullability marker does not change what a value aliases (without this an
    /// `Optional` borrow such as `e = v[i]` under DN1 loses its dep and the deps
    /// pass reads it as OWNING).  A `Tuple` has no list of its own, so the deps
    /// spread to its elements, where [`Type::depend`] unions them back.
    #[must_use]
    pub fn with_deps(&self, deps: &Deps) -> Type {
        let v = deps.clone();
        match self {
            Type::Text(_) => Type::Text(v),
            Type::Reference(t, _) => Type::Reference(*t, v),
            Type::Enum(t, is_ref, _) => Type::Enum(*t, *is_ref, v),
            Type::Index(t, keys, _) => Type::Index(*t, keys.clone(), v),
            Type::Radix(t, keys, _) => Type::Radix(*t, keys.clone(), v),
            Type::Trie(t, key, _) => Type::Trie(*t, key.clone(), v),
            Type::Hash(t, keys, _) => Type::Hash(*t, keys.clone(), v),
            Type::Sorted(t, keys, _) => Type::Sorted(*t, keys.clone(), v),
            Type::Vector(t, _) => Type::Vector(t.clone(), v),
            Type::Function(params, ret, _, consts) => {
                Type::Function(params.clone(), ret.clone(), v, *consts)
            }
            Type::RefVar(tp) => Type::RefVar(Box::new(tp.with_deps(deps))),
            Type::Optional(tp) => Type::optional(tp.with_deps(deps)),
            Type::Tuple(elems) => Type::Tuple(elems.iter().map(|e| e.with_deps(deps)).collect()),
            _ => self.clone(),
        }
    }

    /// What this type BORROWS, looking through the `Rewritten` marker.
    ///
    /// `Rewritten` records that the expression was built in place — a fact about
    /// its construction, not about what it aliases — so a borrow question must
    /// see past it (loft#943 makes the same distinction for signatures).
    #[must_use]
    pub fn borrow_deps(&self) -> Option<Deps> {
        match self {
            Type::Rewritten(inner) => inner.borrow_deps(),
            other => other.deps_ref().cloned(),
        }
    }

    /// [`Type::with_deps`] through a `Rewritten` wrapper, which it preserves.
    #[must_use]
    pub(crate) fn rewrap_deps(&self, deps: &Deps) -> Type {
        match self {
            Type::Rewritten(inner) => Type::Rewritten(Box::new(inner.rewrap_deps(deps))),
            other => other.with_deps(deps),
        }
    }

    /// This type's SHAPE carrying what `src` borrows (loft#978).
    ///
    /// For the places that take an EXPECTED type from their context and hand it
    /// back as the value's type.  An expected type says what shape belongs here;
    /// it cannot say what the value in hand aliases, because it was written
    /// before that value existed.  Adopting it whole silently republishes some
    /// other expression's borrow list — which is how an `if` arm came to carry
    /// its SIBLING's deps.  `src` carrying no dep list at all leaves this type
    /// alone (a diverging or scalar tail has no borrow to state).
    #[must_use]
    pub fn with_deps_of(&self, src: &Type) -> Type {
        // Nor can it say how that value was BUILT: `Rewritten` (built in place) belongs to the
        // value in hand, so an arm beside a struct-literal sibling is not a literal itself.
        // Adopted, the marker hid the arm's borrow from the record-return delivery on pass 1
        // (see `joined_deps`).
        if self.built_in_place() && !src.built_in_place() {
            return self.unrewritten().with_deps_of(src);
        }
        match src.borrow_deps() {
            Some(d) => self.rewrap_deps(&d),
            None => self.clone(),
        }
    }

    /// This type carrying `src`'s deps MEMBER BY MEMBER — the tuple-aware
    /// [`Self::with_deps_of`].
    ///
    /// A tuple has no dep list of its own, so `with_deps_of` cannot reach one and the
    /// tuple-shaped way to say *"the declared type says the SHAPE, the value in hand says
    /// what it owns"* is to pair the members up.  Giving every member the UNION instead says
    /// something weaker and loses a fact: which work-ref backs which member.  That pairing is
    /// what every store-lifetime decision about a single member reads
    /// (`scopes::tuple_member_backing`), and the union cannot be taken apart again — a `text`
    /// member contributes a dep without being a heap leaf, so counting back to the member a
    /// dep belongs to is wrong in both directions.
    ///
    /// Falls back to `with_deps_of` wherever the two are not tuples of the same arity: there
    /// is no pairing to make, and the deps still reach the members through
    /// [`Self::with_deps`].
    #[must_use]
    pub fn with_member_deps_of(&self, src: &Type) -> Type {
        match self {
            Type::RefVar(tp) => Type::RefVar(Box::new(tp.with_member_deps_of(src))),
            Type::Optional(tp) => Type::optional(tp.with_member_deps_of(src)),
            Type::Tuple(mine) => match src.base() {
                Type::Tuple(theirs) if mine.len() == theirs.len() => Type::Tuple(
                    mine.iter()
                        .zip(theirs)
                        .map(|(m, t)| m.with_member_deps_of(t))
                        .collect(),
                ),
                _ => self.with_deps_of(src),
            },
            other => other.with_deps_of(src),
        }
    }

    /// This type widened to borrow whatever EITHER side borrows — the type-level
    /// half of a branch join (loft#978).
    ///
    /// An `if`/`match` arm that yields a fresh record and one that yields a view
    /// into a container deliver the SAME local, and which one ran is a run-time
    /// fact.  Taking one arm's deps therefore under-states what the value can
    /// alias, and an empty dep list is read as owned — so the local was freed at
    /// scope exit and took the container's record with it.  The union is the
    /// conservative reading that no arm can contradict: it can only keep a store
    /// alive longer than one arm needed, never free one another arm still holds.
    ///
    /// `other` must carry only what that arm borrows from OUTSIDE itself — a dep naming
    /// a variable the arm's own body defines is that arm's OWNERSHIP marker (an `[]`
    /// literal types as a dep on the `__vdb_N` it just minted), and importing one here
    /// would tell the return machinery this value views a local. `Parser::arm_join_type`
    /// is what strips them; `self` is kept whole, because its own marker is how the
    /// result carries what IT owns.
    #[must_use]
    pub fn joined_deps(&self, other: &Type) -> Type {
        // `Rewritten` (built in place) is true of a join only when it is true of every arm.
        // Kept from a struct-literal first arm, it hid the join's borrow list from the
        // record-return delivery (`heap_def_nr` peels `Optional` only), so `if c { S { … } }
        // else { s }` published its parameter borrow a pass late, and its callers lowered
        // differently from `if c { s } else { S { … } }` with the same signature
        // (`(O-Move)`, `(O-Deps)`).
        if self.built_in_place() != other.built_in_place() {
            return self.unrewritten().joined_deps(&other.unrewritten());
        }
        // A tuple carries no list of its own — join element-wise, where the deps live.
        if let (Type::Tuple(a), Type::Tuple(b)) = (self, other)
            && a.len() == b.len()
        {
            return Type::Tuple(a.iter().zip(b).map(|(x, y)| x.joined_deps(y)).collect());
        }
        // Nothing to merge, or nowhere on this shape to put it.
        let (Some(mine), Some(theirs)) = (self.borrow_deps(), other.borrow_deps()) else {
            return self.clone();
        };
        if theirs.is_empty() {
            return self.clone();
        }
        self.rewrap_deps(&mine.union(&theirs))
    }

    #[must_use]
    /// The dependency list AS TAGGED (`Deps`) — `None` for dep-less
    /// variants; recurses through `RefVar`.  A `Tuple` has no single list
    /// (its deps are the union of its elements'); use [`Type::depend`]
    /// for the flattened, tag-erased union.
    pub fn deps_ref(&self) -> Option<&Deps> {
        match self {
            Type::Text(dep)
            | Type::Reference(_, dep)
            | Type::Index(_, _, dep)
            | Type::Radix(_, _, dep)
            | Type::Trie(_, _, dep)
            | Type::Hash(_, _, dep)
            | Type::Sorted(_, _, dep)
            | Type::Enum(_, _, dep)
            | Type::Vector(_, dep)
            | Type::Function(_, _, dep, ..) => Some(dep),
            // @PLN25 — `Optional` is dep-transparent (see `depending`).
            Type::RefVar(tp) | Type::Optional(tp) => tp.deps_ref(),
            _ => None,
        }
    }

    /// `self.depend().is_empty()` without building the list: the same variants, the same
    /// `Optional`/`&` transparency and a tuple's union of its members.  The ownership
    /// predicates ask it of every bind the scope pass meets, where the list was built only to be
    /// found empty.
    #[must_use]
    pub fn has_no_deps(&self) -> bool {
        match self {
            Type::Text(dep)
            | Type::Reference(_, dep)
            | Type::Index(_, _, dep)
            | Type::Radix(_, _, dep)
            | Type::Trie(_, _, dep)
            | Type::Hash(_, _, dep)
            | Type::Sorted(_, _, dep)
            | Type::Enum(_, _, dep)
            | Type::Vector(_, dep)
            | Type::Function(_, _, dep, ..) => dep.is_empty(),
            Type::RefVar(tp) | Type::Optional(tp) => tp.has_no_deps(),
            Type::Tuple(elems) => elems.iter().all(Type::has_no_deps),
            _ => true,
        }
    }

    #[must_use]
    /// The single fact @FR-O-Deps names: every store-lifetime decision — free placement,
    /// adopt-vs-copy, move-vs-clone, drop — reads THIS, and re-deriving any of them from a
    /// codegen condition instead is what that rule calls the bug.  Both backends read it,
    /// which is @FR-O-NoDiverge.
    pub fn depend(&self) -> Vec<u16> {
        let mut v = Vec::new();
        match self {
            Type::Text(dep)
            | Type::Reference(_, dep)
            | Type::Index(_, _, dep)
            | Type::Radix(_, _, dep)
            | Type::Trie(_, _, dep)
            | Type::Hash(_, _, dep)
            | Type::Sorted(_, _, dep)
            | Type::Enum(_, _, dep)
            | Type::Vector(_, dep)
            | Type::Function(_, _, dep, ..) => v.append(&mut dep.clone()),
            // @PLN25 — `Optional` is dep-transparent (see `depending`).
            Type::RefVar(tp) | Type::Optional(tp) => return tp.depend(),
            // P197: a tuple's effective dependencies are the union of
            // its elements'.  Dedup to keep the vector compact.
            Type::Tuple(elems) => {
                for e in elems {
                    for d in e.depend() {
                        if !v.contains(&d) {
                            v.push(d);
                        }
                    }
                }
            }
            _ => {}
        }
        v
    }

    #[must_use]
    pub fn content(&self) -> Type {
        match self {
            Type::Index(tp, _, dep)
            | Type::Radix(tp, _, dep)
            | Type::Trie(tp, _, dep)
            | Type::Hash(tp, _, dep)
            | Type::Sorted(tp, _, dep) => Type::Reference(*tp, dep.clone()),
            Type::Vector(tp, _) => *tp.clone(),
            // `Optional(τ)` shares τ's storage (@FR-L-Null), so a nullable collection holds
            // exactly what the bare one holds.  Answering `Unknown` instead leaves a literal
            // with no element hint — which a `vector` survives, because its elements retype
            // it, and a KEYED collection cannot, because the key has nowhere to come from.
            Type::RefVar(tp) | Type::Optional(tp) => tp.content(),
            _ => Type::Unknown(0),
        }
    }

    /// Do these two types belong to the same KIND — *not* are they the same type.
    ///
    /// Any two `Reference`s are "same" here whatever struct they name, and likewise any
    /// two `Enum`s or `Vector`s; only the outer constructor is compared. That is what
    /// callers asking "is this the same shape of thing" want, and it is a trap for
    /// callers asking "may this binding hold that value" — the loop-variable
    /// reuse check once asked with `is_same`, so `for r in as_a { … } for r in as_b { … }`
    /// over two different structs passed, and the second loop then read B's records
    /// through A's layout with no diagnostic and no crash.
    ///
    /// **Use [`Type::is_equal`] for type IDENTITY** — it compares the struct a
    /// `Reference` names and the element of a `Vector`, while still ignoring the
    /// differences that are not type differences (integer ranges, text deps, fn-ref
    /// capture lists).
    #[must_use]
    pub fn is_same(&self, other: &Type) -> bool {
        // Two `Type::Function`s compare by SHAPE (params + return),
        // ignoring the dep list — a fn-ref's dep list records which closure
        // vars it captured, which differs per binding site, so a raw `==`
        // wrongly reports two structurally-identical fn-refs as different
        // (e.g. the loop-var reuse check fired on `for f in a {…}` then
        // `for f in b {…}` even though both are `fn(integer)->integer`).
        if let (Type::Function(sp, sr, _, sc), Type::Function(op, or, _, oc)) = (self, other) {
            return sc.ret_ref() == oc.ret_ref()
                && sp.len() == op.len()
                && sp.iter().zip(op.iter()).all(|(a, b)| a.is_equal(b))
                && sr.is_equal(or);
        }
        // `Optional(τ)` is a COMPILE-TIME wrapper over the same runtime layout, so two
        // nullables are the same kind exactly when their bases are. Peel it, or every
        // dep-ignoring rule below becomes unreachable for a `τ?`: derived `==` on the
        // wrapper compares the INNER deps, so a `text?` handed back through a local and
        // one returned straight from a call read as different types — with the same
        // name, which is how it presents (*"cannot unify: text? and text?"*).
        //
        // Peeled on BOTH sides only. A `τ?` and a bare `τ` stay different kinds, which
        // is the whole of DN1: one admits null and the other refuses it.
        if let (Type::Optional(s), Type::Optional(o)) = (self, other) {
            return s.is_same(o);
        }
        self == other
            || (matches!(self, Type::Enum(_, _, _)) && matches!(other, Type::Enum(_, _, _)))
            || (matches!(self, Type::Reference(_, _)) && matches!(other, Type::Reference(_, _)))
            || (matches!(self, Type::Vector(_, _)) && matches!(other, Type::Vector(_, _)))
            || (matches!(self, Type::Integer(_)) && matches!(other, Type::Integer(_)))
            || (matches!(self, Type::Text(_)) && matches!(other, Type::Text(_)))
            || (matches!(self, Type::Iterator(..)) && matches!(other, Type::Iterator(..)))
    }

    /// `@FR-I-Break` — a cursor type written with `#break`: the parameter it types may end
    /// the loop walking it.
    #[must_use]
    pub fn declares_break(&self) -> bool {
        matches!(self.peel_link().base(), Type::Iterator(_, _, k) if k.has(CursorKeeps::BREAK))
    }

    /// `@FR-I-Keep` — what a cursor of this type keeps (none for anything else).
    #[must_use]
    pub fn cursor_keeps(&self) -> CursorKeeps {
        match self.peel_link().base() {
            Type::Iterator(_, _, k) => *k,
            _ => CursorKeeps::NONE,
        }
    }

    #[must_use]
    pub fn is_equal(&self, other: &Type) -> bool {
        // `Rewritten(T)` is a marker on a variable that has been rewritten
        // into append statements; semantically the type is still T.  Compare
        // through the wrapper so a `vector<T>` LHS matches a `vector<T>` RHS
        // even when only one side carries the marker.
        if let Type::Rewritten(inner) = self {
            return inner.is_equal(other);
        }
        if let Type::Rewritten(inner) = other {
            return self.is_equal(inner);
        }
        match (self, other) {
            (Type::RefVar(s), Type::RefVar(o)) => return s.is_equal(o),
            (Type::Enum(s, s_tp, _), Type::Enum(o, o_tp, _)) => return *s == *o && *s_tp == *o_tp,
            (Type::Reference(r, _), Type::Reference(o, _)) => return r == o,
            (Type::Vector(r, _), Type::Vector(o, _)) => {
                return r.is_equal(o) && r.same_element_storage(o);
            }
            (Type::Hash(r, rf, _), Type::Hash(o, of, _))
            | (Type::Radix(r, rf, _), Type::Radix(o, of, _)) => return r == o && rf == of,
            (Type::Trie(r, rf, _), Type::Trie(o, of, _)) => return r == o && rf == of,
            (Type::Sorted(r, rf, _), Type::Sorted(o, of, _))
            | (Type::Index(r, rf, _), Type::Index(o, of, _)) => return r == o && rf == of,
            // `@FR-I-Keep` — a binding may declare what a generator keeps, so the attributes
            // are not part of an iterator's identity here; an argument is checked against the
            // parameter's apart (`Parser::refuse_missing_keeps`).
            (Type::Iterator(s, si, _), Type::Iterator(o, oi, _)) => {
                return s.is_equal(o) && si.is_equal(oi);
            }
            // A parameter's `#break` is a hidden flag in the call, so two function types agree
            // on it exactly (`@FR-I-Break`).
            (Type::Function(sp, sr, _, sc), Type::Function(op, or, _, oc)) => {
                return sc.ret_ref() == oc.ret_ref()
                    && sp.len() == op.len()
                    && sp
                        .iter()
                        .zip(op.iter())
                        .all(|(a, b)| a.is_equal(b) && a.declares_break() == b.declares_break())
                    && sr.is_equal(or);
            }
            // A `τ?` is the same type as another `τ?` when the types it wraps are the same
            // type.  Derived `==` on the wrapper compares the INNER's deps, so one `Ps?`
            // handed back through a local and another returned straight from a call read as
            // two different types — with the same name, since the renderer omits deps
            // (*"cannot change type from `fn(integer) -> Ps?` to `fn(integer) -> Ps?`"*).
            // [`Self::is_same`] has carried this peel for exactly that presentation.
            //
            // Restricted to inners that CARRY deps, and that restriction is the whole of it:
            // a scalar has none, so for it derived `==` is comparing the SPEC, and an
            // integer's spec is its WIDTH — which this routine deliberately collapses
            // (loft#663, the width is layout-bearing).  Peeling scalars made `u8?` and a
            // wider `integer?` one type and lost the implicit narrowing check with them.
            (Type::Optional(s), Type::Optional(o))
                if s.deps_ref().is_some() && o.deps_ref().is_some() =>
            {
                return s.is_equal(o);
            }
            // T1.7: tuple equality ignores `not_null` on Integer elements (runtime type is same).
            (Type::Tuple(se), Type::Tuple(oe)) => {
                return se.len() == oe.len()
                    && se.iter().zip(oe.iter()).all(|(a, b)| a.is_equal(b));
            }
            _ => {}
        }
        self == other
            || (matches!(self, Type::Integer(_)) && matches!(other, Type::Integer(_)))
            || (matches!(self, Type::Text(_)) && matches!(other, Type::Text(_)))
    }

    /// Do two types occupy the SAME bytes when they are the ELEMENT
    /// of a vector?  In a register an `integer` and a `u8` are one type, which
    /// is why [`Self::is_equal`] compares two scalar integers by kind alone.
    /// In a vector they are not: the element width IS the stride, so handing a
    /// `vector<integer>` to a `vector<u8>` parameter re-reads each 8-byte
    /// element as eight 1-byte ones — silently, since the element COUNT is
    /// stored and still agrees.
    ///
    /// Two integer elements are one storage when their BYTES mean the same values: the same
    /// nullability and width, as the storage home derives them (`Data::narrow_vector_element`
    /// — a null code is reserved for a `τ?` element only), and below 8 bytes the same encoding
    /// base, since a narrow element is stored as `value - part_min`.  So `u8` and
    /// `integer limit(0, 255)` are one storage, `limit(100, 355) size(1)` is not `u8` although
    /// both are one byte, and every 8-byte element is stored raw and is one storage whatever
    /// range it declares (`@FR-C-Refl` decided on storage — D-types-26).
    #[must_use]
    pub fn same_element_storage(&self, other: &Type) -> bool {
        match (self.base(), other.base()) {
            (Type::Integer(a), Type::Integer(b)) => {
                let (a_null, b_null) = (
                    matches!(self, Type::Optional(_)),
                    matches!(other, Type::Optional(_)),
                );
                let (a_w, b_w) = (a.byte_width(a_null), b.byte_width(b_null));
                a_null == b_null
                    && a_w == b_w
                    && (a_w >= 8 || a.part_min(a_w, a_null) == b.part_min(b_w, b_null))
            }
            (Type::Vector(a, _), Type::Vector(b, _)) => a.same_element_storage(b),
            // A tuple element stores its members INLINE at their own widths (`(u8, u8)` is
            // two bytes, `(integer, integer)` sixteen), so two tuples are one layout only
            // when every member is.
            (Type::Tuple(a), Type::Tuple(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .zip(b.iter())
                        .all(|(x, y)| x.same_element_storage(y))
            }
            _ => true,
        }
    }

    #[must_use]
    pub fn size(&self, nullable: bool) -> u8 {
        // @PLN25 slice (b): `Optional(τ)` shares its base's storage width — peel the marker.
        if let Type::Integer(spec) = self.base() {
            // H6: derive from the ONE range→width home so the field WRITE width
            // (this, via `set_field_check`) cannot drift from the READ width
            // (`IntegerSpec::byte_width`, via `get_val`).  Honours the value
            // range only — `forced_size` is handled by the callers (they check
            // the alias size before reaching here), matching the prior contract.
            spec.range_to_width(nullable)
        } else {
            0
        }
    }

    /// The type the way the PROGRAM writes it — for a diagnostic a user has to act on.
    ///
    /// Identical to [`Type::name`] everywhere except the keyed collections, whose key list
    /// `name` renders with `{:?}`: `index<Rec,[("id", true)]>` for what the source spells
    /// `index<Rec[id]>`.  A `reduce` refusal naming its accumulator type is what
    /// put that string in front of a user; an earlier refusal worked around it by naming
    /// only the KIND.
    ///
    /// Kept SEPARATE from `name` rather than fixing it in place, and that separation is the
    /// whole point: `name` is not a renderer, it is the SCHEMA KEY.  `typedef.rs`'s wrapper
    /// types are built from it (`main_vector<…>`) and `state` looks stores up by it
    /// (`self.database.name(&tp.name(data))`), so re-spelling a keyed type there re-IDENTIFIES
    /// it — generated `init()` replays a different type order and the emitted Rust references
    /// a temp no line binds (rustc E0425).  Two jobs, two
    /// functions: `name` answers "which type is this?", this answers "what did they write?".
    #[must_use]
    pub fn source_name(&self, data: &Data) -> String {
        self.render(data, true)
    }

    /// Which type is this?  The SCHEMA KEY, not a renderer — see [`Type::source_name`] for
    /// the user-facing spelling and for what changing this one breaks.
    #[must_use]
    pub fn name(&self, data: &Data) -> String {
        self.render(data, false)
    }

    /// The ONE type renderer; `source` picks which of the two jobs above it is doing.
    ///
    /// The two spellings differ at the keyed collections and nowhere else, which is what
    /// makes a single body with one flag the honest shape.  Held apart as two match
    /// statements they drifted three times — and never at a
    /// keyed arm, always at a CONSTRUCTOR that had not learned to recurse: `source_name`
    /// grew arms for `Optional` and `&`, so `hash<It[k]>?` read right, while a
    /// `fn(&hash<It[k]>)` still fell to a catch-all that rendered its parameters through the
    /// schema key.  Here the recursion carries `source` with it, so a type is spelled one
    /// way all the way down and a constructor cannot be forgotten — the arm either recurses
    /// or it is a leaf, and a leaf reads the same under both jobs.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn render(&self, data: &Data, source: bool) -> String {
        /// `-` marks a descending field; `parse_fields` stores ascending as `true`.
        fn ordered(keys: &[(String, bool)]) -> String {
            keys.iter()
                .map(|(k, asc)| if *asc { k.clone() } else { format!("-{k}") })
                .collect::<Vec<_>>()
                .join(", ")
        }
        match self {
            Type::Optional(tp) => format!("{}?", tp.render(data, source)),
            Type::Rewritten(tp) => tp.render(data, source),
            Type::RefVar(tp) => format!("&{}", tp.render(data, source)),
            // A type-variable placeholder is the fifth arm where the two jobs differ, and it
            // differs in BOTH directions.  The DIAGNOSTIC names the variable the reader wrote:
            // two headers may both write `T` and bind different placeholders, so the second is
            // minted as `T#2`, which the source cannot write.  The KEY may not take that
            // spelling — `Data::type_var_spelling`'s contract is that "the internal name stays
            // the key everything else looks up", and the collapse erases exactly the
            // distinction a key exists to make.  It also erases the line between a placeholder
            // and a USER type of the same name, which is the sharper half: a generic header's
            // `vector<T>` and a program's `struct T { … }` both keyed `main_vector<T>`, so the
            // program's vector resolved the TEMPLATE's wrapper and every record-level walk read
            // its elements at the placeholder's layout.  The key therefore takes
            // the `__typevar_` row spelling `typedef.rs` already mints for the placeholder's
            // runtime row — one escape, for one reason, so the def table and the type table
            // name a placeholder the same way.
            Type::Enum(t, _, _) | Type::Reference(t, _)
                if data.is_type_var_placeholder(*t) && source =>
            {
                Data::type_var_spelling(&data.def(*t).name).to_string()
            }
            Type::Enum(t, _, _) | Type::Reference(t, _) if data.is_type_var_placeholder(*t) => {
                format!(
                    "{}{}",
                    crate::database::TYPEVAR_ROW_PREFIX,
                    data.def(*t).name
                )
            }
            // An instance of a generic struct (@PLN165 D3/D5) is SHOWN as its template applied to
            // its arguments, each spelled as the reader wrote it — `Box<T>` for the open
            // instance keyed `Box<T#5>`, `Box<u8>` where the key carries the width.  The key
            // keeps the def name.
            Type::Reference(t, _) | Type::Enum(t, _, _)
                if source && data.def(*t).instance_of != u32::MAX =>
            {
                let d = data.def(*t);
                let args: Vec<String> = d
                    .instance_args
                    .iter()
                    .map(|a| a.render(data, true))
                    .collect();
                format!("{}<{}>", data.def(d.instance_of).name, args.join(", "))
            }
            // `__nullable<R>` is how a list or a field stores the `R?` the author wrote.
            Type::Enum(t, _, _) | Type::Reference(t, _)
                if source && let Some(payload) = data.nullable_payload_struct(*t) =>
            {
                format!(
                    "{}?",
                    Type::Reference(payload, Deps::none()).render(data, true)
                )
            }
            // A `__tuple<…>` RECORD is how `(T-Ref-Rep)` stores the tuple a record-backed `&(…)`
            // names; the author wrote the TUPLE, so a message shows `(integer, text)` and not the
            // compiler's record.  The key keeps the def name.
            Type::Reference(t, _) if source && data.def(*t).name.starts_with("__tuple<") => {
                let members: Vec<String> = data
                    .def(*t)
                    .attributes
                    .iter()
                    .map(|a| a.typedef.render(data, true))
                    .collect();
                format!("({})", members.join(", "))
            }
            Type::Enum(t, _, _) | Type::Reference(t, _) => data.def(*t).name.clone(),
            Type::Text(_) => "text".to_string(),
            Type::Vector(tp, _) if matches!(tp as &Type, Type::Unknown(_)) => "vector".to_string(),
            Type::Vector(tp, _) => format!("vector<{}>", tp.render(data, source)),
            // The four keyed arms ARE the difference between the two jobs.  The key list is
            // a `Vec` the schema key renders with `{:?}` — `index<Rec,[("id", true)]>`,
            // carrying a Rust tuple and a boolean whose meaning (ascending) has no spelling
            // in the language — where the author wrote `index<Rec[id]>`.  `trie` carries ONE
            // key and already renders it as written, so it needs no pair.
            Type::Sorted(tp, key, _) if source => {
                format!("sorted<{}[{}]>", data.def(*tp).name, ordered(key))
            }
            Type::Index(tp, key, _) if source => {
                format!("index<{}[{}]>", data.def(*tp).name, ordered(key))
            }
            // `hash` and `spatial` carry no direction, so their keys are plain names.
            Type::Hash(tp, key, _) if source => {
                format!("hash<{}[{}]>", data.def(*tp).name, key.join(", "))
            }
            Type::Radix(tp, key, _) if source => {
                format!("spatial<{}[{}]>", data.def(*tp).name, key.join(", "))
            }
            Type::Sorted(tp, key, _) => {
                format!("sorted<{},{key:?}>", data.def(*tp).name)
            }
            Type::Hash(tp, key, _) => format!("hash<{},{key:?}>", data.def(*tp).name),
            Type::Index(tp, key, _) => format!("index<{},{key:?}>", data.def(*tp).name),
            Type::Radix(tp, key, _) => {
                format!("spatial<{},{key:?}>", data.def(*tp).name)
            }
            Type::Trie(tp, key, _) => format!("trie<{}[{key}]>", data.def(*tp).name),
            Type::Routine(tp) => format!("fn {}[{tp}]", data.def(*tp).name),
            // Plan-07 phase 6.1 — explicit user-facing rendering for the
            // remaining variants.  Pre-fix these fell through to the
            // Display impl which lower-cases the debug format
            // (e.g. `tuple([integer(...), text([])])`); user-visible
            // error messages now render proper loft-surface syntax.
            Type::Unknown(_) => "unknown".to_string(),
            Type::Null => "null".to_string(),
            Type::Void => "void".to_string(),
            Type::Never => "never".to_string(),
            Type::Boolean => "boolean".to_string(),
            Type::Float => "float".to_string(),
            Type::Single => "single".to_string(),
            Type::Character => "character".to_string(),
            // A width declared through a stdlib alias reads as the alias the author wrote
            // (`Box<u8>`): the key's `integer(0, 255)` is no spelling the parser reads, and a
            // debugger seed annotated with it could not be evaluated (@PLN165 D10).
            // Every integer, at any depth (a vector's element, a tuple member, a
            // parameter), by the name `integer_spec_name` gives it: its alias or its range as
            // the parser reads it back.
            Type::Integer(spec) if source => data.integer_spec_name(spec),
            Type::Integer(spec) if spec.source_name().is_some() => {
                spec.source_name().unwrap_or("integer").to_string()
            }
            Type::Integer(spec) => format!("integer({}, {})", spec.min, spec.max),
            Type::Keys => "keys".to_string(),
            Type::Iterator(elem, _, keeps) => {
                format!("iterator<{}{}>", elem.render(data, source), keeps.render())
            }
            Type::Tuple(elems) => {
                let inner = elems
                    .iter()
                    .map(|e| e.render(data, source))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("({inner})")
            }
            Type::Function(params, ret, _, consts) => {
                let p = params
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        let r = t.render(data, source);
                        if consts.is(i) {
                            format!("const {r}")
                        } else {
                            r
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                if matches!(ret.as_ref(), Type::Void) {
                    format!("fn({p})")
                } else {
                    let r_inner = if consts.ret_ref() {
                        if let Type::RefVar(inner) = ret.base() {
                            inner.render(data, source)
                        } else {
                            ret.render(data, source)
                        }
                    } else {
                        ret.render(data, source)
                    };
                    let c_prefix = if consts.ret_const() { "const " } else { "" };
                    let amp = if consts.ret_ref() { "&" } else { "" };
                    format!("fn({p}) -> {c_prefix}{amp}{r_inner}")
                }
            }
        }
    }

    #[must_use]
    pub fn show(&self, data: &Data, vars: &Function) -> String {
        match self {
            Type::RefVar(tp) => format!("&{}", tp.show(data, vars)),
            Type::Enum(t, false, _) => data.def(*t).name.clone(),
            Type::Reference(t, dep) | Type::Enum(t, true, dep) => {
                format!("ref({}){}", data.def(*t).name, Self::dep_var(dep, vars))
            }
            Type::Vector(tp, dep) if matches!(tp as &Type, Type::Unknown(_)) => {
                format!("vector{}", Self::dep_var(dep, vars))
            }
            Type::Vector(tp, dep) => format!(
                "vector<{}>{}",
                tp.show(data, vars),
                Self::dep_var(dep, vars)
            ),
            Type::Sorted(tp, key, dep) => {
                format!(
                    "sorted<{},{key:?}>{}",
                    data.def(*tp).name,
                    Self::dep_var(dep, vars)
                )
            }
            Type::Hash(tp, key, dep) => format!(
                "hash<{},{key:?}>{}",
                data.def(*tp).name,
                Self::dep_var(dep, vars)
            ),
            Type::Index(tp, key, dep) => format!(
                "index<{},{key:?}>{}",
                data.def(*tp).name,
                Self::dep_var(dep, vars)
            ),
            Type::Trie(tp, key, dep) => format!(
                "trie<{}[{key}]>{}",
                data.def(*tp).name,
                Self::dep_var(dep, vars)
            ),
            Type::Radix(tp, key, dep) => {
                format!(
                    "spatial<{},{key:?}>{}",
                    data.def(*tp).name,
                    Self::dep_var(dep, vars)
                )
            }
            Type::Routine(tp) => format!("fn {}[{tp}]", data.def(*tp).name),
            Type::Text(dep) if dep.is_empty() => "text".to_string(),
            Type::Text(dep) => format!("text{}", Self::dep_var(dep, vars)),
            // `τ?` is the base plus the marker.  Without this arm it falls to the `Debug`
            // catch-all, which spells a struct by its def NUMBER and a dep list as
            // `deps { items: [0] }` — and the dump is the primary debugging instrument, so a
            // type rendered by number points the reader at nothing.  [`Type::name`] carries
            // the same arm for the user-facing spelling.
            Type::Optional(tp) => format!("{}?", tp.show(data, vars)),
            Type::Tuple(elems) => {
                let inner = elems
                    .iter()
                    .map(|e| e.show(data, vars))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("({inner})")
            }
            _ => self.to_string(),
        }
    }

    fn dep_var(dep: &Vec<u16>, vars: &Function) -> String {
        let mut ls = BTreeSet::new();
        for d in dep {
            ls.insert(vars.name(*d).to_string());
        }
        let mut res = Vec::new();
        for v in ls {
            res.push(v);
        }
        if res.is_empty() {
            String::new()
        } else {
            format!("{res:?}")
        }
    }

    #[must_use]
    pub fn argument(&self, data: &Data, d_nr: u32) -> String {
        match self {
            Type::Reference(t, link) if link.is_empty() => data.def(*t).name.clone(),
            Type::Reference(t, link) => {
                format!("{}{:?}", data.def(*t).name, Self::dep_att(data, d_nr, link))
            }
            Type::Text(dep) if dep.is_empty() => "text".to_string(),
            Type::Text(dep) => format!("text{:?}", Self::dep_att(data, d_nr, dep)),
            // Recursed rather than left to the `show` fallback below: an argument type's deps
            // name ATTRIBUTES, and `show` renders them as frame variables.
            Type::Optional(tp) => format!("{}?", tp.argument(data, d_nr)),
            _ => {
                let d = data.def(d_nr);
                self.show(data, &Function::new(&d.name, d.position.file.as_str()))
            }
        }
    }

    fn dep_att(data: &Data, d_nr: u32, dep: &Vec<u16>) -> Vec<String> {
        let mut ls = BTreeSet::new();
        for d in dep {
            // A dep list is attribute-indexed only at parse time; after scopes
            // runs it holds FRAME var numbers, which this display helper cannot
            // resolve (no Function at hand).  Render those positionally instead
            // of indexing out of bounds (par-synthesized defs hit this).
            match data.def(d_nr).attributes.get(*d as usize) {
                Some(a) => ls.insert(a.name.clone()),
                None => ls.insert(format!("#{d}")),
            };
        }
        let mut res = Vec::new();
        for v in ls {
            res.push(v);
        }
        res
    }
}

// ── T1.1 — Tuple element layout helpers ─────────────────────────────────────

/// Natural-alignment of a single element type, in bytes.
/// Plan-14 phase 07 (P234 runtime): does this type carry a lifetime
/// concern that requires store-side ownership tracking?  Used by the
/// function-return rewrite in `parser/definitions.rs` to decide
/// whether a `Type::Tuple(elems)` return must be re-routed through
/// the synthetic `__tuple<…>` struct (so the existing struct-return
/// `ref_return` / `text_return` ownership-transfer machinery applies).
///
/// Lifetime-bearing = goes through `text_return` / `ref_return` as a
/// direct function return today: Text, Reference, Vector, Enum-struct,
/// Sorted / Hash / Index / Radix keyed collections, RefVar.  Tuples
/// recursively inherit the concern from any element.
///
/// Pure-value tuples (every element is a scalar value type — Integer,
/// Float, Single, Boolean, Character, Enum-no-payload, Function fn-ref)
/// continue to use Rust's tuple ABI under `--native` (the T1.8a path
/// for `(integer, integer)` and similar shapes).
#[must_use]
pub fn has_lifetime_concern(t: &Type) -> bool {
    // @PLN25 — read through `Optional`: a `τ?` has the SAME storage as `τ` (the reason
    // [`element_stack_align`] below peels it too), so whether a slot may be absent cannot
    // change whether the value in it owns a store.  Without the peel a `-> (W?, integer)`
    // return was not promoted to the synthetic-struct ABI while its DENSE twin
    // `-> (W, integer)` was, and the un-promoted path dropped the tail: the tuple was
    // emitted as a discarded statement and the function returned null, which `--native`
    // read back as `(null, 0)` while `--interpret` answered correctly off stack residue.
    if let Type::Optional(inner) = t {
        return has_lifetime_concern(inner);
    }
    matches!(
        t,
        Type::Text(_)
            | Type::Reference(_, _)
            | Type::Vector(_, _)
            | Type::Enum(_, true, _)
            | Type::Sorted(_, _, _)
            | Type::Hash(_, _, _)
            | Type::Index(_, _, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _)
            | Type::RefVar(_)
    ) || matches!(t, Type::Tuple(elems) if elems.iter().any(has_lifetime_concern))
}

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

#[cfg(test)]
mod dep_faces_agree {
    //! A dep list has three verbs — READ ([`Type::depend`]), SET ([`Type::with_deps`]) and
    //! CLEAR ([`Type::deps_mut`]) — and each one used to spell its own arm list.  They drifted
    //! by an `Optional`, so a nullable heap local's dep could be read and set and never
    //! removed, and no such local could be made an owner.
    //!
    //! This asserts they agree, variant by variant, so a variant added to one is a failing
    //! test rather than a silent no-op at whichever site asks the other question.  `Tuple` is
    //! the documented exception: its deps are the UNION of its elements', so there is no single
    //! list to hand back and `deps_mut` cannot serve it.
    use super::{Deps, Type};

    /// Every single-dep-list variant, built carrying frame dep `7`.
    fn one_of_each() -> Vec<(&'static str, Type)> {
        let d = || Deps::frame(vec![7]);
        vec![
            ("Text", Type::Text(d())),
            ("Reference", Type::Reference(1, d())),
            (
                "Vector",
                Type::Vector(Box::new(Type::Integer(super::IntegerSpec::signed32())), d()),
            ),
            ("Enum", Type::Enum(1, true, d())),
            ("Sorted", Type::Sorted(1, Vec::new(), d())),
            ("Hash", Type::Hash(1, Vec::new(), d())),
            ("Index", Type::Index(1, Vec::new(), d())),
            ("Radix", Type::Radix(1, Vec::new(), d())),
            ("Trie", Type::Trie(1, String::new(), d())),
            (
                "Function",
                Type::Function(
                    Vec::new(),
                    Box::new(Type::Void),
                    d(),
                    crate::data::ConstParams::NONE,
                ),
            ),
        ]
    }

    #[test]
    fn read_and_clear_reach_the_same_variants() {
        for (name, mut tp) in one_of_each() {
            assert_eq!(tp.depend(), vec![7], "{name}: the READ face lost the dep");
            let cleared = tp
                .deps_mut()
                .map(|to| {
                    to.iter().position(|x| *x == 7).map(|pos| to.remove(pos));
                })
                .is_some();
            assert!(
                cleared,
                "{name}: the READ face sees a dep the CLEAR face cannot reach"
            );
            assert!(
                tp.depend().is_empty(),
                "{name}: the CLEAR face did not remove what it reached"
            );
        }
    }

    /// The two questions are different and both are needed: `is_unknown` is the
    /// settledness test (a wrapper over a stub is a WRITTEN type), `has_unknown` the
    /// decidability test (a stub anywhere means "not yet").  Reading `Optional(Unknown)`
    /// with the first where the second was meant is what refused a forward alias behind a
    /// `?` on pass 1 (@PLN153 phase 0).
    #[test]
    fn a_stub_under_a_wrapper_is_settled_but_not_decidable() {
        let stub = Type::Unknown(7);
        assert!(stub.is_unknown() && stub.has_unknown());
        let wrapped = Type::optional(stub.clone());
        assert!(!wrapped.is_unknown(), "a written wrapper is settled");
        assert!(
            wrapped.has_unknown(),
            "…but a stub under it is not decidable"
        );
        let deep = Type::Tuple(vec![
            Type::Boolean,
            Type::Vector(Box::new(wrapped), Deps::none()),
        ]);
        assert!(
            deep.has_unknown(),
            "found at any depth through the keystone"
        );
        assert!(
            !Type::optional(Type::Boolean).has_unknown(),
            "and absent when there is none"
        );
    }

    #[test]
    fn the_dep_transparent_wrappers_peel_on_both_faces() {
        for (name, inner) in one_of_each() {
            for (wrap_name, mut wrapped) in [
                ("Optional", Type::Optional(Box::new(inner.clone()))),
                ("RefVar", Type::RefVar(Box::new(inner.clone()))),
            ] {
                assert_eq!(
                    wrapped.depend(),
                    vec![7],
                    "{wrap_name}<{name}>: the READ face did not peel"
                );
                assert!(
                    wrapped.deps_mut().is_some(),
                    "{wrap_name}<{name}>: the CLEAR face did not peel"
                );
            }
        }
    }
}

#[cfg(test)]
mod renumber_frame_deps_tests {
    //! @PLN104 — the type-dep half of a variable renumber (the piece the
    //! `remap_var_deep`-only retbuf swap was missing, loft-lang/loft#568).
    use super::{Deps, Type};

    fn text(dep: Vec<u16>) -> Type {
        Type::Text(Deps::frame(dep))
    }

    #[test]
    fn plain_frame_dep_moves() {
        let mut t = text(vec![2]);
        t.renumber_frame_deps(2, 99);
        assert_eq!(t.depend(), vec![99]);
    }

    #[test]
    fn non_matching_dep_untouched() {
        let mut t = text(vec![5]);
        t.renumber_frame_deps(2, 99);
        assert_eq!(t.depend(), vec![5]);
    }

    #[test]
    fn u16_max_marker_preserved() {
        let mut t = text(vec![u16::MAX, 2]);
        t.renumber_frame_deps(2, 99);
        assert_eq!(t.depend(), vec![u16::MAX, 99]);
    }

    #[test]
    fn recurses_into_vector_and_function() {
        let mut v = Type::Vector(Box::new(text(vec![2])), Deps::frame(vec![2]));
        v.renumber_frame_deps(2, 99);
        let Type::Vector(inner, d) = &v else { panic!() };
        assert_eq!(inner.depend(), vec![99]);
        assert_eq!(&d.items, &vec![99]);

        // A fn type renumbers its OWN dep and leaves its SIGNATURE alone: `args` and
        // `ret` are the callee's declared types in DEF space (attribute indices), which
        // a caller-side variable swap must not relocate.  This half of the test used to
        // assert the opposite; it only ever built the signature with `Deps::frame`, so
        // it never exercised the case it was wrong about.
        let mut f = Type::Function(
            vec![text(vec![2])],
            Box::new(text(vec![2])),
            Deps::frame(vec![2]),
            crate::data::ConstParams::NONE,
        );
        f.renumber_frame_deps(2, 99);
        let Type::Function(args, ret, d, ..) = &f else {
            panic!()
        };
        assert_eq!(
            args[0].depend(),
            vec![2],
            "a callee's parameter type is DEF space"
        );
        assert_eq!(ret.depend(), vec![2], "a callee's return type is DEF space");
        assert_eq!(
            &d.items,
            &vec![99],
            "the fn value's own dep is caller frame space"
        );
    }

    #[test]
    fn three_way_swap_exchanges_two_indices() {
        // swap frame vars 2 and 3 via the temp-index dance the caller uses.
        let mut t = Type::Tuple(vec![text(vec![2]), text(vec![3]), text(vec![2, 3])]);
        let tmp = 100u16;
        t.renumber_frame_deps(2, tmp);
        t.renumber_frame_deps(3, 2);
        t.renumber_frame_deps(tmp, 3);
        let Type::Tuple(items) = &t else { panic!() };
        assert_eq!(items[0].depend(), vec![3]); // was 2
        assert_eq!(items[1].depend(), vec![2]); // was 3
        assert_eq!(items[2].depend(), vec![3, 2]); // was [2,3]
    }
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
    use super::{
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
        use super::{Deps, holds_dbref, is_dbref};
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
        use super::{Deps, holds_dbref};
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

/// Plan-06 phase 5b' (DESIGN.md D12) — recursive walk of a `Value`
/// tree collecting every `Value::Call(callee, _)` edge.  Pushes
/// `(callee, caller_d_nr)` pairs onto `edges`.
///
/// Skips `Value::CallRef` (runtime function reference) — phase 5e
/// pessimises CallRef-routed callers because the actual callee is
/// not statically known.
#[allow(clippy::similar_names)]
fn collect_callees(value: &Value, caller: u32, edges: &mut Vec<(u32, u32)>) {
    match value {
        Value::Call(callee, args) => {
            edges.push((*callee, caller));
            for a in args {
                collect_callees(a, caller, edges);
            }
        }
        Value::CallRef(_, args) => {
            // The actual callee is a runtime value; skip the edge,
            // but still walk arg expressions for nested Call edges.
            for a in args {
                collect_callees(a, caller, edges);
            }
        }
        Value::Block(b) => {
            for v in &b.operators {
                collect_callees(v, caller, edges);
            }
        }
        Value::Insert(vs) => {
            for v in vs {
                collect_callees(v, caller, edges);
            }
        }
        Value::If(c, t, e) => {
            collect_callees(c, caller, edges);
            collect_callees(t, caller, edges);
            collect_callees(e, caller, edges);
        }
        Value::Loop(body) => {
            for v in &body.operators {
                collect_callees(v, caller, edges);
            }
        }
        Value::Set(_, rhs) => {
            collect_callees(rhs, caller, edges);
        }
        // Every OTHER node descends via the keystone rather than being treated as a leaf.
        //
        // This arm used to be `_ => {}`, with a comment saying a missed variant would surface
        // as a "callers_of returns empty" regression because the phase-5e tests covered it.
        // They did not: the only recursion test builds a `Value::If`, and the arms above never
        // included `Return`, `Drop` or `Span` — which are not future variants, they are the
        // ones a body uses every day.  So `fn f() { return g(); }` recorded NO edge from `f`
        // to `g`, and the caller index simply did not know about it.
        //
        // Descending through the keystone means a variant nobody thought of cannot silently
        // become a leaf, which is the property the old comment claimed and did not have.
        other => {
            other.for_each_child(&mut |c| collect_callees(c, caller, edges));
        }
    }
}

impl Display for Type {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Type::Integer(s) if s.source_name().is_some() => {
                f.write_str(s.source_name().unwrap_or("integer"))
            }
            Type::Integer(IntegerSpec { min, max, .. }) => {
                f.write_str(&format!("integer({min}, {max})"))
            }
            Type::Vector(tp, link) if matches!(tp as &Type, Type::Unknown(_)) => {
                f.write_str(&format!("vector#{link:?}"))
            }
            _ => f.write_str(&format!("{self:?}").to_lowercase()),
        }
    }
}

#[derive(Debug)]
pub struct Argument {
    pub name: String,
    pub typedef: Type,
    pub default: Value, // @F17 — default parameter value
    pub constant: bool, // @F18 — const parameters (compile-time mutation check)
    /// Where the `&` of a `&T` parameter sits, as `(line, column)`, or `(0, 0)` when the
    /// parameter has none.  Captured at the declaration because that is the only place the
    /// token's own position is known: by the time `needless-reference-parameter` decides the
    /// `&` is pointless, the parser is past the whole signature, and the fallback it used —
    /// the variable's source — points into the function BODY.  So the notice's caret was on
    /// the wrong line and `loft fix` had no span to delete.
    ///
    /// Parse-time only, like [`Attribute::lexeme`]: the check runs in the same pass that
    /// fills this, and a position is not a fact the IR store needs to carry.
    pub ref_pos: (u32, u32),
    /// Where the `const` of a `const T` parameter sits, as `(line, column)`, or `(0, 0)`
    /// when there is none.  The `&` field's twin, for `needless-const-parameter`, and
    /// captured separately because one parameter can carry both.
    pub const_pos: (u32, u32),
    /// C23-R7 — the compiler made this parameter (a dispatcher's, a hidden buffer's copy), so
    /// its attribute's [`Attribute::label`] is its name; false for one the program declared.
    pub name_made: bool,
}

impl Argument {
    /// `@FR-B-Name` — what a test of a compiler prefix reads: the name when the compiler made
    /// this parameter, empty when the program declared it ([`Attribute::label`]).
    #[must_use]
    pub fn label(&self) -> &str {
        if self.name_made { &self.name } else { "" }
    }
}

/// @PLN187 (@C140) — where a declared type names a user `type` alias, by position: the alias
/// itself, a vector's elements, a tuple's members.  `type Handle = integer` declared without
/// `pub` is ABSTRACT outside its file (`parser::abstract_alias`), so the checker follows these
/// positions through a program while the `Type` stays the alias's underlying type.  A
/// position no alias names is `Plain`; a compound whose positions are all plain is `Plain`.
/// `@FR-R-CompleteWrite` — the mints of a function whose literal group writes every field, so
/// the default prefill writes nothing that survives.  Decided ONCE, in `close_program`
/// (`opt::complete_write`), and read by every backend: the interpreter's code generator emits
/// the no-prefill twin opcode (`OpDatabaseNP`, `OpNewRecordNP`), rustc and the C write their
/// no-prefill mint.  Keyed so later passes cannot stale it: `locals` by the variable an
/// `OpDatabase(v, …)` mints (every such site covers), `mints` by an `OpNewRecord`'s parent type
/// (every mint of it in the function covers).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct NoPrefill {
    pub locals: BTreeSet<u16>,
    pub mints: BTreeSet<u16>,
}

impl NoPrefill {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.locals.is_empty() && self.mints.is_empty()
    }

    /// The program image's spelling: `l<v>,<v>;m<tp>,<tp>`, `""` for none.
    #[must_use]
    pub fn encode(&self) -> String {
        if self.is_empty() {
            return String::new();
        }
        let join = |s: &BTreeSet<u16>| s.iter().map(u16::to_string).collect::<Vec<_>>().join(",");
        format!("l{};m{}", join(&self.locals), join(&self.mints))
    }

    /// The inverse of [`Self::encode`]; anything it did not write reads as none.
    #[must_use]
    pub fn decode(s: &str) -> Self {
        let mut out = Self::default();
        for part in s.split(';') {
            let (set, rest) = match part.split_at_checked(1) {
                Some(("l", r)) => (&mut out.locals, r),
                Some(("m", r)) => (&mut out.mints, r),
                _ => continue,
            };
            set.extend(rest.split(',').filter_map(|x| x.parse::<u16>().ok()));
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum AliasFact {
    #[default]
    Plain,
    /// The value IS the alias (its def number).
    Alias(u32),
    /// A vector whose elements carry the inner fact.
    Vector(Box<AliasFact>),
    /// A tuple whose members carry these facts, in order.
    Tuple(Vec<AliasFact>),
    /// An empty vector literal `[]` — fits a vector of any fact.  Never recorded.
    Empty,
    /// A lambda whose body yields the inner fact — what binds a generic's result type
    /// variable (`map(v, |x| x)`).  Never recorded.
    Lambda(Box<AliasFact>),
}

impl AliasFact {
    #[must_use]
    pub fn is_plain(&self) -> bool {
        matches!(self, AliasFact::Plain)
    }

    /// Every alias the fact names, at any position.
    pub fn aliases(&self, out: &mut Vec<u32>) {
        match self {
            AliasFact::Alias(a) => out.push(*a),
            AliasFact::Vector(inner) => inner.aliases(out),
            AliasFact::Tuple(ms) => ms.iter().for_each(|m| m.aliases(out)),
            AliasFact::Plain | AliasFact::Empty | AliasFact::Lambda(_) => {}
        }
    }

    /// `vector<inner>`, plain when its elements are.
    #[must_use]
    pub fn vector(inner: AliasFact) -> AliasFact {
        match inner {
            AliasFact::Plain | AliasFact::Empty => AliasFact::Plain,
            f => AliasFact::Vector(Box::new(f)),
        }
    }

    /// `(members…)`, plain when every member is.
    #[must_use]
    pub fn tuple(members: Vec<AliasFact>) -> AliasFact {
        let members: Vec<AliasFact> = members
            .into_iter()
            .map(|m| {
                if m == AliasFact::Empty {
                    AliasFact::Plain
                } else {
                    m
                }
            })
            .collect();
        if members.iter().all(AliasFact::is_plain) {
            AliasFact::Plain
        } else {
            AliasFact::Tuple(members)
        }
    }

    /// The IR's text for it: `""` plain, `a<n>` an alias, `v<f>` a vector, `t(<f>,…)` a tuple,
    /// `_` a plain member inside a tuple.
    #[must_use]
    pub fn encode(&self) -> String {
        fn put(f: &AliasFact, out: &mut String) {
            match f {
                AliasFact::Plain | AliasFact::Empty | AliasFact::Lambda(_) => out.push('_'),
                AliasFact::Alias(a) => {
                    out.push('a');
                    out.push_str(&a.to_string());
                }
                AliasFact::Vector(inner) => {
                    out.push('v');
                    put(inner, out);
                }
                AliasFact::Tuple(ms) => {
                    out.push_str("t(");
                    for (i, m) in ms.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        put(m, out);
                    }
                    out.push(')');
                }
            }
        }
        if self.is_plain() {
            return String::new();
        }
        let mut out = String::new();
        put(self, &mut out);
        out
    }

    /// The inverse of [`Self::encode`]; anything unreadable is `Plain`.
    #[must_use]
    pub fn decode(text: &str) -> AliasFact {
        fn get(b: &[u8], at: &mut usize) -> AliasFact {
            match b.get(*at) {
                Some(b'a') => {
                    *at += 1;
                    let start = *at;
                    while b.get(*at).is_some_and(u8::is_ascii_digit) {
                        *at += 1;
                    }
                    std::str::from_utf8(&b[start..*at])
                        .ok()
                        .and_then(|d| d.parse().ok())
                        .map_or(AliasFact::Plain, AliasFact::Alias)
                }
                Some(b'v') => {
                    *at += 1;
                    AliasFact::vector(get(b, at))
                }
                Some(b't') if b.get(*at + 1) == Some(&b'(') => {
                    *at += 2;
                    let mut ms = Vec::new();
                    loop {
                        ms.push(get(b, at));
                        match b.get(*at) {
                            Some(b',') => *at += 1,
                            Some(b')') => {
                                *at += 1;
                                break;
                            }
                            _ => break,
                        }
                    }
                    AliasFact::tuple(ms)
                }
                Some(b'_') => {
                    *at += 1;
                    AliasFact::Plain
                }
                _ => AliasFact::Plain,
            }
        }
        let mut at = 0;
        get(text.as_bytes(), &mut at)
    }
}

#[derive(Clone)]
#[allow(clippy::struct_excessive_bools)] // independent property flags (mutable/constant/const_field/nullable/primary); an enum would add indirection without clarity
pub struct Attribute {
    /// Name of the attribute for this definition
    pub name: String,
    pub typedef: Type,
    /// This attribute is mutable.
    pub mutable: bool,
    /// Only return the default on this field.
    pub constant: bool,
    /// This field is `const` — write-once at construction; a later reassignment
    /// is rejected. See doc/claude/plans/40-const-fields/.
    pub const_field: bool,
    /// This field is VALUE-const (`v: const T` — `const` before the TYPE): the value it
    /// holds is a read-only borrow, so every mutation THROUGH it (`s.v.x=`, `s.v[i]=`,
    /// `s.v+=`) is rejected, while a rebind `s.v = other` is allowed.  Composes with
    /// `const_field`: `const v: const T` is fully frozen.  @PLN40 Phase 2 (deep-frozen
    /// records); enforced by `validate_write`'s LHS chain-walk.
    pub value_const: bool,
    /// L7: init(expr) field — stored at creation, writable after. `$` allowed.
    pub init: bool,
    /// This attribute is allowed to be null in the substructure.
    pub nullable: bool,
    /// This attribute is holding the primary reference of its records.
    pub(crate) primary: bool,
    /// Hidden return-mechanism parameter added by `text_return` or `ref_return`.
    /// Not a user-declared parameter — should be excluded from dep propagation.
    pub hidden: bool,
    /// C23-R7 — the compiler made this name (`__retbuf`, `__brk_x`, a closure's `x__own`); a
    /// program's parameter or a local promoted to a hidden buffer keeps the program's name.
    /// Each site that adds a hidden attribute says which.
    pub name_made: bool,
    /// `@FR-R-WorkBuffer` — this hidden parameter is a WORK BUFFER: a vector local of the
    /// body that never leaves its frame, promoted to storage the caller supplies.  Hidden
    /// and compound like a return buffer, but not one: it carries no result, so every
    /// route that builds a frame by hand (the argv entry, a par worker, the shared-cdylib
    /// bridge, the engine host, placement) reads this mark to hand it a scratch store or
    /// the null sentinel — never the caller's offered result record.
    pub work_buffer: bool,
    /// @PLN187 (C140) — a field declared `pub`: outside its file it can be read, written,
    /// matched and named in a literal.  Every field is private to its file without it.
    pub pub_field: bool,
    /// The initial value of this attribute if it is not given.
    pub value: Value,
    /// A constraint expression checked on every field write.
    /// Parsed from `assert(expr)` or `assert(expr, message)` in field definitions.
    pub check: Value,
    /// Optional message for a failed constraint check.
    pub check_message: Value,
    /// Post-2c: when the field's declared type was an integer alias with a
    /// `size(N)` annotation (e.g. `i32`), this holds the alias def_nr so
    /// `fill_database` / codegen can consult `forced_size(alias_nr)`.  `0`
    /// means "no alias" — fall back to the limit()-based heuristic.
    /// @PLN187 — where this parameter's or field's DECLARED type names a `type` alias.
    pub fact: AliasFact,
    pub alias_d_nr: u32,
    /// P213: for fn-ref struct fields, the def_nr of the lambda assigned
    /// at the (single) construction site.  Used by `fill_database`'s
    /// `Type::Function` arm to look up the lambda's `closure_record`
    /// schema and register `cb__closure_rec` as `Parts::Vector(closure_kt)`.
    /// `u32::MAX` = no capturing-lambda assignment seen yet (or never
    /// will be — non-capturing case).  Heterogeneous shapes (different
    /// lambdas with different capture schemas) are rejected at the
    /// second assignment site by `set_field_check`.
    pub assigned_lambda_d_nr: u32,
    /// @PLN86 P6.8 (F8b) — the `group#right` capability links the host put on this
    /// member: a struct field's read/update/append rights, or a function parameter's
    /// `…#default` lock.  The single home for both (one fact, one place), so they
    /// round-trip through the IR store (`ATTR_LINKS`) — a warm-cached host type / library
    /// keeps its links instead of losing them with the parser side-maps.  Empty = an
    /// unlinked member.
    pub links: Vec<String>,
    /// @PLN35 — the field marked `#lexeme` on a token-enum variant carries the token's surface
    /// text, so a bare literal in a slice pattern (`[ "fn", … ]`) matches against it (see
    /// `parse_vector_match`'s literal-element path).  Set while parsing the enum, read when a
    /// pattern desugars — in another file too, whose enum is placed from a header, so the IR
    /// store carries it (@PLN249 B10).
    pub lexeme: bool,
}

impl Argument {
    /// C23-R7 — a parameter the parser read from a parameter list: the program's name.
    #[must_use]
    pub fn var_name(&self) -> crate::variables::VarName<'_> {
        crate::variables::VarName::written(&self.name)
    }
}

impl Attribute {
    /// C23-R7 — this parameter's name as its variable is bound: a hidden parameter is the
    /// compiler's (a return buffer, a work buffer), every other the program's.
    #[must_use]
    pub fn var_name(&self) -> crate::variables::VarName<'_> {
        crate::variables::VarName::new(&self.name, self.name_kind())
    }

    /// C23-R7 — whose name this parameter's is (see [`Self::var_name`]).
    #[must_use]
    pub fn name_kind(&self) -> crate::variables::NameKind {
        if self.name_made {
            crate::variables::NameKind::Made
        } else {
            crate::variables::NameKind::Written
        }
    }

    /// `@FR-B-Name` — what the compiler asks of this parameter's name: its label when the
    /// compiler made the parameter (a hidden buffer, a dispatcher's), empty when the program
    /// wrote it (C23-R12).  Every test of a compiler prefix reads this; a message reads `name`.
    #[must_use]
    pub fn label(&self) -> &str {
        if self.name_made { &self.name } else { "" }
    }
}

/// The prefix of a fn field's UNION closure record, before the name of the first record it
/// unites.  A lambda's own record is `__closure_<function>_<n>`, so what follows `__closure_`
/// here starts with a digit and then a letter: no function name does, and `__closure_u_` was
/// also the start of every closure record of a function called `u`.
pub const UNION_RECORD: &str = "__closure_0u_";

/// What follows a capture's name in the name of its EXIT slot, the hidden slot of a fn field's
/// closure record by which that record takes the frame's store over (`@FR-L-CapOwn`).  A `#` is
/// in no name a program writes, so no captured variable is taken for one.
pub const EXIT_SLOT: &str = "#exit";

impl Debug for Attribute {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&format!("{}:{}", self.name, self.typedef))
    }
}

/// Plan-06 phase 5a (DESIGN.md D8.1) — purity classification of a
/// function definition for the `is_par_safe` analyser.
///
/// Set by the `#pure` and `#impure(category)` annotations parsed
/// from `default/*.loft` (and user code, future).  Phase 5b's
/// analyser uses this to short-circuit: a worker fn that calls a
/// `Pure` or `Impure(HostIo|Prng|Io)` stdlib fn is itself still
/// par-safe; calls into `Impure(ParentWrite|ParCall)` are rejected.
///
/// `Unknown` (the default) means "no annotation provided" — phase
/// 5b conservatively treats this as `Impure(ParentWrite)` to avoid
/// false-positive par-safety classifications.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Purity {
    /// No annotation — conservatively treated as parent-write
    /// impure by the analyser to avoid false positives.
    #[default]
    Unknown,
    /// `#pure` — the value is the only effect: no observable side effect, no parent-store
    /// write, and (what a native's declaration also promises) it always returns and reports
    /// nothing, so `@FR-R-PureReuse` may compute a call ahead of a test that skipped it.
    /// Always par-safe.
    Pure,
    /// `#impure(category)` — observable side effect, classified by
    /// category for the par-safety analyser's per-call check.
    Impure(ImpureCategory),
}

/// Plan-06 phase 5a (DESIGN.md D8.1) — sub-classification of
/// observable side effects.  Distinguishes "writes parent state"
/// (forbidden in par workers) from "has side effects but doesn't
/// write parent state" (allowed; host bridges serialise).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ImpureCategory {
    /// Host I/O — log_*, print, file read/write through host
    /// bridges.  Allowed in par workers; the host serialises.
    HostIo,
    /// PRNG state mutation — random_int, random_seed, etc.  Allowed
    /// in par workers (non-deterministic across runs but correct).
    Prng,
    /// Filesystem / network I/O beyond host_io — write_file,
    /// delete_file, network ops.  Allowed in par workers; user
    /// accepts that I/O happens in parallel.
    Io,
    /// Writes to a parent-side store via its first argument
    /// (vector_add, hash_set, vector_insert, vector_remove, etc.).
    /// Compile error in par workers when first arg is non-local.
    ParentWrite,
    /// Spawns parallel workers — par, par_fold, parallel_for.
    /// Allowed if inner worker fn is par-safe (DESIGN.md D8 R2);
    /// the analyser recurses.
    ParCall,
}

/// Which length-counted key form a definition name has ([`Data::split_key`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyKind {
    /// `t_<LEN><spelling>_<method>` — a method, keyed on its receiver's spelling.
    Method,
    /// `f_<LEN><spelling>_<name>` — a free member of an overload set, keyed on the spelling
    /// of every declared parameter.
    FreeOverload,
    /// `i_<LEN><spelling>_<template key>` — an INSTANCE of a generic: the identity spelling
    /// of every type it binds, joined with `#`, then the key of the template it was made from
    /// (`D-Key`, @PLN165).
    Instance,
}

/// A length-counted definition key read back into its parts by [`Data::split_key`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KeyParts<'a> {
    pub kind: KeyKind,
    /// The length-counted part: a receiver's spelling, or a full parameter spelling.
    pub spelling: &'a str,
    /// What follows the `_` separator — the name the source wrote.
    pub rest: &'a str,
}

#[derive(Clone, PartialEq, Debug)]
pub enum DefType {
    // Not yet known, must be filled in after the first parse pass.
    Unknown,
    // A normal function cannot be defined twice.
    Function,
    // Dynamic function, where all arguments hold references to multiple implementations we can choose
    Dynamic,
    // The possible values are EnumValue definitions in the childs.
    Enum,
    // The parent is the Enum.
    EnumValue,
    // A structure, with possibly conditional fields in the childs.
    Struct,
    // A vector with a unique content (can be a base Type, Struct, Enum or Vector)
    Vector,
    // A type definition, for now only the base types.
    Type,
    // A static constant.
    Constant,
    // A generic function template parameterised by a single type variable.
    // Not compiled until instantiated at a concrete call site.
    Generic,
    // I2: an interface declaration — a named set of required method signatures.
    // Method stubs are stored as attributes on this definition.
    // Used by bounded generics (<T: InterfaceName>) for satisfaction checking (I6).
    Interface,
    // @PLN165 D2 (`D-Template`): a generic STRUCT or ENUM — `struct Box<T> { v: T }`.  Its own
    // kind, so every site that asks `def_type == Struct` reads a template as NOT a struct: it
    // is never laid out and never emitted.  Its instances (`Box<integer>`) are ordinary
    // structs, minted per argument list.
    TypeTemplate,
}

impl Display for DefType {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&format!("{self:?}"))
    }
}

impl DefType {
    /// The kind as a diagnostic names it, article included: "an enum", "a type template".
    #[must_use]
    pub fn described(&self) -> &'static str {
        match self {
            DefType::Unknown => "an undefined name",
            DefType::Function | DefType::Dynamic => "a function",
            DefType::Enum => "an enum",
            DefType::EnumValue => "an enum variant",
            DefType::Struct => "a struct",
            DefType::Vector => "a vector type",
            DefType::Type => "a type",
            DefType::Constant => "a constant",
            DefType::Generic => "a generic function",
            DefType::Interface => "an interface",
            DefType::TypeTemplate => "a type template",
        }
    }
}

pub use crate::database::{LinkedFieldGroup, LinkedFieldKind};

/// [`Definition::op_priority`] of a `#hot` operator: the first slots, run inline.
pub const OP_HOT: u8 = 0;
/// [`Definition::op_priority`] of an operator with no priority mark.
pub const OP_NORMAL: u8 = 1;
/// [`Definition::op_priority`] of a `#cold` operator: the last slots, two-byte opcodes.
pub const OP_COLD: u8 = 2;

/// A deviation from the coding standard written above a routine, with its reason
/// (`@FR-F-Mark`, @C199): it says the routine departs from one rule
/// on purpose.  Kept on the definition; what checks it comes with the standard's later steps.
#[derive(Debug, PartialEq, Clone)]
pub enum RoutineMark {
    /// `#recursive "<what bounds the depth>"`, or `#recursive unbounded "<why>"`.
    Recursive { unbounded: bool, why: String },
    /// `#long "<why it is one routine>"`: over 100 lines.
    Long(String),
    /// `#unmeasured "<why>"`: outside the measured set on purpose.
    Unmeasured(String),
    /// `#allocates "<what keeps that safe>"`: measured, and reaches the heap once warm.
    Allocates(String),
}

/// What a marker above a loop with no end of its own says (@PLN244 § The markers).
#[derive(Debug, PartialEq, Clone)]
pub enum LoopMarkKind {
    /// `#ends "<what ends it>"`.
    Ends(String),
    /// `#bound <expression>`: at most that many rounds, checked outside a shipped build
    /// (`@FR-F-Bound`, `Parser::loop_bound_check`).
    Bound(Value),
    /// `#endless "<why>"`: it runs until something outside stops it.
    Endless(String),
    /// `#decreases <measure>`: an integer that is at least 0 where each round starts and below
    /// its value at the round before, checked outside a shipped build (`@FR-F-Decreases`,
    /// `Parser::loop_decreases_check`).
    Decreases(Value),
}

/// A loop's marker, at the `for` or `while` it stands above.
#[derive(Debug, PartialEq, Clone)]
pub struct LoopMark {
    pub at: Position,
    pub kind: LoopMarkKind,
}

/// Game definition, the data cannot be changed, there can be instances with differences
// `Definition` is the parser's per-definition RECORD, and its boolean columns are independent
// facts about one definition rather than a state machine that could be an enum — `bound_holder`
// is a fact about what a name IS, and it does not exclude any of the others.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone)]
pub struct Definition {
    /// Is this a bound HOLDER — a generic's type variable, or an interface's associated type?
    ///
    /// Set by `create_bound_method_stubs`, which is the one place that knows.  A DURABLE flag
    /// and not a structural test: `is_type_var_placeholder` is the natural reading and does not
    /// survive the two passes, so an associated type keyed as concrete on pass 1 and as a
    /// holder on pass 2.  Read by `Data::key_type_name`.
    pub bound_holder: bool,
    pub name: String,
    pub source: u16,
    /// Type of definition.
    pub def_type: DefType,
    /// Parent definition for `EnumValue` or `StructPart`. Initial `u32::MAX`.
    pub parent: u32,
    /// The index behind [`Data::children_of`]: this definition's first child, and the next
    /// child of its own parent, as definition numbers (`u32::MAX` = none), kept in ascending
    /// order.  DERIVED from `parent` and written only by [`Data::set_parent`] and the index
    /// rebuild, so a variant lookup walks the enum's variants and not every definition in
    /// the program (@PLN166 B4: `enums_with_variant` scanned the whole table once per enum
    /// per call, 3.5 % of a compile).  Two links inside the record rather than a list per
    /// definition, so the index allocates nothing the front-end allocation ratchet could see.
    pub(crate) first_child: u32,
    pub(crate) next_sibling: u32,
    /// The source file position where this is defined, only allow redefinitions within the same file.
    /// This might eventually also limit access to protected internals.
    pub position: Position,
    /// Allowed attributes
    pub attributes: Vec<Attribute>,
    /// Allowed attributes on name
    pub attr_names: HashMap<String, usize>,
    /// Possible code associated with this definition. The attributes are parameters.
    pub code: Value,
    /// Related type for fields, and the return type for functions
    pub returned: Type,
    /// Whether the return type was declared `not null` (only meaningful for functions)
    /// @PLN187 — where the DECLARED result type names a `type` alias (`-> Handle`,
    /// `-> (Handle, u8)`); for an alias definition, where its right-hand side does.
    /// `returned` holds the underlying type; this keeps what a caller in another file sees,
    /// so a non-`pub` alias can stay abstract there (C140).
    pub returned_fact: AliasFact,
    /// `@FR-R-CompleteWrite`: this function's mints that skip the default prefill.
    pub no_prefill: NoPrefill,
    pub returned_not_null: bool,
    /// Rust code
    pub rust: String,
    /// Native symbol name for `#native "symbol"` extern dispatch; empty if not native.
    pub native: String,
    /// loft#2227 — for a `#native` with a heap answer, the type id its answer is copied out
    /// with when the native built it in an argument's store (`Stores::own_bridge_answer`): the
    /// ELEMENT type of a vector answer, the record type of a record answer.  `u16::MAX` for
    /// every other definition.  Set by the parser, which alone may register a type.
    pub native_answer_tp: u16,
    /// The function's call-gate capability link — a `group#right` token written in
    /// the signature (@PLN86, e.g. `fs#read`); empty if unlinked.  The sandbox
    /// admission walk gates a TRUSTED symbol against the active profile's grants; a
    /// sandboxed def's own link is ignored (its capabilities derive from what it
    /// reaches, not a self-label).
    ///
    /// Persisted through the IR store (`DEF_CAP`) so a `#cap`-tagged stdlib loaded
    /// from the `LOFT_STDLIB_CACHE` bundle still gates correctly; mirrored in
    /// `selfhost/src/ir.loft` (`Definition.cap`).
    pub cap: String,
    /// Interpreter operator code
    pub op_code: u16,
    /// Position inside the generated code
    pub code_position: u32,
    /// Code length for this function
    pub code_length: u32,
    /// Entry in the known types for the database
    pub known_type: u16,
    /// Known variables inside this definition
    pub variables: Function,
    /// Whether this definition was declared with `pub`.
    pub pub_visible: bool,
    /// @PLN46 W2 — `#null_safe`: the author asserts every nullable parameter
    /// tolerates null and yields a defined result, so the undefended-fault warning
    /// is suppressed for a fault-prone expression passed DIRECTLY as an argument.
    /// Persisted through the IR store (`DEF_NULL_SAFE`) so a `#null_safe`-annotated
    /// stdlib helper loaded from the `LOFT_STDLIB_CACHE` bundle still suppresses;
    /// mirrored in `selfhost/src/ir.loft` (`Definition.null_safe`).
    pub null_safe: bool,
    /// A standard-library operator's dispatch priority, from `#hot` / `#cold`: [`OP_HOT`] runs
    /// inline in the lean loop on its registers and takes a one-byte opcode, [`OP_COLD`] is
    /// rare and takes a two-byte one, [`OP_NORMAL`] is everything else.  Read at parse time
    /// (`Data::op_code`) and by the `fill.rs` generator.  The image carries it as `op_hot` /
    /// `op_cold` (`DEF_OP_HOT`, `DEF_OP_COLD`), so the loft interpreter numbers the operators
    /// by the same rule.
    pub op_priority: u8,
    /// @PLN102 arc C — `#superseded "Y"`: the bare name of the successor symbol
    /// this callable is superseded by (e.g. `"write_through"`).  Empty = not
    /// superseded.  Set by the `#superseded` attribute; step 1 only parses +
    /// stores it (nothing reads it yet, so it is inert).  A later step reads it
    /// at the call chokepoint to steer an OWNED-source caller toward `Y`, and a
    /// `make ci` lint checks `Y` resolves and this body is a shim over it.
    /// Persisted through the IR store (`DEF_SUPERSEDED`) so a `#superseded`
    /// stdlib symbol loaded from the `LOFT_STDLIB_CACHE` bundle keeps its mark;
    /// mirrored in `selfhost/src/ir.loft` (`Definition.superseded`).
    pub superseded: String,
    /// @PLN24 arc A — the C symbol a `#c` binding names, e.g. `"PQstatus"`.
    /// Empty = not a C binding.  Deliberately NOT stored in `native`: that
    /// field means "dispatch this as a Rust native symbol", and a `#c` function
    /// is not one — reusing it would route the call into the Rust bridge
    /// registry instead of leaving arc A inert.
    ///
    /// Persisted through the IR store (`DEF_C_SYMBOL`) so a cached program does
    /// not come back with the binding silently unbound; mirrored in
    /// `selfhost/src/ir.loft` (`Definition.c_symbol`).
    pub c_symbol: String,
    /// @PLN24 arc A — the C signature exactly as declared, e.g. `"int(void*)"`.
    /// Empty = not a C binding.
    ///
    /// Kept as the author's own spelling rather than a parsed structure,
    /// because the widths it resolves to depend on the TARGET (`long` is 64
    /// bits on Linux, 32 on Windows) — so the portable thing to persist is the
    /// text, and `c_signature::of` is the single place that turns it into
    /// widths.  Nothing may re-derive those from the loft types: `integer` is
    /// i64 whatever the C function takes, which is the whole point.
    pub c_sig: String,
    /// Definition number of the closure record struct for capturing lambdas.
    /// `u32::MAX` if this function does not capture.
    pub closure_record: u32,
    /// Plan-22 phase 01 — names of captured bindings whose value is
    /// mutated inside the lambda body.  Empty for non-capturing
    /// lambdas, for read-only captures (case A), and for non-lambda
    /// definitions.  Populated by `Parser::collect_mutated_captures`
    /// after the lambda body is parsed.  Phases 02-05 consume this
    /// to drive case B/C/D classification + lowering.
    pub mutated_captures: Vec<String>,
    /// Plan-22 phase 02d-i — names of LOCAL bindings in THIS
    /// function's scope that are captured-and-mutated by some
    /// inner lambda, where the local's type is a scalar
    /// (Integer / Text / Float / Single / Boolean / Character /
    /// plain Enum).  Populated by the accumulator pass when an
    /// inner lambda's `mutated_captures` includes scalar-typed
    /// names: we push those names onto the parent function's
    /// `scalars_to_box` so a future 02d-iii pass can rewrite the
    /// outer binding to a hidden cell.
    ///
    /// The accumulator runs in pass 1 (right after each lambda's
    /// mutation walker), so by pass 2 the parent function knows
    /// which of its locals need boxing — required because the
    /// outer-binding decision happens at variable-init time
    /// (BEFORE the lambda literal is parsed).
    ///
    /// Detection-only at phase 02d-i: the field is populated but
    /// not yet consumed.  Phase 02d-iii does the actual
    /// outer-binding rewrite.
    pub scalars_to_box: Vec<String>,
    /// I2: for generic functions — the `def_nr`s of all required interface bounds.
    /// Empty for non-generic or unbounded generic functions.  Multiple bounds (`<T: A + B>`)
    /// are stored as multiple entries; checked for conflicting method signatures at I6.
    pub bounds: Vec<u32>,
    /// @PLN165 D2 — a TYPE TEMPLATE's variables (their placeholders) in HEADER order, which is
    /// the order `Box<integer, text>` binds its arguments in.  Empty for anything else.
    pub type_params: Vec<u32>,
    /// @PLN165 D3 — the type template this struct was minted from (`Box<integer>` → `Box`), or
    /// `u32::MAX`.  A stored fact: reading it back out of the instance's NAME is the decoder
    /// problem finding 3 names.  For an arm of a `parallel` block, the function it was taken
    /// from (`scopes::arm_bodies`).
    pub instance_of: u32,
    /// @PLN165 D3 — the instance's type arguments, in the template's header order.
    pub instance_args: Vec<Type>,
    /// @PLN165 arc E — `#builtin`: this stdlib declaration is a built-in's SIGNATURE — its
    /// place in the name's overload set, its method spelling, what hover and the API listing
    /// read — and a call that selects it lowers through the compiler's special form of its
    /// name, as the bare call always has.  A marker on the declaration, never a name test.
    /// Persisted through the IR store (`DEF_BUILTIN`), mirrored in `selfhost/src/ir.loft`.
    pub builtin: bool,
    /// @FR-F-Test (C23-R10) — written `#test`: a zero-parameter function the test runner and a
    /// program without `main` run as a test.  Persisted through the IR store (`DEF_TEST_MARK`).
    pub test_mark: bool,
    /// @PLN244 — the deviation markers written above this routine ([`RoutineMark`]).  Not
    /// persisted through the IR store yet: nothing reads them from a cached library.
    pub marks: Vec<RoutineMark>,
    /// @PLN244 — the markers above the loops of this routine's body ([`LoopMark`]), in
    /// source order.
    pub loop_marks: Vec<LoopMark>,
    /// C23-R7 — the compiler made this definition (a lambda, its closure record, a parameter
    /// default's function, ...): it is filed under [`made_key`] in the name index, so no name a
    /// program writes reaches it, and a program may define the same name for itself.
    /// Persisted through the IR store (`DEF_MADE`).
    pub made: bool,
    /// @PLN182 — written `operator` in place of `fn`: a call of this method is what an
    /// operator form on its `self` type reaches (`a < b` → `compare`).  A plain `fn` of the
    /// same name is an ordinary method.  Persisted through the IR store (`DEF_OPERATOR_FORM`), so
    /// a cached stdlib keeps the mark; mirrored in `selfhost/src/ir.loft`.
    pub operator_form: bool,
    /// `@FR-Const-Foreign` — the declared return type is `-> const T`: the producer hands out
    /// data loft does not own (a mapped file, a library's adopted buffer), so the value is
    /// value-const and a binding of the call's result takes `(Const-Value)` (@C139).
    /// Persisted through the IR store (`DEF_RETURNED_CONST`), so a cached stdlib keeps it;
    /// mirrored in `selfhost/src/ir.loft`.
    pub returned_const: bool,
    /// `@FR-B-RefType-Return` — declared `-> &T`: returns a caller place rather than a value.
    /// Persisted through the IR store (`DEF_RETURNED_REF`), mirrored in `selfhost/src/ir.loft`.
    pub returned_ref: bool,
    /// `@FR-B-RefType-Return` — in-memory cache of the single borrowed parameter index (`u16::MAX`
    /// when unresolved or not a place-returning function).
    pub returned_ref_param: u16,
    /// `@FR-B-RefType-Return`, `@FR-L-OutOfLine` — true when `returned_ref` returns an out-of-line
    /// child-rec field (`OpGetField` inside `OpRefFromChildRec`), so callers wrap the call in
    /// `OpRefFromChildRec`.
    pub returned_ref_ool: bool,
    /// `@PLN237` — what each store does in this body, over every path, in the source's terms:
    /// one `store=… named=… in=… holds=… ends=… returned` line per store, written by the store
    /// records' graphs where an image is emitted after the scope pass (`LOFT_EMIT_SCOPED`,
    /// `store_records::store_facts`); "" elsewhere.  Persisted through the IR store
    /// (`DEF_STORE_FACTS`), mirrored in `selfhost/src/ir.loft`, printed as `[state]` lines.
    pub store_facts: String,
    /// DbRef into CONST_STORE for pre-built vector constants.
    /// `None` for non-constant definitions or constants that couldn't be pre-built.
    pub const_ref: Option<crate::keys::DbRef>,
    /// `@FR-R-Const` — the CONSTANT definition a literal-bodied function stands for, or
    /// `u32::MAX`.  A zero-parameter function whose whole body is one vector literal over
    /// literals (`fn codes() -> vector<integer> { [32, 33, …] }`) is given a synthetic
    /// `DefType::Constant` twin holding that literal, pre-built once in `CONST_STORE` like
    /// a top-level constant; `const_fn::rewrite` answers a call that only READS the result
    /// with a view of it (`OpConstRef`) instead of the call.  Parse-time only: the scope
    /// pass consumes it before the bundle is written, so the codec omits it.
    pub literal_const: u32,
    /// Post-2c: explicit `size(N)` annotation on an integer subtype
    /// (e.g. `pub type i32 = integer size(4);`).  `None` means use the
    /// limit()-based heuristic; `Some(n)` forces the stored-width to n
    /// bytes (n ∈ {1, 2, 4, 8}).
    pub forced_size: Option<u8>,
    /// Plan-06 phase 5a (DESIGN.md D8.1) — purity classification set
    /// by `#pure` / `#impure(category)` annotations.  Default
    /// `Purity::Unknown` (no annotation provided); phase 5b's
    /// `is_par_safe` analyser treats unknown as ParentWrite-impure
    /// for safety.
    pub purity: Purity,
    /// Linked-field groups on this definition's attributes.
    /// Used **exclusively** for tuple elements (one group covering all
    /// `_0`, `_1`, …).
    /// Empty for ordinary user-defined structs.
    pub field_groups: Vec<LinkedFieldGroup>,
    /// Origin tag for definitions the compiler synthesises rather than
    /// the user declaring directly.  `None` for user-written defs
    /// (the common case); `Some(reason)` identifies the synthesis
    /// site (e.g. `"enum_dispatcher"` for the polymorphic stub
    /// `create_enum_dispatch_fn` builds when only per-variant impls
    /// exist).  Used by parser fallbacks (e.g. method-on-parent-enum
    /// dispatch in `parser/fields.rs`) that must distinguish
    /// user-declared methods from auto-generated stubs to avoid
    /// silently bypassing intentional compile-time errors.  The
    /// reason string is `&'static` for zero-cost comparison and easy
    /// grep.
    pub synthetic: Option<&'static str>,
}

impl Definition {
    /// A function the COMPILER wrote, not the author: a lambda's body (`__lambda_*`), an arm of a
    /// `parallel` block (`__arm_*`), or a
    /// default value lowered into a function of its own (`__dflt_*`, loft#699 for a parameter,
    /// loft#703 for a field).  Never an entry point or a test, whatever its signature: a
    /// default's function has no parameter when its value reads none, and every runner that
    /// counted zero-parameter functions ran it as a test — the C test harness then kept the
    /// collection it built.  The marker of a `par` body (`__par_template`) is one too: it has no
    /// body to run.  Every runner's selection asks this one question.
    #[must_use]
    pub fn is_compiler_written_fn(&self) -> bool {
        self.label().starts_with("n___lambda_")
            || self.label().starts_with("n___dflt_")
            || self.label().starts_with("n___arm_")
            || self.label() == "n___par_template"
    }

    /// Is `def` a CORPUS ENTRY POINT — a function a `tests/scripts/` harness may call on its own
    /// in a file that declares no `main`?
    ///
    /// The corpus is a DIFFERENTIAL: the same file, both backends, the same answer.  That holds
    /// only while both halves run the same SET of functions, so the question has to have ONE
    /// answer.  It did not: one harness excluded value-returning helpers and the other
    /// did not, so 165 zero-parameter value-returning functions across 66 corpus files were
    /// executed on the native pass and on no other — and a differential that runs different code
    /// on its two sides cannot report a divergence.
    ///
    /// The three exclusions, and why each is not a style rule:
    ///
    /// * a **parameter** cannot be supplied, so the call cannot be made at all — hidden
    ///   `__work_` / `__ref_` buffers are the compiler's, not the author's, and do not count;
    /// * a **generator** (`-> iterator<T>`) must be driven by a `for`, and calling one standalone
    ///   runs none of its body;
    /// * a **value-returning** helper hands back a store the call then throws away, which leaks
    ///   it — and the convention the corpus is written to is that entry points return `Void` and
    ///   helpers return values for assignment.
    ///
    /// `src/main.rs`'s shipped native entry-point generator asks the same question about the
    /// tests of a program without `main` and says so in as many words: *"a generated entry point that runs a
    /// different SET than the interpreter is a backend divergence the suite reads as a wrong
    /// answer."*  This is that sentence applied to the two TEST harnesses.
    /// Declared in `default/` — the standard library.
    #[must_use]
    pub fn is_stdlib(&self) -> bool {
        crate::file_access::is_stdlib_source(self.position.file.as_str())
    }

    #[must_use]
    pub fn is_corpus_entry_point(&self) -> bool {
        if !matches!(self.def_type, DefType::Function) {
            return false;
        }
        if !self.name.starts_with("n_") || self.is_compiler_written_fn() {
            return false;
        }
        if crate::file_access::is_stdlib_source(self.position.file.as_str()) {
            return false;
        }
        // Only the AUTHOR's parameters count: `text_return` / `ref_return` add hidden buffers.
        if self
            .attributes
            .iter()
            .any(|a| !a.label().starts_with("__work_") && !a.label().starts_with("__ref_"))
        {
            return false;
        }
        matches!(self.returned, Type::Void)
    }

    // ─── @PLN11 arc C — store-backed-field read seam ───────────────────────
    //
    // Read accessors for the `Definition` fields that live in the store schema
    // (`src/ir_schema_gen.rs`).  Routing reads through these methods (rather than
    // touching the `pub` fields directly) is the precondition for swapping the
    // representation to store-backed per subsystem (§ Incremental migration):
    // when the swap lands, the method body reads the store instead of `self`,
    // and every call site is already correct.  Today they are thin field reads —
    // no behaviour change.  The codegen-DERIVED fields (`code_position` /
    // `code_length`) are intentionally NOT seamed: they are recomputed on load,
    // never stored, so they stay native.

    /// Definition name (`n_<fn>` / type name / …).
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// C23-R7 — the name when the compiler made this definition, else `""`: what every test of
    /// a compiler family's prefix (`n___lambda_`, `__closure_`, `__cell_`, ...) reads, so a
    /// program's definition of such a name is an ordinary one.  Messages read [`Self::name`].
    #[must_use]
    pub fn label(&self) -> &str {
        if self.made { &self.name } else { "" }
    }

    /// Is this the UNION closure record of a fn field (`@FR-L-CapOwn`): the one record that
    /// every lambda written into that field shares ([`UNION_RECORD`])?
    #[must_use]
    pub fn is_union_record(&self) -> bool {
        self.label().starts_with(UNION_RECORD)
    }

    /// `#native "symbol"` extern symbol, or empty.
    #[must_use]
    pub fn native(&self) -> &str {
        &self.native
    }

    /// The function's `group#right` call-gate link (@PLN86), or empty if unlinked.
    #[must_use]
    pub fn cap(&self) -> &str {
        &self.cap
    }

    /// `#null_safe` (@PLN46 W2): the author asserts nullable params tolerate null.
    #[must_use]
    pub fn null_safe(&self) -> bool {
        self.null_safe
    }

    /// `#builtin` (@PLN165 arc E): a call selecting this declaration lowers through the
    /// special form of its name.
    #[must_use]
    pub fn builtin(&self) -> bool {
        self.builtin
    }

    /// Written `operator` (@PLN182): the method an operator form on its `self` type reaches.
    #[must_use]
    pub fn operator_form(&self) -> bool {
        self.operator_form
    }

    /// `#superseded "Y"` (@PLN102 arc C): the bare successor-symbol name this
    /// callable is superseded by, or empty if not superseded.  Inert in step 1
    /// (parsed + stored only); a later step reads it to steer owned-source callers.
    #[must_use]
    pub fn superseded(&self) -> &str {
        &self.superseded
    }

    /// If this is a method — stored `t_<LEN><Type>_<method>` (LEN = chars in the
    /// receiver type name) — the `t_<LEN><Type>_` prefix (e.g. `t_4text_` for a
    /// `text` method); `None` for a free fn (`n_…`) or operator (`Op…`).
    #[must_use]
    pub fn method_type_prefix(&self) -> Option<&str> {
        let key = Data::split_key(&self.name).filter(|k| k.kind == KeyKind::Method)?;
        Some(&self.name[..self.name.len() - key.rest.len()])
    }

    /// The user-facing name of this definition — the internal `n_` (free fn) or
    /// `t_<LEN><Type>_` (method) prefix stripped, so `t_4text_contains` reads as
    /// `contains`.  Used by diagnostics (the @PLN102 arc-C steer + fold lint).
    #[must_use]
    pub fn display_name(&self) -> &str {
        let mut name = self.name.split('@').next().unwrap_or(self.name.as_str());
        // An instance displays as its template.
        while let Some(parts) = Data::split_key(name).filter(|k| k.kind == KeyKind::Instance) {
            name = parts.rest;
        }
        if let Some(parts) = Data::split_key(name).filter(|k| k.kind == KeyKind::Method) {
            return Data::form_of_key(parts.rest);
        }
        // A store instance (`n_grow@st1`, @PLN167 C3) displays as the author's `grow`; an
        // operator's key as its form (`@FR-Op-Name`).
        Data::form_of_key(name.strip_prefix("n_").unwrap_or(name))
    }

    /// Source-file id this definition was parsed from.
    #[must_use]
    pub fn source(&self) -> u16 {
        self.source
    }

    /// Source position where this definition is declared.
    #[must_use]
    pub fn position(&self) -> &Position {
        &self.position
    }

    /// The definition's attributes (struct fields / function parameters).
    #[must_use]
    pub fn attributes(&self) -> &[Attribute] {
        &self.attributes
    }

    /// The code body (function body / field default / …).
    #[must_use]
    pub fn code(&self) -> &Value {
        &self.code
    }

    /// A `#c` binding: the C symbol is the whole function, on every backend that calls C.
    /// A `#c_twin` becomes one in the C backend's view (`Data::with_c_twins_bound`).
    #[must_use]
    pub fn is_c_binding(&self) -> bool {
        !self.c_sig.is_empty() && self.code == Value::Null
    }

    /// A `#c_twin`: a loft body, which the interpreter and the rustc writer run, and a C
    /// routine the C backend calls in its place.
    #[must_use]
    pub fn is_c_twin(&self) -> bool {
        !self.c_sig.is_empty() && self.code != Value::Null
    }

    /// The related/return type.
    #[must_use]
    pub fn returned(&self) -> &Type {
        &self.returned
    }

    /// The index of this function's hidden RETURN BUFFER attribute — the out-parameter a
    /// caller allocates so the callee can build its heap result straight into the
    /// destination — or `None` for a function that has none.
    ///
    /// The first hidden attribute of a heap type IS the buffer: `ref_return` appends it, and
    /// the `&text` work buffers (`Type::RefVar`) are a different ABI with its own count
    /// ([`Self::text_work_buffers`]).  One home for it, because three sites were asking the
    /// question with three hand-written copies of the same `matches!` — the parser's
    /// `return_buffer` and `nrvo_collapse_tail_set`, and the scope pass's
    /// ownership-transition free — and a free that disagreed with the substitution about
    /// WHICH attribute the buffer is would free a store the caller still owns.
    ///
    /// Reads the attribute type BARE, and that is the conservative direction here rather
    /// than an oversight: a nullable heap return is loft#896's synthetic `__nullable<S>`
    /// enum with its own delivery, so admitting an `Optional` wrapper would hand the buffer
    /// machinery a return that does not use one.  A caller that finds nothing takes no
    /// action; a caller that finds the wrong attribute frees the wrong store.
    #[must_use]
    pub fn hidden_return_buffer_attr(&self) -> Option<usize> {
        self.attributes.iter().position(|a| {
            a.hidden
                && !a.work_buffer
                && matches!(
                    &a.typedef,
                    Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
                )
        })
    }

    /// How many hidden `&text` work buffers this function's ABI expects.
    ///
    /// `text_return` promotes a text local the return value depends on into a hidden
    /// `RefVar(Text)` out-parameter, and a body can ask more than once — a text local at
    /// the `return` and a `??` / `?` / `if` accumulator at the block tail each take one.
    /// A DIRECT call site knows the callee and mints exactly this many; a fn-ref call site
    /// cannot know which function the slot holds, so it mints the most any candidate could
    /// want ([`Data::fnref_text_buffers`]) and the excess is popped where the target IS
    /// known (`State::fn_call_ref`).  One home for the count, so the two sides of that ABI
    /// cannot disagree about what a buffer is.
    /// @PLN10 Phase A — a USER function returning text with no hidden work buffer ("nwb"):
    /// through the shared-store bridge it needs the caller's destination
    /// (`Parser::crosses_text_bridge`).
    #[must_use]
    pub fn returns_bufferless_text(&self) -> bool {
        // nwb = a real loft **Block** body that returns text WITHOUT a `RefVar(Text)`
        // work buffer.  The discriminator is the Block body itself, NOT
        // `rust()/native()` emptiness: an auto-native library fn inlined into a
        // consumer build (main's @C71) has a Block body AND `native()` set, yet is
        // still an ordinary user text fn whose buffered-vs-bufferless shape is
        // decided solely by the presence of the work-buffer attribute.  emit.rs only
        // ever runs this on Block bodies, so a non-Block (FFI-direct / `#rust` / Null)
        // body is correctly excluded here and handled by the other owned-String signals.
        // @PLN25 slice (b): peel `Optional` — a `text?` return uses the same owned-text ABI.
        matches!(self.returned().base(), Type::Text(_))
            && matches!(self.code(), Value::Block(_))
            && !self.name().starts_with("Op")
            // A user `&text` parameter is not a work buffer: the buffered-vs-bufferless
            // shape reads the HIDDEN buffers only (`text_work_buffers`), else a function
            // with such a parameter is emitted buffered and returns THROUGH it (loft#1338).
            && self.text_work_buffers() == 0
    }

    /// The parameters a fn-ref call of this function passes VISIBLY: every attribute except
    /// the hidden ones (work buffers, result buffers) and the `__closure` the call reads out of
    /// the fn-ref slot.  A `&text` parameter is visible — it is in the fn type the call site
    /// lowers against, so a count that left it out disagreed with the buffers that site
    /// minted, and the trim in `State::fn_call_ref` left a buffer on the frame.
    #[must_use]
    pub fn fnref_visible_params(&self) -> usize {
        self.attributes
            .iter()
            .filter(|a| !a.hidden && a.label() != "__closure")
            .count()
    }

    #[must_use]
    pub fn text_work_buffers(&self) -> usize {
        self.attributes
            .iter()
            .filter(|a| {
                a.hidden && matches!(&a.typedef, Type::RefVar(t) if matches!(**t, Type::Text(_)))
            })
            .count()
    }

    /// Cluster-A (return/bind ownership) — THE one return-ownership query,
    /// shared by both backends.  Answers: *does this function's heap return
    /// BORROW a visible parameter's store (caller must copy / must not free
    /// the source), or is it OWNED/fresh (caller adopts; the callee's source
    /// store is freed via the `0x8000` source-free bit)?*
    ///
    /// Reads `returned().depend()` against the parameter list:
    /// - a dep naming a VISIBLE (non-hidden) attribute → borrowed view (the
    ///   return aliases that parameter; freeing the source would corrupt the
    ///   caller's arg).
    /// - an empty dep → not borrowed (owned/fresh → the source-free bit is set
    ///   and the caller adopts).
    /// - a HIDDEN-only dep (a `ref_return`-promoted `__retbuf`/work-ref attr,
    ///   or the `["??"]` one-buffer marker) → NOT a borrow: the callee minted a
    ///   fresh store into its own buffer param, so the source-free bit stays set.
    /// - an OUT-OF-RANGE dep (def-space list contaminated with a frame var — the
    ///   DEPS_INVENTORY corpus probe found zero of these) → conservatively
    ///   borrowed (never free a maybe-borrowed source), with a debug scream.
    ///
    /// One fact for every reader — see
    /// [STABILITY_REDFLAGS](../doc/claude/STABILITY_REDFLAGS.md) Cluster A (A.4) —
    /// so the backends cannot diverge on the out-of-range / hidden-only edge.
    #[must_use]
    pub fn returns_borrowed_view(&self) -> bool {
        if self.returned_ref {
            return true;
        }
        let attrs = self.attributes();
        self.returned().depend().iter().any(|&d| {
            // A `CALLEE_FRAME_BIT`-tagged note is a closure-internal frame var,
            // never a real attr index; such deps live only on `Type::Function`
            // returns, which the heap-return callers gate out before reaching
            // here.  Assert that invariant so a future caller that violates it
            // is caught rather than silently mis-reading the tag as out-of-range.
            debug_assert!(
                d == u16::MAX || d & 0x8000 == 0,
                "returns_borrowed_view: callee-frame-tagged return dep {d} on \
                 '{}' (closure-internal note reached a heap-return ownership read)",
                self.name()
            );
            // Out-of-range (`None`) = a def-space dep list contaminated with a
            // frame var (the DEPS_INVENTORY corpus probe found zero); scream in
            // debug, then answer conservatively borrowed (never free a
            // maybe-borrowed source).  A visible attr → borrows it; a hidden
            // attr → not a borrow.
            debug_assert!(
                attrs.get(d as usize).is_some(),
                "dep-space violation: returned dep {d} outside attr range of '{}'",
                self.name()
            );
            attrs.get(d as usize).is_none_or(|a| !a.hidden)
        })
    }

    /// loft#1066 — does every `return` in this MONOMORPH hand back a store the body
    /// itself owns, rather than one it borrowed from a parameter?
    ///
    /// A generic template declares `-> T`, which carries no dep, so substitution gives
    /// every monomorph the SAME empty return dep whatever its body does. Both
    /// `f<T>(x: T) -> T { x }` (a borrow of the argument) and
    /// `f<T>(x: T) -> T { y: T = x; y }` (a fresh copy) therefore read as "owned" to
    /// [`Self::returns_borrowed_view`] — which is why the caller-side lift could not be
    /// gated on deps and was gated on the `__retbuf` parameter instead. A monomorph is
    /// built by IR substitution and never gets one, so a fresh store it returned was
    /// owned by nobody: one leaked record per call, on both backends.
    ///
    /// This answers the question deps cannot, from the body. It is a POSITIVE proof and
    /// deliberately an UNDER-approximation: a shape it cannot read answers `false`, which
    /// costs the leak that is already there. Answering `true` wrongly would free a store
    /// the caller still names, and a leak is the better of those two.
    ///
    /// Owned: a `return` of a local, or of a place READ out of a local (`o[0]`, `s.f`) —
    /// a place tail is materialised into a fresh `__ret_N` COPY before it leaves, so what
    /// comes back is this body's store either way. Borrowed: a `return` of a parameter or
    /// of a place read out of one. Unknown, hence `false`: a `return` of a CALL, whose
    /// ownership is the callee's fact and not readable here.
    /// The variable a place chain is ROOTED at — `o[0]`, `s.f`, `v[i].g` all answer the
    /// variable they read out of. `None` when the value is not a place (a call, a literal).
    fn root_var(v: &Value) -> Option<u16> {
        match v.unspan() {
            Value::Var(n) => Some(*n),
            Value::Call(_, args) => args.first().and_then(Self::root_var),
            _ => None,
        }
    }

    /// @PLN157 § V — the variable a return-position struct LITERAL delivers into, when
    /// this body was rewritten to build into its caller's buffer.
    ///
    /// It is an ARGUMENT, and every ownership question below reads an argument as *a store
    /// the caller already holds and this body must not hand over*.  That reading is right
    /// for a VISIBLE parameter (`fn id(a: T) -> T { a }`) and wrong for this one: the hidden
    /// buffer exists FOR the return, and the caller's own lowering — an adopt paired with
    /// `OpFreeRefIfDistinct(__ref_N, v)` — settles at run time whether the store it gets
    /// back is that buffer or a fresh one the callee minted from a null slot.
    ///
    /// `None` once the return publishes a dep: that is `ref_return`'s promoted-buffer ABI,
    /// where the caller COPIES out of the buffer and the borrow reading is the correct one.
    fn value_return_buffer_var(&self) -> Option<u16> {
        if !self.returned.depend().is_empty() {
            return None;
        }
        let a = self.hidden_return_buffer_attr()?;
        let v = self.variables.var(self.attributes[a].var_name());
        (v != u16::MAX).then_some(v)
    }

    /// Does ONE return site hand back a store this body owns?  See
    /// [`Self::monomorph_return_is_fresh`] for what the answer is used for and why it
    /// under-approximates.  `buf` is [`Self::value_return_buffer_var`] — the one argument
    /// that answers "owned" rather than "borrowed".
    fn site_is_fresh(
        v: &Value,
        vars: &crate::variables::Function,
        buf: Option<u16>,
        null_ref: u32,
        self_nr: u32,
    ) -> bool {
        match v.unspan() {
            // A call to ITSELF is fresh when every other site is (loft#1881): a terminating run
            // ends at one of those, and the answer is the AND over all of them, so a body whose
            // other sites borrow is refused on those.  Read as "not proven", a recursive generic
            // copying its base case (`if i == 0 { y: T = v[0]; y } else { ev(v, i - 1) }`) left
            // its result unlifted and leaked one record per inline call, where its concrete
            // twin was lifted and freed (@FR-G-Mono).
            Value::Call(nr, _) if *nr == self_nr => true,
            // Null is a value, not a store — it can neither leak nor dangle.  So is the null
            // REFERENCE (`OpNullRefSentinel()`, `null_ref`), which is how a record-typed
            // `null` tail is spelled: read as "not proven", it refused every instance that
            // ends `… null` after minting on another path, which then leaked one record per
            // inline call where its hand-written twin was lifted and freed (@FR-G-Mono).
            Value::Null => true,
            Value::Call(nr, args) if *nr == null_ref && args.is_empty() => true,
            Value::Var(n) => Self::local_owns(*n, vars, buf),
            // A `return x` hands back `x`.  The scope pass writes one INSIDE a value block
            // whose epilogue frees a local — an operator body that built a `??` or `if`
            // default ends `Object { …; free(default); return __retbuf }` — and read as an
            // unknown shape it refused a body that returns its fresh buffer, so a bounded
            // generic reaching that operator (`fn diff<T: Subtractable>(a, b) -> T { a - b }`)
            // left its result unlifted and leaked one record per inline call (loft#1820).
            Value::Return(inner) => Self::site_is_fresh(inner, vars, buf, null_ref, self_nr),
            // A value-yielding `if` / `match` tail: fresh iff EVERY arm is.
            // Held back while an arm-local of a monomorph was built against the type
            // variable's row and answered a wrong number; with that fixed the arms are
            // ordinary owned locals, and leaving them unclassified only kept the leak.
            // Both arms are required, so one borrowing arm still refuses the whole site —
            // the under-approximation composes rather than being widened away.
            Value::If(_, then, els) => {
                Self::site_is_fresh(then, vars, buf, null_ref, self_nr)
                    && Self::site_is_fresh(els, vars, buf, null_ref, self_nr)
            }
            // A block's value is its tail; an empty one yields nothing to own.
            Value::Block(bl) => bl
                .operators
                .last()
                .is_none_or(|tail| Self::site_is_fresh(tail, vars, buf, null_ref, self_nr)),
            // An `Insert` in tail position yields its last element, as a block does.  It is how
            // loft#2179 spells a returned parameter's copy (`Insert([Set(__ret_param, d),
            // Var(__ret_param)])`, `@FR-F-Ret`): read as an unknown shape, a `match` whose arms
            // return the parameter was "not proven fresh" and its inline result was lifted by
            // nobody — one leaked record per call, where the concrete twin is lifted and freed
            // (`@FR-G-Mono`, loft#2206).
            Value::Insert(ops) => ops
                .last()
                .is_none_or(|tail| Self::site_is_fresh(tail, vars, buf, null_ref, self_nr)),
            // A call THROUGH A FN-REF reaches the `_` arm below and answers "not proven",
            // and that is the honest answer HERE: the target is a runtime value, so this
            // body cannot read the callee's fact.  It is readable one frame up, where the
            // caller named the closure it passed —
            // [`Self::monomorph_fnref_return_slots`] reports which argument positions to
            // resolve and `scopes::monomorph_fnref_return_is_fresh` asks this same
            // question of what they resolve to (loft#1176).
            //
            // ⚠ Not by reading the fn-ref's DEPS.  `scopes::inline_struct_return` decides
            // the same question for a `??` subject with *"only a CAPTURING fn-ref can hand
            // back a store the caller's scope owns"* (loft#1114), and that predicate is
            // inert in THIS position: there the fn-ref is a LOCAL whose type was INFERRED
            // at the bind, so its deps name the closure record, and here it is a PARAMETER
            // whose type was DECLARED (`f: fn(T) -> T`), and a declared fn-type carries no
            // deps whatever value is passed.  Measured: a capturing lambda and a minting
            // one both read "capture-free".  The target's own BODY is what tells them
            // apart, which is why the resolution goes to the definition and not the type.
            other => match Self::root_var(other) {
                Some(n) => Self::local_owns(n, vars, buf),
                // No readable root (a call, a literal-built aggregate): not proven fresh.
                None => false,
            },
        }
    }

    /// Does local `n` OWN what it holds — the return buffer, or a non-parameter that does not
    /// VIEW a parameter through its deps (`@FR-O-Proxy`, the fact the scope pass frees by)?
    /// A loop's element (`for x in v { return x; }`) is a local too, but it depends on the
    /// loop's copy of `v`, which depends on `v`: lifting it freed the caller's own record.
    /// That was hidden while a `null` tail beside it refused the whole body; it is not the
    /// tail that makes the site a borrow.  A dep on a store the frame minted (a vector
    /// local's `__vdb_N`) is ownership, not a view.
    fn local_owns(n: u16, vars: &crate::variables::Function, buf: Option<u16>) -> bool {
        fn views_a_parameter(
            n: u16,
            vars: &crate::variables::Function,
            buf: Option<u16>,
            seen: &mut Vec<u16>,
        ) -> bool {
            if seen.contains(&n) {
                return false;
            }
            seen.push(n);
            vars.tp(n).depend().iter().any(|&d| {
                d < vars.count()
                    && buf != Some(d)
                    && (vars.is_argument(d) || views_a_parameter(d, vars, buf, seen))
            })
        }
        n < vars.count()
            && (buf == Some(n)
                || (!vars.is_argument(n) && !views_a_parameter(n, vars, buf, &mut Vec::new())))
    }

    /// Every value this body can hand back: each explicit `return`, PLUS the body's own
    /// tail.
    ///
    /// The tail matters most and is easy to miss: at the moment the caller's lift asks
    /// about a callee, that callee's tail may still be a bare expression — the `Return`
    /// wrapper is put on by the same scope pass, and whether that has run yet depends on
    /// which function it reached first. Reading only `Return` nodes therefore answers
    /// "no return sites" for the exact definition being asked about.
    fn return_sites(&self) -> Vec<Value> {
        let mut sites: Vec<Value> = Vec::new();
        self.code.walk(&mut |v| {
            if let Value::Return(inner) = v {
                sites.push((**inner).clone());
            }
        });
        // The body is a `Block`, or an `Insert` whose last element is one: the scope pass
        // hoists a join's declaration out in front of the body it binds (loft#1872's
        // `___ret_join`).  Read only as a `Block`, such a body had no tail at all, and the
        // proofs that read these sites answered "not proven" for a body ending in a local.
        let body = match &self.code {
            Value::Insert(ops) => ops.last().unwrap_or(&self.code),
            other => other,
        };
        // A `Loop` tail is no value (`(R-TailSelf)`'s frame loop): the function's values are
        // the `return`s inside it, collected above.
        if let Value::Block(bl) = body
            && let Some(tail) = bl.operators.last()
            && !matches!(tail.unspan(), Value::Return(_) | Value::Loop(_))
        {
            sites.push(tail.clone());
        }
        sites
    }

    /// The fn-ref PARAMETER slots this body's return sites call THROUGH, when every site
    /// is either already proven fresh or exactly such a call — loft#1176.
    ///
    /// [`Self::monomorph_return_is_fresh`] answers `false` for a tail like `f(x)` because
    /// the ownership of what comes back is the callee's fact and `f` is a runtime value.
    /// That fact is not unreachable, only unreachable FROM HERE: at the call site the
    /// caller named the closure it passed, so it can resolve the target and ask the same
    /// body-shaped question of it. This reports which argument positions have to be
    /// resolved for that to be possible.
    ///
    /// `None` — nothing to resolve, because a site is neither fresh nor readable. The
    /// slot must be an ARGUMENT: a call through a fn-ref LOCAL is a different question,
    /// answerable inside this body rather than at the call site, and returning its slot
    /// index would make the caller read its own unrelated argument at that position.
    ///
    /// Pair it with [`Self::has_fnref_return_site`], which asks only whether the answer
    /// DEPENDS on a caller's closure. The two are different questions and a caller that
    /// reads `None` as "no closure involved" gets the unsound half: a body with one
    /// readable fn-ref site and one site this cannot read also answers `None`.
    #[must_use]
    pub fn monomorph_fnref_return_slots(&self, null_ref: u32) -> Option<Vec<u16>> {
        let vars = &self.variables;
        let buf = self.value_return_buffer_var();
        let sites = self.return_sites();
        if sites.is_empty() {
            return None;
        }
        let mut slots: Vec<u16> = Vec::new();
        for site in &sites {
            if Self::site_is_fresh(site.unspan(), vars, buf, null_ref, u32::MAX) {
                continue;
            }
            if !Self::fnref_param_site(site, vars, &mut slots) {
                return None;
            }
        }
        if slots.is_empty() { None } else { Some(slots) }
    }

    /// Is `site` a call through a fn-ref PARAMETER, or a branch whose every arm ends in one?  Their
    /// slots go into `slots`.
    fn fnref_param_site(
        site: &Value,
        vars: &crate::variables::Function,
        slots: &mut Vec<u16>,
    ) -> bool {
        match site.unspan() {
            Value::CallRef(v_nr, _) => {
                slots.push(*v_nr);
                vars.is_argument(*v_nr) && matches!(vars.tp(*v_nr).base(), Type::Function(..))
            }
            Value::If(_, t, f) => {
                Self::fnref_param_site(t, vars, slots) && Self::fnref_param_site(f, vars, slots)
            }
            Value::Block(bl) => {
                bl.operators.len() == 1 && Self::fnref_param_site(&bl.operators[0], vars, slots)
            }
            _ => false,
        }
    }

    /// The definitions every return site DELEGATES to, when each site is a direct call —
    /// loft#1273.
    ///
    /// [`Self::monomorph_return_is_fresh`] answers `false` for a tail like `a + b`, whose
    /// lowering is `Call(n_OpAdd, …)`: the ownership of what comes back is the CALLEE's
    /// fact, and this body cannot read another definition. It is not unreachable, only
    /// unreachable from here — `Data` has every definition, so the caller's lift can ask the
    /// same body-shaped question of each target. This reports which ones to ask.
    ///
    /// The fn-ref twin above resolves through the CALLER's closure because the target is a
    /// runtime value; here the target is written in the IR, so no argument has to be
    /// resolved and only the callee's own body is consulted.
    ///
    /// `None` where a site is neither already fresh nor exactly such a call, which keeps the
    /// under-approximation composing the way [`Self::site_is_fresh`]'s own arms do: one
    /// unreadable site refuses the whole body, costing the leak that was already there
    /// rather than licensing a free this cannot justify.
    ///
    /// It reports the TARGETS only. Whether each delivers something the caller may adopt is
    /// the caller's question, because answering it needs `returns_borrowed_view` on the
    /// target — a body that hands back its own argument must NOT be lifted, or the free
    /// releases the caller's record while the variable holding it is still live.
    #[must_use]
    pub fn monomorph_direct_call_return_targets(&self, null_ref: u32) -> Option<Vec<u32>> {
        let vars = &self.variables;
        let buf = self.value_return_buffer_var();
        let sites = self.return_sites();
        if sites.is_empty() {
            return None;
        }
        let mut targets: Vec<u32> = Vec::new();
        for site in &sites {
            if Self::site_is_fresh(site.unspan(), vars, buf, null_ref, u32::MAX) {
                continue;
            }
            match site.unspan() {
                Value::Call(d_nr, _) => targets.push(*d_nr),
                _ => return None,
            }
        }
        if targets.is_empty() {
            None
        } else {
            Some(targets)
        }
    }

    /// Does ANY return site hand back what a fn-ref PARAMETER answered — loft#1176?
    ///
    /// That makes the ownership of this body's result the CALLER's closure's fact, which
    /// no signature of this body can carry: `fn once(x: P, f: fn(P) -> P) -> P { f(x) }`
    /// hands back a fresh store, the caller's own argument, or a record the closure
    /// CAPTURED, and its declared `-> P` says the same thing in all three cases.
    ///
    /// So this is the question that must be asked BEFORE the ordinary deps proxy, not
    /// after: `returns_borrowed_view` reads this body's empty return dep as "owned" and
    /// licenses a lift that then frees the capture — measured, on both backends, with the
    /// captured record answering another value on the next read and garbage after the
    /// scope ends. Where this answers `true`, [`Self::monomorph_fnref_return_slots`] plus
    /// the caller's `fnref_target` is the only thing that can settle it.
    #[must_use]
    pub fn has_fnref_return_site(&self) -> bool {
        let vars = &self.variables;
        self.return_sites()
            .iter()
            .any(|site| Self::fnref_param_site(site, vars, &mut Vec::new()))
    }

    #[must_use]
    pub fn monomorph_return_is_fresh(&self, null_ref: u32, self_nr: u32) -> bool {
        self.return_sites_are_fresh(null_ref, self_nr, self.value_return_buffer_var())
    }

    /// [`Self::monomorph_return_is_fresh`] for this function reached THROUGH A FUNCTION VALUE
    /// (`@FR-O-Opaque`): the call through the value allocates the return buffer it hands the
    /// target, so a body answering that buffer (`-> P["__retbuf"]`, a capture copied into
    /// it) answers a store the call owns.  The promoted-buffer reading that refuses it — the
    /// caller copies out of its OWN buffer — is a direct call's; a call through a value has
    /// no buffer of the caller's to copy out of.
    #[must_use]
    pub fn value_call_return_is_fresh(&self, null_ref: u32, self_nr: u32) -> bool {
        let buf = self.value_return_buffer_var().or_else(|| {
            let a = self.hidden_return_buffer_attr()?;
            let v = self.variables.var(self.attributes[a].var_name());
            (v != u16::MAX && self.returned.depend() == [u16::try_from(a).ok()?]).then_some(v)
        });
        self.return_sites_are_fresh(null_ref, self_nr, buf)
    }

    fn return_sites_are_fresh(&self, null_ref: u32, self_nr: u32, buf: Option<u16>) -> bool {
        if self.returned_ref {
            return false;
        }
        let vars = &self.variables;
        let mut seen_return = false;
        let mut all_fresh = true;
        let sites = self.return_sites();
        for inner in &sites {
            seen_return = true;
            let inner = inner.unspan();
            // A bare `Var` is the shape both the owned and the borrowed monomorph end
            // with after the scope pass, and it is the one the answer turns on.
            if !Self::site_is_fresh(inner, vars, buf, null_ref, self_nr) {
                all_fresh = false;
            }
        }
        // `LOFT_TRACE_RETFRESH` — the verdict per callee, because a wrong one is
        // invisible from either side: a `false` costs a leak the caller never sees, and
        // the shape that produced it is the callee's tail, which the caller does not
        // print. The tail comes along, since "no return sites" and "a tail this cannot
        // read" are different answers with the same verdict.
        let verdict = seen_return && all_fresh;
        if std::env::var_os("LOFT_TRACE_RETFRESH").is_some() {
            let tail = match &self.code {
                Value::Block(bl) => format!("tail={:?}", bl.operators.last()),
                other => format!("{other:?}"),
            };
            eprintln!(
                "[retfresh] {} sites={} fresh={all_fresh} -> {verdict}  {}",
                self.name(),
                sites.len(),
                tail.chars().take(200).collect::<String>()
            );
        }
        verdict
    }

    /// Is this a LOFT-DEFINED function — one written in loft, with a body the
    /// compiler lowered itself?  That is a global (`n_<name>`) or a method /
    /// generic monomorph (`t_<len><Type>_<name>`) that carries loft IR; a native
    /// stub (`#rust` body, a shared-library symbol, an `Op*` lowering helper)
    /// has no `code` and answers `false`.
    ///
    /// **Ask this before reading any of the carried return-ownership facts**
    /// ([`Self::return_adopts_fresh_store`], [`Self::returns_borrowed_view`]):
    /// only a loft-defined callee takes a caller-allocated buffer, so only for
    /// one of those does the adopt-vs-copy question mean anything.
    ///
    /// It lives here because it is the GATE on those facts and had drifted apart
    /// from them.  `scopes.rs` accepted `n_` and `t_` alike — and on that basis
    /// stripped the binding's deps, which is what makes the scope-exit
    /// `OpFreeRef` fire — while the two interpreter sites that decide whether to
    /// deep-COPY accepted only `n_`.  So a `t_` METHOD returning through the
    /// caller's `__ref_N` buffer was adopted (aliasing the buffer) and then
    /// freed as if it were owned: the buffer's store went back to the pool while
    /// the caller still named it, and the next iteration handed that slot to
    /// someone else.  Two owners, one record — a wrong value where the recycled
    /// slot merely overlapped, a SIGSEGV where a record header did (loft#810).
    /// Cluster A collapsed the ANSWERS into one fact each; this collapses the
    /// question that reaches them.
    #[must_use]
    pub fn is_loft_defined(&self) -> bool {
        self.loft_named() && self.code != Value::Null
    }

    /// Is this named as a loft function is — `n_`, `t_`, an instance or a free overload —
    /// whether or not its body has been read?
    #[must_use]
    pub fn loft_named(&self) -> bool {
        self.name.starts_with("n_")
            || self.name.starts_with("t_")
            || self.is_instance()
            || self.is_free_overload()
    }

    /// Is this a FREE member of an overload set — keyed `f_<LEN><τ₁#τ₂…>_<name>` (`Disp-Key`,
    /// @PLN162)?  A free function in every respect but its key.
    #[must_use]
    pub fn is_free_overload(&self) -> bool {
        Data::split_key(&self.name).is_some_and(|k| k.kind == KeyKind::FreeOverload)
    }

    /// Is this a METHOD — keyed `t_<LEN><receiver>_<name>` (`D-Key`)?  Asked of the key's shape:
    /// a declared method, never an instance (those are `i_`).
    #[must_use]
    pub fn is_method(&self) -> bool {
        Data::split_key(&self.name).is_some_and(|k| k.kind == KeyKind::Method)
    }

    /// Is this an INSTANCE of a generic — keyed `i_<LEN><types>_<template>` (`D-Key`)?  Asked
    /// of the key's shape, not of its prefix: the runtime's own `i_parse_*` helpers share the
    /// letter and are no instance.
    #[must_use]
    pub fn is_instance(&self) -> bool {
        Data::split_key(&self.name).is_some_and(|k| k.kind == KeyKind::Instance)
    }

    /// Cluster-A.3 (OWNERSHIP_MODEL row 102) — THE adopt-vs-copy answer for a
    /// heap binding from a struct/Reference-returning call: *may the caller
    /// ADOPT the callee's returned store directly (no deep copy), or must it
    /// COPY into a fresh store the binding owns?*
    ///
    /// ADOPT (returns `true`) iff the return is a genuinely FRESH store the
    /// callee minted with no tie to any passed buffer:
    /// - an **empty** return dep (`fn mk() -> Box { Box { … } }`), or
    /// - the **`["??"]` one-buffer marker** (`Deps::pointer_marker()`, a single
    ///   `u16::MAX`): an NRVO'd by-value return whose hidden `__ref`/`__vdb`
    ///   buffer the caller already frees, so adopting it is safe.
    ///
    /// COPY (returns `false`) iff the return dep names a REAL attribute index —
    /// whether a VISIBLE parameter (`fn idb(b) -> Box { b }`, dep `["b"]` — the
    /// return aliases the arg) OR a HIDDEN `ref_return`-promoted work-ref attr
    /// (`fn render(p) -> Canvas { cv = …; cv }`, dep `["cv"]` — the return IS
    /// the caller-passed `__ref_N` buffer, which the caller REUSES across loop
    /// iterations; adopting it without a copy aliases every iteration onto the
    /// recycled buffer).
    ///
    /// This is a STRICTLY BROADER copy condition than
    /// [`Self::returns_borrowed_view`]: that method answers the *source-free-bit*
    /// question (does the return borrow a VISIBLE param?) and treats both hidden
    /// cases (`["??"]` and `["cv"]`) alike as "not a borrow".  The adopt-vs-copy
    /// decision must split them — `["??"]` adopts, `["cv"]` copies — so it reads
    /// THIS predicate, not `returns_borrowed_view`.
    ///
    /// # Do not "unify" the two hidden spellings — it has been tried and measured
    ///
    /// The hidden-attr dep (`["cv"]`) and the `["??"]` marker look like one fact
    /// written two ways: `RetPromotion::Rename` (`parser/control.rs`) takes the
    /// `__retbuf` attribute, renames it to the author's local, and pushes that
    /// attr index as the return dep — so `{ r = Rec { … }; r }` reports `["r"]`
    /// where `{ Rec { … } }` reports `[]`, differing only in whether the result
    /// was named.  Accepting a lone hidden-attr dep here is a two-line change
    /// that removes a real copy from every function written in the
    /// build-into-a-local style — including the stdlib's `file()`, and therefore
    /// every `exists()` call.
    ///
    /// It is still wrong.  Adopting is safe for a FLAT call, but not when the
    /// adopted store becomes another function's return buffer: in
    /// `render(p) -> Canvas { cv = alloc_canvas(…); cv }` the inner adoption
    /// makes `cv` the outer buffer, which is the caller's recycled `__ref_N`, and
    /// successive loop iterations then read each other's values.
    /// `loft-suite/attic/scripts/143-plan51-cluster3-mixed-lit-call.loft` fails on iteration
    /// 2 with a stale element.  @PLN130 has the measurement (probes 21/22 cover
    /// only flat, single-level calls — which is why they said it was safe).
    #[must_use]
    pub fn return_adopts_fresh_store(&self) -> bool {
        if self.returned_ref {
            return false;
        }
        let deps = self.returned().depend();
        // Empty → owned/fresh → adopt.
        if deps.is_empty() {
            return true;
        }
        // The `["??"]` one-buffer marker (a lone `u16::MAX`, the
        // `Deps::pointer_marker()` shape) is an NRVO'd hidden-buffer return the
        // caller already frees — adopt.  Any OTHER non-empty dep names a real
        // attr (visible param OR hidden work-ref) the return is tied to — copy.
        deps.len() == 1 && deps[0] == u16::MAX
    }

    /// Interpreter operator code.
    #[must_use]
    pub fn op_code(&self) -> u16 {
        self.op_code
    }

    /// Index into the database's known-types schema.
    #[must_use]
    pub fn known_type(&self) -> u16 {
        self.known_type
    }

    /// The per-function variable table.
    #[must_use]
    pub fn variables(&self) -> &Function {
        &self.variables
    }

    /// The kind of definition (function / struct field / enum value / …).
    /// Returned by value (cheap — a unit-variant enum): a store read decodes an
    /// integer discriminant into a fresh `DefType`, never a borrow.
    #[must_use]
    pub fn def_type(&self) -> DefType {
        self.def_type.clone()
    }

    /// Inline Rust body (`#rust "…"`), or empty for a non-native definition.
    #[must_use]
    pub fn rust(&self) -> &str {
        &self.rust
    }

    /// Parent definition (`EnumValue` / `StructPart`), or `u32::MAX` if none.
    #[must_use]
    pub fn parent(&self) -> u32 {
        self.parent
    }

    /// Closure-record def_nr for a capturing lambda, or `u32::MAX`.
    #[must_use]
    pub fn closure_record(&self) -> u32 {
        self.closure_record
    }

    /// The names of captured bindings mutated inside this lambda body.
    #[must_use]
    pub fn mutated_captures(&self) -> &[String] {
        &self.mutated_captures
    }

    /// The local scalar bindings captured-and-mutated by an inner lambda.
    #[must_use]
    pub fn scalars_to_box(&self) -> &[String] {
        &self.scalars_to_box
    }

    /// Synthesis origin tag for compiler-generated defs; `None` for user code.
    #[must_use]
    pub fn synthetic(&self) -> Option<&'static str> {
        self.synthetic
    }

    /// Is this a session's synthetic EVAL function — a REPL line (`replmain_<n>`) or a
    /// debugger evaluation (`__eval_<n>`, `__evalinfer_<n>`)?  Such a function is called
    /// through the frame-reenter path, which reads an OWNED text result back and pushes no
    /// hidden buffer, so a text-return promotion that grows its signature leaves the caller
    /// passing nothing and the callee reading an undefined slot.  Every promotion that
    /// grows a `&text` parameter asks this, and only this.
    #[must_use]
    pub fn is_reentered_eval(&self) -> bool {
        let n = self.original_name();
        n.starts_with("replmain_") || n.starts_with("__eval_") || n.starts_with("__evalinfer_")
    }

    #[must_use]
    pub fn is_operator(&self) -> bool {
        matches!(self.def_type, DefType::Function)
            && self.name.len() > 2
            && self.name.starts_with("Op")
            && self.name[2..3]
                .chars()
                .next()
                .unwrap_or_default()
                .is_uppercase()
    }

    /// Tuple-element field group on this synthetic `__tuple<…>` struct,
    /// or `None` for non-tuple defs.  Reuses the `LinkedFieldGroup`
    /// infrastructure rather than parsing the `__tuple<` name prefix
    /// or scanning attributes named `_0`, `_1`, ….
    #[must_use]
    pub fn tuple_group(&self) -> Option<&LinkedFieldGroup> {
        self.field_groups
            .iter()
            .find(|g| matches!(g.kind, LinkedFieldKind::Tuple))
    }

    /// The name a reader knows definition key `key` by, as a trace, a frame and a symbol
    /// listing show it: a method's `Type.name` — an operator by its form (`@FR-Op-Name`), a
    /// receiver by the type it names, without the marks a key adds to tell two types apart
    /// (`T#7#g2` is `T`) — and any other key as [`Self::source_name_of_key`] decodes it.
    #[must_use]
    pub fn reader_name_of_key(key: &str) -> String {
        let Some(k) = Data::split_key(key).filter(|k| k.kind == KeyKind::Method) else {
            return Self::source_name_of_key(key).to_string();
        };
        let mut ty = String::with_capacity(k.spelling.len());
        let mut marks = false;
        for c in k.spelling.chars() {
            if c == '#' {
                marks = true;
            } else if !(marks && c.is_ascii_alphanumeric()) {
                marks = false;
                ty.push(c);
            }
        }
        let rest = k.rest.split('@').next().unwrap_or(k.rest);
        format!("{ty}.{}", Data::form_of_key(rest))
    }

    /// The name the source wrote for the function keyed `key`: a method's or a free
    /// overload's `rest`, an instance's TEMPLATE's name, a plain `n_<name>`'s `<name>`.
    fn source_name_of_key(key: &str) -> &str {
        // A store instance (`n_grow@st1`, `t_4text_shout@st1`, @PLN167 C3) is the author's
        // function; `@` occurs in no non-instance method/free key (and after `rest` in an `i_` key).
        let key = key.split('@').next().unwrap_or(key);
        if let Some(rest) = key.strip_prefix("n_") {
            return rest;
        }
        match Data::split_key(key) {
            Some(parts) if parts.kind == KeyKind::Instance => Self::source_name_of_key(parts.rest),
            Some(parts) => parts.rest,
            None => key.get(2..).unwrap_or(key),
        }
    }

    /// `@PLN239` P4 S4 — the parameters this MOVED variant (`<key>@mv<mask>`) owns, as an
    /// attribute mask; 0 for every other definition.  Read off the name, which every image of
    /// the program carries, so a writer run over a decoded image decides as the cold run did.
    #[must_use]
    pub fn moved_params(&self) -> u64 {
        self.name
            .rsplit_once("@mv")
            .and_then(|(_, m)| m.parse::<u64>().ok())
            .unwrap_or(0)
    }

    /// Is this a STORE instance of a function (`<key>@st<mask>`, @PLN167 C3)?  Never a function
    /// value: it is reached only through the call or dispatch arm that names the function it
    /// copies, so a candidate walk over function values must pass it by.
    #[must_use]
    pub fn is_store_text_instance(&self) -> bool {
        self.name.starts_with("n_") && self.name.contains("@st")
    }

    /// Is this made for the calls that need it — a generic's instance, a lambda
    /// of one, or a store instance of a function?  No one file owns it: in a per-file build each unit that calls it holds
    /// its own copy (@PLN249 B10c).
    #[must_use]
    pub fn is_made_for_calls(&self) -> bool {
        self.is_instance()
            || self.is_store_text_instance()
            || self.synthetic == Some("lambda_instance")
    }

    /// The name a trace, a profile or a runtime report shows for this definition: a free
    /// function's key decoded (`n_grow` and its store instance `n_grow@st1` are both `grow`), a
    /// method's as `Type.name` ([`Self::reader_name_of_key`]: `t_5Money_#plus` is
    /// `Money.plus`), any other key as it is.
    #[must_use]
    pub fn trace_name(&self) -> String {
        if self.name.starts_with("n_") || self.name.starts_with("t_") {
            Self::reader_name_of_key(&self.name)
        } else {
            self.name.clone()
        }
    }

    #[must_use]
    pub fn original_name(&self) -> String {
        self.source_name().to_string()
    }

    /// [`Self::original_name`], read in place.
    #[must_use]
    pub fn source_name(&self) -> &str {
        // A GENERIC is keyed as a function is (`n_<name>`, `t_<LEN><type>_<name>`), and the
        // name its author wrote is decoded the same way.  Answered raw, `n_type_name` never
        // equalled `type_name`: a program's generic of a special form's name was not counted
        // as a declaration, so `type_name(c)` answered the special form's `Cat` in silence
        // where the program's `type_name<T: Named>` should have taken it.
        if matches!(self.def_type, DefType::Function | DefType::Generic) {
            Self::source_name_of_key(&self.name)
        } else {
            &self.name
        }
    }

    #[must_use]
    pub fn header(&self, data: &Data, d_nr: u32) -> String {
        let mut res = "fn ".to_string();
        res += &self.name;
        res += "(";
        for (a_nr, a) in self.attributes.iter().enumerate() {
            if a_nr > 0 {
                res += ", ";
            }
            res += &a.name;
            res += ":";
            res += &a.typedef.argument(data, d_nr);
        }
        res += ")";
        if self.returned != Type::Void {
            res += " -> ";
            res += &self.returned.argument(data, d_nr);
        }
        res
    }
}

#[derive(PartialEq, Debug)]
pub enum Context {
    Argument,
    Reference,
    Result,
    Constant,
    Variable,
}

pub use crate::c_libs::CLibrary;

/// The answer to [`Data::lazy_fetch_drivers`], kept beside the definition count
/// that produced it.
///
/// **Clones EMPTY, on purpose.** `Data` is `Clone` and the REPL clones it to take
/// a savepoint; the copy's definitions then diverge from the original's, so
/// carrying an answer across would key it to a program it was not computed from.
/// An empty cache costs one walk and cannot be wrong.
#[derive(Default)]
struct LazyDriverCache(
    #[allow(clippy::type_complexity)]
    std::sync::Mutex<Option<(usize, std::result::Result<Vec<(String, u32)>, String>)>>,
);

impl Clone for LazyDriverCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

/// The answer to [`Data::op_sets`], kept beside the definition count that produced it.
///
/// Keyed by COUNT rather than computed once, because the first question arrives while
/// the definition table is still growing: pinning the answer to that moment made every
/// later question a miss (measured: 7.5 M rebuilds over the script corpus).
/// The count settles before the analysis phase, so re-keying costs a handful of builds
/// and then hits for the rest of the run.
///
/// **Clones EMPTY, on purpose** — same reason as [`LazyDriverCache`]: a clone's
/// definitions diverge from the original's, and a count alone cannot tell two tables of
/// equal size apart.
#[derive(Default)]
struct OpSetCache(
    #[allow(clippy::type_complexity)]
    std::sync::Mutex<Option<(usize, std::sync::Arc<crate::op_sets::OpSets>)>>,
);

impl Clone for OpSetCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

/// The answer to [`Data::is_name_only`], kept beside the definition count that produced it —
/// the [`OpSetCache`] shape, for its reasons: the table is still growing when the first
/// question arrives, and a clone's definitions diverge, so a clone starts EMPTY.
#[derive(Default)]
struct NameOnlyCache(std::sync::Mutex<Option<(u32, std::sync::Arc<HashSet<u32>>)>>);

impl Clone for NameOnlyCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

/// `@PLN226` — a pass's memo or scratch about THIS program, kept with it rather than in a
/// thread-local: a thread-local outlived the program it was about, and the next program a
/// process compiled read its answers by the same definition numbers and addresses.  Behind a
/// lock, so the `Data` stays shareable with the threads that read it; each access is one short
/// closure, never held across a call that asks again.  A clone starts EMPTY, as [`OpSetCache`]
/// does: its definitions diverge from the original's.
#[derive(Default)]
pub struct PassCell<T: Default>(std::sync::Mutex<T>);

impl<T: Default> Clone for PassCell<T> {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl<T: Default> PassCell<T> {
    /// Run `f` on the cell's value.
    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        f(&mut self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner))
    }
}

/// `@PLN226` — a pass's memo that holds only inside a SPAN: [`Self::open`] sets it and answers a
/// guard that puts the previous value back when dropped, so a nested span leaves the outer one
/// intact.  The guard keeps a handle, not the `Data`, so the code inside the span may still
/// borrow the `Data` mutably; each span's own doc says why no body it reads changes inside it.
/// Held without naming the pass's type, as [`PassAny`] is: the core layer names no higher one
/// (`tests/extraction_hygiene.rs`).  A clone of the `Data` starts it empty, as [`PassCell`] does.
#[derive(Default)]
pub struct ScopedCell(std::sync::Arc<std::sync::Mutex<ScopedSlot>>);

/// A [`ScopedCell`]'s value and the boxes of spans that ended: a span that opens again takes a
/// spare of its type and writes its value into it, so a pass that opens one span per function
/// allocates its box once, not once per function.
#[derive(Default)]
pub struct ScopedSlot {
    open: Option<Box<dyn std::any::Any + Send>>,
    spare: Vec<Box<dyn std::any::Any + Send>>,
}

impl Clone for ScopedCell {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl ScopedCell {
    /// Run `f` on the open span's value, `None` outside any span.
    ///
    /// # Panics
    /// When one memo is read as two types: each field has one pass, which names one type.
    pub fn with<T: 'static, R>(&self, f: impl FnOnce(Option<&mut T>) -> R) -> R {
        let mut slot = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(slot.open.as_mut().map(|v| {
            v.downcast_mut::<T>()
                .expect("a span memo is read as the one type its pass names")
        }))
    }

    /// Run `f` on a [`Lazy`] span's value, computing it with `make` on the span's first read.
    /// Outside any span, and while `make` runs (a read it makes itself), `f` sees `None`: the
    /// caller answers as it does with no span open.  Only a span whose code holds the `Data`
    /// shared may be lazy — its bodies are the same at its first read as at its opening.
    ///
    /// # Panics
    /// When one memo is read as two types, as [`Self::with`].
    pub fn with_lazy<T: Send + 'static, R>(
        &self,
        make: impl FnOnce() -> T,
        f: impl FnOnce(Option<&mut T>) -> R,
    ) -> R {
        let pending = self.with(|m: Option<&mut Lazy<T>>| match m {
            Some(l @ Lazy::Pending) => {
                *l = Lazy::Computing;
                true
            }
            _ => false,
        });
        if pending {
            let value = make();
            self.with(|m: Option<&mut Lazy<T>>| {
                if let Some(l) = m {
                    *l = Lazy::Ready(value);
                }
            });
        }
        self.with(|m: Option<&mut Lazy<T>>| match m {
            Some(Lazy::Ready(v)) => f(Some(v)),
            _ => f(None),
        })
    }

    /// Open a span holding `value` until the answered guard drops.
    pub fn open<T: Send + 'static>(&self, value: T) -> ScopedSpan {
        let mut slot = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let boxed: Box<dyn std::any::Any + Send> =
            match slot.spare.iter().rposition(|b| b.is::<T>()) {
                Some(at) => {
                    let mut b = slot.spare.swap_remove(at);
                    if let Some(v) = b.downcast_mut::<T>() {
                        *v = value;
                    }
                    b
                }
                None => Box::new(value),
            };
        let prev = slot.open.replace(boxed);
        drop(slot);
        ScopedSpan {
            cell: self.0.clone(),
            prev,
        }
    }
}

/// A span value computed on its first read ([`ScopedCell::with_lazy`]): a phase that never
/// asks pays nothing for it.
pub enum Lazy<T> {
    /// Opened, not yet read.
    Pending,
    /// Being computed; a read from inside the computation answers as no span would.
    Computing,
    Ready(T),
}

/// The open span of a [`ScopedCell`]; dropping it restores the value the span replaced.
#[must_use]
pub struct ScopedSpan {
    cell: std::sync::Arc<std::sync::Mutex<ScopedSlot>>,
    prev: Option<Box<dyn std::any::Any + Send>>,
}

impl Drop for ScopedSpan {
    fn drop(&mut self) {
        let prev = self.prev.take();
        let mut slot = self
            .cell
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(ended) = std::mem::replace(&mut slot.open, prev) {
            slot.spare.push(ended);
        }
    }
}

/// A per-program memo of a pass above the core layer, held by `Data` without naming the pass's
/// type: the core layer names no higher one (`tests/extraction_hygiene.rs`).  The pass names
/// its type at each use, and the first use makes it `T::default()`; a clone of the `Data`
/// starts it empty, as a [`PassCell`] does.
#[derive(Default)]
pub struct PassAny(std::sync::Mutex<Option<Box<dyn std::any::Any + Send>>>);

impl Clone for PassAny {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PassAny {
    /// Run `f` on the memo, made `T::default()` on first use.
    ///
    /// # Panics
    /// When one memo is read as two types: each field has one pass, which names one type.
    pub fn with<T: Default + Send + 'static, R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        let mut slot = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let memo = slot.get_or_insert_with(|| Box::new(T::default()));
        f(memo
            .downcast_mut::<T>()
            .expect("a pass memo is read as the one type its pass names"))
    }
}

/// The suffix [`Data::retire_def_name`] gives a definition taken out of the name index.  A
/// retired definition is still the one at its number: [`Data::def_identity`] reads the name it
/// was declared under.
pub const RETIRED: &str = "_retired";

/// C23-R7 — what a made definition's name index key ends in: a `#` no identifier a program
/// writes can hold, so a written name never reaches the compiler's definition.
pub const MADE_KEY: &str = "#made";

/// The name index key of a definition named `name`, made by the compiler when `made`.
#[must_use]
pub fn made_key(name: &str, made: bool) -> std::borrow::Cow<'_, str> {
    if made {
        std::borrow::Cow::Owned(format!("{name}{MADE_KEY}"))
    } else {
        std::borrow::Cow::Borrowed(name)
    }
}

/// [`Data::params_elsewhere`]'s kinds: the parameters a function reassigns whole.
pub const PARAMS_REASSIGNS: u8 = 0;
/// … rebinds to a store it owns.
pub const PARAMS_REBINDS_OWNED: u8 = 1;
/// … writes whole (a reassignment, or a record copied into a `&` place).
pub const PARAMS_WHOLE_WRITES: u8 = 2;

/// When and how a function's text answer got a buffer of its caller's after the second pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LateText {
    /// The round of `Parser::after_pass2`'s loop that gave it, from 1.
    pub round: u16,
    /// The buffer's place among the parameters.
    pub attr: u16,
    /// The parameters the answer borrowed before.
    pub borrows: Vec<u16>,
}

impl LateText {
    /// As a header's `@fact` holds it: `<round> <place> <borrowed parameter>…`.
    #[must_use]
    pub fn encode(&self) -> String {
        let mut out = format!("{} {}", self.round, self.attr);
        for b in &self.borrows {
            out.push(' ');
            out.push_str(&b.to_string());
        }
        out
    }

    /// [`Self::encode`] read back; `None` for a text that is not one.
    #[must_use]
    pub fn decode(text: &str) -> Option<Self> {
        let mut parts = text.split(' ').map(|n| n.parse::<u16>().ok());
        let round = parts.next()??;
        let attr = parts.next()??;
        let borrows = parts.collect::<Option<Vec<u16>>>()?;
        Some(Self {
            round,
            attr,
            borrows,
        })
    }
}

#[allow(dead_code)]
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone)]
/// The immutable data of a parsed loft program
pub struct Data {
    pub definitions: Vec<Definition>,
    /// @PLN244 — the coding standard's census sites the parser found (`crate::cs_census`);
    /// empty unless `LOFT_CS_CENSUS` is set.
    pub cs_sites: Vec<crate::cs_census::Site>,
    /// `@FR-D-Function` — the functions a text, a `JsonValue` or a store file can name, each
    /// under its type ([`Self::function_slot_name`]).
    pub functions_by_type: Vec<(String, u32)>,
    /// The structural limits this program is compiled under (`crate::limits::Limits`): the
    /// defaults, or lowered by a test.
    pub limits: crate::limits::Limits,
    /// Parsing continues against this `Data` after it is compiled — the REPL, the debugger,
    /// live reload, a host calling functions by name.  A whole-program rewrite that changes
    /// a SIGNATURE (`value_record::rewrite_program`, `@FR-R-ValueRecord`) runs only on a
    /// closed program: a later parse would type a call by the rewritten signature, and a
    /// caller outside loft would read a record the function no longer returns.
    pub open_world: bool,
    /// `@FR-R-InlineLeaf`, the lambda clause: an open program built for the native live tier
    /// still inlines its LAMBDA LITERALS.  A lambda is written inside the function that calls
    /// it, so an edit replaces both and an inlined copy is never stale; a debugger session,
    /// which wants the lambda's own lines, never sets this.  Set by the native build path
    /// alone.
    pub inline_open_lambdas: bool,
    /// A per-file build (`@PLN249`): each used file is compiled against its header, so a
    /// fact a file's header carries — a function's signature, its hidden parameters — is
    /// decided from that file alone, never from the files that use it.
    pub per_file: bool,
    /// @PLN249 B5 — the functions placed from a header (`headers::place`) that have a loft
    /// body in their own file: a declaration carries no code, so [`Data::has_loft_body`]
    /// reads this for them.
    pub bodied_elsewhere: crate::fxhash::FxHashSet<u32>,
    /// @PLN249 — the keyed collection types the placed files' functions hold
    /// (`headers::Header::keyed`): no placed body is parsed here to register them, so the
    /// layout registers these (`typedef::fill_all`).
    pub placed_keyed: Vec<Type>,
    /// @PLN250 — the functions the header sweep read with a loft body.  On the body sweep a
    /// caller can reach one before its body is read, and asks it as a parsed one
    /// ([`Data::loft_defined`], [`Data::is_native_callee`]): a body read later in the same
    /// walk is a body all the same (`@FR-F-Order`).
    pub bodied_ahead: crate::fxhash::FxHashSet<u32>,
    /// @PLN251 — the walks that have ended, for [`Data::row`] (`crate::rows`).
    pub(crate) rows: crate::rows::Rows,
    /// @PLN249 B10d — the files this program placed from their headers: their header is the
    /// one it read, never one it writes, as the facts of their bodies are not here.
    pub placed_sources: HashSet<u16>,
    /// @PLN249 — the parameters each of [`Self::bodied_elsewhere`]'s functions writes through,
    /// from its header (`headers::Header::writes`); absent is none.
    pub written_elsewhere: HashMap<u32, HashSet<u16>>,
    /// @PLN249 B18 — the functions each of [`Self::bodied_elsewhere`]'s functions calls, by
    /// key, from its header (`headers::Header::calls`; resolved by `headers::placed_calls`).
    pub calls_elsewhere: HashMap<u32, Vec<String>>,
    /// @PLN249 B18 — the sources of the files a job builds as one member of a `use` cycle by
    /// itself (`per_file::lone_member`): a partner placed before such a file declared its
    /// functions names them by a late mark (`headers::bind_late`).
    pub lone_sources: Vec<u16>,
    /// @PLN249 B18 — each function the body sweep walks in mention order: where its item
    /// starts (line, column) and the names its body mentions (`walk_order::walk_rank`).  A
    /// header carries them (`Header::mentions`), so a job that places a file its member reaches
    /// back from walks the groups the whole program walks.
    pub walk_marks: HashMap<u32, (u32, u32, Vec<String>)>,
    /// @PLN249 B10 — what each of [`Self::bodied_elsewhere`]'s functions answers, as its body's
    /// return class (`use_analysis::return_ownership`) and how it delivers a heap answer
    /// (`use_analysis::heap_return_delivery`), from its header (`headers::Header::returns`,
    /// encoded by `use_analysis::own_code` and `use_analysis::delivery_code`).
    pub returns_elsewhere: HashMap<u32, (u8, u16, u8)>,
    /// @PLN249 B18 — how many parameters each function has before its body is read: the
    /// header sweep's signature, `__retbuf` and `#break` flags included, without the buffers
    /// a body adds (`text_return`, `ref_return`).  A call read before the body hands that many;
    /// a function placed from its header has them all, and a lone job's walk shows a caller
    /// only these while the whole program's walk would not have read the callee yet
    /// (`headers::Header::declared`, `Parser::walks_later`).
    pub declared_attrs: HashMap<u32, u16>,
    /// @PLN253 — the borrows of each function's return as the body sweep left them
    /// ([`Self::note_swept_borrows`]); for a function placed from its header, only where its
    /// final return has others (`headers::Header::swept`).
    pub swept_borrows: HashMap<u32, Vec<u16>>,
    /// The functions whose text answer got its hidden buffer after the second pass
    /// (`Parser::targeted_tret_promotion`): a header names them (`scopes::FACT_LATE_TEXT`).
    pub late_text: HashMap<u32, LateText>,
    /// For each of [`Self::late_text`] placed from its header and not yet given its buffer:
    /// the buffer's parameter and the return type that borrows it ([`Self::withhold_late_text`]).
    pub withheld_text: HashMap<u32, (Attribute, Type)>,
    /// The body and variables of each template before a call in it took a late text buffer
    /// ([`Self::late_text`]).  Its instances were made from that body, so its header holds it.
    pub templates_before_late_text: HashMap<u32, (Value, crate::variables::Function)>,
    /// @PLN249 B10 — per function of [`Self::bodied_elsewhere`], the parameters its body
    /// reassigns whole (`parser::callee_param_reassigns`), rebinds to a store it owns
    /// (`parser::callee_param_rebinds_owned`) and writes whole (`callee_param_whole_writes`),
    /// from its header (`headers::Header::params`); absent is none.
    pub params_elsewhere: HashMap<(u32, u8), HashSet<u16>>,
    /// @PLN249 B10 — the functions of [`Self::bodied_elsewhere`] that never mint the store
    /// they answer (`use_analysis::never_mints`), from their header.
    pub never_mints_elsewhere: HashSet<u32>,
    /// @PLN249 B10 — every other body fact of [`Self::bodied_elsewhere`]'s functions, by name
    /// (`scopes::placed_facts`), from their headers: `scopes::placed_fact` reads it.
    pub facts_elsewhere: HashMap<(u32, &'static str), String>,
    /// @PLN249 B10 — the facts of a function placed from its header whose body as parsed
    /// answered otherwise than its final body (`None`: absent), read before the scope pass.
    pub parsed_facts_elsewhere: HashMap<(u32, &'static str), Option<String>>,
    /// The scope pass has started: a carried fact is read as the final body answers it.
    pub scoped: bool,
    /// `@FR-Op-Compound` (VP-Q1, ruling QR): the parameters a body writes with `⊕=`, keyed
    /// (function, attribute index) to the operator spelled, marked on the first pass so a call
    /// met before its callee's body still knows them.  A variant-typed place handed to such a
    /// struct-enum parameter is refused at the call (`refuse_variant_for_compound_param`).  In
    /// `Data` because a header carries it (@PLN249 B10).
    pub compound_place_params: HashMap<(u32, usize), String>,
    /// @PLN249 B6 — the generic templates placed from a header with their body: final from
    /// the start, so an instance made from one is never rebuilt from a later pass's body.
    pub final_templates: HashSet<u32>,
    /// `@FR-R-TailSelf` — the functions (and generic instances) whose source shape the parser
    /// found calling itself in tail position and admitted as a jump, so it warned nothing.
    /// The pass asserts it finds a tail call in each of their lowered bodies: one it cannot
    /// find would stay a call that nothing warned about (`opt::tail_self::rewrite_program`).
    pub tail_self_admitted: HashSet<u32>,
    /// @PLN249 B10 — the `Parse` facts (`scopes::placed_facts::Phase`) of this program's own
    /// functions, taken before the scope pass, and whether they were.
    pub parse_facts: HashMap<(u32, &'static str), String>,
    /// @PLN253 B12 — under `LOFT_PIN_RETURN_CLASS`: each function's return class off its body
    /// as parsed, taken when the scope pass starts, and whether the pass is still answering
    /// every ask about a function from it (`use_analysis::pin_return_classes`).
    pub pinned_classes: HashMap<u32, (u8, u16)>,
    pub class_pinned: bool,
    /// Each function's return class as the scope pass left its body, encoded alike: what every
    /// ask after the pass answers (`use_analysis::unpin_return_classes`).
    pub settled_classes: HashMap<u32, (u8, u16)>,
    pub parse_facts_taken: bool,
    /// @PLN249 B10 — what each function reorders, moves and grows through its parameters,
    /// for a header (`parser::walk_position`, `scopes::placed_facts::FACT_WALK_EFFECTS`):
    /// taken by the walk pass when a header is written.
    pub walk_effects: HashMap<u32, String>,
    /// @PLN249 B6 — the bodies that travel ([`Self::body_travels`]) as the parse left them,
    /// with their variable tables: what a header carries for them.
    pub parse_bodies: HashMap<u32, (Value, crate::variables::Function)>,
    /// @PLN249 B6 — the travelling bodies of functions placed from a header that are compiled
    /// in their own unit (not a generic template, whose body is its `code`): a caller copies
    /// one from here.
    pub bodies_elsewhere: HashMap<u32, (Value, crate::variables::Function)>,
    /// The functions a body that travels names ([`Data::body_travels`], [`Data::note_copied_callees`]):
    /// another file's unit holds a copy of that body, so it calls them, private or not.
    pub copied_callees: HashSet<u32>,
    /// @PLN249 — a file placed from a header calls a store loader in one of its bodies
    /// (`headers::Header::loads`): the program makes the upgrade drain and its fill functions,
    /// which that file's own build calls, as it would for a caller parsed here.
    pub loads_elsewhere: bool,
    /// @PLN249 — of the functions placed from a header, what each answers through its hidden
    /// return buffer (`headers::Header::buffers`, the `headers::BUFFER_*` bits); absent is
    /// nothing.
    pub buffers_elsewhere: HashMap<u32, u8>,
    /// @PLN249 — of the functions placed from a header, what each fn-carrying parameter's body
    /// does with it, by `(function, parameter)` (`headers::Header::closure_params`): bit 1 the
    /// body only calls it, bit 2 it hands it back or only calls it (`scopes::closure_keep`).
    /// A placed function's parameter missing here is read as escaping.
    pub closure_params_elsewhere: HashMap<(u32, u16), u8>,
    /// The closure-record attributes that SHARE a captured vector, by `(record, attribute)`,
    /// with the vector's type.  `closure_attr_type` stores such a capture as a 12-byte `DbRef`
    /// spelled `Reference(element)` — the spelling a shared RECORD capture has too — so the
    /// drop cascade reads this to walk the vector rather than release one element-typed
    /// record at the vector's slot (loft#1606).  A keyed collection is spelled the same way and is
    /// kept here too: its records' hooks are the author's to run (`@FR-H-Drop-Not`), so the cascade
    /// passes over it.  A placed file's come from its header
    /// (`headers::Header::shared`): a closure record is a declaration, the fact is its body's.
    pub closure_shared_vectors: std::collections::HashMap<(u32, String), Type>,
    /// The whole-program rewrites (`compile::close_program`) have run on this `Data`.  They
    /// read facts the scope pass leaves on each function that the program cache's image does
    /// not carry (scopes, loops, intervals), so a program is closed BEFORE its image is taken
    /// and a warm load marks the decoded `Data` closed rather than closing it a second time
    /// from a degraded table (loft#1858).
    pub program_closed: bool,
    /// The fault sites `LOFT_LEDGER` instrumented when the program was closed, indexed by
    /// the site number each instrumented call passes (`opt::ledger_sites`, @PLN201).  Empty
    /// in every other run.
    pub ledger_sites: Vec<crate::ledger::Site>,
    /// Definitions below this number have had their parse unit finished and their cascades
    /// synthesized, so what their fn FIELDS hold is known ([`Self::fn_field_record`]).  A
    /// field's closure record is learned while the parse meets the lambda written into it, so
    /// during that parse the answer grows; [`Self::owns_droppable`] steers parse-time
    /// lowerings that must answer alike in both passes, and asks it only for a settled host.
    pub fn_fields_settled: u32,
    /// The run this program is compiled for OBSERVES function entries — `loft test`'s
    /// coverage, which counts a function covered when a call enters it.  A rewrite that
    /// removes calls (`leaf_inline::rewrite_program`, `@FR-R-InlineLeaf`) leaves them alone
    /// here, as it does in an `open_world` program, so the report names what the tests call.
    pub observes_entries: bool,
    /// Per function, the positions of the `&` arguments it may replace while the caller walks
    /// them (`@FR-I-Replace`; `Parser::isolate_replaced_walk_sources`'s map, its fixpoint over
    /// calls included).  Read by the store checker (@PLN237 H4), which marks a caller's walk over
    /// such an argument as reading what replaced it.  Kept in memory only: no image carries it.
    pub walk_replaced: HashMap<u32, Vec<u16>>,
    /// @PLN133 S9 — the lazy drivers, answered once per definition set.
    ///
    /// [`Data::lazy_fetch_drivers`] walks every definition, and it is asked on
    /// the MISS path — the one place @PLN129 measures in queries per lookup, so
    /// a per-miss scan of the whole program is exactly the cost that feature
    /// exists not to pay.
    ///
    /// Keyed on the definition COUNT rather than answered once and for all: the
    /// REPL and the debugger parse fresh sources into a live `Data`, so a driver
    /// can appear after a lookup has already asked. Parsing only appends, so the
    /// count is a sufficient witness — and getting this wrong would cache
    /// "no driver" past the point where one exists.
    ///
    /// A `Mutex` rather than a `Cell` because a `par` worker taking its own
    /// fault reads the same `Data` through a shared pointer.
    lazy_drivers: LazyDriverCache,
    /// Index on definitions on name
    def_names: DefIndex,
    /// C23-R7 — the definitions [`Self::add_def`] makes now are the compiler's
    /// ([`Self::add_made`]).
    minting_made: bool,
    use_names: HashMap<String, u16>,
    /// loft#925 — libraries already parsed into this `Data` before the program
    /// parse begins, re-seeded into `use_names` by every [`reset`](Self::reset).
    ///
    /// A `use <lib>` loads the library's file only when `use_names` does not
    /// already name it, and `reset` runs at the start of each parse AND between
    /// the two passes — so ordinarily every pass re-parses every library from
    /// disk.  A caller that has already parsed a set of libraries records them
    /// here (see [`freeze_uses`](Self::freeze_uses)); their `use` then resolves
    /// to the definitions that are already present and no file is read.
    ///
    /// Empty for every ordinary parse, which is what keeps this inert: only a
    /// caller that deliberately seeded a base — `loft test`, sharing one library
    /// parse across the test files that `use` exactly it — ever fills it.
    preloaded_uses: HashMap<String, u16>,
    /// @PLN204 — the sources parsed under the 32-bit regime (`#width 32`, or `LOFT_WIDTH=32`
    /// for every source, the stdlib too): there a plain `integer` is an `i32`, a plain `float`
    /// a `single`, and arithmetic on 32-bit operands stays 32-bit ([`Self::width32`]).
    width32_sources: std::collections::BTreeSet<u16>,
    /// @PLN204 — the generic instances whose TEMPLATE is in a 64-bit source: registered under
    /// the caller's source, their body is the template's, computed in 64 bits
    /// ([`Self::body_width32`]).
    wide_instances: std::collections::BTreeSet<u32>,
    /// Every import that has been applied, so [`rebuild_indices`](Self::rebuild_indices)
    /// can replay it.
    ///
    /// An import is an ALIAS in `def_names` — `(name, importing_source) → def_nr` — and
    /// therefore NOT derivable from `definitions`, each of which knows only its own
    /// source.  A rebuild that reads `definitions` alone silently drops every one, and
    /// the REPL rebuilds on each `savepoint`/`rewind`, so a single rolled-back probe
    /// used to make every `use`d library name unresolvable for the rest of the session
    /// (moros H13's residual: a library call in `eval` answered "couldn't evaluate"
    /// while a same-file call worked).
    ///
    /// Deliberately NOT cleared by [`reset`](Self::reset): a REPL/debugger expression
    /// is parsed as a fresh source that re-declares no `use`, and inheriting the
    /// program's imports is exactly what lets it name the frame's own vocabulary.
    applied: Vec<AppliedImport>,
    /// Every bare `use lib;` as `(importing source, qualifier, the source it bound)`, noted
    /// where the `use` binds.  A bare `use` binds only the qualifier (@C98), so a name of the
    /// library written bare does not resolve; this is what lets that error name the library
    /// and the two cures.  The SOURCE is kept, not re-resolved from the qualifier later: two
    /// packages' modules can share a short name, and the name then answers for whichever
    /// bound it last — which blamed the wrong package for a name it never used.
    bare_uses: Vec<(u16, String, u16)>,
    /// @PLN249 — each qualifier a `use` with a spec or an alias binds, as `(importing source,
    /// qualifier, the source it bound)`: `use math::*;` in a package binds `math::` onto the
    /// module labelled `<pkg>::math`, and `use lib as m;` binds `m::`.  A placed file binds them
    /// again from its header (`headers::aliases_of`); a bare `use` is in `bare_uses`.
    spec_qualifiers: Vec<(u16, String, u16)>,
    /// `@FR-F-Reach` — each library a file reaches directly, as `(into_source, lib_source)`:
    /// every `use` it writes, in any spelling (bare, `as m`, `::(…)`, `::*`), and each library a
    /// file that writes no `use` had loaded for a qualifier it names (`Disp-Trigger`'s
    /// qualifier half).
    reach_edges: Vec<(u16, u16)>,
    /// `@FR-F-Surface` — `(name, source, def)`: an importer's type bound in a file that names it
    /// ([`Self::bind_importer_type`]).  Not an import — a private type is still the library's
    /// own to name — so a rebuild re-applies these beside the import log.
    importer_types: Vec<(String, u16, u32)>,
    /// Names a plain `use` bound in a source, as `source → key → (the def it bound, the
    /// library the import read it from)`: they
    /// serve that source only and are not passed on to whoever imports it; a `pub use`
    /// binding is absent here, so it is (@C98, the rustc rule).  Keyed by the def so a
    /// later local definition of the same name is never hidden.  Rebuilt by
    /// [`replay_imports`](Self::replay_imports) from the `public` flag of each import.
    private_imports: HashMap<u16, HashMap<String, (u32, u16)>>,
    /// The file each source was parsed from, as the parser met it.  A definition written
    /// in a source's own file is never a private import there — adoption can leave a
    /// declaration under the `source` of the file that first NAMED it (@C98).
    source_files: HashMap<u16, crate::lexer::FileName>,
    /// What the parse read of each file (`Lexer::read_files`), noted for the headers it writes.
    pub read_files: HashMap<String, (u64, u64)>,
    /// `@FR-F-Package` — the files whose directives include `#package`, by their canonical
    /// path.  Filled while each file is parsed; read by [`Data::shares_internals`].
    package_files: HashSet<String>,
    /// @PLN199 G0b-2 — the name each library source was loaded under (`use_add`): what a
    /// library artifact names that source's types and functions by ([`Data::source_label`]),
    /// because the source NUMBER depends on the order a program's `use`s load it in.
    source_labels: HashMap<u16, String>,
    /// loft#788 — bare names that MORE THAN ONE import binds, and to different
    /// definitions: `(name, importing_source) → the losing def_nrs`.
    ///
    /// The binding itself is unchanged (first import wins), because the answer
    /// to an ambiguity is not a different winner — it is a question. This
    /// records that there WAS a question, so the site that resolves the bare
    /// name can refuse instead of picking.
    ///
    /// Recorded at import and reported at USE, deliberately. A program where two
    /// packages both export `Chunk` and nobody writes it bare is well-defined
    /// and compiles today; refusing at the `use` line would break it for a
    /// collision it never has (COMPATIBILITY.md — no functioning program
    /// breaks). What is not well-defined is the bare name, and that is exactly
    /// where this is consulted.
    ambiguous: HashMap<(String, u16), Vec<u32>>,
    /// loft#874 — key fields named by a keyed collection that its ELEMENT type does
    /// not have: `(declaring def, attribute nr, element def, the name)`.
    ///
    /// Recorded during `fill_database`, which has no lexer, and reported by
    /// `fill_all`, which does — the same record-here / report-there split
    /// `defer_unknown` uses. Not derivable afterwards: `set_mutable` is the only
    /// place that asks the element for the name, and `Data::attr`'s answer for a
    /// name it cannot find is `usize::MAX` — a not-found sentinel, not an index
    /// into `attributes[…]`.
    unknown_key_fields: Vec<(u32, usize, u32, String)>,
    /// Forward-reference stubs a declaration has upgraded IN PLACE this pass (loft#944).
    ///
    /// Recorded rather than inferred: after the upgrade an adopted stub looks like any
    /// other real def, and a generic template's type VARIABLE also carries
    /// `Type::Unknown` — sweeping by shape rewrote `vector<T>` and broke the stdlib.
    /// Drained by [`Data::resolve_adopted_stubs`] at the end of pass 1.
    adopted_stubs: Vec<u32>,
    /// `@FR-Fact-Twin` — IR-materialised twins (`add_variant_fn`, `_tuple`, `_in`, `@st`) and
    /// their origin definitions.  A twin runs its origin's code, so parse-time designations
    /// (sandbox profiles, loft#2158) carry over through [`crate::twins::Twins::origin_of`].
    pub twins: crate::twins::Twins,
    /// `@PLN239` P4 S7 — the value bodies the parser named (`Parser::fn_value_def`): each a
    /// definition that, for now, calls its origin, paired with that origin.  Drained before
    /// the scope pass ([`crate::variants::fill_value_bodies`]), which gives each the origin's
    /// body with every exit answering in the return buffer.
    pub value_bodies: Vec<(u32, u32)>,
    /// Current source file
    pub source: u16,
    /// @PLN101 — struct def_nrs declared `value struct`: a value (copy) type stored inline
    /// wherever it lives (record field / vector element already inline out-of-the-box), never
    /// aliased via a DbRef, non-null. A thin marker (a set, not a Definition field — those
    /// serialize) consulted by the few value-semantics chokepoints.
    pub value_structs: HashSet<u32>,
    /// `@FR-H-Removed`, `@C145` — the struct def_nrs a stored `reference<T>` field names,
    /// recomputed at each `fill_all` before the layout (`note_stored_ref_targets`).  A `τ?`
    /// slot of such a `τ` holds `τ` in a record of its own, so a `null` written to the slot
    /// removes the record a reference may name ([`Self::payload_has_home`]).
    pub stored_ref_targets: HashSet<u32>,
    /// The ones only another file of the program names, handed to a library process of a
    /// per-file build (`program_layouts`).
    pub given_ref_targets: Vec<u32>,
    /// `@FR-Op-Conv` — whether the program declares any function named `to_<type>`, an
    /// `operator` or not; `x as T` asks for one only then, so a program without conversions
    /// pays nothing at its casts.
    pub user_operator_conversions: bool,
    /// @PLN196 step 9 (`@FR-L-Upgrade-Source`) — per (struct, field) whose default reads the
    /// record, the paths of the stored fields it reads (`inner.label`).  What `loft layout
    /// accept` records beside the baseline, so a later release that drops one is told which
    /// computed field it came from.  Not part of a program image: only the layout command
    /// reads it, from a fresh parse.
    pub default_sources: std::collections::BTreeMap<(String, String), Vec<String>>,
    /// @PLN196 — the types whose values outlive the program that wrote them, and so must
    /// convert when their layout changes: what a `store_load*` / `store_persist*` /
    /// `swap_world` call hands over (a reload swaps the world, never a frame), every `pub`
    /// type the project declares (a library's user stores those), and every type one of them
    /// holds.  Struct and enum definition numbers.  `None` — not computed, or a store call
    /// whose argument names no concrete type — means every user type counts.  The parser sets
    /// it after pass 2; the release baseline, `loft layout check` and the
    /// `layout-upgrade-refused` warning read it.
    pub surviving: Option<std::collections::BTreeSet<u32>>,
    /// @PLN165 D7 — generic structs refused at their declaration for an irregular self-mention
    /// (`D-Regular`): `instance_def` mints none of them, so closing their fields cannot descend
    /// forever.  A refused program does not run, so this needs no place in the image.
    pub refused_type_templates: HashSet<u32>,
    /// @PLN165 B2 — the bound set each type-variable placeholder stands for, as its sorted
    /// interface names joined with `+` (`"Ordered+Printable"`; `""` unbounded).  A placeholder
    /// is minted per (spelling, bound set), so this is what tells two variables of one bound set
    /// apart from two of different sets when a TEMPLATE is keyed up to renaming
    /// ([`Data::full_spelling`]).  A thin marker, like `value_structs`.
    pub type_var_bound_keys: HashMap<u32, String>,
    used_definitions: HashSet<u32>,
    used_attributes: HashSet<(u32, usize)>,
    /// This definition is referenced by a specific definition, the code is used to update this
    referenced: HashMap<u32, (u32, Value)>,
    /// Static data
    statics: Vec<u8>,
    pub(crate) op_codes: u16,
    /// The next number within each priority class (`OP_HOT`, `OP_NORMAL`, `OP_COLD`) —
    /// `Data::op_code`.
    op_next: [u16; 3],
    possible: HashMap<String, Vec<u32>>,
    pub(crate) operators: HashMap<u16, u32>,
    /// PKG.4: native function symbols — loft function name → Rust symbol path.
    /// Populated when packages with `[native.functions]` are loaded.
    /// Keys are the user-facing loft names (e.g. `save_png`), not the internal
    /// `n_save_png` or `t_8graphics_save_png` forms.
    pub native_symbols: HashMap<String, String>,
    /// PKG.4: native package crate directories — (`crate_name`, `pkg_dir`).
    /// Used to construct `--extern` flags for `rustc`.
    pub native_packages: Vec<(String, String)>,
    /// @PLN24 arc D — every C library a loaded package declares, and whether it
    /// is required or optional.
    ///
    /// Read by the interpreter (which `dlopen`s them so `#c` symbols resolve),
    /// by `--native` (which links or lazily resolves them for the same symbols),
    /// and by the availability query. One parse, one flag, every reader — the
    /// plan counts `N × silence` at exactly these re-assertion sites.
    pub c_libraries: Vec<CLibrary>,
    /// Map from `#native "symbol"` names to the Rust crate that provides them.
    /// Populated when a package declares `[native] crate` in loft.toml.
    /// Used by native codegen to emit `crate::symbol(args)` calls.
    pub native_symbol_crates: HashMap<String, String>,
    /// loft#907 — `#native "symbol"` → the Rust fn that actually carries loft's
    /// C-ABI for it, for the libraries where the two names DIFFER.
    ///
    /// A library registers its implementations by loft symbol
    /// (`loft_register_bridges! { "S" => X__loft_bridge }`), and that mapping is
    /// free to name an `X` other than `S`.  The interpreter follows it; native
    /// codegen used to link the C symbol literally called `S`, so a remapped
    /// symbol bound a *different* function — whatever else the library happened
    /// to export under that name — and marshalled the call into it.  Filled by
    /// [`crate::extensions::resolve_native_impl_symbols`] from the loaded
    /// cdylibs' own registrations, so both backends resolve through one fact.
    /// Absent key = the names agree (the common case, nothing to redirect).
    pub native_impl_symbols: HashMap<String, String>,
    /// lib_plan-29 W1c: WASM bridge package directories — (`crate_name`,
    /// `pkg_dir`).  Populated from each loaded package's `[wasm.bridge].crate`.
    /// The `--html` driver builds `<pkg_dir>/wasm/` to a
    /// `wasm32-unknown-unknown` rlib and links it via `--extern`.
    pub wasm_bridge_packages: Vec<(String, String)>,
    /// lib_plan-29 W1c: WASM bridge routes — loft `#native` symbol
    /// (e.g. `n_load_png`) → `(crate_name, bridge_fn)`.  Read by
    /// `host_imports` and `extensions`.
    pub wasm_bridge_routes: HashMap<String, (String, String)>,
    /// lib_plan-29 W2: absolute paths to per-library JS host-imports
    /// files (resolved from `[wasm.bridge].host_js` relative to each
    /// package root).  The `--html` driver reads each file and
    /// concatenates it into the HTML preamble; the bundled JS pushes
    /// a registration callback onto `globalThis.LOFT_WASM_EXTENSIONS`
    /// which the preamble dispatches after `buildLoftImports` returns.
    pub wasm_bridge_host_js_files: Vec<String>,
    /// @PLN146 F5 — the `[[font]]` declarations of every package reached by a
    /// `use`, in resolution order.  A library that draws its own text declares the
    /// font it draws with, and the `--html` driver brings each one into the page
    /// (`crate::html_fonts`).  The entry program's own manifest is read by the
    /// driver rather than collected here, because a main script's package is never
    /// resolved as a library.
    pub declared_fonts: Vec<crate::manifest::FontDecl>,
    /// @PLN146 F4 — the `[[embed]]` declarations of every package reached by a
    /// `use`, in resolution order.  Each carries the directory of the manifest that
    /// declared it, so a library's file is found in the LIBRARY rather than wherever
    /// the consumer happens to build (`crate::html_embed`).  The entry program's own
    /// manifest is read by the driver, for the same reason `declared_fonts` says.
    pub declared_embeds: Vec<crate::manifest::EmbedDecl>,
    /// Plan-06 phase 5b' (DESIGN.md D12) — lazy caller-graph cache.
    /// Maps callee def_nr → list of caller def_nrs.  Built once on
    /// first `callers_of` call by walking every user fn's body and
    /// collecting `Value::Call` edges.  `OnceLock` (not RefCell) so
    /// `Data` stays `Sync` — required because tests park `Data` in
    /// a process-wide `OnceLock<(Data, Stores)>` and parallel
    /// workers read from a `&Data` across threads.
    caller_index: std::sync::OnceLock<HashMap<u32, Vec<u32>>>,
    /// Lazy cache of the op-number sets the use/dead-store/ownership walks read
    /// (see [`crate::op_sets::OpSets`] and [`OpSetCache`]).
    op_sets: OpSetCache,
    /// @PLN187 — the name-only types ([`Self::is_name_only`]).
    name_only: NameOnlyCache,
    /// The enums, and the interface default bodies by their name, in definition order: what a
    /// lookup of either asks instead of every definition of the program.  Filled where a
    /// definition enters the table, and by the index rebuild.
    enum_defs: Vec<u32>,
    iface_default_defs: Vec<u32>,
    /// `@PLN226` — the range analysis's call memo (`opt::range`).
    pub(crate) range_memo: PassAny,
    /// `@PLN226` — the non-null analysis's answers (`opt::non_sentinel`).
    pub(crate) nn_memo: PassAny,
    /// `@PLN226` — the function names two definitions share, held for one C unit's emission
    /// (`c::FnDupsScope`, @PLN229).
    pub(crate) fn_dups_memo: PassAny,
    /// `@PLN226` — the ownership oracle's definitions of the function being emitted
    /// (`use_analysis::defs_memo_scope`).
    pub(crate) defs_memo: ScopedCell,
    /// `@PLN226` — every callee's return class and definitions walk inside a span in which no
    /// body changes (`use_analysis::ownership_memo_scope`).
    pub(crate) span_memo: ScopedCell,
    /// The open span of [`Data::open_droppable_memo`].
    droppable_memo: ScopedCell,
    /// `@PLN226` — the parameter-write summary (`parser::param_writes_summary`).
    pub(crate) param_writes: ScopedCell,
    /// `@PLN226` — the written-parameter summary (`use_analysis::written_params_summary`).
    pub(crate) written_params: ScopedCell,
    /// The open instances [`Data::instance_def`] is catching up (`catch_up_open_instance`).
    catching_up: PassCell<HashSet<u32>>,
    /// `LOFT_TRACE_REFILL_TEXT`'s lines already printed (`hoist::trace_refill_text_once`).
    pub(crate) refill_traced: PassCell<HashSet<String>>,
    /// How deep `complete_writes::buffer_complete` is nested in itself.
    pub(crate) buffer_complete_depth: PassCell<u32>,
    /// `@PLN226` — the copy manifest of this compilation (`copy_manifest`).
    pub(crate) copies: PassAny,
}

#[must_use]
pub fn v_if(test: Value, t: Value, f: Value) -> Value {
    Value::If(Box::new(test), Box::new(t), Box::new(f))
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
        if matches!(t.base(), Type::Reference(_, _)) && t.depend().contains(&u16::MAX) {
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

pub fn v_set(var: u16, value: Value) -> Value {
    Value::Set(var, Box::new(value))
}

/// The name of the one-statement block `@FR-I-RangeNull`'s guard occupies in a counted range's
/// prelude: a rewrite that matches that prelude by shape steps over a block of this name.
pub const RANGE_NULL_GUARD: &str = "Range null guard";

/// The name of the block a store-viewing `text` argument is copied in at a call
/// (`@FR-F-ParamText`): the parser spells the copy, `opt::arg_copy` unwraps it where no store
/// can be written while the callee holds the text.
pub const TEXT_ARG_COPY: &str = "text argument copy";

#[must_use]
pub fn v_block(operators: Vec<Value>, result: Type, name: &'static str) -> Value {
    Value::Block(Box::new(Block {
        name,
        operators,
        result,
        scope: u16::MAX,
        var_size: 0,
    }))
}

#[must_use]
pub fn v_loop(operators: Vec<Value>, name: &'static str) -> Value {
    Value::Loop(Box::new(Block {
        name,
        operators,
        result: Type::Void,
        scope: u16::MAX,
        var_size: 0,
    }))
}

impl Display for Definition {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.name, self.def_type)
    }
}

impl Default for Data {
    fn default() -> Self {
        Self::new()
    }
}

struct Into {
    str: String,
}

impl Write for Into {
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        self.str += &String::from_utf8_lossy(buf);
        Ok(self.str.len())
    }

    fn flush(&mut self) -> Result<()> {
        Ok(())
    }

    fn write_all(&mut self, buf: &[u8]) -> Result<()> {
        self.write(buf)?;
        Ok(())
    }
}

#[allow(dead_code)]
/// @T0.3 — the loft type a newcomer's habit from another language means.
///
/// Suggestion only: these names stay **undefined**, they are not aliases you can
/// write (making `int` legal is a language question, not a diagnostic one — see
/// `DESIGN_DECISIONS.md`).  Every entry is a name verified to be UNDEFINED in
/// loft; the width types that ARE legal (`i8`/`i16`/`i32`/`u8`/`u16`/`u32`) are
/// deliberately absent, since a legal name never reaches an unknown-type error.
///
/// @C103 — `int` / `str` / `bool` are suggested, never legal.
pub(crate) fn builtin_type_alias(name: &str) -> Option<&'static str> {
    Some(match name {
        // Rust / C / Java / Go habits for the 64-bit integer loft calls `integer`.
        // (`i64` and `f64` are legal names since @PLN204: the 64-bit forms a 32-bit file asks for.)
        "int" | "u64" | "long" => "integer",
        // `float` is 64-bit and `single` is 32-bit, so double→float and f32→single.
        "double" => "float",
        "f32" => "single",
        "str" | "string" => "text",
        "bool" => "boolean",
        "char" => "character",
        _ => return None,
    })
}

impl Data {
    /// The definitions the C backend works from: each `#c_twin`'s loft body taken out, so the
    /// function is, to every pass of that backend, the `#c` binding it is there — the C routine
    /// with its declared arguments, no variant, no hoisted input.  The numbers of the twins come
    /// with it (`Cx::c_twins`): their C routine may take a float, a binding's cannot.  A twin
    /// placed from its file's header (@PLN249) is one too: its body is in its file's unit, so
    /// the definition holds none, and its header says it has one (`bodied_elsewhere`) — read
    /// as a binding, a call passing it a float is refused where the file's own build writes
    /// it.  `None` when the program has no twin.
    #[must_use]
    pub fn with_c_twins_bound(&self) -> Option<(Data, Vec<u32>)> {
        let twins: Vec<u32> = (0..self.definitions())
            .filter(|&d| {
                let def = self.def(d);
                def.is_c_twin() || (!def.c_sig.is_empty() && self.bodied_elsewhere.contains(&d))
            })
            .collect();
        if twins.is_empty() {
            return None;
        }
        let mut bound = self.clone();
        for &d in &twins {
            bound.definitions[d as usize].code = Value::Null;
        }
        Some((bound, twins))
    }

    /// Refuse definition `d_nr`'s frame as past [`crate::limits::Limits`]'s frame cap — at its
    /// position, by its name (`crate::limits::frame_too_large`, which names no `Data`: the
    /// runtime set stays free of the IR).
    pub fn frame_too_large(&self, d_nr: u32) -> ! {
        let d = self.def(d_nr);
        crate::limits::frame_too_large(d.position(), d.display_name(), self.limits)
    }

    /// map a vector's content `Type` to a narrow
    /// database element type-nr when the content is a `Type::Integer`
    /// (@FR-H-Stride — the width is read off the TYPE, never off the def it resolves to)
    /// with a `forced_size` annotation that [`IntegerSpec::vector_narrow_width`]
    /// accepts — 1, 2 and 4 bytes, so every narrow alias (`i8`/`u8`/`i16`/`u16`/`i32`/`u32`)
    /// is direct-encoded.
    ///
    /// Returns `None` for:
    /// - non-Integer content (structs, enums, nested vectors, …);
    /// - `Type::Integer` without `forced_size` (plain `integer`,
    ///   `integer limit(...)`), which keeps the wide 8-byte slot.
    ///
    /// The caller falls back to the default wide storage (the
    /// content's own `known_type`, or the plain-`integer` slot) when
    /// this returns `None`.  Single source of truth for narrow
    /// detection — invoked by `typedef.rs::fill_database`'s Vector
    /// arm for struct fields AND by `Parser::vector_of` for locals,
    /// parameters, return types, and literals.
    // `self` is not currently read but the helper belongs on `Data`
    // semantically — future refactors (e.g. looking up an alias's
    // captured forced_size via a Data-side registry) will need it.
    #[allow(clippy::unused_self)]
    /// The narrow element a vector's STORAGE is registered with: `(spec, nullable, width)`,
    /// or `None` when the content is not a direct-encoded narrow integer.
    ///
    /// @FR-H-Stride — the width is the declared TYPE's and never the definition's.  One
    /// `integer` def serves all seven widths, so a def cannot carry one: asking it answers the
    /// 8-byte base for `u8` as readily as for `integer`.  This is the ONE home for the
    /// question, so the layout [`narrow_vector_content`] registers and the stride
    /// [`Parser::element_store_size`] measures are decided by the same code and cannot drift.
    #[must_use]
    pub fn narrow_vector_element(content: &Type) -> Option<(&IntegerSpec, bool, u8)> {
        let (spec, nullable) = match content {
            Type::Integer(spec) => (spec, false),
            // A nullable narrow element (`vector<u8?>`) reserves a null sentinel the same way a
            // nullable FIELD does, so its width is the NULLABLE one.
            Type::Optional(inner) => match &**inner {
                Type::Integer(spec) => (spec, true),
                _ => return None,
            },
            _ => return None,
        };
        Some((spec, nullable, spec.vector_narrow_width(nullable)?))
    }

    /// The name [`Data::narrow_vector_content`] registers `content`'s row under, `None` for an
    /// element that is not stored narrow.
    #[must_use]
    pub fn narrow_element_name(content: &Type) -> Option<String> {
        if let Some((spec, nullable, n)) = Self::narrow_vector_element(content) {
            return NarrowIntKind::of(n, nullable, true, spec.unsigned_wide())
                .part_name(spec.part_min(n, nullable), nullable);
        }
        Self::is_function_element(content)
            .then(|| NarrowIntKind::Int4.part_name(0, false))
            .flatten()
    }

    /// Whether a vector stores `content` as a function's four-byte definition number.
    fn is_function_element(content: &Type) -> bool {
        matches!(content, Type::Function(..))
    }

    pub fn narrow_vector_content(
        &self,
        content: &Type,
        database: &mut crate::database::Stores,
    ) -> Option<u16> {
        // A nullable narrow element (`vector<u8?>`) reserves a null sentinel the
        // same way a nullable FIELD does — peel the `Optional` and register the
        // NULLABLE narrow Parts so the element can hold null (@PLN25 item 2).  A
        // non-nullable `vector<u8>` element stays raw (full range, no sentinel).
        if let Some((spec, nullable, n)) = Self::narrow_vector_element(content) {
            // The Part carries the offset the OPS encode against (`part_min`), not the
            // declared `min` — they differ for a nullable signed narrow slot.
            let m = spec.part_min(n, nullable);
            // One home for the width→Part decision, shared with the struct-field mint
            // and keyed on the same `NarrowIntKind` the element's read and write ops
            // come from.  `narrow_vec` is true here — that is what this site IS — which
            // at 2 bytes selects the direct encoding for a non-null element.
            return NarrowIntKind::of(n, nullable, true, spec.unsigned_wide())
                .part(database, m, nullable);
        }
        // Fn-ref vector elements are 4-byte
        // d_nrs (`element_stack_size(Type::Function) = 4`).  The previous
        // routing via `vector_of` → `type_elm(Function)` →
        // `def_nr("i32").known_type` lands on a placeholder type
        // with `size = 0`, so `vector_append`'s stride is 0 and
        // every literal element overwrites offset 8 — yielding a
        // `length=3` vector whose elements after the last write are
        // all the SAME d_nr (the last one written) at offset 8 with
        // zeros at offsets 12 and 16.  Routing through
        // `database.int(0, false)` (Parts::Int with `size = 4`)
        // makes `vector_append` step through the storage in 4-byte
        // increments, matching `OpSetInt4`'s narrow writes.
        if Self::is_function_element(content) {
            return Some(database.function(&self.function_slot_name(content)));
        }
        None
    }

    /// Use this for the schema type id of a vector ELEMENT whose loft type is
    /// `content` — the ONE derivation of that fact.
    ///
    /// Three rules, in order: a narrow numeric (or fn-ref) leaf resolves through
    /// [`Data::narrow_vector_content`]; a NESTED vector recurses, so the inner
    /// element's width survives; anything else uses the leaf's own registered
    /// `known_type`.
    ///
    /// `None` means "not derivable yet" — the leaf has no registered type id
    /// (a forward reference, a generic type variable, an unresolved content
    /// type).  Each caller keeps its own recovery for that case, because the
    /// options differ: `typedef.rs::fill_database` can fill the missing type on
    /// the spot, while `Parser::vector_of` must bake a sentinel and let the
    /// later fill pass re-derive.
    ///
    /// Every writer AND reader of a vector element type routes here, which is
    /// the point: the three independent derivations this replaces agreed only
    /// when the element happened to be 8 bytes wide, so a declared
    /// `vector<vector<u16>>` REGISTERED as `vector<vector<integer>>` and the
    /// renderer read two 2-byte elements as one 8-byte slot
    /// (`doc/claude/plans/nested-narrow-width/`).
    /// The db element type a vector's storage is registered with — the ONE home for
    /// @FR-H-Stride on the vector side.  A site that derives the element from a DEFINITION
    /// instead loses the declared width of every narrow integer, because one `integer` def
    /// serves seven widths.
    pub fn vector_element_type(
        &self,
        content: &Type,
        database: &mut crate::database::Stores,
    ) -> Option<u16> {
        if let Some(narrow) = self.narrow_vector_content(content, database) {
            return Some(narrow);
        }
        if let Some(row) = self.link_word_row(content, database) {
            return Some(row);
        }
        // A nested vector element is itself a vector.  `type_elm` collapses a
        // level here (`Vector(inner)` → `type_def_nr(inner)`), which loses the
        // inner width; recurse instead so the registered outer content type is
        // a real `vector<<inner storage>>`.
        if let Type::Vector(inner, _) = content.base() {
            let elem = self.vector_element_type(inner, database)?;
            return Some(database.vector(elem));
        }
        let c_nr = self.type_elm(content);
        if c_nr == u32::MAX {
            return None;
        }
        let c_tp = self.def(c_nr).known_type();
        if c_tp == u16::MAX { None } else { Some(c_tp) }
    }

    /// Take `table`, a definition table read back from a cached image, in place of this one.
    /// How this run compiles — the modes its caller set before the load — stays: an image
    /// records what was parsed, not what for.
    pub fn take_table(&mut self, table: Data) {
        *self = Data {
            limits: self.limits,
            open_world: self.open_world,
            inline_open_lambdas: self.inline_open_lambdas,
            per_file: self.per_file,
            observes_entries: self.observes_entries,
            ..table
        };
    }

    #[must_use]
    #[expect(
        clippy::too_many_lines,
        reason = "one initialiser per field of `Data`, in the order the struct declares them"
    )]
    pub fn new() -> Data {
        Data {
            definitions: Vec::new(),
            cs_sites: Vec::new(),
            limits: crate::limits::Limits::default(),
            open_world: false,
            per_file: false,
            functions_by_type: Vec::new(),
            bodied_elsewhere: crate::fxhash::FxHashSet::default(),
            placed_keyed: Vec::new(),
            bodied_ahead: crate::fxhash::FxHashSet::default(),
            rows: crate::rows::Rows::default(),
            placed_sources: HashSet::new(),
            written_elsewhere: HashMap::new(),
            calls_elsewhere: HashMap::new(),
            lone_sources: Vec::new(),
            walk_marks: HashMap::new(),
            returns_elsewhere: HashMap::new(),
            declared_attrs: HashMap::new(),
            swept_borrows: HashMap::new(),
            late_text: HashMap::new(),
            withheld_text: HashMap::new(),
            templates_before_late_text: HashMap::new(),
            params_elsewhere: HashMap::new(),
            never_mints_elsewhere: HashSet::new(),
            facts_elsewhere: HashMap::new(),
            parsed_facts_elsewhere: HashMap::new(),
            scoped: false,
            compound_place_params: HashMap::new(),
            final_templates: HashSet::new(),
            tail_self_admitted: HashSet::new(),
            parse_facts: HashMap::new(),
            pinned_classes: HashMap::new(),
            class_pinned: false,
            settled_classes: HashMap::new(),
            parse_facts_taken: false,
            walk_effects: HashMap::new(),
            parse_bodies: HashMap::new(),
            bodies_elsewhere: HashMap::new(),
            copied_callees: HashSet::new(),
            loads_elsewhere: false,
            buffers_elsewhere: HashMap::new(),
            closure_params_elsewhere: HashMap::new(),
            closure_shared_vectors: std::collections::HashMap::new(),
            inline_open_lambdas: false,
            program_closed: false,
            ledger_sites: Vec::new(),
            fn_fields_settled: 0,
            observes_entries: false,
            walk_replaced: HashMap::new(),
            lazy_drivers: LazyDriverCache::default(),
            def_names: DefIndex::default(),
            minting_made: false,
            use_names: HashMap::new(),
            preloaded_uses: HashMap::new(),
            width32_sources: std::collections::BTreeSet::new(),
            wide_instances: std::collections::BTreeSet::new(),
            applied: Vec::new(),
            bare_uses: Vec::new(),
            spec_qualifiers: Vec::new(),
            reach_edges: Vec::new(),
            importer_types: Vec::new(),
            private_imports: HashMap::new(),
            source_files: HashMap::new(),
            read_files: HashMap::new(),
            package_files: HashSet::new(),
            source_labels: HashMap::new(),
            ambiguous: HashMap::new(),
            unknown_key_fields: Vec::new(),
            adopted_stubs: Vec::new(),
            twins: crate::twins::Twins::default(),
            value_bodies: Vec::new(),
            source: STD_SOURCE,
            value_structs: HashSet::new(),
            stored_ref_targets: HashSet::new(),
            given_ref_targets: Vec::new(),
            user_operator_conversions: false,
            default_sources: std::collections::BTreeMap::new(),
            surviving: None,
            refused_type_templates: HashSet::new(),
            type_var_bound_keys: HashMap::new(),
            used_definitions: HashSet::new(),
            used_attributes: HashSet::new(),
            referenced: HashMap::new(),
            statics: Vec::new(),
            op_codes: 0,
            op_next: [0; 3],
            possible: HashMap::new(),
            operators: HashMap::new(),
            native_symbols: HashMap::new(),
            native_packages: Vec::new(),
            c_libraries: Vec::new(),
            native_symbol_crates: HashMap::new(),
            native_impl_symbols: HashMap::new(),
            wasm_bridge_packages: Vec::new(),
            wasm_bridge_routes: HashMap::new(),
            wasm_bridge_host_js_files: Vec::new(),
            declared_fonts: Vec::new(),
            declared_embeds: Vec::new(),
            caller_index: std::sync::OnceLock::new(),
            op_sets: OpSetCache::default(),
            name_only: NameOnlyCache::default(),
            enum_defs: Vec::new(),
            iface_default_defs: Vec::new(),
            range_memo: PassAny::default(),
            nn_memo: PassAny::default(),
            fn_dups_memo: PassAny::default(),
            defs_memo: ScopedCell::default(),
            span_memo: ScopedCell::default(),
            droppable_memo: ScopedCell::default(),
            param_writes: ScopedCell::default(),
            written_params: ScopedCell::default(),
            catching_up: PassCell::default(),
            refill_traced: PassCell::default(),
            buffer_complete_depth: PassCell::default(),
            copies: PassAny::default(),
        }
    }

    pub fn reset(&mut self) {
        self.use_names.clear();
        self.source = STD_SOURCE;
        self.use_names.insert("std".to_string(), STD_SOURCE);
        // loft#925 — a library parsed before this program's parse began stays
        // named, so its `use` binds what is already here instead of reading the
        // file again.  No-op unless a caller called `freeze_uses`.
        for (lib, &src) in &self.preloaded_uses {
            self.use_names.insert(lib.clone(), src);
        }
    }

    /// loft#925 — declare every library currently loaded to be part of the
    /// PRELOADED base, so the parses that follow reuse it instead of re-reading
    /// its files.
    ///
    /// Called once, on a `Data` whose parse is complete, by a caller that will
    /// hand copies of it to several program parses.  The libraries named here
    /// must actually be present in `definitions`: this only stops the loader,
    /// it does not supply anything.
    /// @PLN204 — is source `src` parsed under the 32-bit regime?
    #[must_use]
    pub fn width32_source(&self, src: u16) -> bool {
        self.width32_sources.contains(&src)
    }

    /// @PLN204 — is the source now being parsed under the 32-bit regime?
    #[must_use]
    pub fn width32(&self) -> bool {
        self.width32_source(self.source)
    }

    /// @PLN204 — was function `d`'s body written under the 32-bit regime?  A generic
    /// instance answers for its template, whose source it does not share.
    #[must_use]
    pub fn body_width32(&self, d: u32) -> bool {
        !self.wide_instances.contains(&d) && self.width32_source(self.def(d).source)
    }

    /// @PLN204 — the regime restored from what an image stores per definition
    /// ([`Self::body_width32`], one answer each, in definition order): a source with a 32-bit
    /// body is under the regime, and a body of such a source that is not 32-bit is a wide
    /// instance.  [`Self::body_width32`] then answers for every definition as it did when the
    /// image was written.
    pub fn restore_body_width32(&mut self, bodies: &[bool]) {
        for (d, _) in bodies.iter().enumerate().filter(|(_, on)| **on) {
            let src = self.def(d as u32).source;
            self.width32_sources.insert(src);
        }
        for (d, _) in bodies.iter().enumerate().filter(|(_, on)| !**on) {
            if self.width32_source(self.def(d as u32).source) {
                self.wide_instances.insert(d as u32);
            }
        }
    }

    /// @PLN204 — the sources under the 32-bit regime and the instances minted from a 64-bit
    /// template: parse-time state the IR bundle does not carry, so the program cache's
    /// manifest writes it and a warm load replays it (`startup_cache`).
    #[must_use]
    pub fn width32_state(&self) -> (Vec<u16>, Vec<u32>) {
        (
            self.width32_sources.iter().copied().collect(),
            self.wide_instances.iter().copied().collect(),
        )
    }

    /// @PLN204 — instance `d` was minted from a template in a 64-bit source; @PLN217 — or
    /// `d` is a standard-library binding to the 64-bit runtime.  Either way its body is 64-bit.
    pub fn mark_wide_instance(&mut self, d: u32) {
        self.wide_instances.insert(d);
    }

    /// @PLN204 — record whether source `src` is parsed under the 32-bit regime.
    pub fn set_width32(&mut self, src: u16, on: bool) {
        if on {
            self.width32_sources.insert(src);
        } else {
            self.width32_sources.remove(&src);
        }
    }

    /// @PLN249 B4 — library `id`, placed from its header as `source`, stays bound across the
    /// parser's second pass as a preloaded library does (`freeze_uses`): its `use` binds the
    /// definitions already here instead of reading the file.
    pub fn preload_use(&mut self, id: &str, source: u16) {
        self.preloaded_uses.insert(id.to_string(), source);
    }

    pub fn freeze_uses(&mut self) {
        self.preloaded_uses = self.use_names.clone();
        self.preloaded_uses.remove("std"); // `reset` seeds it unconditionally
    }

    /// @PLN12 phase 02 — transactional rollback for the REPL statement parser.
    ///
    /// Drop every definition added since index `keep` and rebuild the derived
    /// lookup tables (`def_names`, operators, …) from what remains, so a
    /// statement that failed to parse leaves `Data` exactly as it was before
    /// the attempt.  `keep` is the `definitions()` count captured before the
    /// `parse_statement` attempt ran.
    pub(crate) fn rollback_to(&mut self, keep: u32) {
        if (keep as usize) < self.definitions.len() {
            // @PLN120 E.4 guard — the import aliases that MUST survive this rollback:
            // a `def_names` entry whose definition lives in another source and is not
            // itself being truncated away.  Captured before the rebuild, checked after.
            //
            // NOT `#[cfg(debug_assertions)]`: `[profile.dev.package.loft]` turns those
            // off inside this library (they cost ~270x on the store hot paths), so a
            // cfg-gated check here would be dead in `target/debug/loft` AND under
            // `cargo test` — it would only ever run in a release-DA build.  The
            // project's convention for a load-bearing invariant is a plain `assert!`,
            // and this one is load-bearing: a dropped alias makes every `use`d name
            // silently unresolvable for the rest of the session.  Cost is bounded by
            // the `applied.is_empty()` gate — a program with no `use` pays one check.
            //
            // Narrower than `derived_indices_diff` (the cache round-trip oracle) on
            // purpose: a rollback legitimately drops definitions, so a whole-`Data`
            // comparison would report every truncated def as a divergence and drown
            // the one thing that matters.  The property here is only "the rebuild
            // reproduced what it could still reproduce".
            let expected: Vec<(String, u16, u32)> = if self.applied.is_empty() {
                Vec::new()
            } else {
                self.def_names
                    .iter()
                    .filter(|&(_, src, nr)| {
                        nr < keep
                            && self
                                .definitions
                                .get(nr as usize)
                                .is_some_and(|d| d.source != src)
                    })
                    .map(|(n, s, nr)| (n.to_string(), s, nr))
                    .collect()
            };
            self.definitions.truncate(keep as usize);
            self.twins.truncate_defs(keep);
            // `Disp-Key` (@PLN162): an overload that joined a set and is now dropped must
            // leave the set too, or the name's dispatcher carries a routine number nothing
            // defines — a stale member every later selection would rank.
            for d in &mut self.definitions {
                if d.def_type == DefType::Dynamic {
                    d.attributes
                        .retain(|a| !matches!(a.typedef.base(), Type::Routine(r) if *r >= keep));
                }
            }
            self.rebuild_indices();
            for (name, src, nr) in expected {
                assert_eq!(
                    self.def_names.get(&name, src),
                    Some(nr),
                    "a rollback dropped the import alias `{name}` visible from source                      {src} (definition #{nr}).  `rebuild_indices` reconstructs                      `def_names` from `definitions`, which know only their own source,                      so any cross-source binding has to be replayed — see                      `Data::replay_imports`.  A dropped alias makes every `use`d name                      unresolvable for the rest of the session."
                );
            }
        }
    }

    /// Take `d_nr` into the enums, or the interface default bodies, where it is one.
    pub(crate) fn note_kind(&mut self, d_nr: u32) {
        let def = &self.definitions[d_nr as usize];
        let list = if def.def_type == DefType::Enum {
            &mut self.enum_defs
        } else if def.name.starts_with(Self::IFACE_DEFAULT_PREFIX) {
            &mut self.iface_default_defs
        } else {
            return;
        };
        if let Err(at) = list.binary_search(&d_nr) {
            list.insert(at, d_nr);
        }
    }

    /// Rebuild the derived lookup indices from
    /// `definitions` alone, for the startup-cache load path.
    ///
    /// These indices are pure functions of `definitions` and are never
    /// stored in the JSON snapshot; after a decoder restores `definitions`
    /// (and each `Definition.op_code`, serialised by the Definition codec)
    /// this re-derives them so the loaded `Data` matches a fresh parse:
    ///
    /// * `def_names` — `(name, source) -> def_nr`, inserted in definition
    ///   order.  Non-variant kinds are unique per source; an enum VARIANT
    ///   keeps a FIRST-wins key (@PLN22 Phase 1 — reachable as a
    ///   type/constructor, while a bare variant VALUE resolves via context),
    ///   mirroring `add_def`.
    /// * `operators` — `op_code -> def_nr`, and `op_codes` — the
    ///   next-free counter (`max assigned op_code + 1`).  `op_code` values
    ///   themselves are restored from each `Definition` (not recomputed).
    /// * `possible` — operator overload sets, mirroring `add_op`'s fill
    ///   (operator defs only, walked in definition order).
    ///
    /// `caller_index` is intentionally left as its lazy `OnceLock` — it
    /// rebuilds on first `callers_of`.
    ///
    /// Ends by replaying the retained imports ([`applied`](Self::applied)): a
    /// definition knows only its own source, so the loop below can restore
    /// `(name, own_source)` but never the `(name, importing_source)` alias an import
    /// creates.  Without the replay a rollback drops every `use`d name.
    pub(crate) fn rebuild_indices(&mut self) {
        self.rebuild_children();
        // A rollback can REMOVE definitions as well as add them, so the count alone
        // could in principle land back on its old value over a different table.  This
        // is the one place that happens, and dropping the cache here costs one rebuild.
        self.op_sets = OpSetCache::default();
        self.name_only = NameOnlyCache::default();
        self.enum_defs.clear();
        self.iface_default_defs.clear();
        for d_nr in 0..self.definitions.len() as u32 {
            self.note_kind(d_nr);
        }
        self.def_names.clear();
        // loft#788 — derived from the imports exactly as `def_names` is, so it
        // is rebuilt by the same replay. Keeping stale entries would refuse a
        // bare name whose second binding a rollback removed.
        self.ambiguous.clear();
        self.operators.clear();
        self.possible.clear();
        let mut max_op: i32 = -1;
        for d_nr in 0..self.definitions.len() as u32 {
            let def = &self.definitions[d_nr as usize];
            // @PLN22 Phase 1 — mirror add_def: an enum variant keeps a FIRST-wins
            // flat key (reachable as a type/constructor); a later same-key variant
            // does not overwrite it.  Every other def kind is unique per source.
            let key = made_key(&def.name, def.made);
            if def.def_type == DefType::EnumValue {
                self.def_names.insert_if_absent(&key, def.source, d_nr);
            } else {
                self.def_names.insert(&key, def.source, d_nr);
            }
            if def.is_operator() {
                if def.op_code != u16::MAX {
                    self.operators.insert(def.op_code, d_nr);
                    max_op = max_op.max(i32::from(def.op_code));
                }
                for op in OPERATORS {
                    if op_family_member(&def.name, op) {
                        self.possible
                            .entry((*op).to_string())
                            .or_default()
                            .push(d_nr);
                    }
                }
            }
        }
        self.op_codes = (max_op + 1) as u16;
        if self.use_names.is_empty() {
            self.use_names.insert("std".to_string(), STD_SOURCE);
        }
        // The loop above restored each definition under its own source only; an
        // import's cross-source alias has to be re-applied.
        self.replay_imports();
        for (name, src, d) in self.importer_types.clone() {
            self.def_names.insert_if_absent(&name, src, d);
        }
    }

    /// The kept lists of enums and of interface default bodies.
    #[cfg(test)]
    pub(crate) fn kept_kinds(&self) -> (Vec<u32>, Vec<u32>) {
        (self.enum_defs.clone(), self.iface_default_defs.clone())
    }

    /// Cache-verify oracle: compare the DERIVED indices (rebuilt by
    /// `rebuild_indices` from the serialized `definitions`, and NOT themselves
    /// serialized) against `other`.  A warm cache load rebuilds these, so any
    /// binding the fresh parse holds that the rebuild can't reproduce — a
    /// cross-source `def_names` entry, the `use_names` module map — is a silent
    /// round-trip gap that `compare_data` (definitions + header only) misses.
    /// Returns one line per divergence; empty = identical.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn derived_indices_diff(&self, other: &Self) -> Vec<String> {
        let mut out = Vec::new();
        let name_of = |d: &Self, v: u32| {
            d.definitions
                .get(v as usize)
                .map_or("<oob>", |x| x.name.as_str())
                .to_string()
        };
        for (name, src, v) in self.def_names.iter() {
            match other.def_names.get(name, src) {
                None => out.push(format!(
                    "def_names: (\"{name}\", src {src}) -> #{v} '{}' present in FRESH, MISSING in loaded",
                    name_of(self, v)
                )),
                Some(ov) if ov != v => out.push(format!(
                    "def_names: (\"{name}\", src {src}) fresh=#{v} loaded=#{ov}"
                )),
                _ => {}
            }
        }
        for (name, src, v) in other.def_names.iter() {
            if !self.def_names.contains(name, src) {
                out.push(format!(
                    "def_names: (\"{name}\", src {src}) -> #{v} EXTRA in loaded (not in fresh)"
                ));
            }
        }
        if self.operators != other.operators {
            out.push(format!(
                "operators map differs: fresh {} entries, loaded {} entries",
                self.operators.len(),
                other.operators.len()
            ));
        }
        if self.possible != other.possible {
            out.push(format!(
                "possible map differs: fresh {} keys, loaded {} keys",
                self.possible.len(),
                other.possible.len()
            ));
        }
        if self.use_names != other.use_names {
            out.push(format!(
                "use_names module map differs: fresh {:?}, loaded {:?}",
                self.use_names, other.use_names
            ));
        }
        out
    }

    /// The retained imports in application order — what a stored image must
    /// carry so `rebuild_indices` can replay them on load (loft#1359).
    #[must_use]
    pub(crate) fn applied_imports(&self) -> &[AppliedImport] {
        &self.applied
    }

    /// Restore the retained imports from a stored image.  Call BEFORE
    /// `rebuild_indices`, which replays them into `def_names`.
    pub(crate) fn set_applied_imports(&mut self, applied: Vec<AppliedImport>) {
        self.applied = applied;
    }

    /// Every `use` short name and alias with its source number, sorted by name
    /// so two encodings of one `Data` compare equal.
    #[must_use]
    pub(crate) fn use_name_pairs(&self) -> Vec<(String, u16)> {
        let mut pairs: Vec<(String, u16)> = self
            .use_names
            .iter()
            .map(|(name, src)| (name.clone(), *src))
            .collect();
        pairs.sort();
        pairs
    }

    /// Replace the `use` name map with a stored image's.  The map is not
    /// derivable from the definitions — an alias names a SOURCE — so a load
    /// that does not restore it answers `u16::MAX` for every `lib::name`.
    pub(crate) fn set_use_names(&mut self, pairs: impl IntoIterator<Item = (String, u16)>) {
        self.use_names = pairs.into_iter().collect();
    }

    /// Bind `use` name `name` to `source` when this pass has not bound it yet: whether it did.
    pub(crate) fn lend_use_name(&mut self, name: &str, source: u16) -> bool {
        if self.use_names.contains_key(name) {
            return false;
        }
        self.use_names.insert(name.to_string(), source);
        true
    }

    /// Take back a name [`Data::lend_use_name`] bound.
    pub(crate) fn take_back_use_name(&mut self, name: &str) {
        self.use_names.remove(name);
    }

    /// Every library source with the name it was loaded under ([`Data::source_label`]),
    /// sorted by source.
    #[must_use]
    pub(crate) fn source_label_pairs(&self) -> Vec<(u16, String)> {
        let mut pairs: Vec<(u16, String)> = self
            .source_labels
            .iter()
            .map(|(src, name)| (*src, name.clone()))
            .collect();
        pairs.sort();
        pairs
    }

    /// Replace the source labels with a stored image's: like the `use` names, they are not
    /// derivable from the definitions.
    pub(crate) fn set_source_labels(&mut self, pairs: impl IntoIterator<Item = (u16, String)>) {
        self.source_labels = pairs.into_iter().collect();
    }

    #[must_use]
    pub fn get_source(&self, name: &str) -> u16 {
        if let Some(nr) = self.use_names.get(name) {
            *nr
        } else {
            u16::MAX
        }
    }

    /// loft#789 — the library short-names this compilation actually resolved.
    ///
    /// What a diagnostic needs in order to talk about the build rather than
    /// about the registry: a package name in here is one the program already
    /// has, whatever a published index of the same name may contain.
    #[must_use]
    pub fn resolved_libraries(&self) -> Vec<String> {
        self.use_names
            .keys()
            .filter(|n| !n.is_empty() && *n != "std")
            .cloned()
            .collect()
    }

    /// A library-qualified database name for a struct/enum-value
    /// definition, e.g. `"moros_map::Chunk"`.  Used by database type
    /// registration to disambiguate two libraries that each define a
    /// struct of the same bare name (function access is already namespaced
    /// per library; this gives the flat database type table the same
    /// namespacing).  Falls back to `"src<N>::<name>"` if the source id
    /// has no recorded library short-name (keeps the key unique either way).
    #[must_use]
    pub fn qualified_type_name(&self, d_nr: u32) -> String {
        let def = self.def(d_nr);
        // One source can be reachable under SEVERAL names — a package's own module is
        // keyed `<pkg>::<module>` and also carries the short `<module>` qualifier
        // (loft#976) — and `use_names` is a HashMap, so taking the first match made this
        // answer depend on iteration order: the same program named the same definition
        // `con::catalogue::part_list` on one run and `catalogue::part_list` on the next.
        // Pick the MOST qualified spelling, ties broken alphabetically: it is the one that
        // says where the definition actually lives, and it is stable.
        let best = self
            .use_names
            .iter()
            .filter(|(lib, id)| **id == def.source && !lib.is_empty() && lib.as_str() != "std")
            .map(|(lib, _)| lib)
            .max_by(|a, b| {
                a.matches("::")
                    .count()
                    .cmp(&b.matches("::").count())
                    .then_with(|| b.as_str().cmp(a.as_str()))
            });
        match best {
            Some(lib) => format!("{lib}::{}", def.name),
            None => format!("src{}::{}", def.source, def.name),
        }
    }

    /// The native backend emits each loft function as a flat
    /// `n_<name>` Rust symbol.  Two libraries that each define a function of
    /// the same name would produce duplicate-definition Rust.
    /// Rename the higher-source duplicates to a source-qualified symbol
    /// (`n_s<N>_<name>`) so generated code has unique names.  Calls resolve
    /// by `d_nr` → `def.name`, so renaming the definition keeps every call
    /// site consistent automatically.
    ///
    /// No-op unless two distinct sources define the same function name, so
    /// single-library / non-colliding programs are byte-identical.  The
    /// lowest-source definer keeps the bare name (stdlib is source 0, so a
    /// user fn never displaces a stdlib symbol).  Must run AFTER the two-pass
    /// parse and BEFORE native emit.  Idempotent (a renamed `n_s<N>_…` symbol
    /// no longer collides, so a second call is a no-op).
    pub fn namespace_colliding_native_fns(&mut self) {
        let mut by_name: HashMap<String, Vec<(u32, u16)>> = HashMap::new();
        for d in 0..self.definitions() {
            let def = self.def(d);
            // user loft function: has a body and the `n_` user-fn prefix.
            if def.code != Value::Null && def.name.starts_with("n_") {
                by_name
                    .entry(def.name.clone())
                    .or_default()
                    .push((d, def.source));
            }
        }
        for (name, mut defs) in by_name {
            let mut srcs: Vec<u16> = defs.iter().map(|(_, s)| *s).collect();
            srcs.sort_unstable();
            srcs.dedup();
            if srcs.len() < 2 {
                continue; // no cross-source collision — nothing to rename
            }
            defs.sort_by_key(|(_, s)| *s);
            let keep_src = defs[0].1; // lowest source keeps the bare name
            let rest = name.strip_prefix("n_").unwrap_or(&name).to_string();
            for (d, src) in &defs {
                if *src != keep_src {
                    self.definitions[*d as usize].name = format!("n_s{src}_{rest}");
                }
            }
        }
    }

    /// Body-less `#native` symbols declared by 2+ distinct
    /// sources (libraries).  Unlike a wrapper *name* (which
    /// `namespace_colliding_native_fns` renames), a `#native` *symbol* lives in
    /// the package's cdylib and cannot be renamed by the consumer.  The C-ABI
    /// native link puts every package's exports in one flat namespace (and the
    /// interpreter's `BRIDGE_REGISTRY` is keyed by symbol), so two packages
    /// exporting the same symbol resolve first-`.so`-wins / last-loaded-wins —
    /// silently the wrong fn.  Native codegen turns each collision into a
    /// `compile_error!`.  Returns `(symbol, sorted distinct sources)` per
    /// collision (deterministic order).
    ///
    /// A declaration counts only where something can EXPORT the symbol: a script
    /// that is no native package (its file under no registered `[native] crate`
    /// directory) ships no cdylib, so its `#native` line binds a library's export
    /// rather than competing with it.
    #[must_use]
    pub fn native_symbol_collisions(&self) -> Vec<(String, Vec<u16>)> {
        let mut by_sym: HashMap<String, Vec<u16>> = HashMap::new();
        for d in 0..self.definitions() {
            let def = self.def(d);
            if def.code == Value::Null
                && !def.native().is_empty()
                && !self.binds_without_exporting(def)
            {
                by_sym
                    .entry(def.native().to_string())
                    .or_default()
                    .push(def.source);
            }
        }
        let mut out: Vec<(String, Vec<u16>)> = by_sym
            .into_iter()
            .filter_map(|(sym, mut srcs)| {
                srcs.sort_unstable();
                srcs.dedup();
                (srcs.len() > 1).then_some((sym, srcs))
            })
            .collect();
        out.sort();
        out
    }

    /// The main program's `#native` declaration when the program is no native package.
    fn binds_without_exporting(&self, def: &Definition) -> bool {
        def.source == MAIN_SOURCE
            && !self.native_packages.iter().any(|(_, pkg_dir)| {
                crate::file_access::is_under(def.position().file.as_str(), pkg_dir)
            })
    }

    #[must_use]
    pub fn use_exists(&self, file: &str) -> bool {
        self.use_names.contains_key(file)
    }

    pub fn use_add(&mut self, short: &str) {
        self.use_add_as(short, None);
    }

    /// [`Data::use_add`], numbering the library `at` when given: the number the first pass
    /// gave the file it is read from (`Parser::use_add_file`), so a file keeps one source on
    /// both passes whatever name reached it.
    pub fn use_add_as(&mut self, short: &str, at: Option<u16>) {
        // @PLN22 Phase 2 — source 0 = stdlib prelude, source 1 = the main program
        // (MAIN_SOURCE, reserved so a user def can shadow a prelude name without a
        // `(name, source)` collision); imported libraries number up from 2.
        // `use_names` holds std + the libs (never the main file), so `len() + 1`
        // is the next free source after the reserved main slot.
        let n = at.unwrap_or_else(|| {
            // The next number no library holds: a name the first pass never loaded
            // (`opt_length` beside its package's `loft_opt::opt_length`) must not take a
            // number the first pass gave another library, whose definitions would then
            // be made a second time.
            let mut n = self.use_names.len() as u16 + 1;
            while self.source_labels.contains_key(&n) {
                n += 1;
            }
            n
        });
        self.use_names.insert(short.to_string(), n);
        self.source_labels.entry(n).or_insert_with(|| {
            crate::per_file::unit_label(short).unwrap_or_else(|| short.to_string())
        });
        self.source = n;
    }

    /// @PLN199 G0b-2 — the program-independent name of `source`: `std` for the standard
    /// library, `main` for the program, a library file in a package by its file key (the
    /// package's name and its path inside, [`Data::key_source`]), and any other library by the
    /// name its `use` loaded it under.
    #[must_use]
    pub fn source_label(&self, source: u16) -> String {
        match source {
            STD_SOURCE => "std".to_string(),
            MAIN_SOURCE => "main".to_string(),
            s => self
                .source_labels
                .get(&s)
                .cloned()
                .unwrap_or_else(|| format!("#{s}")),
        }
    }

    /// @PLN249 B10b — label library `source`, read from `file`, by its file key when the file is
    /// in a package: one file reached through its package (`loft_opt::opt_names`) and through
    /// a `--lib` directory (`opt_names`) is one label, whichever way the program reached it
    /// first.  A label spells an instance's key (`declared_identity`), so a file's units name
    /// their instances alike in every build the file is in.
    pub fn key_source(&mut self, source: u16, file: &str) {
        if matches!(source, STD_SOURCE | MAIN_SOURCE) {
            return;
        }
        if let Some(key) = crate::manifest::package_key(file) {
            self.source_labels.insert(source, key);
        }
    }

    /// @PLN22 Phase 3 — register an additional name (`use lib as alias`) for an
    /// ALREADY-loaded library source, so `alias::fn` resolves the same source as
    /// `lib::fn`.  Unlike [`use_add`] this allocates no new source and does not
    /// switch `self.source`; it only adds a qualifier alias to `use_names`.
    pub fn use_alias(&mut self, alias: &str, source: u16) {
        self.use_names.insert(alias.to_string(), source);
    }

    /// Drop every attribute of a definition, so `add_attribute` can rebuild the list from
    /// scratch.
    ///
    /// An attribute list has TWO representations — the ordered `attributes` and the
    /// `attr_names` index into it — and they have to be emptied together: clearing only the
    /// vector leaves `attr_names` claiming a position that no longer exists, and the next
    /// `add_attribute` of the same name indexes an empty list.
    ///
    /// Used where a signature is rebuilt rather than declared once: the second pass
    /// refreshes a bound-method stub whose first-pass return type was still an unresolved
    /// forward reference (`create_bound_method_stubs`).
    pub fn clear_attributes(&mut self, on_def: u32) {
        let def = &mut self.definitions[on_def as usize];
        def.attributes.clear();
        def.attr_names.clear();
    }

    /// Allow a new attribute on a definition with a specified type.
    pub fn add_attribute(
        &mut self,
        lexer: &mut Lexer,
        on_def: u32,
        name: &str,
        typedef: Type,
    ) -> usize {
        if self.def(on_def).attr_names.contains_key(name) {
            let orig_attr = self.def(on_def).attr_names[name];
            let attr = &self.def(on_def).attributes[orig_attr];
            if attr.typedef.is_unknown() {
                if attr.typedef == typedef {
                    diagnostic!(
                        lexer,
                        Level::Error,
                        "Double attribute '{}.{name}'",
                        self.def(on_def).name
                    );
                } else {
                    diagnostic!(
                        lexer,
                        Level::Error,
                        "Cannot change the type of attribute: {}.{name}",
                        self.def(on_def).name
                    );
                }
            }
            return orig_attr;
        }
        let attr = Attribute {
            name: name.to_string(),
            typedef,
            mutable: true,
            constant: false,
            const_field: false,
            value_const: false,
            init: false,
            nullable: true,
            primary: false,
            hidden: false,
            name_made: false,
            work_buffer: false,
            pub_field: false,
            value: Value::Null,
            check: Value::Null,
            check_message: Value::Null,
            alias_d_nr: u32::MAX,
            fact: AliasFact::Plain,
            assigned_lambda_d_nr: u32::MAX,
            links: Vec::new(),
            lexeme: false,
        };
        let next_attr = self.def(on_def).attributes.len();
        let def = &mut self.definitions[on_def as usize];
        def.attr_names.insert(name.to_string(), next_attr);
        def.attributes.push(attr);
        next_attr
    }

    /**
        Add a definitions.
        # Panics
        Will panic if a definition with the same name already exists.
    */
    pub fn add_def(&mut self, name: &str, position: &Position, def_type: DefType) -> u32 {
        let rec = self.definitions();
        // @PLN22 Phase 1 — an enum variant keeps a flat `(name, source)` key
        // (FIRST-wins, no panic) so it is reachable as a TYPE / constructor
        // (`Circle { … }`, `s: Circle`, `fn f(self: Circle)`); two enums may
        // therefore share a variant name.  But a bare variant used as a VALUE
        // resolves ONLY via context (match subject, typed decl, typed
        // reassignment / `rec.field`, parameter, return, `==` LHS, `Enum::`/`lib::`
        // qualifier — the variant_of chokepoints), NEVER via this flat key, so a
        // no-context `s = Red` is an error even when the name is currently unique
        // (see parse_constant_value).  That way adding a second enum with the same
        // variant name can never silently break an existing bare assignment.
        // Every OTHER def kind keeps the flat key + the hard dual-definition guard.
        let key = made_key(name, self.minting_made);
        if def_type == DefType::EnumValue {
            self.def_names.insert_if_absent(&key, self.source, rec);
        } else {
            assert!(
                !self.def_names.contains(&key, self.source),
                "Dual definition of {name} at {position}"
            );
            self.def_names.insert(&key, self.source, rec);
        }
        let new_def = Definition {
            bound_holder: false,
            name: name.to_string(),
            source: self.source,
            position: *position,
            def_type,
            parent: u32::MAX,
            first_child: u32::MAX,
            next_sibling: u32::MAX,
            attributes: Vec::default(),
            attr_names: HashMap::default(),
            code: Value::Null,
            returned: Type::Unknown(rec),
            returned_not_null: false,
            returned_fact: AliasFact::Plain,
            no_prefill: NoPrefill::default(),
            rust: String::new(),
            native: String::new(),
            native_answer_tp: u16::MAX,
            cap: String::new(),
            op_code: u16::MAX,
            known_type: u16::MAX,
            code_position: 0,
            code_length: 0,
            variables: {
                let mut f = Function::new(name, position.file.as_str());
                f.made_def = self.minting_made;
                f
            },
            pub_visible: false,
            null_safe: false,
            op_priority: OP_NORMAL,
            superseded: String::new(),
            c_symbol: String::new(),
            c_sig: String::new(),
            closure_record: u32::MAX,
            mutated_captures: Vec::new(),
            scalars_to_box: Vec::new(),
            bounds: Vec::new(),
            type_params: Vec::new(),
            instance_of: u32::MAX,
            instance_args: Vec::new(),
            builtin: false,
            test_mark: false,
            marks: Vec::new(),
            loop_marks: Vec::new(),
            made: self.minting_made,
            operator_form: false,
            returned_const: false,
            returned_ref: false,
            returned_ref_param: u16::MAX,
            returned_ref_ool: false,
            store_facts: String::new(),
            const_ref: None,
            literal_const: u32::MAX,
            forced_size: None,
            purity: Purity::Unknown,
            field_groups: Vec::new(),
            synthetic: None,
        };
        self.definitions.push(new_def);
        self.note_kind(rec);
        rec
    }

    /// A copy of function `of` under `name`, in `of`'s source: a VARIANT a rewrite builds
    /// from it (`@FR-R-PureReuse`'s shared-call clause).  The copy is a function of its own —
    /// unlinked from `of`'s parent chain, its code not yet compiled — that the caller then
    /// changes; `of` itself is untouched.
    ///
    /// # Panics
    /// When a definition named `name` already exists in `of`'s source.
    pub fn add_variant_fn(&mut self, of: u32, name: &str, why: &'static str) -> u32 {
        self.add_ir_twin(of, crate::twins::Assumption::Variant(why), name, why)
    }

    /// `@FR-Fact-Twin` — clone function `of` under `name` in `of`'s source and register it in
    /// [`Self::twins`] under `assumption`.
    ///
    /// # Panics
    /// When a definition named `name` already exists in `of`'s source.
    pub fn add_ir_twin(
        &mut self,
        of: u32,
        assumption: crate::twins::Assumption,
        name: &str,
        why: &'static str,
    ) -> u32 {
        let rec = self.definitions();
        let def = self.twin_image(of, name, why);
        let key = made_key(name, def.made);
        assert!(
            !self.def_names.contains(&key, def.source),
            "Dual definition of {name}"
        );
        self.def_names.insert(&key, def.source, rec);
        self.definitions.push(def);
        self.twins
            .register_ir(of, crate::twins::Assumptions::one(assumption), rec);
        self.note_kind(rec);
        rec
    }

    /// Give the definition `into`, which a pass named before `of` had its final body, a copy
    /// of `of`'s IR, as [`Self::add_ir_twin`] gives a new one.  `into` keeps the name, file and
    /// position it was declared with, so every lookup that found it still does.
    pub fn refill_ir_twin(
        &mut self,
        of: u32,
        into: u32,
        assumption: crate::twins::Assumption,
        why: &'static str,
    ) {
        let old = &self.definitions[into as usize];
        let (name, source, position, made) = (old.name.clone(), old.source, old.position, old.made);
        let mut def = self.twin_image(of, &name, why);
        def.source = source;
        def.position = position;
        def.made = made;
        self.definitions[into as usize] = def;
        self.twins
            .register_ir(of, crate::twins::Assumptions::one(assumption), into);
    }

    /// `of`'s definition, renamed `name` and detached from where `of` sits: no parent or
    /// children, no compiled code, not public.
    fn twin_image(&self, of: u32, name: &str, why: &'static str) -> Definition {
        let mut def = self.definitions[of as usize].clone();
        def.name = name.to_string();
        def.variables.name = name.to_string();
        def.parent = u32::MAX;
        def.first_child = u32::MAX;
        def.next_sibling = u32::MAX;
        def.code_position = 0;
        def.code_length = 0;
        def.pub_visible = false;
        def.synthetic = Some(why);
        def
    }

    /// Mark a definition as synthesised by the compiler with a
    /// `&'static` reason string.  Used by fallback dispatch paths
    /// (e.g. `parser/fields.rs::field`'s parent-enum lookup) to skip
    /// auto-generated stubs that look identical to user decls.
    pub fn mark_synthetic(&mut self, d_nr: u32, reason: &'static str) {
        self.definitions[d_nr as usize].synthetic = Some(reason);
    }

    /// Assign an operator definition its op_code.
    ///
    /// Op_codes 0..N map to `fill::OPERATORS[0..N]`.  Bytecode encoding is
    /// transparent via `fill::emit_op`: codes < 255 use 1 byte, codes >= 255
    /// use 2 bytes (255 + offset).
    ///
    /// Op_code assignment runs at parse time and may legitimately exceed
    /// `fill::OPERATORS.len()` when a new opcode has just been added to
    /// `default/*.loft` and `src/fill.rs` has not yet been regenerated.  The
    /// staleness checks (`n9_generated_fill_matches_src` and
    /// `fill_rs_up_to_date` in `tests/issues.rs`) catch the drift; the
    /// runtime would index-OOB on dispatch if a stale `fill.rs` were
    /// actually executed.
    ///
    /// `@FR-R-OpPriority` — the number depends on the operator's priority (`#hot` / `#cold`,
    /// parsed before this runs): hot operators take the first slots, cold ones the last, the rest between, each
    /// class in declaration order — the slot order the `fill.rs` generator lays the tables
    /// out in, from the class sizes it recorded there (`op_layout::OP_HOT`, `OP_NORMAL`).
    /// So every route that parses `default/` numbers it the same way, and `stdlib_ops::verify`
    /// still compares the result slot by slot.
    pub fn op_code(&mut self, def_nr: u32) {
        if !self.def(def_nr).is_operator() || self.def(def_nr).op_code != u16::MAX {
            return;
        }
        let class = usize::from(self.def(def_nr).op_priority);
        let base = [
            0,
            crate::op_layout::OP_HOT,
            crate::op_layout::OP_HOT + crate::op_layout::OP_NORMAL,
        ][class];
        let code = base + self.op_next[class];
        self.op_next[class] += 1;
        self.definitions[def_nr as usize].op_code = code;
        self.operators.insert(code, def_nr);
        self.op_codes = self.op_codes.max(code + 1);
    }

    #[must_use]
    /// # Panics
    /// When an operator is searched that is currently not known.
    pub fn get_possible(&self, start: &str, lexer: &Lexer) -> &Vec<u32> {
        assert!(
            self.possible.contains_key(start),
            "Unknown operator {start} at {}",
            lexer.pos()
        );
        &self.possible[start]
    }

    /// Does the conversion `dnr` (an `OpConv…`, not a `…FromNull`) take a value of `is_type` —
    /// flattened to `check_type` for a handle or a plain enum, as [`crate::parser::Parser`]'s
    /// `convert` flattens it — into a slot of type `should`?  The one question both the
    /// implicit conversion and overload selection ask (`@FR-Disp-Applicable`: a definition
    /// takes a call when the call's own argument check would accept it).
    #[must_use]
    pub fn converts_with(
        &self,
        dnr: u32,
        check_type: &Type,
        is_type: &Type,
        should: &Type,
    ) -> bool {
        self.attributes(dnr) > 0
            && (self.attr_type(dnr, 0).is_equal(check_type)
                || self.attr_type(dnr, 0).is_equal(is_type))
            && self.def(dnr).returned().is_equal(should)
    }

    /// The operator definition whose SIGNATURE matches — same candidate list the concrete
    /// path walks, asked with the arity and receiver instead of the name alone.
    ///
    /// `formal/interfaces.md` `(G-Sat)` satisfies a bound with a function of signature
    /// `[Self ↦ C](p̄ -> R)`, the parameter list included, and `-` desugars to `OpMin` at BOTH
    /// arities.  [`Self::find_fn`] takes a name and a receiver and no arity, so for a bound
    /// requiring binary `-` it answered the UNARY `OpMinSingleInt` and the call bound one
    /// operand too many — `diff(10, 3)` computed `-10` (loft#1299).
    ///
    /// Deliberately the `possible` map and not a fresh scan: it is where `call_op` finds the
    /// concrete operator, so the two paths cannot come to disagree about which definitions
    /// exist for an operator. `call_op` picks among them by TRYING each (`call_nr` answers
    /// `Type::Null` on a mismatch); this is that question asked statically, which is all a
    /// `&Data` resolver can do.
    ///
    /// A USER operator is not in that map: it is a method, and one type defining a name at
    /// two arities (`OpMin(self: V)` beside `OpMin(self: V, o: V)`) is an overload set whose
    /// second member is keyed by its full spelling, where `find_fn` / `find_op_method` never
    /// look — they answer the slot's incumbent whatever the arity.  So the set is asked too,
    /// on the VISIBLE count (a struct return carries a hidden buffer).  Without it `a - b`
    /// called the unary member with one operand too many, `(G-Sat)` reported the binary one
    /// missing, and a monomorph bound the unary one for `a - b` (loft#1794).
    #[must_use]
    pub fn possible_with_signature(&self, start: &str, arity: usize, first: &Type) -> Option<u32> {
        let want = self.type_def_nr(first);
        let builtin = self.possible.get(start).and_then(|list| {
            list.iter().copied().find(|&d| {
                let def = &self.definitions[d as usize];
                def.attributes().len() == arity
                    && def
                        .attributes()
                        .first()
                        .is_some_and(|a| self.type_def_nr(&a.typedef) == want)
            })
        });
        builtin.or_else(|| {
            self.overload_routines(start).into_iter().find(|&d| {
                let params = self.visible_params(d);
                params.len() == arity && params.first().is_some_and(|t| self.type_def_nr(t) == want)
            })
        })
    }

    /// Does `name` carry an overload set — a `Dynamic` definition listing its members?  Asked
    /// before any work that only a set needs, so a name without one allocates nothing.
    #[must_use]
    pub fn has_overload_set(&self, name: &str) -> bool {
        let main = self.def_nr(name);
        main != u32::MAX && self.def(main).def_type == DefType::Dynamic
    }

    /// `@FR-Op-Home` (@C206) — the right operand's type when an operator of `form` on `params`
    /// (its visible parameters, `self` first) is the exception (Op-Home) makes for a built-in
    /// left operand: `self` a number, a boolean, a character or a text, the other operand a
    /// struct or enum of THIS source (`operator times(self: float, v: V2) -> V2`), so only the
    /// source that owns the right operand's type can write the pair, and the stdlib, which
    /// names no type of a program, holds no definition it could meet.  `None` for any other
    /// definition.  A struct declared below is still its stub on the first pass (`@FR-F-Order`).
    /// A text's `+` already appends any value (`@FR-F-Render`), so `text + T` has a meaning a
    /// definition could not change: it is no exception, and (Op-Home) refuses it.
    #[must_use]
    pub(crate) fn builtin_left_operand(&self, form: &str, params: &[&Type]) -> Option<u32> {
        if self.source == STD_SOURCE
            || (form == "plus" && matches!(params.first().map(|t| t.base()), Some(Type::Text(_))))
            || params.len() != 2
            || !matches!(
                form,
                "compare" | "plus" | "minus" | "times" | "divided_by" | "remainder"
            )
            || !matches!(
                params[0].base(),
                Type::Integer(_)
                    | Type::Float
                    | Type::Single
                    | Type::Boolean
                    | Type::Character
                    | Type::Text(_)
            )
        {
            return None;
        }
        let (Type::Reference(d, _) | Type::Enum(d, _, _) | Type::Unknown(d)) = params[1].base()
        else {
            return None;
        };
        if (*d as usize) >= self.definitions.len() {
            return None;
        }
        let home = self.method_family(*d);
        (self.def(home).source == self.source).then_some(*d)
    }

    /// `@FR-Op-Home` (@C206), `@FR-Op-Left` — the definition a built-in `left` operand reaches for
    /// `form` with a struct or enum `right` ([`Self::builtin_left_operand`]): keyed by the pair,
    /// in the source of the right operand's type.  `u32::MAX` where that source writes none.
    #[must_use]
    pub(crate) fn builtin_left_operator(&self, form: &str, left: &Type, right: &Type) -> u32 {
        let (Type::Reference(d, _) | Type::Enum(d, _, _)) = right.base() else {
            return u32::MAX;
        };
        let source = self.def(self.method_family(*d)).source;
        let pair = [left.base().clone(), right.base().clone()];
        let Some(full) = self.full_spelling(pair.iter()) else {
            return u32::MAX;
        };
        self.def_names
            .get(&Self::mangle_method(&full, &Self::op_key(form)), source)
            .unwrap_or(u32::MAX)
    }

    /// The source whose overload set `name` a call on `receiver` chooses among: the caller's
    /// scope (`u16::MAX`) when the set is there, else the source that declares the receiver's
    /// TYPE when that source has one.  `(Op-Left)` and `x.m(…)` choose among the members of
    /// the RECEIVER's method, and a library declares its type's overloads in its own source:
    /// through a qualified import (`use time;`, @C98) the set's bare name is not in the
    /// caller's scope, so `d.minus(span)` reached the first member alone and refused the
    /// `Duration` the second one takes, and `d - span` was refused outright.
    ///
    /// Asked for a RECEIVER only — the method spelling and the operator forms.  A free call
    /// keeps its own scope: a type's source is never a second place to find a free function
    /// (loft#853), and the stdlib's sets are in every scope already.
    #[must_use]
    pub fn receiver_overload_source(&self, name: &str, receiver: &Type) -> u16 {
        if self.has_overload_set(name) {
            return u16::MAX;
        }
        // `@FR-N-Shape` — a `τ?` or `&τ` receiver is the type it wraps.
        let tp = match receiver.base() {
            Type::RefVar(inner) => inner.base(),
            other => other,
        };
        let type_nr = self.type_def_nr(tp);
        if type_nr == u32::MAX {
            return u16::MAX;
        }
        let own = self.definitions[type_nr as usize].source;
        let set = self.source_nr(own, name);
        if own != STD_SOURCE && set != u32::MAX && self.def(set).def_type == DefType::Dynamic {
            own
        } else {
            u16::MAX
        }
    }

    /// Is there an overload set named `name` in `source` (`u16::MAX`: the caller's scope)?
    #[must_use]
    pub fn has_overload_set_in(&self, source: u16, name: &str) -> bool {
        let main = self.source_nr(source, name);
        main != u32::MAX && self.def(main).def_type == DefType::Dynamic
    }

    /// Does `d_nr` declare the visible parameters `params` — compared by type definition, at
    /// every position whose wanted type is concrete (a type variable or an unknown there asks
    /// nothing)?
    ///
    /// A parameter that is itself a type variable (a template member) asks nothing either; and
    /// a variant and its enum fit each other, the one widening the enum lattice has
    /// (`@FR-C-Var`), in whichever direction the receiver's lookup crossed it.
    #[must_use]
    pub fn params_fit(&self, d_nr: u32, params: &[Type]) -> bool {
        let have = self.visible_params(d_nr);
        have.len() == params.len()
            && have.iter().zip(params).all(|(h, w)| {
                self.param_fits(h, w)
                    && (w.is_unknown()
                        || self.mentions_type_var(w)
                        || self.mentions_type_var(h)
                        || matches!(h.base(), Type::RefVar(_))
                            == matches!(w.base(), Type::RefVar(_)))
            })
    }

    /// One position of [`Self::params_fit`]: does the declared parameter `have` take the
    /// wanted type `want`?
    #[must_use]
    pub fn param_fits(&self, have: &Type, want: &Type) -> bool {
        if want.peel_link().is_unknown()
            || self.mentions_type_var(want)
            || self.mentions_type_var(have)
        {
            return true;
        }
        let (h, w) = (self.referent_def_nr(have), self.referent_def_nr(want));
        let variant_of = |v: u32, e: u32| {
            v != u32::MAX && self.def(v).def_type == DefType::EnumValue && self.def(v).parent == e
        };
        h == w || variant_of(h, w) || variant_of(w, h)
    }

    /// `@FR-G-Sat` — may a member returning `have` stand where an interface member declares the
    /// return `want` (`Self` already replaced)?  The return is part of the signature
    /// `[Self ↦ C](p̄ -> R)` the generic body was typed with: a `float` read where `integer`
    /// was promised is its bits, a `text` its handle.  Compared as a parameter is
    /// ([`Self::param_fits`]) at every position of the type — a collection's element, a
    /// function type's parameters and result — with nullability peeled at each, as a nullable
    /// parameter takes its dense type.  A `want` naming a type variable or unknown asks
    /// nothing; `have` returning NOTHING meets only a `want` of nothing.
    #[must_use]
    pub fn return_fits(&self, have: &Type, want: &Type) -> bool {
        let (h, w) = (have.base(), want.base());
        if w.is_unknown() || self.mentions_type_var(w) || self.mentions_type_var(h) {
            return true;
        }
        if matches!(h, Type::Void) || matches!(w, Type::Void) {
            return matches!(h, Type::Void) == matches!(w, Type::Void);
        }
        if !h.has_child_types() && !w.has_child_types() {
            return self.param_fits(h, w);
        }
        if std::mem::discriminant(h) != std::mem::discriminant(w) {
            return false;
        }
        h.zip_children(w)
            .is_some_and(|pairs| pairs.into_iter().all(|(a, b)| self.return_fits(a, b)))
    }

    /// The member of `start`'s overload set whose visible parameters are `params`
    /// ([`Self::params_fit`]) — `None` when the name has no set or no member fits.  What
    /// [`Self::possible_with_signature`] asks by arity and receiver, asked of the whole
    /// parameter list, so a set overloaded on a LATER operand is not answered by whichever
    /// member was declared first (`@FR-F-Recv`).
    #[must_use]
    pub fn overload_with_params(&self, start: &str, params: &[Type]) -> Option<u32> {
        // A CONCRETE member only (`@FR-G-Sat`): a template takes any list at its variables,
        // and the monomorph that binds the answer has no step that would instantiate it.
        // Prefer an exact parameter-identity match (`u8` over widened `integer`, `@FR-G-Mono`)
        // before falling back to widened `params_fit`.
        let routines = self.overload_routines(start);
        routines
            .iter()
            .copied()
            .find(|&d| {
                if self.def(d).def_type == DefType::Generic {
                    return false;
                }
                let vis: Vec<&Type> = self
                    .def(d)
                    .attributes
                    .iter()
                    .filter(|a| !a.hidden)
                    .map(|a| &a.typedef)
                    .collect();
                vis.len() == params.len()
                    && vis
                        .iter()
                        .zip(params)
                        .all(|(a, p)| self.key_identity(a) == self.key_identity(p))
            })
            .or_else(|| {
                routines.into_iter().find(|&d| {
                    self.def(d).def_type != DefType::Generic && self.params_fit(d, params)
                })
            })
    }

    /// @PLN99 Arc C — register `d_nr` into the `possible[prefix]` operator map.
    /// A user-defined conversion (`fn OpConvXFromY`) is a global stored `n_OpConv…`,
    /// so it skips `add_op`'s name-gated registration and never entered `possible` —
    /// which is the list `convert`'s type-matching OpConv loop searches. Registering
    /// it here (deduped) lets `x as T` and implicit conversions find a user `S → T`.
    pub fn register_possible(&mut self, prefix: &str, d_nr: u32) {
        let slot = self.possible.entry(prefix.to_string()).or_default();
        if !slot.contains(&d_nr) {
            slot.push(d_nr);
        }
    }

    /// `@FR-Op-Bound` (@PLN182) — the `operator compare(self: C, other: C) -> Ordering` a
    /// type `C` declares, which meets `Ordered` the way a built-in type's `<` does.
    #[must_use]
    pub fn operator_compare_for(&self, concrete: &Type) -> Option<u32> {
        self.operator_member_for("compare", concrete)
    }

    /// `@FR-Op-Bound` — the `operator <form>(self: C, other: C)` a type `C` declares at the
    /// signature a bound asks: `compare` answering `Ordering` (`Ordered`), and `plus` /
    /// `minus` / `times` answering `C` (`Addable`, `Subtractable`, the `*` of `Numeric`).  A
    /// plain `fn` of the name meets nothing (`@FR-Op-Mark`).
    #[must_use]
    pub fn operator_member_for(&self, form: &str, concrete: &Type) -> Option<u32> {
        let base = concrete.base().clone();
        self.operator_member_with(form, &[base.clone(), base.clone()], Some(&base))
    }

    /// [`Self::operator_member_for`] at the signature an interface member declares, `Self`
    /// already replaced: `params[0]` is the type, the rest what the member takes
    /// (`op * (self: Self, factor: float)`), and `result` what it answers — `None` leaves
    /// the result unasked.  `compare` always answers `Ordering`.
    #[must_use]
    pub fn operator_member_with(
        &self,
        form: &str,
        params: &[Type],
        result: Option<&Type>,
    ) -> Option<u32> {
        let is_compare = form == "compare";
        let op = Self::op_key(form);
        let form = op.as_str();
        let first = params.first()?;
        let shape = first.base();
        if !matches!(shape, Type::Reference(_, _) | Type::Enum(_, _, _)) {
            return None;
        }
        let base = shape.clone();
        // A form may be an overload set (several right-hand types), and `compare` always is
        // one beside the stdlib's own members on the base types.
        //
        // `@FR-Op-Bound` — a bound is met by the RECEIVER's own member.  The set holds every
        // type's members of the form, and `params_fit` lets a type variable stand for anything,
        // so a struct declaring `compare` against two right-hand types made a bare `T` meet
        // `Ordered` through that struct's `compare(D, D)`: `sort` in an unbounded generic was
        // admitted in every program once the stdlib declared one (`Release`).
        let receiver = self.type_def_nr(&base);
        let variant_of = |v: u32, e: u32| {
            v != u32::MAX && self.def(v).def_type == DefType::EnumValue && self.def(v).parent == e
        };
        let mut candidates: Vec<u32> = self
            .overload_routines(form)
            .into_iter()
            .filter(|&d| {
                self.visible_params(d).first().is_some_and(|h| {
                    let h = self.referent_def_nr(h);
                    h == receiver || variant_of(h, receiver) || variant_of(receiver, h)
                })
            })
            .collect();
        let found = self.find_fn(u16::MAX, form, &base);
        if found != u32::MAX && !candidates.contains(&found) {
            candidates.push(found);
        }
        let ordering = self.def_nr("Ordering");
        // `@FR-G-Sat` — a bound is met by a CONCRETE member of its signature; a template member
        // (`operator plus<U>`) is reached by the operator, never bound.
        candidates.into_iter().find(|&d| {
            self.def(d).operator_form
                && self.def(d).def_type != DefType::Generic
                && self.params_fit(d, params)
                && if is_compare {
                    matches!(self.def(d).returned().base(), Type::Enum(e, false, _) if *e == ordering)
                } else {
                    // By the type alone: a method handing back `self` carries a dep on it.
                    result.is_none_or(|r| self.def(d).returned().base().is_same(r.base()))
                }
        })
    }

    /// `@FR-Op-Conv` (@PLN182) — the name `to_<name>` an `operator` conversion INTO `tp` has:
    /// the six base types by their own names, a non-generic struct or enum by its name in snake
    /// case (`DateTime` → `date_time`; an all-capital run is one word, `HTTPRequest` →
    /// `http_request`; a digit stays with the word before it, `Vec2` → `vec2`).  A generic
    /// instance, a narrowed integer and any other type have none.
    #[must_use]
    pub fn conversion_name(&self, tp: &Type) -> Option<String> {
        // `x as T?` converts to T: the nullability bit names no other conversion.
        match tp.base() {
            // `IntegerSpec::source_name` is the one home for "this spells `integer`": both
            // templates do, and a narrow alias (`u8`, `i32`) carries a forced size of its own.
            Type::Integer(spec)
                if spec.source_name() == Some("integer") && spec.forced_size.is_none() =>
            {
                Some("integer".to_string())
            }
            Type::Float => Some("float".to_string()),
            Type::Single => Some("single".to_string()),
            Type::Text(_) => Some("text".to_string()),
            Type::Boolean => Some("boolean".to_string()),
            Type::Character => Some("character".to_string()),
            Type::Reference(d, _) | Type::Enum(d, false, _)
                if matches!(self.def(*d).def_type, DefType::Struct | DefType::Enum)
                    && self.def(*d).instance_of == u32::MAX
                    && !self.is_type_var_placeholder(*d) =>
            {
                Some(Self::snake_case(self.def(*d).name()))
            }
            _ => None,
        }
    }

    /// `DateTime` → `date_time`, `HTTPRequest` → `http_request`, `Vec2` → `vec2`.
    #[must_use]
    pub fn snake_case_name(name: &str) -> String {
        Self::snake_case(name)
    }

    /// `DateTime` → `date_time`, `HTTPRequest` → `http_request`, `Vec2` → `vec2`.
    fn snake_case(name: &str) -> String {
        let chars: Vec<char> = name.chars().collect();
        let mut out = String::new();
        for (i, &c) in chars.iter().enumerate() {
            if c.is_ascii_uppercase() {
                let prev = if i > 0 { Some(chars[i - 1]) } else { None };
                let next_lower = chars.get(i + 1).is_some_and(char::is_ascii_lowercase);
                let after_word = prev.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit());
                let run_ends = prev.is_some_and(|p| p.is_ascii_uppercase()) && next_lower;
                if after_word || run_ends {
                    out.push('_');
                }
                out.push(c.to_ascii_lowercase());
            } else {
                out.push(c);
            }
        }
        out
    }

    /// The `operator` form a bound's operator member names: `OpLt` → `compare`, `OpAdd` →
    /// `plus`, a two-operand `OpMin` → `minus`, `OpMul` → `times`, `OpDiv` → `divided_by`,
    /// `OpRem` → `remainder`, a one-operand `OpMin` → `negate`.
    /// `@FR-Op-Name`, @C176 — the key an `operator` definition is registered and looked up
    /// under: its form behind a `#`, a name no written call can spell, so the definition is
    /// reached only through the form it backs and the bare name stays free for a program's own
    /// functions.  A name that is no form, and a key already made, pass through unchanged.
    #[must_use]
    pub fn op_key(form: &str) -> String {
        if form.starts_with('#') || !Self::is_operator_form_name(form) {
            form.to_string()
        } else {
            format!("#{form}")
        }
    }

    /// `op_key("to_text")`, spelled once for the sites that match a bound stub's name per call
    /// and must not allocate.
    pub const TO_TEXT_KEY: &'static str = "#to_text";

    /// The form a key names, as the author wrote it — what every diagnostic shows.
    #[must_use]
    pub fn form_of_key(key: &str) -> &str {
        key.trim_start_matches('#')
    }

    /// Whether `name` is the name of an operator form (`@FR-Op-Back`): the table's names and
    /// every conversion `to_<t>`.
    #[must_use]
    pub fn is_operator_form_name(name: &str) -> bool {
        matches!(
            name,
            "compare"
                | "plus"
                | "minus"
                | "times"
                | "divided_by"
                | "remainder"
                | "negate"
                | "next"
                | "drop"
                | "copy"
                | "lit"
        ) || name.starts_with("to_")
            || name.starts_with("hole_")
    }

    /// `@FR-Op-Const` (@C205) — does the form `name` back an expression that ANSWERS a value (`a + b`,
    /// `a < b`, `-a`, `a as T`, `"{a}"`)?  Such an operator leaves its operands as they were.
    /// The other forms change their receiver by design and are not here: `next` takes an item
    /// from its source, `lit` and `hole_<kind>` append to a format target, and the `copy` and
    /// `drop` hooks adjust the record they are called on.  A form added to
    /// [`Self::is_operator_form_name`] is placed on one side of this line or the other.
    #[must_use]
    pub fn operator_form_answers_value(name: &str) -> bool {
        matches!(
            name,
            "compare" | "plus" | "minus" | "times" | "divided_by" | "remainder" | "negate"
        ) || name.starts_with("to_")
    }

    /// `@FR-Op-Const` (@C205) — does an `operator <form>` hold its parameter `name` of type `tp`
    /// read-only?  An operand of a form that answers a value whose write would reach the
    /// caller's value (`@FR-F-ParamHeap`: a struct that is not a value struct, a vector, a
    /// keyed collection).  A value struct, a scalar and a text are the operator's own values
    /// already, and a hidden parameter is no operand.  The one predicate both times of asking
    /// read: a definition's header, and [`Self::mark_const_operands`] once every type is known.
    #[must_use]
    pub fn holds_operand_const(&self, form: &str, name: &str, tp: &Type) -> bool {
        if !Self::operator_form_answers_value(form)
            || name.starts_with("__")
            || crate::keys::const_operands_off()
        {
            return false;
        }
        let tp = tp.base();
        holds_dbref(tp) && !matches!(tp, Type::Reference(td, _) if self.is_value_struct(*td))
    }

    /// `@FR-Op-Const` (@C205) — mark every operator operand [`Self::holds_operand_const`]
    /// holds as `const` in its definition's signature, the fact a call's hand-off reads
    /// (`value_const`, C124).  Run between the passes: a header names an operand type declared
    /// further down as an unresolved stub, so the header alone cannot answer, and a call parsed
    /// before the definition's second-pass header must already read the signature right.
    pub fn mark_const_operands(&mut self) {
        for d in 0..self.definitions.len() {
            let def = &self.definitions[d];
            if !def.operator_form() {
                continue;
            }
            let Some(form) = def.name().rsplit_once('#').map(|(_, f)| f.to_string()) else {
                continue;
            };
            for a in 0..def.attributes.len() {
                let attr = &self.definitions[d].attributes[a];
                if !attr.value_const && self.holds_operand_const(&form, &attr.name, &attr.typedef) {
                    self.definitions[d].attributes[a].value_const = true;
                }
            }
        }
    }

    /// `@FR-Op-Hook` (C23-R1) — the three hooks the compiler calls on its own, `operator drop`,
    /// `operator copy` and `operator lit` / `hole_<kind>`, keyed by their form as every
    /// operator is ([`Self::op_key`]): `t_<n><Type>_#drop`, never a name a program calls.
    pub const DROP_KEY: &'static str = "#drop";
    /// The method-name suffix of a type's `operator drop`.
    pub const DROP_SUFFIX: &'static str = "_#drop";
    /// `operator copy`'s key, see [`Self::DROP_KEY`].
    pub const COPY_KEY: &'static str = "#copy";
    /// The method-name suffix of a type's `operator copy`.
    pub const COPY_SUFFIX: &'static str = "_#copy";
    /// `operator lit`'s key, see [`Self::DROP_KEY`].
    pub const LIT_KEY: &'static str = "#lit";

    /// `@FR-Op-Hook` — is `name`, a definition's key, one of the hooks the compiler calls on its
    /// own (`operator drop`, `copy`, `lit`, `hole_<kind>`)?  Each acts on the value its `self`
    /// names — the one ending, the new copy, the format target — so `self` is never a copy of
    /// it (`@FR-F-ParamValue`).
    #[must_use]
    pub fn is_hook_key(name: &str) -> bool {
        name.ends_with(Self::DROP_SUFFIX)
            || name.ends_with(Self::COPY_SUFFIX)
            || name.ends_with("_#lit")
            || name.contains("_#hole_")
    }

    /// The key of a format target's `operator hole_<kind>`.
    #[must_use]
    pub fn hole_key(kind: &str) -> String {
        format!("#hole_{kind}")
    }

    #[must_use]
    pub fn operator_form_of_member(member: &str, arity: usize) -> Option<&'static str> {
        match (member, arity) {
            ("OpLt", 2) => Some("compare"),
            ("OpAdd", 2) => Some("plus"),
            ("OpMin", 2) => Some("minus"),
            ("OpMul", 2) => Some("times"),
            ("OpDiv", 2) => Some("divided_by"),
            ("OpRem", 2) => Some("remainder"),
            ("OpMin", 1) => Some("negate"),
            _ => None,
        }
    }

    /// `@FR-Op-Std`, @C132 (@PLN182 P5) — whether the `Op…` definition `d` backs an operator:
    /// only the stdlib's do.  A program's or a library's `fn OpAdd` / `OpLt` / `OpIndex` /
    /// `OpConv…` is an ordinary function — callable by its name, reached by no operator, `[]`
    /// or `as`, and meeting no bound.
    #[must_use]
    pub fn backs_operator(&self, d: u32) -> bool {
        d != u32::MAX && self.def(d).is_stdlib()
    }

    /// The stored discriminant of one `Ordering` variant (`Less`, `Equal`, `Greater`), read
    /// from the enum's own definition rather than assumed from its declaration order.
    #[must_use]
    pub fn ordering_discriminant(&self, variant: &str) -> i32 {
        let ordering = self.def_nr("Ordering");
        if ordering == u32::MAX {
            return 0;
        }
        self.def(ordering)
            .attributes()
            .iter()
            .find(|a| a.name == variant)
            .and_then(|a| match a.value {
                Value::Enum(nr, _) => Some(i32::from(nr)),
                _ => None,
            })
            .unwrap_or(0)
    }

    #[must_use]
    pub fn definitions(&self) -> u32 {
        self.definitions.len() as u32
    }

    /// How many hidden `&text` work buffers a FN-REF call of this signature must push.
    ///
    /// A call through a fn-typed slot cannot know which function the slot holds, so it
    /// pushes the most any function of that signature could want and `State::fn_call_ref`
    /// pops what the actual target does not take.  Over-counting costs caller frame space;
    /// under-counting enters the callee one buffer short, which is the corrupt-frame crash
    /// this exists to prevent (loft#1116).
    ///
    /// The candidate test is deliberately LOOSE — a text return and a matching visible
    /// parameter COUNT.  Being loose can only mint a buffer nothing uses, which the pop
    /// removes; being tight risks missing the very candidate the slot holds, and there is
    /// no signal when that happens.  Never less than one, which is the shape every
    /// text-returning fn-ref call had before.
    #[must_use]
    pub fn fnref_text_buffers(&self, params: usize, ret: &Type) -> usize {
        if !matches!(ret.base(), Type::Text(_)) {
            return 0;
        }
        let mut most = 1;
        for d in 0..self.definitions() {
            let def = self.def(d);
            if !matches!(def.def_type(), DefType::Function)
                || !matches!(def.returned().base(), Type::Text(_))
            {
                continue;
            }
            if def.fnref_visible_params() == params {
                most = most.max(def.text_work_buffers());
            }
        }
        most
    }

    #[must_use]
    pub fn def_referenced(&self, d_nr: u32) -> bool {
        self.referenced.contains_key(&d_nr)
    }

    pub fn set_referenced(&mut self, d_nr: u32, t_nr: u32, change: Value) {
        if d_nr != u32::MAX {
            self.referenced.insert(d_nr, (t_nr, change));
        }
    }

    #[must_use]
    pub fn def_type(&self, d_nr: u32) -> DefType {
        if d_nr == u32::MAX {
            DefType::Unknown
        } else {
            self.def(d_nr).def_type.clone()
        }
    }

    /// `@FR-F-Ret` — does `held` hold a record of another definition than `ret` names?  Such a
    /// record is never a function's return buffer: renamed onto it, the buffer the caller
    /// handed holds a record of another layout, and its displaced free releases the caller's
    /// store.  A variant is its enum's record, and a record enum is the same heap record as a
    /// struct (`Type::heap_def_nr`).  The parser asks it before it renames a local onto the
    /// buffer, the store records after (`Run::buffer_answer`).
    #[must_use]
    pub fn another_record(&self, held: &Type, ret: &Type) -> bool {
        let record_of = |d: u32| {
            if self.def_type(d) == DefType::EnumValue {
                self.def(d).parent()
            } else {
                d
            }
        };
        let is_record = |d: u32| {
            matches!(
                self.def_type(d),
                DefType::Struct | DefType::Enum | DefType::EnumValue
            )
        };
        matches!((held.heap_def_nr(), ret.heap_def_nr()),
            (Some(vd), Some(rd)) if is_record(vd) && is_record(rd) && record_of(vd) != record_of(rd))
    }

    /// The roots a unit or a generated program names its sources from: `hosted_root` for a hosted
    /// unit (its package's parent), else the program's directory (`source_name::program_dir`: its
    /// project root, else its `main`'s directory); and the directory
    /// the standard library was read from.  Either is empty when the definitions hold none.
    #[must_use]
    pub fn source_roots(&self, hosted_root: Option<String>) -> crate::source_name::Roots {
        let file_of = |d: u32| {
            (d < self.definitions())
                .then(|| self.def(d).position.file.to_string())
                .filter(|f| !f.is_empty())
        };
        let std_file = (0..self.definitions())
            .find(|&d| self.def(d).source == STD_SOURCE && file_of(d).is_some())
            .and_then(file_of)
            .unwrap_or_default();
        let mut roots = crate::source_name::Roots::of("", &std_file);
        roots.main_dir = match hosted_root {
            Some(root) => root,
            None => {
                crate::source_name::program_dir(&file_of(self.def_nr("n_main")).unwrap_or_default())
            }
        };
        roots
    }

    /**
    Set the return type on a definition.
    # Panics
    When the return type was already set before.
    */
    pub fn set_returned(&mut self, d_nr: u32, tp: Type) {
        assert!(
            self.def(d_nr).returned.is_unknown(),
            // The two types read backwards for a while: the slot's CURRENT value was
            // printed where the message says "to", and the incoming one where it says
            // "was".  Named plainly now — this fires during compiler work, where reading
            // it wrong costs a debugging cycle.
            "Cannot set returned type on [{d_nr}]{} to {} — already {} at {:?}",
            self.def(d_nr).name,
            tp.name(self),
            self.def(d_nr).returned.name(self),
            self.def(d_nr).position
        );
        self.definitions[d_nr as usize].returned = tp;
    }

    #[must_use]
    pub fn attributes(&self, d_nr: u32) -> usize {
        self.def(d_nr).attributes.len()
    }

    /// Is attribute `a_nr` of the enum `d_nr` one of its VARIANTS?
    ///
    /// An enum's attribute list holds its variants (typed `Type::Enum`, plain or
    /// struct-enum) and, after them, the dispatcher of each method whose receiver is the enum
    /// (a `Type::Routine`, `definitions.rs`).  Every site that turns a name into a variant —
    /// the storage list, the native registration, a bare or qualified variant, a parsed
    /// literal — asks this, so a method can never become a value (loft#2100).
    #[must_use]
    pub fn is_variant(&self, d_nr: u32, a_nr: usize) -> bool {
        self.def(d_nr)
            .attributes
            .get(a_nr)
            .is_some_and(|a| matches!(a.typedef.base(), Type::Enum(..)))
    }

    /// The attribute number of the VARIANT `name` of enum `d_nr` ([`Self::is_variant`]).
    #[must_use]
    pub fn variant_attr(&self, d_nr: u32, name: &str) -> Option<usize> {
        self.def(d_nr)
            .attr_names
            .get(name)
            .copied()
            .filter(|a| self.is_variant(d_nr, *a))
    }

    #[must_use]
    pub fn attr(&self, d_nr: u32, name: &str) -> usize {
        if let Some(nr) = self.def(d_nr).attr_names.get(name) {
            *nr
        } else {
            usize::MAX
        }
    }

    /// loft#874 — note a key field that its element type does not have, for
    /// [`Self::take_unknown_key_fields`] to report once a lexer is in reach.
    pub(crate) fn record_unknown_key_field(&mut self, decl: (u32, usize), on_d: u32, name: &str) {
        let entry = (decl.0, decl.1, on_d, name.to_string());
        if !self.unknown_key_fields.contains(&entry) {
            self.unknown_key_fields.push(entry);
        }
    }

    /// Drain the deferred unknown-key-field notes.  Draining rather than reading
    /// because `fill_all` runs once per parsed file and a note must be reported
    /// exactly once, however many later files re-enter the layout.
    pub(crate) fn take_unknown_key_fields(&mut self) -> Vec<(u32, usize, u32, String)> {
        std::mem::take(&mut self.unknown_key_fields)
    }

    /// The attribute names of `d_nr`, for a did-you-mean over a field name.
    #[must_use]
    pub(crate) fn attr_names_of(&self, d_nr: u32) -> Vec<&str> {
        self.def(d_nr)
            .attributes
            .iter()
            .filter(|a| !a.name.starts_with("__") && !a.name.starts_with('#'))
            .map(|a| a.name.as_str())
            .collect()
    }

    #[must_use]
    pub fn attr_name(&self, d_nr: u32, a_nr: usize) -> String {
        if a_nr == usize::MAX {
            "Undefined".to_string()
        } else {
            self.def(d_nr).attributes[a_nr].name.clone()
        }
    }

    /// `@FR-B-Name` — parameter `a_nr`'s label ([`Attribute::label`]): what a test of a
    /// compiler prefix reads, empty for a parameter the program named.
    #[must_use]
    pub fn attr_label(&self, d_nr: u32, a_nr: usize) -> &str {
        if a_nr == usize::MAX {
            ""
        } else {
            self.def(d_nr).attributes[a_nr].label()
        }
    }

    #[must_use]
    pub fn attr_type(&self, d_nr: u32, a_nr: usize) -> Type {
        if a_nr == usize::MAX {
            self.def(d_nr).returned.clone()
        } else {
            self.def(d_nr).attributes[a_nr].typedef.clone()
        }
    }

    /// The type a READ of a stored `reference<E>` field answers: for a struct-enum `E`, a
    /// value of `E` itself, `Enum(E, true)`, which is how every other `E` record is typed.
    /// The field keeps its `Reference` former (the pointer layout and its `OpGetDbRef` /
    /// `OpSetDbRef` arms key on it); only what the read hands on changes, so `==`, `&a == &b`
    /// (`@FR-E-Eq`) and a parameter of `E` see one type.  A struct's record is already typed
    /// `Reference(S)`, so nothing changes for it.  The deps, the pointer marker included,
    /// carry over unchanged.
    #[must_use]
    pub fn stored_ref_read(&self, t: Type) -> Type {
        match t {
            Type::Reference(e, deps)
                if deps.is_pointer_marker()
                    && (e as usize) < self.definitions.len()
                    && matches!(self.def(e).returned.base(), Type::Enum(_, true, _)) =>
            {
                Type::Enum(e, true, deps)
            }
            Type::Optional(inner) => Type::Optional(Box::new(self.stored_ref_read(*inner))),
            other => other,
        }
    }

    /// The type an ASSIGNMENT to a stored `reference<E>` field is written as: the inverse of
    /// [`Data::stored_ref_read`].  A read of the field answers `E` for a struct-enum, but the
    /// place a write fills is the pointer, so its target is `Reference(E)` again — the type
    /// the `OpSetDbRef` arm keys on (`@FR-B-Ref-StoredRef`).  The caller has already read the
    /// place as a stored reference (`OpGetDbRef`), so the deps are not asked for the pointer
    /// marker: a read hands on the deps of the record it reads through, not the field's.
    #[must_use]
    pub fn stored_ref_place(&self, t: Type) -> Type {
        match t {
            Type::Enum(e, true, deps)
                if (e as usize) < self.definitions.len()
                    && matches!(self.def(e).returned.base(), Type::Enum(_, true, _)) =>
            {
                Type::Reference(e, deps)
            }
            Type::Optional(inner) => Type::Optional(Box::new(self.stored_ref_place(*inner))),
            other => other,
        }
    }

    /// Is this definition one the AUTHOR wrote, rather than one loft generated for them?
    ///
    /// The generated ones carry a leading `__` — `__tuple<integer,Node>`, `__nullable<S>`,
    /// `__fn_ref` — and that prefix is the discriminator the tree already uses; `Self` is the
    /// receiver alias, which is a spelling rather than a declaration.
    ///
    /// Reach for this wherever a DIAGNOSTIC is about to name a type.  A generated def lies on
    /// the same graphs its host does, so a report walking one finds both, and the second
    /// message names something the author cannot find in their source and cannot write a cure
    /// in terms of — *"use reference<__tuple<integer,Node>>"*.
    #[must_use]
    pub fn def_is_authored(&self, d_nr: u32) -> bool {
        let name = &self.def(d_nr).name;
        !name.starts_with("__") && name != "Self"
    }

    /// Which struct definitions does a FIELD of this type embed INLINE — in the host
    /// record's own bytes?
    ///
    /// The ONE enumeration of the routes a field reaches a record's bytes through, and
    /// the question [`has_value_cycle`](Self::has_value_cycle) asks of every field.  A
    /// route that is inline continues a size cycle; a route that is store-backed or a
    /// pointer ends it, which is why `kids: vector<Node>` is the idiomatic tree and
    /// `next: reference<Node>` the idiomatic list.
    ///
    /// The rules already name the set: @FR-L-Null-Tag lists the INLINE positions as *"a
    /// `vector`/keyed element, an embedded field, a tuple member"*, and @FR-L-Null-Which
    /// makes the `u16::MAX` share marker the thing that tells an embedded field from a
    /// pointer — citing this walk by name for reading the same bit.  A vector or keyed
    /// element is inline in the ELEMENT record, which is a store of its own, so it ends
    /// the HOST's cycle; the other two continue it.
    ///
    /// Exhaustive on purpose, like [`Type::for_each_child`]: a new type former must force
    /// a decision here.  A former this match does not follow costs a diagnostic that
    /// never fires — and what stands behind that diagnostic is a type of infinite size,
    /// so the failure is not a missing warning but a layout the record builder cannot
    /// complete.  Every route below except `Reference` was measured MISSING, each with
    /// its own symptom, and they are one omission and not four.
    fn inline_field_defs(tp: &Type, out: &mut Vec<u32>) {
        // `Row?` on an embedded field is the tagged `__nullable<Row>`, which holds its payload
        // INLINE (@FR-L-Null-Tag), so the `?` changes nothing about whether the edge continues
        // and is peeled ONCE here rather than answered again in every arm — @FR-N-Shape's own
        // cure.  It arrives as the `Optional` WRAPPER because the rewrite to the synthetic enum
        // runs after the cycle report (`typedef.rs` `synth_nullable_struct_fields`), and that
        // wrapper is exactly what hid a linked list's own terminator spelling from this walk.
        // `reference<Row>?` peels to a MARKED `Reference` and correctly does not continue —
        // @FR-L-Null gives the pointer's own bytes to absence.
        match tp.base() {
            // An EMBEDDED struct field (`item: Row`) is the host's own bytes.  A
            // `reference<Row>` field carries the `u16::MAX` share marker (#328) and is a
            // 12-byte pointer instead — it cannot close a size cycle, and skipping it is
            // exactly what makes `reference<Self>` legal.
            //
            // The FIELD's own deps are what says "reference", not anything about the child
            // type: `def_referenced` records that a struct has been CONSTRUCTED somewhere
            // (`build_object_ops` and the object literals set it), so gating on that
            // silenced the report for every cyclic struct a program actually uses — the
            // only ones anybody writes.
            Type::Reference(d, deps) if !deps.is_pointer_marker() => out.push(*d),
            // A `Rewritten` wrapper records how a value is BUILT, never where it lives, so
            // the edge is whatever it wraps.
            Type::Rewritten(inner) => Self::inline_field_defs(inner, out),
            // A tuple is its members' bytes (`formal/tuples.md` T-Absent), so a member
            // embeds exactly as a field does.
            Type::Tuple(ts) => ts.iter().for_each(|t| Self::inline_field_defs(t, out)),
            // Store-backed: the field is a handle and the elements live in a store of
            // their own, so the graph is finite however deep it returns to itself.
            Type::Vector(..)
            | Type::Hash(..)
            | Type::Sorted(..)
            | Type::Index(..)
            | Type::Radix(..)
            | Type::Trie(..)
            // A marked `Reference` — the pointer arm's complement, spelled out so the
            // guard above cannot be read as an oversight.
            | Type::Reference(..)
            // Removed by the `base()` above; here so the match stays exhaustive over `Type`
            // and a reader is not left wondering which arm takes a `τ?`.
            | Type::Optional(..)
            // A fn-ref is a `(d_nr, closure)` pair whose closure is a record of its own;
            // `RefVar` and `Iterator` name storage the host does not contain.
            | Type::Function(..)
            | Type::RefVar(..)
            | Type::Iterator(..)
            | Type::Routine(..)
            // Scalars and `text` carry no definition to return to.
            | Type::Unknown(_)
            | Type::Null
            | Type::Void
            | Type::Never
            | Type::Integer(_)
            | Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Text(_)
            | Type::Keys => {}
            // An enum FIELD stores its variant inline, so a payload that returns to the
            // host closes a cycle the same way an embedded struct does.  The walk descends
            // into the enum's VARIANTS, which are its children rather than its attributes
            // — a value enum has no payload at all and simply yields no edge.
            Type::Enum(d, _, _) => out.push(*d),
        }
    }

    /// `@FR-L-OutOfLine`, @C159 — is field `a_nr` of `d_nr` laid out OUT OF LINE: a record number in
    /// the host's store (`Parts::ChildRec`) rather than the value's own bytes?
    ///
    /// Exactly the fields that would make their host contain itself: an embedded struct or a
    /// struct-enum field whose type reaches the host again through inline edges.  Inline
    /// layout is impossible there, so the compiler knows without being told.  Every field on a
    /// size cycle answers yes, which is what leaves no cycle behind
    /// ([`has_value_cycle`](Self::has_value_cycle) skips these edges).  A cycle through a
    /// TUPLE member answers no and keeps its refusal: a member has no field to hold the number.
    ///
    /// C18 step 5 widens it to every NULLABLE embedded field whose record lies on a size cycle,
    /// wherever it sits (`h.head: L?` in a holder that is on no cycle): one place shape per type,
    /// so a `&L?` place — a link, a `&` parameter, a place return and a function value of one —
    /// is a child slot whatever field it names, and a whole write or `null` through it lands
    /// (@PLN236 P2-D7).  A non-null field stays in line: it has no absence for a place to write.
    /// `LOFT_NO_HOLDER_OUT_OF_LINE=1` keeps only the fields that close a cycle.
    #[must_use]
    pub fn field_is_out_of_line(&self, d_nr: u32, a_nr: usize) -> bool {
        if self.field_closes_cycle(d_nr, a_nr) {
            return true;
        }
        // `@FR-H-Removed` — the payload of a `__nullable<τ>` whose `τ` a stored reference names
        // is a record of its own ([`Self::payload_has_home`]).
        if a_nr != usize::MAX
            && let attr = &self.def(d_nr).attributes[a_nr]
            && attr.name == "payload"
            && self.is_nullable_wrapper_variant(d_nr)
            && let Type::Reference(t, _) = attr.typedef.base()
        {
            return self.payload_has_home(*t);
        }
        if a_nr == usize::MAX
            || !crate::keys::out_of_line_enabled()
            || crate::env_once!(std::env::var_os("LOFT_NO_HOLDER_OUT_OF_LINE").is_some())
        {
            return false;
        }
        let attr = &self.def(d_nr).attributes[a_nr];
        if attr.constant {
            return false;
        }
        if !matches!(attr.typedef, Type::Optional(_)) {
            return false;
        }
        let target = match attr.typedef.base() {
            Type::Reference(t, deps) if !deps.is_pointer_marker() => *t,
            Type::Enum(t, true, _) => *t,
            _ => return false,
        };
        !self.def(target).name.starts_with("__") && self.on_size_cycle(target)
    }

    /// `@FR-H-Removed`, `@C145` — record the struct each stored `reference<T>` field names:
    /// a field the program declares, outside a closure's capture record, naming a record it
    /// declares (the filter `Stores::finish` links by).  Run over every definition, so the
    /// answer does not depend on where the reference is declared (`@FR-F-Order`).
    pub fn note_stored_ref_targets(&mut self) {
        let mut targets: HashSet<u32> = self.given_ref_targets.iter().copied().collect();
        for d in 0..self.definitions() {
            if !matches!(self.def_type(d), DefType::Struct | DefType::EnumValue)
                || self.def(d).label().starts_with("__closure_")
            {
                continue;
            }
            for at in self.def(d).attributes() {
                if let Type::Reference(t, deps) = at.typedef.base()
                    && !deps.is_empty()
                    && self.def_type(*t) == DefType::Struct
                    && !self.def(*t).name.starts_with("__")
                {
                    targets.insert(*t);
                }
            }
        }
        self.stored_ref_targets = targets;
    }

    /// `@FR-H-Removed`, `@C145` — does a `τ?` slot of struct `struct_d` hold `τ` in a record
    /// of its own (the `payload` of its `__nullable<τ>` out of line)?  Where a stored
    /// reference can name a `τ`: a `null` written to the slot through any channel releases
    /// what the payload owns, which then removes that record, so the reference reads null
    /// and a later fill is a new record.  Held in line, the slot's bytes stay and the
    /// reference read a value the program never built.  A `τ` on a size cycle answers no: its
    /// `τ?` field already links its tagged record out of line (`@C182`), which is the record a
    /// reference names and the null of the field frees.  `LOFT_NO_PAYLOAD_HOME=1` keeps the
    /// payload in line: the bisect step.
    /// Whether the `__nullable<τ>` whose database row is `kt` keeps its payload in a record of
    /// its own ([`Self::payload_has_home`]): a null written into such a slot frees the
    /// payload's record, which every view of the payload names.
    #[must_use]
    pub fn nullable_row_payload_homed(&self, kt: u16) -> bool {
        (0..self.definitions())
            .find(|&d| {
                self.def(d).known_type() == kt && self.def(d).name.starts_with("__nullable<")
            })
            .and_then(|syn| self.nullable_payload_struct(syn))
            .is_some_and(|struct_d| self.payload_has_home(struct_d))
    }

    #[must_use]
    pub fn payload_has_home(&self, struct_d: u32) -> bool {
        struct_d != u32::MAX
            && self.stored_ref_targets.contains(&struct_d)
            && !self.on_size_cycle(struct_d)
            && crate::keys::out_of_line_enabled()
            && !crate::env_once!(std::env::var_os("LOFT_NO_PAYLOAD_HOME").is_some())
    }

    /// `@C182`, `@FR-L-OutOfLine` — is a `τ?` slot of struct `d_nr` a LINK WORD wherever it
    /// sits: four bytes naming `τ`'s record, `0` when absent?  A struct on a size cycle, its
    /// `τ?` field already one (`field_is_out_of_line`), and so its `vector<τ?>` element too:
    /// the vector is an `array<τ>` (`Stores` lays every collection of such a struct out by
    /// reference) and the element rides the `Optional` marker, so a writable `-> &τ?` names
    /// a field and an element through the same steps.
    #[must_use]
    pub fn element_is_link_word(&self, d_nr: u32) -> bool {
        d_nr != u32::MAX
            && self.def_type(d_nr) == DefType::Struct
            && !self.def(d_nr).name.starts_with("__")
            && self.on_size_cycle(d_nr)
    }

    /// `@C182`, `@FR-L-OutOfLine` — the store row of a vector element of type `content` that is
    /// a link word ([`Self::element_is_link_word`]): a `child_rec<τ>`, the slot a `τ?` field
    /// is, four bytes naming `τ`'s record, `0` when absent.  `None` for any other element.
    pub fn link_word_row(
        &self,
        content: &Type,
        database: &mut crate::database::Stores,
    ) -> Option<u16> {
        if !content.is_optional() {
            return None;
        }
        let Type::Reference(d, deps) = content.base() else {
            return None;
        };
        if deps.is_pointer_marker() || !self.element_is_link_word(*d) {
            return None;
        }
        let kt = self.def(*d).known_type();
        (kt != u16::MAX).then(|| database.child_rec(kt))
    }

    /// Is `d_nr` a variant of a synthetic `__nullable<τ>` wrapper (its `Some`, whose `payload`
    /// holds `τ` in line)?
    #[must_use]
    pub fn is_nullable_wrapper_variant(&self, d_nr: u32) -> bool {
        if self.def_type(d_nr) != DefType::EnumValue {
            return false;
        }
        let parent = self.def(d_nr).parent;
        parent != u32::MAX && self.def(parent).name.starts_with("__nullable<")
    }

    /// Does field `a_nr` of `d_nr` make its host contain itself — the fields that MUST be out
    /// of line, which [`held_out_of_line`](Self::held_out_of_line) reads to tell a type on a
    /// size cycle from a holder of one.
    #[must_use]
    fn field_closes_cycle(&self, d_nr: u32, a_nr: usize) -> bool {
        if !crate::keys::out_of_line_enabled() || a_nr == usize::MAX {
            return false;
        }
        let attr = &self.def(d_nr).attributes[a_nr];
        if attr.constant {
            return false;
        }
        let target = match attr.typedef.base() {
            Type::Reference(t, deps) if !deps.is_pointer_marker() => *t,
            Type::Enum(t, true, _) => *t,
            _ => return false,
        };
        if !matches!(
            self.def_type(target),
            DefType::Struct | DefType::Enum | DefType::EnumValue
        ) || self.def(target).name.starts_with("__")
        {
            return false;
        }
        let mut seen = std::collections::HashSet::new();
        self.reaches_inline(target, d_nr, &mut seen)
    }

    /// @PLN219 `@FR-F-ParamRef` — is the struct or struct-enum `d_nr` HELD OUT OF LINE
    /// somewhere: does it lie on a size cycle (`@FR-L-OutOfLine`)?  Then some field of its own
    /// is out of line, and every field on the cycle — the one of type `d_nr` among them — is.
    /// A `&` parameter of such a type can be handed an out-of-line field, so it points at a
    /// SLOT CELL ([`crate::keys::SLOT_FIELD_BIT`]).
    #[must_use]
    pub fn held_out_of_line(&self, d_nr: u32) -> bool {
        self.on_size_cycle(d_nr)
    }

    /// Does the struct or struct-enum `d_nr` lie on a size cycle: does a field of its own
    /// close one?  Read from the cycle-closing fields only, so a holder of such a type is not
    /// on the cycle because its field of that type is out of line.
    #[must_use]
    pub(crate) fn on_size_cycle(&self, d_nr: u32) -> bool {
        if d_nr == u32::MAX || !crate::keys::out_of_line_enabled() {
            return false;
        }
        // Asked of every struct at layout (`Data::element_is_link_word`): no allocation.
        let closes = |h: u32| (0..self.attributes(h)).any(|a| self.field_closes_cycle(h, a));
        match self.def_type(d_nr) {
            DefType::Struct | DefType::EnumValue => closes(d_nr),
            DefType::Enum => self
                .children_of(d_nr)
                .filter(|&c| self.def_type(c) == DefType::EnumValue)
                .any(closes),
            _ => false,
        }
    }

    /// @PLN219 — the field address a whole write through slot parameter `var` MOVES from: `Some(X)`
    /// for the value `OpRefFromChildRec(X)` with `X = OpGetField(var, pos, kt)` — a child of the
    /// node the parameter names (`slot = slot.right`), which lies inside the record the write
    /// replaces — read directly.  `None` for
    /// any other value, or under `LOFT_NO_MOVE_CHILD=1`.
    /// `@FR-F-ParamRef`, P3-D3 — the pass-2 construction buffer (`__ref_p2_N`) an owned whole
    /// write through a slot cell takes its record from (`slot = L { v: x }`).  The write gives
    /// that record up — a field cell copies it into the child and releases it, a variable's
    /// cell takes it — so the buffer must not name it after: a loop's next turn would build
    /// its literal by clearing the record the caller now holds.  Both backends store the null
    /// sentinel into the buffer after the write; nothing is tested at run time.
    #[must_use]
    pub fn slot_write_buffer(value: &Value, vars: &crate::variables::Function) -> Option<u16> {
        let tail = match value.unspan() {
            Value::Block(bl) => bl.operators.last()?,
            Value::Insert(ops) => ops.last()?,
            _ => return None,
        };
        match tail.unspan() {
            Value::Var(b) if *b < vars.count() && vars.label(*b).starts_with("__ref_p2_") => {
                Some(*b)
            }
            _ => None,
        }
    }

    #[must_use]
    pub fn slot_self_step(&self, value: &Value, var: u16) -> Option<Value> {
        if std::env::var("LOFT_NO_MOVE_CHILD").is_ok_and(|v| v != "0") {
            return None;
        }
        let Value::Call(rf, a) = value.unspan() else {
            return None;
        };
        if self.def(*rf).name() != "OpRefFromChildRec" {
            return None;
        }
        let x = a.first()?;
        let Value::Call(gf, ga) = x.unspan() else {
            return None;
        };
        (self.def(*gf).name() == "OpGetField"
            && ga.len() == 3
            && matches!(ga[0].unspan(), Value::Var(v) if *v == var)
            && matches!(ga[1].unspan(), Value::Int(_)))
        .then(|| x.clone())
    }

    /// @PLN219 — the slot type a `&` parameter of type `tp` links, as its definition: `Some(d)`
    /// for `&S` / `&S?` with `S` [held out of line](Self::held_out_of_line), the parameters
    /// whose cell may name a field.  `None` for every other type, which pays nothing.
    #[must_use]
    pub fn slot_link_def(&self, tp: &Type) -> Option<u32> {
        let Type::RefVar(inner) = tp.base() else {
            return None;
        };
        self.out_of_line_def(inner)
    }

    /// `@C192`, `@FR-I-Remove` — the one field of the struct `d` that links to its own kind, when
    /// `d` is a LIST node: a struct with exactly one out-of-line field of its own type.  `None` for
    /// a tree (two such fields), a struct-enum, and a struct with none.
    #[must_use]
    pub fn list_link_field(&self, d: u32) -> Option<usize> {
        if d == u32::MAX || !matches!(self.def_type(d), DefType::Struct) {
            return None;
        }
        let mut found = None;
        for a in 0..self.attributes(d) {
            if !self.field_is_out_of_line(d, a) {
                continue;
            }
            let Some(fd) = self.out_of_line_def(&self.attr_type(d, a)) else {
                continue;
            };
            if self.nullable_payload_struct(fd).unwrap_or(fd) != d {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = Some(a);
        }
        found
    }

    /// `@FR-B-OutOfLine`, `@FR-B-RefType-Return` — the definition `d` of an out-of-line struct or
    /// struct-enum named by `tp` (peeling `&` and `?`), or `None` for any other type.
    #[must_use]
    pub fn out_of_line_def(&self, tp: &Type) -> Option<u32> {
        let d = match tp.peel_link().base() {
            Type::Reference(d, deps) if !deps.is_pointer_marker() => *d,
            Type::Enum(d, true, _) => *d,
            _ => return None,
        };
        self.held_out_of_line(d).then_some(d)
    }

    /// `@FR-B-RefType-Return`, `@FR-B-OutOfLine` — borrowed parameter index `p` when `d_nr` is a
    /// `-> &S` / `-> &S?` function whose out-of-line return borrows a `&S` / `&S?` slot parameter
    /// (`slot_link_def == Some(d)`).  Returns `None` when `d_nr` borrows a by-value record (`t.left`,
    /// handled by `returned_ref_ool`) or a collection (`v[0]`).
    #[must_use]
    pub fn slot_place_return_param(&self, d_nr: u32) -> Option<usize> {
        if (d_nr as usize) >= self.definitions.len() {
            return None;
        }
        let def = self.def(d_nr);
        if !def.returned_ref {
            return None;
        }
        let d = self.out_of_line_def(def.returned())?;
        if def.returned_ref_param != u16::MAX {
            let p = def.returned_ref_param as usize;
            return def
                .attributes
                .get(p)
                .filter(|a| self.slot_link_def(&a.typedef) == Some(d))
                .map(|_| p);
        }
        let place_params: Vec<(usize, &Attribute)> = def
            .attributes
            .iter()
            .enumerate()
            .filter(|(_, a)| {
                !a.hidden
                    && !a.label().starts_with("__")
                    && matches!(
                        a.typedef.base(),
                        Type::RefVar(_)
                            | Type::Reference(_, _)
                            | Type::Enum(_, true, _)
                            | Type::Vector(_, _)
                            | Type::Sorted(_, _, _)
                            | Type::Hash(_, _, _)
                            | Type::Index(_, _, _)
                            | Type::Radix(_, _, _)
                            | Type::Trie(_, _, _)
                    )
            })
            .collect();
        (!place_params.is_empty()
            && place_params
                .iter()
                .all(|(_, a)| self.slot_link_def(&a.typedef) == Some(d)))
        .then(|| place_params[0].0)
    }

    /// `@FR-B-RefType-Return`, `@FR-B-OutOfLine` — true when `d_nr` returns an out-of-line slot
    /// cell value (`DbRef` carrying `SLOT_FIELD_BIT` for fields / absent exits, raw `*slot` for a
    /// depth-0 caller variable).
    #[must_use]
    pub fn is_slot_place_return(&self, d_nr: u32) -> bool {
        self.slot_place_return_param(d_nr).is_some()
    }

    /// Does a type reachable from `from` through inline edges (embedded fields, tuple members,
    /// enum variants) still carry a field naming an unresolved type — a forward stub?  While it
    /// does, which of those fields are out of line (`@FR-L-OutOfLine`) is not decided.
    #[must_use]
    pub fn inline_graph_unresolved(&self, from: u32) -> bool {
        let mut seen = std::collections::HashSet::new();
        let mut work = vec![from];
        while let Some(d) = work.pop() {
            if !seen.insert(d) {
                continue;
            }
            match self.def_type(d) {
                DefType::Enum => work.extend(
                    self.children_of(d)
                        .filter(|&c| self.def_type(c) == DefType::EnumValue),
                ),
                DefType::Struct | DefType::EnumValue => {
                    let mut children = Vec::new();
                    for a_nr in 0..self.attributes(d) {
                        if self.def(d).attributes[a_nr].constant {
                            continue;
                        }
                        let tp = self.attr_type(d, a_nr);
                        if self.names_unresolved(&tp) {
                            return true;
                        }
                        Self::inline_field_defs(&tp, &mut children);
                    }
                    work.extend(children);
                }
                _ => {}
            }
        }
        false
    }

    /// `@FR-T-Recursive` — does every `from` hold a `goal`: is there a path from `from` to `goal`
    /// through non-null struct fields alone?  A nullable field or an enum on the way can end
    /// the recursion, so it is no such path; this is what makes a struct recursing through it
    /// a type with no finite value.
    #[must_use]
    pub fn reaches_through_present_fields(&self, from: u32, goal: u32) -> bool {
        let mut seen = std::collections::HashSet::new();
        let mut work = vec![from];
        while let Some(d) = work.pop() {
            if d == goal {
                return true;
            }
            if !seen.insert(d) || self.def_type(d) != DefType::Struct {
                continue;
            }
            for a_nr in 0..self.attributes(d) {
                if self.def(d).attributes[a_nr].constant {
                    continue;
                }
                let tp = self.attr_type(d, a_nr);
                // A NULLABLE field can end the recursion, so it is no present path.
                if matches!(tp, Type::Optional(_)) {
                    continue;
                }
                if let Type::Reference(t, deps) = tp.base()
                    && !deps.is_pointer_marker()
                {
                    work.push(*t);
                }
            }
        }
        false
    }

    /// Does definition `from` hold `goal` in its own bytes, through embedded fields, tuple
    /// members and enum variants (the edges [`inline_field_defs`](Self::inline_field_defs)
    /// names)?  The plain graph, with no field taken out of line: what
    /// [`field_is_out_of_line`](Self::field_is_out_of_line) asks is whether inline layout
    /// would be possible, so it must not depend on its own answer.
    fn reaches_inline(
        &self,
        from: u32,
        goal: u32,
        seen: &mut std::collections::HashSet<u32>,
    ) -> bool {
        if from == goal {
            return true;
        }
        if !seen.insert(from) {
            return false;
        }
        match self.def_type(from) {
            DefType::Enum => self
                .children_of(from)
                .filter(|&c| self.def_type(c) == DefType::EnumValue)
                .any(|c| self.reaches_inline(c, goal, seen)),
            DefType::Struct | DefType::EnumValue => {
                let mut children = Vec::new();
                for a_nr in 0..self.attributes(from) {
                    if self.def(from).attributes[a_nr].constant {
                        continue;
                    }
                    children.clear();
                    Self::inline_field_defs(&self.attr_type(from, a_nr), &mut children);
                    if children.iter().any(|&c| self.reaches_inline(c, goal, seen)) {
                        return true;
                    }
                }
                false
            }
            _ => false,
        }
    }

    /// Check if struct `d_nr` contains itself as a value type (not reference)
    /// field, directly or through other structs.  (Moved from `typedef.rs` —
    /// pass-2: a walk over `Data`'s definition graph lives with `Data`.)
    ///
    /// The edge question is [`inline_field_defs`](Self::inline_field_defs) — read it for
    /// which field shapes continue a cycle.  A cycle this walk misses is not a missing
    /// message: the type has no finite size, so the record builder fails downstream with
    /// `type layout: … field 'next' has no position (u16::MAX)` (an embedded `Row?`) or a
    /// `u16` overflow in the offset accumulator (a tuple member), neither of which names
    /// the cure.
    pub fn has_value_cycle(
        &self,
        d_nr: u32,
        visiting: &mut std::collections::HashSet<u32>,
    ) -> bool {
        if !visiting.insert(d_nr) {
            return true; // Already visiting this type — cycle found.
        }
        let cyclic = self.reaches_itself_inline(d_nr, visiting);
        visiting.remove(&d_nr);
        cyclic
    }

    /// The body of [`has_value_cycle`](Self::has_value_cycle), split off so the `visiting`
    /// set is inserted and removed at exactly one place each and an early return cannot
    /// leave the walk marked as in progress.
    fn reaches_itself_inline(
        &self,
        d_nr: u32,
        visiting: &mut std::collections::HashSet<u32>,
    ) -> bool {
        // An enum's variants are its CHILDREN, not its attributes, and each carries its own
        // payload fields — the same shape `owns_droppable_walk` walks for the same reason.
        if self.def_type(d_nr) == DefType::Enum {
            return self
                .children_of(d_nr)
                .filter(|&c| self.def_type(c) == DefType::EnumValue)
                .any(|c| self.has_value_cycle(c, visiting));
        }
        let mut children = Vec::new();
        for a_nr in 0..self.attributes(d_nr) {
            // An out-of-line field is a 4-byte record number (`@FR-L-OutOfLine`): it ends the
            // size cycle as a collection handle does.
            if self.field_is_out_of_line(d_nr, a_nr) {
                continue;
            }
            children.clear();
            Self::inline_field_defs(&self.attr_type(d_nr, a_nr), &mut children);
            for child_nr in &children {
                if matches!(
                    self.def_type(*child_nr),
                    DefType::Struct | DefType::Enum | DefType::EnumValue
                ) && self.has_value_cycle(*child_nr, visiting)
                {
                    return true;
                }
            }
        }
        false
    }

    /**
    Write the type on an attribute of a definition.
    # Panics
    When the type was already set before.
    */
    pub fn set_attr_type(&mut self, d_nr: u32, a_nr: usize, tp: Type) {
        assert!(
            a_nr != usize::MAX && self.attr_type(d_nr, a_nr).is_unknown(),
            "Cannot set attribute type {}.{} twice was {} to {}",
            self.def(d_nr).name,
            self.attr_name(d_nr, a_nr),
            self.attr_type(d_nr, a_nr).name(self),
            tp.name(self)
        );
        self.definitions[d_nr as usize].attributes[a_nr].typedef = tp;
    }

    /// #682 — downgrade a closure-record capture attribute from the ADOPTING
    /// share marker ([`Deps::share_sentinel`]) to the BORROWED one, once scope
    /// analysis has settled who really owns the captured store.
    ///
    /// Separate from [`Data::set_attr_type`] (which refuses to overwrite a type
    /// that is already set) because this rewrites only the dep MARKER of an
    /// already-typed `Reference` attribute.  The storage shape — 12 bytes,
    /// align 4 — is the same either way, which is what makes rewriting it after
    /// the record has been laid out safe: no position, size or alignment moves,
    /// only the cascade's free decision.
    pub fn mark_capture_borrowed(&mut self, record: u32, a_nr: usize) {
        if let Type::Reference(_, deps) =
            &mut self.definitions[record as usize].attributes[a_nr].typedef
        {
            *deps = Deps::borrowed_share_sentinel();
        }
    }

    /// #687 — retype a closure-record capture attribute whose storage the parent's
    /// pass-1 body end has just settled.
    ///
    /// Separate from [`Data::set_attr_type`] (which refuses to overwrite a set type)
    /// because the lambda's own epilogue has to write SOMETHING before the parent's
    /// body finishes, and only the body end knows whether the captured binding ended
    /// up with its own indirection.  Safe to run there: the record's db layout is
    /// built by `fill_all` at the end of the pass, after this.
    pub fn retype_capture_attr(&mut self, record: u32, a_nr: usize, tp: Type) {
        self.definitions[record as usize].attributes[a_nr].typedef = tp;
    }

    #[must_use]
    pub fn attr_value(&self, d_nr: u32, a_nr: usize) -> Value {
        self.def(d_nr).attributes[a_nr].value.clone()
    }

    /// `@FR-D-Enum` — the variant enum `e` defaults to, as its number among the enum's
    /// variants: the first one that has a default, which for an enum without payloads is its
    /// first.  `None` when no variant has one: each holds a value without a default, or
    /// another value of the enum in every variant.
    ///
    /// Every reader asks here: `e?`, a field a constructor or a text leaves out, and through
    /// the type's row ([`crate::database::Type::default_tag`]) the run time.
    #[must_use]
    pub fn default_variant(&self, e: u32) -> Option<usize> {
        self.variant_by_default(e, false)
    }

    /// [`Self::default_variant`] as the run time can build it, for a field a text leaves out and
    /// a value a load fills.  A computed `= expr` is part of construction and the store layer has
    /// no evaluator, so such a field takes its type's default there; where that would lead back
    /// to the enum, the variant is passed over.
    #[must_use]
    pub fn stored_default_variant(&self, e: u32) -> Option<usize> {
        self.variant_by_default(e, true)
    }

    fn variant_by_default(&self, e: u32, stored: bool) -> Option<usize> {
        if !matches!(self.def(e).returned().base(), Type::Enum(_, true, _)) {
            return self.is_variant(e, 0).then_some(0);
        }
        // The common answer without the walk: a first variant that holds no record and no enum.
        let first = self.def(e).attributes().first().map(|a| a.name.as_str());
        let first = first.map_or(u32::MAX, |name| self.variant_of(e, name));
        if first != u32::MAX
            && self
                .default_parts(first, stored)
                .is_some_and(|p| p.is_empty())
        {
            return Some(0);
        }
        self.default_choices(e, stored)
            .get(&e)
            .copied()
            .filter(|v| self.is_variant(e, *v))
    }

    /// The variant each enum a value of enum `e` can hold defaults to, as a number past the last
    /// for one that has none.  Every enum starts at its first variant, and each whose choice
    /// leads back to itself, or to a type without a default, goes to its next, all at once —
    /// so an enum's default is one and the same whichever type is asked first.
    fn default_choices(&self, e: u32, stored: bool) -> std::collections::BTreeMap<u32, usize> {
        let mut choice = std::collections::BTreeMap::new();
        let mut met = std::collections::BTreeSet::new();
        let mut todo = vec![e];
        while let Some(d) = todo.pop() {
            if !met.insert(d) {
                continue;
            }
            if self.def_type(d) == DefType::Enum {
                choice.insert(d, 0);
                todo.extend(
                    self.children_of(d)
                        .filter(|v| self.def_type(*v) == DefType::EnumValue),
                );
            } else {
                todo.extend(self.default_parts(d, stored).unwrap_or_default());
            }
        }
        loop {
            let stuck: Vec<u32> = choice
                .keys()
                .copied()
                .filter(|d| self.default_stuck(*d, &choice, stored))
                .collect();
            if stuck.is_empty() {
                return choice;
            }
            for d in stuck {
                *choice.entry(d).or_default() += 1;
            }
        }
    }

    /// Does the variant `choice` gives enum `e` lead back to `e`, or to a type without a default?
    fn default_stuck(
        &self,
        e: u32,
        choice: &std::collections::BTreeMap<u32, usize>,
        stored: bool,
    ) -> bool {
        // The record of the chosen variant: `None` past the last variant, `u32::MAX` for a
        // variant without one.
        let chosen = |d: u32| {
            let v = choice[&d];
            self.is_variant(d, v)
                .then(|| self.variant_of(d, &self.attr_name(d, v)))
        };
        let Some(first) = chosen(e) else {
            return false;
        };
        let mut met = std::collections::BTreeSet::new();
        let mut todo = vec![first];
        while let Some(d) = todo.pop() {
            if d == e {
                return true;
            }
            if d == u32::MAX || !met.insert(d) {
                continue;
            }
            let next = if choice.contains_key(&d) {
                chosen(d).map(|v| vec![v])
            } else {
                self.default_parts(d, stored)
            };
            match next {
                Some(parts) => todo.extend(parts),
                None => return true,
            }
        }
        false
    }

    /// The records and enums whose defaults the default of record `d` is made of: those of the
    /// fields that may not be null and declare no value.  `None` when a field has no default at
    /// all (`@FR-D-NoRef`).  With `stored`, a field whose declared value is computed counts too.
    fn default_parts(&self, d: u32, stored: bool) -> Option<Vec<u32>> {
        let mut parts = Vec::new();
        for (a, at) in self.def(d).attributes().iter().enumerate() {
            let own = at.value != Value::Null || at.constant || at.hidden;
            let computed =
                stored && !at.constant && !at.hidden && self.constant_default(&at.value).is_none();
            if own && !computed {
                continue;
            }
            if !self.default_parts_of(&self.attr_type(d, a), &mut parts) && !own {
                return None;
            }
        }
        Some(parts)
    }

    /// The literal a declared default `value` is, and whether it is negated; `None` for one that
    /// is computed, or absent.
    #[must_use]
    pub fn constant_default<'a>(&'a self, value: &'a Value) -> Option<(&'a Value, bool)> {
        match value.unspan() {
            Value::Enum(0, _) => None,
            v @ (Value::Int(_)
            | Value::Long(_)
            | Value::Enum(..)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Single(_)
            | Value::Text(_)
            // A function that captures nothing.
            | Value::FnRef(_, u16::MAX, _)) => Some((v, false)),
            // `= -1` is a literal to the reader and a NEGATION of one to the parser
            // (`OpMinSingleInt(1)`), so a negative default folded to nothing and the cast
            // wrote the type's zero where the literal wrote `-1`.  A negated numeric literal
            // is a constant; a negation of anything else stays computed.
            Value::Call(d_nr, args)
                if args.len() == 1
                    && matches!(
                        self.def(*d_nr).name.as_str(),
                        "OpMinSingleInt" | "OpMinSingleFloat" | "OpMinSingleSingle"
                    ) =>
            {
                self.constant_default(&args[0]).map(|(v, neg)| (v, !neg))
            }
            // `= 'z'`: a character literal is its code, converted.
            Value::Call(d_nr, args)
                if args.len() == 1 && self.def(*d_nr).name == "OpConvCharacterFromInt" =>
            {
                self.constant_default(&args[0])
            }
            // A default lowered into a function of its own, because the enum is declared further
            // down or the field narrows it (`u8? = 3`), is as constant as its body.
            Value::Call(d_nr, _) if self.def(*d_nr).label().starts_with("n___dflt_") => {
                let body = self
                    .bodies_elsewhere
                    .get(d_nr)
                    .map_or(self.def(*d_nr).code(), |(code, _)| code);
                self.constant_default(body)
            }
            // A struct enum's unit variant, built as a record: the tag it is given.
            Value::Block(b) if b.name == "EnumUnitLit" => {
                b.operators.iter().find_map(|op| match op.unspan() {
                    Value::Call(d_nr, args) if self.def(*d_nr).name == "OpSetEnum" => {
                        self.constant_default(args.last()?)
                    }
                    _ => None,
                })
            }
            // A function's body: what it answers, when nothing comes before that but the
            // clearing of its locals.
            Value::Block(b) if b.name == "block" => {
                let (last, before) = b.operators.split_last()?;
                before
                    .iter()
                    .all(|op| matches!(op.unspan(), Value::Set(_, v) if **v == Value::Null))
                    .then(|| self.constant_default(last))
                    .flatten()
            }
            Value::Return(v) => self.constant_default(v),
            _ => None,
        }
    }

    /// [`Self::default_parts`] of one field's type, added to `parts`; false for a type without
    /// a default.
    fn default_parts_of(&self, tp: &Type, parts: &mut Vec<u32>) -> bool {
        match tp {
            // `@FR-D-Opt` — null, whatever the type under the `?` holds.
            Type::Optional(_) => {}
            Type::Enum(e, _, _) if !self.def(*e).name.starts_with("__") => parts.push(*e),
            Type::Reference(_, deps) if deps.is_pointer_marker() => return false,
            Type::Reference(d, _)
                if matches!(self.def_type(*d), DefType::Struct | DefType::EnumValue) =>
            {
                parts.push(*d);
            }
            Type::Tuple(elems) => return elems.iter().all(|t| self.default_parts_of(t, parts)),
            _ => {}
        }
        true
    }

    /// loft#2079, `@FR-D-Enum` / `@FR-N-Cast` — can a text parse into `tp` leave a field
    /// without a value?  A parse fills an omitted field with its default, so a type a parse
    /// reaches that has none — a record with a field of an enum that has no default and
    /// declares no `= <variant>`, at any depth: an inline record, a nullable record that may be
    /// present, a collection's element, a struct-enum variant's payload — answers the reason
    /// (`has_default`'s), and the asserting forms (`text as T`, `T.parse(…)`) are refused for it.
    #[must_use]
    pub fn parse_unfillable(&self, tp: &Type) -> Option<String> {
        let mut seen = std::collections::HashSet::new();
        self.parse_unfillable_in(tp, &mut seen)
    }

    fn parse_unfillable_in(
        &self,
        tp: &Type,
        seen: &mut std::collections::HashSet<u32>,
    ) -> Option<String> {
        match tp.base() {
            Type::Vector(e, _) => self.parse_unfillable_in(e, seen),
            Type::Hash(d, _, _)
            | Type::Sorted(d, _, _)
            | Type::Index(d, _, _)
            | Type::Radix(d, _, _)
            | Type::Trie(d, _, _) => {
                self.parse_unfillable_in(&Type::Reference(*d, Deps::none()), seen)
            }
            Type::Reference(d, deps)
                if !deps.is_pointer_marker()
                    && matches!(self.def_type(*d), DefType::Struct | DefType::EnumValue) =>
            {
                if !seen.insert(*d) {
                    return None;
                }
                let rec = self.def(*d).name().to_string();
                (0..self.attributes(*d)).find_map(|a| {
                    let at = &self.def(*d).attributes()[a];
                    let ftp = self.attr_type(*d, a);
                    if at.value != Value::Null || at.constant || at.hidden {
                        return None;
                    }
                    if holds_bare_function(&ftp) {
                        let fname = self.attr_name(*d, a);
                        let tn = ftp.source_name(self);
                        return Some(format!(
                            "record `{rec}` has no default: field `{fname}: {tn}` is a function \
                             with no default — add `{fname}: {tn} = <function>`"
                        ));
                    }
                    // A field of an enum that has no default, with no `= <variant>` of its own.
                    if !matches!(ftp, Type::Optional(_))
                        && let Type::Enum(e, _, _) = ftp.base()
                        && !self.def(*e).name.starts_with("__")
                        && self.stored_default_variant(*e).is_none()
                    {
                        let fname = self.attr_name(*d, a);
                        let tn = ftp.name(self);
                        return Some(format!(
                            "record `{rec}` has no default: field `{fname}: {tn}` is an enum \
                             with no default — add `{fname}: {tn} = <variant>`, or make \
                             it `{tn}?` (defaults null)"
                        ));
                    }
                    self.parse_unfillable_in(&ftp, seen)
                })
            }
            Type::Enum(d, true, _) => {
                if self.def(*d).name == "JsonValue" || !seen.insert(*d) {
                    return None;
                }
                let d = *d;
                (0..self.definitions.len() as u32)
                    .filter(|v| {
                        self.def_type(*v) == DefType::EnumValue && self.def(*v).parent() == d
                    })
                    .find_map(|v| self.parse_unfillable_in(&Type::Reference(v, Deps::none()), seen))
            }
            _ => None,
        }
    }

    /// `@FR-D-Function` — field `a` of `d_nr`, of type `tp` and without a default of its own, holds
    /// no function: that one has to be named.
    fn needs_no_function(&self, d_nr: u32, a: usize, tp: &Type) -> std::result::Result<(), String> {
        if !holds_bare_function(tp) {
            return Ok(());
        }
        let rec = self.def(d_nr).name();
        let fname = self.attr_name(d_nr, a);
        let tn = tp.source_name(self);
        Err(format!(
            "record `{rec}` has no default: field `{fname}: {tn}` is a function with no default — \
             add `{fname}: {tn} = <function>`"
        ))
    }

    /// @PLN116 — does `tp` have a well-defined default value?  This is the single
    /// predicate that the `x?` default-fallback operator and every other reader of a default
    /// consult — there must be exactly one notion of "T's default".
    ///
    /// `Ok(())` when a default exists; `Err(reason)` names the first field / reason a
    /// record has none, ready to drop into the compile error.  Scalars, text,
    /// collections, nullables (`null`), tuples of defaulted elements, and fn-refs all have a
    /// default.  A **bare reference / non-null pointer** has none.  An **enum** has the one
    /// [`Self::default_variant`] names.  A **record** has one iff every field declares
    /// `= expr`, is nullable, or its own type has a default — recursively.  Cycles
    /// self-resolve: value-recursion is illegal (infinite size), an enum's comes to its end in
    /// `default_variant`, and ref-recursion bottoms out at a reference, which has no default.
    ///
    /// Enforces @FR-D-NoRef — a bare reference has NO default, because a language whose
    /// storage is non-null by default has no "the null pointer" to hand back.
    ///
    /// The refusal twin of [`crate::data::to_default`], which builds the value once this
    /// says one exists.
    ///
    /// # Errors
    /// Returns `Err(reason)` — a message naming the culprit field/type — when `tp`
    /// has no well-defined default (a bare reference, or a record with a non-null
    /// field whose type has none).
    /// The side condition of @FR-N-Default: `e?` discharges `τ?` with the type's OWN default,
    /// and only a type that has one may be discharged that way.
    pub fn has_default(&self, tp: &Type) -> std::result::Result<(), String> {
        match tp {
            Type::Integer(_)
            | Type::Float
            | Type::Single
            | Type::Boolean
            | Type::Character
            | Type::Text(_)
            | Type::Vector(_, _)
            | Type::Hash(_, _, _)
            | Type::Sorted(_, _, _)
            | Type::Index(_, _, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _)
            | Type::Optional(_)
            | Type::Null
            | Type::Function(..) => Ok(()),
            Type::Enum(e, _, _) => {
                if self.def(*e).name.starts_with("__") || self.default_variant(*e).is_some() {
                    return Ok(());
                }
                Err(format!(
                    "enum `{}` has no default: every variant holds a value without one",
                    self.def(*e).name()
                ))
            }
            Type::Tuple(elems) => {
                for e in elems {
                    self.has_default(e)?;
                }
                Ok(())
            }
            Type::Reference(d_nr, deps) => {
                // A shared POINTER field (`&T`, the u16::MAX share marker) is a bare
                // reference — it has no default value of its own.
                if deps.is_pointer_marker() {
                    return Err(format!(
                        "a `&{}` reference has no default",
                        self.def(*d_nr).name()
                    ));
                }
                // A struct-enum VARIANT is a record like a struct and defaults the same way,
                // `(D-Rec)` over its payload fields (its discriminant attribute carries its own
                // value); other non-struct refs default fine.
                if !matches!(self.def_type(*d_nr), DefType::Struct | DefType::EnumValue) {
                    return Ok(());
                }
                let rec = self.def(*d_nr).name().to_string();
                for a in 0..self.attributes(*d_nr) {
                    let at = &self.def(*d_nr).attributes()[a];
                    let ftp = self.attr_type(*d_nr, a);
                    // An explicit `= expr` default, a const-default / hidden field, and a
                    // computed (routine) field all supply their own value.
                    if at.value != Value::Null
                        || at.constant
                        || at.hidden
                        || matches!(ftp, Type::Routine(_))
                    {
                        continue;
                    }
                    self.needs_no_function(*d_nr, a, &ftp)?;
                    // A bare enum's `nullable` flag is only the artifact that its 0 IS its null,
                    // so it does not make the field nullable — only an `Optional`-typed one
                    // (below) is.  The synthetic `__nullable<…>` enum (a nullable struct field's
                    // inline rep) is handled as a real nullable.
                    if let Type::Enum(e, _, _) = &ftp
                        && !self.def(*e).name.starts_with("__")
                    {
                        if self.default_variant(*e).is_some() {
                            continue;
                        }
                        let fname = self.attr_name(*d_nr, a);
                        let tn = ftp.name(self);
                        return Err(format!(
                            "record `{rec}` has no default: field `{fname}: {tn}` is an enum with \
                             no default — add `{fname}: {tn} = <variant>`, or make it \
                             `{tn}?` (defaults null)"
                        ));
                    }
                    // A genuinely nullable field defaults to `null`.  `@FR-D-NoRef` — a
                    // `reference<T>` POINTER field keeps `nullable` set whatever it is spelled
                    // (#328's layout), so its flag says nothing: only `reference<T>?` defaults
                    // to null, and a bare one has no default.
                    let pointer =
                        matches!(ftp.base(), Type::Reference(_, deps) if deps.is_pointer_marker());
                    if (at.nullable && !pointer) || matches!(ftp, Type::Optional(_)) {
                        continue;
                    }
                    if pointer {
                        let fname = self.attr_name(*d_nr, a);
                        let tn = self
                            .def(match ftp.base() {
                                Type::Reference(t, _) => *t,
                                _ => *d_nr,
                            })
                            .name()
                            .to_string();
                        return Err(format!(
                            "record `{rec}` has no default: field `{fname}: reference<{tn}>` is a \
                             pointer with no default — make it `reference<{tn}>?` (defaults null)"
                        ));
                    }
                    if self.has_default(&ftp).is_err() {
                        let fname = self.attr_name(*d_nr, a);
                        let tn = ftp.name(self);
                        return Err(format!(
                            "record `{rec}` has no default: field `{fname}: {tn}` has none — add \
                             `{fname}: {tn} = <expr>`, make it `{tn}?` (defaults null), or give \
                             `{tn}` a default"
                        ));
                    }
                }
                Ok(())
            }
            _ => Err(format!("`{}` has no default", tp.name(self))),
        }
    }

    /**
    Write the default value of an attribute in a definition.
    # Panics
    When the value was already set before.
    */
    pub fn set_attr_value(&mut self, d_nr: u32, a_nr: usize, val: Value) {
        self.definitions[d_nr as usize].attributes[a_nr].value = val;
    }

    #[must_use]
    pub fn attr_check(&self, d_nr: u32, a_nr: u16) -> Value {
        self.def(d_nr).attributes[a_nr as usize].check.clone()
    }

    /**
    Write the check value of an attribute in a definition.
    # Panics
    When the value was already set before.
    */
    pub fn set_attr_check(&mut self, d_nr: u32, a_nr: usize, check: Value) {
        assert_eq!(
            self.def(d_nr).attributes[a_nr].value,
            Value::Null,
            "Cannot set attribute value twice"
        );
        self.definitions[d_nr as usize].attributes[a_nr].check = check;
    }

    /// @PLN167 C3 — is `arg`, handed to a `&text` parameter, the STORE kind of a text link: a
    /// place in a record (`OpGetField`, `OpGetVector`, `OpVarRef` of a store-kind link) rather
    /// than a text variable (`OpCreateStack`, or a stack link or parameter passed as a `Var`)?
    /// The one test, asked where a call picks its instance and where a backend dispatches one.
    #[must_use]
    pub fn is_store_text_arg(&self, arg: &Value) -> bool {
        match arg.unspan() {
            Value::Call(g, args) => {
                let def = self.def(*g);
                if def.returned_ref
                    && matches!(
                        def.returned.base(),
                        Type::RefVar(inner) if matches!(inner.base(), Type::Text(_))
                    )
                {
                    // @FR-B-RefType-Return — a `-> &text` call returns a store text place unless
                    // it forwards a stack-kind `&text` parameter.
                    let p = if def.returned_ref_param == u16::MAX {
                        def.attributes
                            .iter()
                            .position(|a| {
                                matches!(
                                    a.typedef.base(),
                                    Type::RefVar(inner) if matches!(inner.base(), Type::Text(_))
                                )
                            })
                            .unwrap_or(usize::MAX)
                    } else {
                        def.returned_ref_param as usize
                    };
                    if let Some(attr) = def.attributes.get(p)
                        && matches!(
                            attr.typedef.base(),
                            Type::RefVar(inner) if matches!(inner.base(), Type::Text(_))
                        )
                    {
                        if def
                            .variables
                            .arguments()
                            .get(p)
                            .is_some_and(|&v| def.variables.is_store_text_link(v))
                        {
                            return true;
                        }
                        return args.get(p).is_some_and(|a| self.is_store_text_arg(a));
                    }
                    return true;
                }
                def.name() != "OpCreateStack"
                    && matches!(def.returned.base(), Type::Reference(_, _))
            }
            _ => false,
        }
    }

    /// The positions among `params` where a `&text` parameter is handed the store kind, as a
    /// bit mask (bit `i` for parameter `i`); `0` when every text link is the stack kind.
    #[must_use]
    pub fn store_text_mask(&self, params: &[Type], args: &[Value]) -> u64 {
        let mut mask = 0u64;
        for (i, (p, a)) in params.iter().zip(args).enumerate() {
            if i < 64
                && matches!(p.base(), Type::RefVar(inner) if matches!(inner.base(), Type::Text(_)))
                && self.is_store_text_arg(a)
            {
                mask |= 1 << i;
            }
        }
        mask
    }

    /// The store instance of function `d` for `mask`, or `u32::MAX` when none was minted.  An
    /// instance is keyed `<key>@st<mask>` under `d`'s own source (`parser/store_text.rs`), and a
    /// lambda's as the made name it is, which is what [`Self::rebuild_indices`] files it under.
    #[must_use]
    pub fn store_text_instance(&self, d: u32, mask: u64) -> u32 {
        let def = self.def(d);
        let name = format!("{}@st{mask}", def.name);
        self.def_names
            .get(&made_key(&name, def.made), def.source)
            .unwrap_or(u32::MAX)
    }

    /// A definition's name as the AUTHOR wrote it, for a diagnostic to say out loud.
    ///
    /// Storage names are mangled — a free function is `n_<name>` and a method is
    /// `t_<LEN><Type>_<name>` — and a message that prints one names a symbol that appears
    /// in no source file. `Too many parameters for t_5Thing_go` was the filed shape, and
    /// two fixtures in the suite record it as a defect in its own right
    /// (`tests/lib/dupmethod_a/…`, `tests/scripts/850-…`).
    ///
    /// Answers `Type.name` for a method so the receiver stays visible — a bare `go` would
    /// be ambiguous exactly where these messages fire, between two packages or two
    /// arities. Anything it cannot parse comes back unchanged: this decides how a name is
    /// SHOWN and must never lose one.
    #[must_use]
    pub fn user_facing_name(&self, d_nr: u32) -> String {
        let name = self.def(d_nr).name();
        if let Some(rest) = name.strip_prefix("n_") {
            // A store instance (`n_grow@st1`, @PLN167 C3) is the author's `grow`.
            return rest.split('@').next().unwrap_or(rest).to_string();
        }
        match Self::split_key(name) {
            Some(key) if key.kind == KeyKind::Method && !key.rest.is_empty() => {
                let rest = key.rest.split('@').next().unwrap_or(key.rest);
                format!("{}.{rest}", key.spelling)
            }
            // An instance is the generic its author wrote (`i_7integer_n_gen` is `gen`).
            Some(key) if key.kind == KeyKind::Instance && !key.rest.is_empty() => {
                let rest = key.rest.split('@').next().unwrap_or(key.rest);
                let template = self.def_nr(rest);
                if template == u32::MAX {
                    rest.strip_prefix("n_").unwrap_or(rest).to_string()
                } else {
                    self.user_facing_name(template)
                }
            }
            _ => name.to_string(),
        }
    }

    #[must_use]
    pub fn attr_nullable(&self, d_nr: u32, a_nr: usize) -> bool {
        if a_nr == usize::MAX {
            return false;
        }
        self.definitions[d_nr as usize].attributes[a_nr].nullable
    }

    pub fn set_attr_nullable(&mut self, d_nr: u32, a_nr: usize, nullable: bool) {
        self.definitions[d_nr as usize].attributes[a_nr].nullable = nullable;
    }

    /// The definition key [`Self::add_fn`] registers a function under.
    ///
    /// A METHOD — one whose first parameter is named `self` or `both` — is keyed by its
    /// RECEIVER as well as its name (`t_<LEN><Type>_<name>`), so two types may each carry
    /// a `scale`; everything else is `n_<name>`.  `None` only when the receiver's type is
    /// unknown, which `add_fn` diagnoses.
    ///
    /// A caller that has to FIND a definition `add_fn` made must ask here rather than
    /// spell `n_<name>` itself.  A default value lowered into a function of its own takes
    /// the earlier parameters it reads, so a default inside a method may be a method too
    /// — and looking for the plain key missed it, leaving the pass-1 body (which could
    /// not resolve a name declared later in the file) to reach codegen unrepaired
    /// (loft#1086).
    /// The type definition a method's RECEIVER names — what the method is a method OF —
    /// whatever spelling declares it.  `u32::MAX` when the definition takes no receiver.
    ///
    /// Nullability is not part of that name.  `fn_key` keys `t_<τ>_m` and `t_<τ?>_m` apart so
    /// the two are distinct OVERLOADS (@PLN25), and `find_fn` reaches the `τ?` one from a
    /// dense receiver when no dense one is declared — so the methods of `τ` and the methods
    /// of `τ?` are ONE set, and every site that enumerates it must see both spellings
    /// (@FR-F-Recv).  The variant dispatcher is that enumeration: asked bare, a
    /// `fn area(self: Square?)` was no implementation of `Square` at all, so the arm was
    /// never emitted and a dispatch on that variant answered another variant's bytes.
    #[must_use]
    pub fn receiver_def_nr(&self, d_nr: u32) -> u32 {
        match self
            .def(d_nr)
            .attributes()
            .first()
            .map(|a| a.typedef.peel_link())
        {
            Some(Type::Reference(nr, _)) => *nr,
            _ => u32::MAX,
        }
    }

    /// The key spelling of one TYPE: its def's name, `?`-suffixed for a nullable one — what
    /// a definition's parameter contributes to its key, and what a call's argument is matched
    /// against.  `None` for a type with no def to name (a `Function`).
    #[must_use]
    pub(crate) fn type_spelling(&self, tp: &Type) -> Option<String> {
        let tn = self.type_def_nr(tp);
        (tn != u32::MAX).then(|| Self::sig_type_name(&self.key_type_name(tn), tp))
    }

    /// The one answer to *"which type is this, for a key or a rank?"* — [`Self::identity_spelling`],
    /// or with `LOFT_NO_ELEMENT_KEY=1` the erasing [`Self::type_spelling`] (@PLN165 B1).  `None`
    /// only in the erasing form, for a type with no def to name.
    #[must_use]
    pub(crate) fn key_identity(&self, tp: &Type) -> Option<String> {
        if crate::keys::element_key_enabled() {
            Some(self.identity_spelling(tp))
        } else {
            self.type_spelling(tp)
        }
    }

    /// Every DECLARED parameter's spelling joined with `#` — the FULL spelling a definition
    /// is keyed by when its name has several (`Disp-Key`, @PLN162).  `#` is the separator
    /// [`Self::bound_stub_name`] already relies on: no identifier can contain it, and the
    /// native emitter flattens it.  Hidden parameters (a return buffer) are not part of a
    /// signature and are skipped.  Each type is its [`Self::key_identity`], so
    /// `vector<integer>` and `vector<text>` are two keys, as `u8` and `u16` are (@PLN165 B1);
    /// `None` only under `LOFT_NO_ELEMENT_KEY=1`, for a parameter with no spelling.
    #[must_use]
    pub(crate) fn full_spelling<'a>(
        &self,
        params: impl Iterator<Item = &'a Type>,
    ) -> Option<String> {
        let params: Vec<&Type> = params.collect();
        // @PLN165 B2 — a TEMPLATE's parameters are keyed up to renaming its variables: each is
        // written as its position among the variables in order of first appearance, with its
        // bound set (`$0:Ordered`), so `f<T>(v: vector<T>)` and `f<U>(v: vector<U>)` are one key
        // — the redefinition they are — while `f<T: A>` and `f<T: B>` are two.
        let mut vars: Vec<(u32, String)> = Vec::new();
        for tp in &params {
            tp.any_node(&mut |t| {
                if let Type::Reference(d, _) = t.base()
                    && (*d as usize) < self.definitions.len()
                    && self.is_type_var_placeholder(*d)
                    && !vars.iter().any(|(v, _)| v == d)
                {
                    let bounds = self.type_var_bound_keys.get(d).cloned().unwrap_or_default();
                    let label = if bounds.is_empty() {
                        format!("${}", vars.len())
                    } else {
                        format!("${}:{bounds}", vars.len())
                    };
                    vars.push((*d, label));
                }
                false
            });
        }
        let mut parts = Vec::new();
        for tp in params {
            if vars.is_empty() {
                parts.push(self.key_identity(tp)?);
            } else {
                parts.push(self.identity_with_vars(tp, &vars));
            }
        }
        Some(parts.join("#"))
    }

    /// Does the author's overload set of `name` own its dispatch over the enum `e_nr`, so that
    /// @F20 synthesises no enum-level dispatcher for it (@PLN162)?  It does when the set
    /// carries a definition RECEIVING the enum (`hit(e: Entity, …)`, dense or `Entity?`) —
    /// `Disp-Fallback`'s most general type, the author's to write — or a FREE definition
    /// (keyed `f_…`), which is no method and gets no `x.f(…)` spelling; a dispatcher
    /// synthesised beside either would be the same signature twice, or a method spelling for
    /// a name that has none.  And it does when the set dispatches PAST its receiver
    /// ([`Self::dispatches_past_receiver`]).  A `self`/`both` set with none of these keeps
    /// @F20's runtime dispatch.
    #[must_use]
    pub fn overload_set_owns_dispatch(&self, name: &str, e_nr: u32) -> bool {
        let routines = self.overload_routines(name);
        routines.iter().any(|&r| {
            self.def(r).name.starts_with("f_")
                || self
                    .visible_params(r)
                    .first()
                    .is_some_and(|t| matches!(t.base(), Type::Enum(e, _, _) if *e == e_nr))
        }) || self.dispatches_past_receiver(name, e_nr)
    }

    /// Does the overload set of `name` hold two definitions on ONE variant of `e_nr` that
    /// differ in a later parameter (`hits(self: Circle, b: Circle)` beside `hits(self: Circle,
    /// b: Rect)`)?  Such a set dispatches past its receiver, which @F20's one-arm-per-variant
    /// dispatcher cannot say: it kept one definition per variant, took the later parameters
    /// from those, and bound the method spelling to the result — so `a.hits(b)` was refused
    /// on argument 2 while `hits(a, b)` dispatched, and a declaration order that kept arms
    /// with different later parameters refused the whole set (@FR-F-Recv).  The
    /// `self: V` / `self: V?` pair is ONE definition per variant for this question, and so is
    /// a pair differing only in a later parameter's nullability, so neither is compared.
    #[must_use]
    pub fn dispatches_past_receiver(&self, name: &str, e_nr: u32) -> bool {
        let mut seen: Vec<(u32, Option<String>)> = Vec::new();
        for r in self.overload_routines(name) {
            let params = self.visible_params(r);
            let Some(Type::Reference(v, _)) = params.first().map(|t| t.base()) else {
                continue;
            };
            if self.def(*v).def_type != DefType::EnumValue || self.def(*v).parent != e_nr {
                continue;
            }
            let rest = self.full_spelling(params[1..].iter().map(|t| t.base()));
            if seen.iter().any(|(sv, sr)| sv == v && *sr != rest) {
                return true;
            }
            seen.push((*v, rest));
        }
        false
    }

    /// The definitions of `name`'s overload set — the routines its bare `Dynamic` dispatcher
    /// carries — or none when the name is no set.
    pub(crate) fn overload_routines(&self, name: &str) -> Vec<u32> {
        self.set_members(self.def_nr(name))
    }

    /// The members of overload set `main`; none when it is no set.
    fn set_members(&self, main: u32) -> Vec<u32> {
        if main == u32::MAX || self.def(main).def_type != DefType::Dynamic {
            return Vec::new();
        }
        self.def(main)
            .attributes
            .iter()
            .filter_map(|a| match a.typedef.base() {
                Type::Routine(r) => Some(*r),
                _ => None,
            })
            .collect()
    }

    /// The parameter types a caller writes for `d_nr` — its hidden buffers left out.
    /// `@FR-Disp-Hint` — does the call `name(receiver, …)` (either spelling) reach an overload set
    /// in which SEVERAL members take `receiver`?  Then no single definition may steer how the
    /// arguments parse: an untyped `|x|` lambda, or a literal needing a width, would be typed by
    /// whichever member is asked — the first declared — and the call would then select that
    /// member because of the type the hint gave it.  A set whose members take DIFFERENT receivers
    /// keeps the receiver's own member as its hint: the receiver is typed before the arguments
    /// are read (`F-Recv`), so it already names one definition.
    #[must_use]
    pub fn receiver_shared_in_set(&self, name: &str, receiver: &Type) -> bool {
        let source = self.receiver_overload_source(name, receiver);
        let main = self.source_nr(source, name);
        if main == u32::MAX || self.def(main).def_type != DefType::Dynamic {
            return false;
        }
        let receiver = match receiver.base() {
            Type::RefVar(inner) => inner.base().clone(),
            other => other.clone(),
        };
        self.def(main)
            .attributes
            .iter()
            .filter_map(|a| match a.typedef.base() {
                Type::Routine(r) => Some(*r),
                _ => None,
            })
            .filter(|&r| {
                self.visible_params(r)
                    .first()
                    .is_some_and(|p| self.param_fits(&receiver, p))
            })
            .count()
            > 1
    }

    pub(crate) fn visible_params(&self, d_nr: u32) -> Vec<&Type> {
        self.def(d_nr)
            .attributes
            .iter()
            .filter(|p| !p.hidden)
            .map(|p| &p.typedef)
            .collect()
    }

    /// The full spelling of a registered definition's declared parameters.
    #[must_use]
    fn def_full_spelling(&self, d_nr: u32) -> Option<String> {
        self.full_spelling(
            self.def(d_nr)
                .attributes
                .iter()
                .filter(|a| !a.hidden)
                .map(|a| &a.typedef),
        )
    }

    /// `Disp-Key` (@PLN162): make `fn_name` an OVERLOAD SET — the bare `Dynamic` dispatcher
    /// exists, the way a `both` name always registers one, and carries `incumbent` as an
    /// attribute labelled by its spelling.  A free incumbent is re-keyed from `n_<name>` to
    /// its full spelling, so the name offers no parse hint (`Disp-Hint`) and the sites that
    /// read `n_<name>` as THE definition find none, exactly as they do for a `both` name.
    /// The `self`/`both` METHODS named `fn_name` that source `source` declares, on any
    /// receiver — what a free generic of the name joins in one overload set (@PLN165 B4).
    fn methods_named(&self, fn_name: &str, source: u16) -> Vec<u32> {
        (0..self.definitions.len() as u32)
            .filter(|&d| {
                let def = &self.definitions[d as usize];
                def.source == source
                    && matches!(def.def_type, DefType::Function | DefType::Generic)
                    && def
                        .attributes
                        .first()
                        .is_some_and(|a| a.name == "self" || a.name == "both")
                    && Self::split_key(&def.name)
                        .is_some_and(|k| k.kind == KeyKind::Method && k.rest == fn_name)
                    && !Self::is_bound_stub_name(&def.name)
            })
            .collect()
    }

    pub(crate) fn admit_overload_set(&mut self, lexer: &mut Lexer, fn_name: &str, incumbent: u32) {
        let mut main = self.def_nr(fn_name);
        if main == u32::MAX {
            main = self.add_def(fn_name, lexer.pos(), DefType::Dynamic);
        }
        let carried = self
            .def(main)
            .attributes
            .iter()
            .any(|a| matches!(a.typedef.base(), Type::Routine(r) if *r == incumbent));
        if carried {
            return;
        }
        let label = if self.def(incumbent).name.starts_with("t_") {
            // A method keeps its `t_<sig0>_<name>` key; its label is that receiver spelling —
            // unless it was moved to its FULL spelling to make room for a receiver-only
            // overload (loft#1811), whose label the receiver spelling then is.
            let receiver = self
                .def(incumbent)
                .attributes
                .first()
                .and_then(|a| self.type_spelling(&a.typedef))
                .unwrap_or_default();
            if self.def(incumbent).name == Self::mangle_method(&receiver, fn_name) {
                receiver
            } else {
                self.def_full_spelling(incumbent).unwrap_or(receiver)
            }
        } else {
            let Some(full) = self.def_full_spelling(incumbent) else {
                return;
            };
            let old = self.def(incumbent).name.clone();
            let src = self.def(incumbent).source;
            let new = Self::mangle_free_overload(&full, fn_name);
            self.def_names.remove(&old, src);
            self.def_names.insert(&new, src, incumbent);
            self.definitions[incumbent as usize].name = new;
            full
        };
        let a_nr = self.add_attribute(lexer, main, &label, Type::Routine(incumbent));
        self.definitions[main as usize].attributes[a_nr].mutable = false;
        self.definitions[main as usize].attributes[a_nr].constant = true;
    }

    /// Rename the label `member` carries in `fn_name`'s overload set to `label` — nothing when
    /// it is no member yet (loft#1811).
    fn relabel_overload(&mut self, fn_name: &str, member: u32, label: &str) {
        let main = self.def_nr(fn_name);
        if main == u32::MAX || self.def(main).def_type != DefType::Dynamic {
            return;
        }
        let Some(a_nr) = self
            .def(main)
            .attributes
            .iter()
            .position(|a| matches!(a.typedef.base(), Type::Routine(r) if *r == member))
        else {
            return;
        };
        let old = self.def(main).attributes[a_nr].name.clone();
        let def = &mut self.definitions[main as usize];
        def.attr_names.remove(&old);
        def.attr_names.insert(label.to_string(), a_nr);
        def.attributes[a_nr].name = label.to_string();
    }

    /// The refusal of a definition whose name `winner` already holds.  A program's function
    /// under a standard-library FREE function's name (`n_…`) says so — that name is reserved for
    /// the standard library, whatever the parameters — rather than reading as a duplicate of the
    /// program's own.  Every other collision keeps naming where the first definition is
    /// (loft#863), a standard-library METHOD set among them: @C95 refuses a free function there
    /// only for the method's own first-parameter type, so "reserved whatever the parameters"
    /// would be false for it.
    fn redefinition_text(&self, lexer: &Lexer, winner: u32, fn_name: &str) -> String {
        // An operator's key reads as its form (`@FR-Op-Name`).
        let name = Self::form_of_key(fn_name.strip_prefix("n_").unwrap_or(fn_name));
        let at = &self.def(winner).position;
        // …and an operator function the stdlib keeps under its own `Op…` name (`OpNot`).
        if (self.def(winner).name.starts_with("n_") || self.def(winner).is_operator())
            && crate::file_access::is_stdlib_source(at.file.as_str())
            && !crate::file_access::is_stdlib_source(lexer.pos().file.as_str())
        {
            format!(
                "`{name}` is a standard-library function, and its name is reserved for it: a program cannot define its own `{name}` (the standard library's is at {at}); choose another name"
            )
        } else {
            format!("Cannot redefine '{name}' (already defined at {at})")
        }
    }

    /// One overload as a reader sees it, `name(τ₁, τ₂)` over its declared parameters — the
    /// ONE rendering both call spellings' diagnostics use.
    #[must_use]
    pub fn overload_signature(&self, fn_name: &str, r: u32) -> String {
        let params: Vec<String> = self
            .def(r)
            .attributes
            .iter()
            .filter(|p| !p.hidden)
            .map(|p| p.typedef.source_name(self))
            .collect();
        // A TEMPLATE member (@PLN165 B3) is named with its header, the way its author wrote
        // it — `show<T: Named>(T)` — so a refusal naming it says which definition it means.
        let mut vars: Vec<String> = Vec::new();
        if self.def_type(r) == DefType::Generic {
            for p in self.def(r).attributes.iter().filter(|p| !p.hidden) {
                p.typedef.any_node(&mut |t| {
                    if let Type::Reference(d, _) = t.base()
                        && (*d as usize) < self.definitions.len()
                        && self.is_type_var_placeholder(*d)
                    {
                        let spelled = Self::type_var_spelling(self.def(*d).name());
                        let bounds = self.type_var_bound_keys.get(d).cloned().unwrap_or_default();
                        let label = if bounds.is_empty() {
                            spelled.to_string()
                        } else {
                            format!("{spelled}: {}", bounds.replace('+', " + "))
                        };
                        if !vars.contains(&label) {
                            vars.push(label);
                        }
                    }
                    false
                });
            }
        }
        if vars.is_empty() {
            format!("{fn_name}({})", params.join(", "))
        } else {
            format!("{fn_name}<{}>({})", vars.join(", "), params.join(", "))
        }
    }

    #[must_use]
    pub fn fn_key(&self, fn_name: &str, arguments: &[Argument]) -> Option<String> {
        let is_self = !arguments.is_empty() && arguments[0].name == "self";
        let is_both = !arguments.is_empty() && arguments[0].name == "both";
        if !is_self && !is_both {
            return Some(format!("n_{fn_name}"));
        }
        let type_nr = self.referent_def_nr(&arguments[0].typedef);
        if type_nr == u32::MAX {
            return None;
        }
        // @PLN25 — the signature key is NULLABILITY-AWARE: a `τ?` receiver/`both`
        // param appends `?` so `min(τ)` and `min(τ?)` are DISTINCT overloads. The
        // `type_def_nr` peel still governs LAYOUT (Optional shares the base's
        // storage); this only distinguishes the def KEY. Gate-OFF no `Optional`
        // exists, so the name is the base — byte-identical.
        // NOT routed through `bound_stub_name` for a holder receiver, though the two spellings
        // then differ: `Self` is itself marked a bound holder, so every interface method
        // declaration would be renamed and no interface would resolve at all (measured — a
        // one-method `Sizable` answered garbage and the stdlib's `sum<T: Addable>` panicked).
        // A DECLARATION keyed here is a concrete function; only the stubs a BOUND mints are
        // keyed per signature (`formal/interfaces.md` `(G-Iface)`).
        let sig = Self::sig_type_name(&self.key_type_name(type_nr), &arguments[0].typedef);
        Some(Self::mangle_method(&sig, fn_name))
    }

    /// The marker that separates a bound HOLDER's method namespace from a concrete type's
    /// (loft#1153).  `#` cannot occur in a loft identifier, so no user type can produce it, and
    /// `opt::names::rust_fn_ident` maps it before any name is emitted.
    const HOLDER_MARK: &'static str = "#g";

    /// The largest parameter count (receiver included) a bound-method stub is probed for.
    /// `find_fn` has no arity to offer, so it sweeps this range; the `param-count` advice
    /// already calls eight REQUIRED parameters too many, so a bound method beyond it is not a
    /// shape the language encourages.
    pub(crate) const MAX_BOUND_ARITY: usize = 9;

    /// The ONE spelling of a method's definition key: `t_<LEN><spelling>_<method>`, `LEN` the
    /// length of `spelling` (`CODE.md` § naming).  `spelling` is whatever keys the receiver — a
    /// type's name, `Name?` for a nullable receiver ([`Self::sig_type_name`]), `Name#<arity>`
    /// for a bound holder's stub ([`Self::bound_stub_name`]) — and every site that mints or
    /// seeks such a key spells it here, so a key minted under one spelling is sought under the
    /// same one.  @PLN162 `Disp-Key` widens what the spelling carries; this is where it changes.
    /// Two PREFIX builders stay apart on purpose, because they enumerate a type's keys rather
    /// than name one: the `t_4Self_` scan in `parser/mod.rs` and the REPL's completion prefix.
    #[must_use]
    pub fn mangle_method(spelling: &str, method: &str) -> String {
        Self::assert_spelling_decodes(spelling);
        format!("t_{}{}_{method}", spelling.len(), spelling)
    }

    /// What [`Self::split_key`] relies on to find where `LEN` ends: the length-counted part
    /// never begins with a digit.  A real `assert!`, because `debug_assert!` is compiled out of
    /// this crate — a spelling that broke it would decode to the wrong name in silence.
    fn assert_spelling_decodes(spelling: &str) {
        assert!(
            !spelling.starts_with(|c: char| c.is_ascii_digit()),
            "a definition key's spelling may not begin with a digit: {spelling:?}"
        );
    }

    /// The ONE decoder of a length-counted definition key (@FR-G-Key) — `t_<LEN><spelling>_<rest>` (a
    /// method), `f_<LEN><spelling>_<rest>` (a free member of an overload set) or
    /// `i_<LEN><spelling>_<rest>` (an instance of a generic) — and the inverse of
    /// [`Self::mangle_method`], [`Self::mangle_free_overload`] and [`Self::mangle_instance`].  `LEN` is read as
    /// EVERY leading digit, so a spelling of 100 characters or more decodes like a short one.
    /// `None` for a key of any other shape (`n_…`, an operator, a type), for a `LEN` that runs
    /// past the key, and for a spelling not followed by the `_` separator.
    #[must_use]
    pub fn split_key(name: &str) -> Option<KeyParts<'_>> {
        let (kind, body) = if let Some(body) = name.strip_prefix("t_") {
            (KeyKind::Method, body)
        } else if let Some(body) = name.strip_prefix("i_") {
            (KeyKind::Instance, body)
        } else {
            (KeyKind::FreeOverload, name.strip_prefix("f_")?)
        };
        let digits = body.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let len: usize = body[..digits].parse().ok()?;
        let after = &body[digits..];
        let spelling = after.get(..len)?;
        let rest = after.get(len..)?.strip_prefix('_')?;
        Some(KeyParts {
            kind,
            spelling,
            rest,
        })
    }

    /// The key of a FREE definition that belongs to an overload set (`Disp-Key`, @PLN162):
    /// `f_<LEN><full spelling>_<name>`.  Its own prefix, because `t_` MEANS "a method" to every
    /// reader of a key — the method-receiver hint, the method-path guard, the borrowed-view
    /// rule — and a free overload is not one: it has no receiver and no `x.f(…)` spelling.
    #[must_use]
    pub fn mangle_free_overload(spelling: &str, name: &str) -> String {
        Self::assert_spelling_decodes(spelling);
        format!("f_{}{}_{name}", spelling.len(), spelling)
    }

    /// The key of an INSTANCE of a generic (`D-Key`, @PLN165, @FR-G-Key): `i_<LEN><spelling>_<template>`,
    /// `spelling` every bound type's [`Self::identity_spelling`] joined with `#` in the order the
    /// template's variables first appear, `template` the template's own key.  Its own kind,
    /// because an instance is not a method on its first bound type — keyed as one
    /// (`t_3Cat_count_of`), it took a real method `count_of` on `Cat` for itself — and the
    /// template's key in it keeps two templates of one name from sharing an instance.  The key
    /// keeps its readable characters; the native emitter makes it an identifier.
    #[must_use]
    pub fn mangle_instance(spelling: &str, template: &str) -> String {
        Self::assert_spelling_decodes(spelling);
        format!("i_{}{}_{template}", spelling.len(), spelling)
    }

    /// What distinguishes one binding of a type variable from another in an instance's key.
    ///
    /// A collection keeps its element (a `vector`'s type def is the bare `vector`, which
    /// erases it); an integer keeps its range and a forced width (every
    /// `Integer(_)` resolves to the one `integer` def); any other type
    /// is its def's name.  `(C-Int)` admits a widening for CONVERSION, which is why this is not
    /// the conversion predicate: identity is exactly what one instance per distinct
    /// instantiation (`@FR-G-Mono`) is keyed by.
    #[must_use]
    pub fn identity_spelling(&self, tp: &Type) -> String {
        if !crate::keys::element_key_enabled() {
            return self.identity_spelling_erasing(tp);
        }
        // @PLN165 B1 — the whole type, all the way down: a width inside a vector, the `?`
        // of a nullable binding (`Pt` and `Pt?` are two instantiations), a function type's
        // signature (its type DEF is the `i32` its value is stored as, so a function type
        // shared a key with `i32`).
        let rec = |t: &Type| self.identity_spelling(t);
        match tp {
            Type::Integer(spec) => {
                // schema-key — the width is part of which type this is.
                let named = tp.name(self);
                match spec.forced_size {
                    Some(n) => format!("{named}s{n}"),
                    None => named,
                }
            }
            Type::Optional(inner) => format!("{}?", rec(inner)),
            Type::Rewritten(inner) => rec(inner),
            Type::RefVar(inner) => format!("&{}", rec(inner)),
            Type::Vector(elm, _) if !matches!(elm.base(), Type::Unknown(_)) => {
                format!("vector<{}>", rec(elm))
            }
            Type::Iterator(elm, _, keeps) => format!("iterator<{}{}>", rec(elm), keeps.render()),
            // A tuple is spelled `__tuple<…>` from its MEMBERS, boxed or not, whether or not
            // its synthetic struct is registered yet: read off the registry, a key spelled
            // `(integer, text)` before the struct existed and `__tuple<…>` after, and one type
            // minted two instances (@PLN165 D11).  Each member by its own identity, as any
            // other former's: by the registry's member NAMES, `(ma::Fill, integer)` and
            // `(mb::Fill, integer)` were one key.
            Type::Tuple(elems) => Self::tuple_identity(elems.iter().map(rec)),
            Type::Reference(t, _) if self.def(*t).name.starts_with("__tuple<") => {
                Self::tuple_identity(self.def(*t).attributes.iter().map(|a| rec(&a.typedef)))
            }
            // A keyed collection names its element by the element's identity, its keys as the
            // schema key does.
            Type::Sorted(e, key, _) => format!("sorted<{},{key:?}>", self.declared_identity(*e)),
            Type::Hash(e, key, _) => format!("hash<{},{key:?}>", self.declared_identity(*e)),
            Type::Index(e, key, _) => format!("index<{},{key:?}>", self.declared_identity(*e)),
            Type::Radix(e, key, _) => format!("spatial<{},{key:?}>", self.declared_identity(*e)),
            Type::Trie(e, key, _) => format!("trie<{}[{key}]>", self.declared_identity(*e)),
            Type::Function(params, ret, _, consts) => {
                let p: Vec<String> = params
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        if consts.is(i) {
                            format!("const {}", rec(t))
                        } else {
                            rec(t)
                        }
                    })
                    .collect();
                let amp = if consts.ret_ref() { "&" } else { "" };
                let c_pre = if consts.ret_const() { "const " } else { "" };
                let r_inner = if consts.ret_ref()
                    && let Type::RefVar(inner) = ret.base()
                {
                    rec(inner)
                } else {
                    rec(ret)
                };
                format!("fn({}) -> {c_pre}{amp}{r_inner}", p.join(", "))
            }
            _ => self.identity_spelling_erasing(tp),
        }
    }

    /// [`Self::identity_spelling`] with each of a template's type variables written as its
    /// label in `vars` (`$0:Ordered`) — a template's key up to renaming (@PLN165 B2).
    fn identity_with_vars(&self, tp: &Type, vars: &[(u32, String)]) -> String {
        let rec = |t: &Type| self.identity_with_vars(t, vars);
        match tp {
            Type::Reference(d, _) | Type::Enum(d, _, _) => {
                if let Some((_, label)) = vars.iter().find(|(v, _)| v == d) {
                    return label.clone();
                }
                self.identity_spelling(tp)
            }
            Type::Optional(inner) => format!("{}?", rec(inner)),
            Type::Rewritten(inner) => rec(inner),
            Type::RefVar(inner) => format!("&{}", rec(inner)),
            Type::Vector(elm, _) if !matches!(elm.base(), Type::Unknown(_)) => {
                format!("vector<{}>", rec(elm))
            }
            Type::Iterator(elm, _, keeps) => format!("iterator<{}{}>", rec(elm), keeps.render()),
            Type::Tuple(elems) => {
                format!("({})", elems.iter().map(rec).collect::<Vec<_>>().join(", "))
            }
            Type::Function(params, ret, _, consts) => {
                let amp = if consts.ret_ref() { "&" } else { "" };
                let c_pre = if consts.ret_const() { "const " } else { "" };
                let r_inner = if consts.ret_ref()
                    && let Type::RefVar(inner) = ret.base()
                {
                    rec(inner)
                } else {
                    rec(ret)
                };
                format!(
                    "fn({}) -> {c_pre}{amp}{r_inner}",
                    params.iter().map(rec).collect::<Vec<_>>().join(", "),
                )
            }
            _ => self.identity_spelling(tp),
        }
    }

    /// A tuple's identity, boxed or not: `__tuple<…>` over its members' identities.
    fn tuple_identity(members: impl Iterator<Item = String>) -> String {
        format!("__tuple<{}>", members.collect::<Vec<_>>().join(","))
    }

    /// The identity spelling before @PLN165 B1 — an instance's key as A5 minted it, which
    /// erased a `τ?`'s nullability and a function type's signature.  `LOFT_NO_ELEMENT_KEY=1`.
    fn identity_spelling_erasing(&self, tp: &Type) -> String {
        if is_collection(tp.base()) {
            tp.name(self) // schema-key — the instance's identity; @FR-G-Mono wants the element
        } else if let Type::Integer(spec) = tp.base() {
            // schema-key — a forced WIDTH is part of which instance this is.
            let named = tp.name(self);
            match spec.forced_size {
                Some(n) => format!("{named}s{n}"),
                None => named,
            }
        } else {
            let nr = self.type_def_nr(tp);
            if nr == u32::MAX {
                tp.name(self)
            } else {
                self.declared_identity(nr)
            }
        }
    }

    /// Definition `nr` as an instance key names it (`@FR-G-Key`: each bound type by its full
    /// identity, and one key per template): the bare name for the standard library's and the
    /// program's own, `<library>::<name>` for a library's.  A name is unique only within its
    /// source — two libraries may each declare a `Fill`, or a private `pick<T>` —
    /// and the instance lookup is program-wide, so a bare name let the second module's call
    /// reach the first module's instance: refused as "expected vector<Fill>, got vector<Fill>"
    /// at a type, and answered by the other module's body at a template.  The label is the
    /// source's program-independent name ([`Self::source_label`]), the one `lib_ids::fn_key`
    /// keys a library artifact by, so an instance is named alike in every program that loads
    /// the library.  A name spelled from other types (`__tuple<…>`, a generic type's instance,
    /// a type variable's `T#4`) is minted by whichever source named it first, so its source is
    /// no part of its identity, and it stays bare — as `lib_ids::TypeNames` keys it.
    #[must_use]
    pub fn declared_identity(&self, nr: u32) -> String {
        let def = self.def(nr);
        let name = def.name();
        if matches!(def.source, STD_SOURCE | MAIN_SOURCE) || name.contains(['<', '#']) {
            name.to_string()
        } else {
            format!("{}::{name}", self.source_label(def.source))
        }
    }

    /// The internal name of a BOUND-METHOD STUB for `holder` — a generic's type variable, or an
    /// interface's associated type.
    ///
    /// Deliberately NOT `t_<LEN><holder>_<method>`, which is a CONCRETE type's method spelling.
    /// A type variable and a struct of the same name mangle identically under that scheme and
    /// share one namespace, so a bound declaring a method as common as `to_text` or `op ==`
    /// took that method away from every struct spelling the variable's name: the struct's own
    /// declaration was refused as a redefinition, and a value of it resolved to the stub.
    ///
    /// The marker AND the arity sit INSIDE the length-counted portion, so the
    /// `t_<LEN><Type>_<method>` readers (`api_surface::method_name`, the `OpIndex` refusal,
    /// `re_resolve_call`'s name extraction) still split it correctly and read the METHOD name
    /// unchanged.  Putting the arity after the method instead was measured and is wrong: nine
    /// sites strip `t_` and take what follows the first underscore, so the monomorphiser looked
    /// for a concrete `sizer#1`, found nothing, and a one-method `Sizable` answered garbage
    /// while the stdlib's `sum<T: Addable>` panicked.  The arity is part of the KEY and never
    /// part of the NAME.
    ///
    /// The key carries the ARITY because `formal/interfaces.md` `(G-Iface)` calls an interface
    /// a set of SIGNATURES, and a name is not a signature.  `-` desugars to `OpMin` at both
    /// arities, so a name-only key let a bound set hold only one of unary negation and binary
    /// subtraction — no built-in bound could offer `a - b`, and an interface declaring both was
    /// refused (`D-gen-4`).  It is the SAME pair `has_bound_for_method` compares at
    /// the use site, and the visible count on both sides: a stub carries hidden parameters (a
    /// return buffer) that an interface method does not, so the raw counts disagree by design
    /// (loft#1299).
    ///
    /// ⚠ One home, because several sites construct or look this up, and a stub minted under one
    /// spelling and sought under another is not an error — it is silently unresolvable, which
    /// reads as *"the bound does not supply that method."*  That is why the arity goes in the
    /// KEY rather than into a second lookup: a caller that forgot to pass it would not fail.
    #[must_use]
    pub fn bound_stub_name(holder: &str, method: &str, arity: usize) -> String {
        let h = format!("{holder}{}{arity}", Self::HOLDER_MARK);
        Self::mangle_method(&h, method)
    }

    /// Is `name` a bound-method stub ([`Self::bound_stub_name`]) for `method` at `arity`, of
    /// any holder?
    #[must_use]
    pub fn is_bound_stub_for(name: &str, method: &str, arity: usize) -> bool {
        // Compared piece by piece: this is asked of every two-operand call a monomorph's
        // body makes, and a `format!` per call is what the front end's allocation pin counts.
        name.starts_with("t_")
            && name
                .strip_suffix(method)
                .and_then(|r| r.strip_suffix('_'))
                .and_then(|r| r.strip_suffix(char::from_digit(arity as u32, 10)?))
                .is_some_and(|r| r.ends_with(Self::HOLDER_MARK))
    }

    /// Prefix of a compiler-synthesised generic default-method template (`@FR-G-Default`):
    /// `n___iface_dflt_<LEN><Interface>_<arity>_<method>`.  Lives in `definitions` as an
    /// ordinary `DefType::Generic` over `Self#N: Interface` so no serialized `Definition`
    /// field or IR-store schema change is needed.
    pub const IFACE_DEFAULT_PREFIX: &'static str = "n___iface_dflt_";

    #[must_use]
    pub fn iface_default_fn_name(iface_name: &str, arity: usize, method: &str) -> String {
        format!(
            "{}{}{iface_name}_{arity}_{method}",
            Self::IFACE_DEFAULT_PREFIX,
            iface_name.len()
        )
    }

    /// Parse `n___iface_dflt_<LEN><Interface>_<arity>_<method>` into `(iface_name, arity, method)`.
    #[must_use]
    pub fn parse_iface_default_fn(name: &str) -> Option<(&str, usize, &str)> {
        let rest = name.strip_prefix(Self::IFACE_DEFAULT_PREFIX)?;
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let iface_len: usize = rest[..digits].parse().ok()?;
        let after_len = rest.get(digits..)?;
        let iface_name = after_len.get(..iface_len)?;
        let after_iface = after_len.get(iface_len..)?.strip_prefix('_')?;
        let (arity_str, method) = after_iface.split_once('_')?;
        let arity: usize = arity_str.parse().ok()?;
        Some((iface_name, arity, method))
    }

    /// `@FR-G-Default` — the synthesised `DefType::Generic` default body for interface member
    /// stub `child_nr` (`__iface_<d_nr>#<arity>_<method>`), or `u32::MAX` when bodyless.
    #[must_use]
    pub fn interface_default_fn(&self, child_nr: u32) -> u32 {
        if (child_nr as usize) >= self.definitions.len() {
            return u32::MAX;
        }
        let iface_nr = self.def(child_nr).parent;
        if (iface_nr as usize) >= self.definitions.len()
            || self.def_type(iface_nr) != DefType::Interface
        {
            return u32::MAX;
        }
        let Some(rest) = self.def(child_nr).name().strip_prefix("__iface_") else {
            return u32::MAX;
        };
        let Some((_, after_hash)) = rest.split_once('#') else {
            return u32::MAX;
        };
        let Some((arity_s, method)) = after_hash.split_once('_') else {
            return u32::MAX;
        };
        let Ok(arity) = arity_s.parse::<usize>() else {
            return u32::MAX;
        };
        // C23-R7 — the default's template is the compiler's: filed under its made key.
        let key = made_key(
            &Self::iface_default_fn_name(self.def(iface_nr).name(), arity, method),
            true,
        )
        .into_owned();
        let src = self.def(iface_nr).source;
        let d = self.source_nr(src, &key);
        if d == u32::MAX {
            self.any_source_nr(&key)
        } else {
            d
        }
    }

    /// `@FR-G-Default` — the default-method template backing bound stub `stub_nr`
    /// (`t_<LEN><holder>#g<arity>_<method>`), or `u32::MAX` when no bound supplies a default.
    #[must_use]
    pub fn bound_stub_default_fn(&self, stub_nr: u32) -> u32 {
        if (stub_nr as usize) >= self.definitions.len()
            || !Self::is_bound_stub_name(self.def(stub_nr).name())
        {
            return u32::MAX;
        }
        let Some(first) = self.def(stub_nr).attributes.first() else {
            return u32::MAX;
        };
        let holder_nr = self.type_def_nr(first.typedef.base());
        if holder_nr == u32::MAX || (holder_nr as usize) >= self.definitions.len() {
            return u32::MAX;
        }
        let Some(k) =
            Self::split_key(self.def(stub_nr).name()).filter(|k| k.kind == KeyKind::Method)
        else {
            return u32::MAX;
        };
        let method = k.rest;
        let arity = self
            .def(stub_nr)
            .attributes
            .iter()
            .filter(|a| !a.hidden)
            .count();
        let expanded = self.expand_interface_bounds(&self.def(holder_nr).bounds);
        for &iface_nr in &expanded {
            if expanded.iter().any(|&other| {
                other != iface_nr && self.interface_extends(other, iface_nr) && {
                    let other_key = format!("__iface_{other}#{arity}_{method}");
                    let oc = match self.source_nr(self.def(other).source, &other_key) {
                        u32::MAX => self.any_source_nr(&other_key),
                        found => found,
                    };
                    oc != u32::MAX && self.interface_default_fn(oc) != u32::MAX
                }
            }) {
                continue;
            }
            let stub_key = format!("__iface_{iface_nr}#{arity}_{method}");
            let child_nr = match self.source_nr(self.def(iface_nr).source, &stub_key) {
                u32::MAX => self.any_source_nr(&stub_key),
                found => found,
            };
            if child_nr != u32::MAX {
                let dflt = self.interface_default_fn(child_nr);
                if dflt != u32::MAX {
                    return dflt;
                }
            }
        }
        u32::MAX
    }

    /// `@FR-G-Iface` — transitive closure of interface bounds `roots` (each interface visited
    /// before its superinterfaces, deduplicated and cycle-safe).
    #[must_use]
    pub fn expand_interface_bounds(&self, roots: &[u32]) -> Vec<u32> {
        let mut out: Vec<u32> = Vec::new();
        fn visit(data: &Data, iface_nr: u32, out: &mut Vec<u32>) {
            if (iface_nr as usize) >= data.definitions.len()
                || data.def_type(iface_nr) != DefType::Interface
                || out.contains(&iface_nr)
            {
                return;
            }
            out.push(iface_nr);
            for &sup in &data.definitions[iface_nr as usize].bounds {
                visit(data, sup, out);
            }
        }
        for &r in roots {
            visit(self, r, &mut out);
        }
        out
    }

    /// True when interface `sub` transitively extends `target` (`sub != target`).
    #[must_use]
    pub fn interface_extends(&self, sub: u32, target: u32) -> bool {
        sub != target && self.expand_interface_bounds(&[sub]).contains(&target)
    }

    /// `@FR-G-Default` × `@C98` — every default-method template for `method_name` whose owning
    /// `interface` is visible at the call site.  Under bare `use lib;`, `lib`'s interfaces are
    /// not bound in the caller's scope, so their default methods do not hijack unqualified calls.
    #[must_use]
    pub fn visible_iface_defaults(
        &self,
        call_source: u16,
        own_only: bool,
        method_name: &str,
    ) -> Vec<u32> {
        let caller_src = if own_only && call_source != u16::MAX {
            call_source
        } else {
            self.source
        };
        let mut out = Vec::new();
        for &d_nr in &self.iface_default_defs {
            let def = &self.definitions[d_nr as usize];
            if def.def_type != DefType::Generic {
                continue;
            }
            let Some((iface_name, _, m_name)) = Self::parse_iface_default_fn(&def.name) else {
                continue;
            };
            if m_name != method_name {
                continue;
            }
            let iface_nr = self.source_nr(def.source, iface_name);
            if iface_nr == u32::MAX || self.def_type(iface_nr) != DefType::Interface {
                continue;
            }
            let visible = if own_only {
                def.source == caller_src
                    && (self.def(iface_nr).pub_visible || self.source == caller_src)
            } else {
                def.source == caller_src
                    || def.source == STD_SOURCE
                    || self.def_names.get(iface_name, caller_src) == Some(iface_nr)
                    || self
                        .ambiguous
                        .get(&(iface_name.to_string(), caller_src))
                        .is_some_and(|v| v.contains(&iface_nr))
                    || self.applied.iter().any(|imp| {
                        imp.into_source == caller_src
                            && imp.lib_source == def.source
                            && imp
                                .name
                                .as_ref()
                                .is_some_and(|(orig, _)| orig == iface_name)
                    })
            };
            if visible {
                out.push(d_nr);
            }
        }
        out
    }

    /// Is `name` taken by a definition in ANY source?
    ///
    /// [`Self::def_nr`] answers for the CURRENT source plus the stdlib, which is the right
    /// question when resolving a name the source wrote.  It is the wrong one when MINTING an
    /// internal name that has to be unique program-wide: a second type-variable placeholder
    /// is registered as a store structure under `__typevar_<name>`, and that registry has no
    /// source in its key — so two libraries each picking the first name their own source had
    /// free registered the same structure twice and aborted the compiler.
    #[must_use]
    pub fn name_taken_anywhere(&self, name: &str) -> bool {
        self.def_names.contains_name(name)
    }

    /// Does some generic header declare a type variable spelled `spelling`?  An undefined
    /// type of that spelling is then a variable named outside its header, and its message
    /// says so (`Parser::type_var_out_of_scope`).
    #[must_use]
    pub fn is_type_var_spelling(&self, spelling: &str) -> bool {
        self.type_var_bound_keys.keys().any(|d| {
            (*d as usize) < self.definitions.len()
                && Self::type_var_spelling(self.definitions[*d as usize].name()) == spelling
        })
    }

    /// The placeholder a header spelling `<T>` (or `<T: Ordered>`) already names, read off the
    /// DATA rather than off the parser that minted it.
    ///
    /// `Parser::type_var_holders` answers this while one parser mints and then uses a
    /// placeholder.  A parser that CONTINUES another's Data — a prepared or cached stdlib —
    /// has an empty map, and fell back to the def the bare spelling resolves to: `T` is the
    /// stdlib's BOUNDED `<T: Ordered>` holder since `sort` was declared, so an unbounded
    /// program `<T>` could not reuse it and minted `T#4`, and its `vector<T#4>` then would not
    /// convert to the stdlib `reduce`'s `vector<T#3>` — *"expected vector<T>, got vector<T>"*.
    /// The bound key each holder carries (`type_var_bound_keys`) travels with the Data, so the
    /// same question is answerable there: the lowest-numbered holder of this SPELLING whose
    /// bounds match.
    #[must_use]
    pub fn holder_for_spelling(&self, spelling: &str, bounds_key: &str) -> Option<u32> {
        self.type_var_bound_keys
            .iter()
            .filter(|(d, key)| {
                key.as_str() == bounds_key
                    && (**d as usize) < self.definitions.len()
                    && self.definitions[**d as usize].def_type == DefType::Struct
                    && Self::type_var_spelling(self.definitions[**d as usize].name()) == spelling
            })
            .map(|(d, _)| *d)
            .min()
    }

    /// The spelling a type-variable placeholder was DECLARED under.
    ///
    /// Two generic headers may both write `T` while binding different variables
    /// (`formal/interfaces.md` `(G-Gen)`), so the second's placeholder is minted under an
    /// internal name — `T#2` — that the source cannot write.  A DIAGNOSTIC has to name the
    /// variable the reader wrote, so every message that prints a placeholder's name goes
    /// through here; the internal name stays the key everything else looks up.
    #[must_use]
    pub fn type_var_spelling(name: &str) -> &str {
        name.split_once('#').map_or(name, |(base, _)| base)
    }

    /// Is this mangled name a bound-method STUB?  Exact, by the marker
    /// [`Self::bound_stub_name`] mints — not inferred from the shape of whatever def the type
    /// name happens to resolve to.
    #[must_use]
    pub fn is_bound_stub_name(name: &str) -> bool {
        name.starts_with("t_") && name.contains(Self::HOLDER_MARK)
    }

    /// `@FR-G-Iface` — true when `d_nr` is an `interface` member declaration/default template or
    /// a bound-holder dispatch stub (`t_<LEN><Holder>\x01_…`), neither of which is a concrete
    /// runtime-callable function for a hosted C library unit.
    #[must_use]
    pub fn is_interface_or_bound_stub(&self, d_nr: u32) -> bool {
        let def = self.def(d_nr);
        Self::is_bound_stub_name(def.name())
            || (def.parent != u32::MAX && matches!(self.def_type(def.parent), DefType::Interface))
    }

    /// Mark `d_nr` as a bound HOLDER, so every method key for it takes the stub spelling.
    ///
    /// ⚠ A DURABLE flag and not a structural test.  `is_type_var_placeholder` is the natural
    /// reading and does not survive the two passes: an interface's ASSOCIATED type keyed as
    /// concrete on pass 1 and as a holder on pass 2, so its stubs were minted under two names.
    pub fn mark_bound_holder(&mut self, d_nr: u32) {
        if let Some(d) = self.definitions.get_mut(d_nr as usize) {
            d.bound_holder = true;
        }
    }

    /// The full method key for `method` on the definition `type_nr` — the ONE spelling every
    /// site must use, whether `type_nr` is a concrete type or a bound holder.
    ///
    /// `arity` is the number of parameters INCLUDING the receiver.  It reaches the key only for
    /// a bound HOLDER, whose stubs are keyed per signature ([`Self::bound_stub_name`]); a
    /// concrete type's methods keep the `t_<LEN><Type>_<method>` spelling `CODE.md` documents,
    /// because those are resolved by `find_fn` against the argument TYPES and never by name
    /// alone.
    #[must_use]
    pub fn method_key(&self, type_nr: u32, method: &str, arity: usize) -> String {
        let d = &self.definitions[type_nr as usize];
        if d.bound_holder {
            return Self::bound_stub_name(&d.name, method, arity);
        }
        let n = self.key_type_name(type_nr);
        Self::mangle_method(&n, method)
    }

    /// The definition a receiver's methods belong to: the template of an instance of a
    /// generic struct (@PLN165 D6), the receiver's own definition otherwise.
    #[must_use]
    pub fn method_family(&self, type_nr: u32) -> u32 {
        match self.definitions.get(type_nr as usize) {
            Some(d) if d.instance_of != u32::MAX => d.instance_of,
            _ => type_nr,
        }
    }

    /// The definition whose `pub` and file decide a type's visibility (@FR-F-Visible): the
    /// template of an instance of a generic type, the type itself otherwise.  An instance is
    /// minted wherever it is first spelled, so its own `pub_visible` says only whether a `pub`
    /// item's parse minted it.
    #[must_use]
    pub fn visibility_def(&self, type_nr: u32) -> u32 {
        match self.definitions.get(type_nr as usize) {
            Some(d) if d.instance_of != u32::MAX => d.instance_of,
            _ => type_nr,
        }
    }

    /// The name that KEYS a method on `type_nr`: a concrete type's own name, or a bound
    /// holder's marked spelling.
    #[must_use]
    fn key_type_name(&self, type_nr: u32) -> String {
        let d = &self.definitions[type_nr as usize];
        // @PLN165 D6 — a method of a generic struct is keyed on the TEMPLATE, as a `vector<τ>`
        // receiver keys on `vector` (loft#1539): `fn at<T>(self: Grid<T>)` is `t_4Grid_at`, and
        // a call on a `Grid<integer>` looks there.  A concrete `fn at(self: Grid<integer>)`
        // beside it then shares the key and the two form one overload set, ranked as a
        // concrete member beside a template is (arc B).
        if d.instance_of != u32::MAX {
            return self.key_type_name(d.instance_of);
        }
        if d.bound_holder {
            format!("{}{}", d.name, Self::HOLDER_MARK)
        } else {
            d.name.clone()
        }
    }

    /**
    Add a new function to the definitions.
    # Panics
    When the return type cannot be parsed.
    */
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub fn add_fn(&mut self, lexer: &mut Lexer, fn_name: &str, arguments: &[Argument]) -> u32 {
        let is_self = !arguments.is_empty() && arguments[0].name == "self";
        let is_both = !arguments.is_empty() && arguments[0].name == "both";
        let mut name = self.fn_key(fn_name, arguments).unwrap_or_else(|| {
            diagnostic!(
                lexer,
                Level::Error,
                "Unknown type on fn '{fn_name}' argument '{}'",
                arguments[0].name
            );
            String::new()
        });
        // `@FR-Op-Home` (@C206) — an operator on a built-in left operand and a type of this source
        // is keyed by the pair and takes no slot on the built-in type: the stdlib's own
        // operators there are neither met nor joined (`builtin_left_operator` finds it).
        let builtin_left = is_self
            && fn_name.starts_with('#')
            && self
                .builtin_left_operand(
                    &fn_name[1..],
                    &arguments
                        .iter()
                        .filter(|a| !a.name.starts_with("__"))
                        .map(|a| &a.typedef)
                        .collect::<Vec<_>>(),
                )
                .is_some();
        if builtin_left
            && let Some(full) = self.full_spelling(
                arguments
                    .iter()
                    .filter(|a| !a.name.starts_with("__"))
                    .map(|a| &a.typedef),
            )
        {
            name = Self::mangle_method(&full, fn_name);
        }
        // @PLN102 @C97 — a LIBRARY (source ≥ 2, i.e. not the stdlib prelude and not the user's
        // MAIN program) defines its public symbols MODULE-SCOPED: they live under the library's
        // own source and are reached as `lib::name`, never injected into the global namespace.
        // So a library name that exists only in the STDLIB is NOT a redefinition — the two
        // coexist (`shapes::clamp` beside the stdlib `clamp`), which is what lets the stdlib grow
        // without breaking a shipped lib.  Only a clash within the library's OWN source is a real
        // redefinition.  The stdlib (STD_SOURCE) and the user's MAIN program keep the global-scope
        // check (a MAIN top-level def that a stdlib method would silently shadow is a @C95 error).
        let scoped = self.source != STD_SOURCE && self.source != MAIN_SOURCE;
        // `@FR-F-Std` (C23-R6): the stdlib's private items are not in the MAIN program's
        // namespace, so a program's definition under one of their names collides with nothing.
        let own = |data: &Self, nm: &str| -> u32 {
            if scoped {
                data.source_nr(data.source, nm)
            } else {
                data.written_nr(nm)
            }
        };
        let o_nr = own(self, fn_name);
        // A `Dynamic` def under the bare name is the DISPATCHER a `both:`/`self` function registers
        // its type-overloads against — so a same-named def is not always a redefinition. It is when
        // the bare name is a concrete def (struct/enum/plain fn), or when a plain FREE fn whose
        // first-arg type already HAS a method would be silently shadowed by it: a call `name(x, …)`
        // resolves to the method `t_<sig>_<name>` (the fn's canonical internal name), never the free
        // `n_<name>`. Turn that silent shadow into a clear error (owner 2026-07-15). It is NOT a
        // redefinition when a new `both:`/`self` overload registers on the dispatcher
        // (`abs(integer)`/`abs(single)`/`abs(float)`; a same-type duplicate is caught by the mangled
        // check below), nor when a free fn merely shares a name with a method on another receiver
        // type (`scale(integer,…)` beside `scale(self: Vec,…)`) — arg-type dispatch keeps it live.
        // @FR-F-OneBody — one name has ONE body per receiver type, whichever spelling calls it:
        // `x.doit()` and `doit(x)` must not reach two different functions.  The method key a
        // first parameter of type `tp` gives this name:
        let receiver_key = |data: &Self, tp: &Type| -> Option<String> {
            let tn = data.referent_def_nr(tp);
            (tn != u32::MAX).then(|| {
                Self::mangle_method(&Self::sig_type_name(&data.key_type_name(tn), tp), fn_name)
            })
        };
        // A plain function declared after a `self`/`both` method on its first parameter's type.
        // This used to be refused only when the name also had a bare-name definition — which a
        // `both` method registers and a `self` method does not — so `fn doit(self: Pt)` followed
        // by `fn doit(p: Pt)` compiled, and `doit(p)` silently ran the method.
        // `@FR-N-Shape` — `τ` and `τ?` are one receiver for this question: `(F-Recv)` sends a
        // call to whichever of `m(τ)` / `m(τ?)` is declared, so a plain `m(p: P?)` beside
        // `fn m(self: P)` was reached by neither spelling, dead in silence.  Both method keys
        // are asked; a `self`/`self` pair over `τ` and `τ?` never reaches this test.
        let nullability_twin = |tp: &Type| -> Type {
            if tp.link_nullable() {
                tp.peel_link().clone()
            } else {
                Type::optional(tp.peel_link().clone())
            }
        };
        let shadowed_method = if is_both || is_self {
            None
        } else {
            arguments.first().and_then(|a| {
                [a.typedef.clone(), nullability_twin(&a.typedef)]
                    .iter()
                    .filter_map(|tp| receiver_key(self, tp))
                    .map(|key| own(self, &key))
                    .find(|m| *m != u32::MAX)
            })
        };
        let shadows_a_method = shadowed_method.is_some();
        // …and the other order: a `self`/`both` method declared after a plain function of its
        // name whose first parameter has the method's receiver type, as a single free
        // definition (`n_<name>`) or as a member of the name's overload set (`f_…`).  Nothing
        // asked this, so the later method took every call and the function went dead in silence.
        let shadowed_free = if is_both || is_self {
            arguments
                .first()
                .and_then(|a| receiver_key(self, &a.typedef))
                .and_then(|key| {
                    let mut candidates = vec![own(self, &format!("n_{fn_name}"))];
                    if o_nr != u32::MAX && self.def(o_nr).def_type == DefType::Dynamic {
                        candidates.extend(self.def(o_nr).attributes.iter().filter_map(|a| {
                            match a.typedef.base() {
                                Type::Routine(r) => Some(*r),
                                _ => None,
                            }
                        }));
                    }
                    candidates.into_iter().find(|&d| {
                        d != u32::MAX
                            && self.def(d).attributes.first().is_some_and(|p| {
                                p.name != "self"
                                    && p.name != "both"
                                    && [p.typedef.clone(), nullability_twin(&p.typedef)]
                                        .iter()
                                        .any(|tp| {
                                            receiver_key(self, tp).as_deref() == Some(key.as_str())
                                        })
                            })
                    })
                })
        } else {
            None
        };
        // `Disp-Key` (@PLN162): the name's bare dispatcher — an overload set, from ANY source
        // visible bare, a `use`d library's included — already carrying a definition with this
        // FULL parameter spelling is the same collision `shadows_a_method` names for a method,
        // and an imported single free `n_<name>` names for itself: two definitions of one
        // signature, and a bare call reaching the imported one while this one sat unreachable
        // in silence (measured: `hit(f: Fire)` beside `use shapes` exporting `hit(Fire)` /
        // `hit(Ice)` answered the library's body).  A definition of ANOTHER spelling joins the
        // dispatch instead, kept live by its argument types — as a free function beside a
        // stdlib `both` set always was.
        let carried_spelling = o_nr != u32::MAX
            && self.def(o_nr).def_type == DefType::Dynamic
            && self
                .full_spelling(arguments.iter().map(|a| &a.typedef))
                .is_some_and(|full| {
                    self.def(o_nr)
                        .attributes
                        .iter()
                        .any(|a| match a.typedef.base() {
                            Type::Routine(r) => self.def_full_spelling(*r).as_ref() == Some(&full),
                            _ => false,
                        })
                });
        if let Some(other) = shadowed_method.or(shadowed_free) {
            let bare = fn_name.strip_prefix("n_").unwrap_or(fn_name);
            diagnostic!(
                lexer,
                Level::Error,
                "Cannot redefine '{bare}' (already defined at {}) — a name has one body per \
                 receiver type, and `x.{bare}(…)` and `{bare}(x, …)` would reach different \
                 functions; declare it once as a `self` method, which takes both spellings, or \
                 rename one",
                self.def(other).position
            );
        } else if o_nr != u32::MAX
            && (self.def(o_nr).def_type != DefType::Dynamic || carried_spelling)
            // `@FR-Op-Std` — a program's `self` method spelled for an operator the stdlib
            // implements as a free function (`fn OpNot(self: D)` beside `OpNot(v1: boolean)`)
            // is an ordinary method under its own key, said where it is written by the
            // retired-operator warning; it takes no name of the stdlib's.
            && !(is_self
                && self.source != STD_SOURCE
                && self.def(o_nr).source == STD_SOURCE
                && self.def(o_nr).is_operator())
        {
            let text = self.redefinition_text(lexer, o_nr, fn_name);
            diagnostic!(lexer, Level::Error, "{text}");
        }
        // loft#940 — the @C97 residual on the FREE-function side, and the only silent corner of
        // the three. `find_fn` resolves the METHOD spelling `t_<sig>_<name>` before the free
        // `n_<name>`, and it reaches that spelling through the STDLIB row from every source —
        // so a library's `fn f(x: τ, …)` is unreachable by its bare name not just from the
        // consumer that imported it, but from the library's own other modules and from the
        // declaring file itself. @C97 keeps the DEFINITION legal on purpose (module-scoped, so
        // the stdlib can grow without breaking a shipped library) and `mylib::f` still reaches
        // it; what it left unsaid is that the bare name now belongs to the stdlib. The MAIN
        // spelling of this clash is the @C95 error above and the `both:`/`self` spelling is the
        // shared-attribute-table error below — this corner only needed a voice.
        if scoped
            && !shadows_a_method
            && !(is_both || is_self)
            && crate::keys::shadowed_by_method_lint_enabled()
            && let Some(arg) = arguments.first()
        {
            let tn = self.referent_def_nr(&arg.typedef);
            if tn != u32::MAX {
                let sig = Self::sig_type_name(&self.key_type_name(tn), &arg.typedef);
                let m_nr = self.def_nr(&Self::mangle_method(&sig, fn_name));
                if m_nr != u32::MAX {
                    // The package short-name for the qualified-call fix line. `use_names`
                    // may hold an alias beside the real name for one source, so take the
                    // lexicographic minimum rather than whichever the hash order offers —
                    // a diagnostic that changes wording run to run is not a contract.
                    let lib = self
                        .use_names
                        .iter()
                        .filter(|(_, s)| **s == self.source)
                        .map(|(n, _)| n.clone())
                        .min()
                        .unwrap_or_default();
                    diagnostic!(
                        lexer,
                        Level::Warning,
                        code = "shadowed-by-method",
                        "`{fn_name}` is also a method on `{sig}` (defined at {}), and a call \
                         `{fn_name}(<{sig}>, …)` resolves the method — so this function is \
                         unreachable by its bare name, here and in anything that imports it",
                        self.def(m_nr).position
                    );
                    lexer.fix_last(crate::diagnostics::Fix {
                        kind: crate::diagnostics::FixKind::Conditional,
                        title: format!("rename it — the bare name `{fn_name}` is taken"),
                        condition: Some(
                            "the two are different functions, so callers want to say which"
                                .to_string(),
                        ),
                        edit: None,
                        concept: "module-scoped names",
                        concept_ref: "@F16",
                    });
                    lexer.fix_last(crate::diagnostics::Fix {
                        kind: crate::diagnostics::FixKind::Conditional,
                        title: if lib.is_empty() {
                            format!("call it qualified — `<package>::{fn_name}(…)`")
                        } else {
                            format!("call it qualified — `{lib}::{fn_name}(…)`")
                        },
                        condition: Some(
                            "the name is deliberate and every call site can spell the package"
                                .to_string(),
                        ),
                        edit: None,
                        concept: "qualified calls",
                        concept_ref: "@F16",
                    });
                }
            }
        }
        // @C97: a library's mangled name is scoped to its own source.  A made function's
        // incumbent is a made one (C23-R7).
        let mut d_nr = if self.minting_made {
            self.def_names
                .get(&made_key(&name, true), self.source)
                .unwrap_or(u32::MAX)
        } else {
            own(self, &name)
        };
        // `Disp-Key` (@PLN162): a second definition of a name whose parameter types differ
        // from the incumbent's is an OVERLOAD, not a redefinition.  It is keyed by its full
        // parameter spelling, and the name's bare `Dynamic` dispatcher carries every overload
        // the way a `both` name always has.  Within ONE source only: a MAIN definition under
        // a stdlib name stays the refusal below (@C95), and a library's names stay module-scoped
        // (@C97).  The same spelling twice is the redefinition it always was.
        let mut overload_label: Option<String> = None;
        // @PLN165 B4 — a `self` method that joins a free generic's set after registering.
        let mut join_as_method = false;
        // @PLN165 B2 — a TEMPLATE is a member too: an incumbent that is one (`Generic`, set
        // right after it registered), or a newcomer whose parameters name a type variable.
        let generic_members = crate::keys::generic_member_enabled();
        let newcomer_is_template = arguments.iter().any(|a| self.mentions_type_var(&a.typedef));
        let incumbent_joins = |data: &Self, d: u32| match data.def(d).def_type {
            DefType::Function => generic_members || !newcomer_is_template,
            DefType::Generic => generic_members,
            _ => false,
        };
        // `@FR-Disp-Key` — "a consumer's definition of ANOTHER spelling joins" a library's set.
        // A `use`d library's dispatcher is bound under this source's own name table (the
        // import binds it bare); the stdlib's is reached only through the stdlib fallback and
        // keeps the refusal of @C95.  Without this a lone consumer member registered beside the
        // set as a plain `n_<name>` that selection never ranked — `hit(b)` with `b: u8`
        // answered the library's `hit(integer)` in silence — and a third definition re-read
        // every body against that `n_`.
        let library_set = o_nr != u32::MAX
            && self.def(o_nr).def_type == DefType::Dynamic
            && self.def(o_nr).source != STD_SOURCE
            && self.def(o_nr).source != self.source
            && !crate::file_access::is_stdlib_source(lexer.pos().file.as_str());
        if d_nr != u32::MAX
            && incumbent_joins(self, d_nr)
            && (self.def(d_nr).source == self.source
                || (library_set && self.def(d_nr).source == self.def(o_nr).source))
            && let Some(full) = self.full_spelling(arguments.iter().map(|a| &a.typedef))
            && self.def_full_spelling(d_nr).as_ref() != Some(&full)
        {
            let key = if is_self || is_both {
                Self::mangle_method(&full, fn_name)
            } else {
                Self::mangle_free_overload(&full, fn_name)
            };
            // A newcomer whose parameters are the receiver ALONE spells its full key as the
            // receiver key the incumbent method holds — `OpMin(self: V)` after
            // `OpMin(self: V, o: V)`.  The incumbent then moves to ITS full spelling, where
            // `get_fn` looks for a longer method first on pass 2, and the newcomer takes the
            // receiver key it would have held declared first: both orders make one set
            // (loft#1811).  The receiver slot keeps the incumbent — membership, not choice.
            if (is_self || is_both)
                && own(self, &key) == d_nr
                && key == self.def(d_nr).name
                && let Some(inc_full) = self.def_full_spelling(d_nr)
            {
                let moved = Self::mangle_method(&inc_full, fn_name);
                if own(self, &moved) == u32::MAX {
                    let src = self.def(d_nr).source;
                    self.def_names.remove(&key, src);
                    self.def_names.insert(&moved, src, d_nr);
                    self.definitions[d_nr as usize].name = moved;
                    // Already a member (a third definition): its label in the set was the
                    // receiver spelling the newcomer is about to take, so it moves too.
                    self.relabel_overload(fn_name, d_nr, &inc_full);
                }
            }
            if own(self, &key) == u32::MAX {
                self.admit_overload_set(lexer, fn_name, d_nr);
                // `@FR-F-Recv` / `@FR-Disp-Applicable` — `m(τ)` and `m(τ?)` are one receiver's
                // two spellings, and the set decides between them only if it carries both: the
                // `τ?` twin has a key of its own, so no collision admits it, and left outside
                // the set a `τ?` receiver ranked the dense member LOSSY and ran it with
                // `self == null`.  A `both` twin is a member already.
                if is_self || is_both {
                    let twin = self
                        .def(d_nr)
                        .attributes
                        .first()
                        .and_then(|a| receiver_key(self, &nullability_twin(&a.typedef)))
                        .map_or(u32::MAX, |k| own(self, &k));
                    if twin != u32::MAX
                        && self.def(twin).source == self.def(d_nr).source
                        && incumbent_joins(self, twin)
                    {
                        self.admit_overload_set(lexer, fn_name, twin);
                    }
                }
                name = key;
                overload_label = Some(full);
                d_nr = u32::MAX;
            }
        } else if d_nr == u32::MAX
            && !(is_self || is_both)
            // The stdlib PRELUDE never joins — by its FILE, not its source id: a REPL or
            // live-reload shadow session parses the user's program under source 0 as well,
            // and keyed on the id a third overload there registered as a fresh `n_<name>`,
            // the first overload's pass-2 body then read *Unknown variable* for its own
            // parameter, and every program with three overloads lost its watcher
            // (measured, @PLN162 step 14).
            && !crate::file_access::is_stdlib_source(lexer.pos().file.as_str())
            && o_nr != u32::MAX
            && self.def(o_nr).def_type == DefType::Dynamic
            && (self.def(o_nr).source == self.source || library_set)
            && let Some(full) = self.full_spelling(arguments.iter().map(|a| &a.typedef))
        {
            // A FREE definition of a name that is already an overload set of this source — a
            // third definition, or a free one beside a `both` — joins under its full
            // spelling: its `n_<name>` key is gone, so it has nowhere else to be.  A `self` /
            // `both` definition has its own receiver key and joins only when that collides
            // (above); the stdlib never overloads a free name, and its keys are the native
            // registry's, so it never joins.  A dispatcher of ANOTHER source, the stdlib's
            // `abs` say, is not joined either: a free `abs(Q)` beside it registers as `n_abs`,
            // exactly as before.
            let key = Self::mangle_free_overload(&full, fn_name);
            if own(self, &key) == u32::MAX {
                name = key;
                overload_label = Some(full);
            }
        } else if d_nr == u32::MAX
            && generic_members
            && crate::keys::method_in_set_enabled()
            && !crate::file_access::is_stdlib_source(lexer.pos().file.as_str())
            && (o_nr == u32::MAX
                || (self.def(o_nr).def_type == DefType::Dynamic
                    && self.def(o_nr).source == self.source))
        {
            // @PLN165 B4 — a free GENERIC beside a same-named `self`/`both` METHOD of this
            // source is one overload set, in either declaration order: before, the method was
            // found by its receiver key and the generic never asked, so `describe(sq)` reached
            // a two-parameter method and was refused for its missing argument while the
            // one-parameter generic took it.  The method keeps its `t_` key (both spellings of
            // a call still reach it — `@FR-F-OneBody`); the generic joins under its full
            // spelling.  A method on the generic's own pattern stays `@FR-F-OneBody`'s refusal,
            // reported above.
            if !(is_self || is_both) && newcomer_is_template {
                let methods = self.methods_named(fn_name, self.source);
                if !methods.is_empty()
                    && let Some(full) = self.full_spelling(arguments.iter().map(|a| &a.typedef))
                {
                    let key = Self::mangle_free_overload(&full, fn_name);
                    if own(self, &key) == u32::MAX {
                        for m in methods {
                            self.admit_overload_set(lexer, fn_name, m);
                        }
                        name = key;
                        overload_label = Some(full);
                    }
                }
            } else if is_self || is_both {
                let t = own(self, &format!("n_{fn_name}"));
                if t != u32::MAX
                    && self.def(t).def_type == DefType::Generic
                    && self.def(t).source == self.source
                {
                    self.admit_overload_set(lexer, fn_name, t);
                    join_as_method = is_self;
                }
            }
        }
        // `@FR-F-Recv` — the other order: a `self` method whose receiver's nullability twin is
        // already a member of this source's set joins it under its own receiver key, as the
        // twin would have admitted it had the set formed after both.
        if is_self
            && d_nr == u32::MAX
            && overload_label.is_none()
            && !join_as_method
            && (generic_members || !newcomer_is_template)
            && o_nr != u32::MAX
            && self.def(o_nr).def_type == DefType::Dynamic
            && self.def(o_nr).source == self.source
            && let Some(twin) = arguments
                .first()
                .and_then(|a| receiver_key(self, &nullability_twin(&a.typedef)))
                .map(|k| own(self, &k))
            && twin != u32::MAX
            && self
                .def(o_nr)
                .attributes
                .iter()
                .any(|a| matches!(a.typedef.base(), Type::Routine(r) if *r == twin))
        {
            join_as_method = true;
        }
        // @PLN253 P2 — a function a cycle peer placed from its header names before this file
        // declares it is a stub (`DefType::Unknown`, no attributes) under the function's key:
        // the declaration adopts it, in place, as a struct declaration adopts a type's stub, so
        // the peer's calls name the function this file defines.
        let mut adopted = u32::MAX;
        if d_nr != u32::MAX
            && self.def(d_nr).def_type == DefType::Unknown
            && self.def(d_nr).attributes.is_empty()
            && self.def(d_nr).name.starts_with("n_")
        {
            adopted = d_nr;
            d_nr = u32::MAX;
        }
        // The duplicate this check reports, which the type's slot below must not report again.
        let mut reported_duplicate = false;
        if d_nr != u32::MAX {
            // Name WHERE the winner lives, exactly as the shadowing branch above does.
            // Without it a stdlib collision read as a bare "Cannot redefine 'sum'", which
            // does not say that `sum` is the stdlib's rather than a duplicate of the
            // reader's own (loft#863).
            // A METHOD colliding with a stdlib method of its receiver type is reported by the
            // type's slot below, which names the stdlib and the type (`` `negate` is a stdlib
            // method on `float` ``); saying "Cannot redefine" here as well was one mistake, two
            // refusals (loft#2086).  Only when that slot holds this very def, so the slot's
            // report is certain.
            let slot_reports = (is_self || is_both)
                && self.def(d_nr).source == STD_SOURCE
                && arguments.first().is_some_and(|a| {
                    let t = self.method_family(self.referent_def_nr(&a.typedef));
                    t != u32::MAX && {
                        let at = self.attr(t, fn_name);
                        at != usize::MAX
                            && matches!(self.def(t).attributes[at].typedef.base(),
                                Type::Routine(r) if *r == d_nr)
                    }
                });
            if !slot_reports {
                let text = self.redefinition_text(lexer, d_nr, fn_name);
                diagnostic!(lexer, Level::Error, "{text}");
                reported_duplicate = true;
            }
            // Report and CONTINUE, under a name nothing can reach.  Answering `u32::MAX`
            // here made `parse_function` return `false` — "this was not a function" —
            // with the lexer parked between the parameter list and the `->`, so the
            // top-level loop resumed there and reported `Syntax error: unexpected '->'`
            // against a signature that is perfectly well formed.  The shadowing branch
            // above never had that second message because it falls through to the
            // registration below, and this is the same fall-through: the rest of the
            // definition parses into a def no call can name (`#dup` cannot be spelled in
            // loft), the real error stands alone, and the winner keeps the real name so
            // calls still resolve to it.  The program is refused either way.
            let mut shadow = format!("{name}#dup");
            let mut seq = 2;
            while self.def_nr(&shadow) != u32::MAX {
                shadow = format!("{name}#dup{seq}");
                seq += 1;
            }
            name = shadow;
        }
        d_nr = if adopted == u32::MAX {
            self.add_def(&name, lexer.pos(), DefType::Function)
        } else {
            let def = &mut self.definitions[adopted as usize];
            def.position = *lexer.pos();
            def.def_type = DefType::Function;
            self.note_stub_adopted(adopted);
            adopted
        };
        for a in arguments {
            let a_nr = self.add_attribute(lexer, d_nr, &a.name, a.typedef.clone());
            self.set_attr_value(d_nr, a_nr, a.default.clone());
            self.definitions[d_nr as usize].attributes[a_nr].name_made = a.name_made;
            // C124 — the `const` of a parameter is also a fact about the SIGNATURE, read at every
            // call: a value-const value reaches only a `const` parameter.  Carried on
            // `value_const`, never on `mutable`/`constant` (the note below), because a native
            // declaration has no variable table to carry it and the store serialises this one.
            self.definitions[d_nr as usize].attributes[a_nr].value_const = a.constant;
            // Note: Argument.constant (the `const` keyword on a parameter) is enforced at the
            // parser level via Variable.const_param — NOT by setting Attribute.mutable = false
            // here. Setting mutable = false for a user-defined function parameter would cause
            // the bytecode generator to skip pushing the argument value onto the stack, breaking
            // all calls to the function. Attribute.constant/mutable semantics are only correct
            // for operator definitions (add_op), where non-mutable params are bytecode constants.
        }
        if (is_self || is_both) && !builtin_left {
            // A method of a generic struct is a member of the TEMPLATE, where it is keyed
            // (`key_type_name`, @PLN165 D6): every instance, open or concrete, reaches it there.
            let type_nr = self.method_family(self.referent_def_nr(&arguments[0].typedef));
            let existing = self.attr(type_nr, fn_name) != usize::MAX;
            // @FR-F-Recv — `m(τ)` and `m(τ?)` are TWO definitions: the mangled key carries the
            // `?` (@PLN25), so they never collide there.  They do collide HERE, because a `τ?`
            // receiver peels to the base type and the two share one attribute slot.
            //
            // The slot carries the method's NAME — membership, and what every enumeration site
            // reads — never the choice between the two overloads; that choice is `find_fn`'s,
            // and both call spellings ask it.  So the pair is admitted in EITHER order and the
            // DENSE definition owns the slot whenever one exists, which is the definition
            // `one_implementation_per_variant` prefers.
            //
            // Keying the collision on "is the new one Optional" instead made the same two
            // declarations one method or two depending on which was written first: dense-first
            // was accepted, nullable-first was refused as a redefinition.  A true
            // duplicate — the same nullability twice — is caught by the mangled-name check
            // above, and the two arms below are what that check's own reporting leaves.
            let new_is_optional = arguments[0].typedef.link_nullable();
            let existing_is_optional = existing && {
                let attr_idx = self.attr(type_nr, fn_name);
                match &self.def(type_nr).attributes[attr_idx].typedef {
                    Type::Routine(nr) => self
                        .def(*nr)
                        .attributes
                        .first()
                        .is_some_and(|a| a.typedef.link_nullable()),
                    _ => false,
                }
            };
            if existing && new_is_optional != existing_is_optional {
                // The two nullabilities of one method.  Give the slot to the dense one, which
                // is this definition exactly when the nullable one got there first.
                if !new_is_optional {
                    let attr_idx = self.attr(type_nr, fn_name);
                    self.definitions[type_nr as usize].attributes[attr_idx].typedef =
                        Type::Routine(d_nr);
                }
            } else if existing && (new_is_optional || reported_duplicate) {
                // The same nullability twice, already reported above; nothing to add.
            } else if existing && overload_label.is_some() {
                // An overload of the slot's method (`Disp-Key`): the slot keeps the incumbent
                // — membership, and the method-path hint — and the dispatcher below carries
                // both, which is where a call's argument types choose.
            } else if existing {
                // The receiver type already carries a member of this name.  Unlike a free
                // function (which @C97 module-scopes to its library), a method lives in the
                // type's SHARED, global attribute table, and `x.name(…)` can resolve to only
                // one thing — so a colliding method can't be module-scoped (the @C97 residual).
                // Name the type and point at the fix; when the clash is with the stdlib, say so.
                let tname = self.def(type_nr).name.clone();
                let attr_idx = self.attr(type_nr, fn_name);
                let existing_rt = match &self.def(type_nr).attributes[attr_idx].typedef {
                    Type::Routine(nr) => *nr,
                    _ => u32::MAX,
                };
                if existing_rt != u32::MAX
                    && self.def(existing_rt).source == STD_SOURCE
                    && fn_name.starts_with('#')
                {
                    // `@FR-Op-Name` — an operator is reached by its form, which can back only
                    // one definition per type; named as written, never by its key.
                    let form = Self::form_of_key(fn_name);
                    // `@FR-Op-Home` (@C206) — a two-operand form on a built-in `self` is written
                    // only for a struct or enum of this package on the right; say so.
                    let pair = if matches!(
                        form,
                        "compare" | "plus" | "minus" | "times" | "divided_by" | "remainder"
                    ) && !matches!(
                        arguments[0].typedef.base(),
                        Type::Reference(..) | Type::Enum(..)
                    ) {
                        format!(
                            "; a built-in `self` takes a definition only where the other operand is a struct or enum of this package (`operator {form}(self: {tname}, other: MyType)`)"
                        )
                    } else {
                        String::new()
                    };
                    diagnostic!(
                        lexer,
                        Level::Error,
                        "`{form}` is a stdlib operator on `{tname}` — the form it backs can't be two things; drop yours (the stdlib already provides it){pair}",
                    );
                } else if existing_rt != u32::MAX && self.def(existing_rt).source == STD_SOURCE {
                    diagnostic!(
                        lexer,
                        Level::Error,
                        "`{fn_name}` is a stdlib method on `{tname}` — a type's methods are global, so `x.{fn_name}(…)` can't be two things; rename yours, or drop it (the stdlib already provides it)",
                    );
                } else if existing_rt != u32::MAX {
                    diagnostic!(
                        lexer,
                        Level::Error,
                        "cannot redefine method `{}` on `{tname}` (already defined at {})",
                        Self::form_of_key(fn_name),
                        self.def(existing_rt).position
                    );
                } else {
                    diagnostic!(
                        lexer,
                        Level::Error,
                        "cannot redefine field `{fn_name}` on `{tname}`"
                    );
                }
                // Report and CONTINUE, as the free-function collision above does: the def is
                // registered under its own key and simply takes no slot on the type, so the
                // rest of the definition parses and the error stands alone.  `u32::MAX` made
                // `parse_function` answer "not a function" with the lexer before `->`, and the
                // top level reported `Syntax error: unexpected '->'` (loft#2086).
                return d_nr;
            } else if self.def(d_nr).source != STD_SOURCE
                && Self::answered_by_form(fn_name, &arguments[0].typedef)
            {
                // A standard method no declaration carries: the parser answers it by its form, so
                // it left no member to collide with.  Accepted, the program that merely had this
                // library on its path called this one instead (loft#2972).
                let tname = self.def(type_nr).name.clone();
                diagnostic!(
                    lexer,
                    Level::Error,
                    "`{fn_name}` is a stdlib method on `{tname}` — a type's methods are global, so `x.{fn_name}(…)` can't be two things; rename yours, or drop it (the stdlib already provides it)",
                );
                return d_nr;
            } else {
                let a_nr = self.add_attribute(lexer, type_nr, fn_name, Type::Routine(d_nr));
                self.definitions[type_nr as usize].attributes[a_nr].mutable = false;
                self.definitions[type_nr as usize].attributes[a_nr].constant = true;
            }
        }
        if join_as_method {
            self.admit_overload_set(lexer, fn_name, d_nr);
        }
        if is_both || overload_label.is_some() {
            let mut main = self.def_nr(fn_name);
            if main == u32::MAX {
                main = self.add_def(fn_name, lexer.pos(), DefType::Dynamic);
            }
            let sig = if let Some(full) = overload_label {
                // An overload is labelled by its full spelling, the key it lives under.
                full
            } else {
                let type_nr = self.referent_def_nr(&arguments[0].typedef);
                assert_ne!(
                    type_nr,
                    u32::MAX,
                    "Unknown type {}: {:?} at {}",
                    arguments[0].name,
                    arguments[0].typedef,
                    lexer.pos()
                );
                // @PLN25 — key the dispatcher attribute by the nullability-aware sig name so a
                // `min(τ?)` overload lives beside `min(τ)` on the `Dynamic` def.
                let base = self.key_type_name(type_nr);
                Self::sig_type_name(&base, &arguments[0].typedef)
            };
            let a_nr = self.add_attribute(lexer, main, &sig, Type::Routine(d_nr));
            self.definitions[main as usize].attributes[a_nr].mutable = false;
            self.definitions[main as usize].attributes[a_nr].constant = true;
        }
        d_nr
    }

    /// @PLN25 — the nullability-aware signature type-name used to KEY an overload: a `τ?`
    /// receiver / `both` param appends `?` (so `min(τ)` and `min(τ?)` are distinct def keys),
    /// else the base type name. The `type_def_nr` peel still governs LAYOUT (Optional shares
    /// the base's storage); this only distinguishes the def KEY. Gate-OFF no `Optional` is
    /// constructed, so the result is always the base name — byte-identical.
    #[must_use]
    fn sig_type_name(base: &str, typedef: &Type) -> String {
        if typedef.link_nullable() {
            format!("{base}?")
        } else {
            base.to_string()
        }
    }

    #[must_use]
    pub fn get_fn(&self, fn_name: &str, arguments: &[Argument]) -> u32 {
        let is_self = !arguments.is_empty() && arguments[0].name == "self";
        let is_both = !arguments.is_empty() && arguments[0].name == "both";
        if is_self || is_both {
            let type_nr = self.referent_def_nr(&arguments[0].typedef);
            let base = self.key_type_name(type_nr);
            let sig = Self::sig_type_name(&base, &arguments[0].typedef);
            let struct_source = self.definitions[type_nr as usize].source;
            let lookup = |nm: &str| {
                let d = self.source_nr(struct_source, nm);
                // Method defined outside the struct's source file (e.g., user extends a
                // library type). Fall back to the current parse source.
                if d == u32::MAX {
                    self.source_nr(self.source, nm)
                } else {
                    d
                }
            };
            // `Disp-Key` (@PLN162): an overload of a method lives under its FULL parameter
            // spelling; that key is asked first, so a second `m(self: τ, …)` reaches its own
            // def on pass 2 and not the incumbent's.  With one parameter the two keys are one —
            // except where the receiver's key names a FAMILY (`vector` for `vector<integer>`,
            // the template `Grid` for `Grid<T>`, @PLN165 D6), so it is asked whenever it differs.
            if let Some(full) = self.full_spelling(arguments.iter().map(|a| &a.typedef))
                && (arguments.len() > 1 || full != sig)
            {
                let d_nr = lookup(&Self::mangle_method(&full, fn_name));
                if d_nr != u32::MAX {
                    return d_nr;
                }
            }
            let d_nr = lookup(&Self::mangle_method(&sig, fn_name));
            // @PLN25 — a `τ?` receiver falls back to the base (non-null) overload when no
            // `τ?` overload exists, so a nullable value still reaches the plain method
            // (preserves the pre-nullability-key dispatch; inert when sig == base).
            if d_nr == u32::MAX && sig != base {
                lookup(&Self::mangle_method(&base, fn_name))
            } else {
                d_nr
            }
        } else {
            // The definition being declared: the source's own first (`@FR-F-Std` — a program's
            // `fn` under a private stdlib name is its own, not the stdlib's).
            let d_nr = self.own_or_std(&format!("n_{fn_name}"));
            if d_nr != u32::MAX {
                return d_nr;
            }
            // `Disp-Key` (@PLN162): a free definition that joined an overload set was re-keyed
            // to its full parameter spelling, in its own source.
            let Some(full) = self.full_spelling(arguments.iter().map(|a| &a.typedef)) else {
                return u32::MAX;
            };
            let key = Self::mangle_free_overload(&full, fn_name);
            let scoped = self.source_nr(self.source, &key);
            if scoped == u32::MAX {
                self.def_nr(&key)
            } else {
                scoped
            }
        }
    }

    /// loft#850 — can `d_nr` be the method of `type_nr`, judged by the receiver it declares
    /// rather than by the name it is filed under?
    ///
    /// The `t_<len><Name>_<fn>` key carries a type's NAME, so it stops telling one type from
    /// another the moment two packages in one graph both declare that name. The definition
    /// itself still knows: its first parameter is the `self`/`both` receiver.
    ///
    /// Answers "yes" whenever the candidate does not demonstrably belong to a DIFFERENT
    /// type — a candidate with no parameters, or whose receiver names no def (a generic
    /// still carrying its type variable, a forward-reference stub, a `Function` receiver),
    /// makes no claim to contradict, and rejecting it would refuse dispatch that works
    /// today. Only a receiver that resolves to some other def is a mismatch.
    #[must_use]
    fn method_receives(&self, d_nr: u32, type_nr: u32) -> bool {
        if d_nr == u32::MAX {
            return false;
        }
        let Some(receiver) = self.def(d_nr).attributes.first() else {
            return true;
        };
        let declared = self.referent_def_nr(&receiver.typedef);
        // @PLN165 D6 — the instances of one generic struct are one receiver family, as every
        // `vector<τ>` is `vector`: `fn at<T>(self: Grid<T>)` receives a `Grid<integer>`.
        declared == u32::MAX
            || declared == type_nr
            || self.method_family(declared) == self.method_family(type_nr)
    }

    /// The definitions `fn_name` could resolve to for a receiver of type `tp`, as a SET, in
    /// the order [`Self::find_fn`]'s ladder tries them.  The walk stops at the first rung that
    /// yields anything, and a rung's yield is a set:
    ///
    /// - a receiver with no def (an unknown type, a `Function`) yields the free `n_<name>`;
    /// - a bound HOLDER yields every stub carrying the name, one per arity — and TWO of them
    ///   is the one ambiguity the language already refuses here, because this entry point has
    ///   no arity to offer (a method call's arguments are not parsed when its receiver is
    ///   resolved; the operator paths, which read the arity off the syntax, ask
    ///   [`Self::bound_stub_name`] directly); none falls to the free `n_<name>`;
    /// - a concrete receiver yields the method under its OWN nullability spelling first and
    ///   the other second (@FR-F-Recv), each sought in the caller's scope and then in the
    ///   type's own source when the scope's answer is foreign (loft#850) — one definition,
    ///   the first spelling that resolves;
    /// - then the free `n_<name>`; then the built-in operator whose first parameter is `tp`.
    ///
    /// @PLN162 `Disp-Select` chooses from this set by applicability and specificity.  Today
    /// selection is "exactly one", so [`Self::find_fn`] answers that and every caller is
    /// unchanged; the set is the concept the later steps widen.
    #[must_use]
    pub fn candidates(&self, source: u16, fn_name: &str, tp: &Type) -> Vec<u32> {
        let free = || -> Vec<u32> {
            let d_nr = self.source_nr(source, &format!("n_{fn_name}"));
            if d_nr == u32::MAX {
                Vec::new()
            } else {
                vec![d_nr]
            }
        };
        if matches!(tp, Type::Unknown(_)) {
            return free();
        }
        // loft#824 — dispatch on the REFERENT of a `&τ` parameter, not on the reference.
        // `type_def_nr` answers `reference` for `RefVar(τ)`, which is right for LAYOUT (the
        // slot holds a pointer) and wrong for the receiver a method hangs off: `len(v)`
        // resolved `t_6vector_len` for `v: vector<T>` and NOTHING for `v: &vector<T>`, while
        // the method spelling `v.len()` worked on both because `parse_field` peels the
        // wrapper before it looks. Peeling here gives the two spellings one answer. It can
        // only ADD resolutions: no type named `reference` declares a method, so every name
        // this now resolves used to fall through to the `n_` global lookup below unchanged.
        // (`type_def_nr` already peels `RefVar(Reference(_))`, so `&Struct` receivers have
        // always dispatched this way — this is the same rule for the other referents.)
        let tp = match tp {
            Type::RefVar(inner) => inner.as_ref(),
            other => other,
        };
        let mut type_nr = self.type_def_nr(tp);
        if type_nr == u32::MAX {
            // No method dispatch for types like Function; fall back to n_ global.
            return free();
        }
        // @FR-F-Recv — a VARIANT's value is a value of its enum, so a method declared on the
        // enum answers `m(v)` as it answers `v.m()` (the field path's Plan-19 fallback): where
        // the variant declares no `m` of its own, its enum is the receiver.  Asked only here,
        // the free spelling reported an unknown function the method spelling reached.
        // "Its own" in either nullability spelling (`m(self: Tri?)` is the variant's too), which
        // is what the spelling loop below tries — asked of the dense one alone, an enum's
        // generated dispatcher reached ITSELF for such a variant.
        if self.def_type(type_nr) == DefType::EnumValue {
            let parent = self.definitions[type_nr as usize].parent;
            let base = self.key_type_name(type_nr);
            let declares_own = [base.clone(), format!("{base}?")]
                .iter()
                .any(|sp| self.source_nr(source, &Self::mangle_method(sp, fn_name)) != u32::MAX);
            if parent != u32::MAX && self.def_type(parent) == DefType::Enum && !declares_own {
                type_nr = parent;
            }
        }
        // A bound HOLDER's stubs are keyed per SIGNATURE (`bound_stub_name`), and this entry point has
        // no arity to offer, so every arity the language admits is probed — `Walkable::children`
        // included.  Where a bound set declares one name at two arities the yield has two
        // members, and nothing here can choose.
        if self.definitions[type_nr as usize].bound_holder {
            let holder = &self.definitions[type_nr as usize].name;
            let stubs: Vec<u32> = (1..=Self::MAX_BOUND_ARITY)
                .map(|arity| self.source_nr(source, &Self::bound_stub_name(holder, fn_name, arity)))
                .filter(|&d_nr| d_nr != u32::MAX)
                .collect();
            if !stubs.is_empty() {
                return stubs;
            }
            return free();
        }
        let base = self.key_type_name(type_nr);
        let sig = Self::sig_type_name(&base, tp);
        // loft#850 — the mangled key spells the receiver's NAME, and a name is not a type.
        // Two packages may each declare a `Thing`, and both then register their methods
        // under `t_5Thing_go`; whichever import landed first owns that key in the caller's
        // name table. Asking by name alone therefore answers with the OTHER package's
        // method, whose `self` is a different def — reported downstream as the
        // unactionable `expected Thing, got Thing`, or, when a free function of the same
        // name was the right answer all along, by never reaching it.
        //
        // So each candidate is CHECKED against the receiver it must accept, and a
        // rejected one is looked up again in the type's OWN source, which is where the
        // right package's method lives. `method_receives` only rejects a demonstrably
        // foreign receiver, so a generic or stub candidate resolves exactly as before.
        // @FR-F-Recv — the receiver's OWN nullability is tried first and the other second.
        // A `τ?` receiver reaches `m(τ?)` when it is declared and falls back to `m(τ)` with
        // the `(N-Store)` warning; a `τ` receiver reaches `m(τ)` when it is declared and
        // falls back to `m(τ?)` for free, because `(N-Intro)` widens a present value into a
        // nullable slot at no cost.
        //
        // BOTH directions, not one.  With only `m(τ?)` declared, `x.area()` on a dense `x`
        // answered through the attribute table while the free `area(x)` asked here and was
        // refused as an unknown function — the two spellings of one call disagreeing in the
        // other direction, and a fallback list that named only
        // the nullable receiver's could not see it.
        //
        // The type's own source is consulted ONLY to replace a candidate this scope
        // answered with and that turned out to be foreign — never as a second place to
        // find a method the caller's scope does not have. That distinction is the whole
        // of loft#853: EVERY type has an own source, and for a builtin it is the stdlib,
        // so searching it unconditionally let a stdlib method on `text` outrank a
        // library's free function of the same name. `regex::split(pattern, input)` — a
        // free `fn split(text, text)` — resolved to the stdlib's `split(self: text,
        // separator: character)` and the published library stopped compiling, which the
        // freeze forbids. No candidate here means nothing to disambiguate, so the search
        // falls through to the free function below, as it did before loft#850.
        let optional = format!("{base}?");
        let spellings: [&String; 2] = if sig == base {
            [&base, &optional]
        } else {
            [&sig, &base]
        };
        let own_source = self.definitions[type_nr as usize].source;
        for spelling in spellings {
            let key = Self::mangle_method(spelling, fn_name);
            let d_nr = self.source_nr(source, &key);
            if d_nr == u32::MAX {
                continue;
            }
            if self.method_receives(d_nr, type_nr) {
                return vec![d_nr];
            }
            let own = self.source_nr(own_source, &key);
            if self.method_receives(own, type_nr) {
                return vec![own];
            }
        }
        let found = free();
        if !found.is_empty() {
            return found;
        }
        let dispatcher = self.enum_dispatcher(source, fn_name, type_nr);
        if dispatcher != u32::MAX {
            return vec![dispatcher];
        }
        // I9-prim: fall back to the `possible` operator map for built-in types.
        // Built-in operators use `add_op` (e.g. `OpLtInt`) rather than the method-style
        // `t_7integer_OpLt` convention.  Search `possible[fn_name]` for an operator whose
        // first parameter matches `tp`.
        if let Some(ops) = self.possible.get(fn_name) {
            for &op_nr in ops {
                if !self.def(op_nr).attributes.is_empty() && self.attr_type(op_nr, 0).is_equal(tp) {
                    return vec![op_nr];
                }
            }
        }
        Vec::new()
    }

    /// `@FR-F-Recv` — the dispatcher enum `e_nr` carries for the method `fn_name` of its variants,
    /// which `x.m()` reads off the enum's own table: `m(x)` reaches it wherever a variant's `m` is
    /// in scope.  It is made after the files that import the variants have bound their names, so
    /// no import brings it (loft#3422).  `u32::MAX` for none.
    fn enum_dispatcher(&self, source: u16, fn_name: &str, e_nr: u32) -> u32 {
        if self.def_type(e_nr) != DefType::Enum {
            return u32::MAX;
        }
        let a_nr = self.attr(e_nr, fn_name);
        if a_nr == usize::MAX {
            return u32::MAX;
        }
        let Type::Routine(d_nr) = *self.attr_type(e_nr, a_nr).base() else {
            return u32::MAX;
        };
        let in_scope = self.children_of(e_nr).any(|v| {
            let base = self.key_type_name(v);
            [base.clone(), format!("{base}?")]
                .iter()
                .any(|sp| self.source_nr(source, &Self::mangle_method(sp, fn_name)) != u32::MAX)
        });
        if in_scope && self.def(d_nr).synthetic == Some("enum_dispatcher") {
            d_nr
        } else {
            u32::MAX
        }
    }

    /// The argument types as DISPATCHED: `(F-Recv)`'s argument clause — a `both`/`self`
    /// overload pair takes uniform nullability, so when ANY argument is nullable every
    /// position is asked for as `τ?`, and null propagates regardless of position and of
    /// spelling (@PLN25 F1b(b); D-call-21 closed the method spelling).  An empty list has no
    /// receiver: the first position becomes `Unknown`, which asks for the free `n_<name>`.  A
    /// `null` literal stays `Null` in every position: an overload set RANKS it (it fits a
    /// `τ?` member as it is, loft#2081), and the ladder ([`Self::select`]) reads a leading
    /// `null` as no receiver itself.
    #[must_use]
    pub fn routed_types(&self, types: &[Type]) -> Vec<Type> {
        if types.is_empty() {
            return vec![Type::Unknown(0)];
        }
        let types = self.held_types(types);
        if types.iter().any(|t| matches!(t, Type::Optional(_))) {
            types
                .iter()
                .map(|t| {
                    if matches!(t, Type::Optional(_) | Type::Null) {
                        t.clone()
                    } else {
                        Type::optional(t.base().clone())
                    }
                })
                .collect()
        } else {
            types
        }
    }

    /// The argument types as the call HOLDS them, before any is lifted to `τ?` beside a nullable
    /// one ([`Self::routed_types`]).  `@FR-L-Null-Which` — a tagged `__nullable<S>` is a slot's
    /// spelling of `S?` (a vector element, a field linking one, `@C182`): the call is chosen by
    /// the `S?` its read gives.
    #[must_use]
    pub fn held_types(&self, types: &[Type]) -> Vec<Type> {
        types
            .iter()
            .map(|t| {
                self.tagged_pointer_type(t)
                    .map_or_else(|| t.clone(), |(_, p)| p)
            })
            .collect()
    }

    /// The definition a call resolves to by today's LADDER, given EVERY argument's type with
    /// the receiver first — the entry point for a name with no overload set, and the fallback
    /// when selection over one decided nothing (`parser::dispatch`).  The receiver is
    /// `types[0]` as routed ([`Self::routed_types`]), and [`Self::candidates`] over it must
    /// yield exactly one.
    #[must_use]
    pub fn select(&self, source: u16, fn_name: &str, types: &[Type]) -> u32 {
        let mut routed = self.routed_types(types);
        // A `null` literal first has no receiver: the ladder asks for the free `n_<name>`.
        if routed[0] == Type::Null {
            routed[0] = Type::Unknown(0);
        }
        match self.candidates(source, fn_name, &routed[0]).as_slice() {
            [one] => *one,
            _ => u32::MAX,
        }
    }

    /// The struct `S` a tagged `__nullable<S>` enum `syn` carries in its `Some` payload, or
    /// `None` for any other definition.
    #[must_use]
    pub fn nullable_payload_struct(&self, syn: u32) -> Option<u32> {
        if !self.def(syn).name.starts_with("__nullable<") {
            return None;
        }
        let some_d = self.variant_of(syn, "Some");
        if some_d == u32::MAX {
            return None;
        }
        let payload_attr = self.attr(some_d, "payload");
        if payload_attr == usize::MAX {
            return None;
        }
        match self.attr_type(some_d, payload_attr) {
            Type::Reference(struct_d, _) => Some(struct_d),
            _ => None,
        }
    }

    /// `@FR-L-Null-Which` — for a tagged `__nullable<S>` type, its enum and the pointer `S?`
    /// a read through its tag gives (with `tp`'s deps); `None` for any other type.
    #[must_use]
    pub fn tagged_pointer_type(&self, tp: &Type) -> Option<(u32, Type)> {
        let Type::Enum(syn, true, _) = tp else {
            return None;
        };
        let struct_d = self.nullable_payload_struct(*syn)?;
        let pointer = Type::Optional(Box::new(
            Type::Reference(struct_d, Deps::none()).with_deps_of(tp),
        ));
        Some((*syn, pointer))
    }

    /// The definition a BARE call `name(arg, …)` reaches: [`Self::select`] over the argument
    /// types as parsed.
    #[must_use]
    pub fn select_fn(&self, source: u16, fn_name: &str, types: &[Type]) -> u32 {
        self.select(source, fn_name, types)
    }

    /// The definition a METHOD call `x.m(arg, …)` reaches: [`Self::select`] with `dispatch`
    /// — the receiver's type carrying its nullability (`@FR-F-Recv`) — standing in for
    /// `types[0]`, which is the peeled receiver the call is emitted with.
    #[must_use]
    pub fn select_method(
        &self,
        source: u16,
        fn_name: &str,
        dispatch: &Type,
        types: &[Type],
    ) -> u32 {
        let mut with_receiver: Vec<Type> = Vec::with_capacity(types.len().max(1));
        with_receiver.push(dispatch.clone());
        with_receiver.extend_from_slice(types.get(1..).unwrap_or(&[]));
        self.select(source, fn_name, &with_receiver)
    }

    /// The ONE definition `fn_name` resolves to for a receiver of type `tp`, or `u32::MAX`
    /// when [`Self::candidates`] yields none — or more than one, which nothing here can
    /// choose between (a bound holder carrying the name at two arities).
    #[must_use]
    pub fn find_fn(&self, source: u16, fn_name: &str, tp: &Type) -> u32 {
        match self.candidates(source, fn_name, tp).as_slice() {
            [one] => *one,
            _ => u32::MAX,
        }
    }

    #[must_use]
    pub fn is_value_struct(&self, d_nr: u32) -> bool {
        self.value_structs.contains(&d_nr)
    }

    /// `@FR-L-CapScalar` (@C198) — is `tp`, an attribute of a closure record, a value struct
    /// held INLINE: the record's own copy (`Reference` with no deps), or the tagged slot of a
    /// `V?` (`__nullable<V>`)?  A shared capture is a `Reference` with the share marker.
    #[must_use]
    pub fn inline_value_capture(&self, tp: &Type) -> bool {
        // `@FR-N-Shape`: a `τ?` is τ's own layout, so the wrapper is peeled first.
        match tp.base() {
            Type::Enum(syn, true, _) => self
                .nullable_payload_struct(*syn)
                .is_some_and(|d| self.is_value_struct(d)),
            _ => matches!(tp.base(), Type::Reference(d, deps)
                if self.is_value_struct(*d) && deps.is_empty()),
        }
    }

    /// @PLN99 Arc A completion — resolve ONLY a user-defined operator METHOD
    /// (`t_<len><Type>_<fn>`, under either nullability, `@FR-F-Recv`), and NOTHING ELSE: no
    /// `n_<fn>` global, no `possible`-map / built-in fallback.  `call_op` calls this
    /// BEFORE its built-in `possible` loop so a first-grade struct's OWN operator wins
    /// over built-in reference-identity (`==`) and conversion-coercion (`a - b` when a
    /// `T → integer` conversion exists).  Returns `u32::MAX` when the type has no such
    /// method — the caller then runs the built-in loop unchanged (integer/float/text
    /// operators live in `possible`, never as `t_` methods, so they are unaffected).
    #[must_use]
    pub fn find_op_method(&self, source: u16, fn_name: &str, tp: &Type) -> u32 {
        self.find_plain_method(source, &Self::op_key(fn_name), tp)
    }

    /// A method of `tp`'s type under exactly `fn_name` — for an operator form the PLAIN method
    /// a program wrote, which `(Op-Mark)`'s hint names; `find_op_method` asks for the operator.
    #[must_use]
    pub fn find_plain_method(&self, source: u16, fn_name: &str, tp: &Type) -> u32 {
        let type_nr = self.referent_def_nr(tp);
        if type_nr == u32::MAX {
            return u32::MAX;
        }
        // `@FR-F-Recv` — the receiver's own nullability first, then the other, as a call
        // `a.m(b)` finds its method: a `τ` operand reaches `operator ⊕(self: τ?)` for free
        // (`(N-Intro)`), and a `τ?` one falls back to `self: τ`.
        let base = self.key_type_name(type_nr);
        let sig = Self::sig_type_name(&base, tp);
        let other = if sig == base {
            format!("{base}?")
        } else {
            base
        };
        for spelling in [&sig, &other] {
            let d_nr = self.source_nr(source, &Self::mangle_method(spelling, fn_name));
            if d_nr != u32::MAX {
                return d_nr;
            }
        }
        u32::MAX
    }

    /**
    Add a new operator
    # Panics
    When operators are not scanned correctly.
    */
    pub fn add_op(&mut self, lexer: &mut Lexer, fn_name: &str, arguments: &[Argument]) -> u32 {
        let d_nr = self.add_def(fn_name, lexer.pos(), DefType::Function);
        for a in arguments {
            let a_nr = self.add_attribute(lexer, d_nr, &a.name, a.typedef.clone());
            self.definitions[d_nr as usize].attributes[a_nr].mutable = !a.constant;
            self.definitions[d_nr as usize].attributes[a_nr].constant = a.constant;
            self.definitions[d_nr as usize].attributes[a_nr].name_made = a.name_made;
            self.set_attr_value(d_nr, a_nr, a.default.clone());
        }
        if self.def(d_nr).is_operator() {
            for op in OPERATORS {
                if op_family_member(&self.def(d_nr).name, op) {
                    if !self.possible.contains_key(*op) {
                        self.possible.insert((*op).to_string(), Vec::new());
                    }
                    self.possible.get_mut(*op).unwrap().push(d_nr);
                }
            }
        }
        d_nr
    }

    /// Point every `Type::Unknown(n)` whose def has since become real at that real type.
    ///
    /// An in-file forward reference resolves by ADOPTION: the name becomes a
    /// `DefType::Unknown` stub, and the later declaration upgrades that stub in place,
    /// same def number. Nothing then rewrites the `Type::Unknown(stub)` values already
    /// stored — the mechanism that would, `rewrite_unknown_refs`, only runs for the
    /// cross-file import case, whose list is empty for a single file. It works anyway,
    /// because pass 2 RE-PARSES every type position with the declaration now visible.
    ///
    /// That leaves exactly one hole, and it is the one loft#944 fell into: a type frozen
    /// by an `if self.first_pass` guard is never re-parsed, so it keeps the pass-1 stub
    /// forever. A function's `returned` is set only in pass 1, so `fn mk() -> (integer, Q)`
    /// with `Q` declared below held `(integer, unknown)` while its body produced
    /// `(integer, Q)` — the two spellings of one type, unable to meet.
    ///
    /// Run at the end of pass 1, once every declaration has been seen. Defs that were
    /// never stubs have no `Unknown(n)` pointing at them, so this is inert for them.
    /// Note that `d_nr` was a forward-reference stub and has just been upgraded in place.
    ///
    /// Recorded at the moment it happens rather than inferred afterwards, because after the
    /// fact an adopted stub is indistinguishable from any other real def — and the
    /// difference matters: a generic template's type VARIABLE is also a def carrying
    /// `Type::Unknown`, and sweeping those rewrote `vector<T>` to a concrete type and took
    /// the whole stdlib down with `expected vector<text>, got vector<T>`.
    pub fn note_stub_adopted(&mut self, d_nr: u32) {
        self.adopted_stubs.push(d_nr);
        // The declaring source now owns that definition: a private import that bound its
        // stub must not hide the declaration from this source's importers (@C98).
        if let Some(keys) = self.private_imports.get_mut(&self.source) {
            keys.retain(|_, (def, _)| *def != d_nr);
        }
    }

    /// How many stubs have been adopted this pass: taken before a declaration, it lets
    /// [`Data::adopted_since`] name the stubs that one declaration adopted.
    #[must_use]
    pub fn adopted_stub_count(&self) -> usize {
        self.adopted_stubs.len()
    }

    /// The stubs adopted since `adopted_stub_count` answered `from`.
    #[must_use]
    pub fn adopted_since(&self, from: usize) -> &[u32] {
        self.adopted_stubs.get(from..).unwrap_or(&[])
    }

    pub fn resolve_adopted_stubs(&mut self, lexer: &mut Lexer) -> Vec<(u32, Type)> {
        let adopted = self.rewrite_adopted_stubs(lexer);
        self.adopted_stubs.clear();
        adopted
    }

    /// `@FR-F-Order` — [`Data::resolve_adopted_stubs`]'s rewrite with the adoptions kept, for
    /// the end of the header sweep: a type declared there after a signature named it (its
    /// file is later in a `use` cycle) is the type that signature means before any body is
    /// read.  Between the passes the same rewrite finds nothing left and hands the list on.
    pub fn rewrite_adopted_stubs(&mut self, lexer: &mut Lexer) -> Vec<(u32, Type)> {
        // Not a stub a GENERIC struct adopted: its target would be the bare template, where
        // each use names an instance whose arguments the paths that read them resolve
        // (@PLN165 D7).
        let adopted: Vec<(u32, Type)> = self
            .adopted_stubs
            .clone()
            .into_iter()
            .filter(|d| self.definitions[*d as usize].def_type != DefType::TypeTemplate)
            .map(|d| (d, self.definitions[d as usize].returned.clone()))
            .filter(|(_, ret)| !matches!(ret, Type::Unknown(_)))
            .collect();
        for (stub_nr, target) in &adopted {
            let (stub_nr, target) = (*stub_nr, target.clone());
            for d_nr in 0..self.definitions.len() {
                // Deliberately NOT `definitions[d].returned` for a function.  Pass 2
                // re-parses a signature and recomputes its return type in full — including
                // the tuple-return PROMOTION to `Reference(__tuple<…>)`, which asks whether
                // an element carries a lifetime concern and therefore answered "no" while
                // the member was unresolved.  Patching the member here would leave the
                // promotion undone and, worse, hide the fact that it was: `parse_function`
                // re-stores its result exactly when what pass 1 stored was unresolved, and
                // a swept type is no longer unresolved.  That silently produced an
                // unpromoted `-> (integer, ref(Q))` — which the interpreter tolerated and
                // `--native` read back as 0.  Sweep only what pass 2 does NOT recompute.
                for attr in &mut self.definitions[d_nr].attributes {
                    if let Some(new_ty) = Self::rewrite_type_opt(&attr.typedef, stub_nr, &target) {
                        attr.typedef = new_ty;
                    }
                }
                // …except that "pass 2 re-parses a signature" is not what `parse_function`
                // does: it stores `returned` on pass 1 only.  The TUPLE case above is why a
                // swept tuple return is unsound, and `promote_forward_tuple_returns` redoes
                // its promotion with the members resolved (`@FR-F-Order`); a stub NESTED in any other return (`-> vector<Memo>` with `Memo`
                // declared below) has no promotion to redo and nothing else re-resolves it
                // — `fill_all` peels only a bare `Unknown` and its `?`.  Left in place, every
                // caller read the call as `vector<unknown>`: `for m in chains(k) { m.name }`
                // was refused and `v = chains(k);` broke the statement after it (loft#2497).
                if self.definitions[d_nr].def_type == DefType::Function {
                    let ret = &self.definitions[d_nr].returned;
                    // Rewrite only a return that names this stub: `rewrite_type_opt` builds a
                    // fresh argument list for a function type even when nothing in it
                    // changes, which cost the cold stdlib parse an allocation.
                    if !matches!(ret.base(), Type::Unknown(_))
                        && ret.any_node(
                            &mut |t| matches!(t.base(), Type::Unknown(n) if *n == stub_nr),
                        )
                        && !ret.any_node(&mut |t| matches!(t.base(), Type::Tuple(_)))
                        && let Some(new_ty) = Self::rewrite_type_opt(ret, stub_nr, &target)
                    {
                        self.definitions[d_nr].returned = new_ty;
                    }
                }
                // …and the function's variable table, which the two-pass parser
                // pre-populates in pass 1.  A local declared with a forward-referenced
                // type sits there as `Unknown(stub)`, and pass 2 — which resolves the name
                // — is refused by `change_var_type` for disagreeing with its own pass-1
                // slot.  Same rewrite, third place the type is stored.
                self.definitions[d_nr]
                    .variables
                    .resolve_unknown_stub(stub_nr, &target);
            }
        }
        // A tuple whose member was the stub could not register its `__tuple<…>` struct
        // while the member was unresolved — `tuple_def` refuses that, because both the
        // name and the frozen layout come from the members' spellings.  The members are
        // final now, so mint it here.  A STRUCT FIELD needs this and cannot get it any
        // other way: declarations are parsed in pass 1 only, so nothing re-parses
        // `struct W { t: (integer, Q) }` to ask again, and `fill_database` then reported
        // `field 't' of 'W' has no storage in that type's layout`.
        for d_nr in 0..self.definitions.len() {
            let ret = self.definitions[d_nr].returned.clone();
            self.ensure_tuple_defs(lexer, &ret);
            for a_nr in 0..self.definitions[d_nr].attributes.len() {
                let ty = self.definitions[d_nr].attributes[a_nr].typedef.clone();
                self.ensure_tuple_defs(lexer, &ty);
            }
        }
        adopted
    }

    /// Does `t`, anywhere inside it, still name a type that has not resolved?
    ///
    /// A forward reference parses as `Type::Unknown(stub)` and stays that way until the
    /// declaration adopts the stub. Any DERIVED artefact keyed on a type's spelling — a
    /// synthetic def name, a frozen layout — must wait for that, so it needs the question
    /// asked through wrappers and member lists rather than at the top level. Walks via
    /// [`Type::for_each_child`], the one place that knows which variants carry children,
    /// so a new variant inherits the answer instead of quietly returning `false`.
    #[must_use]
    pub fn type_has_unresolved(t: &Type) -> bool {
        if matches!(t, Type::Unknown(_)) {
            return true;
        }
        let mut found = false;
        t.for_each_child(&mut |c| {
            if Self::type_has_unresolved(c) {
                found = true;
            }
        });
        found
    }

    /// Register the synthetic `__tuple<…>` struct for every tuple inside `tp`.
    ///
    /// A tuple is stored as that struct, and everything needing its record shape —
    /// `type_def_nr`, `type_elm`, `fill_database` — resolves it by NAME.  A DECLARED
    /// tuple registers it the moment the type is parsed (`sub_type`, `parse_type_full`),
    /// so only an INFERRED one can be missing: `v = [(7, 8)]` names no type anywhere,
    /// and neither does `t = (7, 8); v = [t]`.  The lookup then answered `u32::MAX` and
    /// the literal was refused outright — "cannot build this record — its type never
    /// resolved" (loft#943).
    ///
    /// Nested tuples register inside-out, because `tuple_def` sizes each member from
    /// that member's own def.  A tuple with an unresolved member registers nothing —
    /// `tuple_def` refuses it there, which is the one home for that rule (loft#944).
    /// Idempotent.
    pub fn ensure_tuple_defs(&mut self, lexer: &mut Lexer, tp: &Type) {
        match tp {
            Type::Tuple(elems) => {
                for inner in elems {
                    self.ensure_tuple_defs(lexer, inner);
                }
                self.tuple_def(lexer, elems);
            }
            Type::Vector(inner, _) | Type::RefVar(inner) | Type::Optional(inner) => {
                self.ensure_tuple_defs(lexer, inner);
            }
            _ => {}
        }
    }

    /// Get a vector definition. This is a record with a single field pointing towards this vector.
    /// We need this definition as the primary record of a database holding a vector and its child records/vectors.
    pub fn vector_def(&mut self, lexer: &mut Lexer, tp: &Type) -> u32 {
        // The element type has to have a record shape before this def can point at it:
        // `parent` below is `type_def_nr(tp)`, and the literal that built this vector
        // reaches `new_record` with the same lookup.  An inferred tuple element is the
        // one shape that arrives unregistered (loft#943).
        self.ensure_tuple_defs(lexer, tp);
        // The wrapper is GLOBAL (source 0, below), so its field type keeps the element's shape
        // and none of its deps: a dep is a variable of the frame that asked first
        // (`[for x in vi { x }]` asks with `x`'s `ref(__tuple<…>)["_vector_1"]`), and in any
        // other frame that number names nothing or an unrelated local (loft#666's hazard,
        // `Type::without_deps`).
        let elm = tp.without_deps();
        let tp = &elm;
        let fld_tp = Type::Vector(Box::new(tp.clone()), Deps::none());
        let mut fld = fld_tp.name(self);
        let mut named = self.def_nr(&fld);
        if named != u32::MAX && !self.is_vector_of(named, tp) {
            // Another type of the element's name has the plain one here: a program's `Ch`
            // beside a library's.
            fld = self.apart_vector_name(tp);
            named = self.def_nr(&fld);
        }
        if named == u32::MAX {
            let d = self.add_def(&fld, lexer.pos(), DefType::Vector);
            self.definitions[d as usize].returned = fld_tp;
            let owner = self.type_def_nr(tp);
            self.set_parent(d, owner);
        }
        let name = self.vector_wrapper_name(tp);
        let d_nr = self.def_nr(&name);
        if d_nr == u32::MAX {
            let vd = self.add_def(&name, lexer.pos(), DefType::Struct);
            // Also register globally (source=0) so other files can find it.
            self.def_names.insert_if_absent(&name, STD_SOURCE, vd);
            // This synthetic wrapper is global, not owned by the file that
            // happened to first request it.  Stamp `source = 0` so a cache
            // reload's `rebuild_indices` (which keys `def_names` on each def's
            // own `source`) reproduces the global `(name, 0)` binding — without
            // it, `name_type(name, other_source)` returns `u16::MAX` after a
            // warm start and codegen emits `OpDatabase(db_tp=u16::MAX)`.
            let requested_from = self.definitions[vd as usize].source;
            self.definitions[vd as usize].source = 0;
            // …and drop the binding `add_def` just made under the REQUESTING
            // source, which the line above has made a lie: the def now lives at
            // source 0, so `(name, requesting_source)` is a cross-source alias
            // nothing records and nothing can replay.
            //
            // Harmless while the table only grows — every lookup finds the
            // global binding anyway. It bites on a REBUILD: `rebuild_indices`
            // reconstructs `def_names` from each definition's own source, so it
            // reproduces `(name, 0)` and not the stale one, and @PLN120's
            // rollback guard correctly reports an alias that went missing. A
            // library `pub fn` returning `vector<SomeStruct>` is what first
            // reached it — @PLN119 arc F's `engine_host::turn() -> Turn` — and
            // it took down a live-reload session on the first bad edit.
            if requested_from != STD_SOURCE {
                self.def_names.remove(&name, requested_from);
            }
            self.add_attribute(
                lexer,
                vd,
                "vector",
                Type::Vector(Box::new(tp.clone()), Deps::none()),
            );
            vd
        } else {
            d_nr
        }
    }

    /// P189 — register a synthetic struct definition for a tuple type
    /// shape `(T1, T2, ...)`.  Each tuple shape resolves to a single
    /// struct with attributes named `_0`, `_1`, ... so the rest of the
    /// type system (vector storage, field access, fill_database) can
    /// treat tuple-as-vector-element identically to struct-as-vector-element.
    ///
    /// Idempotent: returns the existing def_nr on subsequent calls
    /// for the same tuple shape.
    /// The spelling a tuple MEMBER is stored under — `@FR-L-Tuple`, loft#1503.
    ///
    /// A `Type::Reference` carries a dep list, and four sites read a NON-EMPTY one as
    /// *"this attribute holds a 12-byte `DbRef` sharing the source record"* rather than the
    /// record inline. That marker belongs to the closure-record attributes, whose own
    /// comment says user code always has empty deps — which stopped being true when a tuple
    /// member could be inferred from a local, since the inferred member type carries a dep on
    /// that local while the ANNOTATED spelling of the same tuple carries none.
    ///
    /// [`Self::tuple_def`] names the synthetic def from `Type::name`, which omits deps, so
    /// both spellings resolve to ONE def — while its attributes were registered from whichever
    /// spelling arrived first, giving one name two layouts (`__tuple<S,integer>` at 16 bytes
    /// with the member inline, or at 20 with a `DbRef`). Reads through the other spelling then
    /// answered `null`, a `DbRef`'s words as an integer, or an ICE.
    ///
    /// Canonicalising here is what keeps the two derivations in step: the NAME already drops
    /// deps, so the LAYOUT must drop them too. A tuple member is an ordinary struct field
    /// (`(L-Tuple)`: a tuple is a synthetic struct; `(T-Ref-El)`: a member is read at its own
    /// offset the way a field is), and an ordinary struct field of struct type stores the
    /// record inline — so inline is the model both spellings converge on.
    ///
    /// The dep is a LIFETIME fact and is untouched on the variable's own type; only the
    /// storage spelling is normalised.
    /// ⚠ A `u16::MAX` in the list is not a lifetime dep at all — it is the pointer/share
    /// MARKER, which is how an explicitly written `reference<T>` spells itself, and `(L-Ref)`
    /// keeps that a 4-byte record pointer rather than inline bytes.  A tuple type written in
    /// the source refuses a `reference<T>` member (`@FR-H-RefElem`), but a marked type can
    /// still arrive here through a substitution, and stripping the marker would inline its
    /// target.  So the normalisation applies to an INFERRED dep list only, and a marked list
    /// is left exactly as written.
    pub fn tuple_member_stored(t: &Type) -> Type {
        // `@FR-T-Record`, `@FR-L-Tuple` — a stored tuple's global `__tuple<…>` record owns its
        // inline members, so frame-local deps on `text`, collections, records, enums, functions
        // and nested tuples never enter the shared definition; only the `u16::MAX` pointer/share
        // marker on `Reference` (`@FR-L-Ref`) is a layout property and stays.
        match t {
            Type::Text(_) => Type::Text(Deps::none()),
            Type::Reference(d, deps) if !deps.is_empty() && !deps.contains(&u16::MAX) => {
                Type::Reference(*d, Deps::none())
            }
            Type::Enum(d, is_ref, _) => Type::Enum(*d, *is_ref, Deps::none()),
            Type::Index(d, keys, _) => Type::Index(*d, keys.clone(), Deps::none()),
            Type::Radix(d, keys, _) => Type::Radix(*d, keys.clone(), Deps::none()),
            Type::Trie(d, key, _) => Type::Trie(*d, key.clone(), Deps::none()),
            Type::Hash(d, keys, _) => Type::Hash(*d, keys.clone(), Deps::none()),
            Type::Sorted(d, keys, _) => Type::Sorted(*d, keys.clone(), Deps::none()),
            Type::Vector(elem, _) => {
                Type::Vector(Box::new(Self::tuple_member_stored(elem)), Deps::none())
            }
            Type::Function(params, ret, _, consts) => Type::Function(
                params.iter().map(Self::tuple_member_stored).collect(),
                Box::new(Self::tuple_member_stored(ret)),
                Deps::none(),
                *consts,
            ),
            Type::RefVar(inner) => Type::RefVar(Box::new(Self::tuple_member_stored(inner))),
            Type::Optional(inner) => {
                let base = Self::tuple_member_stored(inner);
                if &base == inner.as_ref() {
                    t.clone()
                } else {
                    Type::Optional(Box::new(base))
                }
            }
            Type::Tuple(elems) => {
                Type::Tuple(elems.iter().map(Self::tuple_member_stored).collect())
            }
            _ => t.clone(),
        }
    }

    /// Normalize member-level frame deps on a tuple (or nullable-in-flight tuple) element type via
    /// [`Self::tuple_member_stored`], leaving non-tuple types untouched.
    pub fn normalize_stored_tuple_type(t: &Type) -> Type {
        if matches!(t.base(), Type::Tuple(_)) {
            Self::tuple_member_stored(t)
        } else {
            t.clone()
        }
    }

    /// @PLN165 D3 — the instance of the type template `template` at `args` (`Box<integer>`):
    /// an ordinary struct whose fields are the template's with every variable replaced by its
    /// argument, laid out and emitted as its hand-written twin would be.  `tuple_def`'s four
    /// properties hold: NAMED from the arguments' identity spellings, so two widths or two
    /// element types are two instances and two dep lists are one (F12); IDEMPOTENT; DEFERRED
    /// (`u32::MAX`) while an argument is unresolved or still names a type variable — the
    /// pass-2 call mints it with final arguments (F11); REGISTERED for every source.  The
    /// instance records `(template, args)` on its definition (`instance_of`,
    /// `instance_args`).  `u32::MAX` too for an argument count the template does not take;
    /// the caller reports that.  An instance is an ordinary type: @FR-G-Type.
    pub fn instance_def(&mut self, lexer: &mut Lexer, template: u32, args: &[Type]) -> u32 {
        // A template refused at its declaration (`D-Regular`, @FR-G-Regular) has no instances to mint.
        if self.refused_type_templates.contains(&template) {
            return u32::MAX;
        }
        let params = self.definitions[template as usize].type_params.clone();
        // `never` is a poisoned site's type, not an argument: no instance holds one.
        // An argument mentioning a type variable mints an OPEN instance (@PLN165 D5,
        // `is_open_instance`), which is never laid out.
        if params.len() != args.len()
            || args.iter().any(Self::type_has_unresolved)
            || args.iter().any(|a| matches!(a.base(), Type::Never))
        {
            return u32::MAX;
        }
        let args: Vec<Type> = args.iter().map(Type::without_deps).collect();
        let spelled: Vec<String> = args.iter().map(|a| self.identity_spelling(a)).collect();
        // The template by its identity too: an instance lives in the standard library's
        // namespace, so two libraries each declaring a `Box<T>` minted one `Box<integer>`.
        let name = format!(
            "{}<{}>",
            self.declared_identity(template),
            spelled.join(",")
        );
        if let Some(nr) = self.def_names.get(&name, STD_SOURCE) {
            // Re-entrant through the field being added (`t: vector<Lst<T>>` names this very
            // instance), so an instance already being caught up is answered as it stands.
            if self.is_open_instance(nr) && self.catching_up.with(|c| c.insert(nr)) {
                let bindings: Vec<(u32, Type)> = params.iter().copied().zip(args).collect();
                self.catch_up_open_instance(lexer, template, nr, &bindings);
                self.catching_up.with(|c| c.remove(&nr));
            }
            return nr;
        }
        // Termination (@PLN165 D7): a template mentioning itself IRREGULARLY
        // (`Bad<vector<T>>` inside `Bad<T>`) has no finite set of instances, and closing its
        // fields would mint deeper ones forever.  The declaration refuses it (`D-Regular`);
        // this bound is what keeps the compiler finite until that report is read.
        if name.matches('<').count() > Self::MAX_INSTANCE_NESTING {
            return u32::MAX;
        }
        let position = self.definitions[template as usize].position;
        let enum_mixed = match self.definitions[template as usize].returned.base() {
            Type::Enum(_, mixed, _) => Some(*mixed),
            _ => None,
        };
        let kind = if enum_mixed.is_some() {
            DefType::Enum
        } else {
            DefType::Struct
        };
        let d = self.add_def(&name, &position, kind);
        self.def_names.insert_if_absent(&name, STD_SOURCE, d);
        self.definitions[d as usize].source = STD_SOURCE;
        self.definitions[d as usize].returned = match enum_mixed {
            Some(mixed) => Type::Enum(d, mixed, Deps::none()),
            None => Type::Reference(d, Deps::none()),
        };
        self.definitions[d as usize].instance_of = template;
        self.definitions[d as usize].instance_args.clone_from(&args);
        let bindings: Vec<(u32, Type)> = params.iter().copied().zip(args).collect();
        if enum_mixed.is_some() {
            self.fill_enum_instance(lexer, template, d, &bindings);
            return d;
        }
        for f in &self.template_fields(template) {
            self.copy_instance_field(lexer, d, f, &bindings);
        }
        d
    }

    /// An instance of a generic ENUM (@PLN165 D8) is the enum and each of its variants, minted
    /// together: the variant list (`Dot`, `Line`, … with their discriminants, as
    /// `parse_enum_values` records it) and one variant definition per template variant, its
    /// payload fields closed to the instance.  The variants keep their bare names — first-wins,
    /// as every `__nullable<S>` has its own `Null` and `Some` — and are found through their
    /// enum (`variant_of`), which is how a variant in context resolves.
    fn fill_enum_instance(
        &mut self,
        lexer: &mut Lexer,
        template: u32,
        d: u32,
        bindings: &[(u32, Type)],
    ) {
        let list = self.definitions[template as usize].attributes.clone();
        for a in list
            .iter()
            .filter(|a| matches!(a.typedef.base(), Type::Enum(e, _, _) if *e == template))
        {
            let Type::Enum(_, variant_mixed, _) = *a.typedef.base() else {
                continue;
            };
            let a_nr = self.add_attribute(
                lexer,
                d,
                &a.name,
                Type::Enum(d, variant_mixed, Deps::none()),
            );
            self.definitions[d as usize].attributes[a_nr].constant = true;
            self.definitions[d as usize].attributes[a_nr].value = a.value.clone();
        }
        let variants: Vec<u32> = self
            .children_of(template)
            .filter(|&c| self.def_type(c) == DefType::EnumValue)
            .collect();
        let position = self.definitions[d as usize].position;
        for v in variants {
            let vname = self.definitions[v as usize].name.clone();
            let vd = self.add_def(&vname, &position, DefType::EnumValue);
            self.definitions[vd as usize].source = STD_SOURCE;
            self.set_parent(vd, d);
            // As its template variant says: a payload variant is `Enum(_, true)`, and a unit
            // variant of a mixed enum takes its parent's form (`parse_enum_values`).
            let variant_mixed = matches!(
                self.definitions[v as usize].returned.base(),
                Type::Enum(_, true, _)
            );
            self.definitions[vd as usize].returned = Type::Enum(d, variant_mixed, Deps::none());
            let fields = self.definitions[v as usize].attributes.clone();
            for f in &fields {
                self.copy_instance_field(lexer, vd, f, bindings);
            }
        }
    }

    /// `@FR-G-Regular` — give an OPEN instance the template fields it lacks.  A template that
    /// names itself regularly (`t: vector<Lst<T>>` inside `Lst<T>`) mints its open instance
    /// while its own declaration is still being read, so the instance copied a variant before
    /// that variant had the field: `match l { Cons { t } … }` inside `fn f<T>(l: Lst<T>)` read
    /// "variant Cons has no field 't'".  An open instance is never laid out, so
    /// adding the missing fields when it is named again is safe; a closed one is minted after
    /// the declaration and is complete.
    fn catch_up_open_instance(
        &mut self,
        lexer: &mut Lexer,
        template: u32,
        d: u32,
        bindings: &[(u32, Type)],
    ) {
        let has = |data: &Self, owner: u32, field: &str| {
            data.definitions[owner as usize]
                .attributes
                .iter()
                .any(|a| a.name == field)
        };
        if self.definitions[d as usize].def_type == DefType::Enum {
            let variants: Vec<u32> = self
                .children_of(template)
                .filter(|&c| self.def_type(c) == DefType::EnumValue)
                .collect();
            for v in variants {
                let vname = self.definitions[v as usize].name.clone();
                let Some(vd) = self
                    .children_of(d)
                    .find(|&c| self.definitions[c as usize].name == vname)
                else {
                    continue;
                };
                for f in &self.definitions[v as usize].attributes.clone() {
                    if !has(self, vd, &f.name) {
                        self.copy_instance_field(lexer, vd, f, bindings);
                    }
                }
            }
            return;
        }
        for f in &self.template_fields(template) {
            if !has(self, d, &f.name) {
                self.copy_instance_field(lexer, d, f, bindings);
            }
        }
    }

    /// A generic struct's FIELDS, which each instance copies — not its method members, which
    /// stay on the template, where a method call on any instance finds them (@PLN165 D6).
    fn template_fields(&self, template: u32) -> Vec<Attribute> {
        self.definitions[template as usize]
            .attributes
            .iter()
            .filter(|a| !matches!(a.typedef.base(), Type::Routine(_)))
            .cloned()
            .collect()
    }

    /// Deeper than this an instance's arguments stop being spelled — the bound behind
    /// `D-Regular` (see [`Data::instance_def`]).
    const MAX_INSTANCE_NESTING: usize = 48;

    /// Give instance `d` the template field `f`: its type with the instance's bindings applied
    /// and every open instance in it closed ([`Data::close_open`]), and the field's flags.
    fn copy_instance_field(
        &mut self,
        lexer: &mut Lexer,
        d: u32,
        f: &Attribute,
        bindings: &[(u32, Type)],
    ) {
        let tp = self.close_open(lexer, &f.typedef, bindings);
        // A field that holds a TUPLE needs its record before the instance is laid out, as a
        // declared struct's tuple field has it from its parse: missing, the layout waited for
        // it (`lay_out_late`) and the record took an id after unrelated types, while the
        // generated `init()` creates it with the instance's fields — every id past it
        // disagreed on `--native` (a `W<integer>` with `p: (T, T)`).  Innermost first.
        let mut tuples: Vec<Vec<Type>> = Vec::new();
        tp.any_node(&mut |t| {
            if let Type::Tuple(elems) = t.base() {
                tuples.push(elems.clone());
            }
            false
        });
        for elems in tuples.into_iter().rev() {
            self.tuple_def(lexer, &elems);
        }
        let a_nr = self.add_attribute(lexer, d, &f.name, tp);
        let a = &mut self.definitions[d as usize].attributes[a_nr];
        a.mutable = f.mutable;
        a.constant = f.constant;
        a.const_field = f.const_field;
        a.pub_field = f.pub_field;
        a.value_const = f.value_const;
        a.init = f.init;
        a.nullable = f.nullable;
        a.hidden = f.hidden;
        a.name_made = f.name_made;
        a.value = f.value.clone();
        a.check = f.check.clone();
        a.check_message = f.check_message.clone();
    }

    /// `tp` with `bindings` applied and every OPEN instance in it closed — replaced by the
    /// instance its arguments name once the bindings decide them (@PLN165 D7).  An instance's
    /// fields are its template's through this: `Tree<text>`'s `kids: vector<Tree<T>>` is
    /// `vector<Tree<text>>`.  Regular recursion ends because `instance_def` registers a name
    /// before it fills the fields, so `Tree<text>` inside `Tree<text>` finds itself.  An
    /// argument still mentioning a variable afterwards keeps an open instance.
    pub fn close_open(&mut self, lexer: &mut Lexer, tp: &Type, bindings: &[(u32, Type)]) -> Type {
        // The open instances the type WRITES — collected before the bindings apply, because
        // one a binding brings in (`T ↦ Box<T>` for `Box<Box<T>>`'s field `v: T`) is already
        // the answer: closing it again under the same bindings recursed without end.
        let tp = tp.clone();
        let mut opens: Vec<u32> = Vec::new();
        tp.any_node(&mut |t| {
            if let Type::Reference(r, _) | Type::Enum(r, _, _) = t.base()
                && self.is_open_instance(*r)
                && !opens.contains(r)
            {
                opens.push(*r);
            }
            false
        });
        let mut pairs: Vec<(u32, Type)> = Vec::new();
        for o in opens {
            let args: Vec<Type> = self.definitions[o as usize]
                .instance_args
                .clone()
                .iter()
                .map(|a| self.close_open(lexer, a, bindings))
                .collect();
            let closed = self.close_instance(lexer, o, &args);
            if closed != u32::MAX && closed != o {
                pairs.push((o, Type::Reference(closed, Deps::none())));
            }
        }
        // At once: an instance's arguments may be the template's own variables in another
        // order (`Pair<V, K>` inside `Pair<K, V>`).
        pairs.extend(self.element_bindings(lexer, bindings));
        pairs.extend(bindings.iter().cloned());
        tp.substitute_simultaneous(&pairs)
    }

    /// Does `tp` still name something unresolved — a forward stub, or a generic struct's bare
    /// TEMPLATE, which is never a type (a stub inside `reference<…>` is adopted as the
    /// template before its arguments can be read, @PLN165 D7)?
    #[must_use]
    pub fn names_unresolved(&self, tp: &Type) -> bool {
        tp.any_node(&mut |t| match t.base() {
            Type::Unknown(_) => true,
            Type::Reference(d, _) => {
                (*d as usize) < self.definitions.len()
                    && self.definitions[*d as usize].def_type == DefType::TypeTemplate
            }
            _ => false,
        })
    }

    /// Give every instance of `template` the fields the template gained after it was minted —
    /// an instance its OWN declaration mints (`Tree<T>` in `kids: vector<Tree<T>>`) copied
    /// only the fields parsed before that mention — and re-close a field that was a forward
    /// stub when it was copied (@PLN165 D7).
    ///
    /// An ENUM template's fields are its variants' (loft#2171): its open instance, minted by a
    /// variant's own field (`Node { left: reference<Tree<T>> }`), copied that variant before
    /// the field, and was caught up only when something named it again — a generic function
    /// over `Tree<T>` on pass 1, the field itself on pass 2 — so a program with no such function
    /// laid the variant out with one field on pass 1 and two on pass 2 (the H5 contract).
    pub fn refresh_instances(&mut self, lexer: &mut Lexer, template: u32) {
        let params = self.definitions[template as usize].type_params.clone();
        if matches!(
            self.definitions[template as usize].returned.base(),
            Type::Enum(..)
        ) {
            for d in 0..self.definitions() {
                if self.definitions[d as usize].instance_of == template {
                    let args = self.definitions[d as usize].instance_args.clone();
                    let bindings: Vec<(u32, Type)> = params.iter().copied().zip(args).collect();
                    self.catch_up_open_instance(lexer, template, d, &bindings);
                }
            }
            return;
        }
        let fields = self.template_fields(template);
        for d in 0..self.definitions() {
            if self.definitions[d as usize].instance_of != template {
                continue;
            }
            let args = self.definitions[d as usize].instance_args.clone();
            let bindings: Vec<(u32, Type)> = params.iter().copied().zip(args).collect();
            for f in &fields {
                let a = self.attr(d, &f.name);
                if a == usize::MAX {
                    self.copy_instance_field(lexer, d, f, &bindings);
                } else if self.names_unresolved(&self.definitions[d as usize].attributes[a].typedef)
                {
                    // A field whose template type was a forward stub when the instance was
                    // minted: closed again from the template's resolved field.
                    let tp = self.close_open(lexer, &f.typedef, &bindings);
                    self.definitions[d as usize].attributes[a].typedef = tp;
                }
            }
        }
    }

    /// `@FR-G-Key` — the name a tuple shape's record is registered under:
    /// `__tuple<integer,text>`.  A member that names a library's record or enum — itself,
    /// behind `?` or `&`, or as a vector's element — spells it `x_lib::Fill`, so two
    /// libraries' types of one name give two records; every other member keeps its key name.  The record's member types are what
    /// reads its members, so one record for both shapes read the second library's values
    /// through the first one's layout (loft#2933).
    #[must_use]
    pub fn tuple_key(&self, types: &[Type]) -> String {
        let members: Vec<String> = types.iter().map(|t| self.tuple_member_key(t)).collect();
        format!("__tuple<{}>", members.join(","))
    }

    /// One member of `tuple_key`: the key name, a library's type at a leaf qualified.
    fn tuple_member_key(&self, t: &Type) -> String {
        match t {
            Type::Optional(inner) => format!("{}?", self.tuple_member_key(inner)),
            Type::Rewritten(inner) => self.tuple_member_key(inner),
            Type::RefVar(inner) => format!("&{}", self.tuple_member_key(inner)),
            Type::Vector(inner, _) if !matches!(inner.base(), Type::Unknown(_)) => {
                format!("vector<{}>", self.tuple_member_key(inner))
            }
            Type::Enum(d, _, _) | Type::Reference(d, _) if !self.is_type_var_placeholder(*d) => {
                self.declared_identity(*d)
            }
            _ => t.name(self), // schema-key — the `__tuple<…>` key every other member keeps
        }
    }

    pub fn tuple_def(&mut self, lexer: &mut Lexer, types: &[Type]) -> u32 {
        // Refuse while any member is still an unresolved forward reference.  BOTH things
        // this builds are derived from the members' spellings, and neither survives the
        // member resolving:
        //
        //  * the NAME.  `Type::Unknown` spells `"unknown"`, so a pass-1 `(integer, Q)` with
        //    `Q` declared below registers `__tuple<integer,unknown>` while pass 2 asks for
        //    `__tuple<integer,Q>` — a second def for one shape, which is what the H5
        //    cross-pass guard reported as an internal compiler error (loft#944).
        //  * the LAYOUT.  `element_stack_size`/`element_stack_align` have no arm for
        //    `Unknown` and fall through to 0 and 1, so the member is frozen at ZERO WIDTH —
        //    and the lookups above return early, so nothing ever recomputes it.  Making the
        //    name stable without this would reuse that layout and trade a loud ICE for a
        //    silently mis-sized tuple.
        //
        // Registration is simply deferred: the stub is adopted in place, and the pass-2
        // call for the same shape mints it once with final members.  Every type-position
        // caller discards this return value, and the emit-time callers run on resolved
        // types.  `u32::MAX` is what `type_def_nr` already answers for an unregistered
        // tuple, so the not-yet-known answer is spelled the way callers already read it.
        if types.iter().any(Self::type_has_unresolved) {
            return u32::MAX;
        }
        let name = self.tuple_key(types);
        if let Some(nr) = self.def_names.get(&name, STD_SOURCE) {
            return nr;
        }
        if let Some(nr) = self.def_names.get(&name, self.source) {
            return nr;
        }
        let d = self.add_def(&name, lexer.pos(), DefType::Struct);
        // Register globally (source 0) so other files referencing the
        // same tuple shape resolve to the same def.  Stamp `source = 0` too so
        // a cache reload's `rebuild_indices` reproduces the global binding (see
        // `vector_def`).
        self.def_names.insert_if_absent(&name, STD_SOURCE, d);
        let requested_from = self.definitions[d as usize].source;
        self.definitions[d as usize].source = STD_SOURCE;
        // …and drop the binding `add_def` made under the requesting source, as `vector_def`
        // does: nothing records it, so a rebuild cannot reproduce it, and a debug session's
        // rollback reported it dropped for a library with a tuple parameter.
        if requested_from != STD_SOURCE {
            self.def_names.remove(&name, requested_from);
        }
        self.definitions[d as usize].returned = Type::Reference(d, Deps::none());
        let mut indices: Vec<u16> = Vec::with_capacity(types.len());
        let mut sizes_aligns: Vec<(u16, u8)> = Vec::with_capacity(types.len());
        for (i, t) in types.iter().enumerate() {
            // loft#1503 — the NAME above is built from `Type::name`, which omits a
            // `Reference`'s deps, so the LAYOUT must omit them too or one name carries two
            // layouts.  `tuple_member_stored` is that one spelling.
            let t = &Self::tuple_member_stored(t);
            let aname = format!("_{i}");
            let attr_idx = self.add_attribute(lexer, d, &aname, t.clone());
            // @PLN114 — a tuple element is nullable only if its TYPE says so, exactly
            // like a declared struct field.  `add_attribute` defaults `nullable:
            // true`, and a declared field overrides it from the declaration (`a: u8`
            // is not-null, `a: u8?` is not); the synthetic tuple attributes never
            // did, so every element resolved as nullable.  That split the op pair:
            // `NarrowIntKind::of` gave the WRITE `Short`/`ByteNullable` (the `+1`
            // sentinel encodings) while the READ resolved `ShortRaw`/`Byte`, so a
            // narrow element was written shifted and read raw — `(1,2)` read back
            // `(1,3)`.  The record picks the not-null pair on both sides; now so does
            // the tuple.
            self.set_attr_nullable(d, attr_idx, matches!(t, Type::Optional(_)));
            indices.push(attr_idx as u16);
            // For tuple element-size we use `data::element_size` (the
            // vector-storage width).  Natural alignment of an integer-
            // width field equals its size.  Text is 4 bytes via
            // interned heap pointer.  References are 12 bytes (DbRef);
            // alignment is 4.  Functions are 4 bytes (i32 d_nr); the
            // stack-slot inflation (to 20B) happens at read-back, not
            // here — the GROUP's storage view is what matters.
            let sz = element_stack_size(t) as u16;
            // @PLN114 A4 — one alignment table.  This used to carry an inline copy
            // of `element_align`'s rules, which had already drifted: it said
            // `Function => 4` where `element_align` says 8 (P249: the fn-ref slot's
            // 8-byte d_nr dictates the slot alignment).  Nothing compared them, so
            // nothing caught it.  `element_align` peels `Optional(τ)` itself.
            let align = element_stack_align(t);
            sizes_aligns.push((sz, align));
        }
        let alignment = LinkedFieldGroup::group_alignment(
            &sizes_aligns.iter().map(|&(_, a)| a).collect::<Vec<_>>(),
        );
        let size = LinkedFieldGroup::group_size(&sizes_aligns);
        // Register the tuple element field group — single Tuple-kind
        // group covering all `_0`, `_1`, … attributes in element order.
        // Used by codegen / runtime to identify tuple structs without
        // string-prefix matching on attribute names.  Alignment + size
        // are pre-computed so the layout routine can honour the
        // group's atomic placement.
        self.definitions[d as usize]
            .field_groups
            .push(LinkedFieldGroup {
                kind: LinkedFieldKind::Tuple,
                instance: 0,
                field_indices: indices,
                alignment,
                size,
            });
        // A tuple of a TYPE VARIABLE (`(T, U)` inside a template) is an OPEN instance of the
        // anonymous tuple template (`(G-Type)`): it keeps its members as written, so each
        // monomorph closes it to the tuple of their bindings ([`Data::close_instance`]).
        if types.iter().any(|t| self.mentions_type_var(t)) {
            self.definitions[d as usize].instance_args = types.to_vec();
        }
        d
    }

    /// @PLN25 — is `syn` the synthetic `__nullable<S>` enum that
    /// [`nullable_enum_for`](Self::nullable_enum_for) mints for struct `struct_d`?
    ///
    /// The two are ONE notion with two spellings: the source says `f: S?`, which reaches the
    /// parser as `Optional(Reference(S))`, and `typedef::synth_nullable_struct_fields`
    /// rewrites the declared FIELD type to `Enum(__nullable<S>, true)` so absence has a
    /// discriminant to live in.  Anything comparing a nullable struct type against another
    /// has to know they are the same type, and this is where that is decided.
    ///
    /// Asked the way the MINT keys its cache — the name AND the STRUCT's own source.  The
    /// source half is not decoration: two libraries may each define a `Chunk`, the synth is
    /// per-`(name, source)` for exactly that reason, and a name-only test would answer yes
    /// for the other library's `Chunk` (@PLN22 p379).
    #[must_use]
    pub fn is_nullable_synth_of(&self, syn: u32, struct_d: u32) -> bool {
        syn != u32::MAX
            && struct_d != u32::MAX
            && (syn as usize) < self.definitions.len()
            && (struct_d as usize) < self.definitions.len()
            && self.definitions[syn as usize].source == self.definitions[struct_d as usize].source
            && self.definitions[syn as usize].name
                == format!("__nullable<{}>", self.definitions[struct_d as usize].name)
    }

    /// The STRUCT a nullable heap type denotes, in either of its two spellings — the `τ?`
    /// the author writes (`Optional(Reference(S))`) and the synthetic enum the field
    /// rewrite produces (`Enum(__nullable<S>, true)`).
    ///
    /// `None` for anything that is not a nullable struct.  Use it wherever a site must
    /// treat a nullable heap value the same as its dense twin: the two spellings are ONE
    /// notion, and a site that recognises only the one it happens to see gives the same
    /// value two different layouts.  [`Self::same_nullable_struct`] is the two-sided
    /// question; this is the one-sided one.
    #[must_use]
    pub fn nullable_struct_payload(&self, tp: &Type) -> Option<u32> {
        match tp {
            Type::Optional(inner) => match &**inner {
                Type::Reference(d, _) => Some(*d),
                _ => None,
            },
            Type::Enum(syn, true, _) => {
                let def = self.definitions.get(*syn as usize)?;
                let inner = def.name.strip_prefix("__nullable<")?.strip_suffix('>')?;
                self.def_names.get(inner, def.source)
            }
            _ => None,
        }
    }

    /// The `S?` a value has that is read from a slot typed `__nullable<S>`, or `None` for any
    /// other type.  `LOFT_NO_LAMBDA_ANSWERS_VALUE=1` knows none.
    #[must_use]
    pub fn slot_value_type(&self, tp: &Type) -> Option<Type> {
        if !matches!(tp, Type::Enum(_, true, _))
            || !self.is_nullable_wrapper(tp)
            || crate::env_once!(std::env::var_os("LOFT_NO_LAMBDA_ANSWERS_VALUE").is_some())
        {
            return None;
        }
        let payload = self.nullable_struct_payload(tp)?;
        Some(Type::Optional(Box::new(Type::Reference(
            payload,
            Deps::none(),
        ))))
    }

    /// The two spellings of a nullable STRUCT, compared as one type: `τ?` written by the
    /// author (`Optional(Reference(S))`) against the synthetic enum the field rewrite
    /// produces (`Enum(__nullable<S>, true)`).
    ///
    /// `None` when either side is not a nullable struct; `Some(struct_d)` naming the payload
    /// when both denote the same one.  Deps are deliberately ignored — this asks which TYPE,
    /// not which borrow.
    #[must_use]
    pub fn same_nullable_struct(&self, a: &Type, b: &Type) -> Option<u32> {
        let payload = |t: &Type| -> Option<(u32, bool)> {
            match t {
                Type::Optional(inner) => match &**inner {
                    Type::Reference(d, _) => Some((*d, false)),
                    _ => None,
                },
                Type::Enum(syn, true, _) => Some((*syn, true)),
                _ => None,
            }
        };
        let (a_d, a_syn) = payload(a)?;
        let (b_d, b_syn) = payload(b)?;
        match (a_syn, b_syn) {
            (false, true) if self.is_nullable_synth_of(b_d, a_d) => Some(a_d),
            (true, false) if self.is_nullable_synth_of(a_d, b_d) => Some(b_d),
            _ => None,
        }
    }

    /// @PLN25 E2a.1 — synthesize (once per struct) the nullable-enum type that
    /// backs a nullable embedded struct field / vector element: a 2-variant
    /// enum `{ Null, Some<fields-of struct_d> }`.  A nullable inline `Row` is
    /// byte-identical to this enum (discriminant at offset 0, `0` = absent), so
    /// the existing enum layout / construct / access / copy machinery carries
    /// null for free — see
    /// doc/claude/plans/25-nullable-sequences/embedded-record-null.md.
    ///
    /// Mirrors `parse_enum_values`' first-pass calls exactly — the parent's
    /// per-variant `constant` attributes, each variant's `enum` discriminant at
    /// offset 0, and the `Some` payload copied from `struct_d` — so the
    /// synthesized layout equals a hand-written `enum { Null, Some { … } }` by
    /// construction.  Idempotent + globally registered (source 0) like
    /// [`tuple_def`].
    /// Is this type the SYNTHETIC nullable wrapper — `__nullable<S>`, the enum
    /// [`Self::nullable_enum_for`] mints so an inline slot (a struct field, a vector or tuple
    /// element) can hold an absent `S`?
    ///
    /// `τ?` has two spellings, and this is the one that is not `Type::Optional`. A site that
    /// asks *"may this destination be absent?"* and matches only `Optional` calls the wrapper
    /// NON-null and is wrong in the direction that speaks: `(N-Store)` warned that a `W2?`
    /// "is stored into element 0 of the non-null type `__nullable<W2>`", which is the
    /// nullable type saying it is not one (loft#1123).
    ///
    /// ⚠ The spelling is tested by hand at about ten further sites (`typedef.rs`,
    /// `parser/builtins.rs`, `parser/control.rs`, `database/types.rs`, `database/format.rs`).
    /// They are not folded here yet, and each one is a place the same blindness can appear.
    #[must_use]
    pub fn is_nullable_wrapper(&self, tp: &Type) -> bool {
        match tp.base() {
            Type::Enum(d, _, _) | Type::Reference(d, _) => {
                *d != u32::MAX && self.def(*d).name.starts_with("__nullable<")
            }
            _ => false,
        }
    }

    /// The `__nullable<S>` a struct's nullable slots already use, without minting one: `None`
    /// when no field, element or local of the program holds an `S?` in a tagged slot.
    #[must_use]
    pub fn existing_nullable_enum(&self, struct_d: u32) -> Option<u32> {
        let name = format!("__nullable<{}>", self.def(struct_d).name);
        self.def_names
            .get(&name, self.definitions[struct_d as usize].source)
    }

    pub fn nullable_enum_for(&mut self, lexer: &mut Lexer, struct_d: u32) -> u32 {
        let struct_name = self.def(struct_d).name.clone();
        let name = format!("__nullable<{struct_name}>");
        // @PLN25 + @PLN22 (p379 `two_libs_same_struct_name`): key the synth enum on the
        // STRUCT's OWN source — NOT a single global `STD_SOURCE` entry.  Two libraries may
        // each define a struct of the same name (`Chunk`); a global `__nullable<Chunk>` binds
        // EVERY `vector<Chunk>` to whichever `Chunk` synth'd first, so the OTHER lib's element
        // resolves to the wrong payload struct — its fields are "not found", and a field WRITE
        // (`c.field[i] = v`) then collapses to a base-var reassign → "cannot change type from
        // __nullable<Chunk> to <field-type>".  `(name, struct_source)` uniquely identifies the
        // struct (a lib cannot define two structs of one name); a consumer that references the
        // struct (a different `self.source`) resolves to the same synth via the struct's source,
        // because deps parse before dependents.
        let struct_source = self.definitions[struct_d as usize].source;
        if let Some(nr) = self.def_names.get(&name, struct_source) {
            return nr;
        }
        // At the STRUCT's place, not where the parse stands: the file a definition lies in
        // names its functions in a per-file build (`opt::names`, @PLN249 B10b), and the
        // cascade made for this type takes its place — one name whichever file names `S?`.
        let _ = lexer;
        let pos = *self.definitions[struct_d as usize].position();
        // Create + register the synth and its two variants under the STRUCT's source (not the
        // current parse source), so `add_def`'s `(name, source)` registration + dual-definition
        // guard match the lookup key above, a `rebuild_indices` (cache-load path) re-derives the
        // SAME keys from each def's `.source`, and the variants are the same definitions
        // whichever file first names `S?` (@PLN249: a header keys them by their source).
        // `self.source` is retargeted until the variants exist.
        let saved_source = self.source;
        self.source = struct_source;
        let e = self.add_def(&name, &pos, DefType::Enum);
        // Struct-enum (carries payload) → discriminator type is Enum(e, true).
        // Set directly (not via set_returned): the `Some` variant below would
        // otherwise set it a second time and trip set_returned's once-only guard.
        self.definitions[e as usize].returned = Type::Enum(e, true, Deps::none());
        let enumerate = self.def_nr("enumerate");

        // Variant 0 — `Null` (unit, no payload).  nr = 0 ⇒ discriminant value 1
        // (enum values start at 1; `0` = absent).  A unit variant carries no
        // `enum` attribute of its own (matches `parse_enum_values`); its
        // discriminant rides the `Some` variant's offset-0 slot.
        let nv = self.add_def("Null", &pos, DefType::EnumValue);
        self.set_parent(nv, e);
        self.set_returned(nv, Type::Enum(e, true, Deps::none()));
        let null_attr = self.add_attribute(lexer, e, "Null", Type::Enum(e, true, Deps::none()));
        self.definitions[e as usize].attributes[null_attr].constant = true;
        self.set_attr_value(e, null_attr, Value::Enum(1, u16::MAX));

        // Variant 1 — `Some` carrying struct_d's fields.  nr = 1 ⇒ discriminant 2.
        let sv = self.add_def("Some", &pos, DefType::EnumValue);
        self.set_parent(sv, e);
        self.set_returned(sv, Type::Enum(e, true, Deps::none()));
        let some_attr = self.add_attribute(lexer, e, "Some", Type::Enum(e, true, Deps::none()));
        self.definitions[e as usize].attributes[some_attr].constant = true;
        self.set_attr_value(e, some_attr, Value::Enum(2, u16::MAX));
        // Discriminant at offset 0 — the layout pass keys on `fields[0].name ==
        // "enum"` to reserve offset 0 and pack the payload after it.
        let e_attr = self.add_attribute(
            lexer,
            sv,
            "enum",
            Type::Enum(enumerate, false, Deps::none()),
        );
        self.set_attr_value(sv, e_attr, Value::Enum(2, u16::MAX));
        // Single-payload form (see plans/25-nullable-sequences/single-payload-refactor.md):
        // the `Some` variant carries ONE inline `payload: S` field whose TYPE is `struct_d`
        // itself — the same struct definition as a standalone `S`.  The layout pass embeds
        // it after the discriminant, so `payload`'s region keeps S's exact dense field-offset
        // table (no reorder/gap-fill of S's own fields) and a sub-ref at the payload offset
        // IS a valid dense `S` reference.  Field access, key resolution, args/returns and
        // `??` therefore reuse the dense-`S` machinery with no copy and no per-field encode.
        // A method `fn m(self: S)` is a `Type::Routine` ATTRIBUTE on `S`, not a data field;
        // it is reached transparently through the payload, so it need not be re-copied here.
        self.add_attribute(
            lexer,
            sv,
            "payload",
            Type::Reference(struct_d, Deps::none()),
        );
        self.source = saved_source;

        self.mark_synthetic(e, "@PLN25 nullable-enum for embedded struct field");
        self.mark_synthetic(nv, "@PLN25 nullable-enum Null variant");
        self.mark_synthetic(sv, "@PLN25 nullable-enum Some variant");
        e
    }

    /// Plan-06 phase 4d.C step 1 — register the synthetic struct
    /// definition that backs `Type::Function` storage.  Mirrors
    /// [`tuple_def`]: idempotent, globally registered (source 0),
    /// returns the existing def_nr on subsequent calls.
    ///
    /// Storage layout (16 bytes total, finalised by `fill_database`
    /// + `Stores::finish_type` in later phases):
    /// - `_d_nr`: `i32` at offset 0 (4 bytes; `i32::MIN` = null fn-ref).
    /// - `_closure`: 12-byte stored DbRef at offset 4 (store_nr +
    ///   rec + pos pointing at the closure record in the same store).
    ///
    /// Phase 1 wires the **data-side definition only**; no database
    /// type-id is assigned yet, no fill_database arm routes through
    /// it, no codegen reads/writes it.  The function exists so phase
    /// 2 (opcode addition + Parts::DbRef + database routing) and
    /// phase 3 (codegen rework) have a single place to call.
    ///
    /// All fn-refs share the same storage shape regardless of
    /// signature, so the synthetic struct's name carries no
    /// argument-list suffix — `__fn_ref` is canonical and reused
    /// across every `Type::Function(...)` value in the program.
    pub fn fn_ref_def(&mut self, lexer: &mut Lexer) -> u32 {
        let name = "__fn_ref".to_string();
        if let Some(nr) = self.def_names.get(&name, STD_SOURCE) {
            return nr;
        }
        if let Some(nr) = self.def_names.get(&name, self.source) {
            return nr;
        }
        let d = self.add_def(&name, lexer.pos(), DefType::Struct);
        // Register globally (source 0) so every reference to
        // `Type::Function` across all source files resolves to the
        // same synthetic struct.  Stamp `source = 0` too so a cache reload's
        // `rebuild_indices` reproduces the global binding (see `vector_def`).
        self.def_names.insert_if_absent(&name, STD_SOURCE, d);
        let requested_from = self.definitions[d as usize].source;
        self.definitions[d as usize].source = STD_SOURCE;
        // …and drop the binding `add_def` made under the requesting source, as `vector_def`
        // does: nothing records it, so a rebuild cannot reproduce it, and a debug session's
        // rollback reported it dropped for a library with a tuple parameter.
        if requested_from != STD_SOURCE {
            self.def_names.remove(&name, requested_from);
        }
        self.definitions[d as usize].returned = Type::Reference(d, Deps::none());
        // `_d_nr`: 4-byte signed integer holding the function's
        // def-nr.  The integer alias `i32` carries the `size(4)`
        // annotation that fill_database honours via
        // `Data::forced_size(alias_d_nr)`.  When phase 2 routes
        // `Type::Function` through this synthetic struct,
        // fill_database registers `_d_nr` as `Parts::Int` (4-byte
        // storage) automatically.
        let i32_d_nr = self.def_nr("i32");
        let d_nr_attr_idx = self.add_attribute(
            lexer,
            d,
            "_d_nr",
            Type::Integer(IntegerSpec {
                min: i32::MIN + 1,
                max: i64::from(i32::MAX),
                not_null: false,
                forced_size: NonZeroU8::new(4),
            }),
        );
        if i32_d_nr != u32::MAX {
            self.definitions[d as usize].attributes[d_nr_attr_idx].alias_d_nr = i32_d_nr;
        }
        // `_closure`: 12-byte stored DbRef pointing at the captured-
        // state record in the host's store.  Phase 2 introduces
        // `Parts::DbRef` (12B) and a `Type` shape that fill_database
        // routes through it — for now we leave the attribute typed
        // as `Type::Reference(d, _)` (self-reference is a benign
        // placeholder that fill_database will overwrite once the
        // real DbRef Parts variant lands).  The data-side definition
        // is the load-bearing piece; the runtime layout is deferred.
        self.add_attribute(lexer, d, "_closure", Type::Reference(d, Deps::none()));
        d
    }

    pub fn check_vector(&mut self, d_nr: u32, elem: &Type, vec_tp: u16, pos: &Position) -> u32 {
        // A vector element's definition is the library's generic `vector` (`type_def_nr`), whose
        // name says nothing of the element: named after it, a `vector<vector<integer>>` was
        // registered a second time as `vector<vector>`, and the real one never took its type.
        let vec_name = if matches!(elem.base(), Type::Vector(..)) {
            Type::Vector(Box::new(elem.base().clone()), Deps::none()).name(self)
        } else {
            format!("vector<{}>", self.def(d_nr).name)
        };
        let mut v_nr = self.def_nr(&vec_name);
        if v_nr != u32::MAX && !self.is_vector_of(v_nr, elem) {
            let apart = self.collection_def_nr(elem);
            if apart != u32::MAX {
                v_nr = apart;
            }
        }
        if v_nr == u32::MAX {
            v_nr = self.add_def(&vec_name, pos, DefType::Vector);
            self.set_parent(v_nr, d_nr);
        }
        self.definitions[v_nr as usize].known_type = vec_tp;
        v_nr
    }
    /// The tuple a synthetic `__tuple<…>` record stands for — the box a lifetime-bearing
    /// tuple return is delivered in (loft#1349) — or `None` for any other definition.
    #[must_use]
    pub fn boxed_tuple(&self, d: u32) -> Option<Type> {
        let def = self.definitions.get(d as usize)?;
        let group = def.tuple_group()?;
        Some(Type::Tuple(
            group
                .field_indices
                .iter()
                .map(|&i| def.attributes[i as usize].typedef.clone())
                .collect(),
        ))
    }

    /// The stdlib `type` alias that declares exactly this narrow integer (`u8` for
    /// `integer limit(0, 255) size(1)`), read off the declarations themselves.
    #[must_use]
    pub fn integer_alias(&self, spec: &IntegerSpec) -> Option<&str> {
        self.integer_alias_any_source(spec, true)
    }

    /// The same lookup, optionally reaching the USER's own `type` aliases.
    ///
    /// A diagnostic has to name a type the reader can act on, and for a declared range that
    /// is the alias they wrote: `type Lim = integer limit(1000, 1100) size(1)` is `Lim`, not
    /// `integer(1000, 1100)` — which is true but is no spelling the parser reads, so a cure
    /// built from it (`as integer(1000, 1100)?`) cannot be typed back in.  Stdlib aliases are
    /// preferred, so `u8` keeps naming itself even where a program declares its own alias for
    /// the same range; a user alias is the fallback rather than the first answer (loft#1641).
    #[must_use]
    pub fn integer_alias_any_source(&self, spec: &IntegerSpec, std_only: bool) -> Option<&str> {
        // The RANGE and the WIDTH identify the type; `not_null` does not.  That flag is a
        // claim about the SLOT — a local declared `x: Lim` carries it, the `type Lim = …`
        // definition does not — so a whole-spec equality here never matched a user's own
        // alias, and the diagnostic fell back to `integer(1000, 1100)`, which is true and is
        // no spelling the parser reads (loft#1641).  The same flag caught `non_null_reads_null`
        // out the same day, from the other side (C127).
        // The alias's WIDTH is its `size(N)`, which the definition carries beside the range it
        // returns (`Definition::forced_size`); a use of the alias carries it in the spec.  Asked
        // of the spec alone, `type Lim = integer limit(1000, 1100) size(2)` never named a
        // `vector<Lim>` element (loft#1938).
        let matches_spec = |d: &Definition| {
            d.def_type == DefType::Type
                && matches!(d.returned.base(), Type::Integer(s)
                    if s.min == spec.min
                        && s.max == spec.max
                        && s.forced_size.map(NonZeroU8::get).or(d.forced_size)
                            == spec.forced_size.map(NonZeroU8::get))
        };
        self.definitions
            .iter()
            .find_map(|d| (d.source == STD_SOURCE && matches_spec(d)).then_some(d.name.as_str()))
            .or_else(|| {
                (!std_only)
                    .then(|| {
                        self.definitions
                            .iter()
                            .find_map(|d| matches_spec(d).then_some(d.name.as_str()))
                    })
                    .flatten()
            })
    }

    /// Does `tp` mention a type-variable placeholder anywhere — is it still a template's type
    /// rather than a type?
    #[must_use]
    pub fn mentions_type_var(&self, tp: &Type) -> bool {
        tp.any_node(&mut |t| match t.base() {
            Type::Reference(d, _) => {
                (*d as usize) < self.definitions.len()
                    && (self.is_type_var_placeholder(*d) || self.is_open_instance(*d))
            }
            Type::Enum(d, _, _) => self.is_open_instance(*d),
            _ => false,
        })
    }

    /// An OPEN instance (@PLN165 D5): an instance of a generic struct whose recorded
    /// arguments mention a type variable — `Box<T>` written inside a template.  It is a type
    /// only inside that template: never laid out, and a monomorph substitutes the concrete
    /// instance its bindings name ([`Data::open_instance_bindings`]).  A VARIANT of an open
    /// enum instance is one too (@PLN165 D8): its payload is typed by the same variable, and
    /// a monomorph reads the variant of that name in its own instance (@FR-G-Type).
    #[must_use]
    pub fn is_open_instance(&self, d_nr: u32) -> bool {
        let Some(d) = self.definitions.get(d_nr as usize) else {
            return false;
        };
        if d.def_type == DefType::EnumValue && d.instance_of == u32::MAX {
            return self
                .definitions
                .get(d.parent as usize)
                .is_some_and(|p| p.def_type == DefType::Enum)
                && self.is_open_instance(d.parent);
        }
        (d.instance_of != u32::MAX || self.is_tuple_def(d_nr))
            && d.instance_args.iter().any(|a| self.mentions_type_var(a))
    }

    /// The synthetic record of a tuple shape (`__tuple<…>`, [`Data::tuple_def`]) — told by
    /// its Tuple field group, never by its name.
    #[must_use]
    pub fn is_tuple_def(&self, d_nr: u32) -> bool {
        self.definitions.get(d_nr as usize).is_some_and(|d| {
            d.field_groups
                .iter()
                .any(|g| matches!(g.kind, LinkedFieldKind::Tuple))
        })
    }

    /// The open instances the template `g` names in its parameters, its return and its
    /// variables — an open tuple (loft#1868) written as a tuple type or held as its record, an
    /// open struct or enum instance (`A<T>`) — and, transitively, those named in their
    /// arguments (`Box<Inner<T>>` names `Inner<T>`, which must close first) and in their
    /// fields and variant payloads (`w.i` of a `Wrap<T>` is an `Inner<T>` the body reads
    /// though no signature names it).  A type variable's placeholder is shared between
    /// templates, so these, and only these, are what a binding of `g`'s variables closes
    /// (loft#2546).
    /// Is the open instance `d` a type template's SELF-REFERENCE — `B<T>` inside
    /// `enum B<T> { … vector<B<T>> }`, minted at `B`'s own variables — of a template other than
    /// `g`?  Its arguments mention the shared placeholder, so a binding of `g`'s variables
    /// would close it into a `B<integer>` nothing asked for, minted on pass 2 after layout
    /// (loft#2546).  `g`'s own self-reference, and one `g` names, are `g`'s to close.
    fn is_foreign_self_reference(&self, d: u32, g: u32) -> bool {
        let x = self.definitions[d as usize].instance_of;
        if x == u32::MAX || x == g || self.definitions.get(x as usize).is_none() {
            return false;
        }
        let mut found = false;
        let mut look = |t: &Type| {
            t.any_node(&mut |n| {
                if let Type::Reference(r, _) | Type::Enum(r, _, _) = n.base()
                    && *r == d
                {
                    found = true;
                }
                false
            });
        };
        for a in &self.definitions[x as usize].attributes {
            look(&a.typedef);
        }
        for v in self.children_of(x) {
            for a in &self.definitions[v as usize].attributes {
                look(&a.typedef);
            }
        }
        found
    }

    fn open_instances_named_by(&self, g: u32) -> Vec<u32> {
        let Some(def) = self.definitions.get(g as usize) else {
            return Vec::new();
        };
        let vars = &def.variables;
        let mut types: Vec<Type> = def.attributes.iter().map(|a| a.typedef.clone()).collect();
        types.push(def.returned.clone());
        types.extend((0..vars.count()).map(|v| vars.tp(v).clone()));
        // A member read of a call's answer (`mix(7, y).1`) names its tuple in the body alone.
        def.code.walk(&mut |v| {
            if let Value::Block(b) = v
                && b.name == TV_FIELD
                && let Some(Value::Int(open)) = b.operators.first()
                && let Ok(open) = u32::try_from(*open)
            {
                types.push(Type::Reference(open, Deps::none()));
            }
        });
        let mut out: Vec<u32> = Vec::new();
        let mut walked = 0;
        loop {
            for tp in &types {
                tp.any_node(&mut |t| {
                    let d = match t.base() {
                        Type::Reference(r, _) | Type::Enum(r, _, _) => *r,
                        tuple @ Type::Tuple(_) => self.type_def_nr(tuple),
                        _ => u32::MAX,
                    };
                    if d != u32::MAX && self.is_open_instance(d) && !out.contains(&d) {
                        out.push(d);
                    }
                    false
                });
            }
            if walked == out.len() {
                return out;
            }
            types = Vec::new();
            for &d in &out[walked..] {
                let def = &self.definitions[d as usize];
                types.extend(def.instance_args.iter().cloned());
                for a in &def.attributes {
                    types.push(a.typedef.clone());
                    // An enum instance lists its variants; their payload fields are theirs.
                    if let Type::Enum(v, _, _) | Type::Reference(v, _) = a.typedef.base()
                        && *v != d
                        && matches!(self.def_type(*v), DefType::EnumValue)
                    {
                        types.extend(
                            self.definitions[*v as usize]
                                .attributes
                                .iter()
                                .map(|f| f.typedef.clone()),
                        );
                    }
                }
            }
            walked = out.len();
        }
    }

    /// The instance an OPEN instance `open` closes to at the arguments `args`: its template's
    /// instance, or — for an open TUPLE (loft#1868) — the tuple of those members, the record
    /// a concrete `vector<(integer, text)>` stores.
    pub fn close_instance(&mut self, lexer: &mut Lexer, open: u32, args: &[Type]) -> u32 {
        let template = self.definitions[open as usize].instance_of;
        if template == u32::MAX && self.is_tuple_def(open) {
            self.tuple_def(lexer, args)
        } else {
            self.instance_def(lexer, template, args)
        }
    }

    /// A generic FUNCTION's template (`DefType::Generic`): a caller makes its instances from
    /// its IR, so a header carries its body (@PLN249 B6).
    #[must_use]
    pub fn is_generic_template(&self, d_nr: u32) -> bool {
        self.definitions
            .get(d_nr as usize)
            .is_some_and(|d| d.def_type == DefType::Generic)
    }

    /// Does a caller copy `d`'s body (@PLN249 B6)?  A generic template's instances are made
    /// from it, and so is the store-text instance of a function with a `&text` parameter a
    /// caller hands a text field (`Parser::mint_store_text_instance`): a header carries such
    /// a body, as the parse left it.
    #[must_use]
    pub fn body_travels(&self, d_nr: u32) -> bool {
        self.is_generic_template(d_nr)
            || self.definitions.get(d_nr as usize).is_some_and(|d| {
                d.def_type == DefType::Function
                    && d.attributes.iter().any(|a| {
                        !a.hidden
                            && matches!(a.typedef.base(), Type::RefVar(inner)
                                if matches!(inner.base(), Type::Text(_)))
                    })
            })
    }

    /// Does a header carry `d`'s body: one a caller copies ([`Self::body_travels`]), or a lambda
    /// of a generic's instance?  A function value names that lambda, and the dispatcher that
    /// calls it is the link unit's, so the program that places the file writes a copy of its own.
    /// So too a default that may be a constant ([`Self::is_plain_default_fn`]).
    #[must_use]
    pub fn body_carried(&self, d_nr: u32) -> bool {
        self.body_travels(d_nr)
            || self.def(d_nr).synthetic == Some("lambda_instance")
            || self.is_plain_default_fn(d_nr)
    }

    /// Is `d` a field's or parameter's default lowered into a function that answers a number or
    /// an enum?  The program that places the file reads its body for the constant it may be
    /// ([`Self::constant_default`]), and never compiles it.
    #[must_use]
    pub fn is_plain_default_fn(&self, d_nr: u32) -> bool {
        self.definitions.get(d_nr as usize).is_some_and(|d| {
            d.def_type == DefType::Function
                && d.label().starts_with("n___dflt_")
                && matches!(d.returned.base(), Type::Integer(_) | Type::Enum(..))
                && d.attributes.iter().all(|a| a.hidden)
        })
    }

    /// The definition an instance's key (`i_<spelling>_<name>`) names: its template, looked up
    /// in the instance's OWN source, the template's library, where the instance is made.  The
    /// source being parsed need not import the name: a qualified call (`gl::wrap(7)`, @C98)
    /// instantiates a generic whose body calls another of its library's generics, and a lookup
    /// in the caller's scope found nothing there (loft#2952).  Falls back to the caller's scope
    /// (and the standard library) for an instance made outside its template's source.
    /// `u32::MAX` for a definition that is not an instance.
    #[must_use]
    pub fn instance_key_target(&self, d_nr: u32) -> u32 {
        let Some(def) = self.definitions.get(d_nr as usize) else {
            return u32::MAX;
        };
        let Some(key) = Self::split_key(&def.name).filter(|k| k.kind == KeyKind::Instance) else {
            return u32::MAX;
        };
        match self.def_names.get(key.rest, def.source) {
            Some(t) => t,
            // A default's own function is one the compiler made (`Self::made_nr`).
            None => match self.def_names.get(&made_key(key.rest, true), def.source) {
                Some(t) => t,
                None => self.def_nr(key.rest),
            },
        }
    }

    /// An instance of a generic FUNCTION bound to a type VARIABLE (`i_1U_n_hole`), minted while
    /// another template's body was parsed: `relay<U>` calling `hole(u)` binds `hole`'s `T` to
    /// `U`.  It is the function-side twin of [`Self::is_open_instance`] — a stand-in for its
    /// template that the template's own IR calls, never code: `(G-Mono)` specialises at
    /// CONCRETE argument types only, and each monomorph of the caller re-aims the call at the
    /// instance its binding names (`instantiate_nested_generics`).  So neither backend
    /// generates it (@FR-G-Mono): its body formats, sizes and lays out a type
    /// variable, which `--native` refused with an internal error.
    ///
    /// Asked of the instance KEY (`D-Key`) and the parameters together.  A non-instance
    /// function whose parameter names a type variable is no placeholder — an interface's
    /// method stub (`OpLt(self: Self, …)`) is emitted on purpose — so the answer is `false`
    /// for every definition this does not positively recognise, and a `false` only keeps a
    /// function the backends generated already.
    #[must_use]
    pub fn is_placeholder_instance(&self, d_nr: u32) -> bool {
        let Some(d) = self.definitions.get(d_nr as usize) else {
            return false;
        };
        d.def_type == DefType::Function
            && d.is_instance()
            && d.attributes
                .iter()
                .any(|a| self.mentions_type_var(&a.typedef))
    }

    /// A definition that is only a TEMPLATE's part and so never laid out (@PLN165 D8): a
    /// variant of a generic enum, whose payload is typed by the template's variables — each
    /// instance has variants of its own.
    #[must_use]
    pub fn is_template_part(&self, d_nr: u32) -> bool {
        let Some(d) = self.definitions.get(d_nr as usize) else {
            return false;
        };
        d.def_type == DefType::EnumValue
            && (d.parent as usize) < self.definitions.len()
            && self.definitions[d.parent as usize].def_type == DefType::TypeTemplate
    }

    /// Does `tp` mention the definition `d` — directly, or through an open instance's
    /// arguments?  `Box<T>` is `Reference(Box<T>)`: its `T` lives in the instance's recorded
    /// arguments, where [`Type::contains_def`]'s structural walk does not look, so a question
    /// about a type VARIABLE asks this.
    #[must_use]
    pub fn type_mentions(&self, tp: &Type, d: u32) -> bool {
        tp.contains_def(d)
            || self
                .element_holder_of(d)
                .is_some_and(|holder| tp.contains_def(holder))
            || tp.any_node(&mut |t| {
                matches!(t.base(), Type::Reference(r, _) | Type::Enum(r, _, _)
                    if self.is_open_instance(*r)
                    && self.definitions[*r as usize]
                        .instance_args
                        .iter()
                        .any(|a| self.type_mentions(a, d)))
            })
    }

    /// Every type-variable placeholder `tp` mentions, in first-seen order — through open
    /// instances' arguments as [`Data::type_mentions`] reads them.
    pub fn placeholders_in(&self, tp: &Type, out: &mut Vec<u32>) {
        let mut found: Vec<u32> = Vec::new();
        tp.any_node(&mut |t| {
            if let Type::Reference(r, _) | Type::Enum(r, _, _) = t.base()
                && (*r as usize) < self.definitions.len()
                && (self.is_type_var_placeholder(*r) || self.is_open_instance(*r))
            {
                found.push(*r);
            }
            false
        });
        for r in found {
            let r = self.element_holder_var(r).unwrap_or(r);
            if self.is_type_var_placeholder(r) {
                if !out.contains(&r) {
                    out.push(r);
                }
            } else {
                for a in &self.definitions[r as usize].instance_args {
                    self.placeholders_in(a, out);
                }
            }
        }
    }

    /// The `(open instance ↦ concrete instance)` pairs a monomorph with `bindings` adds to
    /// its substitution (@PLN165 D5): every open instance whose arguments mention a bound
    /// variable, in creation order so a nested one (`Box<Box<T>>`) finds its inner argument
    /// already paired.  `substitute_all` replaces `Reference(holder)` wherever it sits, so the
    /// signature, the variable table and the body's types reach the concrete instance by the
    /// substitution the variable itself takes — `[T ↦ integer]` over `Box<T>` is
    /// `Box<integer>`, `instance_def` of the substituted arguments.  One whose arguments still
    /// mention a variable afterwards (a template instantiated at another's variable) pairs
    /// with the open instance of those arguments.
    pub fn open_instance_bindings(
        &mut self,
        lexer: &mut Lexer,
        bindings: &[(u32, Type)],
        template: u32,
    ) -> Vec<(u32, Type)> {
        let mut pairs: Vec<(u32, Type)> = Vec::new();
        // A type variable's placeholder is shared between templates: another template's
        // `(T?, integer)`, or its own self-reference `B<T>` (`enum B<T> { … vector<B<T>> }`),
        // mentions this one's `T` too and would close as well — minting tuples, the
        // `__nullable<S>` a member `S?` stores as, and `B<integer>` that nothing asked for, on
        // pass 2 after layout (the last panicked as "Adding a value to a non enum type",
        // loft#2546).  Only the open instances this template's own types name are closed.
        let own = self.open_instances_named_by(template);
        for d in 0..self.definitions() {
            if (!own.contains(&d)
                && (self.is_tuple_def(d) || self.is_foreign_self_reference(d, template)))
                || !self.is_open_instance(d)
                || !bindings.iter().any(|(h, _)| {
                    self.definitions[d as usize]
                        .instance_args
                        .iter()
                        .any(|a| self.type_mentions(a, *h))
                })
            {
                continue;
            }
            let all: Vec<(u32, Type)> = bindings.iter().chain(pairs.iter()).cloned().collect();
            let args: Vec<Type> = self.definitions[d as usize]
                .instance_args
                .clone()
                .into_iter()
                .map(|a| a.substitute_all(&all))
                .collect();
            let bound = self.close_instance(lexer, d, &args);
            if bound != u32::MAX && bound != d {
                pairs.push((d, Type::Reference(bound, Deps::none())));
            }
        }
        pairs
    }

    /// @C98 — can `into` name what `lib` declares as `name` UNQUALIFIED?  Only through a
    /// glob or a by-name import of `lib`, directly or through a chain of `pub use`s; a bare
    /// `use lib;` binds the qualifier alone.  Asked of the imports applied so far.
    #[must_use]
    pub fn source_sees(&self, into: u16, lib: u16, name: &str) -> bool {
        let names = |a: &AppliedImport| a.name.as_ref().is_none_or(|(n, _)| n == name);
        let mut reach: Vec<u16> = self
            .applied
            .iter()
            .filter(|a| a.into_source == into && names(a))
            .map(|a| a.lib_source)
            .collect();
        let mut i = 0;
        while i < reach.len() {
            if reach[i] == lib {
                return true;
            }
            let x = reach[i];
            for a in &self.applied {
                if a.into_source == x && a.public && names(a) && !reach.contains(&a.lib_source) {
                    reach.push(a.lib_source);
                }
            }
            i += 1;
        }
        false
    }

    /// Give up a definition's flat NAME in `source`, so a declaration may take it
    /// (`Parser::release_unseen_stub`).  The definition stays — whatever refers to it does
    /// so by NUMBER — and only the `(name, source)` key is released.
    ///
    /// ⚠ `rebuild_indices` reconstructs `def_names` from the definitions, so a rollback
    /// after this restores the key; the declaration that took it is rolled back with it,
    /// which is the state they were both in before.
    pub(crate) fn release_def_name(&mut self, name: &str, source: u16) {
        let _ = self.def_names.remove(name, source);
    }

    /// A generic type-variable placeholder: the attribute-less, self-referential
    /// `Struct` the parser registers for a `<T>` type parameter (e.g. stdlib
    /// `min_of<T>`) so the template body's types resolve.  It has store size 0 and
    /// is an INTERNAL construct, minted under a name no source can write (`T#1`), so a
    /// spelling never resolves to it outside its header (@FR-G-Gen-Scope).
    #[must_use]
    pub fn is_type_var_placeholder(&self, d_nr: u32) -> bool {
        let d = &self.definitions[d_nr as usize];
        d.def_type == DefType::Struct
            && d.attributes.is_empty()
            && matches!(&d.returned, Type::Reference(r, _) if *r == d_nr)
    }

    /// Single home for resolving whether a `vector<S>` struct element uses the
    /// synthetic `__nullable<S>` enum, returning its def.
    /// Both the parse-time chokepoint (`e2_nullable_elem`) and the deferred forward-ref
    /// resolver (`typedef::copy_unknown_fields`) call this so `vector<S>` resolves to the
    /// same element type whether `S` is defined before or after its use.  Returns the
    /// synthetic `__nullable<S>` enum def for an eligible element (a non-stdlib,
    /// non-synthetic struct); `None` leaves the element dense.
    /// Enforces the storage half of @FR-N-Dense: a `vector<S>` element is stored dense and non-null, and
    /// only `vector<S?>` gets the tagged `__nullable<S>` that can hold absence (@FR-L-Null-Tag).
    pub(crate) fn nullable_vector_elem(&mut self, lexer: &mut Lexer, struct_d: u32) -> Option<u32> {
        // A generic instance is registered under source 0 whatever its template's source, so its
        // origin is its TEMPLATE's: read as the stdlib's, `vector<Idx<Tag>?>` stayed dense and a
        // stored null read back as a present record (`@FR-N-Shape`).  `LOFT_NO_INSTANCE_ELEM_ORIGIN=1`
        // reads the instance's own source again.
        let def = self.def(struct_d);
        let origin = if def.instance_of != u32::MAX
            && !crate::env_once!(std::env::var_os("LOFT_NO_INSTANCE_ELEM_ORIGIN").is_some())
        {
            self.def(def.instance_of).source
        } else {
            def.source
        };
        if !self.synth_nullable_target(struct_d) || origin == STD_SOURCE {
            return None;
        }
        Some(self.nullable_enum_for(lexer, struct_d))
    }

    /// May a synthetic `__nullable<S>` be minted for definition `struct_d`?
    ///
    /// Call this before [`Self::nullable_enum_for`] from anywhere that decides a nullable
    /// gets the ENUM representation rather than staying an `Optional`. It answers the part
    /// of that question every caller shares; a caller with a narrower rule (the vector-element
    /// path also excludes the stdlib) adds its own condition on top.
    ///
    /// A type VARIABLE is the case worth naming. A template's `T` is a `DefType::Struct` from
    /// user source with no attributes, so it satisfies every other condition here and reads as
    /// a perfectly ordinary struct — but it is a placeholder, and which representation `τ?`
    /// wants is a function of `τ`. Minting for it produced `__nullable<T>` with a payload of
    /// no fields, and a `-> (T?, integer)` was then refused with *"field 'payload' has no
    /// position"* on both backends. Leaving it an `Optional` is what lets substitution answer
    /// it per monomorph, which is what a bare `-> T?` already did.
    pub(crate) fn synth_nullable_target(&self, struct_d: u32) -> bool {
        struct_d != u32::MAX
            && matches!(self.def_type(struct_d), DefType::Struct)
            && self.def(struct_d).synthetic.is_none()
            && !self.is_type_var_placeholder(struct_d)
    }

    /// The element type a written `vector<τ?>` has for `elem` = `τ`.
    pub(crate) fn nullable_element(&mut self, lexer: &mut Lexer, elem: Type) -> Type {
        if self.source == STD_SOURCE {
            return elem;
        }
        // Forward-ref `S?`: S is not laid out yet (still `Unknown`), so synth
        // `__nullable<S>` eagerly here — its `Some` payload is `Reference(S)`,
        // which resolves once S is known.  This carries the `?` opt-in through
        // the forward reference, so the deferred resolver (`copy_unknown_fields`)
        // only ever sees a DENSE `vector<S>` as a bare `Unknown` and resolves it
        // dense.  Without this, a forward-ref `vector<S?>` would lose its `?` and
        // resolve dense (silent loss of nullability).  Stdlib elements stay dense
        // (their `#rust` bodies use the dense ABI), matching `nullable_vector_elem`.
        if let Type::Unknown(was) = &elem
            && *was != 0
            && self.def(*was).source != STD_SOURCE
        {
            let syn = self.nullable_enum_for(lexer, *was);
            return Type::Enum(syn, true, Deps::none());
        }
        let Type::Reference(struct_d, elem_deps) = &elem else {
            // @PLN25 — a SCALAR nullable element (`vector<integer?>`, `vector<float?>`,
            // `vector<text?>`, …) has no `__nullable<S>` synth (that's for a struct /
            // enum ref); it rides the `Optional(τ)` marker instead, which shares the
            // base scalar's dense inline storage + typed-sentinel null (element_size /
            // element_align / type_elm all peel `Optional`). Wrapping here makes the
            // element type nullable, so the index store-check allows `v[i] = null` and
            // the read `v[i]` types as `τ?`. GATED on `pln25_optional_enabled` (unlike
            // the struct `__nullable<S>` synth, which is the default-on vectors-half):
            // gate-OFF a scalar `vector<τ?>` stays `== vector<τ>` (byte-identical),
            // which is behaviourally fine there since a bare scalar vector is still
            // nullable pre-DN1; the `?`↔non-null distinction only bites under DN1.
            if crate::keys::pln25_optional_enabled()
                && matches!(
                    elem,
                    Type::Integer(_)
                        | Type::Float
                        | Type::Single
                        | Type::Boolean
                        | Type::Character
                        | Type::Text(_)
                )
            {
                return Type::optional(elem);
            }
            // An ENUM element rides the `Optional` marker for the
            // same reason a scalar does: absence already has a bit pattern in the bytes the
            // slot occupies, so it needs no `__nullable<…>` tag and no extra storage — only
            // for the TYPE to keep saying it may be absent.  Both enum kinds qualify, and
            // each has its own reserved value: a STRUCT-enum slot is a four-byte record
            // pointer whose in-band absent value is `0`, and a VALUE enum is one byte whose
            // variants are numbered from 1 precisely because `0` and `255` are spent
            // (`OpConvBoolFromEnum` reads `@v1 != 255 && @v1 != 0`).  `@FR-L-Null` covers
            // every type that reserves a null value, and both do.
            //
            // Without the marker the `?` is lost AT THE DECLARATION: the element types as a
            // bare `Shape` / `Color`, so the store refuses `null` while naming
            // `vector<Color>` — a type the author did not write — and a loop binding over it
            // cannot be asked `e == null` at all, because the type no longer admits the
            // question.
            if crate::keys::pln25_optional_enabled() && matches!(elem, Type::Enum(_, _, _)) {
                return Type::optional(elem);
            }
            return elem;
        };
        let struct_d = *struct_d;
        let pointer_marker = elem_deps.is_pointer_marker();
        // `@FR-G-Mono` — how a `T?` element is stored is a function of what `T` is bound to, so
        // a template names it by a holder of its own that each instance binds beside `T`.
        if self.is_type_var_placeholder(struct_d) {
            return Type::Reference(self.element_holder(struct_d), Deps::none());
        }
        // `@C182`, `@FR-L-OutOfLine` — the element of a struct on a size cycle is a link word,
        // `0` when absent (`Data::element_is_link_word`: the vector is an `array`),
        // so it rides the `Optional` marker as an enum element does: absence has its own bit
        // pattern and needs no `__nullable<τ>` tag.
        if !pointer_marker && self.element_is_link_word(struct_d) {
            return Type::optional(elem);
        }
        // The eligibility (non-stdlib, non-synthetic struct) and the synth-enum
        // lookup live in ONE home — `Data::nullable_vector_elem` — shared with the
        // deferred forward-ref resolver (`copy_unknown_fields`), so a `vector<S>`
        // element resolves identically whether `S` was known here or only later.
        // (A STDLIB struct stays DENSE even inside a consumer's collection — its
        // `#rust` bodies write the dense ABI — which the helper's struct-source check
        // enforces.)
        match self.nullable_vector_elem(lexer, struct_d) {
            Some(syn) => Type::Enum(syn, true, Deps::none()),
            None => elem,
        }
    }

    /// The holder an element of `vector<T?>` is written with ([`Self::element_holder_of`]),
    /// minted where there is none.  Its name spells `T?`, so a message shows the type the
    /// author wrote.  A holder answers itself (`@FR-N-Idem`).
    fn element_holder(&mut self, tv: u32) -> u32 {
        if self.element_holder_var(tv).is_some() {
            return tv;
        }
        if let Some(holder) = self.element_holder_of(tv) {
            return holder;
        }
        let name = self.def(tv).name().to_string();
        let name = match name.split_once('#') {
            Some((spelling, nr)) => format!("{spelling}?#{nr}"),
            None => format!("{name}?#0"),
        };
        let pos = self.def(tv).position;
        let holder = self.add_def(&name, &pos, DefType::Struct);
        self.set_returned(holder, Type::Reference(holder, Deps::none()));
        self.set_parent(holder, tv);
        holder
    }

    /// `@FR-G-Mono`, `@FR-L-Null-Tag` — what the `T?` elements of a template are stored as where
    /// its variables are bound to `bindings`: the element a written `vector<τ?>` has.
    pub(crate) fn element_bindings(
        &mut self,
        lexer: &mut Lexer,
        bindings: &[(u32, Type)],
    ) -> Vec<(u32, Type)> {
        let held: Vec<(u32, Type)> = bindings
            .iter()
            .filter_map(|(tv, bound)| Some((self.element_holder_of(*tv)?, bound.clone())))
            .filter(|(holder, _)| !bindings.iter().any(|(tv, _)| tv == holder))
            .collect();
        let mut pairs: Vec<(u32, Type)> = held
            .into_iter()
            .map(|(holder, bound)| (holder, self.element_binding(lexer, bound)))
            .collect();
        // `@FR-L-Null-Tag` — a variable bound to `S?` is `S?` wherever a value of it stands, and
        // tagged where a list holds it.
        for (_, bound) in bindings {
            let Type::Optional(inner) = bound else {
                continue;
            };
            let Type::Reference(payload, _) = inner.as_ref() else {
                continue;
            };
            let payload = *payload;
            if self.is_type_var_placeholder(payload) {
                // Two templates may share a variable, whose holder is then bound here as well.
                if let Some(holder) = self.element_holder_of(payload)
                    && !pairs
                        .iter()
                        .any(|(h, rule)| *h == holder && rule.is_stored_element_rule())
                {
                    pairs.push((holder, Type::stored_element_rule(payload, true)));
                }
                continue;
            }
            if self.def_type(payload) != DefType::Struct {
                continue;
            }
            let stored = self.element_binding(lexer, bound.clone());
            if let Type::Enum(wrapper, true, _) = stored
                && self.is_nullable_wrapper(&stored)
                && !bindings.iter().chain(&pairs).any(|(h, _)| *h == wrapper)
            {
                pairs.push((wrapper, Type::stored_element_rule(payload, false)));
            }
        }
        pairs
    }

    /// The element of `vector<T?>` where `T` is `bound` ([`Self::element_bindings`]).
    pub(crate) fn element_binding(&mut self, lexer: &mut Lexer, bound: Type) -> Type {
        if self.is_nullable_wrapper(&bound) {
            return bound;
        }
        let element = self.nullable_element(lexer, bound.base().clone());
        // A written `vector<…>?` carries its `?` from its own spelling.  A tuple's says
        // what no declaration can (`Parser::undeclarable_part`).
        let untagged = match element.base() {
            Type::Vector(..) | Type::Tuple(_) => true,
            Type::Reference(d, _) => self.is_tuple_def(*d),
            _ => false,
        };
        if untagged {
            Type::optional(element)
        } else {
            element
        }
    }

    /// The holder of `T?` as a vector ELEMENT: the type variable an element of `vector<T?>` is
    /// written with inside a template (`Data::element_holder`), a child of `T`'s own.  How a
    /// `τ?` element is stored is a function of `τ` (`@FR-L-Null-Tag`: a record's is tagged), so it
    /// binds beside `T` (`Data::element_bindings`), as an associated type does.
    #[must_use]
    pub fn element_holder_of(&self, tv: u32) -> Option<u32> {
        self.children_of(tv)
            .find(|c| self.is_type_var_placeholder(*c))
    }

    /// The type variable `d` is the element holder of ([`Self::element_holder_of`]).
    #[must_use]
    pub fn element_holder_var(&self, d: u32) -> Option<u32> {
        if d as usize >= self.definitions.len() || !self.is_type_var_placeholder(d) {
            return None;
        }
        let parent = self.def(d).parent;
        ((parent as usize) < self.definitions.len() && self.is_type_var_placeholder(parent))
            .then_some(parent)
    }

    /// The name to LINK for a `#native "sym"` binding — `sym` itself unless the
    /// owning library implements it under another name (loft#907).
    ///
    /// `#native "sym"` is an API id, not a promise about the Rust fn behind it: a
    /// library registers its implementations by loft symbol
    /// (`loft_register_bridges! { "sym" => other_fn__loft_bridge }`) and may point
    /// one at a differently-named fn.  The interpreter follows that table; native
    /// codegen has to be told the same answer, or it links whatever else the cdylib
    /// exports under `sym` and marshals the call into it — silently, since a C-ABI
    /// link matches on name alone.  [`native_impl_symbols`](Self::native_impl_symbols)
    /// holds only the entries where the two names differ, so the ordinary binding
    /// borrows straight through.
    #[must_use]
    pub fn link_symbol<'s>(&'s self, sym: &'s str) -> &'s str {
        self.native_impl_symbols
            .get(sym)
            .map_or(sym, String::as_str)
    }

    /// Get the corresponding number from a definition on name.
    /// This will test both the own source file or the standard library data.
    /// @FR-F-Test (C23-R10) — the functions a program without `main` runs, the same on every
    /// backend (C23-D1): the program's own zero-parameter functions, narrowed to its tests
    /// ([`Self::narrow_to_tests`]).  A `#native` import has no loft body, and an iterator
    /// is a generator, not a run.
    #[must_use]
    pub fn program_tests(&self) -> Vec<u32> {
        let mut fns: Vec<u32> = (0..self.definitions())
            .filter(|&d| {
                let def = self.def(d);
                matches!(def.def_type, DefType::Function)
                    && def.source == MAIN_SOURCE
                    && def.name.starts_with("n_")
                    && !def.is_compiler_written_fn()
                    && def.native.is_empty()
                    && def.attributes.is_empty()
                    && !matches!(def.returned.base(), Type::Iterator(..))
            })
            .collect();
        self.narrow_to_tests(&mut fns);
        fns
    }

    /// @FR-F-Test (C23-R10) — of a file's runnable functions, the tests: the ones marked
    /// `#test` when it marks any.  A name means nothing: a file that marks none keeps every
    /// function — a script run through its functions.
    pub fn narrow_to_tests(&self, fns: &mut Vec<u32>) {
        if fns.iter().any(|&d| self.def(d).test_mark) {
            fns.retain(|&d| self.def(d).test_mark);
        }
    }

    #[must_use]
    #[track_caller]
    pub fn def_nr(&self, name: &str) -> u32 {
        let d = self
            .def_names
            .get_or_std(name, self.source)
            .unwrap_or(u32::MAX);
        if d == u32::MAX {
            return self.crossed(name, true);
        }
        // `@FR-F-Std` (C23-R6) — a stdlib item that is not `pub` is the compiler's: a program
        // or library may define the same name for itself ([`Self::written_nr`] reaches that),
        // and the compiler's lookup still answers the stdlib's.
        if d != u32::MAX
            && self.definitions[d as usize].source != STD_SOURCE
            && let Some(s) = self.def_names.get(name, STD_SOURCE)
            && !self.definitions[s as usize].pub_visible
        {
            return s;
        }
        d
    }

    /// C23-R7 — the definition the compiler made under `name` ([`Self::add_made`]): its
    /// lambdas, their closure records, a parameter default's function.  A program's definition
    /// of the same name is [`Self::def_nr`]'s, never this one's.
    #[must_use]
    #[track_caller]
    pub fn made_nr(&self, name: &str) -> u32 {
        match self
            .def_names
            .get_or_std(&made_key(name, true), self.source)
        {
            Some(d) => d,
            None => self.crossed(name, false),
        }
    }

    /// Install `function` as the body of definition `d`, carrying `d`'s kind
    /// ([`Function::made_def`]), so [`Self::fn_def_nr`] finds `d` again from the body alone.
    pub fn set_body(&mut self, d: u32, mut function: Function) {
        function.made_def = self.definitions[d as usize].made;
        self.definitions[d as usize].variables = function;
    }

    /// C23-R7 — the definition `function` is the body of, found by its kind.
    #[must_use]
    #[track_caller]
    pub fn fn_def_nr(&self, function: &Function) -> u32 {
        if function.made_def {
            self.made_nr(&function.name)
        } else {
            self.def_nr(&function.name)
        }
    }

    /// C23-R7 — a lookup of one kind that missed: none, and under `LOFT_NAME_KIND=1` a report
    /// with the site that asked when the other kind's table holds `name` (a site asking for the
    /// wrong kind misses its definition).
    #[track_caller]
    fn crossed(&self, name: &str, written: bool) -> u32 {
        // A miss is common (a name probed before it is declared), so the other table is read
        // only when the report is on: its key costs an allocation.
        if !crate::variables::name_kind_check() {
            return u32::MAX;
        }
        let other = self
            .def_names
            .get_or_std(&made_key(name, written), self.source)
            .unwrap_or(u32::MAX);
        if other != u32::MAX {
            eprintln!(
                "[name-kind] definition `{name}` asked as {} found {} at {}",
                if written { "written" } else { "made" },
                if written { "made" } else { "written" },
                std::panic::Location::caller()
            );
        }
        u32::MAX
    }

    /// C23-R7 — [`Self::add_def`] for a definition the compiler makes: [`Self::made_nr`] finds
    /// it and [`Self::def_nr`] does not, so a program may define the same name for itself.
    pub fn add_made_def(&mut self, name: &str, position: &Position, def_type: DefType) -> u32 {
        let outer = std::mem::replace(&mut self.minting_made, true);
        let d = self.add_def(name, position, def_type);
        self.minting_made = outer;
        d
    }

    /// C23-R7 — [`Self::add_fn`] for a function the compiler makes (a lambda, a parameter
    /// default's function, a `par` worker), as [`Self::add_made_def`].
    pub fn add_made_fn(&mut self, lexer: &mut Lexer, fn_name: &str, arguments: &[Argument]) -> u32 {
        let outer = std::mem::replace(&mut self.minting_made, true);
        let d = self.add_fn(lexer, fn_name, arguments);
        self.minting_made = outer;
        d
    }

    /// The current source's own binding of `name`, else the standard library's — what
    /// [`Self::def_nr`] answered before a private stdlib item became the compiler's.
    #[must_use]
    pub fn own_or_std(&self, name: &str) -> u32 {
        self.def_names
            .get_or_std(name, self.source)
            .unwrap_or(u32::MAX)
    }

    /// `@FR-F-Std` (C23-R6) — the definition a name a PROGRAM wrote reaches: the current
    /// source's own first, then the standard library's only when it is `pub`.  The stdlib's
    /// private items (its operator functions, the targets the compiler lowers to) are not in a
    /// program's namespace, so a program's own definition of such a name is what it calls,
    /// and with none the name is unknown.  [`Self::def_nr`] stays the compiler's lookup.
    #[must_use]
    pub fn written_nr(&self, name: &str) -> u32 {
        if self.source == STD_SOURCE {
            return self.def_nr(name);
        }
        if let Some(own) = self.def_names.get(name, self.source) {
            return own;
        }
        match self.def_names.get(name, STD_SOURCE) {
            Some(s) if self.definitions[s as usize].pub_visible => s,
            _ => u32::MAX,
        }
    }

    /// `@FR-F-Std` — the function `name` a program is entered by: a test, `main`, a breakpoint, a
    /// call from the host.  The name is the program's, so its own function answers it, also beside
    /// a stdlib one of that name that is not `pub`.
    #[must_use]
    pub fn entry_nr(&self, name: &str) -> u32 {
        let key = format!("n_{name}");
        match self.written_nr(&key) {
            u32::MAX => self.def_nr(&key),
            own => own,
        }
    }

    /// `@FR-F-Std` — `d` as a name a program wrote may reach it: `d` itself, or — when `d` is
    /// a stdlib item that is not `pub` — the current source's own definition of `key`.
    #[must_use]
    pub fn written_or_own(&self, d: u32, key: &str) -> u32 {
        if d == u32::MAX
            || self.source == STD_SOURCE
            || self.definitions[d as usize].source != STD_SOURCE
            || self.definitions[d as usize].pub_visible
        {
            return d;
        }
        self.def_names.get(key, self.source).unwrap_or(u32::MAX)
    }

    /// @PLN125 arc B — the scope-end hook declared for a type, or `u32::MAX` when it has
    /// none.
    ///
    /// The lookup is keyed to the source that defines the TYPE, not to whichever source is
    /// current. `def_nr` searches `self.source` and the stdlib, and both askers run AFTER
    /// parsing — by then the current source is the main program — so a hook declared in a
    /// library was reachable only when @PLN102 @C97 had also injected it into the global
    /// namespace, which happens for a `pub` function and not for a private one. The effect
    /// was a hook the compiler VALIDATED (`check_drop_signature` accepts it) and then never
    /// called anywhere, including inside its own package: a `#c` handle a cursor was written
    /// to release stayed open, silently. A drop belongs to its type, so the type's source is
    /// the one place to ask.
    ///
    /// One home for the fact, because the two askers must agree: the emitter puts the call
    /// in, and the never-read lint stays quiet for a binding held only for its drop. If they
    /// disagreed, one of the two would be wrong about the same declaration.
    #[must_use]
    pub fn drop_hook_nr(&self, type_def: u32) -> u32 {
        if type_def == u32::MAX || type_def as usize >= self.definitions.len() {
            return u32::MAX;
        }
        let key = Self::mangle_method(&self.def(type_def).name, Self::DROP_KEY);
        self.type_hook(type_def, &key)
    }

    /// The implicit method `key` (a drop or copy hook, or a cascade) OF THIS TYPE: the one in
    /// the type's own source, else one declared elsewhere — the program's own source or the
    /// stdlib — whose `self` is this type (`operator drop(self: lib::T)` in the program).
    ///
    /// `@FR-Op-Hook`: a hook belongs to the type its `self` names.  The key is spelled from the
    /// type's bare NAME, so a lookup by key alone also answers for every other type of that
    /// name — a program's `Material` beside a library's (loft#2888).  A candidate is kept only
    /// when [`Self::hook_takes`] says its `self` is the type asked about.  No call site can
    /// check this instead: a hook is called implicitly, where no argument check runs.
    #[must_use]
    pub fn type_hook(&self, type_def: u32, key: &str) -> u32 {
        let nr = self.source_nr(self.def(type_def).source, key);
        let nr = if nr == u32::MAX { self.def_nr(key) } else { nr };
        if nr == u32::MAX || self.hook_takes(nr, type_def) {
            nr
        } else {
            u32::MAX
        }
    }

    /// Does the function `f` take a value of `type_def` as its `self` — the type itself, the
    /// template of a generic instance (`method_family`), or a variant's enum?
    ///
    /// Only a `self` that is a record or an enum is matched: those are the definitions two
    /// sources can each declare under one name.  Any other `self` — a collection's cascade
    /// takes `vector<T>`, which `type_def_nr` maps to the generic `vector` def — answers yes,
    /// as does a function without parameters (no hook has that shape; the declaration checks,
    /// `check_drop_signature`, refuse one), so neither is held to a match it cannot state.
    #[must_use]
    pub fn hook_takes(&self, f: u32, type_def: u32) -> bool {
        let Some(first) = self.def(f).attributes.first() else {
            return true;
        };
        let takes = self.type_def_nr(&first.typedef);
        if takes == u32::MAX
            || !matches!(
                self.def_type(takes),
                DefType::Struct | DefType::Enum | DefType::EnumValue
            )
        {
            return true;
        }
        takes == type_def
            || takes == self.method_family(type_def)
            || (self.def_type(type_def) == DefType::EnumValue
                && takes == self.def(type_def).parent())
    }

    /// Is `d_nr` a function a drop site calls: a type's own `OpDrop` hook, its `OpDropAll` cascade,
    /// or the skip-capable `OpDropAllExcept`?  The reverse of [`Self::drop_hook_nr`],
    /// [`Self::drop_cascade_nr`] and [`Self::drop_cascade_except_nr`], spelled with the same method
    /// names they mangle.
    #[must_use]
    pub fn is_drop_function(&self, d_nr: u32) -> bool {
        if d_nr == u32::MAX || d_nr as usize >= self.definitions.len() {
            return false;
        }
        let def = self.def(d_nr);
        def.def_type == DefType::Function
            && [Self::DROP_SUFFIX, "_OpDropAll", "_OpDropAllExcept"]
                .iter()
                .any(|m| def.name.ends_with(m))
    }

    /// Is `d_nr` a cascade the compiler synthesizes — a type's `OpDropAll`, `OpDropAllExcept` or
    /// `OpCopyAll` — rather than a hook the program wrote?  A cascade walks the record's own
    /// members where they live: each one it binds is a walk position, released or filled in
    /// place, never a value of its own (`@FR-H-DropOnce`).
    #[must_use]
    pub fn is_synthesized_cascade(&self, d_nr: u32) -> bool {
        if d_nr == u32::MAX || d_nr as usize >= self.definitions.len() {
            return false;
        }
        let def = self.def(d_nr);
        def.def_type == DefType::Function
            && ["_OpDropAll", "_OpDropAllExcept", "_OpCopyAll"]
                .iter()
                .any(|m| def.name.ends_with(m))
    }

    /// Is `d_nr` the cascade of a type no file declares — the `__nullable<S>` a `S?` field
    /// is stored as or one of its two variants, a tuple's record, a generic type's instance, the
    /// captures of a lambda in a generic's instance?  Whichever file names such a
    /// type first makes it, so its cascade is no one file's (@PLN249 B10c): a file built apart
    /// writes its own copy.
    #[must_use]
    pub fn is_cascade_of_spelled_type(&self, d_nr: u32) -> bool {
        let spelled = |t: u32| {
            (t as usize) < self.definitions.len() && {
                let def = self.def(t);
                def.name.contains('<') || def.synthetic == Some("closure_instance")
            }
        };
        self.is_synthesized_cascade(d_nr)
            && self.def(d_nr).attributes.first().is_some_and(|a| {
                let t = self.type_def_nr(a.typedef.base());
                spelled(t)
                    || ((t as usize) < self.definitions.len()
                        && self.def(t).def_type == DefType::EnumValue
                        && spelled(self.def(t).parent))
            })
    }

    /// Does this program declare ANY `OpDrop`?
    ///
    /// The cheap gate in front of the whole cascade: with no hook anywhere, no type can own
    /// a droppable, so every walk below would answer `false` and every synthesis step would
    /// produce nothing. That is the overwhelmingly common program, and it should not pay for
    /// a feature it does not use.
    #[must_use]
    pub fn any_drop_hook(&self) -> bool {
        self.definitions
            .iter()
            .any(|d| d.def_type == DefType::Function && d.name.ends_with(Self::DROP_SUFFIX))
    }

    /// @PLN139 — the function that releases everything a value of this type owns: the
    /// synthesized CASCADE when the type has members to release, else the type's own hook.
    ///
    /// This is what a drop site calls. The two-level answer is why the cascade is only
    /// synthesized for types that actually own a member (`Parser::synth_drop_cascades`): a
    /// type whose drop is just its own hook keeps calling that hook directly, so a program
    /// that owns no containers is byte-identical to one compiled before the cascade existed.
    /// `@FR-H-Drop` / D-heap-13 — the per-element `vector<T>` DEF (the `DefType::Vector`
    /// [`Self::vector_def`] mints beside the wrapper), or `u32::MAX` where this program never
    /// built one — then no binding of that type exists to release.
    ///
    /// The DROP sites' own narrow question, and deliberately not [`Type::heap_def_nr`]
    /// widened: that predicate's `Reference | Enum` pattern is written out across the parser,
    /// the scope pass, both backends and the hoist, so widening IT moves all of them at once
    /// (`formal/heap-history.md` D-heap-13 records the count).
    ///
    /// Found by the element's DEFINITION, in whichever source recorded it: the passes that ask
    /// run with the program's source current, where a library's `vector<Ch>` has no name and a
    /// program's own `Ch` has the same one.  Of several (each source records its own) the first,
    /// which is one type and one release; one that says its element goes before one only a
    /// layout named, since a release walks the element.
    #[must_use]
    pub fn collection_def_nr(&self, elem: &Type) -> u32 {
        let bare = Type::Vector(Box::new(elem.without_deps()), Deps::none());
        let find = |name: &str| {
            self.def_names
                .every(name)
                .filter(|&d| self.def_type(d) == DefType::Vector && self.is_vector_of(d, elem))
                .min_by_key(|&d| (!matches!(self.def(d).returned.base(), Type::Vector(..)), d))
        };
        find(&bare.name(self))
            .or_else(|| find(&self.apart_vector_name(elem)))
            .unwrap_or(u32::MAX)
    }

    /// Is `d`, a definition named as a vector of `elem` is, the vector of that very type — and
    /// not of another one of its name?  One made for a layout alone ([`Self::check_vector`])
    /// says its element as its parent.
    fn is_vector_of(&self, d: u32, elem: &Type) -> bool {
        match self.def(d).returned.base() {
            Type::Vector(held, _) => {
                Self::element_definition(held) == Self::element_definition(elem)
            }
            _ => self.def(d).parent == self.type_def_nr(elem),
        }
    }

    /// The one definition an element of type `t` is spelled from, past `?` and nested vectors:
    /// a record, an enum or a keyed collection's record.
    fn element_definition(t: &Type) -> Option<u32> {
        match t.base() {
            Type::Vector(inner, _) => Self::element_definition(inner),
            Type::Enum(d, _, _)
            | Type::Reference(d, _)
            | Type::Sorted(d, _, _)
            | Type::Index(d, _, _)
            | Type::Radix(d, _, _)
            | Type::Trie(d, _, _)
            | Type::Hash(d, _, _) => Some(*d),
            _ => None,
        }
    }

    /// The name of a vector of `elem` where another type of the element's name has the plain
    /// one: the definition's identity behind it, as [`Self::vector_wrapper_name`] does.
    fn apart_vector_name(&self, elem: &Type) -> String {
        let mut name = Type::Vector(Box::new(elem.without_deps()), Deps::none()).name(self);
        if let Some(d) = Self::element_definition(elem) {
            name.push('#');
            name.push_str(&self.declared_identity(d));
        }
        name
    }

    /// The definition key of `type_def`'s synthesized drop cascade —
    /// `t_<LEN><spelling>_<method>`, for `OpDropAll` or `OpDropAllExcept`.
    ///
    /// ONE home for the name, so the parser's mint
    /// ([`Parser::drop_cascade_name`](crate::parser::Parser::drop_cascade_name)) and every
    /// lookup here spell the same key; two homes could only drift.
    ///
    /// An enum VARIANT is qualified by its enum (`E::Some`). A variant's name is unique only
    /// WITHIN its enum — that is what [`Self::variant_of`] exists to say — so a bare `Some`
    /// names no one type. Every `τ?` lowers to a `__nullable<τ>` whose variant is `Some`, so
    /// two droppable types used as nullable FIELDS mint the same cascade key twice, and the
    /// second trips the dual-definition guard.
    #[must_use]
    pub fn drop_cascade_key(&self, type_def: u32, method: &str) -> String {
        let def = self.def(type_def);
        if self.def_type(type_def) == DefType::EnumValue
            && def.parent() != u32::MAX
            && (def.parent() as usize) < self.definitions.len()
        {
            let owner = self.def(def.parent()).name();
            return Self::mangle_method(&format!("{owner}::{}", def.name()), method);
        }
        Self::mangle_method(def.name(), method)
    }

    /// Every lambda whose closure record has a drop cascade, paired with that cascade: the
    /// arms `OpDropFnRef` dispatches over (`@FR-L-CapOwn`, loft#1609).  A fn-ref's run-time
    /// `d_nr` names the lambda; a lambda absent here has nothing to drop.
    #[must_use]
    pub fn closure_drops(&self) -> Vec<(u32, u32)> {
        (0..self.definitions())
            .filter_map(|d| {
                let record = self.def(d).closure_record();
                if record == u32::MAX {
                    return None;
                }
                let cascade = self.drop_cascade_nr(record);
                (cascade != u32::MAX).then_some((d, cascade))
            })
            .collect()
    }

    /// Does any lambda's closure record have a drop cascade?  Gates `OpDropFnRef`, which is
    /// a no-op in a program where [`Self::closure_drops`] is empty.
    #[must_use]
    pub fn any_closure_drop(&self) -> bool {
        (0..self.definitions()).any(|d| {
            let record = self.def(d).closure_record();
            record != u32::MAX && self.drop_cascade_nr(record) != u32::MAX
        })
    }

    /// Does anything in this program RELEASE on a value's death — a drop hook, or a closure
    /// record's cascade over the stores it adopted (`@FR-L-CapOwn`)?  The gate of the rules
    /// that judge a copy and a move ((H-Copy-Refuse), (H-Spent)): both kinds of release are
    /// owned, and a copy of either releases it twice.
    #[must_use]
    pub fn any_release(&self) -> bool {
        self.any_drop_hook() || self.any_closure_drop()
    }

    /// Take definition `d` out of the name index and rename it `<name>`[`RETIRED`], so no
    /// lookup by its old name — a fresh one, or the index a cached program rebuilds from
    /// names — finds it again.  The definition itself stays where it is: code that already
    /// calls it keeps a valid target.
    pub fn retire_def_name(&mut self, d: u32) {
        debug_assert!(!self.definitions[d as usize].name.ends_with(RETIRED));
        let name = self.definitions[d as usize].name.clone();
        let source = self.definitions[d as usize].source;
        let made = self.definitions[d as usize].made;
        self.def_names.remove(&made_key(&name, made), source);
        self.def_names.remove(&made_key(&name, made), STD_SOURCE);
        self.definitions[d as usize].name = format!("{name}{RETIRED}");
        let renamed = self.definitions[d as usize].name.clone();
        self.def_names
            .insert_if_absent(&made_key(&renamed, made), source, d);
    }

    /// The name definition `d` was declared under — its name, less the suffix a retirement
    /// added.  What two parses of one program agree on, when only one of them ran the pass
    /// that retired it (a live-reload shadow session parses and stops).
    #[must_use]
    pub fn def_identity(&self, d: u32) -> &str {
        let name = &self.def(d).name;
        name.strip_suffix(RETIRED).unwrap_or(name)
    }

    /// `@FR-H-Drop` — the release function a scope end runs on a variable of type `tp`: a
    /// record's cascade (a struct-enum binding is a heap record with a discriminator at its
    /// head), a collection's own cascade over its elements, `u32::MAX` for a type whose end
    /// runs no hook.  The collection's is the COLLECTION's def (`collection_def_nr`), not the
    /// wrapper record's: a `vector<T>` binding's address is the wrapper record's on `--native`
    /// alone, and a collection cascade walks `self`, so one IR releases on both backends.
    /// The scope pass emits it (`scopes::drops::drop_hook`) and the store records ask it
    /// (`hook_skipped`), so a release the one emits is the release the other expects.
    #[must_use]
    pub fn release_cascade_nr(&self, tp: &Type) -> u32 {
        match tp.base() {
            Type::Reference(d, _) | Type::Enum(d, true, _) => self.drop_cascade_nr(*d),
            Type::Vector(elem, _) => self.drop_cascade_nr(self.collection_def_nr(elem)),
            _ => u32::MAX,
        }
    }

    #[must_use]
    pub fn drop_cascade_nr(&self, type_def: u32) -> u32 {
        if type_def == u32::MAX || type_def as usize >= self.definitions.len() {
            return u32::MAX;
        }
        let key = self.drop_cascade_key(type_def, "OpDropAll");
        let nr = self.type_hook(type_def, &key);
        if nr != u32::MAX {
            return nr;
        }
        self.drop_hook_nr(type_def)
    }

    /// The skip-capable variant of the cascade —
    /// `t_<LEN><Type>_OpDropAllExcept(self, skip, depth, at)` releases everything the type owns
    /// EXCEPT the member the PATH `(skip, depth)` names: `skip` byte offsets from this
    /// record, `depth` levels below it.  Both, because a member at offset 0 of a nested
    /// record shares its owner's address.  An ELEMENT has no byte path from its owner (it
    /// lives in its vector's record): `at` names it by reference, and each element walk of the
    /// record's own vector members skips the element equal to it — the null reference, and a
    /// path of depth 0, where nothing is skipped that way.
    ///
    /// `(H-Drop)`'s responsibility clause, field-grained: a closure that took a record's store
    /// over through one member (`@FR-L-CapOwn`, @C180, `capture_takeover`) runs that member's
    /// hooks at its own release, so the record's end releases every OTHER member.  A struct
    /// whose cascade releases a member has one (`Parser::synth_drop_cascades`); `u32::MAX` for
    /// any other type, and the take-over then leaves the record a borrow.
    #[must_use]
    pub fn drop_cascade_except_nr(&self, type_def: u32) -> u32 {
        if type_def == u32::MAX || type_def as usize >= self.definitions.len() {
            return u32::MAX;
        }
        let key = self.drop_cascade_key(type_def, "OpDropAllExcept");
        self.type_hook(type_def, &key)
    }

    /// Does this type have a SYNTHESIZED drop cascade (as opposed to only its own hook)?
    ///
    /// The question stage C asks before treating a copy into a container as a MOVE: a source
    /// may only stop dropping when something else has taken over. While the cascade covers
    /// fields but not yet enum payloads or collection elements (@PLN139 stages D/E), this is
    /// what keeps the two halves in step — a container the cascade cannot yet release does
    /// not take ownership, so its source keeps dropping and nothing is silently leaked.
    #[must_use]
    pub fn has_drop_cascade(&self, type_def: u32) -> bool {
        if type_def == u32::MAX || type_def as usize >= self.definitions.len() {
            return false;
        }
        let key = self.drop_cascade_key(type_def, "OpDropAll");
        self.type_hook(type_def, &key) != u32::MAX
    }

    /// @PLN139 stage A — does dropping a value of this type require doing ANYTHING?
    ///
    /// True when the type declares `OpDrop` itself, or when it transitively OWNS a member
    /// that does: a struct field, an enum variant's payload, a collection's element. It is
    /// the question the drop cascade asks per type, and the reason it is a separate fact
    /// from [`drop_hook_nr`](Self::drop_hook_nr): the hook answers *"does T run code of its
    /// own"*, this answers *"does T's death mean any work at all"*. A wrapper with no hook
    /// of its own around a type that has one answers `false` to the first and `true` here,
    /// and that combination is exactly loft#849 — the container nobody drops.
    ///
    /// **Cycle-guarded, because a type may reach itself.** A tree node holding
    /// `children: vector<Node>` is ordinary loft, and a naive walk recurses forever. A def
    /// already on the current path answers `false`: it contributes nothing the walk has not
    /// already asked about, so the fixpoint is the union over the acyclic paths.
    ///
    /// Answering per CALL rather than memoising is deliberate at this stage — the query is
    /// asked once per type at a drop site, not per site, and a cache would have to be
    /// invalidated as definitions arrive (a library's hook is registered after its type).
    /// If a later stage measures it hot, the memo belongs beside `known_type`, keyed the
    /// same way.
    #[must_use]
    pub fn owns_droppable(&self, type_def: u32) -> bool {
        let mut path = HashSet::new();
        self.owns_droppable_walk(type_def, &mut path)
    }

    /// `@FR-L-CapOwn` — the closure record a struct's fn FIELD is built into, where that record
    /// has something to release: a captured store it may adopt (an attribute typed `Reference`
    /// with deps), or a captured droppable.  The record lives in the struct's own store
    /// (`OpChildRec`, loft#1867), so the struct answers for what it adopted, as it answers for
    /// any other member.  One lambda per field (`assigned_lambda_d_nr`).
    #[must_use]
    pub fn fn_field_record(&self, a: &Attribute) -> Option<u32> {
        if !matches!(a.typedef.base(), Type::Function(..)) || a.assigned_lambda_d_nr == u32::MAX {
            return None;
        }
        let record = self.def(a.assigned_lambda_d_nr).closure_record();
        if record == u32::MAX {
            return None;
        }
        let holds = self
            .def(record)
            .attributes()
            .iter()
            .any(|c| matches!(c.typedef.base(), Type::Reference(_, deps) if !deps.is_empty()));
        (holds || self.owns_droppable(record)).then_some(record)
    }

    fn owns_droppable_walk(&self, d_nr: u32, path: &mut HashSet<u32>) -> bool {
        if d_nr == u32::MAX || d_nr as usize >= self.definitions.len() {
            return false;
        }
        if !path.insert(d_nr) {
            return false; // already on this path — see the cycle note above
        }
        if self.drop_hook_nr(d_nr) != u32::MAX || d_nr == self.iterator_def() {
            return true;
        }
        if self.def(d_nr).attributes().iter().any(|a| {
            self.type_owns_droppable(&a.typedef, path)
                || (d_nr < self.fn_fields_settled && self.fn_field_record(a).is_some())
        }) {
            return true;
        }
        // An enum's variants are its CHILDREN, not its attributes, and each carries its own
        // payload fields — so a droppable in `WH { h: H }` is reachable only this way.
        self.children_of(d_nr)
            .filter(|&c| self.def_type(c) == DefType::EnumValue)
            .any(|c| self.owns_droppable_walk(c, path))
    }

    /// The [`owns_droppable`](Self::owns_droppable) walk over a member's TYPE — the step
    /// that decides which type constructors can carry a droppable inside them.
    ///
    /// Every heap-record constructor forwards to its record definition; `Vector` and the
    /// keyed collections forward to their element, because owning a collection of
    /// droppables is owning the droppables. `Optional` / `RefVar` / `Rewritten` are
    /// wrappers over a base type and peel. A `Function` does NOT forward: what a closure holds
    /// is known per FIELD, by the record that owns the field ([`Self::fn_fields_settled`]).
    /// Does a value of this TYPE own a droppable somewhere inside it — a struct through
    /// its fields, a vector through its elements, at any depth?  The type-level twin of
    /// [`Self::owns_droppable`], for a container that has no def of its own (a `vector<S>`).
    #[must_use]
    pub fn type_owns_droppable_anywhere(&self, t: &Type) -> bool {
        let mut inner = t;
        while let Type::Vector(b, _) | Type::Optional(b) | Type::RefVar(b) | Type::Rewritten(b) =
            inner
        {
            inner = b;
        }
        let (Type::Reference(d, _)
        | Type::Enum(d, true, _)
        | Type::Sorted(d, _, _)
        | Type::Index(d, _, _)
        | Type::Radix(d, _, _)
        | Type::Trie(d, _, _)
        | Type::Hash(d, _, _)) = inner.base()
        else {
            return self.type_owns_droppable(inner, &mut HashSet::new());
        };
        let known = self
            .droppable_memo
            .with(|m: Option<&mut HashMap<u32, bool>>| m.as_ref()?.get(d).copied());
        if let Some(owns) = known {
            return owns;
        }
        let owns = self.owns_droppable_walk(*d, &mut HashSet::new());
        self.droppable_memo
            .with(|m: Option<&mut HashMap<u32, bool>>| m.map(|m| m.insert(*d, owns)));
        owns
    }

    /// Keep what [`Self::type_owns_droppable_anywhere`] answers for a record until the span
    /// drops: a fact of types alone, for a stretch in which no type changes.
    pub(crate) fn open_droppable_memo(&self) -> ScopedSpan {
        self.droppable_memo.open(HashMap::<u32, bool>::default())
    }

    /// Does a value of this TYPE hold a generator handle somewhere inside it — the part of
    /// [`Self::type_owns_droppable_anywhere`] that is owned DATA rather than a resource with a
    /// hook (loft#1585): a removal releases it where `(H-Drop-Not)` runs no hook.
    #[must_use]
    pub fn type_holds_generator(&self, t: &Type) -> bool {
        fn walk(data: &Data, t: &Type, path: &mut HashSet<u32>) -> bool {
            match t {
                Type::Iterator(..) => true,
                Type::Reference(d, _)
                | Type::Enum(d, true, _)
                | Type::Sorted(d, _, _)
                | Type::Index(d, _, _)
                | Type::Hash(d, _, _)
                | Type::Radix(d, _, _)
                | Type::Trie(d, _, _) => {
                    path.insert(*d)
                        && (data
                            .def(*d)
                            .attributes
                            .iter()
                            .any(|a| walk(data, &a.typedef, path))
                            || data
                                .children_of(*d)
                                .filter(|&c| data.def_type(c) == DefType::EnumValue)
                                .any(|c| {
                                    data.def(c)
                                        .attributes
                                        .iter()
                                        .any(|a| walk(data, &a.typedef, path))
                                }))
                }
                Type::Vector(e, _) => walk(data, e, path),
                Type::Optional(i) | Type::RefVar(i) | Type::Rewritten(i) => walk(data, i, path),
                Type::Tuple(es) => es.iter().any(|e| walk(data, e, path)),
                _ => false,
            }
        }
        walk(self, t, &mut HashSet::new())
    }

    /// The name of the function that releases the generator frames a KEYED collection's
    /// records hold (loft#1601) — one per collection type, synthesized beside the drop
    /// cascades (`Parser::synth_drop_cascades`) and called where the collection dies.
    #[must_use]
    pub fn keyed_frames_name(&self, tp: &Type) -> String {
        format!("__frames_{}", tp.base().without_deps().name(self))
    }

    /// Is `tp` a keyed collection whose records hold a generator handle (loft#1601)?
    #[must_use]
    pub fn keyed_holds_generator(&self, tp: &Type) -> bool {
        matches!(
            tp.base(),
            Type::Sorted(_, _, _)
                | Type::Index(_, _, _)
                | Type::Hash(_, _, _)
                | Type::Radix(_, _, _)
                | Type::Trie(_, _, _)
        ) && self.type_holds_generator(tp)
    }

    fn type_owns_droppable(&self, t: &Type, path: &mut HashSet<u32>) -> bool {
        match t {
            Type::Reference(d, _)
            | Type::Enum(d, true, _)
            | Type::Sorted(d, _, _)
            | Type::Index(d, _, _)
            | Type::Radix(d, _, _)
            | Type::Trie(d, _, _)
            | Type::Hash(d, _, _) => self.owns_droppable_walk(*d, path),
            Type::Vector(elm, _) => self.type_owns_droppable(elm, path),
            Type::Optional(inner) | Type::RefVar(inner) | Type::Rewritten(inner) => {
                self.type_owns_droppable(inner, path)
            }
            Type::Tuple(elms) => elms.iter().any(|e| self.type_owns_droppable(e, path)),
            // A generator handle owns its frame (loft#1585): whatever holds one releases it.
            Type::Iterator(..) => true,
            _ => false,
        }
    }

    /// The stdlib's `type iterator` — the definition a stored generator handle has
    /// (loft#1585) — or `u32::MAX` before the stdlib declares it.
    #[must_use]
    pub fn iterator_def(&self) -> u32 {
        self.source_nr(0, "iterator")
    }

    /// Does any record field or collection element hold a generator handle?  Such a member is
    /// released by its container's cascade (loft#1585), so the cascade pass has work even in
    /// a program that declares no `OpDrop`.
    #[must_use]
    pub fn any_generator_member(&self) -> bool {
        fn holds(t: &Type) -> bool {
            match t {
                Type::Iterator(..) => true,
                Type::Vector(e, _) => holds(e),
                Type::Optional(i) | Type::Rewritten(i) => holds(i),
                Type::Tuple(es) => es.iter().any(holds),
                _ => false,
            }
        }
        self.definitions.iter().any(|d| {
            matches!(
                d.def_type,
                DefType::Struct | DefType::EnumValue | DefType::Vector
            ) && (d.attributes.iter().any(|a| holds(&a.typedef)) || holds(&d.returned))
        })
    }

    /// Could this definition be a lazy driver, and must it therefore be checked?
    ///
    /// Two rules, because the two names mean different things:
    ///
    /// - **`lazy_fetch` exactly** is THE driver name. A function called that is
    ///   claiming to be one, so a wrong shape is a mistake worth naming rather
    ///   than a function to walk past.
    /// - **`lazy_fetch_<anything>`** is the namespace that lets a program declare
    ///   more than one (loft refuses a redefinition, so two drivers need two
    ///   names). The suffix is FREE and carries no meaning — what a driver serves
    ///   is read off its collection parameter, never guessed from its name — so
    ///   membership needs a second signal: **the first parameter is a keyed
    ///   collection.**
    ///
    /// That second rule is not fussiness. Anyone writing a driver names its
    /// helpers after it — `lazy_fetch_row`, `lazy_fetch_query` — and under a
    /// name-only rule each of those was read as a malformed driver and poisoned
    /// the whole lazy path, including the perfectly good driver beside it.
    pub(crate) fn is_lazy_driver_candidate(&self, d_nr: u32) -> bool {
        let def = self.def(d_nr);
        if def.def_type != DefType::Function {
            return false;
        }
        if def.name == "n_lazy_fetch" {
            return true;
        }
        if !def.name.starts_with("n_lazy_fetch_") {
            return false;
        }
        def.attributes()
            .iter()
            .find(|a| !a.hidden)
            .is_some_and(|a| Self::collection_element(&a.typedef).is_some())
    }

    /// The element type a keyed-collection type holds, if it is one.
    fn collection_element(t: &Type) -> Option<u32> {
        match t.base() {
            Type::Hash(tp, _, _)
            | Type::Index(tp, _, _)
            | Type::Sorted(tp, _, _)
            | Type::Radix(tp, _, _)
            | Type::Trie(tp, _, _) => Some(*tp),
            _ => None,
        }
    }

    /// @PLN133 S8/S9 — the program's lazy DRIVERS, checked, keyed by what they serve.
    ///
    /// A collection bound to a scheme core has no Rust driver for is fetched by
    /// calling a loft function. Both backends have to agree about which driver a
    /// miss reaches and whether it is usable, so the question has ONE home: the
    /// interpreter pushes arguments in this order and looks the driver up by
    /// element type, and the native generator installs one pointer per driver
    /// under the same key — a disagreement caught in only one of them is how the
    /// two would start answering different things for one lookup.
    ///
    /// Required shape — the collection, its source, and the key in whichever of
    /// two spellings it arrived in:
    ///
    /// ```loft
    /// fn lazy_fetch(coll: hash<Person[id]>, source: text,
    ///               key_int: integer, key_text: text) -> integer
    /// ```
    ///
    /// **The element type is the KEY, and it comes from the parameter.** One
    /// driver per program was not merely a limit: nothing checked that the driver
    /// a miss reached was declared for THAT collection, so a program with two
    /// lazily-bound element types ran the first driver against the second
    /// collection — measured, on both backends, inserting a `Person` into a
    /// `hash<Order[id]>` and reading its `nm` back as an `Order.what`. A wrong
    /// VALUE, silently, which is the class this whole channel exists to keep out.
    ///
    /// Answers each driver as `(element type name, def_nr)`. The name rather than
    /// a number, because the two sides count in different spaces — a parse-time
    /// `Definition` and a runtime `Stores::types` entry — and a name is the one
    /// key both hold without a mapping to keep in step.
    ///
    /// # Errors
    /// When a function in the `lazy_fetch…` namespace has a different shape, or
    /// two of them serve one element type. Refusing beats calling: the arguments
    /// are pushed positionally, so a driver whose shape or subject is wrong reads
    /// someone else's bytes as its own.
    pub fn lazy_fetch_drivers(&self) -> std::result::Result<Vec<(String, u32)>, String> {
        let n = self.definitions.len();
        let mut slot = self
            .lazy_drivers
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((at, cached)) = slot.as_ref()
            && *at == n
        {
            return cached.clone();
        }
        let answer = self.scan_lazy_fetch_drivers();
        *slot = Some((n, answer.clone()));
        answer
    }

    fn scan_lazy_fetch_drivers(&self) -> std::result::Result<Vec<(String, u32)>, String> {
        let mut found: Vec<(String, u32)> = Vec::new();
        for d_nr in 0..self.definitions() {
            if !self.is_lazy_driver_candidate(d_nr) {
                continue;
            }
            let elem = self.lazy_driver_subject(d_nr)?;
            if let Some((_, other)) = found.iter().find(|(e, _)| *e == elem) {
                return Err(format!(
                    "`{}` and `{}` are both lazy drivers for {elem}; one collection type \
                     has one driver",
                    self.def(*other).original_name(),
                    self.def(d_nr).original_name()
                ));
            }
            found.push((elem, d_nr));
        }
        Ok(found)
    }

    /// The element type one driver serves, or why it is not a driver at all.
    fn lazy_driver_subject(&self, d_nr: u32) -> std::result::Result<String, String> {
        let def = self.def(d_nr);
        let nm = def.original_name();
        let visible: Vec<&Attribute> = def.attributes().iter().filter(|a| !a.hidden).collect();
        let wanted = "fn lazy_fetch…(coll: <a keyed collection>, source: text, \
                      key_int: integer, key_text: text) -> integer";
        if visible.len() != 4 {
            return Err(format!(
                "`{nm}` takes {} parameter(s); a lazy driver is `{wanted}`",
                visible.len()
            ));
        }
        let is_text = |t: &Type| matches!(t.base(), Type::Text(_));
        let is_int = |t: &Type| matches!(t.base(), Type::Integer(_));
        let Some(tp) = Self::collection_element(&visible[0].typedef) else {
            return Err(format!(
                "`{nm}`'s first parameter must be the keyed COLLECTION it fills; \
                 a lazy driver is `{wanted}`"
            ));
        };
        let element = self.def(tp).name.clone();
        if !is_text(&visible[1].typedef)
            || !is_int(&visible[2].typedef)
            || !is_text(&visible[3].typedef)
        {
            return Err(format!(
                "`{nm}`'s parameters after the collection must be \
                 `source: text, key_int: integer, key_text: text`; a lazy driver is `{wanted}`"
            ));
        }
        if !is_int(def.returned()) {
            return Err(format!(
                "`{nm}` must answer an integer — 1 inserted, 0 absent; \
                 a lazy driver is `{wanted}`"
            ));
        }
        Ok(element)
    }

    /// The driver that serves `element`, if the program declares one.
    ///
    /// # Errors
    /// Whatever [`Data::lazy_fetch_drivers`] refuses — a malformed driver is
    /// reported even to a miss on a collection it was not for, because a program
    /// carrying one is a program whose next lookup could reach it.
    pub fn lazy_fetch_driver_for(&self, element: &str) -> std::result::Result<Option<u32>, String> {
        Ok(self
            .lazy_fetch_drivers()?
            .into_iter()
            .find(|(e, _)| e == element)
            .map(|(_, d)| d))
    }

    /// @PLN102 arc C — is `source` the compilation's OWNED entry project (vs a
    /// resolved dependency or the stdlib)?  loft numbers sources `STD_SOURCE` (0)
    /// = stdlib, `MAIN_SOURCE` (1) = the entry being compiled, `2..` = imported
    /// dependencies — so a source is owned exactly when it is the entry.  This is
    /// RELATIVE to what is being built: a library's own source is owned when its
    /// author compiles it, and a dependency when a consumer imports it (the
    /// consumer re-parses the library at a `2..` source, never `MAIN_SOURCE`).
    /// The arc-C steer gate (a later step) reads this so a `#superseded` warning
    /// reaches only whoever can act on it.
    ///
    /// Boundary: loft's entry is a single `MAIN_SOURCE` file plus `use`d
    /// libraries; were an entry package ever spread across several sources this
    /// would need the package-path-prefix map, but until then owned == the entry.
    #[must_use]
    pub fn source_is_owned(&self, source: u16) -> bool {
        source == MAIN_SOURCE
    }

    /// @PLN24 arc G — the package that owns `file`, among those that declared C
    /// libraries: the longest declared `pkg_dir` that is a prefix of it.
    ///
    /// The longest-prefix rule is the one the repo already uses to attribute a
    /// definition to its package (`native_symbol_crates`), so a nested package
    /// wins over the parent that contains it.
    #[must_use]
    pub fn c_owner_pkg(&self, file: &str) -> Option<&str> {
        self.c_libraries
            .iter()
            .filter(|c| !c.pkg_dir.is_empty() && file.starts_with(c.pkg_dir.as_str()))
            .max_by_key(|c| c.pkg_dir.len())
            .map(|c| c.pkg_dir.as_str())
    }

    /// Every REQUIRED C library a package ships itself — its `[c] shim`, which
    /// loft built, or a file beside its `loft.toml` — with the file it resolves to on this
    /// host.  These are the C libraries a native program must carry with it: linked into a
    /// static binary, found through `loft::native_bind`'s search order by a dynamic one,
    /// copied by `--out`.  A bare soname is absent here — it is the system's to find — and so
    /// is an optional library, which is opened only when a call needs it.
    #[must_use]
    pub fn shipped_c_libraries(&self) -> Vec<(&CLibrary, std::path::PathBuf)> {
        self.c_libraries
            .iter()
            .filter(|c| !c.optional)
            .filter_map(|c| {
                let dir = std::path::Path::new(&c.pkg_dir);
                let found = crate::platform::existing_lib_beside(
                    dir,
                    &c.name,
                    crate::platform::host_lib_os(),
                )?;
                Some((c, dir.join(found)))
            })
            .collect()
    }

    /// @PLN24 arc G — must a `#c` symbol declared in `file` be resolved at RUN
    /// time rather than linked?
    ///
    /// True when its owning package declares any `[c] optional-libs` entry. The
    /// question is answered per PACKAGE and not per symbol because **a `#c`
    /// declaration does not name the library it comes from** — nothing in the
    /// source says which of a package's libraries exports a given symbol, and
    /// guessing from a name prefix would be a second source of truth of exactly
    /// the kind this plan's invariant refuses.
    ///
    /// The consequence is deliberate and worth stating: a package that declares
    /// only required libraries emits what arc C emitted, byte for byte, so the
    /// lazy path cannot regress a library that never asked for it.
    #[must_use]
    pub fn c_symbol_is_lazy(&self, file: &str) -> bool {
        let Some(pkg) = self.c_owner_pkg(file) else {
            return false;
        };
        self.c_libraries
            .iter()
            .any(|c| c.pkg_dir == pkg && c.optional)
    }

    /// @PLN102 arc C — is the source CURRENTLY being compiled owned (see
    /// [`Data::source_is_owned`])?  This is the caller-provenance fact the steer
    /// gate reads at a call site: `self.source` is the source of the code doing
    /// the call, so a steer fires only when the caller is the entry project,
    /// never when the call sits in a re-parsed dependency's or the stdlib's source.
    #[must_use]
    pub fn caller_source_is_owned(&self) -> bool {
        self.source_is_owned(self.source)
    }

    /// The definition keyed `name` in ANY source, the first one made — for a key that names one
    /// thing program-wide whichever source mints it: an instance of a generic (`@FR-G-Mono`).
    #[must_use]
    pub fn any_source_nr(&self, name: &str) -> u32 {
        self.def_names.first_bound(name).unwrap_or(u32::MAX)
    }

    #[must_use]
    pub fn source_nr(&self, source: u16, name: &str) -> u32 {
        if source == u16::MAX {
            return self.def_nr(name);
        }
        self.def_names.get(name, source).unwrap_or(u32::MAX)
    }

    /// The type an owned vector local of element `elm` is minted as, `main_vector<elm>`: what
    /// the bytecode writer's `OpDatabase` names for it, and every other writer with it.
    #[must_use]
    pub fn owned_vector_type(&self, elm: &Type, source: u16) -> u16 {
        self.name_type(&self.vector_wrapper_name(elm), source)
    }

    /// Is definition `d` a type a value can have — a struct, an enum or one of its variants,
    /// or a named type — and so a type a vector wrapper can be made for?
    fn is_type_def(&self, d: u32) -> bool {
        self.definitions.get(d as usize).is_some_and(|def| {
            matches!(
                def.def_type,
                DefType::Struct | DefType::Enum | DefType::EnumValue | DefType::Type
            )
        })
    }

    /// The name of the record that wraps a vector of `elm` in a store of its own,
    /// `main_vector<elm>` — the one spelling every site that mints, finds or compares such a
    /// wrapper uses.  The wrapper is global (source 0) and found by name, while a type's name
    /// is not unique: a program may declare a `File` beside the standard library's.  So the
    /// first definition of a name (the standard library's, which is parsed first) keeps the
    /// plain wrapper, and each type inside `elm` whose name was first bound to another TYPE adds
    /// `#<its identity>` ([`Data::declared_identity`], a variant's enum before it): never a
    /// definition's number, which follows what else the program holds (`@FR-F-Order`).  A
    /// constant or a function of that name owns no wrapper: the library's constant `E` leaves a
    /// program's `struct E` its plain one.
    #[must_use]
    pub fn vector_wrapper_name(&self, elm: &Type) -> String {
        self.told_apart(format!("main_vector<{}>", elm.name(self)), elm)
    }

    /// The name of the slot of a function value of type `tp` ([`crate::database::Stores::function`]):
    /// the type as it is written, told apart from one that names another type of the same name
    /// as a vector's wrapper is.
    #[must_use]
    pub fn function_slot_name(&self, tp: &Type) -> String {
        self.told_apart(tp.name(self), tp)
    }

    /// `name`, the schema key of `elm`, with the identity of each type in it that is not the
    /// first of its name ([`Self::vector_wrapper_name`]).
    fn told_apart(&self, mut name: String, elm: &Type) -> String {
        // Each definition once, in the order the walk meets it: peeled through `base()` (a
        // nullable element names the same type, @FR-N-Shape), an `Optional` node and the node
        // inside it are the same definition.
        let mut seen: Vec<u32> = Vec::new();
        elm.any_node(&mut |t| {
            if let Type::Enum(d, _, _)
            | Type::Reference(d, _)
            | Type::Sorted(d, _, _)
            | Type::Index(d, _, _)
            | Type::Radix(d, _, _)
            | Type::Trie(d, _, _)
            | Type::Hash(d, _, _) = t.base()
                && !seen.contains(d)
                && (*d as usize) < self.definitions.len()
                && self
                    .def_names
                    .first_bound(&self.definitions[*d as usize].name)
                    // A generic's type-variable placeholder is no earlier type: its wrapper is
                    // spelled `__typevar_<T>` already, so a user's `T` keeps the bare one.
                    .is_some_and(|first| {
                        first != *d
                            && self.is_type_def(first)
                            && !self.is_type_var_placeholder(first)
                    })
            {
                seen.push(*d);
                let _ = {
                    use std::fmt::Write as _;
                    let def = &self.definitions[*d as usize];
                    let owner = match self.definitions.get(def.parent as usize) {
                        Some(e) if def.def_type == DefType::EnumValue => format!("{}::", e.name),
                        _ => String::new(),
                    };
                    write!(name, "#{owner}{}", self.declared_identity(*d))
                };
            }
            false
        });
        name
    }

    /** Get the definition by name
    # Panics
    When an unknown definition is requested
    */
    #[must_use]
    pub fn name_type(&self, name: &str, source: u16) -> u16 {
        let nr = if let Some(nr) = self.def_names.get_or_std(name, source) {
            nr
        } else {
            return u16::MAX;
        };
        self.definitions[nr as usize].known_type
    }

    /** Get the definition by name from a given source file
    # Panics
    When an unknown definition is requested
    */
    #[must_use]
    pub fn source_name(&self, source: u16, name: &str) -> &Definition {
        let Some(nr) = self.def_names.get(name, source) else {
            panic!("Unknown definition {name}");
        };
        &self.definitions[nr as usize]
    }

    /// #271: true if some source defines `name` as a NON-`pub` struct/enum type.
    /// A consumer that `use`s a library only imports the library's `pub` names
    /// (`import_all`), so brace-constructing a private library type resolves to
    /// no definition — letting the parser explain "it's private" instead of a
    /// baffling `Expect token ;` at the `{`.
    pub fn has_private_type(&self, name: &str) -> bool {
        // Over the definitions, cheapest test first: the kind and the visibility are a byte
        // each, and only a private type's name is ever compared.  Asked once per unresolved
        // struct literal, and a walk over the name index compared every name in the program
        // first (1.9 % of a compile of the front-end corpus).
        self.definitions.iter().any(|d| {
            matches!(d.def_type, DefType::Struct | DefType::Enum)
                && !d.pub_visible
                && d.name == name
        })
    }

    /// Import all names from `lib_source` into `into_source`.
    /// Names already present in `into_source` (local definitions) are kept unchanged.
    /// The per-source name-visibility picture: one [`SourceView`] per source that has
    /// any definition or any reachable name, plus every import [`AliasView`].
    ///
    /// This is the state that decides whether an unqualified name resolves, and until
    /// now nothing could look at it: diagnosing why a `use`d library's function was
    /// unknown at a debugger frame took an `eprintln!` in the parser printing
    /// `source_nr(0..3, name)` and a rebuild (@PLN120 E.4).  An alias here is a
    /// `def_names` entry whose source differs from the definition's own — read off the
    /// table itself, so a rebuild that drops aliases shows as an empty list rather
    /// than as a call that mysteriously fails.
    #[must_use]
    pub fn resolution_view(&self) -> (Vec<SourceView>, Vec<AliasView>) {
        let mut defined: std::collections::BTreeMap<u16, usize> = std::collections::BTreeMap::new();
        let mut visible: std::collections::BTreeMap<u16, usize> = std::collections::BTreeMap::new();
        let mut file_of: std::collections::BTreeMap<u16, String> =
            std::collections::BTreeMap::new();
        for d in &self.definitions {
            *defined.entry(d.source).or_default() += 1;
            let f = &d.position.file;
            if !f.is_empty() {
                file_of.entry(d.source).or_insert_with(|| f.to_string());
            }
        }
        let mut aliases = Vec::new();
        for (name, src, def_nr) in self.def_names.iter() {
            *visible.entry(src).or_default() += 1;
            let own = self
                .definitions
                .get(def_nr as usize)
                .map_or(src, |d| d.source);
            if own != src {
                aliases.push(AliasView {
                    name: name.to_string(),
                    into_source: src,
                    from_source: own,
                    def_nr,
                });
            }
        }
        aliases.sort_by(|a, b| {
            (a.into_source, &a.name, a.from_source).cmp(&(b.into_source, &b.name, b.from_source))
        });
        // Library name per source, so a `use`d source is identifiable by the name the
        // program wrote rather than only by path.
        let mut lib_of: std::collections::BTreeMap<u16, String> = std::collections::BTreeMap::new();
        for (lib, src) in &self.use_names {
            lib_of.entry(*src).or_insert_with(|| lib.clone());
        }
        let mut srcs: Vec<u16> = defined.keys().chain(visible.keys()).copied().collect();
        srcs.sort_unstable();
        srcs.dedup();
        let views = srcs
            .into_iter()
            .map(|nr| {
                let name = match (lib_of.get(&nr), file_of.get(&nr)) {
                    (Some(lib), Some(f)) => format!("{lib} ({f})"),
                    (Some(lib), None) => lib.clone(),
                    (None, Some(f)) => f.clone(),
                    (None, None) => "<unknown>".to_string(),
                };
                SourceView {
                    nr,
                    name,
                    defined: defined.get(&nr).copied().unwrap_or(0),
                    visible: visible.get(&nr).copied().unwrap_or(0),
                }
            })
            .collect();
        (views, aliases)
    }

    /// Where `name` is defined and from which sources it is reachable — the
    /// `--why <name>` query.  Returns `(def_nr, own_source, reachable_from)`, with
    /// `reachable_from` carrying `true` when the entry is the definition's own source
    /// and `false` when it is an import alias.  `None` when no source can see it,
    /// which is itself the answer to "why can't I call this".
    #[must_use]
    pub fn visibility_of(&self, name: &str) -> Option<(u32, u16, Vec<(u16, bool)>)> {
        // Functions are stored under the `n_` prefix; accept either spelling.
        let keys = [name.to_string(), format!("n_{name}")];
        let mut def_nr = None;
        let mut reachable: Vec<(u16, bool)> = Vec::new();
        for k in &keys {
            for (_, src, nr) in self.def_names.iter().filter(|(n, _, _)| n == k) {
                let own = self.definitions.get(nr as usize).map_or(src, |d| d.source);
                if own == src && def_nr.is_none() {
                    def_nr = Some((nr, own));
                }
                reachable.push((src, own == src));
            }
        }
        reachable.sort_unstable();
        let (nr, own) = def_nr.or_else(|| {
            // Visible only as an alias (its own source is not in the table) — still
            // report it, using the first alias's target.
            reachable.first().map(|&(src, _)| {
                let nr = keys.iter().find_map(|k| self.def_names.get(k, src));
                (nr.unwrap_or(u32::MAX), src)
            })
        })?;
        Some((nr, own, reachable))
    }

    /// Note a bare `use <qualifier>;` in `into_source`.
    pub fn record_bare_use(&mut self, into_source: u16, qualifier: &str, lib_source: u16) {
        let entry = (into_source, qualifier.to_string(), lib_source);
        if !self.bare_uses.contains(&entry) {
            self.bare_uses.push(entry);
        }
    }

    /// Note qualifier `qualifier` bound onto `lib_source` by a `use` in `into_source` that
    /// is not bare: one with a spec (`use m::*;`) or an alias (`use m as q;`).
    pub fn record_spec_qualifier(&mut self, into_source: u16, qualifier: &str, lib_source: u16) {
        let entry = (into_source, qualifier.to_string(), lib_source);
        if !self.spec_qualifiers.contains(&entry) {
            self.spec_qualifiers.push(entry);
        }
    }

    /// The qualifier `into_source` names `lib_source` by through a bare `use`, if it has one.
    #[must_use]
    pub fn bare_use_qualifier(&self, into_source: u16, lib_source: u16) -> Option<&str> {
        self.bare_uses
            .iter()
            .find(|(into, _, lib)| *into == into_source && *lib == lib_source)
            .map(|(_, q, _)| q.as_str())
    }

    /// The qualifier of a library `into_source` imported with a bare `use`, and that
    /// declares a public `name` (a type, constant or function), or `None`.  A bare `use`
    /// brings in only the qualifier (@C98), so this answers "is this unresolved name
    /// one the program can reach as `<qualifier>::name`?".
    #[must_use]
    pub fn bare_use_provider(&self, name: &str, into_source: u16) -> Option<&str> {
        // Asked for every unresolved name, forward references in pass 1 included, so a
        // file with no bare `use` answers before anything is allocated.
        if !self
            .bare_uses
            .iter()
            .any(|(into, _, _)| *into == into_source)
        {
            return None;
        }
        let fn_key = format!("n_{name}");
        self.bare_uses
            .iter()
            .filter(|(into, _, _)| *into == into_source)
            .find(|&&(_, _, lib)| {
                lib != u16::MAX
                    && [name, fn_key.as_str()]
                        .iter()
                        .any(|key| self.exported(key, lib).is_some())
            })
            .map(|(_, q, _)| q.as_str())
    }

    /// A library `into_source` imports that uses `name` without passing it on: `(the
    /// library's qualifier, the qualifier it would `pub use` to pass the name on)`.  A
    /// plain `use` binds for the importing file's own use only (@C98), so a facade that
    /// wrote `use math;` where it meant `pub use math::*;` answers here — whether its
    /// `use` was a wildcard that kept the name, or bare and never took it.
    #[must_use]
    pub fn hidden_import_provider(
        &self,
        name: &str,
        into_source: u16,
    ) -> Option<(String, String, Option<String>)> {
        if !self.imports_into(into_source) {
            return None;
        }
        let fn_key = format!("n_{name}");
        let mut libs: Vec<u16> = self
            .applied
            .iter()
            .filter(|imp| imp.into_source == into_source)
            .map(|imp| imp.lib_source)
            .chain(
                self.bare_uses
                    .iter()
                    .filter(|(into, _, _)| *into == into_source)
                    .map(|&(_, _, lib)| lib),
            )
            .collect();
        // A library reached through a `pub use` is one the program imports too, so the
        // one that kept the name may sit below a facade: `moros_sim` passes `player` on,
        // and `player`'s plain `use moros_render::*;` is where `hex_to_world` stopped.
        // Nearest first, so the library the program named answers before its modules.
        let mut i = 0;
        while i < libs.len() {
            let lib = libs[i];
            for imp in &self.applied {
                if imp.public && imp.into_source == lib && !libs.contains(&imp.lib_source) {
                    libs.push(imp.lib_source);
                }
            }
            i += 1;
        }
        for lib in libs {
            let Some(via) = self.qualifier_of(lib) else {
                continue;
            };
            for key in [name, fn_key.as_str()] {
                if let Some(&(_, from)) = self
                    .private_imports
                    .get(&lib)
                    .and_then(|keys| keys.get(key))
                    && let Some(q) = self.qualifier_of(from)
                {
                    let module = q.rsplit("::").next().unwrap_or(&q).to_string();
                    return Some((via, module, self.writable_qualifier(&q, from)));
                }
            }
            let bare_hit = self.bare_uses.iter().find(|&&(into, _, from)| {
                into == lib
                    && from != u16::MAX
                    && [name, fn_key.as_str()]
                        .iter()
                        .any(|key| self.exported(key, from).is_some())
            });
            if let Some((_, q, from)) = bare_hit {
                return Some((via, q.clone(), self.writable_qualifier(q, *from)));
            }
        }
        None
    }

    /// `q` as a qualifier the reader can WRITE for `source`: one segment (a `a::b::name` path
    /// does not parse), and naming that source rather than a same-named module of another
    /// package.  `None` when there is no such spelling — the cure is then the facade's.
    fn writable_qualifier(&self, q: &str, source: u16) -> Option<String> {
        (!q.contains("::") && self.get_source(q) == source).then(|| q.to_string())
    }

    /// The `use` name a source is known by, shortest first, or `None`.
    pub(crate) fn qualifier_of(&self, source: u16) -> Option<String> {
        self.use_names
            .iter()
            .filter(|&(_, &s)| s == source)
            .map(|(n, _)| n)
            .min_by_key(|n| (n.contains("::"), n.len()))
            .cloned()
    }

    /// The error for a name a library in between uses but does not pass on.
    #[must_use]
    ///
    /// `module` is the module as `via` names it, for the `pub use` cure; `writable` the
    /// qualifier the reader can write, when there is one.  Without one the only cure is
    /// `via`'s: a same-named module in another package takes the short name, and a two-step
    /// `via::module::name` path does not parse.
    pub fn hidden_import_cure(
        what: &str,
        name: &str,
        via: &str,
        module: &str,
        writable: Option<&str>,
    ) -> String {
        match writable {
            Some(q) => format!(
                "{what} {name} — `{via}` uses it from `{q}` but does not pass it on, because a \
                 plain `use` binds for its own file only: write `{q}::{name}`, or have `{via}` \
                 pass it on with `pub use {module}::({name});`"
            ),
            None => format!(
                "{what} {name} — `{via}` uses it from its module `{module}` but does not pass it \
                 on, and that module has no name this file can write: have `{via}` pass it on \
                 with `pub use {module}::({name});`"
            ),
        }
    }

    /// Does `source` import anything — a `use` that bound names, or a bare one?
    #[must_use]
    pub fn imports_into(&self, source: u16) -> bool {
        self.applied.iter().any(|imp| imp.into_source == source)
            || self.bare_uses.iter().any(|(into, _, _)| *into == source)
    }

    /// The error for a name that does not resolve because of how it was imported (@C98),
    /// or `None` when the imports do not explain it: a bare `use` that brings in only the
    /// qualifier, or a library in between that uses the name without passing it on.
    #[must_use]
    pub fn import_cure(&self, what: &str, name: &str, source: u16) -> Option<String> {
        if let Some(q) = self.bare_use_provider(name, source) {
            return Some(Self::bare_use_cure(what, name, q));
        }
        if let Some(msg) =
            self.hidden_import_provider(name, source)
                .map(|(via, module, writable)| {
                    Self::hidden_import_cure(what, name, &via, &module, writable.as_deref())
                })
        {
            return Some(msg);
        }
        self.unimported_provider(what, name, source)
            .map(|q| Self::unimported_cure(what, name, &q))
    }

    /// loft#1769 — a LOADED library or module that passes on `name` publicly while nothing
    /// this file imports passes it on to here: the qualifier to import it by, or `None`.
    ///
    /// The providers above look one step down this file's imports (and through `pub use`
    /// chains).  A name two plain imports deep — `render` does `use graphics::*;`, and
    /// `graphics` does `use mesh3d::*;` for its own use — stops at neither step, so the
    /// reader got a bare "Undefined type Mesh — did you mean 'hash'?" while `mesh3d` was
    /// loaded and `use mesh3d::*;` is the whole cure.
    ///
    /// Only a definition of the kind `what` asks about counts (a type for a type, a
    /// function for a function, a constant for a variable), and only when exactly one
    /// definition answers: two libraries passing on different `name`s is not a cure.
    /// Between sources passing on the same definition, a FACADE that re-exports it wins
    /// over the module that declares it — the package name is what a consumer imports.
    #[must_use]
    pub fn unimported_provider(&self, what: &str, name: &str, into_source: u16) -> Option<String> {
        // Asked for every unresolved name, pass-1 forward references included, so the path
        // that finds nothing allocates nothing: the kind is read off `what` in place and the
        // `n_` key is built only for a function.
        let has = |w: &str| what.contains(w);
        let (types, function, variable) = (
            has("type") || has("Type") || has("enum"),
            has("function"),
            has("variable"),
        );
        let kind_fits = |d: u32| {
            let t = &self.definitions[d as usize].def_type;
            if types {
                matches!(
                    t,
                    DefType::Struct
                        | DefType::Enum
                        | DefType::Type
                        | DefType::TypeTemplate
                        | DefType::Interface
                )
            } else if function {
                matches!(t, DefType::Function | DefType::Dynamic | DefType::Generic)
            } else if variable {
                matches!(t, DefType::Constant)
            } else {
                !matches!(t, DefType::Unknown)
            }
        };
        let fn_key = if function || !(types || variable) {
            Some(format!("n_{name}"))
        } else {
            None
        };
        // The one definition every hit must agree on, and the best (qualifier, source) so far.
        let mut def: Option<u32> = None;
        let mut best: Option<(bool, &str, u16)> = None;
        for (q, &src) in &self.use_names {
            if src == into_source
                || src == STD_SOURCE
                || src == u16::MAX
                || q.is_empty()
                || q == "std"
            {
                continue;
            }
            for key in std::iter::once(name).chain(fn_key.as_deref()) {
                let Some(d) = self.exported(key, src).filter(|&d| kind_fits(d)) else {
                    continue;
                };
                if q.contains("::") || self.get_source(q) != src {
                    continue; // not a qualifier this file can write (`writable_qualifier`)
                }
                if def.is_some_and(|x| x != d) {
                    return None; // two libraries pass on different definitions: no cure
                }
                def = Some(d);
                // A facade that re-exports the name outranks the module declaring it.
                let rank = (src == self.definitions[d as usize].source, q.as_str(), src);
                if best.is_none_or(|b| (rank.0, rank.1.len(), rank.1) < (b.0, b.1.len(), b.1)) {
                    best = Some(rank);
                }
            }
        }
        best.map(|b| b.1.to_string())
    }

    /// The error for a name a loaded library passes on but this file does not import
    /// (see [`Self::unimported_provider`]).
    #[must_use]
    pub fn unimported_cure(what: &str, name: &str, q: &str) -> String {
        format!(
            "{what} {name} — it is in `{q}`, which nothing this file imports passes on: \
             import it with `use {q}::({name});` or `use {q}::*;`, or write `{q}::{name}` \
             after `use {q};`"
        )
    }

    /// The error for a name a bare `use` did not bring in: `what` is the message's
    /// head (`Unknown function`, `Undefined type`, …), `q` the library's qualifier.
    #[must_use]
    pub fn bare_use_cure(what: &str, name: &str, q: &str) -> String {
        format!(
            "{what} {name} — it is in `{q}`, and a bare `use {q};` brings in only the \
             `{q}::` qualifier: write `{q}::{name}`, or import the name with `use {q}::({name});`"
        )
    }

    /// Retain one applied import for [`rebuild_indices`](Self::rebuild_indices) to
    /// replay.  Idempotent — re-applying the same `use` does not grow the list.
    fn remember_import(
        &mut self,
        lib_source: u16,
        into_source: u16,
        name: Option<(String, String)>,
        public: bool,
    ) {
        let entry = AppliedImport {
            lib_source,
            into_source,
            name,
            public,
        };
        if !self.applied.contains(&entry) {
            self.applied.push(entry);
        }
    }

    /// Re-apply every retained import.  Called at the end of a `def_names` rebuild,
    /// which can only reconstruct each definition under its OWN source and so drops
    /// the cross-source aliases an import creates.
    fn replay_imports(&mut self) {
        // `take` drains the list, and `import_all` / `import_name` re-`remember` each
        // entry as they run — so the list is refilled by the replay itself and a LATER
        // rebuild still has it.  Load-bearing: without the re-record, only the first
        // rebuild would restore the aliases.
        self.private_imports.clear();
        for imp in std::mem::take(&mut self.applied) {
            match &imp.name {
                None => self.import_all(imp.lib_source, imp.into_source, imp.public),
                Some((name, bind)) => {
                    self.import_name(imp.lib_source, imp.into_source, name, bind, imp.public);
                }
            }
        }
    }

    pub fn import_all(&mut self, lib_source: u16, into_source: u16, public: bool) {
        self.remember_import(lib_source, into_source, None, public);
        for (name, def_nr) in self.importable_names(lib_source, into_source) {
            self.note_ambiguity(&name, into_source, def_nr);
            self.bind_import(&name, (into_source, lib_source), def_nr, public, false);
        }
    }

    /// `@FR-Op-Left` — every `use` of a library binds the `operator` definitions it publishes,
    /// whatever its spec: `use time;` brings in only the `time::` qualifier (@C98), and a value
    /// of `time::DateTime` must still answer `<`, `-`, `"{dt}"` and `for … in` with the
    /// operators its package declares, as `dt.year()` answers with its methods through the
    /// type's attribute table.  Bound privately — the importer does not pass them on — and
    /// under their mangled per-type keys, which `@FR-Op-Home` places in the type's own source,
    /// so they cannot take a name the importer could declare.  Each operator site asks by
    /// name (the forms, the overload set, `to_text`, `next`), and this is the one place the
    /// names arrive.
    pub fn import_operators(&mut self, lib_source: u16, into_source: u16) {
        for (name, def_nr) in self.exported_names(lib_source) {
            if self.definitions[def_nr as usize].operator_form {
                self.bind_import(&name, (into_source, lib_source), def_nr, false, true);
            }
        }
    }

    /// Everything `lib_source` passes on to an importer: its own public definitions and
    /// what it `pub use`s — not what a plain `use` bound there for its own use (@C98).
    fn exported_names(&self, lib_source: u16) -> Vec<(String, u32)> {
        self.def_names
            .iter()
            .filter(|&(name, src, def_nr)| {
                src == lib_source
                    && self.passes_on(def_nr)
                    && !self.is_private_import(lib_source, name, def_nr)
            })
            .map(|(name, _, def_nr)| (name.to_string(), def_nr))
            .collect()
    }

    /// The definition `lib_source` passes on under `key`, if any (see [`Self::exported_names`]).
    fn exported(&self, key: &str, lib_source: u16) -> Option<u32> {
        self.def_names
            .get(key, lib_source)
            .filter(|&d| self.passes_on(d) && !self.is_private_import(lib_source, key, d))
    }

    /// `@FR-F-Package` — the file `into_source` was parsed from, when one is recorded: the
    /// importer a `#package` file's sharing is judged against.
    fn importer_file(&self, into_source: u16) -> Option<&str> {
        self.source_file(into_source)
    }

    /// The file `source` was parsed from, when one is recorded.
    #[must_use]
    pub fn source_file(&self, source: u16) -> Option<&str> {
        self.source_files.get(&source).map(|f| f.as_str())
    }

    /// `@FR-F-Package` — is `d_nr`, declared in `lib_source`, reached by `into_source` only
    /// because its file shares its internals with the importer's (not `pub`, a mate)?
    fn shared_with(&self, lib_source: u16, key: &str, d_nr: u32, into_source: u16) -> bool {
        !self.package_files.is_empty()
            && !self.passes_on(d_nr)
            && !self.is_private_import(lib_source, key, d_nr)
            && self.importer_file(into_source).is_some_and(|importer| {
                self.shares_internals(&self.definitions[d_nr as usize].position.file, importer)
            })
    }

    /// What `into_source` may import from `lib_source` under `key`: what the library passes
    /// on, and — to a mate of a `#package` file — that file's own items (`@FR-F-Package`).
    /// A shared item never passes on further: whether a binding re-exports is
    /// [`Self::passes_on`]'s, judged on the definition, so a mate's `pub use` carries only
    /// what is `pub`.
    fn importable(&self, key: &str, lib_source: u16, into_source: u16) -> Option<u32> {
        self.exported(key, lib_source).or_else(|| {
            let d = self.def_names.get(key, lib_source)?;
            self.shared_with(lib_source, key, d, into_source)
                .then_some(d)
        })
    }

    /// Every name [`Self::importable`] answers for a glob `use` of `lib_source`.
    fn importable_names(&self, lib_source: u16, into_source: u16) -> Vec<(String, u32)> {
        let mut names = self.exported_names(lib_source);
        if !self.package_files.is_empty() {
            names.extend(
                self.def_names
                    .iter()
                    .filter(|&(name, src, d)| {
                        src == lib_source && self.shared_with(lib_source, name, d, into_source)
                    })
                    .map(|(name, _, d)| (name.to_string(), d)),
            );
        }
        names
    }

    /// Which arguments of each operator carry a database type row, read off the operator's
    /// declaration: a parameter named `tp` or `*_tp`, the source `dispatch_call` fills them
    /// from.  `OpCopyRecord`'s also carries flag bits beside the row
    /// ([`crate::keys::COPY_TP_MASK`]).  A row in the IR is a plain `Int`, so a pass that
    /// renumbers types (a monomorph, a header) finds the rows here.
    #[must_use]
    pub fn type_row_args(&self) -> std::collections::HashMap<u32, Vec<usize>> {
        let mut rows = std::collections::HashMap::new();
        for (i, def) in self.definitions.iter().enumerate() {
            if !def.name.starts_with("Op") {
                continue;
            }
            let at: Vec<usize> = def
                .attributes()
                .iter()
                .enumerate()
                .filter(|(_, a)| a.name == "tp" || a.name.ends_with("_tp"))
                .map(|(k, _)| k)
                .collect();
            if !at.is_empty() {
                rows.insert(i as u32, at);
            }
        }
        rows
    }

    /// Is the type row the operator `d` carries that of a list's ELEMENT, and not of a record?
    #[must_use]
    pub(crate) fn names_element_row(&self, d: u32) -> bool {
        let name = self.def(d).name();
        name.contains("Vec") || name == "OpKeepRange" || name == "OpRemove"
    }

    /// Per function whose call names a definition by an integer operand, that operand: the
    /// constant `OpConstRef` reads and the worker a `par` loop's runtime entry starts.
    #[must_use]
    pub fn def_number_args(&self) -> std::collections::HashMap<u32, usize> {
        let mut at = std::collections::HashMap::new();
        for (i, def) in self.definitions.iter().enumerate() {
            if def.name == "OpConstRef" {
                at.insert(i as u32, 0);
            } else if def.name.starts_with("n_parallel_")
                && def.is_stdlib()
                && let Some(k) = def
                    .attributes()
                    .iter()
                    .position(|a| a.name == "func" || a.name == "fold")
            {
                at.insert(i as u32, k);
            }
        }
        at
    }

    /// @FR-F-Surface — a `pub` item, or a forward-reference stub.  A stub is not an item and
    /// has no `pub` of its own: it travels with the import so the importer's declaration can
    /// adopt it (loft#801), and that declaration decides whether it is `pub`.  Its USER's
    /// `pub` decided the trip before, so a private function naming the importer's type
    /// above its declaration was refused where a `pub` one compiled.
    /// @PLN249 B5 — is `d` a function whose body is loft code: no `#rust` template, and its
    /// code here or, placed from a header, in its own file.  What a CALLER asks of a callee
    /// (`@FR-R-WorkBuffer`'s result clause, `loft_callee_admits`): it answers the same whether
    /// the callee was parsed or placed.  A pass that rewrites `d`'s own body asks whether
    /// the code is here instead.
    /// Is callee `d` NATIVE to a caller that asks what it does: no code here, and no loft body
    /// placed from a header (`@PLN249`).  A write analysis reads a native as one that may
    /// write every argument; a placed function says what it writes in its header instead
    /// (`use_analysis::callee_written_params`).
    #[must_use]
    pub fn is_native_callee(&self, d: u32) -> bool {
        *self.def(d).code() == Value::Null
            && !self.bodied_elsewhere.contains(&d)
            && !self.bodied_ahead.contains(&d)
    }

    /// [`Definition::is_loft_defined`] asked by a CALLER: a function placed from a header with a
    /// loft body answers as it does parsed (`@PLN249`).  Its code is not here, so a pass that
    /// walks the callee's body still asks the definition itself.
    #[must_use]
    pub fn loft_defined(&self, d: u32) -> bool {
        self.def(d).is_loft_defined()
            || self.bodied_elsewhere.contains(&d)
            || (self.bodied_ahead.contains(&d) && self.def(d).loft_named())
    }

    /// A placed function's parameter fact of `kind` ([`PARAMS_REASSIGNS`], …) as a vector of
    /// `n` flags, `None` when `d` is not placed.
    #[must_use]
    pub fn placed_params(&self, d: u32, kind: u8, n: usize) -> Option<Vec<bool>> {
        if !self.bodied_elsewhere.contains(&d) {
            return None;
        }
        let set = self.params_elsewhere.get(&(d, kind));
        Some(
            (0..n)
                .map(|i| set.is_some_and(|s| s.contains(&(i as u16))))
                .collect(),
        )
    }

    /// Take the late text buffer `late` off the declaration of `d`, a function placed from its
    /// header: the second pass of the whole build read `d`'s callers before `d` had it, and a
    /// file built alone reads them as that pass did ([`Self::give_late_text`]).
    pub fn withhold_late_text(&mut self, d: u32, late: LateText) {
        let k = usize::from(late.attr);
        let def = &mut self.definitions[d as usize];
        if k >= def.attributes.len() || self.withheld_text.contains_key(&d) {
            return;
        }
        let buffer = def.attributes.remove(k);
        def.attr_names.remove(&buffer.name);
        for at in def.attr_names.values_mut().filter(|at| **at > k) {
            *at -= 1;
        }
        let plain = def
            .returned
            .clone()
            .rewrap_deps(&Deps::attrs(late.borrows.clone()));
        let full = std::mem::replace(&mut def.returned, plain);
        self.withheld_text.insert(d, (buffer, full));
        self.late_text.insert(d, late);
    }

    /// Give each placed function that got its text buffer in `round` that buffer back, and
    /// answer them, in the order of their numbers.
    pub fn give_late_text(&mut self, round: u16) -> Vec<u32> {
        let mut due: Vec<u32> = self
            .withheld_text
            .keys()
            .copied()
            .filter(|d| self.late_text[d].round <= round)
            .collect();
        due.sort_unstable();
        for &d in &due {
            let k = usize::from(self.late_text[&d].attr);
            if let Some((buffer, full)) = self.withheld_text.remove(&d) {
                let def = &mut self.definitions[d as usize];
                for at in def.attr_names.values_mut().filter(|at| **at >= k) {
                    *at += 1;
                }
                def.attr_names.insert(buffer.name.clone(), k);
                def.attributes.insert(k, buffer);
                def.returned = full;
            }
        }
        due
    }

    /// @PLN253 — the bodies are swept and none is walked for good yet: what each function's
    /// return borrows now is what a caller on the sweep read, and what one on the final walk
    /// reads of a function walked after it.
    pub fn note_swept_borrows(&mut self) {
        for d in 0..self.definitions() {
            if self.def(d).def_type() == DefType::Function && !self.bodied_elsewhere.contains(&d) {
                let borrows = self.def(d).returned().depend();
                self.swept_borrows.insert(d, borrows);
            }
        }
    }

    /// Does function `d` have a loft body — here, or in the unit of the file a header placed it
    /// from?  A body is any code: a rewrite can root it in a sequence (`Value::Insert`) as well
    /// as a block, and such a function is no less a loft function to its callers.
    #[must_use]
    pub fn has_loft_body(&self, d: u32) -> bool {
        let def = self.def(d);
        def.def_type() == DefType::Function
            && def.rust().is_empty()
            && (*def.code() != Value::Null
                || self.bodied_elsewhere.contains(&d)
                || self.bodied_ahead.contains(&d))
    }

    pub(crate) fn passes_on(&self, d_nr: u32) -> bool {
        let d = &self.definitions[d_nr as usize];
        d.pub_visible || matches!(d.def_type, DefType::Unknown) || self.is_name_only(d_nr)
    }

    /// @PLN187 (@C140, @FR-F-Visible) — is `d_nr` a NAME-ONLY type: not `pub`, but named by a `pub` signature
    /// (or a visible `pub` field) of its own file?  Outside that file it can be named, passed
    /// and stored, never built — [`crate::api_surface::name_only_defs`] is the closure.
    #[must_use]
    pub fn is_name_only(&self, d_nr: u32) -> bool {
        let n = self.definitions();
        let mut cache = self
            .name_only
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let set = match &*cache {
            Some((at, set)) if *at == n => std::sync::Arc::clone(set),
            _ => {
                let set = std::sync::Arc::new(crate::api_surface::name_only_defs(self));
                *cache = Some((n, std::sync::Arc::clone(&set)));
                set
            }
        };
        drop(cache);
        set.contains(&d_nr)
    }

    /// @FR-F-Surface — the error for a qualified `lib::name` that reaches what `lib`
    /// does not pass on, or `None` when `lib` passes it on (or does not have it: absence keeps its own
    /// "no such" message).
    ///
    /// The SAME rule as the glob import — [`Self::exported`]: an item `lib` declares without
    /// `pub`, or a name `lib` holds only through its own plain `use` (@C98), is not part of
    /// `lib`'s surface, so `lib::name` must not reach what `use lib::*` refuses.  The message
    /// carries the one-edit cure: the owner's own qualifier for a name `lib` merely imported,
    /// or `pub` on `lib`'s side for an item it keeps private.
    #[must_use]
    pub fn qualified_refusal(
        &self,
        lib_source: u16,
        lib: &str,
        name: &str,
        user_file: &str,
    ) -> Option<String> {
        self.surface_refusal(
            lib_source,
            lib,
            name,
            user_file,
            &format!("`{lib}::{name}`"),
        )
    }

    /// @FR-F-Surface — the error for `use lib::(name)` naming what `lib` does not pass on, in
    /// the words [`Self::qualified_refusal`] gives `lib::name`: neither spelling reaches it, and
    /// "not found" would send the reader looking for an item `lib` does declare.  `None` when
    /// the library is unnamed here or does not have the name at all.
    #[must_use]
    pub fn import_refusal(&self, lib_source: u16, name: &str, user_file: &str) -> Option<String> {
        let lib = self.qualifier_of(lib_source)?;
        let lib = self.writable_qualifier(&lib, lib_source).unwrap_or(lib);
        self.surface_refusal(
            lib_source,
            &lib,
            name,
            user_file,
            &format!("`use {lib}::({name})`"),
        )
    }

    /// The one home of the surface verdict, quoting the `spelling` that asked.
    fn surface_refusal(
        &self,
        lib_source: u16,
        lib: &str,
        name: &str,
        user_file: &str,
        spelling: &str,
    ) -> Option<String> {
        if lib_source == u16::MAX || lib_source == STD_SOURCE {
            return None;
        }
        let fn_key = format!("n_{name}");
        for key in [name, fn_key.as_str()] {
            let Some(d) = self.def_names.get(key, lib_source) else {
                continue;
            };
            // A pass-1 forward stub (a library parsed after its user, as in a mutual-use
            // pair) is not the item yet and carries no `pub`: judging it would refuse a
            // `pub struct` the second pass finds published.
            if self.exported(key, lib_source).is_some()
                || matches!(self.definitions[d as usize].def_type, DefType::Unknown)
            {
                return None;
            }
            if self.is_private_import(lib_source, key, d) {
                let owner = self
                    .private_imports
                    .get(&lib_source)
                    .and_then(|keys| keys.get(key))
                    .and_then(|&(_, from)| {
                        self.qualifier_of(from)
                            .and_then(|q| self.writable_qualifier(&q, from))
                    });
                return Some(match owner {
                    Some(m) => format!(
                        "{spelling} reaches a name `{lib}` only imports for its own use — \
                         it is `{m}`'s, and `{lib}` does not pass it on.\n  fix: write \
                         `{m}::{name}` after `use {m};` (or pass it on in `{lib}` with \
                         `pub use {m}::({name});`)"
                    ),
                    None => format!(
                        "{spelling} reaches a name `{lib}` only imports for its own use, \
                         and does not pass on.\n  fix: pass it on in `{lib}` with `pub use`"
                    ),
                });
            }
            // `@FR-F-Package` — a mate of a `#package` file reads its items as `pub`.
            if !self.definitions[d as usize].pub_visible
                && !self.shares_internals(&self.definitions[d as usize].position.file, user_file)
            {
                return Some(format!(
                    "`{name}` is not `pub` in `{lib}`, so {spelling} cannot reach it: a \
                     library's surface is its `pub` items.\n  fix: declare it `pub` in `{lib}`, \
                     or use something `{lib}` does publish"
                ));
            }
        }
        None
    }

    fn is_private_import(&self, source: u16, key: &str, def_nr: u32) -> bool {
        self.private_imports
            .get(&source)
            .and_then(|keys| keys.get(key))
            .is_some_and(|&(d, _)| d == def_nr)
            && self
                .source_files
                .get(&source)
                .is_none_or(|f| self.definitions[def_nr as usize].position.file != *f)
    }

    /// A file's place as `#package` compares it: canonical, so `./a.loft`, an absolute path
    /// and a symlinked directory name one file; as written when the file has no place on
    /// disk (a source held in memory).
    fn package_path(file: &str) -> crate::file_access::PathText {
        let path = crate::file_access::PathText::host(file);
        crate::file_access::canonical(&path).unwrap_or(path)
    }

    /// @PLN249 — can a file other than its own call definition `d`?  A `pub` one can, and so
    /// can every definition of a file that says `#package` (`@FR-F-Package`), and an
    /// `operator`, which any file holding a value of its type reaches through the form, never
    /// by name (`@FR-Op-Name`; the `drop` hook ends a value wherever it ends, `@FR-Op-Hook`).
    /// So can a private one that a body copied into other files' units names
    /// ([`Data::copied_callees`]).
    /// A per-file build decides what such a definition is from its own file alone
    /// (`Data::per_file`).  The file is the one the definition stands in: the parser records
    /// a source's file only for some imports (`source_files`), so a `#package` file that uses
    /// nothing would read as sharing nothing.
    #[must_use]
    pub fn callable_elsewhere(&self, d: u32) -> bool {
        let def = self.def(d);
        def.pub_visible
            || def.operator_form
            || self.copied_callees.contains(&d)
            || self.file_shares_package(def.position.file.as_str())
    }

    /// Fill [`Data::copied_callees`] from the parsed bodies, in a per-file build.  Every body
    /// that travels is read, copied by this program or not: what a file's unit offers is a
    /// fact of the file alone.
    pub fn note_copied_callees(&mut self) {
        if !self.per_file {
            return;
        }
        let mut named = HashSet::new();
        // A closure written in such a body is made again with the copy: its body counts too.
        let mut work: Vec<u32> = (0..self.definitions())
            .filter(|&d| self.body_travels(d))
            .collect();
        let workers = self.def_number_args();
        while let Some(d) = work.pop() {
            self.def(d).code.walk(&mut |v| {
                let mut name = |f: u32, value: bool| {
                    if f < self.definitions()
                        && self.def(f).def_type == DefType::Function
                        && !self.def(f).is_stdlib()
                        && named.insert(f)
                        && value
                    {
                        work.push(f);
                    }
                };
                let number = |v: &Value| match v {
                    Value::Int(f) | Value::FnRef(f, ..) => u32::try_from(*f).unwrap_or(u32::MAX),
                    _ => u32::MAX,
                };
                match v {
                    Value::Call(f, args) => {
                        name(*f, false);
                        if let Some(w) = workers.get(f).and_then(|&k| args.get(k)) {
                            name(number(w), true);
                        }
                    }
                    Value::FnRef(..) => name(number(v), true),
                    // Which member of the set an instance calls is decided by its types.
                    Value::Block(bl) if bl.name == TV_SELECT => {
                        if let [set, home, Value::Text(called), ..] = &bl.operators[..] {
                            for file in [set, home].map(number) {
                                if file < self.definitions() {
                                    let set = self.source_nr(self.def(file).source, called);
                                    for f in self.set_members(set) {
                                        name(f, false);
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            });
        }
        self.copied_callees = named;
    }

    /// `@FR-F-Package` — does `file` say `#package`?
    #[must_use]
    pub fn file_shares_package(&self, file: &str) -> bool {
        self.package_files
            .contains(&Self::package_path(file).native())
    }

    /// @PLN249 — every qualifier a `use` in file `source` binds, bare or not, with the library
    /// it names: what a placed file binds again.
    #[must_use]
    pub fn qualifiers_of(&self, source: u16) -> Vec<(String, u16)> {
        self.bare_uses
            .iter()
            .chain(&self.spec_qualifiers)
            .filter(|(into, _, _)| *into == source)
            .map(|(_, q, lib)| (q.clone(), *lib))
            .collect()
    }

    /// @PLN249 — the libraries file `source` uses, by a bare `use` or an import, in the order
    /// it named them.
    #[must_use]
    pub fn uses_of(&self, source: u16) -> Vec<u16> {
        let mut out: Vec<u16> = Vec::new();
        let bare = self
            .bare_uses
            .iter()
            .filter(|(into, _, _)| *into == source)
            .map(|(_, _, lib)| *lib);
        let imported = self
            .applied
            .iter()
            .filter(|a| a.into_source == source)
            .map(|a| a.lib_source);
        for lib in bare.chain(imported) {
            if lib != crate::data::STD_SOURCE && lib != source && !out.contains(&lib) {
                out.push(lib);
            }
        }
        out
    }

    /// Is `x.name(…)` on this receiver a standard method the parser answers by its form
    /// (`Parser::field`): `map`, `filter` and `reduce` on a generator or a keyed collection
    /// (`@FR-I-Map`, `@FR-I-Filter`, `@FR-I-Reduce`), whose stdlib declarations are over
    /// `vector<T>`, and `len` on an `index`?
    fn answered_by_form(name: &str, receiver: &Type) -> bool {
        let keyed = is_keyed(receiver.peel_link().base());
        match name {
            "map" | "filter" | "reduce" => {
                keyed || matches!(receiver.peel_link().base(), Type::Iterator(..))
            }
            "len" => matches!(receiver.peel_link().base(), Type::Index(..)),
            _ => false,
        }
    }

    /// `@FR-F-Reach` — file `into_source` reaches `lib_source` directly: it wrote a `use` of
    /// it, or, writing none, had it loaded for a qualifier it names.
    pub fn note_reach_edge(&mut self, into_source: u16, lib_source: u16) {
        if !self.reach_edges.contains(&(into_source, lib_source)) {
            self.reach_edges.push((into_source, lib_source));
        }
    }

    /// `@FR-F-Surface` (loft#801, @PLN250) — the type `name` a file that `use`s `source` declares,
    /// bound in `source` as an import of it: a module may name its importer's type.  On the
    /// single walk a body that named it above its declaration left a stub the declaration
    /// adopted, making the two one definition whether the type is `pub` or not; with every
    /// header declared first there is nothing to adopt, so the name is bound here, to the
    /// declaration.  `u32::MAX` when no importer declares such a type.
    pub fn bind_importer_type(&mut self, name: &str, source: u16) -> u32 {
        let mut importers: Vec<u16> = Vec::new();
        let edges = self.reach_edges.iter().map(|&(into, lib)| (into, lib));
        let bare = self.bare_uses.iter().map(|(into, _, lib)| (*into, *lib));
        let applied = self.applied.iter().map(|a| (a.into_source, a.lib_source));
        for (into, lib) in edges.chain(bare).chain(applied) {
            if lib == source && into != source && !importers.contains(&into) {
                importers.push(into);
            }
        }
        for s in importers {
            let Some(d) = self.def_names.get(name, s) else {
                continue;
            };
            let def = &self.definitions[d as usize];
            if def.source != s
                || !matches!(
                    def.def_type,
                    DefType::Struct | DefType::Enum | DefType::Type | DefType::EnumValue
                )
            {
                continue;
            }
            self.def_names.insert_if_absent(name, source, d);
            self.importer_types.push((name.to_string(), source, d));
            return self.def_names.get(name, source).unwrap_or(u32::MAX);
        }
        u32::MAX
    }

    /// `@FR-F-Surface` — the types file `source` names from an importer
    /// ([`Self::bind_importer_type`]): each one's file is no use of `source`'s, yet a build of
    /// `source` alone needs it.
    pub fn importer_types_of(&self, source: u16) -> impl Iterator<Item = u32> + '_ {
        self.importer_types
            .iter()
            .filter(move |(_, s, _)| *s == source)
            .map(|&(_, _, d)| d)
    }

    /// `@FR-F-Surface` — was `d` bound in `source` by [`Self::bind_importer_type`]: a type the
    /// module names from its importer, which the single walk made the module's own by adopting
    /// its stub, so the module reaches its fields as the declaring file does.
    #[must_use]
    pub fn is_importer_type(&self, d: u32, source: u16) -> bool {
        self.importer_types
            .iter()
            .any(|(_, s, x)| *s == source && *x == d)
    }

    /// `@FR-F-Reach` (@C209) — the libraries file `source` reaches: those it names in a `use` (or had
    /// loaded for a qualifier, writing none), and those a library it reaches names in one.
    #[must_use]
    pub fn reached_from(&self, source: u16) -> std::collections::HashSet<u16> {
        let mut seen = std::collections::HashSet::new();
        let mut todo = vec![source];
        while let Some(s) = todo.pop() {
            let auto = self
                .reach_edges
                .iter()
                .filter(|&&(into, _)| into == s)
                .map(|&(_, lib)| lib);
            for lib in self.uses_of(s).into_iter().chain(auto) {
                if seen.insert(lib) {
                    todo.push(lib);
                }
            }
        }
        seen
    }

    /// `#package` (`@FR-F-Package`): `file` shows its internals to the other files of its own
    /// directory.
    pub fn note_package_file(&mut self, file: &str) {
        self.package_files.insert(Self::package_path(file).native());
    }

    /// `@FR-F-Package` — does `owner`, the file that declares an item, show its internals to
    /// `user`, the file that uses it?  Exactly when `owner` says `#package` and `user` sits in
    /// `owner`'s directory or in the one directly above it — the code that composes it.  Not
    /// further up, not below, not a sibling.  The one home of the question; every visibility
    /// refusal asks it after its own "same file" test.
    #[must_use]
    pub fn shares_internals(&self, owner: &str, user: &str) -> bool {
        if self.package_files.is_empty() {
            return false;
        }
        let owner = Self::package_path(owner);
        if !self.package_files.contains(&owner.native()) {
            return false;
        }
        let user = Self::package_path(user);
        let (Some(here), Some(place)) = (owner.parent(), user.parent()) else {
            return false;
        };
        let reaches = |place: &crate::file_access::PathText| {
            *place == here || here.parent().is_some_and(|up| up == *place)
        };
        owner != user && (reaches(&place) || Self::as_tested(&place).is_some_and(|p| reaches(&p)))
    }

    /// `@FR-F-Package` — where a file inside a package's `tests/` (that directory or below
    /// it) reads `#package` sharing from: the `src/` beside that `tests/`.  Tests are part of
    /// the package and not a layer, so depth inside `tests/` walls nothing off.  `None` for a
    /// place outside any `tests/`.
    fn as_tested(place: &crate::file_access::PathText) -> Option<crate::file_access::PathText> {
        let mut dir = Some(place.clone());
        while let Some(d) = dir {
            if d.parts().last().is_some_and(|name| name == "tests") {
                return d.parent().map(|root| root.join("src"));
            }
            dir = d.parent();
        }
        None
    }

    /// Record the file `source` is parsed from (see `source_files`).
    pub fn note_source_file(&mut self, source: u16, file: crate::lexer::FileName) {
        self.source_files.entry(source).or_insert(file);
    }

    /// Bind an imported `def_nr` at `key` in `into_source` — only where the key is free,
    /// or (`over_stub`) holds an unresolved stub — and record whether it passes on.  A
    /// `pub use` of a name a plain `use` already bound makes that binding pass on.
    fn bind_import(
        &mut self,
        key: &str,
        (into_source, lib_source): (u16, u16),
        def_nr: u32,
        public: bool,
        over_stub: bool,
    ) {
        let sitting = self.def_names.get(key, into_source);
        let free = match sitting {
            None => true,
            Some(d) => {
                over_stub && matches!(self.definitions[d as usize].def_type, DefType::Unknown)
            }
        };
        if free {
            self.def_names.insert(key, into_source, def_nr);
        } else if sitting != Some(def_nr) {
            return;
        }
        if public {
            if let Some(keys) = self.private_imports.get_mut(&into_source) {
                keys.remove(key);
            }
        } else if free {
            self.private_imports
                .entry(into_source)
                .or_default()
                .insert(key.to_string(), (def_nr, lib_source));
        }
    }

    /// loft#788 — remember that a second import wanted to bind `name` too.
    ///
    /// Only a collision between two IMPORTS counts. A name already defined in
    /// the importing source is the documented local-wins shadowing (@PLN22
    /// Phase 2), and binding the same definition twice — one package
    /// re-exporting another's, or the same `use` seen twice — is not a
    /// question at all.
    fn note_ambiguity(&mut self, name: &str, into_source: u16, def_nr: u32) {
        let Some(sitting) = self.def_names.get(name, into_source) else {
            return; // nothing there yet: this import wins outright
        };
        if sitting == def_nr || self.definitions[sitting as usize].source == into_source {
            return;
        }
        let losers = self
            .ambiguous
            .entry((name.to_string(), into_source))
            .or_default();
        if !losers.contains(&def_nr) {
            losers.push(def_nr);
        }
    }

    /// loft#788 — the definitions a bare `name` could ALSO have meant in
    /// `source`, or empty when it is unambiguous.
    ///
    /// The winner is not in the list: it is what `def_nr` already answers, and
    /// the caller needs both to name every package in the message.
    #[must_use]
    pub fn ambiguous_with(&self, name: &str) -> &[u32] {
        self.ambiguous
            .get(&(name.to_string(), self.source))
            .map_or(&[][..], Vec::as_slice)
    }

    /// loft#826 — the file that `use`d THIS one and declares `name` itself.
    ///
    /// Imports flow one way: `use helper;` puts helper's public names into the
    /// importer, never the importer's names into helper.  A `use`d file is also
    /// parsed BEFORE the file that used it reaches its own definitions, so a
    /// name the importer declares is not merely out of scope — it does not
    /// exist yet when the used file asks for it.
    ///
    /// Both facts are invisible in the resulting message: `make` is right there
    /// in a sibling file, and "Unknown function make — did you mean 'move'?"
    /// points away from the reason.  This answers the question a diagnostic
    /// needs in order to name the boundary instead: *is the name declared by
    /// someone who imported me?*
    ///
    /// Returns that definition, so the caller can cite the file and line the
    /// author is looking for.  Only a DECLARATION counts, because an importer
    /// that merely re-exports a third package's name is not where the author
    /// should look — the cure there is a `use` of that third package, not the
    /// one this message gives.
    ///
    /// The test is the definition's `position`, not its `source`.  A `source`
    /// says which file first NAMED a type, which is not the same question: the
    /// three `DefType::Unknown` arms in `definitions.rs` let a declaration ADOPT
    /// a stub some other file left behind, upgrading it in place and re-pointing
    /// its `position` while its `source` keeps naming that other file.  That
    /// adoption is what makes a cross-file forward reference resolve at all, so
    /// it is the common case here rather than a corner — and it is why an
    /// importer's own `struct Thing` can be sitting under a used file's source
    /// number.  `position` is re-pointed by each of those arms, so it names the
    /// declaring file in both the adopted and the ordinary case.
    ///
    /// Unresolved stubs are skipped for the same reason they are skipped in
    /// [`refuse_ambiguous_import`](crate::parser::Parser::refuse_ambiguous_import):
    /// a stub is a placeholder for the very question being asked.
    #[must_use]
    pub fn declared_by_importer(&self, name: &str) -> Option<u32> {
        let me = self.source;
        // An importer is any file that `use`s this one — through an import that bound
        // names, or a bare `use` that bound only the qualifier (@C98).
        let importers: Vec<u16> = self
            .applied
            .iter()
            .filter(|imp| imp.lib_source == me && imp.into_source != me)
            .map(|imp| imp.into_source)
            .chain(
                self.bare_uses
                    .iter()
                    .filter(|&&(into, _, lib)| into != me && lib == me)
                    .map(|&(into, _, _)| into),
            )
            .collect();
        importers.into_iter().find_map(|into_source| {
            let d_nr = self.def_names.get(name, into_source)?;
            let def = &self.definitions[d_nr as usize];
            if matches!(def.def_type(), DefType::Unknown) {
                return None;
            }
            // Is that definition written in the importer's own file?  A file
            // is what the author sees, and it stays the right question even
            // when adoption has moved the `source` underneath it.
            self.definitions
                .iter()
                .any(|d| d.source == into_source && d.position.file == def.position.file)
                .then_some(d_nr)
        })
    }

    /// Import a single name from `lib_source` into `into_source`, BINDING it
    /// under `bind` (= `name` for a plain `use lib::name`, or the alias for
    /// `use lib::name as bind` — @PLN22 Phase 3).  Returns `false` if neither the
    /// plain name nor its `n_`-prefixed function form exists in `lib_source`, so
    /// the caller can emit an appropriate error.  Names already present in
    /// `into_source` are kept unchanged (local wins).
    pub fn import_name(
        &mut self,
        lib_source: u16,
        into_source: u16,
        name: &str,
        bind: &str,
        public: bool,
    ) -> bool {
        self.remember_import(
            lib_source,
            into_source,
            Some((name.to_string(), bind.to_string())),
            public,
        );
        // Functions are stored under the `n_` prefix; try both forms.
        let fn_key = format!("n_{name}");
        let bind_fn_key = format!("n_{bind}");
        let found_plain = self.importable(name, lib_source, into_source);
        let found_fn = self.importable(&fn_key, lib_source, into_source);
        // @C123 — a `self` method is filed under its receiver's key, `t_<LEN><Type>_<name>`,
        // and has no bare-name definition for an import list to find.  Import every public
        // method of that name the library declares, each under its own key — exactly what a
        // wildcard `use lib::*` already brings in — so after `use lib::(twice)` both
        // `twice(b)` and `b.twice()` resolve by the receiver, as they do after the wildcard.
        // A method's name is part of its key, so it cannot be imported under an alias.
        let methods: Vec<(String, u32)> = if bind == name {
            self.def_names
                .iter()
                .filter(|&(key, src, d)| {
                    src == lib_source
                        && !self.is_private_import(lib_source, key, d)
                        && Self::method_name_of_key(key) == Some(name)
                        && (self.definitions[d as usize].pub_visible
                            || self.shared_with(lib_source, key, d, into_source))
                })
                .map(|(key, _, d)| (key.to_string(), d))
                .collect()
        } else {
            Vec::new()
        };
        if found_plain.is_none() && found_fn.is_none() && methods.is_empty() {
            return false;
        }
        for (key, def_nr) in methods {
            self.note_ambiguity(&key, into_source, def_nr);
            self.bind_import(&key, (into_source, lib_source), def_nr, public, false);
        }
        if let Some(def_nr) = found_plain {
            self.note_ambiguity(bind, into_source, def_nr);
            self.bind_import(bind, (into_source, lib_source), def_nr, public, false);
        }
        if let Some(def_nr) = found_fn {
            self.note_ambiguity(&bind_fn_key, into_source, def_nr);
            self.bind_import(
                &bind_fn_key,
                (into_source, lib_source),
                def_nr,
                public,
                false,
            );
        }
        true
    }

    /// The method a `t_<LEN><Type>_<method>` key files, or `None` for a key of any other
    /// shape — a free function, a type, a bound stub.
    fn method_name_of_key(key: &str) -> Option<&str> {
        Self::split_key(key)
            .filter(|k| k.kind == KeyKind::Method)
            .map(|k| k.rest)
    }

    /// Variant of [`import_all`] that **overwrites** forward-reference stubs
    /// in the target source.  Real local definitions still win (local
    /// precedence), but bindings that currently point to a `DefType::Unknown`
    /// stub are replaced by the imported real definition.
    ///
    /// Used by the package-mode driver's Phase C: when file B creates an
    /// Unknown stub for a type that will come from file A's re-exported
    /// namespace, this variant is what makes B's later references resolve
    /// to A's real definition.
    pub fn import_all_overwrite(&mut self, lib_source: u16, into_source: u16, public: bool) {
        for (name, def_nr) in self.importable_names(lib_source, into_source) {
            self.bind_import(&name, (into_source, lib_source), def_nr, public, true);
        }
    }

    /// Variant of [`import_name`] that overwrites forward-reference stubs.
    /// See [`import_all_overwrite`] for the rationale.  Returns the same
    /// `false` on lookup miss as [`import_name`].
    pub fn import_name_overwrite(
        &mut self,
        lib_source: u16,
        into_source: u16,
        name: &str,
        bind: &str,
        public: bool,
    ) -> bool {
        let fn_key = format!("n_{name}");
        let bind_fn_key = format!("n_{bind}");
        let found_plain = self.importable(name, lib_source, into_source);
        let found_fn = self.importable(&fn_key, lib_source, into_source);
        if found_plain.is_none() && found_fn.is_none() {
            return false;
        }
        if let Some(def_nr) = found_plain {
            self.bind_import(bind, (into_source, lib_source), def_nr, public, true);
        }
        if let Some(def_nr) = found_fn {
            self.bind_import(
                &bind_fn_key,
                (into_source, lib_source),
                def_nr,
                public,
                true,
            );
        }
        true
    }

    /// Rewrite every `Type::Unknown(stub_nr)` occurrence in any definition's
    /// `returned` type or attribute typedefs to the resolved type from
    /// `target_def_nr`.  Walks compound types (`Vector`, `RefVar`, `Iterator`,
    /// `Tuple`, `Function`, `Rewritten`) recursively.
    ///
    /// Used by the package-mode driver's Phase C after imports have been
    /// propagated: stub def_nrs created during Phase B's deferred parsing
    /// become resolvable once the real definition is reachable via
    /// `def_names`, and this helper patches every `Type::Unknown(stub_nr)`
    /// pointer to the real type.  Direct mutation of the stored type bypasses
    /// `set_attr_type`'s panic guard, which only accepts replacement when the
    /// outer type is already `Unknown` — we need to patch `Vector<Unknown>`,
    /// `RefVar<Unknown>`, etc., where the outer wrapper is not `Unknown`.
    pub fn rewrite_unknown_refs(&mut self, stub_nr: u32, target_def_nr: u32) {
        let target_type = self.named_type(target_def_nr);
        for d_nr in 0..self.definitions.len() {
            if let Some(new_ret) =
                Self::rewrite_type_opt(&self.definitions[d_nr].returned, stub_nr, &target_type)
            {
                self.definitions[d_nr].returned = new_ret;
            }
            for attr in &mut self.definitions[d_nr].attributes {
                if let Some(new_ty) = Self::rewrite_type_opt(&attr.typedef, stub_nr, &target_type) {
                    attr.typedef = new_ty;
                }
            }
        }
    }

    /// `@FR-F-Order` — the type a declaration's NAME stands for where a type is written, as
    /// `parse_type` reads it once the name is declared.  For every definition that is its
    /// `returned`, except a record variant: its name is the variant's own record
    /// (`self: Circle`), while its `returned` is the enum it belongs to.  A stub resolved
    /// through `returned` gave a method on a variant declared above its enum the enum as its
    /// receiver, and the enum built no dispatcher for it.
    #[must_use]
    pub fn named_type(&self, d_nr: u32) -> Type {
        let d = &self.definitions[d_nr as usize];
        if d.def_type == DefType::EnumValue && matches!(d.returned.base(), Type::Enum(_, true, _)) {
            Type::Reference(d_nr, Deps::none())
        } else {
            d.returned.clone()
        }
    }

    /// Recursive helper for [`rewrite_unknown_refs`].  Returns
    /// `Some(new_type)` when the subtree contained `Type::Unknown(stub)`
    /// and was rewritten, or `None` when the subtree is unchanged.
    #[allow(clippy::only_used_in_recursion)] // kept as associated fn for clarity
    pub(crate) fn rewrite_type_opt(t: &Type, stub: u32, target: &Type) -> Option<Type> {
        match t {
            Type::Unknown(n) if *n == stub => Some(target.clone()),
            Type::Vector(inner, deps) => Self::rewrite_type_opt(inner, stub, target)
                .map(|new_inner| Type::Vector(Box::new(new_inner), deps.clone())),
            Type::RefVar(inner) => Self::rewrite_type_opt(inner, stub, target)
                .map(|new_inner| Type::RefVar(Box::new(new_inner))),
            Type::Rewritten(inner) => Self::rewrite_type_opt(inner, stub, target)
                .map(|new_inner| Type::Rewritten(Box::new(new_inner))),
            // A `?` on the field is a wrapper like any other, and it is the wrapper a
            // forward-referenced field is most likely to be wearing.  Leaving it out left
            // `Optional(Unknown(stub))` in place after every other spelling resolved, so a
            // `Roofs?` field failed with the internal type name (`optional(unknown(700))`)
            // where a plain `Roofs` field succeeded (loft#797).
            // Through the idempotent former: the target a stub resolves to can itself be
            // nullable (`type Maybe = integer?` behind a `Maybe?` field), and a bare re-wrap built
            // `integer??`, which `@FR-N-Idem` says cannot exist (@PLN153 phase 0).
            Type::Optional(inner) => {
                Self::rewrite_type_opt(inner, stub, target).map(Type::optional)
            }
            Type::Iterator(step, internal, keeps) => {
                let new_step = Self::rewrite_type_opt(step, stub, target);
                let new_internal = Self::rewrite_type_opt(internal, stub, target);
                if new_step.is_none() && new_internal.is_none() {
                    None
                } else {
                    Some(Type::Iterator(
                        Box::new(new_step.unwrap_or_else(|| (**step).clone())),
                        Box::new(new_internal.unwrap_or_else(|| (**internal).clone())),
                        *keeps,
                    ))
                }
            }
            Type::Tuple(elems) => {
                let mut changed = false;
                let new_elems: Vec<Type> = elems
                    .iter()
                    .map(|e| match Self::rewrite_type_opt(e, stub, target) {
                        Some(new_e) => {
                            changed = true;
                            new_e
                        }
                        None => e.clone(),
                    })
                    .collect();
                if changed {
                    Some(Type::Tuple(new_elems))
                } else {
                    None
                }
            }
            Type::Function(args, ret, deps, consts) => {
                let mut changed = false;
                let new_args: Vec<Type> = args
                    .iter()
                    .map(|a| match Self::rewrite_type_opt(a, stub, target) {
                        Some(new_a) => {
                            changed = true;
                            new_a
                        }
                        None => a.clone(),
                    })
                    .collect();
                let new_ret_opt = Self::rewrite_type_opt(ret, stub, target);
                if changed || new_ret_opt.is_some() {
                    Some(Type::Function(
                        new_args,
                        Box::new(new_ret_opt.unwrap_or_else(|| (**ret).clone())),
                        deps.clone(),
                        *consts,
                    ))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /** Get a definition.
    # Panics
    When no definition on that number is found
    */
    #[must_use]
    pub fn def(&self, dnr: u32) -> &Definition {
        assert_ne!(dnr, u32::MAX, "Unknown definition");
        &self.definitions[dnr as usize]
    }

    /// Plan-07 phase 5 suggestions.  Find a similar type name —
    /// struct, enum, or enum-value — across all loaded definitions.
    /// Skips synthetic compiler-generated types (`__tuple<…>`,
    /// `__fn_ref`, `Self`, etc.) and single-character names (which
    /// are almost always interface generic-type parameters like
    /// `T` / `K` / `V` and would mis-suggest in user code).
    ///
    /// Free function on `Data` so both `Parser::suggest_type_name`
    /// and `typedef::actual_types`'s "Undefined type" emitter can
    /// reach it without threading the parser through.
    #[must_use]
    pub fn suggest_type_name(&self, name: &str) -> Option<String> {
        // A name a newcomer types out of habit from another language resolves by
        // TABLE, not by edit distance — `int`/`str`/`i64` are 3 characters (below
        // `suggest_similar_capped`'s floor) and `bool`→`boolean` (3),
        // `char`→`character` (5) and `string`→`text` (unrelated) all exceed its
        // distance cap.  Distance can reach none of them, so the table is the
        // whole mechanism for this class; edit distance below still catches real
        // typos (`intger`, `bolean`).
        if let Some(alias) = builtin_type_alias(name) {
            return Some(alias.to_string());
        }
        let candidates: Vec<&str> = self
            .definitions
            .iter()
            .filter_map(|d| {
                if !matches!(
                    d.def_type,
                    // `Type` is the base types (`integer`, `text`, …) — without it
                    // a mistyped BUILTIN had no candidates at all, which is why
                    // `intger` used to suggest nothing.
                    DefType::Struct | DefType::Enum | DefType::EnumValue | DefType::Type
                ) {
                    return None;
                }
                // The same question `def_is_authored` answers, asked here of a `&Definition`
                // the iterator already holds rather than of a def number.
                if d.name.starts_with("__") || d.name == "Self" {
                    return None;
                }
                // Filter out single-character names — they're
                // generic-type placeholders (`T`, `K`, `V`, …) on
                // interface declarations; suggesting `T` for an
                // unknown user type is more misleading than helpful.
                if d.name.chars().count() <= 1 {
                    return None;
                }
                Some(d.name.as_str())
            })
            .collect();
        crate::diagnostics::suggest_similar_capped(name, &candidates).map(String::from)
    }

    /// Plan-06 phase 5b' (DESIGN.md D12) — every user-defined
    /// function's def_nr (excludes stdlib `n_*` natives whose code
    /// body is `Value::Null`, excludes structs / enums / constants).
    ///
    /// "User function" = a `DefType::Function` definition with a
    /// non-Null code body.  This includes functions declared in
    /// `default/*.loft` that have explicit loft-body code, but
    /// excludes `#native`-only declarations.  The set is what the
    /// par-safety analyser (phase 5e) iterates over for the
    /// fixed-point classification.
    #[must_use]
    pub fn user_fn_d_nrs(&self) -> Vec<u32> {
        self.definitions
            .iter()
            .enumerate()
            .filter_map(|(idx, def)| {
                if def.def_type == DefType::Function && !matches!(def.code, Value::Null) {
                    Some(idx as u32)
                } else {
                    None
                }
            })
            .collect()
    }

    /// Plan-06 phase 5b' (DESIGN.md D12) — every user fn that calls
    /// `callee_d_nr`, lazily-built and cached on first call.
    ///
    /// Walks every user fn body once collecting `Value::Call(callee, _)`
    /// edges, builds the inverted index `callee → [callers]`, caches
    /// it for the program's lifetime.  `Value::CallRef(local, _)` is
    /// not added to the graph because the actual callee is a runtime
    /// value (a function reference stored in a local variable);
    /// phase 5e's analyser pessimises any caller of a CallRef-routed
    /// fn (treats it as par-unsafe by default).
    ///
    /// Returns an empty slice if `callee_d_nr` has no callers (or
    /// only CallRef-style callers).
    ///
    /// Cost: linear in the call-graph edge count for the first call;
    /// O(1) thereafter.  For a typical loft codebase (~150 stdlib
    /// fns + a few hundred user fns), the build is sub-50 ms.
    pub fn callers_of(&self, callee_d_nr: u32) -> Vec<u32> {
        let map = self.caller_index.get_or_init(|| self.build_caller_index());
        map.get(&callee_d_nr).cloned().unwrap_or_default()
    }

    /// The op-number sets the use / dead-store / ownership walks consult, built once.
    ///
    /// See [`crate::op_sets::OpSets`] for why a `Data`-lived cache is sound for
    /// these (def NAMES never change) when it is not for the body-derived facts of
    /// loft#854.  Rebuilding them per question was ~40 % of a warm-cache startup.
    ///
    /// Staleness is handled by CONSTRUCTION, not by an assertion.  A definition added
    /// after the sets were built would make them stale SILENTLY and in the unsound
    /// direction (a missing `OpSet*` reads as "not a write"), and a `debug_assert`
    /// cannot cover that: `[profile.dev.package.loft]` sets `debug-assertions = false`,
    /// so such a guard is compiled out of the library in every standard build.  So the
    /// definition count is part of the key — a changed table rebuilds rather than
    /// answering from sets that cannot describe it.
    pub(crate) fn op_sets(&self) -> std::sync::Arc<crate::op_sets::OpSets> {
        let n = self.definitions.len();
        let mut slot = self
            .op_sets
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((at, cached)) = slot.as_ref()
            && *at == n
        {
            return std::sync::Arc::clone(cached);
        }
        let sets = std::sync::Arc::new(crate::op_sets::OpSets::build(self));
        *slot = Some((n, std::sync::Arc::clone(&sets)));
        sets
    }

    /// Internal helper for `callers_of`.  Walks every user fn body,
    /// collects `Value::Call(callee, _)` edges, returns the
    /// inverted `callee → [callers]` map.
    fn build_caller_index(&self) -> HashMap<u32, Vec<u32>> {
        let mut edges: Vec<(u32, u32)> = Vec::new(); // (callee, caller)
        for caller_d_nr in self.user_fn_d_nrs() {
            collect_callees(&self.def(caller_d_nr).code, caller_d_nr, &mut edges);
        }
        let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
        for (callee, caller) in edges {
            map.entry(callee).or_default().push(caller);
        }
        // Deduplicate: a fn that calls another fn many times still
        // counts as one caller.  Sort for stable test output.
        for callers in map.values_mut() {
            callers.sort_unstable();
            callers.dedup();
        }
        map
    }

    /// Post-2c: return the explicit `size(N)` annotation on the definition,
    /// if any.  Used by field allocation and sizeof() to honor `pub type i32 =
    /// integer size(4);` — the size overrides the limit()-based heuristic.
    /// Returns `None` when no annotation was provided (use the heuristic).
    #[must_use]
    pub fn forced_size(&self, dnr: u32) -> Option<u8> {
        if dnr == u32::MAX || (dnr as usize) >= self.definitions.len() {
            return None;
        }
        self.definitions[dnr as usize].forced_size
    }

    /// Return the `def_nr`s of all definitions whose `parent` field equals `parent_nr`.
    /// Used by the interface satisfaction checker (I6) to enumerate an interface's method stubs.
    pub fn children_of(&self, parent_nr: u32) -> impl Iterator<Item = u32> + '_ {
        let first = self
            .definitions
            .get(parent_nr as usize)
            .map_or(u32::MAX, |d| d.first_child);
        std::iter::successors((first != u32::MAX).then_some(first), move |&c| {
            let next = self.definitions[c as usize].next_sibling;
            (next != u32::MAX).then_some(next)
        })
    }

    /// Make `parent` the parent of `child` — the ONE writer of `Definition::parent`, so the
    /// child links cannot disagree with the field they derive from.  A child takes its place
    /// in ascending order, which is the order the table scan this replaced produced.
    pub fn set_parent(&mut self, child: u32, parent: u32) {
        let old = self.definitions[child as usize].parent;
        if old == parent {
            return;
        }
        if (old as usize) < self.definitions.len() {
            let next = self.definitions[child as usize].next_sibling;
            if self.definitions[old as usize].first_child == child {
                self.definitions[old as usize].first_child = next;
            } else {
                let mut c = self.definitions[old as usize].first_child;
                while c != u32::MAX && self.definitions[c as usize].next_sibling != child {
                    c = self.definitions[c as usize].next_sibling;
                }
                if c != u32::MAX {
                    self.definitions[c as usize].next_sibling = next;
                }
            }
        }
        self.definitions[child as usize].parent = parent;
        self.definitions[child as usize].next_sibling = u32::MAX;
        if (parent as usize) < self.definitions.len() {
            let first = self.definitions[parent as usize].first_child;
            if first == u32::MAX || first > child {
                self.definitions[child as usize].next_sibling = first;
                self.definitions[parent as usize].first_child = child;
            } else {
                let mut c = first;
                loop {
                    let next = self.definitions[c as usize].next_sibling;
                    if next == u32::MAX || next > child {
                        self.definitions[child as usize].next_sibling = next;
                        self.definitions[c as usize].next_sibling = child;
                        break;
                    }
                    c = next;
                }
            }
        }
    }

    /// Derive the child links from every definition's `parent` — after a load or a rollback,
    /// where the table was not built through `add_def` + `set_parent`.  Walked in reverse
    /// and pushed at the head, so each list comes out ascending with no scratch space.
    fn rebuild_children(&mut self) {
        for d in &mut self.definitions {
            d.first_child = u32::MAX;
            d.next_sibling = u32::MAX;
        }
        for i in (0..self.definitions.len()).rev() {
            let p = self.definitions[i].parent as usize;
            if p < self.definitions.len() {
                self.definitions[i].next_sibling = self.definitions[p].first_child;
                self.definitions[p].first_child = i as u32;
            }
        }
    }

    /// @PLN22 Phase 1 — resolve a variant by name within ONE enum's members
    /// (the `(enum, variant)` scope key).  The single chokepoint every variant
    /// resolution routes through, replacing the bare global `def_nr(name)` +
    /// `parent == e_nr` dance — so two enums may share a variant name and a
    /// variant is never found without a contextual enum.  Returns `u32::MAX`
    /// when `name` is not a variant of `enum_nr`.
    #[must_use]
    pub fn variant_of(&self, enum_nr: u32, name: &str) -> u32 {
        if enum_nr == u32::MAX {
            return u32::MAX;
        }
        self.children_of(enum_nr)
            .find(|&c| self.def_type(c) == DefType::EnumValue && self.def(c).name() == name)
            .unwrap_or(u32::MAX)
    }

    /// @PLN22 Phase 1 — every enum that has a variant named `name`, in
    /// definition order.  Used by the resolver's error path to recognise a bare
    /// variant used with no type context and name the enum(s) to qualify with.
    #[must_use]
    pub fn enums_with_variant(&self, name: &str) -> Vec<u32> {
        let mut out = Vec::new();
        for &i in &self.enum_defs {
            if self.def_type(i) == DefType::Enum && self.variant_of(i, name) != u32::MAX {
                out.push(i);
            }
        }
        out
    }

    /// @PLN22 Phase 1 — resolve a variant by name across every enum defined in
    /// `source` (a library-qualified `lib::Variant`).  Returns the FIRST match;
    /// a library exposing two enums with the same variant name needs the
    /// `lib::Enum::Variant` form to disambiguate (Phase 3 `as` aliasing).
    /// `u32::MAX` when no enum in `source` has the variant.
    #[must_use]
    pub fn variant_in_source(&self, source: u16, name: &str) -> u32 {
        for &i in &self.enum_defs {
            if self.def(i).source == source && self.def_type(i) == DefType::Enum {
                let v = self.variant_of(i, name);
                if v != u32::MAX {
                    return v;
                }
            }
        }
        u32::MAX
    }

    /// # Panics
    /// When no definition on that number is found.
    pub fn def_mut(&mut self, dnr: u32) -> &mut Definition {
        assert_ne!(dnr, u32::MAX, "Unknown definition");
        &mut self.definitions[dnr as usize]
    }

    #[must_use]
    pub fn has_op(&self, op: u16) -> bool {
        self.operators.contains_key(&op)
    }

    #[must_use]
    pub fn operator(&self, op: u16) -> &Definition {
        self.def(self.operators[&op])
    }

    /// The display name of opcode `op`, or `None` when it is not a registered
    /// operator (e.g. the `255` extended-op prefix seen without its ext byte).
    /// Non-panicking companion to `operator` for diagnostics (`LOFT_UAF_GEN`).
    #[must_use]
    pub fn operator_name(&self, op: u16) -> Option<&str> {
        self.operators.get(&op).map(|&d| self.def(d).name.as_str())
    }

    pub fn attr_used(&mut self, d_nr: u32, a_nr: usize) {
        self.used_attributes.insert((d_nr, a_nr));
    }

    /// `@C177`, `(F-Mode)` — a type's own `operator to_text`, the DISPLAY rendering of every
    /// value of the type at every depth: the definition, or `u32::MAX`.  A plain `fn to_text`
    /// is an ordinary function and renders nothing (`@FR-Op-Mark`).
    #[must_use]
    pub fn render_override(&self, type_nr: u32) -> u32 {
        if type_nr == u32::MAX || type_nr >= self.definitions() {
            return u32::MAX;
        }
        let def = self.def(type_nr);
        // A variant held as itself renders as its enum's value (`@FR-F-Render`), so it takes
        // the enum's override.
        let owner = self.display_owner(type_nr);
        if owner != type_nr {
            return self.render_override(owner);
        }
        if def.name().is_empty()
            || !matches!(self.def_type(type_nr), DefType::Struct | DefType::Enum)
        {
            return u32::MAX;
        }
        let mangled = Self::mangle_method(def.name(), &Self::op_key("to_text"));
        // Either lookup can find the hook of another type of that name: kept only when it
        // takes this type (`Self::hook_takes`, the rule `Self::type_hook` states).
        let mut found = self.def_nr(&mangled);
        if found == u32::MAX || !self.hook_takes(found, type_nr) {
            found = self.source_nr(def.source, &mangled);
        }
        if found != u32::MAX && self.hook_takes(found, type_nr) && self.def(found).operator_form() {
            found
        } else {
            u32::MAX
        }
    }

    /// The type whose display a value of `d_nr` takes: a variant's enum (`@FR-F-Render` — a
    /// variant held as itself renders as its enum's value), any other type itself.
    #[must_use]
    pub fn display_owner(&self, d_nr: u32) -> u32 {
        if d_nr < self.definitions() && matches!(self.def_type(d_nr), DefType::EnumValue) {
            let parent = self.def(d_nr).parent;
            if parent != d_nr && parent < self.definitions() {
                return parent;
            }
        }
        d_nr
    }

    /// `@C177` — every type with its own `operator to_text`, as (its store type, the
    /// override): the table the DISPLAY walk of each runtime consults.
    #[must_use]
    pub fn render_overrides(&self) -> Vec<(u16, u32)> {
        (0..self.definitions())
            .filter_map(|d| {
                let o = self.render_override(d);
                let kt = self.def(d).known_type();
                (o != u32::MAX && kt != u16::MAX).then_some((kt, o))
            })
            .collect()
    }

    pub fn def_used(&mut self, d_nr: u32) {
        self.used_definitions.insert(d_nr);
    }

    #[must_use]
    pub fn type_def_nr(&self, tp: &Type) -> u32 {
        match tp {
            Type::Rewritten(t) => self.type_def_nr(t),
            // @PLN25 slice (b): `Optional(τ)` resolves to its base's type def.
            Type::Optional(t) => self.type_def_nr(t),
            Type::Integer(_) => self.source_nr(0, "integer"),
            Type::Boolean => self.source_nr(0, "boolean"),
            Type::Float => self.source_nr(0, "float"),
            Type::Text(_) => self.source_nr(0, "text"),
            Type::Single => self.source_nr(0, "single"),
            Type::Character => self.source_nr(0, "character"),
            Type::Routine(d_nr)
            | Type::Enum(d_nr, _, _)
            | Type::Reference(d_nr, _)
            | Type::Unknown(d_nr) => *d_nr,
            Type::Vector(_, _) => self.source_nr(0, "vector"),
            Type::RefVar(t)
                if matches!(t.base(), Type::Reference(_, _) | Type::Enum(_, true, _)) =>
            {
                self.type_def_nr(t)
            }
            Type::RefVar(_) => self.source_nr(0, "reference"),
            Type::Sorted(_, _, _) => self.source_nr(0, "sorted"),
            Type::Index(_, _, _) => self.source_nr(0, "index"),
            Type::Hash(_, _, _) => self.source_nr(0, "hash"),
            Type::Radix(_, _, _) => self.source_nr(0, "spatial"),
            Type::Trie(_, _, _) => self.source_nr(0, "trie"),
            // P189: look up the synthetic tuple struct registered by
            // `tuple_def` at parse time.  Returns u32::MAX if the
            // tuple shape was never registered (caller must register
            // via `tuple_def` before reaching here, e.g. in `sub_type`
            // when parsing `vector<(...)>`).
            Type::Tuple(types) => self.def_nr(&self.tuple_key(types)),
            // Plan-06 phase 4d.A.2 — fn-ref vector elements use 4-byte
            // i32 d_nr storage.  Route to `i32`'s def_nr (registered as
            // a type alias for `integer size(4)` in `default/01_code.loft`)
            // so the vector storage path treats fn-ref vectors
            // identically to `vector<i32>`.
            Type::Function(..) => self.def_nr("i32"),
            // A generator HANDLE — a 12-byte reference to its frame — stored in a field or an
            // element (loft#1585): the stdlib's `type iterator`, laid out as a stored `DbRef`.
            Type::Iterator(..) => self.source_nr(0, "iterator"),
            _ => u32::MAX,
        }
    }

    /// `@FR-F-Recv` / `@FR-F-ParamRef` — the definition a parameter or receiver NAMES once any
    /// `&` link and `?` wrapper are peeled (`self: &integer` → `integer`, `self: &Tree?` → `Tree`).
    /// [`Self::type_def_nr`] keeps `RefVar(τ) → reference` for layout; method keying, receiver
    /// lookup and interface parameter checks ask this instead.
    #[must_use]
    pub fn referent_def_nr(&self, tp: &Type) -> u32 {
        self.type_def_nr(tp.peel_link())
    }

    /// May a record of def `src` be COPIED into a binding declared as def `dst`?
    ///
    /// The same def, or a VARIANT into its own enum: `types.md (C-Var)` licenses
    /// `Reference(S) ⤳ Enum(E)` for `S ∈ variants(E)`, so `c: E = s` with `s: S` is a
    /// legal bind, and `@FR-B-Copy` says it is a copy like any other.  One home for the
    /// three sites that decide the copy — the parser's dep-strip and the interpreter's
    /// first-bind and rebind arms — so they cannot disagree about which pairs copy; the
    /// native emitter asks only that both sides be records (`Type::heap_def_nr`), and
    /// this is the widest pair the checker lets reach it.
    ///
    /// And the NARROWING a variant cast proves (`@FR-N-Cast`, @C131): `s as Circle` lowers to
    /// `if s is Circle { s } else { … }`, so a `Circle` binding meets the whole `Shape` local
    /// only on the path whose discriminant test holds, and a bind there copies like any other.
    /// Declining it left a RE-BIND (`bl = X; bl = s as Circle`, sunk into the arm as a plain
    /// `bl = s`) on the alias path, so a write through `bl` reached `s` on both backends.  The
    /// cast's own `??` hoist is not a bind that copies; `Function::record_copy_source` declines
    /// it by what it is (`is_overwritten_view`) before this pair is asked.
    #[must_use]
    pub fn copies_as(&self, dst: u32, src: u32) -> bool {
        dst == src
            || (matches!(self.def_type(src), DefType::EnumValue) && self.def(src).parent == dst)
            || (matches!(self.def_type(dst), DefType::EnumValue) && self.def(dst).parent == src)
    }

    #[must_use]
    /// Get the definition number for the given type.
    /// # Panics
    /// When no element of a type exists
    pub fn type_elm(&self, tp: &Type) -> u32 {
        match tp {
            Type::Rewritten(t) => self.type_elm(t),
            // @PLN25: `Optional(τ)` resolves to its base's element def (mirrors the sibling
            // `type_def_nr`). Missing this returned `u32::MAX` → `data.def(MAX)` panic / a
            // silently-skipped field for a nullable vector/field element.
            Type::Optional(t) => self.type_elm(t),
            Type::Integer(_) => self.source_nr(0, "integer"),
            Type::Boolean => self.source_nr(0, "boolean"),
            Type::Float => self.source_nr(0, "float"),
            Type::Text(_) => self.source_nr(0, "text"),
            Type::Single => self.source_nr(0, "single"),
            Type::Character => self.source_nr(0, "character"),
            Type::Routine(d_nr) | Type::Enum(d_nr, _, _) | Type::Reference(d_nr, _) => *d_nr,
            // `&T` is a reference TO `T`, so its element is `T`'s element — the same
            // transparency `Rewritten` and `Optional` have above, and for the same reason: a
            // wrapper is not a container.  Bundled with `Vector` it answered one level short,
            // so `&vector<τ>` gave the VECTOR's def where `vector<τ>` gives τ's: a removal
            // through a `&` parameter then shifted by the vector record's width instead of the
            // element's, and the caller's vector came back with the wrong elements while `len`
            // stayed right (loft#1411).
            Type::RefVar(tp) => self.type_elm(tp),
            Type::Vector(tp, _) => {
                if let Type::Reference(td, _) = **tp {
                    td
                } else {
                    self.type_def_nr(tp)
                }
            }
            Type::Sorted(_, _, _)
            | Type::Index(_, _, _)
            | Type::Hash(_, _, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _) => self.source_nr(0, "reference"),
            // P189: tuple element types resolve to the synthetic
            // tuple struct registered by `tuple_def`.  Same lookup
            // as `type_def_nr`'s Tuple arm.
            Type::Tuple(types) => self.def_nr(&self.tuple_key(types)),
            // Plan-06 phase 4d.A.2 — fn-ref element types route to
            // `i32` (4-byte int alias) so vector storage is flat.
            // Same lookup as `type_def_nr`'s Function arm.
            Type::Function(..) => self.def_nr("i32"),
            // A generator handle element (loft#1585) — see `type_def_nr`.
            Type::Iterator(..) => self.source_nr(0, "iterator"),
            _ => u32::MAX,
        }
    }

    /// A type's name with every integer spelled `integer`, whatever its width or range.
    ///
    /// This is the spelling the API surface RECORDS (`api_surface::signature_of`): its
    /// signature strings are compared across library versions, so it is a contract, not a
    /// label, and renaming a width there would read as an API change.  Text shown to a
    /// reader wants [`Self::display_type_name`], which names the width.
    #[must_use]
    pub fn type_name_str(&self, tp: &Type) -> String {
        self.type_name_with(tp, false)
    }

    /// `@FR-F-Default-Fit` — the cure a refusal appends when a function value stands where a
    /// function type naming only its first parameters is written: the small function that calls
    /// it.  Empty for any other pair.
    #[must_use]
    pub fn fewer_parameters_cure(&self, from: &Type, to: &Type) -> String {
        let (Type::Function(have, ret, ..), Type::Function(want, want_ret, ..)) =
            (from.base(), to.base())
        else {
            return String::new();
        };
        if have.len() <= want.len()
            || !ret.is_equal(want_ret)
            || !have.iter().zip(want).all(|(h, w)| h.is_equal(w))
        {
            return String::new();
        }
        let params: Vec<String> = want
            .iter()
            .zip('a'..='z')
            .map(|(t, n)| format!("{n}: {}", self.written_type_name(t)))
            .collect();
        let answers = if matches!(want_ret.base(), Type::Void) {
            String::new()
        } else {
            format!(" -> {}", self.written_type_name(want_ret))
        };
        format!(
            " — it has {} parameters and {} are given: write a function that calls it, \
             `fn({}){answers} {{ … }}`",
            have.len(),
            want.len(),
            params.join(", ")
        )
    }

    /// A type as its author can write it back into the source — the spelling a refusal's
    /// cure names (`cast with \`as u8?\``).  An integer, nullable or not, is named by its
    /// alias or range ([`Self::display_type_name`]); every other type keeps its
    /// [`Type::source_name`], which carries a keyed collection's keys.  `source_name` alone
    /// spells a ranged integer `integer(0, 255)`, which does not parse, so a cure written
    /// with it could not be pasted (loft#1786's class).
    #[must_use]
    pub fn written_type_name(&self, tp: &Type) -> String {
        if matches!(tp.base(), Type::Integer(_)) {
            self.display_type_name(tp)
        } else {
            tp.source_name(self)
        }
    }

    /// A type's name as a reader should see it — `type_name()`, advice, hover text: an
    /// integer is named by its alias (`u8`, `i16`, a user's `type Lim = …`) or its range
    /// (`integer limit(0, 10)`), inside a collection or a function type too (loft#1824).
    #[must_use]
    pub fn display_type_name(&self, tp: &Type) -> String {
        self.type_name_with(tp, true)
    }

    /// An integer type's name as its author can write it back — the one home for the
    /// narrowing diagnostics and [`Self::display_type_name`] alike.  A full-width `integer`
    /// keeps its own name: an alias of it (`type Count = integer`) must not rename every
    /// integer.  A standard alias is named by its RANGE, never by width and sign alone —
    /// `u32` and `i32` share a width, and a declared `integer limit(1000, 1100) size(1)` is
    /// not a `u8` (loft#1641, loft#1247).  Otherwise the alias the author declared, and with
    /// none, the range spelled as the author wrote it — `integer(0, 10)`, the type's own key,
    /// is no syntax the parser reads, so a cure built from it could not be typed back in.
    #[must_use]
    pub fn integer_name(&self, t: &Type) -> String {
        // A nullable integer keeps its source spelling (the `?` is part of the name); only a
        // plain integer is named by its range here (@FR-N-Shape: the nullability is asked, not
        // left to a missing arm).
        let (inner, nullable) = t.peel_optional();
        match inner {
            Type::Integer(s) if !nullable => self.integer_spec_name(s),
            _ => t.source_name(self),
        }
    }

    /// [`Self::integer_name`] for a spec — the one home of an integer's SOURCE spelling, which
    /// every message also reads through [`Type::source_name`] (loft#1938: an element or a
    /// parameter written `u8` read `integer(0, 255)`, a key no parser reads back).
    #[must_use]
    pub fn integer_spec_name(&self, s: &IntegerSpec) -> String {
        if s.forced_size.is_none() {
            if let Some(name) = s.source_name() {
                return name.to_string();
            }
            return self.integer_alias_any_source(s, false).map_or_else(
                || format!("integer limit({}, {})", s.min, s.max),
                str::to_string,
            );
        }
        let named = match (s.min, s.max) {
            (0, 255) => Some("u8"),
            (-128, 127) => Some("i8"),
            (0, 65535) => Some("u16"),
            (-32768, 32767) => Some("i16"),
            (0, 4_294_967_295) => Some("u32"),
            _ if s.is_signed32_template() => Some("i32"),
            _ => None,
        };
        if let Some(n) = named {
            return n.to_string();
        }
        self.integer_alias_any_source(s, false).map_or_else(
            || format!("integer limit({}, {})", s.min, s.max),
            str::to_string,
        )
    }

    fn type_name_with(&self, tp: &Type, named: bool) -> String {
        let name = |t: &Type| self.type_name_with(t, named);
        match tp {
            Type::Optional(inner) => format!("{}?", name(inner)),
            Type::Unknown(_) => "unknown".to_string(),
            Type::Null => "null".to_string(),
            Type::Void => "void".to_string(),
            Type::Never => "never".to_string(),
            Type::Integer(_) if named => self.integer_name(tp),
            Type::Integer(_) => "integer".to_string(),
            Type::Boolean => "boolean".to_string(),
            Type::Float => "float".to_string(),
            Type::Single => "single".to_string(),
            Type::Character => "character".to_string(),
            Type::Text(_) => "text".to_string(),
            Type::Keys => "keys".to_string(),
            // An instance of a generic struct is its template applied to its arguments, each
            // named as the reader wrote it (`TBox<u8>`) — its def name is the instance KEY,
            // which carries the argument's range and width (`TBox<integer(0, 255)s1>`) and is
            // no type a program can write (loft#2072, loft#1824's class).  Only the reader's
            // spelling: `type_name_str` is the API surface's recorded contract.
            Type::Enum(d_nr, _, _) | Type::Reference(d_nr, _)
                if named && self.def(*d_nr).instance_of != u32::MAX =>
            {
                let d = self.def(*d_nr);
                let args: Vec<String> = d.instance_args.iter().map(&name).collect();
                format!("{}<{}>", self.def(d.instance_of).name, args.join(", "))
            }
            Type::Enum(d_nr, _, _) | Type::Reference(d_nr, _) => self.def(*d_nr).name.clone(),
            Type::RefVar(inner) => format!("&{}", name(inner)),
            Type::Vector(inner, _) => format!("vector<{}>", name(inner)),
            Type::Sorted(d_nr, _, _) => format!("sorted<{}>", self.def(*d_nr).name),
            Type::Index(d_nr, _, _) => format!("index<{}>", self.def(*d_nr).name),
            Type::Hash(d_nr, _, _) => format!("hash<{}>", self.def(*d_nr).name),
            Type::Routine(_) => "fn".to_string(),
            Type::Function(args, ret, ..) => {
                let args_s: Vec<String> = args.iter().map(&name).collect();
                format!("fn({}) -> {}", args_s.join(", "), name(ret))
            }
            Type::Iterator(inner, _, keeps) => {
                format!("iterator<{}{}>", name(inner), keeps.render())
            }
            Type::Rewritten(inner) => name(inner),
            Type::Radix(d_nr, _, _) => format!("spatial<{}>", self.def(*d_nr).name),
            Type::Trie(d_nr, key, _) => format!("trie<{}[{key}]>", self.def(*d_nr).name),
            Type::Tuple(elems) => {
                let es: Vec<String> = elems.iter().map(&name).collect();
                format!("({})", es.join(", "))
            }
        }
    }

    /**
    Return the rust type for definitions.
    # Panics
    When the rust type cannot be determined.
    */
    #[must_use]
    pub fn rust_type(&self, tp: &Type, context: &Context) -> String {
        if context == &Context::Reference {
            let mut result = String::new();
            result += "&";
            result += &self.rust_type(tp, &Context::Argument);
            return result;
        }
        match tp {
            // A declared `size(N)` picks the Rust type, the same way it picks the
            // storage width in `variables::size`.  The range ladder below has no
            // 4-byte rung, so without this a `size(4)` alias would be READ as an
            // `i64` while being WRITTEN as 4 bytes — the reader and the writer
            // disagreeing about one operand, which is how loft#654's jump
            // displacement silently landed in the wrong place.  Inert for every
            // alias that predates it: `u8` / `i8` / `u16` / `i16` force exactly
            // what the ladder already gives them, and plain `integer` forces
            // nothing.
            Type::Integer(s) if s.forced_size.map(NonZeroU8::get) == Some(4) => {
                if i64::from(s.min) >= 0 { "u32" } else { "i32" }
            }
            Type::Integer(s) if s.range() - 1 <= 255 && i64::from(s.min) >= 0 => "u8",
            Type::Integer(s) if s.range() - 1 <= 65536 && i64::from(s.min) >= 0 => "u16",
            Type::Integer(s) if s.range() - 1 <= 255 => "i8",
            Type::Integer(s) if s.range() - 1 <= 65536 => "i16",
            Type::Integer(_) => "i64",
            Type::Enum(_, false, _) => "u8",
            Type::Text(_) if context == &Context::Variable => "String",
            Type::Text(_) => "Str",
            // @PLN17: boolean is tri-state in storage (0/1/255).  The variable
            // form holds the raw byte (`u8`, null-capable); the expression form is
            // a 2-state `bool`.  Mirrors the text String/Str Context split above.
            Type::Boolean if context == &Context::Variable => "u8",
            Type::Boolean => "bool",
            Type::Float => "f64",
            Type::Single => "f32",
            Type::Character => "char",
            Type::Reference(_, _)
            | Type::Vector(_, _)
            | Type::Hash(_, _, _)
            | Type::Sorted(_, _, _)
            | Type::RefVar(_)
            | Type::Enum(_, true, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _)
            | Type::Index(_, _, _) => "DbRef",
            Type::Routine(_) => "u32",
            Type::Unknown(_) => "??",
            Type::Iterator(..) => "Iterator",
            Type::Keys => "&[Key]",
            // @PLN25: `Optional(τ)` shares its base's Rust type (sentinel storage) — mirrors
            // the `rust_spelling::rust_type` twin. Missing this panicked the native bridge
            // generator on an `integer?`/`text?` attribute.
            Type::Optional(inner) => return self.rust_type(inner, context),
            _ => panic!("Incorrect type {}", tp.name(self)),
        }
        .to_string()
    }

    pub fn find_unused(&self, diagnostics: &mut Diagnostics) {
        for (d_nr, def) in self.definitions.iter().enumerate() {
            if self.used_definitions.contains(&(d_nr as u32)) {
                for (a_nr, attr) in def.attributes.iter().enumerate() {
                    if !self.used_attributes.contains(&(d_nr as u32, a_nr)) {
                        diagnostics.add(
                            Level::Warning,
                            &format!(
                                "Unused field {}.{} at {}",
                                def.name, attr.name, def.position
                            ),
                        );
                    }
                }
            } else {
                diagnostics.add(
                    Level::Warning,
                    &format!("Unused definition {} at {}", def.name, def.position),
                );
            }
        }
    }

    /**
    Dump the internal parse tree to the standard output.
    # Panics
    Will not, this is to internal data structures instead of a file.
    */
    pub fn dump(&self, d_nr: u32) {
        let mut vars = Function::copy(&self.def(d_nr).variables);
        let mut s = Into { str: String::new() };
        self.show_code(&mut s, &mut vars, &self.def(d_nr).code, 0, true)
            .unwrap();
        println!("dump {}", s.str);
    }

    /**
    Dump the internal parse tree to the standard output.
    # Panics
    Will not, this is to internal data structures instead of a file.
    */
    pub fn dump_fn(&self, value: &Value, vars: &Function) {
        let mut vars = Function::copy(vars);
        let mut s = Into { str: String::new() };
        self.show_code(&mut s, &mut vars, value, 0, true).unwrap();
        println!("dump_fn {}", s.str);
    }

    /**
    Dump the internal parse tree to file.
    # Panics
    On incorrect rewritten code
    # Errors
    When the file cannot be written.
    */
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub fn show_code(
        &self,
        write: &mut dyn Write,
        vars: &mut Function,
        value: &Value,
        indent: u32,
        start: bool,
    ) -> Result<()> {
        if start {
            for _i in 0..indent {
                write!(write, "  ")?;
            }
        }
        match value {
            Value::Null => write!(write, "null"),
            Value::Int(i) => write!(write, "{i}i32"),
            Value::Enum(e, tp) => write!(write, "{e}u8({tp})"),
            Value::Boolean(true) => write!(write, "true"),
            Value::Boolean(_) => write!(write, "false"),
            Value::Float(f) => write!(write, "{f}f64"),
            Value::Long(l) => write!(write, "{l}i64"),
            Value::Single(f) => write!(write, "{f}f32"),
            Value::Text(t) => write!(write, "\"{t}\""),
            Value::Iter(_, _, _, _) => panic!("Rewrite!"),
            Value::Call(t, ex) => {
                write!(write, "{}(", self.def(*t).name)?;
                for (v_nr, v) in ex.iter().enumerate() {
                    if v_nr > 0 {
                        write!(write, ", ")?;
                    }
                    self.show_code(write, vars, v, indent, false)?;
                }
                write!(write, ")")
            }
            Value::CallRef(v, ex) => {
                write!(write, "fn_ref[{v}](")?;
                for (i, a) in ex.iter().enumerate() {
                    if i > 0 {
                        write!(write, ", ")?;
                    }
                    self.show_code(write, vars, a, indent, false)?;
                }
                write!(write, ")")
            }
            Value::Block(bl) => self.show_block(write, vars, bl, indent),
            Value::Var(v) => write!(write, "{}({})", vars.name(*v), vars.scope(*v)),
            Value::Set(v, to) => {
                if *v == u16::MAX {
                    write!(write, "unknown(??):?? = ")?;
                } else {
                    write!(
                        write,
                        "{}({}):{} = ",
                        vars.name(*v),
                        vars.scope(*v),
                        vars.tp(*v).show(self, vars)
                    )?;
                }
                self.show_code(write, vars, to, indent, false)
            }
            Value::Return(ex) => {
                write!(write, "return ")?;
                self.show_code(write, vars, ex, indent, false)
            }
            Value::Insert(i) => self.show_insert(write, vars, i, indent),
            Value::Break(v) => write!(write, "break({v})"),
            Value::Continue(v) => write!(write, "continue({v})"),
            Value::If(test, t, f) => {
                write!(write, "if ")?;
                self.show_code(write, vars, test, indent, false)?;
                write!(write, " ")?;
                self.show_code(write, vars, t, indent, false)?;
                write!(write, " else ")?;
                self.show_code(write, vars, f, indent, false)
            }
            Value::Loop(lp) => self.show_loop(write, vars, lp, indent),
            Value::Drop(v) => {
                write!(write, "drop ")?;
                self.show_code(write, vars, v, indent, false)
            }
            Value::Keys(keys) => {
                write!(write, "&{keys:?}")
            }
            Value::Line(line) => write!(write, "[{line}] "),
            Value::Tuple(elems) => {
                write!(write, "(")?;
                for (i, e) in elems.iter().enumerate() {
                    if i > 0 {
                        write!(write, ", ")?;
                    }
                    self.show_code(write, vars, e, indent, false)?;
                }
                write!(write, ")")
            }
            Value::TupleGet(var, idx) => {
                write!(write, "{}.{idx}", vars.name(*var))
            }
            Value::TuplePut(var, idx, val) => {
                write!(write, "{}.{idx} = ", vars.name(*var))?;
                self.show_code(write, vars, val, indent, false)
            }
            Value::Yield(inner) => {
                write!(write, "yield ")?;
                self.show_code(write, vars, inner, indent, false)
            }
            Value::FnRef(d_nr, clos_var, _) => {
                write!(write, "FnRef({d_nr}, {})", vars.name(*clos_var))
            }
            Value::FnRefDnr(v_nr) => {
                write!(write, "FnRefDnr({})", vars.name(*v_nr))
            }
            Value::Parallel(arms) => {
                writeln!(write, "parallel {{")?;
                for arm in arms {
                    self.show_code(write, vars, arm, indent + 1, true)?;
                    writeln!(write, ";")?;
                }
                for _i in 0..indent {
                    write!(write, "  ")?;
                }
                write!(write, "}}")
            }
            // Plan-07 phase 1 — Span is transparent in pretty-print.
            Value::Span(b) => self.show_code(write, vars, &b.1, indent, start),
            // Phase 09 phase 00 step 0.7 — RawExpr is a codegen-internal
            // pretty-print should never see it (it's only created during
            // native emission, downstream of this IR walker).
            Value::RawExpr(s) => write!(write, "raw({s})"),
        }
    }

    fn show_block(
        &self,
        write: &mut dyn Write,
        vars: &mut Function,
        bl: &crate::data::Block,
        indent: u32,
    ) -> Result<()> {
        if !bl.operators.is_empty() {
            writeln!(
                write,
                "{{#{}({}):{}",
                bl.name,
                bl.scope,
                bl.result.show(self, vars)
            )?;
            let mut starting = true;
            for val in &bl.operators {
                self.show_code(write, vars, val, indent + 1, starting)?;
                starting = if matches!(val, Value::Line(_)) {
                    false
                } else {
                    writeln!(write, ";")?;
                    true
                };
            }
            for _i in 0..indent {
                write!(write, "  ")?;
            }
            write!(
                write,
                "}}#{}({}):{}",
                bl.name,
                bl.scope,
                bl.result.show(self, vars)
            )?;
        }
        Ok(())
    }

    fn show_loop(
        &self,
        write: &mut dyn Write,
        vars: &mut Function,
        lp: &Block,
        indent: u32,
    ) -> Result<()> {
        writeln!(write, "loop {{#{}_{}", lp.name, lp.scope)?;
        for val in &lp.operators {
            self.show_code(write, vars, val, indent + 1, true)?;
            writeln!(write, ";")?;
        }
        for _i in 0..indent {
            write!(write, "  ")?;
        }
        write!(write, "}}#{}_{}", lp.name, lp.scope)?;
        Ok(())
    }

    fn show_insert(
        &self,
        write: &mut dyn Write,
        vars: &mut Function,
        items: &[Value],
        indent: u32,
    ) -> Result<()> {
        writeln!(write, "{{ !! INSERT")?;
        for v in items {
            self.show_code(write, vars, v, indent + 1, true)?;
            writeln!(write)?;
        }
        for _i in 0..indent {
            write!(write, "  ")?;
        }
        write!(write, "}}")
    }
}

#[test]
fn value_sizes() {
    // Debugging function to validate the sizes of the variants for the Value enum.
    assert_eq!(size_of::<Value>(), 32);
    assert_eq!(size_of::<Vec<Value>>(), 24);
    assert_eq!(size_of::<Box<Value>>(), 8);
    assert_eq!(size_of::<(u8, u32)>(), 8); // Int
    assert_eq!(size_of::<(u8, u8, u16)>(), 4); // Enum
    assert_eq!(size_of::<(u8, f64)>(), 16); // Float
    assert_eq!(size_of::<(u8, String)>(), 32); // Text
    assert_eq!(size_of::<(u8, u32, Vec<Value>)>(), 32); // Call
    assert_eq!(size_of::<(u8, Box<(Vec<Value>, Type, &'static str)>)>(), 16); // Block
    assert_eq!(size_of::<(u8, u16, Box<Value>)>(), 16); // Set
    assert_eq!(size_of::<(u8, Box<Value>, Box<Value>, Box<Value>)>(), 32); // If
    assert_eq!(size_of::<(u8, Box<Value>, Box<Value>)>(), 24); // Iter
    assert_eq!(size_of::<(u8, Box<(Position, Value)>)>(), 16); // Span (plan-07 phase 1)
}

#[test]
fn span_clone_and_eq_roundtrip() {
    // Plan-07 phase 1, step 1.1 acceptance: construct a Span, clone it,
    // debug-format it, assert round-trip equality.  Span is a transparent
    // wrapper, so the cloned tree must compare equal to the original.
    let pos = Position {
        file: "x.loft".into(),
        line: 17,
        pos: 4,
    };
    let v = Value::Span(Box::new((pos, Value::Int(7))));
    let v2 = v.clone();
    assert_eq!(v, v2, "clone must be Eq");
    let dbg = format!("{v:?}");
    assert!(
        dbg.contains("x.loft") && dbg.contains("17") && dbg.contains("Int(7)"),
        "debug shows file, line, and inner: {dbg}"
    );
}

#[test]
fn span_unspan_strips_wrapper() {
    // Plan-07 phase 1, step 1.B.0 acceptance: `unspan()` returns the
    // inner non-Span node, recursing through any number of wraps.
    let pos = Position {
        file: "y.loft".into(),
        line: 3,
        pos: 7,
    };
    let inner = Value::Int(42);
    // Single wrap.
    let wrapped = Value::Span(Box::new((pos, inner.clone())));
    assert_eq!(wrapped.unspan(), &inner);
    // Doubly wrapped.
    let double = Value::Span(Box::new((pos, wrapped.clone())));
    assert_eq!(double.unspan(), &inner);
    // Non-Span passes through unchanged.
    assert_eq!(inner.unspan(), &inner);
    // Mutable variant.
    let mut wrapped_mut = Value::Span(Box::new((pos, Value::Int(99))));
    if let Value::Int(n) = wrapped_mut.unspan_mut() {
        *n = 100;
    }
    assert_eq!(wrapped_mut.unspan(), &Value::Int(100));
}

#[cfg(test)]
mod caller_graph_tests {
    use super::{Block, Data, DefType, Deps, Type, Value};
    use crate::lexer::Position;

    /// Build a synthetic Data with three user fns:
    ///   fn0: calls fn1
    ///   fn1: calls fn2 + fn2 again (test dedup)
    ///   fn2: leaf (no calls)
    /// Plus a stdlib-style entry (Value::Null body) that should be
    /// excluded from user_fn_d_nrs.
    fn build_test_data() -> Data {
        let mut d = Data::new();
        let pos = Position {
            file: crate::lexer::no_file(),
            line: 0,
            pos: 0,
        };
        // fn0: calls fn1 with no args
        let d0 = d.add_def("fn0", &pos, DefType::Function);
        // fn1: calls fn2 twice
        let d1 = d.add_def("fn1", &pos, DefType::Function);
        // fn2: leaf
        let d2 = d.add_def("fn2", &pos, DefType::Function);
        // n_native: stdlib-style (Value::Null body — excluded)
        let _dn = d.add_def("n_native", &pos, DefType::Function);
        // Set codes.
        d.definitions[d0 as usize].code = Value::Call(d1, vec![]);
        d.definitions[d1 as usize].code = Value::Block(Box::new(Block {
            name: "test",
            operators: vec![Value::Call(d2, vec![]), Value::Call(d2, vec![])],
            result: Type::Void,
            scope: 0,
            var_size: 0,
        }));
        d.definitions[d2 as usize].code = Value::Int(42);
        // n_native stays Value::Null.
        d
    }

    #[test]
    fn user_fn_d_nrs_excludes_null_body_natives() {
        let d = build_test_data();
        let user_fns = d.user_fn_d_nrs();
        assert_eq!(user_fns.len(), 3, "fn0/fn1/fn2 only — n_native excluded");
        // fn0/1/2 are at indices 0/1/2.
        assert_eq!(user_fns, vec![0, 1, 2]);
    }

    #[test]
    fn callers_of_finds_direct_callers() {
        let d = build_test_data();
        // fn1's caller is fn0.
        assert_eq!(d.callers_of(1), vec![0]);
        // fn2's caller is fn1 (deduplicated despite two call sites).
        assert_eq!(d.callers_of(2), vec![1]);
    }

    #[test]
    fn callers_of_uncalled_returns_empty() {
        let d = build_test_data();
        // fn0 has no callers.
        let unexpected = d.callers_of(0);
        assert!(unexpected.is_empty(), "{unexpected:?}");
    }

    #[test]
    fn callers_of_caches_after_first_call() {
        let d = build_test_data();
        // First call builds the cache.
        let _ = d.callers_of(1);
        // Cache is now populated.
        assert!(d.caller_index.get().is_some());
        // Second call returns the same answer cheaply.
        assert_eq!(d.callers_of(1), vec![0]);
    }

    /// A call reached only through a `Return` must still record its edge.
    ///
    /// `collect_callees`' fallback was `_ => {}`, and its arms named `Block` / `Insert` / `If`
    /// / `Loop` / `Set` but not `Return` — so `fn f() { return g(); }`, the most ordinary body
    /// there is, contributed NO edge and `callers_of(g)` came back empty. The comment above
    /// that arm asserted the phase-5e tests would catch a missed variant; the only recursion
    /// test built a `Value::If`, so nothing did.
    ///
    /// `Drop` is here for the same reason and `Span` because the parser wraps nodes with it.
    #[test]
    fn callers_of_finds_a_call_under_a_wrapper() {
        let pos = Position {
            file: crate::lexer::no_file(),
            line: 0,
            pos: 0,
        };
        let wraps: [(&str, fn(Value) -> Value); 2] = [
            ("Return", |c| Value::Return(Box::new(c))),
            ("Drop", |c| Value::Drop(Box::new(c))),
        ];
        for (label, wrap) in wraps {
            let mut d = Data::new();
            let inner = d.add_def("inner", &pos, DefType::Function);
            let outer = d.add_def("outer", &pos, DefType::Function);
            d.definitions[inner as usize].code = Value::Int(1);
            d.definitions[outer as usize].code = wrap(Value::Call(inner, vec![]));
            assert_eq!(
                d.callers_of(inner),
                vec![outer],
                "a call under a `{label}` must still record its caller edge"
            );
        }
    }

    #[test]
    fn callers_of_walks_block_and_call_args_recursively() {
        let mut d = Data::new();
        let pos = Position {
            file: crate::lexer::no_file(),
            line: 0,
            pos: 0,
        };
        let d_inner = d.add_def("inner", &pos, DefType::Function);
        let d_outer = d.add_def("outer", &pos, DefType::Function);
        // outer's body wraps inner's call inside an If condition.
        d.definitions[d_inner as usize].code = Value::Int(1);
        d.definitions[d_outer as usize].code = Value::If(
            Box::new(Value::Call(d_inner, vec![])),
            Box::new(Value::Int(0)),
            Box::new(Value::Int(0)),
        );
        assert_eq!(d.callers_of(d_inner), vec![d_outer]);
    }

    /// Regression: the synthetic `main_vector<T>` wrapper (and its
    /// `tuple_def` / `fn_ref_def` siblings) must be stamped `source = 0`.
    /// A cache reload's `rebuild_indices` keys `def_names` on each def's own
    /// `source`, so a wrapper first created under a non-zero source (a `use`d
    /// module) used to lose its global `(name, 0)` binding on a warm start —
    /// `name_type("main_vector<T>", other_source)` then returned `u16::MAX` and
    /// codegen emitted `OpDatabase(db_tp=u16::MAX)` → `claim(size=0)`
    /// "Incomplete record" (the crawler `build_walls` panic).  Stamping
    /// `source = 0` makes the global binding survive the round-trip.
    #[test]
    fn synthetic_vector_wrapper_is_global_source_zero() {
        let mut d = Data::new();
        let pos = Position {
            file: crate::lexer::no_file(),
            line: 0,
            pos: 0,
        };
        let foo = d.add_def("Foo", &pos, DefType::Struct);
        let mut lexer = crate::lexer::Lexer::from_str("", "test");
        // Register the wrapper from a NON-zero source (as if from a `use`d module).
        d.source = 5;
        let vd = d.vector_def(&mut lexer, &Type::Reference(foo, Deps::none()));
        assert_eq!(
            d.definitions[vd as usize].source, 0,
            "main_vector<Foo> wrapper must be stamped source=0"
        );
        // After `rebuild_indices` (the cache-reload step) the wrapper must still
        // resolve from a DIFFERENT source via the `(name, 0)` fallback.
        d.rebuild_indices();
        d.source = 7;
        assert_ne!(
            d.def_nr("main_vector<Foo>"),
            u32::MAX,
            "wrapper must resolve cross-source after rebuild_indices"
        );
    }

    /// loft#1519 — a synthetic wrapper is one-to-one with its ELEMENT DEF, never with
    /// the element's diagnostic spelling.
    ///
    /// A generic header's `<T>` placeholder and a program's `struct T` are two different
    /// defs that a DIAGNOSTIC deliberately spells alike (`Data::type_var_spelling` folds
    /// the internally-minted `T#2` back to the `T` the reader wrote).  `Type::name` is the
    /// SCHEMA KEY rather than a renderer, so when that fold reached it too, both defs keyed
    /// `main_vector<T>` and the SECOND to ask got the first's wrapper — the program's
    /// `vector<T>` carrying a `vector` attribute whose element is the placeholder, which
    /// every record-level walk then reads at the placeholder's layout.
    ///
    /// Two placeholders bound by two headers are the same question one level down: they are
    /// distinct defs (`T`, `T#2`) that the fold also spells alike.
    #[test]
    fn vector_wrapper_is_per_element_def_not_per_spelling() {
        let pos = Position {
            file: crate::lexer::no_file(),
            line: 0,
            pos: 0,
        };
        let mut d = Data::new();
        let mut lexer = crate::lexer::Lexer::from_str("", "test");

        // A type-var placeholder is a struct with no attributes whose `returned` points at
        // itself — what `is_type_var_placeholder` reads.  `T` and `T#2` are two headers
        // both writing `T`; the second is minted under the internal name.
        let placeholder = |d: &mut Data, name: &str| {
            let n = d.add_def(name, &pos, DefType::Struct);
            d.definitions[n as usize].returned = Type::Reference(n, Deps::none());
            assert!(
                d.is_type_var_placeholder(n),
                "{name} must read as a placeholder"
            );
            n
        };
        let tv1 = placeholder(&mut d, "T");
        let tv2 = placeholder(&mut d, "T#2");

        // The user's `struct T` — a different SOURCE, the same spelling.
        d.source = 1;
        let user = d.add_def("T", &pos, DefType::Struct);

        let w_tv1 = d.vector_def(&mut lexer, &Type::Reference(tv1, Deps::none()));
        let w_tv2 = d.vector_def(&mut lexer, &Type::Reference(tv2, Deps::none()));
        let w_user = d.vector_def(&mut lexer, &Type::Reference(user, Deps::none()));

        assert_ne!(
            w_tv1, w_user,
            "a user `struct T`'s wrapper must not be the `<T>` template's wrapper"
        );
        assert_ne!(
            w_tv1, w_tv2,
            "two headers' placeholders are two defs and want two wrappers"
        );

        // Each wrapper's `vector` attribute must name the element it was minted for — the
        // property the shared def actually broke, and the one a record-level walk reads.
        for (wrapper, elem, what) in [
            (w_tv1, tv1, "<T> template"),
            (w_tv2, tv2, "<T#2> template"),
            (w_user, user, "user struct T"),
        ] {
            let a = d.attr(wrapper, "vector");
            assert_ne!(a, usize::MAX, "{what}: wrapper has no `vector` attribute");
            // `peel_link` before naming variants (@FR-N-Shape): `τ?` is `τ` with a
            // nullability bit over the same layout, and a `&τ` reads through to its
            // referent, so a shape question that matches the bare type answers for one
            // spelling of the shape and silently misses the others.
            let at = d.attr_type(wrapper, a);
            assert!(
                matches!(at.peel_link(), Type::Vector(e, _)
                    if matches!(e.peel_link(), Type::Reference(got, _) if *got == elem)),
                "{what}: wrapper element is not def {elem} — the attribute is {}",
                at.name(&d)
            );
        }

        // The user's `T` keeps the unadorned spelling; only the placeholders step aside,
        // under the `__typevar_` escape `typedef.rs` already mints for their runtime row.
        assert_eq!(d.def_nr("main_vector<T>"), w_user);
        assert_eq!(d.def_nr("main_vector<__typevar_T>"), w_tv1);
        assert_eq!(d.def_nr("main_vector<__typevar_T#2>"), w_tv2);
    }

    /// loft#1519 — the DIAGNOSTIC half of the same arm must not move: a message names the
    /// variable the reader wrote, so `T#2` still reads `T` and neither spelling leaks the
    /// `__typevar_` escape in front of a user.
    #[test]
    fn type_var_diagnostic_spelling_is_unchanged() {
        let pos = Position {
            file: crate::lexer::no_file(),
            line: 0,
            pos: 0,
        };
        let mut d = Data::new();
        let n = d.add_def("T#2", &pos, DefType::Struct);
        d.definitions[n as usize].returned = Type::Reference(n, Deps::none());
        let tp = Type::Vector(Box::new(Type::Reference(n, Deps::none())), Deps::none());
        assert_eq!(tp.source_name(&d), "vector<T>");
        assert_eq!(tp.name(&d), "vector<__typevar_T#2>");
    }
}

#[cfg(test)]
mod type_name_user_facing_tests {
    //! Plan-07 phase 6.1 — `Type::name()` must produce loft-surface
    //! syntax for every variant.  Pre-fix many variants fell through
    //! to the Display impl which lower-cased the debug format
    //! (e.g. `tuple([integer(...), text([])])`); user-visible error
    //! messages now render proper loft syntax.

    use super::{Data, DefType, Deps, IntegerSpec, Type};
    use crate::lexer::Position;

    fn make_data() -> Data {
        let mut d = Data::new();
        let pos = Position {
            file: crate::lexer::no_file(),
            line: 0,
            pos: 0,
        };
        d.add_def("Foo", &pos, DefType::Struct);
        d
    }

    #[test]
    fn unknown_renders_as_unknown() {
        let d = Data::new();
        assert_eq!(Type::Unknown(0).name(&d), "unknown");
    }

    #[test]
    fn null_renders_as_null() {
        let d = Data::new();
        assert_eq!(Type::Null.name(&d), "null");
    }

    #[test]
    fn void_renders_as_void() {
        let d = Data::new();
        assert_eq!(Type::Void.name(&d), "void");
    }

    #[test]
    fn never_renders_as_never() {
        let d = Data::new();
        assert_eq!(Type::Never.name(&d), "never");
    }

    #[test]
    fn boolean_renders_as_boolean() {
        let d = Data::new();
        assert_eq!(Type::Boolean.name(&d), "boolean");
    }

    #[test]
    fn float_renders_as_float() {
        let d = Data::new();
        assert_eq!(Type::Float.name(&d), "float");
    }

    #[test]
    fn single_renders_as_single() {
        let d = Data::new();
        assert_eq!(Type::Single.name(&d), "single");
    }

    #[test]
    fn character_renders_as_character() {
        let d = Data::new();
        assert_eq!(Type::Character.name(&d), "character");
    }

    #[test]
    fn integer_default_renders_as_integer() {
        let d = Data::new();
        assert_eq!(Type::Integer(IntegerSpec::signed32()).name(&d), "integer");
    }

    #[test]
    fn integer_byte_renders_as_byte() {
        let d = Data::new();
        let spec = IntegerSpec {
            min: 0,
            max: 256,
            not_null: false,
            forced_size: None,
        };
        assert_eq!(Type::Integer(spec).name(&d), "byte");
    }

    #[test]
    fn integer_bounded_renders_with_range() {
        let d = Data::new();
        let spec = IntegerSpec {
            min: 1,
            max: 99,
            not_null: false,
            forced_size: None,
        };
        assert_eq!(Type::Integer(spec).name(&d), "integer(1, 99)");
    }

    #[test]
    fn keys_renders_as_keys() {
        let d = Data::new();
        assert_eq!(Type::Keys.name(&d), "keys");
    }

    #[test]
    fn iterator_renders_with_inner_type() {
        let d = Data::new();
        let it = Type::Iterator(
            Box::new(Type::Boolean),
            Box::new(Type::Null),
            crate::data::CursorKeeps::NONE,
        );
        assert_eq!(it.name(&d), "iterator<boolean>");
    }

    #[test]
    fn tuple_renders_as_paren_csv() {
        let d = Data::new();
        let t = Type::Tuple(vec![Type::Boolean, Type::Text(Deps::none())]);
        assert_eq!(t.name(&d), "(boolean, text)");
    }

    #[test]
    fn function_void_return_omits_arrow() {
        let d = Data::new();
        let f = Type::Function(
            vec![Type::Boolean],
            Box::new(Type::Void),
            Deps::none(),
            crate::data::ConstParams::NONE,
        );
        assert_eq!(f.name(&d), "fn(boolean)");
    }

    /// loft#1540 — a `const` parameter of a function type is part of what the author reads.
    #[test]
    fn function_const_parameter_renders_const() {
        let d = Data::new();
        let f = Type::Function(
            vec![Type::Boolean, Type::Float],
            Box::new(Type::Void),
            Deps::none(),
            crate::data::ConstParams::from_flags([false, true]),
        );
        assert_eq!(f.name(&d), "fn(boolean, const float)");
    }

    #[test]
    fn function_with_return_includes_arrow() {
        let d = Data::new();
        let f = Type::Function(
            vec![Type::Boolean, Type::Float],
            Box::new(Type::Text(Deps::none())),
            Deps::none(),
            crate::data::ConstParams::NONE,
        );
        assert_eq!(f.name(&d), "fn(boolean, float) -> text");
    }

    #[test]
    fn reference_renders_struct_name() {
        let d = make_data();
        let foo_d_nr = d.def_nr("Foo");
        assert_eq!(Type::Reference(foo_d_nr, Deps::none()).name(&d), "Foo");
    }

    #[test]
    fn vector_of_text_renders_with_angle_brackets() {
        let d = Data::new();
        let v = Type::Vector(Box::new(Type::Text(Deps::none())), Deps::none());
        assert_eq!(v.name(&d), "vector<text>");
    }

    /// loft#956 — the four keyed collection kinds carried their key list into a
    /// diagnostic as a Rust debug dump: `index<Foo,[("id", true)]>` for what the
    /// source spells `index<Foo[id]>`. `trie` alone was right, so the target
    /// spelling was never in doubt. A `reduce` refusal naming the accumulator type
    /// is what put the string in front of a user.
    #[test]
    fn keyed_collections_render_their_keys_the_way_the_source_writes_them() {
        let d = make_data();
        let foo = d.def_nr("Foo");
        let asc = vec![("id".to_string(), true)];
        assert_eq!(
            Type::Index(foo, asc.clone(), Deps::none()).source_name(&d),
            "index<Foo[id]>"
        );
        assert_eq!(
            Type::Sorted(foo, asc, Deps::none()).source_name(&d),
            "sorted<Foo[id]>"
        );
        // `hash` and `spatial` carry no direction, so their keys are plain names.
        assert_eq!(
            Type::Hash(foo, vec!["id".to_string()], Deps::none()).source_name(&d),
            "hash<Foo[id]>"
        );
        assert_eq!(
            Type::Radix(foo, vec!["pos".to_string()], Deps::none()).source_name(&d),
            "spatial<Foo[pos]>"
        );
    }

    /// A DESCENDING key is written `-key`, and a multi-key list keeps its order and
    /// its per-field direction — the whole point of rendering the source spelling is
    /// that `index<Foo[nr, -key]>` can be pasted back into a program.
    #[test]
    fn a_descending_key_renders_with_its_minus() {
        let d = make_data();
        let foo = d.def_nr("Foo");
        let keys = vec![("nr".to_string(), true), ("key".to_string(), false)];
        assert_eq!(
            Type::Index(foo, keys, Deps::none()).source_name(&d),
            "index<Foo[nr, -key]>"
        );
    }

    /// `name` is the SCHEMA KEY, not a renderer: `typedef` builds wrapper type names
    /// from it and `state` looks stores up by it. Re-spelling a keyed type here
    /// re-identifies it — generated `init()` replays a different type order and the
    /// emitted Rust references a temp no line binds (rustc E0425). This test exists
    /// to make that cost visible at the point of temptation: the ugly spelling is
    /// load-bearing, and `source_name` is where the pretty one lives.
    #[test]
    fn name_is_the_schema_key_and_keeps_its_spelling() {
        let d = make_data();
        let foo = d.def_nr("Foo");
        assert_eq!(
            Type::Index(foo, vec![("id".to_string(), true)], Deps::none()).name(&d),
            r#"index<Foo,[("id", true)]>"#
        );
        // Everything that is not keyed answers identically through both.
        let v = Type::Vector(Box::new(Type::Text(Deps::none())), Deps::none());
        assert_eq!(v.source_name(&d), v.name(&d));
    }

    #[test]
    fn vector_of_unknown_renders_as_bare_vector() {
        let d = Data::new();
        let v = Type::Vector(Box::new(Type::Unknown(0)), Deps::none());
        assert_eq!(v.name(&d), "vector");
    }

    #[test]
    fn ref_var_renders_with_ampersand() {
        let d = Data::new();
        let r = Type::RefVar(Box::new(Type::Text(Deps::none())));
        assert_eq!(r.name(&d), "&text");
    }

    // `@FR-N-Shape` — the rule as an executable property: every SHAPE verb answers the same
    // for `τ` and for `τ?`.  It goes red if a peel is reverted, which is what a `.base()` in a
    // verb body cannot say for itself, and it is the cell that lets the verbs be fixed once
    // instead of one caller at a time.
    //
    // The spread is one τ per storage class the model has, because the rule is about STORAGE:
    // the in-band scalars, the out-of-band handles, a value enum beside a record enum (they
    // differ in `is_ref`, which is exactly what these verbs read), and a tuple.
    fn shape_spread() -> Vec<(&'static str, Type)> {
        use crate::data::I64;
        let d = Deps::none();
        vec![
            ("integer", I64.clone()),
            ("float", Type::Float),
            ("boolean", Type::Boolean),
            ("character", Type::Character),
            ("text", Type::Text(d.clone())),
            ("reference", Type::Reference(7, d.clone())),
            ("vector", Type::Vector(Box::new(I64.clone()), d.clone())),
            ("hash", Type::Hash(7, vec!["k".to_string()], d.clone())),
            (
                "sorted",
                Type::Sorted(7, vec![("k".to_string(), true)], d.clone()),
            ),
            (
                "index",
                Type::Index(7, vec![("k".to_string(), true)], d.clone()),
            ),
            ("record enum", Type::Enum(7, true, d.clone())),
            ("value enum", Type::Enum(7, false, d.clone())),
            (
                "tuple",
                Type::Tuple(vec![I64.clone(), Type::Text(d.clone())]),
            ),
        ]
    }

    #[test]
    fn every_shape_verb_answers_alike_for_a_nullable_type() {
        use crate::data::is_scalar;
        for (name, bare) in shape_spread() {
            let opt = Type::optional(bare.clone());
            assert_eq!(
                is_scalar(&bare),
                is_scalar(&opt),
                "is_scalar disagrees about {name} and {name}?"
            );
            assert_eq!(
                bare.heap_def_nr(),
                opt.heap_def_nr(),
                "heap_def_nr disagrees about {name} and {name}?"
            );
            assert_eq!(
                bare.heap_dep(),
                opt.heap_dep(),
                "heap_dep disagrees about {name} and {name}?"
            );
            // The dep family was already transparent (`@PLN25 — Optional is dep-transparent`);
            // these are the controls that keep it that way, and they are why the audit listing
            // `borrow_deps` as opaque is a FALSE POSITIVE — its own match names `Rewritten`
            // with no `Optional` arm and delegates to a body that peels.
            assert_eq!(
                bare.depend(),
                opt.depend(),
                "depend disagrees about {name}?"
            );
            assert_eq!(
                bare.borrow_deps(),
                opt.borrow_deps(),
                "borrow_deps disagrees about {name}?"
            );
        }
    }

    // `is_dbref` is `@FR-N-Shape`'s ONE open exception, and this test is what keeps it from
    // being forgotten rather than what excuses it: peeling the verb moves 102 corpus files and
    // breaks 12 guards, because at least thirteen callers read its blindness as a NULLABILITY
    // test.  When those callers are split, this test FLIPS — which is the signal to close the
    // exception in the verb's doc block and in types-history.md, not to delete the assertion.
    #[test]
    fn is_dbref_is_the_documented_exception_to_shape_agreement() {
        use crate::data::is_dbref;
        let opt_ref = Type::optional(Type::Reference(7, Deps::none()));
        assert!(
            !is_dbref(&opt_ref),
            "is_dbref still answers about the WRAPPER — if this now peels, the caller split \
             landed and the exception in its doc block and in types-history.md must close"
        );
        assert!(
            is_dbref(opt_ref.base()),
            "…and the shape answer a caller wanting it must spell for itself"
        );
    }

    // @PLN25 — the `τ?` former's invariants: idempotent (N-Idem), normalising over
    // non-values, renders as `τ?`, and peels back to its base.
    #[test]
    fn optional_is_idempotent_normalising_and_renders_with_question_mark() {
        let d = Data::new();
        let txt = Type::Text(Deps::none());
        let o = Type::optional(txt.clone());
        assert!(matches!(o, Type::Optional(_)));
        assert_eq!(o.name(&d), "text?"); // renders `τ?`
        assert!(o.peel_optional().1); // reads as optional
        assert_eq!(*o.base(), txt); // base is the wrapped type
        assert_eq!(Type::optional(o.clone()), o); // N-Idem: no Optional(Optional)
        assert_eq!(Type::optional(Type::Never), Type::Never); // normalise non-values
        assert_eq!(Type::optional(Type::Null), Type::Null);
        assert!(!txt.peel_optional().1); // a plain type is not optional
    }
}

#[cfg(test)]
mod key_decoder_tests {
    use super::{Data, DefType, KeyKind};
    use crate::lexer::Position;

    fn def_named(key: &str) -> String {
        let mut d = Data::new();
        let pos = Position {
            file: crate::lexer::no_file(),
            line: 0,
            pos: 0,
        };
        let nr = d.add_def(key, &pos, DefType::Function);
        d.def(nr).original_name()
    }

    /// A key whose spelling is 100 characters or more decodes like a short one — the free
    /// overload of @PLN165 probe a1 is 121 characters, and the two-digit reader answered
    /// part of its spelling for the name.
    #[test]
    fn a_key_over_ninety_nine_characters_decodes_to_its_name() {
        let spelling = [
            "AVeryLongStructureNameNumberOneForTheKey",
            "AVeryLongStructureNameNumberTwoForTheKey",
            "AVeryLongStructureNameNumberThreeForKey",
        ]
        .join("#");
        assert!(spelling.len() >= 100);
        let key = Data::mangle_free_overload(&spelling, "pick");
        assert_eq!(def_named(&key), "pick");
        let parts = Data::split_key(&key).expect("a minted key decodes");
        assert_eq!(parts.kind, KeyKind::FreeOverload);
        assert_eq!(parts.spelling, spelling);
        assert_eq!(parts.rest, "pick");
        let method = Data::mangle_method(&spelling, "go_far");
        assert_eq!(def_named(&method), "go_far");
    }

    /// The short forms, a spelling that holds the separator, and the shapes that are no
    /// length-counted key at all.
    #[test]
    fn every_key_form_decodes_through_one_reader() {
        assert_eq!(def_named("t_4text_starts_with"), "starts_with");
        assert_eq!(def_named("t_11main_vector_len"), "len");
        assert_eq!(def_named("f_10Rock#Paper_beat"), "beat");
        assert_eq!(def_named("n_plain"), "plain");
        assert!(Data::split_key("n_plain").is_none());
        assert!(Data::split_key("t_x_nolen").is_none());
        assert!(Data::split_key("t_9short_x").is_none());
        assert!(Data::split_key("t_4textXlen").is_none());
    }

    /// The encoder refuses the one spelling the decoder cannot read back.
    #[test]
    #[should_panic(expected = "may not begin with a digit")]
    fn a_spelling_that_begins_with_a_digit_is_refused_at_the_encoder() {
        let _ = Data::mangle_method("9lives", "x");
    }
}

#[cfg(test)]
mod def_index_tests {
    use super::{DefIndex, STD_SOURCE};

    /// The current source wins over the stdlib, the stdlib answers a name the source does
    /// not bind, a stdlib-source ask never falls back, and an unbound name is `None`.
    #[test]
    fn a_lookup_prefers_the_source_and_falls_back_to_the_stdlib() {
        let mut index = DefIndex::default();
        index.insert("only_std", STD_SOURCE, 1);
        index.insert("both", STD_SOURCE, 2);
        index.insert("both", 3, 4);
        index.insert("only_own", 3, 5);
        assert_eq!(index.get_or_std("both", 3), Some(4));
        assert_eq!(index.get_or_std("both", STD_SOURCE), Some(2));
        assert_eq!(index.get_or_std("only_std", 3), Some(1));
        assert_eq!(index.get_or_std("only_own", 3), Some(5));
        assert_eq!(index.get_or_std("only_own", STD_SOURCE), None);
        assert_eq!(index.get_or_std("only_own", 7), None);
        assert_eq!(index.get_or_std("unbound", 3), None);
        assert_eq!(index.get("both", 3), Some(4));
        assert_eq!(index.get("only_std", 3), None);
        assert!(index.contains_name("only_std"));
        assert!(!index.contains_name("unbound"));
    }

    /// `insert` replaces and answers what it replaced; `insert_if_absent` keeps the sitting
    /// binding; `remove` takes one source's binding and the name itself goes with the last.
    #[test]
    fn insert_replace_and_remove_follow_the_map_they_replaced() {
        let mut index = DefIndex::default();
        assert_eq!(index.insert("n", 1, 10), None);
        assert_eq!(index.insert("n", 2, 20), None);
        assert_eq!(index.insert("n", 1, 11), Some(10));
        index.insert_if_absent("n", 2, 99);
        assert_eq!(index.get("n", 2), Some(20));
        let mut all: Vec<(String, u16, u32)> = index
            .iter()
            .map(|(n, s, d)| (n.to_string(), s, d))
            .collect();
        all.sort();
        assert_eq!(
            all,
            vec![("n".to_string(), 1, 11), ("n".to_string(), 2, 20)]
        );
        assert_eq!(index.remove("n", 1), Some(11));
        assert_eq!(
            index.get("n", 2),
            Some(20),
            "the other source's binding stays"
        );
        assert_eq!(index.remove("n", 1), None);
        assert_eq!(index.remove("n", 2), Some(20));
        assert!(
            !index.contains_name("n"),
            "the name leaves with its last binding"
        );
        assert_eq!(index.remove("n", 2), None);
    }

    /// The memo is keyed by the asked name's address, so the two ways it could answer
    /// stale are: the index changed under it, and the memory at that address now holds
    /// another name.  Both must miss.
    #[test]
    fn a_remembered_answer_never_outlives_the_index_or_the_bytes_it_was_read_from() {
        let mut index = DefIndex::default();
        index.insert("alpha", STD_SOURCE, 1);
        let name: &'static str = "alpha";
        assert_eq!(index.get_or_std(name, 5), Some(1));
        assert_eq!(
            index.get_or_std(name, 5),
            Some(1),
            "the memo answers the repeat"
        );
        index.insert("alpha", 5, 2);
        assert_eq!(
            index.get_or_std(name, 5),
            Some(2),
            "an insert invalidates the memo"
        );
        index.remove("alpha", 5);
        assert_eq!(index.get_or_std(name, 5), Some(1));
        index.clear();
        assert_eq!(
            index.get_or_std(name, 5),
            None,
            "a clear invalidates the memo"
        );

        // The same heap buffer, rewritten in place: the address and length repeat, the
        // name does not.
        index.insert("aaaa", STD_SOURCE, 7);
        index.insert("bbbb", STD_SOURCE, 8);
        let mut buffer = String::from("aaaa");
        assert_eq!(index.get_or_std(&buffer, 5), Some(7));
        buffer.clear();
        buffer.push_str("bbbb");
        assert_eq!(index.get_or_std(&buffer, 5), Some(8));
        // A longer name than a slot holds is looked up every time and still answers.
        let long = "x".repeat(super::REMEMBERED_NAME + 1);
        index.insert(&long, STD_SOURCE, 9);
        assert_eq!(index.get_or_std(&long, 5), Some(9));
        assert_eq!(index.get_or_std(&long, 5), Some(9));
    }
}

#[cfg(test)]
mod children_index_tests {
    use super::*;

    fn data_with(n: u32) -> Data {
        let mut data = Data::new();
        let pos = Position {
            file: "t.loft".into(),
            line: 1,
            pos: 1,
        };
        for i in 0..n {
            data.add_def(&format!("d{i}"), &pos, DefType::EnumValue);
        }
        data
    }

    fn scan(data: &Data, parent: u32) -> Vec<u32> {
        (0..data.definitions.len() as u32)
            .filter(|&i| data.def(i).parent == parent)
            .collect()
    }

    /// The child links answer exactly what the table scan they replaced answered — in
    /// ascending order, whatever order the parents were set in, after a re-parenting, and
    /// after a rebuild from the `parent` fields alone.
    #[test]
    fn children_of_matches_the_scan_in_every_order() {
        let mut data = data_with(12);
        for (child, parent) in [(7, 0), (3, 0), (11, 0), (5, 1), (4, 1), (9, 0), (2, 1)] {
            data.set_parent(child, parent);
        }
        for p in [0, 1, 2] {
            assert_eq!(
                data.children_of(p).collect::<Vec<_>>(),
                scan(&data, p),
                "parent {p}"
            );
        }
        assert_eq!(data.children_of(0).collect::<Vec<_>>(), vec![3, 7, 9, 11]);
        // Re-parent a middle child, then the first, then to nowhere.
        data.set_parent(7, 1);
        data.set_parent(3, 1);
        data.set_parent(2, u32::MAX);
        for p in [0, 1] {
            assert_eq!(
                data.children_of(p).collect::<Vec<_>>(),
                scan(&data, p),
                "parent {p}"
            );
        }
        assert_eq!(data.children_of(1).collect::<Vec<_>>(), vec![3, 4, 5, 7]);
        // The rebuild derives the same lists from the fields alone.
        let before: Vec<Vec<u32>> = (0..12).map(|p| data.children_of(p).collect()).collect();
        data.rebuild_children();
        let after: Vec<Vec<u32>> = (0..12).map(|p| data.children_of(p).collect()).collect();
        assert_eq!(before, after);
        assert!(data.children_of(u32::MAX).next().is_none());
    }
}

#[cfg(test)]
mod package_tests {
    use super::Data;
    use crate::file_access as fa;

    /// `@FR-F-Package` — `#package` reaches the files of its own directory and of the one
    /// directly above, and only from the file that says it; the place is the canonical one,
    /// whatever the spelling.
    #[test]
    fn package_reaches_its_directory_and_the_one_above() {
        let root = std::env::temp_dir().join(format!("loft_package_{}", std::process::id()));
        let _ = fa::remove_dir_all(&root);
        for dir in ["top/dir/sub", "top/other"] {
            fa::create_dir_all(root.join(dir)).unwrap();
        }
        for file in [
            "top/dir/a.loft",
            "top/dir/b.loft",
            "top/dir/sub/c.loft",
            "top/p.loft",
            "top/other/a.loft",
            "g.loft",
        ] {
            fa::write(root.join(file), b"").unwrap();
        }
        let path = |f: &str| root.join(f).to_string_lossy().into_owned();
        let a = path("top/dir/a.loft");
        let mut data = Data::new();
        assert!(
            !data.shares_internals(&a, &path("top/dir/b.loft")),
            "no directive: file-local"
        );
        data.note_package_file(&a);
        let cells = [
            ("top/dir/b.loft", true, "a file of the same directory"),
            (
                "top/p.loft",
                true,
                "a file of the directory above: the composer",
            ),
            ("g.loft", false, "two directories up"),
            ("top/dir/sub/c.loft", false, "a subdirectory: never down"),
            (
                "top/other/a.loft",
                false,
                "a sibling directory, a file of the same name",
            ),
            (
                "top/dir/a.loft",
                false,
                "the file itself: its own rule covers it",
            ),
        ];
        for (user, shared, what) in cells {
            assert_eq!(data.shares_internals(&a, &path(user)), shared, "{what}");
        }
        assert!(
            !data.shares_internals(&path("top/dir/b.loft"), &a),
            "only the declaring file's directive counts"
        );
        // Other spellings of the same places.
        let dotted = root
            .join("top/dir/../dir/b.loft")
            .to_string_lossy()
            .into_owned();
        assert!(
            data.shares_internals(&a, &dotted),
            "`..` names the same directory"
        );
        let dotted_up = root
            .join("top/other/../p.loft")
            .to_string_lossy()
            .into_owned();
        assert!(
            data.shares_internals(&a, &dotted_up),
            "`..` names the same parent"
        );
        // A link the OS refuses to make (Windows without the symlink privilege) has no cell.
        if fa::symlink(root.join("top/dir"), root.join("top/link")).is_ok() {
            assert!(
                data.shares_internals(&path("top/link/a.loft"), &path("top/dir/b.loft")),
                "a symlinked directory is the directory it names"
            );
        }
        let _ = fa::remove_dir_all(&root);
    }

    /// `@FR-F-Package` (S0.3c) — a file anywhere inside a package's `tests/` reads `#package`
    /// sharing as if it sat in the `src/` beside it; a helper in `tests/` still shares with
    /// the tests beside it, and nothing outside the package gains.
    #[test]
    fn package_tests_read_as_their_src() {
        let root = std::env::temp_dir().join(format!("loft_package_tests_{}", std::process::id()));
        let _ = fa::remove_dir_all(&root);
        for dir in [
            "pkg/src/interp",
            "pkg/src/tests",
            "pkg/tests/sub",
            "other/tests",
        ] {
            fa::create_dir_all(root.join(dir)).unwrap();
        }
        for file in [
            "pkg/src/a.loft",
            "pkg/src/interp/x.loft",
            "pkg/src/tests/t.loft",
            "pkg/tests/t.loft",
            "pkg/tests/helper.loft",
            "pkg/tests/sub/t.loft",
            "other/tests/t.loft",
        ] {
            fa::write(root.join(file), b"").unwrap();
        }
        let path = |f: &str| root.join(f).to_string_lossy().into_owned();
        let mut data = Data::new();
        for shared in [
            "pkg/src/a.loft",
            "pkg/src/interp/x.loft",
            "pkg/tests/helper.loft",
        ] {
            data.note_package_file(&path(shared));
        }
        let cells = [
            (
                "pkg/src/a.loft",
                "pkg/tests/t.loft",
                true,
                "a test reads its src",
            ),
            (
                "pkg/src/a.loft",
                "pkg/tests/sub/t.loft",
                true,
                "and so does the tests subtree",
            ),
            (
                "pkg/src/interp/x.loft",
                "pkg/tests/t.loft",
                true,
                "one up from src/interp is src",
            ),
            (
                "pkg/src/a.loft",
                "pkg/src/tests/t.loft",
                false,
                "a tests INSIDE src is below src",
            ),
            (
                "pkg/src/a.loft",
                "other/tests/t.loft",
                false,
                "another package's tests",
            ),
            (
                "pkg/tests/helper.loft",
                "pkg/tests/t.loft",
                true,
                "a test helper shares with tests",
            ),
        ];
        for (owner, user, shared, what) in cells {
            assert_eq!(
                data.shares_internals(&path(owner), &path(user)),
                shared,
                "{what}"
            );
        }
        let mut plain = Data::new();
        plain.note_package_file(&path("pkg/src/interp/x.loft"));
        assert!(
            !plain.shares_internals(&path("pkg/src/a.loft"), &path("pkg/tests/t.loft")),
            "without #package a test reads only pub"
        );
        let _ = fa::remove_dir_all(&root);
    }

    /// A source with no place on disk compares as written.
    #[test]
    fn package_compares_an_in_memory_source_as_written() {
        let mut data = Data::new();
        data.note_package_file("mem/a.loft");
        assert!(data.shares_internals("mem/a.loft", "mem/b.loft"));
        assert!(!data.shares_internals("mem/a.loft", "elsewhere/b.loft"));
    }
}

/// The present arm of a tagged nullable slot's read — `Parser::nullable_pick`'s
/// `if tag(slot) != 0 { slot.payload } else { OpNullRefSentinel() }` — or `None` for any
/// other `if`.
///
/// Recognised by what the builder BUILDS: the absent arm is the sentinel, the present arm a
/// field read of a slot, and the condition the discriminant test of that SAME slot.  A
/// user's `if` with a sentinel arm is not a projection (see `use_analysis::variant_check_subject`).
pub(crate) fn tag_read_payload<'a>(
    data: &Data,
    cond: &Value,
    then_arm: &'a Value,
    else_arm: &Value,
) -> Option<&'a Value> {
    fn call<'v>(data: &Data, v: &'v Value, op: &str) -> Option<&'v [Value]> {
        match v.unspan() {
            Value::Call(d, args) if data.def(*d).name() == op => Some(args),
            _ => None,
        }
    }
    let is_zero = |v: &Value| matches!(v.unspan(), Value::Int(0));
    if !call(data, else_arm, "OpNullRefSentinel").is_some_and(<[Value]>::is_empty) {
        return None;
    }
    // A payload with a home of its own (`@FR-H-Removed`) is read through its child record.
    let field = call(data, then_arm, "OpRefFromChildRec")
        .and_then(<[Value]>::first)
        .unwrap_or(then_arm);
    let slot = call(data, field, "OpGetField")?.first()?;
    let [absent] = call(data, cond, "OpNot")? else {
        return None;
    };
    let [as_int, zero] = call(data, absent, "OpEqInt")? else {
        return None;
    };
    let [disc] = call(data, as_int, "OpConvIntFromEnum")? else {
        return None;
    };
    let [tag_slot, at] = call(data, disc, "OpGetEnum")? else {
        return None;
    };
    (is_zero(zero) && is_zero(at) && tag_slot.unspan() == slot.unspan()).then_some(then_arm)
}

/// The `LOFT_TIMEOUT` breadcrumb for a compiler pass at definition `d_nr`: its source name
/// (`original_name`, else `name`) and where it is declared.  The lookup lives here so the
/// timeout module, a runtime one, names no compiler data.
#[inline]
pub fn checkpoint_def(phase: &'static str, data: &Data, d_nr: u32) {
    if !crate::timeout::armed() {
        return;
    }
    let def = data.def(d_nr);
    let pos = def.position();
    let orig = def.original_name();
    let name = if orig.is_empty() {
        def.name()
    } else {
        orig.as_str()
    };
    crate::timeout::checkpoint_named(phase, name, pos.file.as_str(), pos.line);
}
