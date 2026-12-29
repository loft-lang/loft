// Copyright (c) 2022 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I62 — IR data model, what a type borrows

//! [`Deps`]: the variables or parameters a value's type says it borrows from, and in which
//! numbering; with the two other small facts a [`Type`] carries, [`ConstParams`] and
//! [`CursorKeeps`].

use super::Type;
use std::fmt::Debug;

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
                Type::Vector(
                    Box::new(Type::Integer(crate::data::IntegerSpec::signed32())),
                    d(),
                ),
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
