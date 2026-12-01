// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! The pair relation (STORE_RECORDS.md § The pair relation): for two places one identity test
//! compares — two locals, or a closure record's capture slot and a local — the combinations of
//! what they name that occur TOGETHER on the paths reaching a point.
//!
//! The rest of the state keeps one set per place, so a join pairs any value of one place with
//! any value of the other: a loop pass that rebinds the captured local on one arm only
//! (`if c { w = mk(); }`) leaves "the slot names the older store" beside "`w` names the new
//! one" although only the other arm has both.  The identity test that decides the record's
//! give-back (`OpDistinctStore(OpGetDbRef(r, off), w)`) then has a DISTINCT arm on which the
//! cascade ends the store `w` still names.  Kept here, that arm holds only the combinations
//! that are distinct, and each place is narrowed to what they name.
//!
//! A missing entry is the product of the two places' values: no relation known.  The stored
//! combinations are read through each place's current values, so a narrowing needs no hook;
//! a REBIND forgets the entries it touches, which is what keeps a stored relation sound.

use super::{Pt, Pts, Run, SKey, State};
use crate::data::Value;
use std::collections::{BTreeMap, BTreeSet};

/// A place an identity test reads.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Place {
    Var(u16),
    /// Capture slot `off` of the record the local names.
    Slot(u16, i32),
}

/// One combination: the record a slot place is read from (`Pt::Null` for a local), what the
/// first place names, what the second names, and whether those two are known to be ONE store.
/// Two equal keys of the older generation may be two stores (it stands for every earlier
/// one); two equal keys of anything else are one.
pub(super) type Combo = (Pt, Pt, Pt, bool);

/// Per tracked pair of places (a slot place always first), the combinations that occur.
pub(super) type Rel = BTreeMap<(Place, Place), BTreeSet<Combo>>;

/// `LOFT_RECORDS_NO_PAIRS=1`: no relation is kept, every pair of places reads as the product
/// of their values (the bisect switch).
fn pairs_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_PAIRS").is_some())
}

/// `LOFT_RECORDS_NO_CLOSURE_PLACE=1`: a fn-ref's closure (`OpFnRefClosure(f)`) is no place, so
/// a test of it against a local keeps no pair (the bisect switch).
fn closure_place_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_CLOSURE_PLACE").is_some())
}

/// `LOFT_RECORDS_NO_COPY_PAIRS=1`: a copy of a compared local keeps no pair of its own source
/// (`Run::copy_pairs`; the bisect switch).
fn copy_pairs_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_COPY_PAIRS").is_some())
}

fn involves(p: Place, v: u16) -> bool {
    match p {
        Place::Var(x) | Place::Slot(x, _) => x == v,
    }
}

/// Two equal values that are certainly one store: a key of the current generation, null or a
/// parameter's store (`same` says so for an older generation).
fn exact(p: Pt) -> bool {
    !matches!(p, Pt::Unknown | Pt::Store(SKey { older: true, .. }))
}

/// A combination where the two may be different stores.
fn may_distinct(c: &Combo) -> bool {
    !(c.1 == c.2 && (c.3 || exact(c.1)))
}

/// A combination where the two may be one store: equal, unknown, or two the caller brought in
/// (two parameters may name one store, and a parameter may be null).
fn may_same(c: &Combo) -> bool {
    let outer = |p: Pt| matches!(p, Pt::Null | Pt::Param(_) | Pt::Slot(..));
    c.1 == c.2
        || matches!(c.1, Pt::Unknown)
        || matches!(c.2, Pt::Unknown)
        || (outer(c.1) && outer(c.2))
}

/// The values a place may have, each with the record it is read from.
fn values(st: &State, p: Place) -> BTreeSet<(Pt, Pt)> {
    match p {
        Place::Var(x) => Run::pts(st, x).into_iter().map(|q| (Pt::Null, q)).collect(),
        Place::Slot(r, off) => {
            let mut out = BTreeSet::new();
            for rec in Run::pts(st, r) {
                match rec {
                    // A slot nothing wrote yet holds null.
                    Pt::Store(k) => match st.slots.get(&k).and_then(|m| m.get(&off)) {
                        Some(h) if !h.pts.is_empty() => {
                            out.extend(h.pts.iter().map(|q| (rec, *q)));
                        }
                        _ => {
                            out.insert((rec, Pt::Null));
                        }
                    },
                    Pt::Null => {
                        out.insert((Pt::Null, Pt::Null));
                    }
                    other => {
                        out.insert((other, Pt::Unknown));
                    }
                }
            }
            out
        }
    }
}

fn product(st: &State, key: (Place, Place)) -> BTreeSet<Combo> {
    let second = values(st, key.1);
    let mut out = BTreeSet::new();
    for (rec, a) in values(st, key.0) {
        for (_, b) in &second {
            out.insert((rec, a, *b, false));
        }
    }
    out
}

/// The combinations of `key` on this state: the stored ones a place's current values still
/// admit (a narrowing since needs no hook), else the product.  An entry no current value
/// admits is stale, and reads as the product as well.  A slot's null is admitted while its
/// record is: a join of a nulled slot with a held one keeps only the held stores
/// (`join_slots`), which the relation, written where the null was, does not lose.
pub(super) fn rel_get(st: &State, key: (Place, Place)) -> BTreeSet<Combo> {
    let Some(stored) = st.rel.get(&key) else {
        return product(st, key);
    };
    let first = values(st, key.0);
    let second: BTreeSet<Pt> = values(st, key.1).into_iter().map(|(_, b)| b).collect();
    let slot_null = |c: &Combo| {
        matches!(key.0, Place::Slot(..)) && c.1 == Pt::Null && first.iter().any(|(r, _)| *r == c.0)
    };
    let kept: BTreeSet<Combo> = stored
        .iter()
        .filter(|c| (first.contains(&(c.0, c.1)) || slot_null(c)) && second.contains(&c.2))
        .copied()
        .collect();
    if kept.is_empty() {
        return product(st, key);
    }
    kept
}

/// A rebind of `v`: every pair it takes part in, as a local or as a slot's record, is unknown.
pub(super) fn forget_var(st: &mut State, v: u16) {
    if !st.rel.is_empty() {
        st.rel
            .retain(|(p, q), _| !involves(*p, v) && !involves(*q, v));
    }
}

/// The stores a record holds changed by a route the relation does not follow (a record
/// copied over, one that leaves, a store re-minted in place): every pair naming `k` is unknown.
pub(super) fn forget_store(st: &mut State, k: SKey) {
    let p = Pt::Store(k);
    st.rel
        .retain(|_, cs| !cs.iter().any(|c| c.0 == p || c.1 == p || c.2 == p));
}

/// Site `cur`'s store becomes the older generation `old` (`demote`): the combinations follow.
/// Two places that both named the current store name ONE store of the older generation.
pub(super) fn rename(st: &mut State, cur: SKey, old: SKey) {
    let (c, o) = (Pt::Store(cur), Pt::Store(old));
    let map = |p: Pt| if p == c { o } else { p };
    for cs in st.rel.values_mut() {
        if !cs.iter().any(|x| x.0 == c || x.1 == c || x.2 == c) {
            continue;
        }
        *cs = cs
            .iter()
            .map(|&(r, a, b, s)| {
                let same = (a == b && s) || (a == c && b == c);
                (map(r), map(a), map(b), same)
            })
            .collect();
    }
}

/// The relation at a join: each side's combinations, the product where a side keeps none.
pub(super) fn join_rel(a: &State, b: &State) -> Rel {
    let keys: BTreeSet<(Place, Place)> = a.rel.keys().chain(b.rel.keys()).copied().collect();
    let mut out = Rel::new();
    for key in keys {
        let mut cs = rel_get(a, key);
        cs.extend(rel_get(b, key));
        out.insert(key, cs);
    }
    out
}

impl Run<'_> {
    /// The place an identity test's operand reads: a local, or a constant slot of a local's
    /// record (`OpGetDbRef(r, 12i32)`).
    pub(super) fn place_of(&self, v: &Value) -> Option<Place> {
        match v.unspan() {
            Value::Var(x) => Some(Place::Var(*x)),
            Value::Call(g, ga) if *g == self.ops.fnref_closure && !closure_place_off() => {
                match ga.first().map(Value::unspan) {
                    Some(Value::Var(f)) => Some(Place::Var(*f)),
                    _ => None,
                }
            }
            Value::Call(g, ga) if *g == self.ops.get_dbref => {
                match (ga.first().map(Value::unspan), Self::const_offset(ga.get(1))) {
                    (Some(Value::Var(r)), Some(off)) => Some(Place::Slot(*r, off)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The pairs this function's identity tests compare, a slot place first: the only pairs
    /// the relation keeps.
    pub(super) fn pair_places(&self, body: &Value) -> BTreeSet<(Place, Place)> {
        let mut out = BTreeSet::new();
        if pairs_off() {
            return out;
        }
        // `OpSetDbRef(r, off, u)`: the local a slot is written from, paired with that slot
        // where a test compares the slot (the owner witness `__own_x` an owner slot takes).
        let mut written: Vec<(Place, Place)> = Vec::new();
        body.walk(&mut |n| {
            if let Value::Call(op, args) = n
                && *op == self.ops.set_dbref
                && let (Some(Value::Var(r)), Some(off), Some(Value::Var(u))) = (
                    args.first().map(Value::unspan),
                    Self::const_offset(args.get(1)),
                    args.get(2).map(Value::unspan),
                )
            {
                written.push((Place::Slot(*r, off), Place::Var(*u)));
            }
        });
        body.walk(&mut |n| {
            if let Value::Call(op, args) = n
                && *op == self.ops.distinct
                && let (Some(p), Some(q)) = (
                    args.first().and_then(|a| self.place_of(a)),
                    args.get(1).and_then(|a| self.place_of(a)),
                )
                && p != q
            {
                match (p, q) {
                    (Place::Slot(..), Place::Slot(..)) => {}
                    (Place::Var(_), Place::Slot(..)) => {
                        out.insert((q, p));
                    }
                    _ => {
                        out.insert((p, q));
                    }
                }
            }
        });
        let compared: BTreeSet<Place> = out.iter().map(|(p, _)| *p).collect();
        for pair in written {
            if compared.contains(&pair.0) {
                out.insert(pair);
            }
        }
        if !copy_pairs_off() {
            self.copy_pairs(body, &mut out);
        }
        out
    }

    /// A pair of locals `(x, y)` a test compares, where `x` is written as a copy of `u`
    /// (`x = u`, `x = OpRefAlias(u)`): `(u, y)` is kept too, so the copy carries what `u`
    /// names beside `y` (`pairs_bound` reads it there).  The hand-over compares the displaced
    /// fn-ref `__fkeep_N = first` with the kept view `__kept_N = ___clos_1`, a copy written
    /// under a test of `first` against `___clos_1`: only these derived pairs tie the two.
    fn copy_pairs(&self, body: &Value, out: &mut BTreeSet<(Place, Place)>) {
        let mut copies: BTreeSet<(u16, u16)> = BTreeSet::new();
        body.walk(&mut |n| {
            if let Value::Set(x, val) = n {
                let src = match val.unspan() {
                    Value::Var(u) => Some(*u),
                    Value::Call(d, args)
                        if (*d as usize) < self.data.definitions.len()
                            && self.data.def(*d).name() == "OpRefAlias" =>
                    {
                        Self::first_var(args, 0)
                    }
                    _ => None,
                };
                if let Some(u) = src.filter(|u| u != x) {
                    copies.insert((*x, u));
                }
            }
        });
        loop {
            let mut add = Vec::new();
            for &(p, q) in out.iter() {
                let (Place::Var(a), Place::Var(b)) = (p, q) else {
                    continue;
                };
                for &(x, u) in &copies {
                    if a == x && u != b {
                        add.push((Place::Var(u), q));
                    }
                    if b == x && u != a {
                        add.push((p, Place::Var(u)));
                    }
                }
            }
            let before = out.len();
            out.extend(add);
            if out.len() == before {
                break;
            }
        }
    }

    /// The combinations of `(from, other)` read with `from` first, where the relation can
    /// say: `None` where it is kept the other way round across a slot place.
    fn oriented(&self, st: &State, from: Place, other: Place) -> Option<BTreeSet<Combo>> {
        if self.pairs.contains(&(from, other)) || st.rel.contains_key(&(from, other)) {
            return Some(rel_get(st, (from, other)));
        }
        if let (Place::Var(_), Place::Var(_)) = (from, other)
            && (self.pairs.contains(&(other, from)) || st.rel.contains_key(&(other, from)))
        {
            return Some(
                rel_get(st, (other, from))
                    .into_iter()
                    .map(|(r, a, b, s)| (r, b, a, s))
                    .collect(),
            );
        }
        None
    }

    /// `x` was just bound to `val`.  A plain copy of a place — a local (`x = u`,
    /// `x = OpRefAlias(u)`) or a record's slot (`x = OpGetDbRef(r, off)`, a give-back) — names
    /// what that place does on every path: each pair of `x` takes the place's combinations, and
    /// a pair of `x` with the place itself is the identity.  `bind` already forgot the old ones.
    /// Answers a local the slot read names ONE store with on every path, by its pair: `x` is
    /// then a copy of that local, as `x = OpRefAlias(q)` would be.
    pub(super) fn pairs_bound(&self, st: &mut State, x: u16, val: &Value) -> Option<u16> {
        if self.pairs.is_empty() {
            return None;
        }
        let src = match val.unspan() {
            Value::Call(d, args)
                if (*d as usize) < self.data.definitions.len()
                    && self.data.def(*d).name() == "OpRefAlias" =>
            {
                Self::first_var(args, 0).map(Place::Var)
            }
            v => self.place_of(v),
        };
        let src = src.filter(|p| *p != Place::Var(x) && !involves(*p, x))?;
        if let Place::Slot(..) = src {
            return self.pairs_bound_from_slot(st, x, src);
        }
        let Place::Var(u) = src else {
            return None;
        };
        let mine: Vec<(Place, Place)> = self
            .pairs
            .iter()
            .filter(|(p, q)| *p == Place::Var(x) || *q == Place::Var(x))
            .copied()
            .collect();
        for key in mine {
            let x_first = key.0 == Place::Var(x);
            let other = if x_first { key.1 } else { key.0 };
            let combos: Option<BTreeSet<Combo>> = if other == Place::Var(u) {
                Some(
                    Self::pts(st, x)
                        .into_iter()
                        .map(|b| (Pt::Null, b, b, true))
                        .collect(),
                )
            } else if x_first {
                self.oriented(st, Place::Var(u), other)
            } else {
                // `other` first: a slot place, or a local the test names first.
                self.oriented(st, other, Place::Var(u))
            };
            if let Some(cs) = combos {
                st.rel.insert(key, cs);
            }
        }
        None
    }

    /// `x = OpGetDbRef(r, off)`: each pair of `x` with a local `q` takes the slot's
    /// combinations with `q`; answers a `q` they show naming ONE store with `x` on every path.
    fn pairs_bound_from_slot(&self, st: &mut State, x: u16, slot: Place) -> Option<u16> {
        let mut twin = None;
        let mine: Vec<(Place, Place)> = self
            .pairs
            .iter()
            .filter(|(p, q)| *p == Place::Var(x) || *q == Place::Var(x))
            .copied()
            .collect();
        for key in mine {
            let x_first = key.0 == Place::Var(x);
            let other = if x_first { key.1 } else { key.0 };
            let Place::Var(q) = other else {
                continue;
            };
            let Some(cs) = self.oriented(st, slot, other) else {
                continue;
            };
            let cs: BTreeSet<Combo> = cs
                .into_iter()
                .map(|(_, a, b, s)| {
                    if x_first {
                        (Pt::Null, a, b, s)
                    } else {
                        (Pt::Null, b, a, s)
                    }
                })
                .collect();
            if !cs.is_empty() && cs.iter().all(|c| c.1 == c.2 && (c.3 || exact(c.1))) {
                twin = Some(q);
            }
            st.rel.insert(key, cs);
        }
        twin
    }

    /// `OpSetDbRef(r, off, val)`.  On each path `r` names one record, so each combination
    /// takes the written value in its own record's slot: null (`null`), the local `u` itself,
    /// or what `u` names beside the pair's local, read off `u`'s own pair with it.  Any other
    /// value, or an unknown offset, leaves the slot's pairs unknown.
    pub(super) fn pairs_slot_written(
        &self,
        st: &mut State,
        r: u16,
        off: Option<i32>,
        src: Option<u16>,
        null: bool,
    ) {
        if self.pairs.is_empty() {
            return;
        }
        let hit =
            |pl: &Place| matches!(pl, Place::Slot(w, o) if *w == r && off.is_none_or(|x| x == *o));
        let mine: Vec<(Place, Place)> =
            self.pairs.iter().filter(|(p, _)| hit(p)).copied().collect();
        let mut next: Vec<((Place, Place), BTreeSet<Combo>)> = Vec::new();
        if off.is_some() {
            for key in &mine {
                let base = rel_get(st, *key);
                let cs: Option<BTreeSet<Combo>> = match src {
                    _ if null => Some(
                        base.iter()
                            .map(|&(rec, _, b, _)| (rec, Pt::Null, b, false))
                            .collect(),
                    ),
                    Some(u) if key.1 == Place::Var(u) => Some(
                        base.iter()
                            .map(|&(rec, _, b, _)| (rec, b, b, true))
                            .collect(),
                    ),
                    Some(u) => self.oriented(st, Place::Var(u), key.1).map(|by_u| {
                        let mut out = BTreeSet::new();
                        for &(rec, _, b, _) in &base {
                            for &(_, a, b2, same) in &by_u {
                                if b2 == b {
                                    out.insert((rec, a, b, same));
                                }
                            }
                        }
                        out
                    }),
                    None => None,
                };
                if let Some(cs) = cs.filter(|c| !c.is_empty()) {
                    next.push((*key, cs));
                }
            }
        }
        st.rel.retain(|(p, q), _| !hit(p) && !hit(q));
        for (key, cs) in next {
            st.rel.insert(key, cs);
        }
    }

    /// The two arms of `OpDistinctStore(p, q)` refined by the relation: each keeps only the
    /// combinations that can take it — the DISTINCT arm none where the two are one store, the
    /// SAME arm only equal ones — and each place is narrowed to what those name.  An arm
    /// left with no combination cannot run.
    pub(super) fn pair_arms(
        &self,
        args: &[Value],
        distinct: Option<State>,
        same: Option<State>,
    ) -> (Option<State>, Option<State>) {
        let (Some(p), Some(q)) = (
            args.first().and_then(|a| self.place_of(a)),
            args.get(1).and_then(|a| self.place_of(a)),
        ) else {
            return (distinct, same);
        };
        let key = if self.pairs.contains(&(p, q)) {
            (p, q)
        } else if self.pairs.contains(&(q, p)) {
            (q, p)
        } else {
            return (distinct, same);
        };
        let refine = |st: State, keep: &dyn Fn(&Combo) -> bool, equal: bool| -> Option<State> {
            let cs: BTreeSet<Combo> = rel_get(&st, key)
                .into_iter()
                .filter(|c| keep(c))
                .map(|(r, a, b, s)| (r, a, b, s || (equal && a == b)))
                .collect();
            if cs.is_empty() {
                return None;
            }
            let mut st = st;
            if !Self::narrow_place(&mut st, key.0, cs.iter().map(|c| c.1).collect()) {
                return None;
            }
            if !Self::narrow_place(&mut st, key.1, cs.iter().map(|c| c.2).collect()) {
                return None;
            }
            st.rel.insert(key, cs);
            Some(st)
        };
        let same = same.and_then(|s| refine(s, &may_same, true)).map(|mut s| {
            self.same_slot_holds(&mut s, key);
            s
        });
        (distinct.and_then(|d| refine(d, &may_distinct, false)), same)
    }

    /// The SAME arm of a slot's test with a local `q`: the two are one store, so a store the
    /// record holds through THAT slot wherever it is live, `q` names there too — `q` joins
    /// each holder set and alternative naming the record.  Only a store no other slot of the
    /// record may hold.  `LOFT_RECORDS_NO_SAME_SLOT_HOLDS=1` leaves `q` out.
    fn same_slot_holds(&self, st: &mut State, key: (Place, Place)) {
        let (Place::Slot(r, off), Place::Var(q)) = key else {
            return;
        };
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_SAME_SLOT_HOLDS").is_some()) {
            return;
        }
        let recs = Self::stores_of(&Self::pts(st, r));
        let mut via_slot: BTreeSet<SKey> = BTreeSet::new();
        let mut elsewhere: BTreeSet<SKey> = BTreeSet::new();
        for rk in &recs {
            // Another OWNER slot (one the record's cascade frees) holding the store; a view
            // capture beside it holds nothing.
            let frees = self.cascade_frees(*rk);
            if let Some(m) = st.slots.get(rk) {
                for (o, v) in m {
                    if *o == off {
                        via_slot.extend(Self::stores_of(&v.pts));
                    } else if frees.as_ref().is_none_or(|f| f.contains(o)) {
                        elsewhere.extend(Self::stores_of(&v.pts));
                    }
                }
            }
        }
        for (k, info) in &mut st.stores {
            if !info.has(super::LIVE) || !via_slot.contains(k) || elsewhere.contains(k) {
                continue;
            }
            if info.live.contains(&r) {
                info.live.insert(q);
            }
            for a in &mut info.alts {
                if a.contains(&r) {
                    a.insert(q);
                }
            }
        }
    }

    /// How the cascade of record local `w` ends store `k`, read off a kept pair of one of its
    /// slots: `None` where no pair says more than the slot's values (the plain end, on every
    /// path where `k` is live); else `Some((q, q_named))` — a MAY end: on some path the slot
    /// holds another store while `k` is still named (by the pair's local `q`, or another name),
    /// so `k` stays live there; and `q` points into the ended store only where `q_named`, a
    /// combination with the slot and `q` both naming `k`.
    pub(super) fn pair_slot_end(&self, st: &State, w: u16, k: SKey) -> Option<(u16, bool)> {
        let kp = Pt::Store(k);
        let mine = Self::pts(st, w);
        // The kept pair of the slot that holds `k`.
        let key = self.pairs.iter().copied().find(|(p, q)| match (p, q) {
            (Place::Slot(r, off), Place::Var(_)) if *r == w => mine.iter().any(|rec| {
                matches!(rec, Pt::Store(rk)
                    if st.slots.get(rk).and_then(|m| m.get(off)).is_some_and(|v| v.pts.contains(&kp)))
            }),
            _ => false,
        })?;
        let (Place::Slot(_, off), Place::Var(q)) = key else {
            return None;
        };
        // No relation kept, or the record holds `k` wherever it is live: the plain end.
        if !st.rel.contains_key(&key) || super::info_of(st, k).live.contains(&w) {
            return None;
        }
        // Another slot this cascade frees holding `k` ends it there too: the relation speaks
        // for one slot.  A slot it does not free dies with the record; another record's
        // slot is a name that may keep `k` live.
        let mut other_record = false;
        for (rec, m) in &st.slots {
            let own = mine.contains(&Pt::Store(*rec));
            let frees = if own { self.cascade_frees(*rec) } else { None };
            for (o, v) in m {
                if !v.pts.contains(&kp) || (own && *o == off) {
                    continue;
                }
                if !own {
                    // A record ended on every path names nothing any more.
                    other_record |= super::info_of(st, *rec).has(super::LIVE);
                } else if frees.as_ref().is_none_or(|f| f.contains(o)) {
                    return None;
                }
            }
        }
        let combos = rel_get(st, key);
        if !combos.iter().any(|c| c.1 != kp) {
            return None;
        }
        // Where `q` names `k`, the slot names that very store: the cascade ends it there.
        let one = |c: &Combo| c.3 || exact(kp);
        let q_in_slot = combos.iter().all(|c| c.2 != kp || (c.1 == kp && one(c)));
        // Another local `v` names `k` only where `q` names it, by a kept pair of the two: it
        // keeps `k` live nowhere the cascade does not end it.
        let follows_q = |v: u16| {
            q_in_slot
                && self
                    .oriented(st, Place::Var(v), Place::Var(q))
                    .is_some_and(|cs| cs.iter().all(|c| c.1 != kp || (c.2 == kp && one(c))))
        };
        let named_elsewhere = other_record
            || combos.iter().any(|c| c.1 != kp && c.2 == kp)
            || st
                .vars
                .iter()
                .any(|(v, p)| *v != q && *v != w && p.contains(&kp) && !follows_q(*v))
            || st.field_captures.values().any(|p| p.contains(&kp));
        if !named_elsewhere {
            return None;
        }
        Some((q, combos.iter().any(|c| c.1 == kp && c.2 == kp)))
    }

    /// After a test narrowed what a record local names (`OpStoreLive(r)`, a null test of it):
    /// each local a kept pair ties to one of its slots is narrowed to the combinations the
    /// record still admits.  A local left naming ONE store names it on every path, so it holds
    /// that store wherever the store is live.
    pub(super) fn pairs_settle(&self, st: State) -> State {
        // `LOFT_RECORDS_NO_PAIR_SETTLE=1`: a test narrows only what it names.
        if self.pairs.is_empty()
            || st.rel.is_empty()
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_PAIR_SETTLE").is_some())
        {
            return st;
        }
        let mut st = st;
        let keys: Vec<(Place, Place)> = st.rel.keys().copied().collect();
        for key in keys {
            if let (Place::Var(a), Place::Var(b)) = key {
                Self::settle_vars(&mut st, key, a, b);
                continue;
            }
            let (Place::Slot(..), Place::Var(q)) = key else {
                continue;
            };
            if !st.rel.contains_key(&key) {
                continue;
            }
            let to: Pts = rel_get(&st, key).iter().map(|c| c.2).collect();
            let from = Self::pts(&st, q);
            if to.is_empty() || !to.is_subset(&from) {
                continue;
            }
            if to != from {
                Self::narrow(&mut st, q, to.clone());
            }
            if let [k] = Self::stores_of(&to)[..]
                && to.len() == 1
                && let Some(info) = st.stores.get_mut(&k)
                && info.has(super::LIVE)
            {
                info.live.insert(q);
                for a in &mut info.alts {
                    a.insert(q);
                }
            }
        }
        st
    }

    /// A kept pair of two locals after a test narrowed one of them (`OpRefIsNull(__kept_2)`):
    /// the other names only what a combination left beside it does.  The hand-over's skip arm
    /// where the kept view is null is where the displaced fn-ref held no record, so its drop
    /// ends nothing there.  `LOFT_RECORDS_NO_VAR_SETTLE=1` narrows only the tested local.
    fn settle_vars(st: &mut State, key: (Place, Place), a: u16, b: u16) {
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_VAR_SETTLE").is_some())
            || !st.rel.contains_key(&key)
        {
            return;
        }
        let cs = rel_get(st, key);
        for (x, to) in [
            (a, cs.iter().map(|c| c.1).collect::<Pts>()),
            (b, cs.iter().map(|c| c.2).collect::<Pts>()),
        ] {
            let from = Self::pts(st, x);
            if !to.is_empty() && to.is_subset(&from) && to != from {
                Self::narrow(st, x, to);
            }
        }
    }

    /// Narrow a place to `to`; `false` where that leaves no path.
    fn narrow_place(st: &mut State, p: Place, to: Pts) -> bool {
        match p {
            Place::Var(x) => {
                if to != Self::pts(st, x) {
                    Self::narrow(st, x, to);
                }
                true
            }
            Place::Slot(r, off) => {
                let held = Self::held_by_record(st, r, Some(off));
                if held.iter().all(|h| to.contains(h)) {
                    return true;
                }
                Self::narrow_slot(st, r, off, |h| to.contains(h))
            }
        }
    }
}
