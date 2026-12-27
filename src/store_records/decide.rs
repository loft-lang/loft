// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! Branch decisions: what a condition proves about the stores a path holds — live, null, or two
//! names for distinct stores (`OpDistinctStore`) — and the narrowing of each arm's state by it.

use super::{
    ABSENT, BTreeSet, ENDED, HANDED, LIVE, Origin, Pt, Pts, Run, SKey, State, Summary, Value,
    field_record_holds, info_of, join_opt_arms, member_key, rule_out_everywhere, rule_out_holder,
    slot_holders_off, slot_null,
};

impl Run<'_> {
    /// The states the two arms of an `if` on `cond` start from, as (then, else); `None` is
    /// an arm the test rules out.  A test the records cannot read keeps both arms with the
    /// state unchanged, which is sound: narrowing only ever removes paths a test excludes.
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per test shape the records can read; the split is release work (M-file-split)"
    )]
    pub(super) fn decide(&self, cond: &Value, st: State) -> (Option<State>, Option<State>) {
        let both = |st: State| (Some(st.clone()), Some(st));
        match cond.unspan() {
            Value::Boolean(true) => (Some(st), None),
            Value::Var(b) if st.flags.contains_key(b) => {
                if st.flags[b] {
                    (Some(st), None)
                } else {
                    (None, Some(st))
                }
            }
            Value::Boolean(false) => (None, Some(st)),
            Value::Call(op, a) if *op == self.ops.not && a.len() == 1 => {
                let (t, f) = self.decide(&a[0], st);
                (f, t)
            }
            // A condition that is itself a choice: `a && b` and `a || b` lower to this.
            Value::If(c, t, e) => {
                let (ct, cf) = self.decide(c, st);
                let (tt, tf) = ct.map_or((None, None), |s| self.decide(t, s));
                let (et, ef) = cf.map_or((None, None), |s| self.decide(e, s));
                (join_opt_arms(tt, et), join_opt_arms(tf, ef))
            }
            // `OpEqInt(OpGetInt4(x, 0), 0)`: a nullable struct-enum's absent tag, the second half
            // of its null test (`x == null` is `OpRefIsNull(x) || tag(x) == 0`).  The absent side
            // drops a store whose tag this path wrote a present variant into (`State::tagged`: a
            // variant literal's mint), so a rebind under `if cond == null` does not read the
            // record `cond` built on an earlier pass as lost (`LOFT_RECORDS_NO_TAGGED_NULL_TEST=1`
            // keeps it).  `LOFT_RECORDS_TAG_NULL_TEST=1` also drops `x`'s copies — copying an
            // absent field answers null, so no local owns a tag-0 copy — but a copy taken into a
            // return buffer is not told apart yet, and suite B-Copy/a-binding-from-a-value-branch-…
            // then reads one false re-free; so that half stays opt-in.
            Value::Call(op, a)
                if a.len() == 2
                    && self.data.def(*op).name() == "OpEqInt"
                    && matches!(a[1].unspan(), Value::Int(0))
                    && !crate::env_once!(
                        std::env::var_os("LOFT_RECORDS_NO_TAGGED_NULL_TEST").is_some()
                    )
                    && let Value::Call(g, ga) = a[0].unspan()
                    && self.data.def(*g).name() == "OpGetInt4"
                    && matches!(ga.get(1).map(Value::unspan), Some(Value::Int(0)))
                    && let Some(Value::Var(x)) = ga.first().map(Value::unspan)
                    && *x < self.data.def(self.d_nr).variables.count()
                    // A default's holder is typed as the value it is left with (`text as E ?? d`),
                    // so the type says nothing of the null it is asked for.
                    && matches!(
                        self.data.def(self.d_nr).variables.tp(*x).base(),
                        crate::data::Type::Enum(_, true, _)
                    ) =>
            {
                // The absent side: `x` is null, or a record with the absent tag — never a COPY
                // (copying an absent field answers null), but a call's answer through a buffer can
                // be one (`fold(n) -> Own?` answering its buffer marked absent).  So only the copies
                // leave `x` there.  The present side names a store.
                let (_, present) = Self::null_test(*x, st.clone());
                let mut absent = st;
                let keep: Pts = Self::pts(&absent, *x)
                    .into_iter()
                    .filter(|p| match p {
                        Pt::Store(k) => {
                            !absent.tagged.contains(k)
                                && (!copies_never_absent()
                                    || !matches!(
                                        self.sites[k.site as usize].origin,
                                        Some(Origin::Copy)
                                    ))
                        }
                        _ => true,
                    })
                    .collect();
                if keep.is_empty() {
                    (None, present)
                } else {
                    Self::narrow(&mut absent, *x, keep);
                    (Some(absent), present)
                }
            }
            // `OpEqInt(OpConvIntFromEnum(OpGetEnum(x, 0)), 0)`: the same absent-tag test, read
            // off the tag byte as a `__nullable<S>` pick spells it.  Where every store `x` names
            // had a present variant written into its tag on this path (`State::tagged`), the
            // absent side cannot run: the pick of a `Some` literal written through a nullable
            // link (`cur = L { … }`) has no absent arm (`LOFT_RECORDS_NO_ENUM_TAG_TEST=1`
            // follows both).
            Value::Call(op, a)
                if a.len() == 2
                    && self.data.def(*op).name() == "OpEqInt"
                    && matches!(a[1].unspan(), Value::Int(0))
                    && !crate::env_once!(
                        std::env::var_os("LOFT_RECORDS_NO_ENUM_TAG_TEST").is_some()
                    )
                    && let Value::Call(c, ca) = a[0].unspan()
                    && self.data.def(*c).name() == "OpConvIntFromEnum"
                    && let Some(Value::Call(g, ga)) = ca.first().map(Value::unspan)
                    && self.data.def(*g).name() == "OpGetEnum"
                    && matches!(ga.get(1).map(Value::unspan), Some(Value::Int(0)))
                    && let Some(Value::Var(x)) = ga.first().map(Value::unspan)
                    && {
                        let pts = Self::pts(&st, *x);
                        !pts.is_empty()
                            && pts
                                .iter()
                                .all(|p| matches!(p, Pt::Store(k) if st.tagged.contains(k)))
                    } =>
            {
                (None, Some(st))
            }
            Value::Call(op, a) if *op == self.ops.distinct => {
                let (distinct, same) = self.decide_distinct(a, st);
                let (distinct, mut same) = self.pair_arms(a, distinct, same);
                // Where the two are the SAME, every name set holding one holds the other.
                if let (Some(x), Some(w)) =
                    (self.operand_var(a.first()), self.operand_var(a.get(1)))
                    && let Some(s) = &mut same
                {
                    Self::equate(s, x, w);
                }
                // `OpDistinctStore(x, OpGetDbRef(w, off))` with `w` a fn field's record: where
                // they are the SAME, the record's slot names `x`'s store, so the record holds it.
                if let (Some(x), Some(Value::Call(g, ga))) =
                    (self.operand_var(a.first()), a.get(1).map(Value::unspan))
                    && *g == self.ops.get_dbref
                    && let Some(Value::Var(w)) = ga.first().map(Value::unspan)
                    && let Some(s) = &mut same
                    && (s.field_captures.contains_key(w) || self.is_closure_record(*w))
                    && field_record_holds()
                {
                    // Every name of the record holds it: `w`, and a fn-ref holding the same
                    // record (`___clos_1` is nulled where `g` takes it over).
                    let rec = Self::stores_of(&Self::pts(s, *w));
                    let names: Vec<u16> = s
                        .vars
                        .iter()
                        .filter(|(v, p)| {
                            **v == *w || rec.iter().any(|k| p.contains(&Pt::Store(*k)))
                        })
                        .map(|(v, _)| *v)
                        .collect();
                    let x_stores = Self::stores_of(&Self::pts(s, x));
                    // `@FR-L-CapOwn` — the record releases what this slot holds, hooks and all, so
                    // `x` owes none for the elements a call delivered in that store.
                    if let crate::data::Type::Reference(record, _) =
                        self.data.def(self.d_nr).variables.tp(*w).base()
                        && let Some(off) = Self::const_offset(ga.get(1))
                        && self.type_cascade_frees(*record).contains(&off)
                        && !crate::env_once!(
                            std::env::var_os("LOFT_RECORDS_NO_SLOT_OWES_HOOK").is_some()
                        )
                    {
                        for k in &x_stores {
                            s.owed.remove(k);
                        }
                    }
                    let x_is_clos = self.is_closure_record(x);
                    for (&k, info) in &mut s.stores {
                        if !info.has(LIVE) {
                            continue;
                        }
                        if x_stores.contains(&k) || (x_is_clos && info.live.contains(&x)) {
                            info.live.extend(names.iter().copied());
                            for alt in &mut info.alts {
                                alt.extend(names.iter().copied());
                            }
                        } else if x_is_clos {
                            for alt in &mut info.alts {
                                if alt.contains(&x) {
                                    alt.extend(names.iter().copied());
                                }
                            }
                        }
                    }
                }
                (distinct, same)
            }
            // `@FR-G-Own` — an exhausted cursor's latest advance answered null: on the test's
            // true arm a local holding what an advance of `g` answered holds nothing.
            Value::Call(op, a)
                if *op == self.ops.coro_exhausted
                    && let Some(Value::Var(g)) = a.first().map(Value::unspan) =>
            {
                let mut done = st.clone();
                let held: Vec<(u16, Pts)> = done
                    .vars
                    .iter()
                    .filter(|(_, p)| {
                        p.iter().any(|q| {
                            matches!(q, Pt::Store(k)
                                if self.sites[k.site as usize].advances == Some(*g))
                        })
                    })
                    .map(|(v, p)| (*v, p.clone()))
                    .collect();
                for (x, p) in held {
                    let mut to: Pts = p
                        .into_iter()
                        .filter(|q| {
                            !matches!(q, Pt::Store(k)
                                if self.sites[k.site as usize].advances == Some(*g))
                        })
                        .collect();
                    to.insert(Pt::Null);
                    Self::narrow(&mut done, x, to);
                }
                (Some(done), Some(st))
            }
            Value::Call(op, a) if a.len() == 1 => {
                if (*op == self.ops.ref_present || *op == self.ops.ref_is_null)
                    && let Some((present, null)) = self.slot_present_test(&a[0], &st)
                {
                    return if *op == self.ops.ref_present {
                        (present, null)
                    } else {
                        (null, present)
                    };
                }
                // A collection member of a tuple is tested as the variable its key follows
                // (`member_key`).  Only the collection test: a record member's test
                // (`OpConvBoolFromRef(u.0)`) read that way loses the copies a tuple copy
                // (`u = t`) makes of it, and suite N-Shape's tuple-member cell then reads three
                // false `copied-lease` findings.
                let x = match a[0].unspan() {
                    Value::Var(x) => *x,
                    Value::TupleGet(t, i)
                        if exact_null_test() && *op == self.ops.vector_is_null =>
                    {
                        match member_key(*t, *i) {
                            Some(k) => k,
                            None => return both(st),
                        }
                    }
                    _ => return both(st),
                };
                let x = &x;
                // A value that can name nothing but null is null, whoever holds it: a local's
                // null is undecided only because it may be an absent-marked STORE.
                let only_null =
                    exact_null_test() && Self::pts(&st, *x).iter().all(|p| matches!(p, Pt::Null));
                // A call that answered null delivered nothing in the buffer it was handed, so on
                // the null arm no hook is owed for it, decided or not (`maybe(i) ?? [R {}]` in a
                // loop, loft#3133).
                let undelivered = self.answers_only(&st, *x);
                let unowed = |(null, present): (Option<State>, Option<State>)| {
                    let null = null.map(|mut s| {
                        s.owed.retain(|k| !undelivered.contains(k));
                        s
                    });
                    (null, present)
                };
                if *op == self.ops.ref_is_null {
                    unowed(Self::null_test(*x, st))
                } else if *op == self.ops.vector_is_null
                    && (only_null || self.only_call_answers(&st, *x))
                {
                    // A collection a call answered is null only as the null sentinel: a
                    // `-> hash<…>?` hands back no absent-marked store (loft#1150).  A local's
                    // null may be such a store, so for it the test decides nothing.
                    unowed(Self::null_test(*x, st))
                } else if *op == self.ops.vector_is_null {
                    unowed(both(st))
                } else if *op == self.ops.ref_present {
                    // `OpConvBoolFromRef(x)`: true when `x` names a record.  A freed store
                    // still names one, so this is the null test turned round, never a
                    // liveness test.
                    let (null, present) = Self::null_test(*x, st);
                    // A Confined or OneHolder record (`@PLN239` P1c S3, whose cascade this
                    // test guards) is handed to no other name: null, it was never built here
                    // or was released and reset, and its slots hold nothing — what the live
                    // test's dead arm says of every record.
                    let null = if self.plain_records.contains(x) {
                        self.no_record_holds(*x, null)
                    } else {
                        null
                    };
                    (present, null)
                } else if *op == self.ops.store_live {
                    let (live, dead) = Self::live_test(*x, st);
                    (live, self.no_record_holds(*x, dead))
                } else {
                    both(st)
                }
            }
            _ => both(st),
        }
    }

    /// A fn field overwritten while it held the frame's own closure record (a field reset or
    /// set nulls `___clos_N` where the field's old record is it): the record leaves the field, and
    /// the stores it took over at the capture are the frame's again, held by whatever still
    /// names them (`h.f = fn() { v.a }; h.f = id` — the frame then frees `v`).
    pub(super) fn give_back_field_captures(st: &mut State, w: u16) {
        let Some(taken) = st.field_captures.get(&w).cloned() else {
            return;
        };
        for k in Self::stores_of(&taken) {
            let holders: BTreeSet<u16> = st
                .vars
                .iter()
                .filter(|(_, p)| p.len() == 1 && p.contains(&Pt::Store(k)))
                .map(|(v, _)| *v)
                .collect();
            if let Some(info) = st.stores.get_mut(&k)
                && info.has(HANDED)
                && info.captured_by.contains(&w)
            {
                info.status = (info.status & !HANDED) | LIVE;
                info.live = holders;
                info.handed_by.clear();
            }
        }
    }

    /// A closure record variable (`___clos_N`): its capture slots hold stores.
    pub(super) fn is_closure_record(&self, w: u16) -> bool {
        is_record_name(self.data.def(self.d_nr).variables.label(w))
    }

    /// On a path where the record closure record `x` names is not live, its slots hold nothing:
    /// the holder sets naming it do not hold there.  (A NULL `x` says less: the record may have
    /// been handed to a fn-ref and live on.)
    pub(super) fn no_record_holds(&self, x: u16, st: Option<State>) -> Option<State> {
        let mut st = st?;
        if self.is_closure_record(x) && !slot_holders_off() {
            rule_out_everywhere(&mut st, x);
        }
        Some(st)
    }

    /// Does every store `x` may name come from a call's answer?
    pub(super) fn only_call_answers(&self, st: &State, x: u16) -> bool {
        let stores = Self::stores_of(&Self::pts(st, x));
        !stores.is_empty()
            && stores.iter().all(|k| {
                matches!(
                    self.sites[k.site as usize].origin,
                    Some(Origin::Call(_) | Origin::ValueCall(_))
                )
            })
    }

    /// The stores `x` names that no other local does, a call's return buffer apart.
    fn answers_only(&self, st: &State, x: u16) -> Vec<SKey> {
        let vars = &self.data.def(self.d_nr).variables;
        Self::stores_of(&Self::pts(st, x))
            .into_iter()
            .filter(|k| {
                st.vars.iter().all(|(v, p)| {
                    *v == x || !p.contains(&Pt::Store(*k)) || vars.label(*v).starts_with("__ref_")
                })
            })
            .collect()
    }

    /// `OpRefIsNull(x)`, as (null arm, store arm).  Where `x` is null, a store `x` points
    /// into on every path where that store is live is not live, and one it points into on
    /// every path where it is ended is not ended.
    pub(super) fn null_test(x: u16, st: State) -> (Option<State>, Option<State>) {
        let pts = Self::pts(&st, x);
        let may_null = !st.nonnull.contains(&x)
            && pts
                .iter()
                .any(|p| matches!(p, Pt::Null | Pt::Param(_) | Pt::Slot(..) | Pt::Unknown));
        let may_store = pts.iter().any(|p| !matches!(p, Pt::Null));
        let null_arm = may_null
            .then(|| {
                let mut s = st.clone();
                for k in Self::stores_of(&pts) {
                    if let Some(info) = s.stores.get_mut(&k) {
                        rule_out_holder(info, x);
                        // Null on this arm: `x` names none of its stores here.
                        if let Some(sn) = info.stale.as_mut() {
                            sn.remove(&x);
                        }
                        if info.ended.contains(&x) {
                            info.status &= !ENDED;
                            info.ended.clear();
                        }
                        if info.status == 0 {
                            info.status = ABSENT;
                        }
                    }
                }
                s.vars.remove(&x);
                Self::record_null_possible(&mut s, x).then_some(s)
            })
            .flatten();
        let store_arm = may_store
            .then(|| {
                let mut s = st;
                if let Some(p) = s.vars.get_mut(&x) {
                    p.remove(&Pt::Null);
                }
                Self::record_present_possible(&mut s, x).then_some(s)
            })
            .flatten();
        (null_arm, store_arm)
    }

    /// On a path where the closure-record variable `x` names no record: a store live only
    /// where one of its `live_some` records does is not live here once `x` was the last.  `false` when that leaves a store no status — the
    /// path does not happen.
    pub(super) fn record_null_possible(st: &mut State, x: u16) -> bool {
        for info in st.stores.values_mut() {
            if info.has(LIVE) && info.live_some.remove(&x) && info.live_some.is_empty() {
                info.status &= !LIVE;
                info.live.clear();
                info.alts.clear();
                if info.status == 0 {
                    return false;
                }
            }
        }
        true
    }

    /// On a path where the closure-record variable `x` names a record: a store live only
    /// where it is null is not live here.  `false` when that leaves a store no status.
    pub(super) fn record_present_possible(st: &mut State, x: u16) -> bool {
        for info in st.stores.values_mut() {
            if info.has(LIVE) && info.live_null.contains(&x) {
                info.status &= !LIVE;
                info.live.clear();
                info.alts.clear();
                info.live_null.clear();
                if info.status == 0 {
                    return false;
                }
            }
        }
        true
    }

    /// `OpStoreLive(x)` (`@FR-L-CapOwn`'s guard): is the store `x` names still allocated?
    /// A store handed on keeps both answers: its new holder may or may not have freed it.
    pub(super) fn live_test(x: u16, st: State) -> (Option<State>, Option<State>) {
        let pts = Self::pts(&st, x);
        let followed = !pts
            .iter()
            .any(|p| matches!(p, Pt::Param(_) | Pt::Slot(..) | Pt::Unknown));
        let stores: Vec<SKey> = Self::stores_of(&pts).into_iter().collect();
        // Live: `x` names a store, and that store is live or handed on.
        let live_arm = {
            let mut s = st.clone();
            if let Some(p) = s.vars.get_mut(&x) {
                p.remove(&Pt::Null);
            }
            let mut possible = !followed || !stores.is_empty();
            for k in &stores {
                if let Some(info) = s.stores.get_mut(k) {
                    let only = followed && stores.len() == 1;
                    if only || info.ended.contains(&x) {
                        info.status &= !(ENDED | ABSENT);
                        info.ended.clear();
                    }
                    if only && info.status == 0 {
                        possible = false;
                    }
                }
            }
            if !Self::record_present_possible(&mut s, x) {
                possible = false;
            }
            possible.then_some(s)
        };
        // Not live: `x` is null, or the store it names has ended (or was never made).
        let dead_arm = {
            let mut s = st;
            let mut possible = !followed || pts.contains(&Pt::Null) || stores.is_empty();
            for k in &stores {
                if let Some(info) = s.stores.get_mut(k) {
                    rule_out_holder(info, x);
                    if info.status & !LIVE != 0 {
                        possible = true;
                    }
                    if info.status == 0 {
                        info.status = ABSENT;
                    }
                } else {
                    possible = true;
                }
            }
            // Where no store `x` names can have ended, the dead arm is `x` null.
            let as_null = followed && stores.iter().all(|k| info_of(&s, *k).status & !ABSENT == 0);
            if as_null && !Self::record_null_possible(&mut s, x) {
                possible = false;
            }
            possible.then_some(s)
        };
        (live_arm, dead_arm)
    }

    /// The variable whose value `val` is on every path where that variable names a store: a
    /// plain read or an alias (`OpRefAlias`), or a call answering an argument's store as it
    /// is (`Arg`, or `Buf` where the buffer it is handed names one).
    pub(super) fn copied_from(&self, val: &Value) -> Option<u16> {
        match val.unspan() {
            Value::Var(y) => Some(*y),
            Value::Call(d, args)
                if (*d as usize) < self.data.definitions.len()
                    && self.data.def(*d).name() == "OpRefAlias" =>
            {
                Self::first_var(args, 0)
            }
            Value::Call(d, args) => match self.summaries.get(d) {
                Some(Summary::Arg(i) | Summary::Buf(i)) => Self::first_var(args, *i as usize),
                // `@FR-R-HostStore`: a callee handed a STORE buffer answers in that store.
                Some(Summary::Join(i)) => match args.get(*i as usize).map(Value::unspan) {
                    Some(Value::Call(sb, a)) if self.data.def(*sb).name() == "OpStoreBuf" => {
                        Self::first_var(a, 0)
                    }
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        }
    }

    /// `dst` now names what `src` names wherever `src` names a store: an alternative holding
    /// `src` holds `dst` as well.
    pub(super) fn copy_alts(st: &mut State, dst: u16, src: u16) {
        for info in st.stores.values_mut() {
            for a in &mut info.alts {
                if a.contains(&src) {
                    a.insert(dst);
                }
            }
        }
    }

    /// On a path where `x` and `w` name one store: a must-holder set or an alternative
    /// holding either holds both.
    pub(super) fn equate(st: &mut State, x: u16, w: u16) {
        for info in st.stores.values_mut() {
            if !info.has(LIVE) {
                continue;
            }
            if info.live.contains(&x) || info.live.contains(&w) {
                info.live.insert(x);
                info.live.insert(w);
            }
            for a in &mut info.alts {
                if a.contains(&x) || a.contains(&w) {
                    a.insert(x);
                    a.insert(w);
                }
            }
        }
    }

    /// The variable an `OpDistinctStore` operand names a store through: the variable itself,
    /// or a fn-ref whose closure record it is (`OpFnRefClosure(g)`).
    pub(super) fn operand_var(&self, v: Option<&Value>) -> Option<u16> {
        match v?.unspan() {
            Value::Var(x) => Some(*x),
            Value::Call(op, a) if *op == self.ops.fnref_closure => Self::first_var(a, 0),
            _ => None,
        }
    }

    /// `OpDistinctStore(a, b)`: where both operands name one single store (or both are
    /// null), the two are that store on every path and the DISTINCT arm cannot run; where
    /// they name two different single stores, the SAME arm cannot.  Anything wider keeps
    /// both arms.  An operand may be a variable, a closure's record (`OpFnRefClosure`) or a
    /// capture slot read out of a record that stays in this frame (`OpGetDbRef`).
    pub(super) fn decide_distinct(
        &self,
        args: &[Value],
        st: State,
    ) -> (Option<State>, Option<State>) {
        if self.closures_one_borrowing(args, &st) {
            return (Some(st), None);
        }
        self.decide_distinct_plain(args, st)
    }

    /// What fn-ref `g`'s closure RECORD may be: never a store `g` borrows through a factory's
    /// capture (loft#2831), which is the argument's, not the record.  With none left the
    /// record is unknown, so a test over it is undecided.
    pub(super) fn record_of(&self, st: &State, g: u16) -> Option<Pts> {
        let mut p = Self::pts(st, g);
        p.retain(|q| !matches!(q, Pt::Store(k) if self.borrowed_by(g, *k)));
        (!p.is_empty()).then_some(p)
    }

    /// loft#2831 — are the operands two closures' records, one of which borrows the other's
    /// one own store through a factory's capture?  A record never captures itself, so the two
    /// are distinct.  So is a closure's record and a store it borrows: an operand whose every
    /// store the other operand's closure borrows (`OpDistinctStore(___clos_1,
    /// OpFnRefClosure(w))`, `w` a factory's answer over the lambda `___clos_1`).  Anything
    /// else, or a record with more than one store, answers no: the plain test then decides as
    /// it would without the borrow.
    fn closures_one_borrowing(&self, args: &[Value], st: &State) -> bool {
        let closure_of = |v: Option<&Value>| match v.map(Value::unspan) {
            Some(Value::Call(op, a)) if *op == self.ops.fnref_closure => {
                match a.first().map(Value::unspan) {
                    Some(Value::Var(g)) => Some(*g),
                    _ => None,
                }
            }
            _ => None,
        };
        // A store the closure borrows is never its record.
        let borrowed_whole = |closure: Option<&Value>, other: Option<&Value>| {
            let (Some(g), Some(Value::Var(o))) = (closure_of(closure), other.map(Value::unspan))
            else {
                return false;
            };
            let ks = Self::stores_of(&Self::pts(st, *o));
            !ks.is_empty()
                && Self::pts(st, *o).iter().all(|p| matches!(p, Pt::Store(_)))
                && ks.iter().all(|k| self.borrowed_by(g, *k))
        };
        if borrowed_whole(args.first(), args.get(1)) || borrowed_whole(args.get(1), args.first()) {
            return true;
        }
        let (Some(x), Some(y)) = (closure_of(args.first()), closure_of(args.get(1))) else {
            return false;
        };
        let borrowed_by_other = |own: u16, other: u16| {
            matches!(self.record_of(st, own).map(|p| Self::stores_of(&p)).as_deref(), Some([k])
                if self.fn_borrowed.get(&other).is_some_and(|b| b.contains(k)))
        };
        borrowed_by_other(x, y) || borrowed_by_other(y, x)
    }

    /// `OpDistinctStore` without the view pairs: the identity test as the stores alone decide it.
    pub(super) fn decide_distinct_plain(
        &self,
        args: &[Value],
        st: State,
    ) -> (Option<State>, Option<State>) {
        let operand = |v: &Value| -> Option<Pts> {
            match v.unspan() {
                Value::Var(x) => Some(Self::pts(&st, *x)),
                // A member with no name of its own yet is its tuple's: a tuple bound to `null` (its
                // null init) holds null in every member (loft#2576: `OpDistinctStore(__kvb_1, t.0)`
                // before `t`'s first literal read as undecidable, and its same arm, which nulls
                // the accumulator, as a path the run could take).
                Value::TupleGet(t, _) => Self::named_var(&st, v)
                    .map(|k| Self::pts(&st, k))
                    .or_else(|| {
                        let whole = Self::pts(&st, *t);
                        (!whole.is_empty() && whole.iter().all(|p| matches!(p, Pt::Null)))
                            .then(|| [Pt::Null].into())
                    }),
                // A closure's RECORD (`Self::record_of`).
                Value::Call(op, a) if *op == self.ops.fnref_closure => {
                    match a.first().map(Value::unspan) {
                        Some(Value::Var(g)) => self.record_of(&st, *g),
                        _ => None,
                    }
                }
                Value::Call(op, a) if *op == self.ops.get_dbref => {
                    match a.first().map(Value::unspan) {
                        Some(Value::Var(w)) => {
                            Some(Self::held_by_record(&st, *w, Self::const_offset(a.get(1))))
                                .filter(|p| !p.is_empty())
                        }
                        _ => None,
                    }
                }
                _ => None,
            }
        };
        let (Some(a), Some(b)) = (
            args.first().and_then(operand),
            args.get(1).and_then(operand),
        ) else {
            return (Some(st.clone()), Some(st));
        };
        let single = |p: &Pts| match p.iter().next() {
            Some(q @ (Pt::Store(_) | Pt::Null | Pt::Param(_) | Pt::Slot(..))) if p.len() == 1 => {
                Some(*q)
            }
            _ => None,
        };
        match (single(&a), single(&b)) {
            (Some(x), Some(y)) if x == y => (None, Some(st)),
            (Some(Pt::Store(_) | Pt::Null), Some(Pt::Store(_) | Pt::Null)) => (Some(st), None),
            // A store this frame made is never the caller's (`if OpDistinctStore(f, __rbw_f)`
            // after `f` was rebound to a fresh store).
            (Some(Pt::Store(_)), Some(Pt::Param(_) | Pt::Slot(..)))
            | (Some(Pt::Param(_) | Pt::Slot(..)), Some(Pt::Store(_))) => (Some(st), None),
            // The witness names one store: where the first operand is DISTINCT from it, it
            // does not name that store (`if OpDistinctStore(__ref_1, __rbw___ref_1)` — the
            // caller's buffer is never the one freed under it).
            (_, Some(y @ (Pt::Store(_) | Pt::Param(_) | Pt::Slot(..))))
                if let Some(x) = self.operand_var(args.first())
                    && a.len() > 1
                    && a.contains(&y) =>
            {
                let mut distinct = st.clone();
                let rest: Pts = a.iter().copied().filter(|p| *p != y).collect();
                Self::narrow(&mut distinct, x, rest);
                let mut same = st;
                Self::narrow(&mut same, x, [y].into());
                (Some(distinct), Some(same))
            }
            // The witness is null: where the first operand is the SAME, it is null too.
            (_, Some(Pt::Null))
                if let Some(x) = self.operand_var(args.first())
                    && a.len() > 1
                    && a.contains(&Pt::Null)
                    && !a.contains(&Pt::Unknown) =>
            {
                let mut same = st.clone();
                Self::narrow(&mut same, x, [Pt::Null].into());
                let mut distinct = st;
                let rest: Pts = a.iter().copied().filter(|p| *p != Pt::Null).collect();
                Self::narrow(&mut distinct, x, rest);
                (Some(distinct), Some(same))
            }
            // Where the two are the SAME, the first names only what the witness may name too:
            // a store both may name, or null or a caller's store where the witness may be null
            // or a caller's store (two parameters may name one store, or both be null).
            _ if let Some(x) = self.operand_var(args.first())
                && !a.contains(&Pt::Unknown)
                && !b.contains(&Pt::Unknown) =>
            {
                let b_null = b
                    .iter()
                    .any(|p| matches!(p, Pt::Null | Pt::Param(_) | Pt::Slot(..)));
                let same_pts: Pts = a
                    .iter()
                    .copied()
                    .filter(|p| {
                        b.contains(p)
                            || (*p == Pt::Null && b_null)
                            // A caller's store may be another parameter's, or null.
                            || (matches!(p, Pt::Param(_) | Pt::Slot(..)) && b_null)
                    })
                    .collect();
                if same_pts.is_empty() {
                    return (Some(st), None);
                }
                let mut same = st.clone();
                if same_pts != a {
                    Self::narrow(&mut same, x, same_pts);
                }
                (self.distinct_narrowed(args, x, &a, st), Some(same))
            }
            _ => (Some(st.clone()), Some(st)),
        }
    }

    /// The DISTINCT arm of `OpDistinctStore(x, w)`: `x` names no store the witness holds
    /// wherever it is live, as `x` does, since there the two are one store (`__ref_p2_1` and
    /// the tuple member `b.0` it built, after a loop that ran no pass).  Where the witness
    /// alone holds such a store, `x` names it only where it is live, so there too the two are
    /// one store.  Where that rules out every store `x` names, the arm cannot run.
    pub(super) fn distinct_narrowed(
        &self,
        args: &[Value],
        x: u16,
        a: &Pts,
        st: State,
    ) -> Option<State> {
        let w = args
            .get(1)
            .and_then(|v| Self::named_var(&st, v).or_else(|| self.operand_var(Some(v))));
        let distinct_pts: Pts = a
            .iter()
            .copied()
            .filter(|p| match (p, w) {
                (Pt::Store(k), Some(w)) => {
                    let info = info_of(&st, *k);
                    !(info.has(LIVE)
                        && info.live.contains(&w)
                        && (info.live.contains(&x) || !info.has(ENDED)))
                }
                _ => true,
            })
            .collect();
        if distinct_pts.is_empty() {
            return None;
        }
        // The same for the witness: a store both name on every path where it is live is named
        // by neither where they are distinct (`if OpDistinctStore(x, __lift) null else __lift =
        // null`, loft#2477: the lift does not hold `x`'s store on the arm that keeps it).  Read
        // before `x` is narrowed, which leaves that store not live here.
        // `LOFT_RECORDS_NO_DISTINCT_WITNESS_NARROW=1` narrows `x` alone.
        let w_keep: Option<(u16, Pts)> = w
            .filter(|&w| {
                w != x
                    && !crate::env_once!(
                        std::env::var_os("LOFT_RECORDS_NO_DISTINCT_WITNESS_NARROW").is_some()
                    )
                    && matches!(args.get(1).map(Value::unspan), Some(Value::Var(v)) if *v == w)
            })
            .and_then(|w| {
                let wp = Self::pts(&st, w);
                let keep: Pts = wp
                    .iter()
                    .copied()
                    .filter(|p| match p {
                        Pt::Store(k) => {
                            let info = info_of(&st, *k);
                            !(info.has(LIVE) && info.live.contains(&w) && info.live.contains(&x))
                        }
                        _ => true,
                    })
                    .collect();
                (keep != wp).then_some((w, keep))
            });
        let mut distinct = st;
        if distinct_pts != *a {
            Self::narrow(&mut distinct, x, distinct_pts);
        }
        if let Some((w, keep)) = w_keep {
            if keep.is_empty() {
                return None;
            }
            Self::narrow(&mut distinct, w, keep);
        }
        Some(distinct)
    }

    /// `OpConvBoolFromRef(OpGetDbRef(w, off))`: the (present, null) arms, decided by what the
    /// slot may hold on this path — a store for the first, null for the second.  `None` where a
    /// record `w` may name has no such slot followed.
    pub(super) fn slot_present_test(
        &self,
        arg: &Value,
        st: &State,
    ) -> Option<(Option<State>, Option<State>)> {
        if !slot_null() {
            return None;
        }
        let Value::Call(g, ga) = arg.unspan() else {
            return None;
        };
        let (Some(Value::Var(w)), Some(off)) =
            (ga.first().map(Value::unspan), Self::const_offset(ga.get(1)))
        else {
            return None;
        };
        if *g != self.ops.get_dbref {
            return None;
        }
        let recs = Self::stores_of(&Self::pts(st, *w));
        let mut held: Vec<&Pts> = Vec::new();
        for k in &recs {
            held.push(&st.slots.get(k)?.get(&off)?.pts);
        }
        if held.is_empty() {
            return None;
        }
        let may_store = held.iter().any(|p| {
            p.iter()
                .any(|q| matches!(q, Pt::Store(_) | Pt::Param(_) | Pt::Slot(..)))
        });
        let may_null = held.iter().any(|p| p.is_empty() || p.contains(&Pt::Null));
        Some((may_store.then(|| st.clone()), may_null.then(|| st.clone())))
    }

    /// Keep, in the slot `off` of every record `w` names, only the stores `keep` admits — a
    /// path-sensitive refinement of what the slot holds on one arm of an identity test.  Its
    /// `corr` follows.
    pub(super) fn narrow_slot(st: &mut State, w: u16, off: i32, keep: impl Fn(&Pt) -> bool) {
        for k in &Self::stores_of(&Self::pts(st, w)) {
            if let Some(v) = st.slots.get_mut(k).and_then(|m| m.get_mut(&off)) {
                v.pts.retain(|p| !matches!(p, Pt::Store(_)) || keep(p));
                v.corr.retain(|c| keep(&Pt::Store(*c)));
            }
        }
    }

    /// On a path where `x` is known to name only `to`: a store it does not name there, and that
    /// is live only where `x` names it, is not live on this path.
    pub(super) fn narrow(st: &mut State, x: u16, to: Pts) {
        let from = Self::pts(st, x);
        // A plain copy of `x` still naming exactly what `x` did is the same value: narrowed too.
        let twins: Vec<u16> = st
            .copies
            .iter()
            .filter_map(|&(a, b)| match (a == x, b == x) {
                (true, _) => Some(b),
                (_, true) => Some(a),
                _ => None,
            })
            .filter(|&u| Self::pts(st, u) == from)
            .collect();
        for u in twins {
            Self::narrow_one(st, u, &from, to.clone());
        }
        Self::narrow_one(st, x, &from, to);
    }

    pub(super) fn narrow_one(st: &mut State, x: u16, from: &Pts, to: Pts) {
        for k in Self::stores_of(from) {
            if to.contains(&Pt::Store(k)) {
                continue;
            }
            if let Some(info) = st.stores.get_mut(&k)
                && info.has(LIVE)
            {
                rule_out_holder(info, x);
                if info.status == 0 {
                    st.stores.remove(&k);
                }
            }
        }
        if to.len() == 1 && to.contains(&Pt::Null) {
            st.vars.remove(&x);
        } else {
            st.vars.insert(x, to);
        }
    }
}

/// `LOFT_RECORDS_TAG_NULL_TEST=1`: the absent half of a null test also drops the tested local's
/// copies (see the tag test in `decide`).
fn copies_never_absent() -> bool {
    crate::env_once!(std::env::var_os("LOFT_RECORDS_TAG_NULL_TEST").is_some())
}

/// `LOFT_RECORDS_NO_EXACT_NULL_TEST=1`: a null test of a tuple member, or of a collection local
/// that can name only null, decides nothing (see `decide`).
fn exact_null_test() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_EXACT_NULL_TEST").is_some())
}

/// A closure-record local by its name: a build's own `___clos_N`, or a typed VIEW `__kept_N`
/// of a record a fn-ref holds (`scopes::closure_keep_handover`), through which a rebind hands
/// a capture over.  A view is never freed, so it is no record the frame releases.
pub(super) fn is_record_name(name: &str) -> bool {
    name.starts_with("___clos_") || name.starts_with("__kept_")
}
