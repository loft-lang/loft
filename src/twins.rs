// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I62 — IR data model (Value/Type/Data)

//! `@FR-Fact-Twin` — one twin key `(of, assume)` and one [`Twins`] registry across IR-materialised
//! variants and backend-emitted writer twins (`@PLN211` D-fact-3).
//!
//! A writer twin ([`TwinBody::Writer`]) re-emits `of`'s IR with `assume` seeded into its facts and
//! never becomes a [`crate::data::Definition`]; an IR twin ([`TwinBody::Ir`]) is a definition in
//! `Data` whose body differs from `of`'s (`_tuple`, `_in`, `__given_`, `@st`), with its origin
//! recorded in the same registry so sandbox admission, traces and profiles map every copy back to
//! the author's function.

use crate::fxhash::FxHashMap as HashMap;

/// One assumption a specialised twin is built on (`@FR-Fact-Twin`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Assumption {
    /// `@FR-R-DecodeView` (`__dv`): decoded values in the region carry frame spans.
    DecodeView,
    /// A `&` parameter at attribute position `p` handed a store place (`_pl<mask>`).
    Place(u16),
    /// `@FR-R-Inputs` (`__inv`): caller-held vector headers and record scalars passed in.
    Inputs,
    /// `@FR-R-HandOver` (`__nk`): body emitted without its suffix-keep statement.
    NoKeep,
    /// `@FR-R-Apart` instance 4 (`__apr`): apart parameter passed as its field buffers.
    Apart,
    /// `@FR-R-Apart` instance 2 (`__apv`): value-answered record of fixed float vectors.
    ApartValue,
    /// `@FR-R-Header`'s kept-growth clause (`__kh`): vector header passed by pointer.
    Kept,
    /// `@FR-R-NonSentinelParam` (`__nn<hex>`): parameter `p` proven non-sentinel at the call.
    NonSentinel(u16),
    /// `@FR-R-AppendTwin` (`__ap`): return buffer is the caller's destination vector.
    AppendBuf,
    /// `@FR-R-Destination` (`__d`): return buffer is the caller's fresh element at byte offset.
    Destination(u32),
    /// `@FR-R-Version` (`__vf`): leaf's fast body with loop-decided preconditions taken.
    Fast,
    /// `@FR-R-RangedCall` (`__rg`): integer parameters seeded within `[-L, L]`.
    Interval,
    /// `@FR-R-ValueRecord` (`_tuple`): IR tuple-return variant of a small-record function.
    TupleReturn,
    /// `@FR-R-Escape` (`_in`): internal copy of a `pub` function so loft calls take rewrites.
    InternalEscape,
    /// `@FR-R-PureReuse` (`__given_<f>`): wrapper variant handed `f`'s vector as a parameter.
    SharedCall(u32),
    /// `@F21` (`@st<mask>`): `&text` parameter(s) in `mask` bound to store slots.
    StoreText(u64),
    /// `@PLN239` P4 S4 (`@mv<mask>`): the by-value heap parameters in `mask` are MOVED in —
    /// the callee owns their stores and frees each on every exit that does not answer it.
    Moved(u64),
    /// `@PLN236` C13 step 2 (`@ix<p>_<n>`): the element parameter `p` arrives as its index
    /// into another parameter, and the body reads the element there again after each growth.
    ByIndex(u16),
    /// `@PLN239` P4 S5 (`@cp<mask>`): the record parameters in `mask` are never answered as
    /// themselves — each exit that answered one answers a copy of it in the return buffer.
    Copied(u64),
    /// `@PLN236` C13 step 4 (`@wf<p>`, `@wfk<p>`): the vector parameter `p` is the vector a
    /// caller walks, and the walk's index and cursor (and its keep and own flag) arrive by `&`
    /// after the parameters: the body's removal from `p` moves them as the walk's own would.
    WalkFollowed(u16),
    /// `@FR-E-Place` (`@pf_<p>…`): the parameter `p` holds a list a caller's written place lies
    /// in, and the place's indices arrive by `&` after the parameters: each move the body makes
    /// of such a list moves them with it.
    PlaceFollowed(u16),
    /// `@FR-C-Arms` (`__arm_<n>`): the body of the `n`th arm of the function's `parallel` blocks.
    Arm(u16),
    /// `@FR-R-LentAnswer` (`@ln<mask>`): an exit that copied a place inside a parameter in
    /// `mask` into the return buffer answers that place.
    Lent(u64),
    /// `@FR-R-LentAnswer` (`@lp<mask>`): the lists the body answers hold links to parts of the
    /// parameters in `mask` in place of copies of them.
    LentParts(u64),
    /// Generic compiler-made IR variant (`Data::add_variant_fn`), tagged by reason.
    Variant(&'static str),
}

/// Canonical sorted, duplicate-free set of [`Assumption`]s.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Assumptions(Vec<Assumption>);

impl Assumptions {
    #[must_use]
    pub fn empty() -> Self {
        Self(Vec::new())
    }

    #[must_use]
    pub fn one(a: Assumption) -> Self {
        Self(vec![a])
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn insert(&mut self, a: Assumption) {
        if let Err(pos) = self.0.binary_search(&a) {
            self.0.insert(pos, a);
        }
    }

    #[must_use]
    pub fn has(&self, a: Assumption) -> bool {
        self.0.binary_search(&a).is_ok()
    }

    #[must_use]
    pub fn with(&self, a: Assumption) -> Self {
        let mut next = self.clone();
        next.insert(a);
        next
    }

    #[must_use]
    pub fn without(&self, a: Assumption) -> Self {
        let mut next = self.clone();
        if let Ok(pos) = next.0.binary_search(&a) {
            next.0.remove(pos);
        }
        next
    }

    #[must_use]
    pub fn as_slice(&self) -> &[Assumption] {
        &self.0
    }

    /// Is parameter `p` assumed to arrive as a store place (`Assumption::Place`)?
    #[must_use]
    pub fn has_place(&self, p: usize) -> bool {
        u16::try_from(p).is_ok_and(|idx| self.has(Assumption::Place(idx)))
    }

    /// The low-64-bit place mask of [`Assumption::Place`] entries.
    #[must_use]
    pub fn place_mask(&self) -> u64 {
        let mut mask = 0u64;
        for a in &self.0 {
            if let Assumption::Place(p) = *a
                && p < 64
            {
                mask |= 1u64 << p;
            }
        }
        mask
    }

    /// Every parameter index carried as [`Assumption::NonSentinel`], in ascending order.
    #[must_use]
    pub fn non_sentinel_params(&self) -> Vec<u16> {
        self.0
            .iter()
            .filter_map(|a| match *a {
                Assumption::NonSentinel(p) => Some(p),
                _ => None,
            })
            .collect()
    }
}

/// `@FR-Fact-Twin` — a twin's identity: origin function `of` and sorted `assume` set.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TwinKey {
    pub of: u32,
    pub assume: Assumptions,
}

impl TwinKey {
    #[must_use]
    pub fn plain(of: u32) -> Self {
        Self {
            of,
            assume: Assumptions::empty(),
        }
    }

    #[must_use]
    pub fn one(of: u32, a: Assumption) -> Self {
        Self {
            of,
            assume: Assumptions::one(a),
        }
    }

    /// Seed a key for `of` from a low-64-bit `&`-parameter place mask.
    #[must_use]
    pub fn from_places(of: u32, mut places: u64) -> Self {
        let mut assume = Assumptions::empty();
        while places != 0 {
            let p = places.trailing_zeros() as u16;
            assume.insert(Assumption::Place(p));
            places &= places - 1;
        }
        Self { of, assume }
    }

    #[must_use]
    pub fn is_plain(&self) -> bool {
        self.assume.is_empty()
    }

    pub fn insert(&mut self, a: Assumption) {
        self.assume.insert(a);
    }

    #[must_use]
    pub fn has(&self, a: Assumption) -> bool {
        self.assume.has(a)
    }

    #[must_use]
    pub fn with(&self, a: Assumption) -> Self {
        Self {
            of: self.of,
            assume: self.assume.with(a),
        }
    }

    #[must_use]
    pub fn without(&self, a: Assumption) -> Self {
        Self {
            of: self.of,
            assume: self.assume.without(a),
        }
    }
}

/// How a registered twin is represented (`@FR-Fact-Twin`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TwinBody {
    /// Emitted by a backend writer from `of`'s IR with `assume` seeded; never a `Data` definition.
    Writer,
    /// Materialised in `Data` as definition `def_nr`.
    Ir(u32),
}

/// `@FR-Fact-Twin` — ordered twin registry and IR variant-to-origin map.
#[derive(Clone, Debug, Default)]
pub struct Twins {
    entries: Vec<(TwinKey, TwinBody)>,
    index: HashMap<TwinKey, usize>,
    ir_origin: HashMap<u32, u32>,
}

impl Twins {
    /// Register a backend writer twin if not yet present, preserving insertion order.
    pub fn request_writer(&mut self, key: TwinKey) -> usize {
        if let Some(&idx) = self.index.get(&key) {
            return idx;
        }
        let idx = self.entries.len();
        self.index.insert(key.clone(), idx);
        self.entries.push((key, TwinBody::Writer));
        idx
    }

    /// Register an IR-materialised twin `def_nr` copied from `of` under `assume`, chaining
    /// transitive copies back to the root author function.
    pub fn register_ir(&mut self, of: u32, assume: Assumptions, def_nr: u32) {
        let origin = self.origin_of(of);
        self.ir_origin.insert(def_nr, origin);
        let key = TwinKey { of: origin, assume };
        let idx = self.entries.len();
        self.index.entry(key.clone()).or_insert(idx);
        self.entries.push((key, TwinBody::Ir(def_nr)));
    }

    /// The root author definition `def_nr` was copied from, or `def_nr` itself.
    #[must_use]
    pub fn origin_of(&self, def_nr: u32) -> u32 {
        self.ir_origin.get(&def_nr).copied().unwrap_or(def_nr)
    }

    /// `@PLN239` P4 S5 — the parameters copy variant `def_nr` (`f@cp<mask>`) answers as a COPY
    /// of themselves, where its origin answered them as themselves; `0` for any other
    /// definition.  The variant's return names none of them, so a question about what a call
    /// may answer a copy of asks this beside the return's deps.
    #[must_use]
    pub fn copied_params(&self, def_nr: u32) -> u64 {
        self.entries
            .iter()
            .find_map(|(key, body)| match body {
                TwinBody::Ir(d) if *d == def_nr => key.assume.0.iter().find_map(|a| match a {
                    Assumption::Copied(mask) => Some(*mask),
                    _ => None,
                }),
                _ => None,
            })
            .unwrap_or(0)
    }

    /// Every `(variant_def_nr, origin_def_nr)` pair recorded for IR twins.
    pub fn ir_origins(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.ir_origin.iter().map(|(&v, &o)| (v, o))
    }

    /// Drop any IR twins at or above `keep` when `Data` truncates definitions.
    pub fn truncate_defs(&mut self, keep: u32) {
        self.ir_origin.retain(|&v, _| v < keep);
        self.entries.retain(|(k, b)| {
            k.of < keep
                && match *b {
                    TwinBody::Writer => true,
                    TwinBody::Ir(d) => d < keep,
                }
        });
        self.index.clear();
        for (i, (k, _)) in self.entries.iter().enumerate() {
            self.index.entry(k.clone()).or_insert(i);
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[must_use]
    pub fn get(&self, idx: usize) -> Option<&(TwinKey, TwinBody)> {
        self.entries.get(idx)
    }

    pub fn iter(&self) -> std::slice::Iter<'_, (TwinKey, TwinBody)> {
        self.entries.iter()
    }
}

impl<'a> IntoIterator for &'a Twins {
    type Item = &'a (TwinKey, TwinBody);
    type IntoIter = std::slice::Iter<'a, (TwinKey, TwinBody)>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::{Assumption, Assumptions, TwinBody, TwinKey, Twins};

    #[test]
    fn canonical_assumptions_order_independent() {
        let mut a = TwinKey::plain(7);
        a.insert(Assumption::Interval);
        a.insert(Assumption::Inputs);
        a.insert(Assumption::NonSentinel(25));
        a.insert(Assumption::Place(2));

        let mut b = TwinKey::from_places(7, 1 << 2);
        b.insert(Assumption::NonSentinel(25));
        b.insert(Assumption::Inputs);
        b.insert(Assumption::Interval);
        b.insert(Assumption::Inputs);

        assert_eq!(a, b);
        assert!(!a.has(Assumption::Destination(0)));
        assert_eq!(a.assume.non_sentinel_params(), vec![25]);
        assert_eq!(a.assume.place_mask(), 4);
    }

    #[test]
    fn registry_deduplicates_writer_and_chains_ir_origin() {
        let mut twins = Twins::default();
        let k1 = TwinKey::one(3, Assumption::Inputs);
        let k2 = k1.with(Assumption::Fast);
        assert_eq!(twins.request_writer(k1.clone()), 0);
        assert_eq!(twins.request_writer(k2), 1);
        assert_eq!(twins.request_writer(k1), 0);
        assert_eq!(twins.len(), 2);

        twins.register_ir(10, Assumptions::one(Assumption::InternalEscape), 20);
        twins.register_ir(20, Assumptions::one(Assumption::TupleReturn), 21);
        assert_eq!(twins.origin_of(10), 10);
        assert_eq!(twins.origin_of(20), 10);
        assert_eq!(twins.origin_of(21), 10);
        assert!(matches!(twins.get(3), Some((_, TwinBody::Ir(21)))));

        twins.truncate_defs(21);
        assert_eq!(twins.origin_of(20), 10);
        assert_eq!(twins.origin_of(21), 21);
    }
}
