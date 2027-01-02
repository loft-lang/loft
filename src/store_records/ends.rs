// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! How a store's responsibility ends along a path: a free, the cascade a closure record's
//! release runs over its capture slots, what a variable hands on to a caller or a store, and what
//! the function's exit leaves live.

use super::{
    ABSENT, BTreeMap, BTreeSet, ENDED, FREED_NAME, Finding, HANDED, LIVE, MEMBER_BASE, Pt, Pts,
    Run, SKey, State, Val, Value, cover_on, field_record_holds, forget_holder,
    guarded_rest_reports, info_of, maybe_stale, normal_alts, slot_holders_off, slot_sole_holder,
    stale_on_end, uncover_all,
};

/// By a captured fn-ref, the names of the closures calls made over it, each with the lambdas it may
/// be (`capture_takeover::capturing_lambdas`).
pub(super) type Takers = BTreeMap<u16, BTreeMap<u16, BTreeSet<u32>>>;

/// For each fn-ref of `code` that a call made a closure over: the locals bound to such a call, and
/// the names bound to one of those.  A name bound to the captured one (`__fkeep_1 = f`, what a
/// rebind displaces) has the same.
pub(super) fn made_over(
    code: &Value,
    data: &crate::data::Data,
    vars: &crate::variables::Function,
) -> Takers {
    let mut over = Takers::new();
    let mut names: Vec<(u16, u16)> = Vec::new();
    code.walk(&mut |n| {
        let Value::Set(x, rhs) = n else {
            return;
        };
        if !matches!(vars.tp(*x).base(), crate::data::Type::Function(..)) {
            return;
        }
        match rhs.unspan() {
            Value::Var(y) if y != x => names.push((*x, *y)),
            Value::Call(f, args) => {
                for i in crate::capture_takeover::captured_params(data, *f) {
                    if let Some(Value::Var(c)) = args.get(i).map(Value::unspan) {
                        let lambdas = crate::capture_takeover::capturing_lambdas(data, *f, i);
                        let takers = over.entry(*c).or_default();
                        takers.entry(*x).or_default().extend(lambdas);
                    }
                }
            }
            _ => {}
        }
    });
    let size = |over: &Takers| -> usize {
        let of = |t: &BTreeMap<u16, BTreeSet<u32>>| t.values().map(|l| 1 + l.len()).sum::<usize>();
        over.values().map(of).sum()
    };
    let mut before = usize::MAX;
    while before != size(&over) {
        before = size(&over);
        for (x, y) in &names {
            for takers in over.values_mut() {
                if let Some(lambdas) = takers.get(y).cloned() {
                    takers.entry(*x).or_default().extend(lambdas);
                }
            }
            if let Some(of) = over.get(y).cloned() {
                let own = over.entry(*x).or_default();
                for (t, lambdas) in of {
                    own.entry(t).or_default().extend(lambdas);
                }
            }
        }
    }
    over
}

impl Run<'_> {
    /// End the stores `v` names.  `report` is off for a guarded free, whose skip the
    /// analysis may not have seen.
    pub(super) fn end(&mut self, st: &mut State, v: u16, how: &str, report: bool) {
        // @C180 — a fn-ref's release frees its closure record, not the arguments a factory's
        // closure shares (`factory_shared`).
        let function = &self.data.body(self.d_nr).variables;
        if !self.factory_shared.is_empty()
            && v < function.count()
            && matches!(function.tp(v).base(), crate::data::Type::Function(..))
        {
            let own: BTreeSet<SKey> = Self::stores_of(&Self::pts(st, v))
                .into_iter()
                .filter(|k| !self.borrowed_by(v, *k))
                .collect();
            self.end_only(st, v, how, report, Some(&own));
            return;
        }
        self.end_only(st, v, how, report, None);
    }

    /// Does fn-ref `v` reach store `k` only as a borrow through a factory's capture (@C180)?
    /// A closure record a fresh fn answer made (`fn_fresh_sites`) is borrowed only by the
    /// holders bound to a factory's answer over it (`fn_borrowed`); any other shared store is
    /// borrowed by every fn-ref but the one whose own build made it (`fn_record`).
    /// `LOFT_RECORDS_NO_OWN_BUILD=1` reads that one as a borrower too.
    pub(super) fn borrowed_by(&self, v: u16, k: SKey) -> bool {
        if self.fn_borrows(v, k) {
            return true;
        }
        let built_for_it = || {
            !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_OWN_BUILD").is_some())
                && self
                    .fn_record
                    .get(&v)
                    .is_some_and(|w| self.sites[k.site as usize].holders.contains(w))
        };
        self.factory_shared.contains(&k.site)
            && !self.fn_fresh_sites.contains(&k.site)
            && !built_for_it()
    }

    /// Was fn-ref `v` bound to a factory's answer over `k` (`fn_borrowed`), in this pass of a loop
    /// or while `k` was the newest store of its site (`a = wrap(f)` on each pass: the next `f`
    /// makes the one `a` borrows the older)?  `LOFT_RECORDS_NO_OLDER_BORROW=1` asks this pass only.
    pub(super) fn fn_borrows(&self, v: u16, k: SKey) -> bool {
        let older = k.older
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_OLDER_BORROW").is_some());
        self.fn_borrowed.get(&v).is_some_and(|b| {
            b.contains(&k)
                || older
                    && b.contains(&SKey {
                        site: k.site,
                        older: false,
                    })
        })
    }

    /// Does the take-over `block` of `o`'s closure find nobody to hand it to?  The frame has let go
    /// every closure made over it, or one it still names may be a lambda the block does not ask
    /// after.  Its release is then a free, and what goes on reading the closure (`b = wrap(f);
    /// a = wrap(b)`, `b` let go first; another exit's lambda) reads it after its end.
    /// `LOFT_RECORDS_NO_TAKER_GONE=1` reads the store as handed on.
    pub(super) fn takers_gone(&self, st: &State, o: u16, block: &[Value]) -> bool {
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_TAKER_GONE").is_some()) {
            return false;
        }
        let Some(takers) = self.fn_over.get(&o) else {
            return false;
        };
        let mut asked: BTreeSet<u32> = BTreeSet::new();
        for op in block {
            op.walk(&mut |n| {
                if let Value::Call(_, args) = n
                    && let [Value::FnRefDnr(_), Value::Int(l)] = &args[..]
                    && let Ok(l) = u32::try_from(*l)
                {
                    asked.insert(l);
                }
            });
        }
        let mut held = takers
            .iter()
            .filter(|(t, _)| Self::pts(st, **t).iter().any(|p| *p != Pt::Null))
            .peekable();
        held.peek().is_none()
            || held.any(|(_, lambdas)| !asked.is_empty() && !lambdas.is_subset(&asked))
    }

    /// [`Self::end`], limited to the stores in `only` when it is given.
    #[expect(
        clippy::too_many_lines,
        reason = "one re-free condition per path shape the records tell apart"
    )]
    pub(super) fn end_only(
        &mut self,
        st: &mut State,
        v: u16,
        how: &str,
        report: bool,
        only: Option<&BTreeSet<SKey>>,
    ) {
        // A record variable freed (and reset) says nothing more about a store it did not
        // capture: drop it from that store's `live_some`.
        for info in st.stores.values_mut() {
            if info.captured_by.is_empty() && info.live_some.contains(&v) {
                info.live_some.clear();
            }
        }
        let pts = Self::pts(st, v);
        // A stash (`u16::MAX`, `Run::stashed_free`) has no local of its own: the cause alone.
        let label = if v == u16::MAX {
            how.to_string()
        } else {
            format!("{how}({})", self.var_name(v))
        };
        for k in Self::stores_of(&pts) {
            if only.is_some_and(|o| !o.contains(&k)) {
                continue;
            }
            self.sites[k.site as usize].ends.insert(label.clone());
            let info = info_of(st, k);
            // A variable naming only this store or null, where the store is ended on every
            // path: freed again wherever the variable is not null.
            // A guarded free's stores its witness cannot name (`only`): the guard is distinct
            // wherever `v` names one, so the free reaches each as if `v` named it alone.
            let only_this = pts.iter().all(|p| *p == Pt::Null || *p == Pt::Store(k))
                || (only.is_some() && guarded_rest_reports());
            // …and a store a JOIN's answer may be, beside stores that exist only on the other
            // paths (`Summary::Join` mints its fresh store LIVE | ABSENT): where those are absent
            // the variable names this one, so ended here, it is freed again on that path
            // (`__ref_N = f(x, __ref_N)` answering `x`, freed with `x`'s owner — loft#2474's
            // elaborator, `arm_delivery`).  A null beside them is a path that frees nothing, as
            // for `only_this`.  `LOFT_RECORDS_NO_JOIN_REFREE=1` leaves it unreported.
            let join_path = !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_JOIN_REFREE").is_some())
                    && pts.len() > 1
                    // Not a capture: a store a closure record holds ends by the closure rules.
                    && info.captured_by.is_empty()
                    && pts.iter().all(|p| match p {
                        Pt::Store(o) if *o == k => true,
                        Pt::Store(o) => st.stores.get(o).is_some_and(|i| i.status & ABSENT != 0),
                        Pt::Null => true,
                        _ => false,
                    });
            // …and a DEFINITE name of a store a weak end already released on some path (a
            // maybe-null holder freed it first): freed again on that path.
            let weakly_ended = pts.len() == 1
                && info.has(LIVE)
                && !info.ended.is_empty()
                && !info.ended.contains(&v);
            // …and a variable naming the store wherever it exists (`live`; its other answer is
            // null, where the store was never made), after another holder ended it on some
            // path: freed again on that path (`__ncc_N` after `chain`'s displaced free released
            // the store `chain` was bound to — loft#2474's elaborator, `enum_field`).
            // `LOFT_RECORDS_NO_LIVE_NAME_REFREE=1` leaves it unreported.
            let named_where_live = !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_LIVE_NAME_REFREE").is_some())
                    && info.has(LIVE)
                    && info.live.contains(&v)
                    && !info.ended.contains(&v)
                    // Known to name it where it ended (`stale`): a store ended where the names
                    // are not followed (`None`, a loop's earlier pass) says nothing about `v`.
                    && info.stale.as_ref().is_some_and(|s| s.contains(&v))
                    // A record variable: a closure's fn-ref is released through the guards
                    // the closure rules follow, not this one.
                    && v < MEMBER_BASE
                    && v < self.data.body(self.d_nr).variables.count()
                    && self.data.body(self.d_nr).variables.tp(v).base().heap_def_nr().is_some()
                    // A null beside it is where the store was never made (ABSENT), not where a
                    // rebind (a link write-back) replaced it.
                    && pts.iter().all(|p| {
                        (*p == Pt::Null && info.has(ABSENT)) || *p == Pt::Store(k)
                    });
            if report
                && info.has(ENDED)
                && (info.ended.contains(&v)
                    || (((only_this && !info.has(LIVE)) || weakly_ended || named_where_live)
                        && maybe_stale(&info, v))
                    || (join_path && !info.has(LIVE)))
            {
                // Every end here is a free, which the runtime refuses on a free slot
                // (`@FR-H-FreeTwice`) and runs on whatever store took the slot since.
                let name = self.var_name(v);
                self.find(
                    "re-free",
                    k.site,
                    format!(
                        "`{name}` is freed by {how} after its store was already freed{}",
                        self.ended_note(k)
                    ),
                );
            }
            if report && info.has(HANDED) && pts.len() == 1 && !info.has(LIVE) {
                let name = self.var_name(v);
                self.find(
                    "wrong-end",
                    k.site,
                    format!("`{name}` is freed by {how} after its store was handed on"),
                );
            }
            if !info.has(LIVE) {
                continue;
            }
            let at_line = self.line;
            self.end_lines
                .entry(k)
                .or_insert_with(|| (at_line, label.clone()));
            // The alternatives naming `v` are the paths this free ends it on.
            let rest_alts: Vec<BTreeSet<u16>> = info
                .alts
                .iter()
                .filter(|a| !a.contains(&v))
                .cloned()
                .collect();
            let strong = pts.len() == 1
                || info.live.contains(&v)
                || (!info.alts.is_empty() && rest_alts.is_empty());
            let mut next = info.clone();
            if strong {
                next.ended = if info.has(ENDED) {
                    info.ended.intersection(&info.live).copied().collect()
                } else {
                    info.live.clone()
                };
                next.stale = stale_on_end(st, k, &info);
                next.status = (info.status & !LIVE) | ENDED;
                next.live.clear();
                next.alts.clear();
            } else {
                next.ended = if info.has(ENDED) {
                    info.ended.intersection(&[v].into()).copied().collect()
                } else {
                    [v].into()
                };
                // A store a reset name (maybe) freed stays marked: another maybe-free does not
                // make that one not have happened.
                if info.ended.contains(&FREED_NAME) {
                    next.ended.insert(FREED_NAME);
                }
                next.stale = stale_on_end(st, k, &info);
                next.status |= ENDED;
                if rest_alts.len() < info.alts.len() {
                    next.live = rest_alts.iter().skip(1).fold(rest_alts[0].clone(), |m, a| {
                        m.intersection(a).copied().collect()
                    });
                    let live = next.live.clone();
                    next.alts = normal_alts(rest_alts, &live);
                }
            }
            st.stores.insert(k, next);
        }
        self.report_param_ends(v, how, report, only, &pts);
        if report && only.is_none() {
            Self::uncover_freed(st, v, &pts);
        }
    }

    /// The wrong ends of an end of `v`: a free of the caller's store (a parameter's), named
    /// alone or beside null, or beside stores of the frame's own where nothing guards the free.
    pub(super) fn report_param_ends(
        &mut self,
        v: u16,
        how: &str,
        report: bool,
        only: Option<&BTreeSet<SKey>>,
        pts: &Pts,
    ) {
        // A free of a variable that names the caller's store — alone, or that or null.
        // The "or null" reading only for a plain free: a guarded one (`OpFreeRefIfDistinct`)
        // of a buffer that may be the caller's declines where its witness holds it.
        // The closure behind a `&` parameter that this twin lets go of at each write
        // (`Definition::released_params`) is its own to free there.
        let def = self.data.def(self.d_nr);
        let let_go = |p: &Pt| {
            matches!(p, Pt::Param(x) if *x != v
                && self.params.iter().position(|q| q == x).is_some_and(|i| def.releases_param(i)))
        };
        let params: Vec<&Pt> = if how == "OpFreeRef" {
            pts.iter()
                .filter(|p| **p != Pt::Null && !let_go(p))
                .collect()
        } else {
            pts.iter().collect()
        };
        // A plain free of a variable that MAY name the caller's store beside stores of its own:
        // nothing at run time tells the paths apart, so on the one where it names the caller's
        // store, that store is released under the caller (the source-free's twin).  A guarded
        // end (`only`) asked its witness already.  `LOFT_RECORDS_NO_MAYBE_PARAM_END=1` leaves it
        // unreported.  The record a parameter's slot names (`Pt::Slot`, a stored reference read
        // off a holder the caller brought in) is the caller's in the same way: beside a store of
        // this frame's own it is a join's answer adopted against the wrong witness, and the free
        // releases the linked record under its home (`@FR-H-RefHome`, loft#2916).
        // `LOFT_RECORDS_NO_MAYBE_SLOT_END=1` leaves that one unreported.
        let maybe_slot =
            !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_MAYBE_SLOT_END").is_some());
        if report
            && only.is_none()
            && how == "OpFreeRef"
            && params.len() > 1
            && params
                .iter()
                .any(|p| matches!(p, Pt::Param(_)) || (maybe_slot && matches!(p, Pt::Slot(..))))
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_MAYBE_PARAM_END").is_some())
        {
            let name = self.var_name(v);
            self.find(
                "wrong-end",
                u32::MAX,
                format!("`{name}` may be the caller's store, and {how} releases it"),
            );
        }
        // A record a parameter's slot names (`Pt::Slot`) is judged where it is ANSWERED, at the
        // caller (`Summary::Slot`), not at a free here: what owns a field's value — a record a
        // stored reference names, a generator handle a hand-off flag guards — is not one fact
        // these records know.
        // A generator handle handed to a generator is held by its frame (`(G-Hold)`): the
        // frame's free of it is the release of that hold, not of the caller's store.
        let function = &self.data.body(self.d_nr).variables;
        let held_handle = v < function.count()
            && function.is_argument(v)
            && matches!(function.tp(v).base(), crate::data::Type::Iterator(..))
            && self.is_generator(self.d_nr);
        if report
            && params.len() == 1
            && how != "OpFreeText"
            && let Pt::Param(from) = params[0]
            && !held_handle
        {
            let name = self.var_name(v);
            // A closure an advance keeps names its cursor (`advanced_members`).
            let whose = if self.params.contains(from) {
                "the caller's"
            } else {
                "its generator's"
            };
            self.find(
                "wrong-end",
                u32::MAX,
                format!("`{name}` is freed by {how}, but its store is {whose}"),
            );
        }
    }

    /// A certain free through `v`: `v` leaves the cover of every key it names, and a key whose
    /// cover that empties is not live — every name that held it is freed (`SInfo::cover`).
    pub(super) fn uncover_freed(st: &mut State, v: u16, pts: &Pts) {
        if !cover_on() {
            return;
        }
        for k in Self::stores_of(pts) {
            if let Some(info) = st.stores.get_mut(&k)
                && let Some(c) = info.cover.as_mut()
                && c.remove(&v)
                && c.is_empty()
                && info.has(LIVE)
            {
                info.status &= !LIVE;
                info.live.clear();
                info.alts.clear();
            }
        }
    }

    /// Does `w` name a closure record that holds a capture?
    pub(super) fn is_record(st: &State, w: u16) -> bool {
        Self::stores_of(&Self::pts(st, w))
            .iter()
            .any(|k| st.slots.contains_key(k))
    }

    /// What the capture slots of the record(s) `w` names hold: the slot at `off`, or every
    /// slot.  Stores only.
    pub(super) fn held_by_record(st: &State, w: u16, off: Option<i32>) -> Pts {
        let mut out: Pts = st
            .field_captures
            .get(&w)
            .map(|p| {
                p.iter()
                    .copied()
                    .filter(|q| matches!(q, Pt::Store(_)))
                    .collect()
            })
            .unwrap_or_default();
        for k in Self::stores_of(&Self::pts(st, w)) {
            if let Some(m) = st.slots.get(&k) {
                for (o, v) in m {
                    if off.is_none_or(|x| x == *o) {
                        out.extend(v.pts.iter().copied().filter(|q| matches!(q, Pt::Store(_))));
                    }
                }
            }
        }
        out
    }

    /// What a guarded free's witness names, and whether it is a capture slot of a record
    /// built inside another store (a fn field): under such a slot a shared store is never
    /// left live — where the slot names it the record took it over, everywhere else the
    /// free ends it.  A slot of any closure record answers as the witness, and so does a
    /// fn-ref's closure record.  `LOFT_RECORDS_NO_CLOSURE_WITNESS=1` reads the latter as naming
    /// nothing, the free then plain.
    pub(super) fn guard_witness(
        &self,
        st: &State,
        w: Option<u16>,
        arg: Option<&Value>,
    ) -> (Pts, bool) {
        match (w, arg.map(Value::unspan)) {
            (Some(w), _) => (Self::pts(st, w), false),
            // A fn-ref's closure record (`OpFnRefClosure(c)`, a join capture's witness,
            // loft#2925): the stores the record may be, as `OpDistinctStore` reads it.
            (None, Some(Value::Call(g, gargs)))
                if *g == self.ops.fnref_closure
                    && !crate::env_once!(
                        std::env::var_os("LOFT_RECORDS_NO_CLOSURE_WITNESS").is_some()
                    ) =>
            {
                let pts = Self::first_var(gargs, 0)
                    .and_then(|c| self.record_of(st, c))
                    .unwrap_or_default();
                (pts, false)
            }
            (None, Some(Value::Call(g, gargs))) if *g == self.ops.get_dbref => {
                let r = Self::first_var(gargs, 0);
                let field = r.is_some_and(|r| st.field_captures.contains_key(&r));
                let pts = r
                    .map(|r| Self::held_by_record(st, r, Self::const_offset(gargs.get(1))))
                    .unwrap_or_default();
                (pts, field)
            }
            _ => (Pts::default(), false),
        }
    }

    /// A constant slot offset (`OpGetDbRef(w, 8i32)`).
    pub(super) fn const_offset(v: Option<&Value>) -> Option<i32> {
        match v.map(Value::unspan) {
            Some(Value::Int(n)) => Some(*n),
            _ => None,
        }
    }

    /// The capture `OpSetDbRef(w, off, value)`: the slot of each record `w` names holds the
    /// value's stores from here on — replacing what it held where `w` names one record and
    /// the offset is known (a null empties it: the code generator's give-up of a capture
    /// before a return, `@FR-L-CapOne`).
    #[expect(
        clippy::too_many_lines,
        reason = "a slot write's three cases (owner slot, view slot, closure record) on one state"
    )]
    pub(super) fn hold(
        &self,
        st: &mut State,
        w: u16,
        off: Option<i32>,
        value: &Val,
        src: Option<u16>,
    ) {
        uncover_all(st, &value.pts);
        let recs = Self::stores_of(&Self::pts(st, w));
        let strong = recs.len() == 1 && off.is_some();
        let null = value.pts.iter().all(|p| *p == Pt::Null);
        self.pairs_slot_written(st, w, off, src, null);
        // A closure slot keeps the caller's store (`Pt::Param`) beside this frame's own, so the
        // record's cascade can be asked whether it ends one (loft#2504).
        let pts: Pts = value
            .pts
            .iter()
            .copied()
            .filter(|p| {
                matches!(p, Pt::Store(_))
                    || (matches!(p, Pt::Param(_) | Pt::Slot(..)) && self.is_closure_record(w))
            })
            .collect();
        let held = Val {
            corr: value
                .corr
                .iter()
                .copied()
                .filter(|k| pts.contains(&Pt::Store(*k)))
                .collect(),
            pts,
        };
        for k in &held.pts {
            if let Pt::Store(k) = k
                && let Some(info) = st.stores.get_mut(k)
            {
                info.captured_by.insert(w);
            }
        }
        for k in recs {
            let at = off.unwrap_or(i32::MIN);
            match src.filter(|_| strong) {
                Some(x) => {
                    st.slot_src.entry(k).or_default().insert(at, x);
                }
                None => {
                    if let Some(m) = st.slot_src.get_mut(&k) {
                        m.remove(&at);
                    }
                }
            }
            if strong {
                // The slot holds another value from here: `w` is not a holder of the one it held.
                let before: Vec<SKey> = st
                    .slots
                    .get(&k)
                    .and_then(|m| m.get(&at))
                    .map(|v| Self::stores_of(&v.pts))
                    .unwrap_or_default();
                for old in before {
                    if !held.pts.contains(&Pt::Store(old))
                        && let Some(info) = st.stores.get_mut(&old)
                    {
                        forget_holder(info, w);
                    }
                }
                // A store the slot of a closure record now holds is held by that record wherever
                // it is live: a path on which `w` names no record does not hold it there.
                // Only an adopting OWNER slot (`__own_x` or a slot `k`'s `_OpDropAll` frees)
                // takes its store over; a borrowed or view capture does not.
                let owner_src = src.is_some_and(|x| {
                    self.data
                        .body(self.d_nr)
                        .variables
                        .label(x)
                        .starts_with("__own_")
                });
                let owner_slot = owner_src
                    || (!held.pts.contains(&Pt::Null)
                        && self.cascade_frees(k).is_some_and(|offs| offs.contains(&at)));
                if self.is_closure_record(w)
                    && owner_slot
                    && let [only] = Self::stores_of(&held.pts)[..]
                    && let Some(info) = st.stores.get_mut(&only)
                    && info.has(LIVE)
                    && !slot_holders_off()
                {
                    info.live.insert(w);
                    for a in &mut info.alts {
                        a.insert(w);
                    }
                } else if self.is_closure_record(w)
                    && owner_src
                    && !slot_holders_off()
                    && let Some(u) = src
                    && !crate::env_once!(
                        std::env::var_os("LOFT_RECORDS_NO_SLOT_COPIES_HOLDERS").is_some()
                    )
                {
                    // The slot names what the witness `u` names, as a plain copy `x = u` does: a
                    // holder set or alternative holding `u` holds the record too.
                    // `LOFT_RECORDS_NO_SLOT_COPIES_HOLDERS=1` leaves the record out.
                    for (k, info) in &mut st.stores {
                        if !info.has(LIVE) || !held.pts.contains(&Pt::Store(*k)) {
                            continue;
                        }
                        if info.live.contains(&u) {
                            info.live.insert(w);
                        }
                        for a in &mut info.alts {
                            if a.contains(&u) {
                                a.insert(w);
                            }
                        }
                    }
                }
            }
            let slot = st.slots.entry(k).or_default().entry(at).or_default();
            if strong {
                slot.clone_from(&held);
            } else {
                slot.pts.extend(held.pts.iter().copied());
                slot.corr = slot.corr.intersection(&held.corr).copied().collect();
            }
        }
    }

    /// The slots the cascade of closure record type `d` frees: the offsets its live
    /// `_OpDropAll` releases (`OpFreeRef(OpGetDbRef(self, off))`), none for a retired cascade.
    pub(super) fn type_cascade_frees(&self, d: u32) -> BTreeSet<i32> {
        let drop = self.data.drop_cascade_nr(d);
        let mut offs = BTreeSet::new();
        if drop != u32::MAX {
            let (free, get) = (
                self.data.def_nr("OpFreeRef"),
                self.data.def_nr("OpGetDbRef"),
            );
            // A captured generator handle is released by the iterator's own cascade on the
            // field (`t_8iterator_OpDropAll(OpGetField(self, off, _))`, `@FR-G-Hold`): the
            // same slot free, spelled through the handle's field rather than a stored reference.
            let (iter_drop, get_field) = (
                self.data.def_nr("t_8iterator_OpDropAll"),
                self.data.def_nr("OpGetField"),
            );
            self.data.body(drop).code.walk(&mut |n| {
                if let Value::Call(op, a) = n.unspan()
                    && (*op == free || (*op == iter_drop && iter_drop != u32::MAX))
                    && let [inner] = a.as_slice()
                    && let Value::Call(g, b) = inner.unspan()
                    && ((*op == free && *g == get) || (*op == iter_drop && *g == get_field))
                    && let [_, off, ..] = b.as_slice()
                    && let Value::Int(o) = off.unspan()
                {
                    offs.insert(*o);
                }
            });
        }
        offs
    }

    /// `@FR-L-CapOwn` — does a store `value` names hold the store the fn field's record `w` is
    /// built in: that store itself, or one a record built in it captured, and so on?  Then the
    /// record's cascade, run at its host's release, waits on the capture's own.
    pub(super) fn capture_holds_host(st: &State, w: u16, value: &Val) -> bool {
        let hosts = Self::stores_of(&Self::pts(st, w));
        let mut todo = Self::stores_of(&value.pts);
        let mut seen: BTreeSet<SKey> = BTreeSet::new();
        while let Some(k) = todo.pop() {
            if hosts.contains(&k) {
                return true;
            }
            if !seen.insert(k) {
                continue;
            }
            for (x, caps) in &st.field_captures {
                if Self::stores_of(&Self::pts(st, *x)).contains(&k) {
                    todo.extend(Self::stores_of(caps));
                }
            }
        }
        false
    }

    /// `@FR-L-CapOwn` (loft#2889) — is `OpSetDbRef(place, off, _)` a write into a slot the
    /// cascade of the fn field's record frees, the record read in place
    /// (`OpRefFromChildRec(OpGetField(h, pos, tp))`)?  That record takes the store over: it
    /// leaves or is dropped with the host, and its cascade releases the slot once.
    pub(super) fn owning_field_record_slot(&self, place: Option<&Value>, off: Option<i32>) -> bool {
        let (Some(place), Some(off)) = (place, off) else {
            return false;
        };
        let Value::Call(rf, ra) = place.unspan() else {
            return false;
        };
        let Some(Value::Call(gf, ga)) = ra.first().map(Value::unspan) else {
            return false;
        };
        let Some(Value::Int(tp)) = ga.get(2).map(Value::unspan) else {
            return false;
        };
        if self.data.def(*rf).name() != "OpRefFromChildRec"
            || self.data.def(*gf).name() != "OpGetField"
        {
            return false;
        }
        (0..self.data.definitions()).any(|d| {
            i32::from(self.data.def(d).known_type()) == *tp
                && self.data.def(d).label().starts_with("__closure_")
                && self.type_cascade_frees(d).contains(&off)
        })
    }

    /// The capture slots the closure record minted at `k`'s site releases when a fn-ref's drop
    /// runs its cascade: the offsets its type's live `_OpDropAll` frees
    /// (`OpFreeRef(OpGetDbRef(self, off))`).  `None` where the site minted no closure variable
    /// or its types disagree; an empty set for a retired cascade (`Data::retire_def_name`: an
    /// earlier build owns the capture), which releases nothing.
    pub(super) fn cascade_frees(&self, k: SKey) -> Option<BTreeSet<i32>> {
        let function = &self.data.body(self.d_nr).variables;
        let mut out: Option<BTreeSet<i32>> = None;
        let site = self.sites.get(k.site as usize)?;
        for &v in &site.holders {
            if v >= function.count() {
                continue;
            }
            // The frame's closure variable, or a copy of its record (`__disp_N`): by type.
            let crate::data::Type::Reference(d, _) = function.tp(v).base() else {
                continue;
            };
            let name = self.data.def(*d).label();
            if !name.starts_with("__closure_") {
                continue;
            }
            let offs = self.type_cascade_frees(*d);
            match &out {
                Some(o) if *o != offs => return None,
                _ => out = Some(offs),
            }
        }
        // A live cascade also releases what a call's answer held in the store for its callee
        // (`held_by_answer`): that store is a capture of the record the cascade drops.
        out.map(|mut offs| {
            if !offs.is_empty() {
                offs.insert(super::HELD_SLOT);
            }
            offs
        })
    }

    /// End the stores the slots `offs` of closure record `k` hold — a fn-ref's drop cascade
    /// (`OpDropFnRef`), named after the fn-ref `name`.  A slot store already ended on every
    /// path is ended twice.  When `may_skip` is true (`f` may have been nulled by stand-down
    /// because another live record's slot still holds `k`), the cascade leaves `LIVE` set alongside
    /// `ENDED` for that surviving record's cascade to finish.  `ended_here` holds the stores
    /// this drop already ended through another record the fn-ref may name: one cascade runs,
    /// so those are not ended (or reported) again.
    pub(super) fn end_record_slots(
        &mut self,
        st: &mut State,
        k: SKey,
        offs: &BTreeSet<i32>,
        name: &str,
        may_skip: bool,
        ended_here: &mut BTreeSet<SKey>,
    ) {
        let slot_targets = |st: &State, v: &super::Val| -> Vec<SKey> {
            let ks = Self::stores_of(&v.pts);
            if ks.len() > 1 && ks.iter().any(|&s| info_of(st, s).has(LIVE)) {
                ks.into_iter()
                    .filter(|&s| info_of(st, s).has(LIVE))
                    .collect()
            } else {
                ks
            }
        };
        let mut held: Vec<SKey> = st
            .slots
            .get(&k)
            .map(|m| {
                m.iter()
                    .filter(|(o, _)| offs.contains(o))
                    .flat_map(|(_, v)| slot_targets(st, v))
                    .collect()
            })
            .unwrap_or_default();
        let mut idx = 0;
        while idx < held.len() {
            let sub = held[idx];
            idx += 1;
            if let Some(sub_m) = st.slots.get(&sub) {
                let sub_offs = self.cascade_frees(sub);
                for (o, v) in sub_m {
                    if sub_offs.as_ref().is_some_and(|f| !f.contains(o)) {
                        continue;
                    }
                    for grand in slot_targets(st, v) {
                        if !held.contains(&grand) {
                            held.push(grand);
                        }
                    }
                }
            }
        }
        let label = format!("its cascade({name})");
        for h in held {
            if !ended_here.insert(h) {
                continue;
            }
            self.sites[h.site as usize].ends.insert(label.clone());
            let info = info_of(st, h);
            if info.has(ENDED) && !info.has(LIVE) {
                self.find(
                    "double-end",
                    h.site,
                    format!("the record `{name}` releases a capture by its cascade after its store was already freed"),
                );
            }
            if !info.has(LIVE) {
                continue;
            }
            let mut next = info.clone();
            if may_skip {
                next.status = info.status | ENDED;
            } else {
                next.ended.clone_from(&info.live);
                next.stale = stale_on_end(st, h, &info);
                next.status = (info.status & !LIVE) | ENDED;
                next.live.clear();
                next.alts.clear();
            }
            st.stores.insert(h, next);
        }
    }

    /// loft#2504, `@FR-L-CapOwn` — a closure record's cascade that frees a slot holding the
    /// CALLER's store (`Pt::Param`, a capture relayed out of this lambda's own `__closure`):
    /// the record adopted a store that belongs further out, and its release frees it under
    /// the record that owns it.
    pub(super) fn report_cascade_param_ends(&mut self, st: &State, w: u16) {
        for r in Self::stores_of(&Self::pts(st, w)) {
            let Some(m) = st.slots.get(&r) else {
                continue;
            };
            let offs = self.cascade_frees(r);
            let relayed = m.iter().any(|(o, v)| {
                offs.as_ref().is_none_or(|f| f.contains(o))
                    && v.pts
                        .iter()
                        .any(|p| matches!(p, Pt::Param(_) | Pt::Slot(..)))
            });
            if relayed {
                self.find_relayed_end(
                    w,
                    r.site,
                    "a capture its frame relayed from its own closure",
                );
            }
        }
    }

    fn find_relayed_end(&mut self, w: u16, site: u32, what: &str) {
        let name = self.var_name(w);
        let detail = format!(
            "the record `{name}` releases by its cascade {what}: that store is the caller's"
        );
        self.relay_end_found.insert(super::Finding {
            kind: "wrong-end",
            site,
            detail: detail.clone(),
        });
        self.find("wrong-end", site, detail);
    }

    /// loft#3049, `@FR-L-CapOwn` — [`Self::report_cascade_param_ends`] for a record that leaves
    /// the frame's hands where it is built (in a struct's fn field, or in what the frame
    /// answers): its host's release, or its receiver's, runs the cascade, and no release of `w`
    /// itself is there to ask, so the capture is judged where it is written.  So is a parameter
    /// captured there (loft#3527): its caller releases it.
    pub(super) fn report_relay_into_leaving(&mut self, w: u16, off: Option<i32>, value: &Val) {
        let vars = &self.data.body(self.d_nr).variables;
        let params = || {
            value.pts.iter().filter_map(|p| match p {
                Pt::Param(c) => Some(vars.label(*c)),
                _ => None,
            })
        };
        let what = if params().any(|c| c == "__closure") {
            "a capture its frame relayed from its own closure".to_string()
        } else if let Some(name) = params().next().filter(|_| super::field_slot_param()) {
            format!("the parameter `{name}`")
        } else {
            return;
        };
        if self.is_closure_record(w)
            && self.leaving.contains(&w)
            && let Some(off) = off
            && let crate::data::Type::Reference(record, _) = vars.tp(w).base()
            && self.type_cascade_frees(*record).contains(&off)
        {
            self.find_relayed_end(w, u32::MAX, &what);
        }
    }

    /// Release the stores closure record `w`'s capture slots hold — its cascade
    /// (`<record>_OpDropAll(w)`), or a free of a slot read (`OpFreeRef(OpGetDbRef(w, off))`,
    /// `scopes::rebound_captures`).  A slot store already ended on every path is ended twice.
    #[expect(
        clippy::too_many_lines,
        reason = "the cascade and the per-slot free are one walk over the record's slots"
    )]
    pub(super) fn end_slots(&mut self, st: &mut State, w: u16, how: &str) {
        let mut held: Vec<SKey> = if how == "its cascade" {
            // The cascade frees the slots its record type's `_OpDropAll` frees (an owner slot,
            // not a view capture beside it), and drops a record such a slot holds with what
            // ITS cascade frees.
            let mut out: Vec<SKey> = st
                .field_captures
                .get(&w)
                .map(Self::stores_of)
                .unwrap_or_default();
            let mut recs: Vec<SKey> = Self::stores_of(&Self::pts(st, w));
            let mut i = 0;
            while i < recs.len() {
                let r = recs[i];
                i += 1;
                let Some(m) = st.slots.get(&r) else {
                    continue;
                };
                let offs = self
                    .cascade_frees(r)
                    .or_else(|| self.copied_cascades.get(&r.site).cloned().flatten());
                // `@FR-L-CapOwn` — a store is released ONCE.  The cascade frees each slot it
                // names, so a store two of those slots hold — a capture that is a view of
                // another capture's store, taken as an owner — is freed once per slot.  Counted only where a slot names that one store: a slot that MAY hold
                // several (a join) says nothing definite.
                let mut sole: Vec<(SKey, Vec<i32>)> = Vec::new();
                for (o, v) in m {
                    if offs.as_ref().is_some_and(|f| !f.contains(o)) {
                        continue;
                    }
                    if let [only] = Self::stores_of(&v.pts).as_slice() {
                        match sole.iter_mut().find(|(k, _)| k == only) {
                            Some((_, slots)) => slots.push(*o),
                            None => sole.push((*only, vec![*o])),
                        }
                    }
                }
                for (k, slots) in &sole {
                    if slots.len() > 1 {
                        let name = self.var_name(w);
                        self.find(
                            "double-end",
                            k.site,
                            format!(
                                "the record `{name}` releases one store through {} of its capture \
                                 slots (offsets {slots:?}): a capture that views another \
                                 capture's store is not an owner of it",
                                slots.len()
                            ),
                        );
                    }
                }
                for (o, v) in m {
                    if offs.as_ref().is_some_and(|f| !f.contains(o)) {
                        continue;
                    }
                    for k in Self::stores_of(&v.pts) {
                        if !out.contains(&k) {
                            out.push(k);
                        }
                        if st.slots.contains_key(&k) && !recs.contains(&k) {
                            recs.push(k);
                        }
                    }
                }
            }
            out
        } else {
            Self::stores_of(&Self::held_by_record(st, w, None))
        };
        held.dedup();
        if how == "its cascade" {
            self.report_cascade_param_ends(st, w);
        }
        let label = format!("{how}({})", self.var_name(w));
        for k in held {
            self.sites[k.site as usize].ends.insert(label.clone());
            let info = info_of(st, k);
            if info.has(ENDED) && !info.has(LIVE) {
                let name = self.var_name(w);
                self.find(
                    if how == "its cascade" { "double-end" } else { "re-free" },
                    k.site,
                    format!("the record `{name}` releases a capture by {how} after its store was already freed"),
                );
            }
            if !info.has(LIVE) {
                continue;
            }
            // A slot that holds `k` on some paths only, the pair relation shows (`pairs.rs`):
            // `k` ends there and stays live where another name holds it.
            if how == "its cascade"
                && let Some((q, q_named)) = self.pair_slot_end(st, w, k)
            {
                let mut next = info.clone();
                let was_stale =
                    info.has(ENDED) && info.stale.as_ref().is_none_or(|s| s.contains(&q));
                next.stale = stale_on_end(st, k, &info);
                if !q_named
                    && !was_stale
                    && let Some(s) = next.stale.as_mut()
                {
                    s.remove(&q);
                }
                next.ended = BTreeSet::new();
                next.status |= ENDED;
                // Where it stays live no record holds it: no record test decides it any more.
                next.live_some.clear();
                next.live_null.clear();
                st.stores.insert(k, next);
                continue;
            }
            let mut next = info.clone();
            next.ended.clone_from(&info.live);
            next.stale = stale_on_end(st, k, &info);
            next.status = (info.status & !LIVE) | ENDED;
            next.live.clear();
            next.alts.clear();
            st.stores.insert(k, next);
        }
    }

    /// The value leaves this function's hands: returned, or stored where another owner
    /// holds it.
    /// [`Self::hand_on`] of the value variable `x` holds: the stores it names also record
    /// that `x`'s value went on (`handed_by`).
    pub(super) fn hand_on_var(st: &mut State, x: Option<u16>, val: &Val) {
        Self::hand_on(st, val);
        let Some(x) = x else {
            return;
        };
        for k in Self::stores_of(&Self::pts(st, x)) {
            if let Some(info) = st.stores.get_mut(&k)
                && info.has(LIVE)
            {
                info.handed_by.insert(x);
            }
        }
    }

    /// Whether a store `pts` names holds, in a record's slot or through a record such a slot
    /// names, a store of this frame live here or handed to the record that captured it: a closure's capture written into a payload the
    /// function answers.  The caller's cascade of the answer releases it (`held_by_answer`).
    pub(super) fn holds_own(st: &State, pts: &Pts) -> bool {
        let mut seen: Vec<SKey> = Self::stores_of(pts);
        let mut i = 0;
        while i < seen.len() {
            let r = seen[i];
            i += 1;
            // A fn field's record built in `r` (`field_captures`, by its variable), and the
            // slots of a record that is `r` itself.
            let fields = st
                .field_captures
                .iter()
                .filter(|(w, _)| Self::pts(st, **w).contains(&Pt::Store(r)))
                .map(|(_, caps)| caps);
            for held in fields.chain(
                st.slots
                    .get(&r)
                    .into_iter()
                    .flat_map(|m| m.values().map(|v| &v.pts)),
            ) {
                for k in Self::stores_of(held) {
                    if seen.contains(&k) {
                        continue;
                    }
                    // Live, or handed to the record that captured it (`hold`).
                    let info = info_of(st, k);
                    if info.has(LIVE) || (info.has(HANDED) && !info.captured_by.is_empty()) {
                        return true;
                    }
                    seen.push(k);
                }
            }
        }
        false
    }

    /// `@FR-L-CapOwn` at a call whose callee answers a store holding one it made (`holds`):
    /// that held store is minted here, in a slot of each store the answer names, so the
    /// answer's cascade (`<type>_OpDropAll`, `end_slots`) ends it and a path that frees the
    /// answer without one leaves it live — a leak (loft#2873, an enum's drop that skipped
    /// the variant holding a closure).  An answer that IS a closure, or a tuple with one in it
    /// (whose store named here is the closure's record), needs no cascade: the free of
    /// its record releases the captures in it.  `LOFT_RECORDS_NO_ANSWER_HOLDS=1` mints none.
    pub(super) fn held_by_answer(&mut self, st: &mut State, node: &Value, d: u32, val: &Val) {
        if !self.holds.contains(&d)
            || match self.data.def(d).returned().base() {
                crate::data::Type::Function(..) => true,
                crate::data::Type::Tuple(ms) => {
                    (ms.iter()).any(|m| matches!(m.base(), crate::data::Type::Function(..)))
                }
                _ => false,
            }
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_ANSWER_HOLDS").is_some())
        {
            return;
        }
        let owners = Self::stores_of(&val.pts);
        if owners.is_empty() {
            return;
        }
        // A key of its own beside the call's answer site: the node's address plus one.
        let site = self.site_at(
            std::ptr::from_ref(node) as usize + 1,
            super::Origin::Held(d),
        );
        let h = Self::fresh(st, site);
        for k in owners {
            st.slots.entry(k).or_default().insert(
                super::HELD_SLOT,
                Val {
                    pts: [Pt::Store(h)].into(),
                    corr: [h].into(),
                },
            );
        }
    }

    /// Join what a return answers, `pts` in state `s`, into the function's answer.
    pub(super) fn answer_with(&mut self, s: &State, pts: &Pts) {
        self.answer.summary = self.answer.summary.join(self.summary_of(pts));
        self.answer.holds |= Self::holds_own(s, pts);
        self.answer.null |= pts.contains(&Pt::Null);
        self.capture_answer(pts);
        self.value_answer(pts);
        self.buffer_answer();
        self.parameter_answer(pts);
        self.list_beside_buffer(pts);
    }

    /// Is this body one a call through a function value reaches: a lambda, a function's value
    /// body `__vb_…`, or a function some body takes as a value itself (one with a value body is
    /// named by that one there)?
    fn reached_by_value(&self) -> bool {
        let def = self.data.def(self.d_nr);
        def.name.starts_with("__vb_")
            || def.name.starts_with("n___lambda") && !def.is_copied_body()
            || self
                .ops
                .taken_as_values
                .get_or_init(|| crate::scopes::functions_taken_as_values(self.data))
                .binary_search(&self.d_nr)
                .is_ok()
    }

    /// `@FR-O-Buffer` — a body a call through a value reaches answers its vector in the buffer
    /// the call hands it, or null: the caller holds one list, and a list of the body's own beside
    /// it is released by nobody.  `LOFT_RECORDS_NO_LIST_BESIDE_BUFFER=1` stays silent.
    fn list_beside_buffer(&mut self, pts: &Pts) {
        let def = self.data.def(self.d_nr);
        if !self.reached_by_value()
            || def.returned_ref
            || def.hidden_return_buffer_attr().is_none()
            || !matches!(def.returned.base(), crate::data::Type::Vector(..))
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_LIST_BESIDE_BUFFER").is_some())
        {
            return;
        }
        let Some(site) = pts.iter().find_map(|p| match p {
            Pt::Store(k)
                if !matches!(
                    self.sites[k.site as usize].origin,
                    Some(super::Origin::MintInto(_))
                ) =>
            {
                Some(k.site)
            }
            _ => None,
        }) else {
            return;
        };
        let detail = "a call through a function value reaches this body, and it answers a list of \
                      its own beside the buffer the call handed it: one of the two is never released"
            .to_string();
        self.caller_contract_found.insert(super::Finding {
            kind: "leak",
            site,
            detail: detail.clone(),
        });
        self.find("leak", site, detail);
    }

    /// `@FR-F-Ret`, `@FR-O-Buffer` — a function that delivers its vector into the caller's buffer
    /// answers that buffer or null, never a list a parameter brought in: the caller releases what
    /// comes back, and an absent element answered as it stands still names the list it lies in.
    /// A signature that names the parameter says the answer is a view.
    /// `LOFT_RECORDS_NO_PARAMETER_ANSWER=1` stays silent.
    fn parameter_answer(&mut self, pts: &Pts) {
        let def = self.data.def(self.d_nr);
        let def_body = self.data.body(self.d_nr);
        if def.hidden_return_buffer_attr().is_none()
            || !matches!(def.returned.base(), crate::data::Type::Vector(_, _))
            || def.returns_borrowed_view()
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_PARAMETER_ANSWER").is_some())
        {
            return;
        }
        let declared: Vec<u16> = def
            .attributes()
            .iter()
            .filter(|p| !p.hidden)
            .map(|p| def_body.variables.var(p.var_name()))
            .collect();
        let Some(x) = pts.iter().find_map(|p| match p {
            Pt::Param(x) | Pt::Slot(x, _) if declared.contains(x) => Some(*x),
            _ => None,
        }) else {
            return;
        };
        let name = self.var_name(x);
        self.find(
            "parameter-answer",
            u32::MAX,
            format!(
                "a return answers a list of the parameter `{name}` where the function delivers into \
                 its buffer: the caller releases it"
            ),
        );
    }

    /// `@FR-F-Ret`, `@FR-O-Buffer` — a function's hidden return buffer is the caller's store of
    /// the answer's record: the variable it names never holds a record of another definition
    /// (`Data::another_record`).  One that does was renamed onto the buffer from a local of
    /// another type, so the function writes another layout into the caller's store and its
    /// displaced free releases a store the caller owns.  Asked of the definition, once per
    /// function (a finding is keyed by its text).  `LOFT_RECORDS_NO_BUFFER_TYPE=1` stays silent.
    fn buffer_answer(&mut self) {
        let def = self.data.def(self.d_nr);
        let def_body = self.data.body(self.d_nr);
        let Some(a) = def.hidden_return_buffer_attr() else {
            return;
        };
        let v = def_body.variables.var(def.attributes[a].var_name());
        if v == u16::MAX
            || !self
                .data
                .another_record(def_body.variables.tp(v), &def.returned)
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_BUFFER_TYPE").is_some())
        {
            return;
        }
        let name_of = |t: &crate::data::Type| {
            t.heap_def_nr()
                .map_or_else(String::new, |d| self.data.def(d).name.clone())
        };
        let detail = format!(
            "the return buffer holds a `{}` where the answer is a `{}`: the caller's store gets \
             another layout, and its displaced free releases a store the caller owns",
            name_of(def_body.variables.tp(v)),
            name_of(&def.returned)
        );
        self.caller_contract_found.insert(super::Finding {
            kind: "wrong-end",
            site: u32::MAX,
            detail: detail.clone(),
        });
        self.find("wrong-end", u32::MAX, detail);
    }

    /// `@FR-O-Opaque`, @PLN239 P4 S7 — a function a call through a value reaches (a lambda, or
    /// a function's value body `__vb_…`) answers a record (or an enum whose variants hold fields)
    /// in the buffer the call hands it, never
    /// a store one of its parameters holds: the caller of the value frees what it answers
    /// (`variants::value_call_answers_owned`), and the parameter's owner would free it again.
    /// A vector is copied into the buffer where its return is lowered, after the IR read here,
    /// so it is not judged; a keyed answer has its own half ([`Self::capture_answer`]); a place
    /// return answers a place.  `LOFT_RECORDS_NO_VALUE_ANSWER=1` stays silent.
    fn value_answer(&mut self, pts: &Pts) {
        let def = self.data.def(self.d_nr);
        let def_body = self.data.body(self.d_nr);
        let reached = self.reached_by_value();
        // A destructuring `par` loop's wrapper is reached by its queue alone, which frees an
        // answer only where the compiler says it is the queue's (`@FR-O-Opaque`).
        let queue_only = def.name.starts_with("__vb___par_destructure_w_")
            && !crate::variants::worker_answers_its_own(self.data, self.d_nr);
        let answer = def.returned.peel_optional().0.base();
        if !reached
            || queue_only
            || def.returned_ref
            || !crate::variants::answers_a_store(answer)
            || matches!(answer, crate::data::Type::Vector(..))
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_VALUE_ANSWER").is_some())
        {
            return;
        }
        let buffer = def
            .hidden_return_buffer_attr()
            .map(|a| def_body.variables.var(def.attributes[a].var_name()));
        let Some(p) = pts.iter().find_map(|p| match p {
            Pt::Param(i) | Pt::Slot(i, _) if Some(*i) != buffer => Some(*i),
            _ => None,
        }) else {
            return;
        };
        let name = self.var_name(p);
        let site = self.note_site();
        let detail = format!(
            "a call through a function value reaches this body, and it answers a store \
             `{name}` holds: the caller frees the answer, and `{name}`'s owner frees it again"
        );
        self.caller_contract_found.insert(super::Finding {
            kind: "wrong-end",
            site,
            detail: detail.clone(),
        });
        self.find("wrong-end", site, detail);
    }

    /// `@FR-H-Free`, @PLN239 P4 S7 — a lambda whose answer is a keyed collection answers a
    /// store of its own or one of its arguments', never one its closure record holds: a call
    /// through the value frees what it answers unless that is an argument's
    /// (`use_analysis::value_call_witnesses`), and the closure's capture would then be freed
    /// once there and again with the closure.  `LOFT_RECORDS_NO_CAPTURE_ANSWER=1` stays silent.
    fn capture_answer(&mut self, pts: &Pts) {
        let def = self.data.def(self.d_nr);
        let def_body = self.data.body(self.d_nr);
        if !crate::parser::vectors::is_keyed(def.returned.base())
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_CAPTURE_ANSWER").is_some())
        {
            return;
        }
        let Some(c) = self
            .params
            .iter()
            .copied()
            .find(|&v| def_body.variables.label(v) == "__closure")
        else {
            return;
        };
        if pts
            .iter()
            .any(|p| matches!(p, Pt::Param(i) | Pt::Slot(i, _) if *i == c))
        {
            let site = self.note_site();
            self.find(
                "wrong-end",
                site,
                "the lambda answers a keyed collection its closure captured: a call through the \
                 value frees it, and the closure frees it again"
                    .to_string(),
            );
        }
    }

    /// The stores a call's answer `x` names holds for its callee (`held_by_answer`).
    pub(super) fn held_in_answer(st: &State, x: u16) -> Vec<SKey> {
        let mut out = Vec::new();
        for k in Self::stores_of(&Self::pts(st, x)) {
            if let Some(v) = st.slots.get(&k).and_then(|m| m.get(&super::HELD_SLOT)) {
                for h in Self::stores_of(&v.pts) {
                    if !out.contains(&h) {
                        out.push(h);
                    }
                }
            }
        }
        out
    }

    /// `@FR-L-CapOwn` — the free of `x`, whose store holds `held` for a callee: a held store
    /// no path released before it (the answer's cascade, `end_slots`) is lost with the
    /// record that held it.  A cascade that ran on some path is the release, since `x` is
    /// null on the others (a guarded `if x { <T>_OpDropAll(x) }` before `OpFreeRef(x)`).
    pub(super) fn end_held(&mut self, st: &mut State, x: u16, held: &[SKey]) {
        for &h in held {
            let Some(info) = st.stores.get_mut(&h) else {
                continue;
            };
            if !info.has(LIVE) {
                continue;
            }
            let never_ended = !info.has(ENDED);
            info.status = (info.status & !LIVE) | ENDED;
            info.live.clear();
            info.alts.clear();
            if never_ended {
                let name = self.var_name(x);
                self.find(
                    "leak",
                    h.site,
                    format!("`{name}` is freed and no cascade released what its record holds"),
                );
            }
        }
    }

    pub(super) fn hand_on(st: &mut State, val: &Val) {
        uncover_all(st, &val.pts);
        let single = val.pts.len() == 1;
        let mut records = Vec::new();
        for k in Self::stores_of(&val.pts) {
            if st.slots.contains_key(&k) {
                records.push(k);
            }
            if let Some(info) = st.stores.get_mut(&k)
                && info.status & LIVE != 0
            {
                if single || val.corr.contains(&k) {
                    info.status = (info.status & !LIVE) | HANDED;
                    info.live.clear();
                    info.alts.clear();
                } else {
                    info.status |= HANDED;
                }
            }
        }
        // A fn field's record lives in its host's store: where that store leaves, the record
        // leaves with it, and so do the stores it holds.
        if field_record_holds() {
            // …and a closure record handed on itself leaves with what its variable holds.
            let mut gone: Vec<u16> = st
                .field_captures
                .keys()
                .copied()
                .filter(|w| {
                    Self::stores_of(&Self::pts(st, *w))
                        .iter()
                        .any(|k| val.pts.contains(&Pt::Store(*k)))
                })
                .collect();
            // Only a record the value certainly names: a returned fn-ref that may be a plain
            // lambda on some run hands no record on there.
            let certain: Vec<SKey> = records
                .iter()
                .copied()
                .filter(|k| single || val.corr.contains(k))
                .collect();
            for (&v, p) in &st.vars {
                if certain.iter().any(|k| p.contains(&Pt::Store(*k))) && !gone.contains(&v) {
                    gone.push(v);
                }
            }
            for info in st.stores.values_mut() {
                for w in &gone {
                    if info.has(LIVE) && info.live.contains(w) {
                        info.handed_by.insert(*w);
                    }
                }
            }
        }
        // A store no variable names, held only in the slots of records this value certainly
        // hands on, leaves with them on every path where it is live: the records' model knows
        // no other holder of it.
        let sole: BTreeSet<SKey> = if slot_sole_holder() {
            let certain: Vec<SKey> = records
                .iter()
                .copied()
                .filter(|k| single || val.corr.contains(k))
                .collect();
            let held: BTreeSet<SKey> = certain
                .iter()
                .filter_map(|r| st.slots.get(r))
                .flat_map(|m| m.values().flat_map(|v| Self::stores_of(&v.pts)))
                .collect();
            held.into_iter()
                .filter(|k| {
                    let info = info_of(st, *k);
                    info.live.is_empty()
                        && info.alts.is_empty()
                        && !st.vars.values().any(|p| p.contains(&Pt::Store(*k)))
                        && !st
                            .field_captures
                            .values()
                            .any(|p| p.contains(&Pt::Store(*k)))
                        && st.slots.iter().all(|(r, m)| {
                            certain.contains(r)
                                || !m.values().any(|v| v.pts.contains(&Pt::Store(*k)))
                        })
                })
                .collect()
        } else {
            BTreeSet::new()
        };
        // A closure record that leaves takes what its slots hold with it (`@FR-L-CapOne`).
        for k in records {
            if let Some(m) = st.slots.remove(&k) {
                super::pairs::forget_store(st, k);
                let src = st.slot_src.remove(&k).unwrap_or_default();
                for (off, mut v) in m {
                    v.corr.extend(
                        Self::stores_of(&v.pts)
                            .into_iter()
                            .filter(|c| sole.contains(c)),
                    );
                    Self::hand_on_var(st, src.get(&off).copied(), &v);
                }
            }
        }
    }

    /// What leaves the frame at an exit — `value`, handed back from the variable `answer`
    /// when it is one, and every parameter — still naming a store the frame released.
    pub(super) fn leaving(&mut self, s: &State, value: &Val, answer: Option<u16>) {
        self.leaving_captures(s, value);
        self.leaving_points(s, value, answer);
        self.answer_claims_made(value);
    }

    /// A record or vector answer whose signature says the call MADE it — no return buffer and
    /// no deps — is released by every caller as a store of its own.  Handing back a store a
    /// parameter brought in, or one a parameter's slot names (a capture read off `__closure`),
    /// ends the caller's store a second time (`@FR-G-Mono`, `@FR-H-FreeTwice`; loft#2883's
    /// generic lambda instance answered its capture so).
    fn answer_claims_made(&mut self, value: &Val) {
        let def = self.data.def(self.d_nr);
        let def_body = self.data.body(self.d_nr);
        // A nullable record answer (`-> S?`, in either spelling) has a delivery of its own,
        // which its callers read by store identity: its signature makes no such claim.
        if def.returned_ref
            || self.data.nullable_struct_payload(def.returned()).is_some()
            || matches!(def.returned(), crate::data::Type::Optional(_))
            || !def.returned().takes_ret_buffer()
            || !def.returned().depend().is_empty()
            || def.attr_names.contains_key("__retbuf")
        {
            return;
        }
        let vars = def_body.variables();
        let borrowed = value.pts.iter().find_map(|pt| match pt {
            Pt::Param(p) | Pt::Slot(p, _)
                if !vars.label(*p).starts_with("__") || vars.label(*p) == "__closure" =>
            {
                Some(*p)
            }
            _ => None,
        });
        if let Some(p) = borrowed {
            let name = self.var_name(p);
            self.find(
                "wrong-end",
                u32::MAX,
                format!(
                    "the answer is `{name}`'s store, or one it names, while the signature says the \
                     call made it: the caller releases it as its own"
                ),
            );
        }
    }

    /// A closure record the function hands back takes what its slots hold to the caller, which
    /// calls it there: a capture whose store this frame already released — ended on every path
    /// where it exists — is read after its end by the caller (`@FR-L-CapOwn`; loft#2210's
    /// owner-slot hand-off under `LOFT_NO_WRITE_OUT_NCC_ARM`).  Records inside records are
    /// followed through their own slots.
    fn leaving_captures(&mut self, s: &State, value: &Val) {
        let mut todo: Vec<SKey> = Self::stores_of(&value.pts);
        let mut seen: BTreeSet<SKey> = BTreeSet::new();
        while let Some(rec) = todo.pop() {
            if !seen.insert(rec) {
                continue;
            }
            let Some(m) = s.slots.get(&rec) else {
                continue;
            };
            for slot in m.values() {
                for k in Self::stores_of(&slot.pts) {
                    let info = info_of(s, k);
                    if info.has(ENDED) && !info.has(LIVE) && !info.has(HANDED) {
                        self.find(
                            "use-after-end",
                            k.site,
                            "a closure record handed back captures a store this frame already \
                             released: the caller reads it through the closure"
                                .to_string(),
                        );
                    }
                    if s.slots.contains_key(&k) {
                        todo.push(k);
                    }
                }
            }
        }
    }

    /// A holder that outlives the frame — a parameter, the return buffer among them, or the
    /// variable handed back — keeps the references written into it: one naming a record whose
    /// store this frame ended on every path is read after its end by the caller
    /// (`@FR-H-RefHome`).  A return buffer the answer is not in holds nothing the caller reads:
    /// it only releases it.
    fn leaving_points(&mut self, s: &State, value: &Val, answer: Option<u16>) {
        // The callee half: the references of a parameter copied into another parameter, which
        // the caller reads as a copy between the two arguments (`Run::carries`).
        for (to, &p) in self.params.iter().enumerate() {
            for &q in s.carried.get(&p).into_iter().flatten() {
                if q != p
                    && let Some(from) = self.params.iter().position(|&x| x == q)
                    && let (Ok(from), Ok(to)) = (u16::try_from(from), u16::try_from(to))
                {
                    self.carries_out.insert((from, to));
                }
            }
        }
        // …and a parameter's own record a reference in another parameter names: the caller
        // reads it as a link between the two arguments (`Carries::links`).
        if super::helper_links() {
            for (to, &h) in self.params.iter().enumerate() {
                for &q in s.linked.get(&h).into_iter().flatten() {
                    if q != h
                        && let Some(from) = self.params.iter().position(|&x| x == q)
                        && let (Ok(from), Ok(to)) = (u16::try_from(from), u16::try_from(to))
                    {
                        self.links_out.insert((from, to));
                    }
                }
            }
        }
        let attrs = self.data.def(self.d_nr).attributes();
        let left_behind = |i: usize, p: u16| {
            attrs.get(i).is_some_and(|a| a.hidden)
                && !value.pts.contains(&Pt::Unknown)
                && Self::pts(s, p).is_disjoint(&value.pts)
        };
        let params = self.params.iter().enumerate();
        let read = params.filter(|(i, p)| !left_behind(*i, **p));
        let holders: Vec<u16> = read.map(|(_, p)| *p).chain(answer).collect();
        for h in holders {
            for k in Self::stores_of(&s.points.get(&h).cloned().unwrap_or_default()) {
                let info = info_of(s, k);
                if info.has(ENDED) && !info.has(LIVE) && !info.has(HANDED) {
                    let name = self.var_name(h);
                    let detail = format!(
                        "`{name}` leaves the function with a reference to a record whose \
                         store this frame released: the caller reads it after its end"
                    );
                    self.points_found.insert(Finding {
                        kind: "use-after-end",
                        site: k.site,
                        detail: detail.clone(),
                    });
                    self.find("use-after-end", k.site, detail);
                }
            }
        }
    }

    /// `@FR-O-Complete`, `@FR-C-Arms` — the arms of a `parallel` block, each on a worker of its own.
    /// An arm is a call of a function that is followed as any other is (`scopes::arm_bodies`).  An
    /// arm still written out in this body makes values no release is placed for.
    pub(super) fn par_arms(&mut self, arms: &[Value]) {
        for arm in arms {
            if !matches!(arm.unspan(), Value::Call(..)) {
                self.find(
                    "leak",
                    u32::MAX,
                    "what an arm of a `parallel` block makes has no release".to_string(),
                );
            }
        }
    }

    fn par_left(&mut self, how: &str) {
        let detail = format!("a path reaches {how} with the results of a `par` loop standing");
        self.par_left_found.insert(super::Finding {
            kind: "leak",
            site: u32::MAX,
            detail: detail.clone(),
        });
        self.find("leak", u32::MAX, detail);
    }

    /// Every store that may still be live at an exit is a leak; the graphs judge the same exit
    /// (`shapes_exit`).
    pub(super) fn exit(&mut self, st: &mut State, how: &str) {
        self.shapes_exit(st);
        let st: &State = st;
        if self.traced {
            self.trace(&Value::Text(format!("exit: {how}")), st);
        }
        // `@FR-O-Complete`, loft#3054: an exit that leaves a `par` loop drops its results.
        if !st.par_open.is_empty() {
            self.par_left(how);
        }
        // A store a HIDDEN buffer parameter holds (`OpDatabase(__retbuf)`, `Origin::MintInto`)
        // goes back to the caller through that buffer, which the caller releases: no leak of
        // this frame's.  Without this, minting there read as a leak at every exit where the
        // answer was not followed into the return (`LOFT_RECORDS_NO_HIDDEN_PARAM_MINT`'s mint;
        // `pc(x) -> Node?` answering a literal arm's copy).  `LOFT_RECORDS_NO_BUFFER_HANDS_BACK=1`
        // reports it.
        let buffer_params: Vec<u16> =
            if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_BUFFER_HANDS_BACK").is_some()) {
                Vec::new()
            } else {
                let attrs = self.data.def(self.d_nr).attributes();
                self.params
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| attrs.get(*i).is_some_and(|a| a.hidden))
                    .map(|(_, p)| *p)
                    .collect()
            };
        for (k, info) in &st.stores {
            if !info.has(LIVE) || !info.live.is_disjoint(&info.handed_by) {
                continue;
            }
            if buffer_params
                .iter()
                .any(|b| st.vars.get(b).is_some_and(|p| p.contains(&Pt::Store(*k))))
            {
                continue;
            }
            let holders: Vec<String> = st
                .vars
                .iter()
                .filter(|(_, p)| p.contains(&Pt::Store(*k)))
                .map(|(v, _)| format!("`{}`", self.var_name(*v)))
                .collect();
            let held = if holders.is_empty() {
                "nothing".to_string()
            } else {
                holders.join(", ")
            };
            self.find(
                "leak",
                k.site,
                format!("a path reaches {how} with the store live, held by {held}"),
            );
        }
    }

    /// Drop what no later step can observe: a store that cannot be live any more once no
    /// variable (or outer closure record's `<fn>__clos` slot) names it.
    pub(super) fn normalize(&self, st: &mut State) {
        let mut named: BTreeSet<SKey> = st.vars.values().flat_map(Self::stores_of).collect();
        // A store only a waiting block value names is reachable through the local that value
        // is bound to: an ended one kept, a bind of it reads as an alias made after its end
        // (`LOFT_RECORDS_NO_PENDING_VALUE=1` drops it as before).
        if !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_PENDING_VALUE").is_some()) {
            named.extend(self.pending.iter().flat_map(Self::stores_of));
        }
        // A store a holder's stored reference names is read through that holder later
        // (`@FR-H-RefHome`, `use_points`), also past the join of a path that made no such store.
        if pointed_store_kept() {
            named.extend(st.points.values().flat_map(Self::stores_of));
        }
        let mut queue: Vec<SKey> = named.iter().copied().collect();
        let mut i = 0;
        while i < queue.len() {
            let r = queue[i];
            i += 1;
            if let Some(m) = st.slots.get(&r) {
                for v in m.values() {
                    for k in Self::stores_of(&v.pts) {
                        // `@FR-L-CapOwn` — a store a named record's slot holds is reachable
                        // through it, a record or not: kept once ended, a second release
                        // through another record holding it (a copy of a record whose closure
                        // captured it, loft#2879) reads as the double end it is.
                        // `LOFT_RECORDS_NO_SLOT_STORE_KEPT=1` keeps only the record ones.
                        let leaf = !st.slots.contains_key(&k);
                        if leaf && slot_store_kept() {
                            named.insert(k);
                        } else if !leaf && named.insert(k) {
                            queue.push(k);
                        }
                    }
                }
            }
        }
        st.stores
            .retain(|k, s| s.status & LIVE != 0 || named.contains(k));
    }
}

/// [`Run::normalize`] keeps an ended store a named record's slot holds; off with
/// `LOFT_RECORDS_NO_SLOT_STORE_KEPT=1`.
fn slot_store_kept() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_SLOT_STORE_KEPT").is_some())
}

/// [`Run::normalize`] keeps an ended store that a holder's stored reference names; off with
/// `LOFT_RECORDS_NO_POINTED_STORE_KEPT=1`.
fn pointed_store_kept() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_POINTED_STORE_KEPT").is_some())
}

/// Does function `d` write a closure through its `&` parameter `i` on every run, itself or by a
/// call it hands that parameter to?  A write inside a branch or a loop answers no: whether it leaves
/// a closure behind is a fact of the run.  `asked` are the functions being answered
/// already.
fn writes_closure(data: &crate::data::Data, d: u32, i: usize, asked: &mut Vec<u32>) -> bool {
    let def_body = data.body(d);
    let Ok(link) = u16::try_from(i) else {
        return false;
    };
    if asked.contains(&d)
        || !def_body.variables.is_argument(link)
        || !matches!(def_body.variables.tp(link).base(), crate::data::Type::RefVar(inner)
            if matches!(inner.base(), crate::data::Type::Function(..)))
    {
        return false;
    }
    let Value::Block(body) = def_body.code.unspan() else {
        return false;
    };
    asked.push(d);
    let hit = body.operators.iter().any(|n| match n.unspan() {
        Value::Set(x, _) => *x == link,
        Value::Call(callee, args) if !data.def(*callee).name().starts_with("Op") => {
            args.iter().enumerate().any(|(at, a)| {
                matches!(a.unspan(), Value::Var(v) if *v == link)
                    && writes_closure(data, *callee, at, asked)
            })
        }
        _ => false,
    });
    asked.pop();
    hit
}

fn is_link(vars: &crate::variables::Function, w: u16) -> bool {
    matches!(vars.tp(w).base(), crate::data::Type::RefVar(_))
}

/// May `d` write a closure through its `&` parameter `i`, on some run?
fn may_write_closure(data: &crate::data::Data, d: u32, i: usize, asked: &mut Vec<u32>) -> bool {
    let def_body = data.body(d);
    let Ok(link) = u16::try_from(i) else {
        return false;
    };
    if asked.contains(&d)
        || !def_body.variables.is_argument(link)
        || !matches!(def_body.variables.tp(link).base(), crate::data::Type::RefVar(inner)
            if matches!(inner.base(), crate::data::Type::Function(..)))
    {
        return false;
    }
    asked.push(d);
    let hit = def_body.code.any_node(&mut |n| match n {
        Value::Set(x, _) => *x == link,
        Value::Call(callee, args) if !data.def(*callee).name().starts_with("Op") => {
            args.iter().enumerate().any(|(at, a)| {
                matches!(a.unspan(), Value::Var(v) if *v == link)
                    && may_write_closure(data, *callee, at, asked)
            })
        }
        _ => false,
    });
    asked.pop();
    hit
}

impl Run<'_> {
    /// `@FR-L-CapOwn` — a call that writes a closure through its `&` argument: nothing
    /// releases the one the caller's name held, which no other name of the frame has.
    /// `LOFT_RECORDS_NO_WRITTEN_CLOSURE=1` reads the call as writing none.
    pub(super) fn closures_written(&mut self, s: &mut State, d: u32, args: &[Value]) {
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_WRITTEN_CLOSURE").is_some()) {
            return;
        }
        for (i, a) in args.iter().enumerate() {
            let Value::Call(op, of) = a.unspan() else {
                continue;
            };
            if self.data.def(*op).name() != "OpCreateStack"
                || !may_write_closure(self.data, d, i, &mut Vec::new())
            {
                continue;
            }
            let Some(Value::Var(w)) = of.first().map(Value::unspan) else {
                continue;
            };
            let held = Self::pts(s, *w);
            // A twin that releases what the name held (`@rl<mask>`) leaves nothing behind.
            let released = self.data.def(d).releases_param(i);
            for k in Self::stores_of(&held).into_iter().filter(|_| !released) {
                let elsewhere = s
                    .vars
                    .iter()
                    .any(|(v, p)| v != w && p.contains(&Pt::Store(k)));
                if !info_of(s, k).has(LIVE) || elsewhere {
                    continue;
                }
                let name = self.var_name(*w);
                let detail = format!(
                    "`{name}` is given another closure through a `&` argument, and nothing \
                     releases the one it held"
                );
                self.sibling_write_found.insert(Finding {
                    kind: "leak",
                    site: k.site,
                    detail: detail.clone(),
                });
                self.find("leak", k.site, detail);
            }
            // A write on some runs leaves the name with the one closure or the other.
            if !writes_closure(self.data, d, i, &mut Vec::new()) {
                continue;
            }
            // What it holds now, the callee made or was given: this frame does not know.
            Self::hand_on(
                s,
                &Val {
                    pts: held,
                    corr: BTreeSet::new(),
                },
            );
            // One it made itself, handed no closure to give, is a store of this frame's from here on.
            let vars = &self.data.body(self.d_nr).variables;
            let given = args
                .iter()
                .enumerate()
                .any(|(j, a)| j != i && crate::scopes::value_may_carry_fnref(a, vars, self.data));
            if given || released || is_link(vars, *w) {
                self.bind(s, *w, &Val::null());
                continue;
            }
            let site = self.site(a, super::Origin::Mint);
            let k = Self::fresh(s, site);
            if let Some(info) = s.stores.get_mut(&k) {
                info.live.insert(*w);
                if let Some(c) = info.cover.as_mut() {
                    c.insert(*w);
                }
            }
            self.bind(
                s,
                *w,
                &Val {
                    pts: [Pt::Store(k)].into(),
                    corr: BTreeSet::new(),
                },
            );
        }
    }

    /// `@FR-L-CapOwn` — a call that puts a closure it is handed in a struct: the struct
    /// names that closure's store and does not own it.  `to` is the local the call is bound to,
    /// where the struct is its answer.  `LOFT_RECORDS_NO_PUT_CLOSURE=1` reads the struct as naming
    /// none.
    pub(super) fn closures_put(&self, s: &mut State, d: u32, args: &[Value], to: Option<u16>) {
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_PUT_CLOSURE").is_some()) {
            return;
        }
        let vars = &self.data.body(self.d_nr).variables;
        let hands = |a: &Value| {
            Self::tail_var(a).filter(|&v| {
                v < vars.count() && matches!(vars.tp(v).base(), crate::data::Type::Function(..))
            })
        };
        if !args.iter().any(|a| hands(a).is_some()) {
            return;
        }
        for h in crate::scopes::held_by(self.data, d) {
            let Some(f) = args.get(h.closure).and_then(hands) else {
                continue;
            };
            let answered = self.data.def(d).attributes()[h.holder].hidden;
            let holder = if answered {
                to.or_else(|| self.holder_root(args.get(h.holder)))
            } else {
                match args.get(h.holder).map(Value::unspan) {
                    Some(Value::Call(_, of)) => self.holder_root(of.first()),
                    place => self.holder_root(place),
                }
            };
            if let Some(holder) = holder {
                let held: Pts = Self::stores_of(&Self::pts(s, f))
                    .into_iter()
                    .map(Pt::Store)
                    .collect();
                s.points.entry(holder).or_default().extend(held);
            }
        }
    }
}

impl Run<'_> {
    /// `@FR-L-CapOwn` — `x = nest(f)`: the closure `x` holds keeps the one of `f` behind another
    /// closure.  It names that store and does not own it, so a call through `x` after its end is
    /// a read after the end.  One a moved variant takes over is not the caller's any more.
    /// `LOFT_RECORDS_NO_DEEP_CLOSURE=1` reads the answer as naming none.
    pub(super) fn closures_deep(&self, s: &mut State, d: u32, args: &[Value], x: u16) {
        let def = self.data.def(d);
        if !matches!(def.returned().base(), crate::data::Type::Function(..))
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_DEEP_CLOSURE").is_some())
        {
            return;
        }
        let vars = &self.data.body(self.d_nr).variables;
        let moved = def.moved_params();
        for (i, a) in args.iter().enumerate() {
            let Some(f) = Self::tail_var(a).filter(|&v| {
                v < vars.count() && matches!(vars.tp(v).base(), crate::data::Type::Function(..))
            }) else {
                continue;
            };
            if (i < 64 && moved & (1 << i) != 0) || !crate::closure_depth::buried(self.data, d, i) {
                continue;
            }
            let held: Pts = Self::stores_of(&Self::pts(s, f))
                .into_iter()
                .map(Pt::Store)
                .collect();
            if !held.is_empty() {
                s.points.entry(x).or_default().extend(held);
            }
        }
    }

    /// What a call of `d` answers.  A closure that keeps the one of an argument behind another is a
    /// store of its own: the callee's body names only what it reaches through that argument, and
    /// reads as the argument handed back.
    pub(super) fn call_summary(&self, d: u32) -> Option<super::Summary> {
        let found = self.summaries.get(&d).copied();
        let def = self.data.def(d);
        let own = matches!(
            found,
            Some(super::Summary::Arg(_) | super::Summary::Args(_) | super::Summary::Join(_))
        ) && matches!(def.returned().base(), crate::data::Type::Function(..))
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_DEEP_CLOSURE").is_some())
            && (0..def.attributes().len()).any(|i| {
                (i >= 64 || def.moved_params() & (1 << i) == 0)
                    && crate::closure_depth::buried(self.data, d, i)
            });
        if own {
            Some(super::Summary::Fresh)
        } else {
            found
        }
    }
}
