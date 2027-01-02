// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! Calls and frees: a release operation's effect on the stores, a call's answer read from the
//! callee's summary (or its native answer), and what a callee writes back through a `&` parameter.

use super::{
    ABSENT, BTreeMap, BTreeSet, Data, ENDED, FREED_NAME, HANDED, LIVE, MEMBER_BASE, Origin, Pt,
    Pts, Run, SInfo, SKey, State, Summary, Val, Value, copy_alias, forget_holder,
    guarded_rest_reports, identity_test_no_use, info_of, join_arms, join_info, maybe_stale,
    normal_alts, set_dbref_value_use, slot_null, uncover_all,
};

impl Run<'_> {
    /// What a call through a function value answers.  A keyed collection (`@FR-H-Free`,
    /// @PLN239 P4 S7): a store of its own, or one of the call's arguments' stores — a keyed
    /// lambda copies any capture it answers, so its closure record's stores are never the
    /// answer, and the caller frees it unless it is an argument's
    /// (`use_analysis::value_call_witnesses`).  Read so, a caller that binds or copies the
    /// answer and frees nothing leaves that store live at its exit, which is the leak.
    /// A keyed call whose target is known (`use_analysis::callee_of`) is lowered from that
    /// target's own answer, so it, like anything else, stays unknown: no finding is drawn from it.
    /// A VECTOR through a function value (`@FR-O-Opaque`'s vector exception, loft#2922): the
    /// buffer the call hands its target, a store of its own and never an argument's, since every
    /// function made a value answers its vector there — a lambda forwarding another copies that
    /// one's answer in (`@PLN239` P4 S7 step 4a) — so the caller frees it.  Read so whatever the
    /// value's type says it borrows: with the cure on no function made a value publishes a
    /// borrow of a parameter, and with it off (`LOFT_NO_VECTOR_VALUE_BODY`) the borrow it
    /// publishes is the defect.  A RECORD through a value nothing here resolves is read the same
    /// way (loft#3362): a value body copies the exit that answered a parameter, so the answer is
    /// never an argument's store.  So is a CLOSURE (`@FR-L-CapOwn`): a function that answers one it
    /// was given is refused as a value.  A place return (`-> &…`) answers a place, and stays unknown.
    /// A record call whose target is known stays unknown where its answer goes to a name that also
    /// takes a borrow, and is read so where a `__lift_N` holds it, which releases it.
    /// `LOFT_RECORDS_NO_VALUE_CALL_FRESH=1` reads every answer unknown.
    pub(super) fn value_call_answer(
        &mut self,
        node: &Value,
        g: u16,
        vals: &[Val],
        st: &mut State,
    ) -> Val {
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_VALUE_CALL_FRESH").is_some()) {
            return Val::unknown();
        }
        // A name that holds one lambda or function on every run answers as a call of
        // that one does.
        if let crate::data::Type::Function(_, ret, ..) =
            self.data.body(self.d_nr).variables.tp(g).base()
            && matches!(ret.base(), crate::data::Type::Function(..))
            && let Some((d, _)) =
                crate::scopes::wrapper_chains::called(self.data, self.d_nr, g, vals.len())
            && let Some(answer) = self.factory_answer(d, vals)
        {
            return answer;
        }
        let keyed = crate::use_analysis::keyed_value_call(self.data, self.d_nr, node).is_some();
        let lifted = !keyed && self.lift_call == Some(std::ptr::from_ref(node.unspan()));
        let resolved =
            !lifted && crate::use_analysis::callee_of(self.data, self.d_nr, node).is_some();
        if keyed && resolved || !keyed && !self.fresh_value_call(g, resolved) {
            return Val::unknown();
        }
        let site = self.site(node, Origin::ValueCall(g));
        // A closure it answers is made anew: the name it is bound to releases it, whichever call
        // borrows it.
        if let crate::data::Type::Function(_, ret, ..) =
            self.data.body(self.d_nr).variables.tp(g).base()
            && matches!(ret.base(), crate::data::Type::Function(..))
        {
            self.fn_fresh_sites.insert(site);
        }
        let k = Self::fresh(st, site);
        let mut pts: Pts = [Pt::Store(k)].into();
        if keyed {
            pts.extend(
                vals.iter()
                    .flat_map(|v| v.pts.iter().copied())
                    .filter(|p| *p != Pt::Null),
            );
        }
        Val {
            pts,
            corr: [k].into(),
        }
    }

    /// The answer of a call of `d` where it is a closure over arguments of the call: it names their
    /// stores.
    fn factory_answer(&mut self, d: u32, vals: &[Val]) -> Option<Val> {
        if !matches!(
            self.data.def(d).returned().base(),
            crate::data::Type::Function(..)
        ) || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_FACTORY_CAPTURE").is_some())
        {
            return None;
        }
        let captured = crate::capture_takeover::captured_params(self.data, d);
        if captured.is_empty() {
            return None;
        }
        let pts: Pts = captured
            .iter()
            .filter_map(|i| vals.get(*i))
            .flat_map(|v| v.pts.iter().copied())
            .collect();
        for k in Self::stores_of(&pts) {
            self.factory_shared.insert(k.site);
        }
        Some(Val {
            pts,
            corr: BTreeSet::new(),
        })
    }

    /// Does a call through `g` answer a store of its own (no place return): a vector in the
    /// buffer it hands, or a record or a closure where no target is `resolved`?
    fn fresh_value_call(&self, g: u16, resolved: bool) -> bool {
        let vars = &self.data.body(self.d_nr).variables;
        g < vars.count()
            && matches!(
                vars.tp(g).base(),
                crate::data::Type::Function(_, ret, _, consts)
                    if !consts.ret_ref()
                        && (matches!(ret.base(), crate::data::Type::Vector(..))
                            || !resolved
                                && (crate::variants::answers_a_store(ret.base())
                                    || matches!(ret.base(), crate::data::Type::Function(..))
                                        && !crate::keys::given_answer_refusal_off()))
            )
    }

    /// `OpFreeRecordIn` releases one record: a store of its own only where the record is
    /// that store's root (a placed record whose host was null); a record placed inside a host
    /// leaves the host's store live.
    pub(super) fn free_record_in(&mut self, args: &[Value], name: &str, st: &mut State) {
        if let Some(x) = Self::first_var(args, 0) {
            let placed: BTreeSet<SKey> = Self::stores_of(&Self::pts(st, x))
                .into_iter()
                .filter(|k| matches!(self.sites[k.site as usize].origin, Some(Origin::Place)))
                .collect();
            if !placed.is_empty() {
                self.end_only(st, x, name, true, Some(&placed));
            }
        }
    }

    /// A free op: its own argument is not a use.
    /// A capture SLOT freed unless the witness names its store (a closure build releasing the
    /// capture an earlier pass left in its record): the slot's stores the witness cannot name
    /// end, for certain where the slot names only that one.  `false` when the freed operand is
    /// no slot of a record.
    pub(super) fn free_slot_unless_witness(
        &mut self,
        args: &[Value],
        name: &str,
        st: &mut State,
    ) -> bool {
        let Some(Value::Call(g, gargs)) = args.first().map(Value::unspan) else {
            return false;
        };
        if *g != self.ops.get_dbref {
            return false;
        }
        let Some(rec) = Self::first_var(gargs, 0) else {
            return gargs
                .first()
                .is_some_and(|place| self.free_field_capture(place, args.get(1), name, st));
        };
        if !Self::is_record(st, rec) {
            return false;
        }
        let held = Self::held_by_record(st, rec, Self::const_offset(gargs.get(1)));
        let w = args.get(1).and_then(|a| Self::named_var(st, a));
        let wp = w.map(|w| Self::pts(st, w));
        let label = format!("{name}({})", self.var_name(rec));
        let stores = Self::stores_of(&held);
        let single = stores.len() == 1 && !held.contains(&Pt::Unknown);
        for k in stores {
            if wp.as_ref().is_some_and(|wp| wp.contains(&Pt::Store(k))) {
                // The witness may name it: it ends where the witness does not, and where the
                // slot names only this store it stays live exactly where the witness names it.
                if let Some(w) = w
                    && single
                    && let Some(info) = st.stores.get_mut(&k)
                    && info.has(LIVE)
                    && !info.live.contains(&w)
                    && wp.as_ref().is_some_and(|wp| wp.len() > 1)
                {
                    self.sites[k.site as usize].ends.insert(label.clone());
                    info.status |= ENDED;
                    info.live.insert(w);
                    for a in &mut info.alts {
                        a.insert(w);
                    }
                }
                continue;
            }
            self.sites[k.site as usize].ends.insert(label.clone());
            if let Some(info) = st.stores.get_mut(&k)
                && info.has(LIVE)
            {
                if single {
                    info.status = (info.status & !LIVE) | ENDED;
                    info.live.clear();
                    info.alts.clear();
                } else {
                    info.status |= ENDED;
                }
            }
        }
        true
    }

    /// `@FR-L-CapOwn` — a capture freed through the struct whose fn field holds the closure
    /// (`OpFreeRefIfDistinct(OpGetDbRef(OpRefFromChildRec(OpGetField(h, …)), off), w)`, ahead of a
    /// second write of the field): what the field's record took over ends here, where the witness
    /// cannot name it.  Read as no free, the field's next record would give the store back to the
    /// frame, live.  `LOFT_RECORDS_NO_FIELD_CAPTURE_FREE=1` reads it so.
    fn free_field_capture(
        &mut self,
        place: &Value,
        witness: Option<&Value>,
        name: &str,
        st: &mut State,
    ) -> bool {
        let Some((host, field, _)) = self.hosted_place(place, "OpRefFromChildRec") else {
            return false;
        };
        if !super::field_capture_free() {
            return false;
        }
        let named = witness
            .and_then(|a| Self::named_var(st, a))
            .map(|w| Self::pts(st, w))
            .unwrap_or_default();
        let records: Vec<u16> = self
            .hosted_in
            .iter()
            .filter(|(_, at)| **at == (host, field))
            .map(|(r, _)| *r)
            .collect();
        let label = format!("{name}({})", self.var_name(host));
        for r in records {
            let held = st.field_captures.get(&r).cloned().unwrap_or_default();
            for k in Self::stores_of(&held) {
                if named.contains(&Pt::Store(k)) {
                    continue;
                }
                if let Some(info) = st.stores.get_mut(&k)
                    && info.has(HANDED)
                    && info.captured_by.contains(&r)
                {
                    info.status = (info.status & !HANDED) | ENDED;
                    self.sites[k.site as usize].ends.insert(label.clone());
                }
            }
        }
        true
    }

    /// A capture SLOT as a guarded free's witness: the store is live exactly where the slot
    /// names it, so it joins the slot's correlation and goes where the record goes.
    pub(super) fn correlate_witness_slot(
        st: &mut State,
        get_dbref: u32,
        witness: Option<&Value>,
        k: SKey,
    ) {
        let Some(Value::Call(g, gargs)) = witness.map(Value::unspan) else {
            return;
        };
        if *g != get_dbref {
            return;
        }
        let (Some(r), Some(off)) = (Self::first_var(gargs, 0), Self::const_offset(gargs.get(1)))
        else {
            return;
        };
        for rec in Self::stores_of(&Self::pts(st, r)) {
            if let Some(slot) = st.slots.get_mut(&rec).and_then(|m| m.get_mut(&off))
                && slot.pts.contains(&Pt::Store(k))
            {
                slot.corr.insert(k);
            }
        }
    }

    /// A guarded free's stores the witness may name end only on the paths it does not: where
    /// `x` names one on every path it is live, it stays live exactly where the witness names
    /// it (`return if c { f } else { g }`).
    #[expect(clippy::too_many_arguments, reason = "the guarded free's own operands")]
    pub(super) fn end_where_witness_does_not(
        &mut self,
        st: &mut State,
        x: u16,
        xp: &Pts,
        w: Option<u16>,
        field_slot: bool,
        shared: &[SKey],
        args: &[Value],
        name: &str,
    ) {
        let label = format!("{name}({})", self.var_name(x));
        for k in shared {
            self.sites[k.site as usize].ends.insert(label.clone());
            let Some(info) = st.stores.get_mut(k) else {
                continue;
            };
            if !info.has(LIVE) {
                continue;
            }
            if field_slot {
                info.status = (info.status & !LIVE) | ENDED;
                info.live.clear();
                info.alts.clear();
                info.ended = [x].into();
                continue;
            }
            let strong = xp.len() == 1 || info.live.contains(&x);
            info.ended = if info.has(ENDED) {
                info.ended.intersection(&[x].into()).copied().collect()
            } else {
                [x].into()
            };
            info.status |= ENDED;
            if strong && let Some(w) = w {
                info.live.insert(w);
            }
            if strong && w.is_none() {
                Self::correlate_witness_slot(st, self.ops.get_dbref, args.get(1), *k);
            }
        }
    }

    /// The stores a copy's source names: a variable's, a tuple member's — and a member of a
    /// nested tuple held whole (`_tuphold_1 = t.0`, then `_tuphold_1.0`), which has no member of
    /// its own here, every store its holder names.
    pub(super) fn copy_source_pts(st: &State, src: &Value) -> Pts {
        match src.unspan() {
            Value::TupleGet(t, _) if Self::named_var(st, src).is_none() => Self::pts(st, *t),
            _ => Self::named_var(st, src).map_or_else(Pts::new, |v| Self::pts(st, v)),
        }
    }

    /// Is `src` a variable of a record type naming an element in `k`, a store a variable of a vector
    /// type names too?  `LOFT_RECORDS_NO_ELEMENT_LEASE=1` answers no.
    fn element_of_a_vector(&self, st: &State, src: &Value, k: SKey) -> bool {
        let Value::Var(x) = src.unspan() else {
            return false;
        };
        let vars = &self.data.body(self.d_nr).variables;
        let is_vector = |v: u16| matches!(vars.tp(v).base(), crate::data::Type::Vector(..));
        *x < vars.count()
            && !is_vector(*x)
            && !self.is_vector_backing(*x)
            && super::lease_on()
            && self.data.any_drop_hook()
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_ELEMENT_LEASE").is_some())
            && self.copy_shares_a_lease(*x)
            && (0..vars.count())
                .any(|v| is_vector(v) && Self::stores_of(&Self::pts(st, v)).contains(&k))
    }

    /// The literal's backing `b` of `OpGetField(b, 0, …)`, the vector in its one field.
    fn backing_of_field(&self, x: &Value) -> Option<u16> {
        let Value::Call(d, args) = x.unspan() else {
            return None;
        };
        let b = Self::first_var(args, 0)?;
        (self.data.def(*d).name() == "OpGetField"
            && matches!(self.data.body(self.d_nr).variables.tp(b).base(), crate::data::Type::Reference(r, _)
                if self.data.def(*r).name().starts_with("main_vector<")))
        .then_some(b)
    }

    /// The code generator emits no `OpFreeRef` of a never-free variable
    /// (`Codegen::generate_call`, S34), including one a move made never-free.
    pub(super) fn free_not_emitted(&self, x: u16) -> bool {
        x < MEMBER_BASE
            && (self.data.body(self.d_nr).variables.is_skip_free(x) || self.moved_away.contains(&x))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one arm per free op; the arms share the state they read and write"
    )]
    pub(super) fn free_op(&mut self, d: u32, args: &[Value], st: State) -> State {
        let ops = self.ops;
        self.hook_skipped(d, args, &st);

        if ops.unconditional.contains(&d) || d == ops.text_free {
            let name = self.data.def(d).name().to_string();
            let mut st = st;
            if let Some(Value::Call(g, gargs)) = args.first().map(Value::unspan)
                && *g == ops.get_dbref
                && let Some(w) = Self::first_var(gargs, 0)
                && Self::is_record(&st, w)
            {
                self.end_slots(&mut st, w, &name);
                return st;
            }
            if d == ops.free_in {
                self.free_record_in(args, &name, &mut st);
                return st;
            }
            if let Some(x) = args.first().and_then(|a| Self::named_var(&st, a)) {
                let dropped = name == "OpFreeRef" && self.free_not_emitted(x);
                // A text free of a tuple member releases the text in it; a nested member's
                // record stores (`u.2` of `(s, w, (h, w))`) are their work-refs' to free.
                let text_of_member = d == ops.text_free && x >= MEMBER_BASE;
                if !dropped && !text_of_member {
                    // An owner an escape move took on some path: there it is null and the
                    // closure holds the store; on the others it is the store's only name.
                    // Either way the store leaves this frame's hands, as the take-over's
                    // release reads (`capture_takeover::ESCAPE_MOVE`, "capture takeover").
                    if self.escape_moved.contains(&x) && name == "OpFreeRef" {
                        let v = Self::read(&st, x);
                        Self::hand_on_var(&mut st, Some(x), &v);
                    } else {
                        let held = if name == "OpFreeRef" {
                            Self::held_in_answer(&st, x)
                        } else {
                            Vec::new()
                        };
                        self.end(&mut st, x, &name, true);
                        self.end_held(&mut st, x, &held);
                    }
                }
            }
            return st;
        }
        if ops.conditional.contains(&d) {
            // A free that is a no-op where the freed variable and its witness name one store.
            let name = self.data.def(d).name().to_string();
            let mut st = st;
            // A capture SLOT freed unless the witness names its store.
            if self.free_slot_unless_witness(args, &name, &mut st) {
                return st;
            }
            // A moved owner's guarded release leaves the store with the closure or frees it, as
            // its plain free does above (`capture_takeover::ESCAPE_MOVE`).
            if let Some(x) = Self::first_var(args, 0)
                && self.escape_moved.contains(&x)
            {
                let v = Self::read(&st, x);
                Self::hand_on_var(&mut st, Some(x), &v);
                return st;
            }
            if let Some(x) = Self::first_var(args, 0) {
                let w = Self::first_var(args, 1);
                let xp = Self::pts(&st, x);
                let (wp, field_slot) = self.guard_witness(&st, w, args.get(1));
                let shared: Vec<SKey> = Self::stores_of(&xp)
                    .into_iter()
                    .filter(|k| wp.contains(&Pt::Store(*k)))
                    .collect();
                // Every store `x` may name is one the witness names — a caller's store (a
                // parameter's) as much as one of this frame's: the free declines on every path.
                let declines = xp.iter().any(|p| *p != Pt::Null)
                    && xp
                        .iter()
                        .all(|p| *p == Pt::Null || (!matches!(p, Pt::Unknown) && wp.contains(p)))
                    && xp.iter().any(|p| matches!(p, Pt::Param(_) | Pt::Slot(..)));
                // `@FR-O-Buffer` — a caller's store `x` may name and the witness never can: the
                // guard is distinct on that path, so the free releases the caller's store under
                // it (a lift filled in the caller's buffer, freed against a copy of the answer).
                if guarded_rest_reports()
                    && !wp.contains(&Pt::Unknown)
                    && xp
                        .iter()
                        .any(|p| matches!(p, Pt::Param(_)) && !wp.contains(p))
                {
                    let nm = self.var_name(x);
                    self.find(
                        "wrong-end",
                        u32::MAX,
                        format!(
                            "`{nm}` may be the caller's store, which its witness never names, and {name} releases it"
                        ),
                    );
                }
                if declines {
                    // Nothing ends: the caller's store stays the caller's.
                } else if shared.is_empty() {
                    self.end(&mut st, x, &name, true);
                } else if xp.len() == 1 && wp.len() == 1 {
                    let label =
                        format!("{name}({}) skipped: its witness holds it", self.var_name(x));
                    self.sites[shared[0].site as usize].ends.insert(label);
                } else {
                    // Skipped on the paths where the witness names the store: a free of the
                    // rest, which is where the witness holds something else.
                    let witness_holds_it = shared
                        .iter()
                        .all(|k| w.is_some_and(|w| info_of(&st, *k).live.contains(&w)));
                    // The stores the witness cannot name end as any free ends them: the guard
                    // is distinct wherever `x` names one, so the free runs there — and frees
                    // again a store already freed, as a plain free would (`@FR-H-FreeTwice`).
                    let rest: BTreeSet<SKey> = Self::stores_of(&xp)
                        .into_iter()
                        .filter(|k| !shared.contains(k))
                        .collect();
                    if !rest.is_empty() {
                        self.end_only(&mut st, x, &name, guarded_rest_reports(), Some(&rest));
                    }
                    // A shared store already freed where `x` names it, on paths where the
                    // witness cannot point into it: the guard is distinct there, and the free
                    // runs a second time.
                    if guarded_rest_reports()
                        && let Some(w) = w
                    {
                        for k in &shared {
                            let info = info_of(&st, *k);
                            if info.has(ENDED) && info.ended.contains(&x) && !maybe_stale(&info, w)
                            {
                                let nm = self.var_name(x);
                                self.find(
                                    "re-free",
                                    k.site,
                                    format!("`{nm}` is freed by {name} after its store was already freed"),
                                );
                            }
                        }
                    }
                    if !witness_holds_it {
                        self.end_where_witness_does_not(
                            &mut st, x, &xp, w, field_slot, &shared, args, &name,
                        );
                    }
                }
            }
            return st;
        }
        st
    }

    /// `OpPlaceRecord(host, tp)`: a record inside the host's store, or the root of a fresh
    /// store where the host is null (`@FR-R-Place`).
    pub(super) fn place(&mut self, node: &Value, host: &Val, mut s: State) -> (State, Val) {
        let mut pts: Pts = host
            .pts
            .iter()
            .copied()
            .filter(|p| *p != Pt::Null)
            .collect();
        let mut corr = BTreeSet::new();
        if host.pts.contains(&Pt::Null) {
            let site = self.site(node, Origin::Place);
            let k = Self::fresh(&mut s, site);
            if !pts.is_empty()
                && let Some(info) = s.stores.get_mut(&k)
            {
                info.status = LIVE | ABSENT;
            }
            pts.insert(Pt::Store(k));
            corr.insert(k);
        }
        (s, Val { pts, corr })
    }

    /// Is `x` a KEYED collection whose re-mint clears the whole store its name holds?  A keyed
    /// type has no place mint (`Stores::mint_at_place` takes a vector wrapper only), so where
    /// `x` views a keyed FIELD, the re-mint clears the record holding that field too.
    /// `LOFT_RECORDS_NO_KEYED_REMINT_ENDS=1` answers no.
    pub(super) fn keyed_remint(&self, x: u16) -> bool {
        let vars = &self.data.body(self.d_nr).variables;
        x < vars.count() && !keyed_remint_off() && crate::data::is_keyed(vars.tp(x))
    }

    /// Does the keyed re-mint of `x` end the record `r` names — the container whose INLINE
    /// field `x` views (`x = OpGetField(r, …)`, `Run::field_views`; `@FR-O-Detach`)?  A keyed
    /// field read through a stored reference (a closure's capture, `OpGetDbRef`) names the
    /// collection's own store, whose re-mint is the replacement the write asks for.
    pub(super) fn keyed_remint_container(&self, x: u16, r: u16) -> bool {
        self.keyed_remint(x) && self.field_views.get(&x).is_some_and(|rs| rs.contains(&r))
    }

    /// `OpDatabase(x)` on a store `x` still names re-initialises it in place, so a record built
    /// inside it (`r = OpPlaceRecord(x, …)`, [`State::placed`]) is gone: `r` names an ended
    /// generation of the store from here, and a use of it is a use after its end
    /// (`@FR-H-RefHome`: a holder re-minted in a loop cleared the record its field was
    /// about to name).  `LOFT_RECORDS_NO_REMINT_ENDS_PLACED=1` leaves such a record live.
    ///
    /// The same holds for a variable that names `x`'s record itself (`@FR-O-Detach`): the
    /// re-init is the release of what the record held, so a binding left naming it — `c`, bound
    /// on an earlier pass to the literal a construction temporary `w` built, re-initialised by
    /// the next pass's `OpDatabase(w)` before the literal's initialisers read `c` — reads the
    /// cleared record.  A name that may hold the store, where `x` holds nothing else;
    /// the compiler's own witnesses (`__…`) name a store for its identity, never its content.
    /// A bound join (`___ret_join_N`) is no witness: it is the VALUE a return copies, and a
    /// re-mint of the buffer it may name, ahead of that copy, clears what the copy then reads
    /// (loft#2673: `palt(p) ?? p` copied a cleared record into the buffer it was).
    /// `LOFT_RECORDS_NO_REMINT_ENDS_ALIASES=1` leaves such a name live.
    ///
    /// `whole`: the re-mint is an `OpDatabase`, which clears the whole store, so a keyed `x`
    /// viewing a field ends the record holding it too ([`Run::keyed_remint_container`]).
    pub(super) fn remint_ends_placed(&mut self, st: &mut State, x: u16, kept: &Pts, whole: bool) {
        let placed: Vec<u16> = st
            .placed
            .iter()
            .filter(|(_, h)| *h == x)
            .map(|(r, _)| *r)
            .collect();
        let aliases_end =
            !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_REMINT_ENDS_ALIASES").is_some());
        // A `&` link on either side is the same place under two names (`@FR-B-Ref-Alias`):
        // the re-mint through one is the new value the other reads.  A COLLECTION's link is
        // lowered to a plain view of its source (`c = &n` on a `hash` reads `n`'s store), so
        // only a RECORD's re-mint is asked: its links are `&`-typed.
        let vars = &self.data.body(self.d_nr).variables;
        let is_link =
            |v: u16| v < vars.count() && matches!(vars.tp(v).base(), crate::data::Type::RefVar(_));
        let record = x < vars.count()
            && matches!(
                vars.tp(x).base(),
                crate::data::Type::Reference(_, _) | crate::data::Type::Enum(_, true, _)
            );
        // `whole`: an `OpDatabase`, which clears the store; `OpReplaceKeyed` clears the
        // collection's own records only, and the record holding it stays.
        let keyed = whole && self.keyed_remint(x);
        for k in Self::stores_of(kept) {
            let held_by_x = Self::pts(st, x)
                .iter()
                .all(|p| *p == Pt::Store(k) || *p == Pt::Null);
            let mut gone: Vec<u16> = placed
                .iter()
                .copied()
                .filter(|r| Self::pts(st, *r).contains(&Pt::Store(k)))
                .collect();
            // An owner an escape move took on some path: on that path it holds nothing and the
            // closure holding the store is its receiver; on the others it is the store's only
            // name — so its re-mint ends no alias (`capture_takeover::ESCAPE_MOVE`).
            if aliases_end
                && held_by_x
                && (record || keyed)
                && !is_link(x)
                && !self.escape_moved.contains(&x)
                && info_of(st, k).has(LIVE)
            {
                for (&r, p) in &st.vars {
                    if r != x
                        && !gone.contains(&r)
                        && p.contains(&Pt::Store(k))
                        && !is_link(r)
                        && (record || (keyed && self.keyed_remint_container(x, r)))
                        && (!self.var_label(r).starts_with("__")
                            || self.var_label(r).starts_with("___ret_join_"))
                    {
                        gone.push(r);
                    }
                }
            }
            if gone.is_empty() {
                continue;
            }
            if keyed {
                let ended: Vec<u16> = gone
                    .iter()
                    .copied()
                    .filter(|r| self.keyed_remint_container(x, *r))
                    .collect();
                self.keyed_ended.extend(ended);
            }
            let old = SKey {
                site: k.site,
                older: true,
            };
            let part = SInfo {
                status: ENDED,
                ended: gone.iter().copied().collect(),
                stale: Some(gone.iter().copied().collect()),
                ..Default::default()
            };
            let merged = match st.stores.get(&old) {
                Some(o) => join_info(o, &part),
                None => part,
            };
            st.stores.insert(old, merged);
            super::pairs::forget_store(st, k);
            super::pairs::forget_store(st, old);
            self.reminted.insert(old);
            let by = format!("the re-mint OpDatabase({})", self.var_name(x));
            let line = self.line;
            self.end_lines.entry(old).or_insert((line, by));
            for r in gone {
                if let Some(p) = st.vars.get_mut(&r) {
                    p.remove(&Pt::Store(k));
                    p.insert(Pt::Store(old));
                }
                st.placed.retain(|(v, _)| *v != r);
            }
        }
    }

    /// The source of a return copy (`__ret_src_N`) that `x`, about to be re-minted, holds: one
    /// that names all `x` may hold, with no `OpDistinctStore` around the re-mint to tell the two
    /// apart, is what `x` holds on the path that runs.  The copy then reads what the re-mint
    /// cleared (`@FR-H-CopySelf`, loft#3614).  Not a store of this frame's alone: the buffer names
    /// the caller's store or a place in one, whose content ends while the store stays.
    fn copy_source_in(&self, st: &State, x: u16) -> Option<u16> {
        let held: Vec<Pt> = Self::pts(st, x)
            .into_iter()
            .filter(|p| *p != Pt::Null)
            .collect();
        if held.is_empty() {
            return None;
        }
        st.vars
            .iter()
            .find(|(r, p)| {
                self.var_label(**r).starts_with("__ret_src_")
                    && held.iter().all(|h| p.contains(h))
                    && !self
                        .distinct_guards
                        .iter()
                        .any(|g| *g == (**r, x) || *g == (x, **r))
            })
            .map(|(r, _)| *r)
    }

    /// The names the `OpDistinctStore(v, w)` tests around the step being read spare, sorted: a
    /// hook on `v` there does not run where its store is any of theirs.
    fn spared_by_guards(&self, v: u16) -> Vec<u16> {
        let mut spared: Vec<u16> = self
            .distinct_guards
            .iter()
            .filter(|(g, _)| *g == v)
            .map(|(_, w)| *w)
            .collect();
        spared.sort_unstable();
        spared.dedup();
        spared
    }

    /// `cleared` hold nothing from here on: a variable handed on, and emptied since, has no value
    /// left for a second hook (`@FR-H-DropOnce`).
    fn hand_offs_emptied(&self, cleared: &[SKey], st: &mut State) {
        let function = &self.data.body(self.d_nr).variables;
        let emptied: Vec<u16> = st
            .flags
            .iter()
            .filter(|(_, on)| **on)
            .filter_map(|(&flag, _)| {
                let v = function.var(crate::variables::VarName::made(
                    function.name(flag).strip_prefix("__hoff_")?,
                ));
                let named = v != u16::MAX
                    && Self::stores_of(&Self::pts(st, v))
                        .iter()
                        .any(|k| cleared.contains(k));
                named.then_some(flag)
            })
            .collect();
        st.emptied.extend(emptied);
    }

    /// `@FR-H-Lease`, `@FR-H-DropOnce`: a drop hook run on a variable whose value this path has
    /// handed on (its hand-off flag `__hoff_<v>` written true: the value moved into another
    /// structure, which drops it) runs the hook a second time for one value (a `return`
    /// path's release that lost the flag's guard).  The path's hooks are recorded here
    /// too, for the other lease checks.  `LOFT_RECORDS_NO_LEASE=1` turns it off (`@PLN228` P9).
    pub(super) fn handed_off_drop(&mut self, d: u32, args: &[Value], st: &mut State) {
        if !self.data.is_drop_function(d) || !super::lease_on() {
            return;
        }
        if let Some((_, k)) = self.list_member(args) {
            st.dropped.extend(Self::stores_of(&Self::pts(st, k)));
            return;
        }
        let Some(v) = Self::first_var(args, 0) else {
            return;
        };
        let unless = self.spared_by_guards(v);
        self.hook_on_buffer(d, v, &unless, st);
        // A hook on a store whose lease a code-generator copy took runs it a second time for
        // one value: the copy's own release runs it too (`@FR-H-Lease`).
        let twice = Self::stores_of(&Self::pts(st, v))
            .into_iter()
            .find_map(|k| {
                let c = *st.lease_copied.get(&k)?;
                (info_of(st, k).has(LIVE) && !unless.contains(&c) && c != v).then_some(c)
            });
        if let Some(c) = twice {
            let (name, copy) = (self.var_name(v), self.var_name(c));
            self.find(
                "copied-lease",
                u32::MAX,
                format!(
                    "`{copy}` is a copy the code generator makes of `{name}`'s value, which owns a \
                     droppable and declares no OpCopy, and {} runs its drop hook on `{name}` too: \
                     one value, two drops",
                    self.data.def(d).name()
                ),
            );
        }
        // `@FR-H-DropOnce`: a hook on a store whose hook already ran on every path here, with
        // no new content between, runs it twice for one value (a buffer's hook run over the
        // local it delivered to, and the literal backing that local named ran its own).
        // OPT-IN (`LOFT_RECORDS_HOOK_TWICE=1`): `dropped_must` is "hooked on every path where
        // live", and a loop join leaves a store only maybe live, so the check reads correct
        // loops as two drops (92 over the corpus).  A ratchet, not a gate, until it is path-
        // sensitive (STORE_RECORDS.md § Open work).
        // On by default where both hooks run through one variable in one pass of the loop around
        // them (`hooked_this_pass`): no join of a later pass carries the first one in, and no
        // second name of the store guards one hook on the other.
        // `LOFT_RECORDS_NO_HOOK_TWICE_PASS=1` turns that off.
        // The first hook may run through ANOTHER name of the store in the same pass — a `??`'s
        // fallback holder, then the local the `??` answered into — when no guard between the
        // two names runs one on the other (a guarded hook is `unless`, recorded apart).
        // `LOFT_RECORDS_NO_HOOK_TWICE_NAMES=1` asks only for the same name.
        let in_pass =
            !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_HOOK_TWICE_PASS").is_some());
        let any_name =
            !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_HOOK_TWICE_NAMES").is_some());
        let opt_in = crate::env_once!(std::env::var_os("LOFT_RECORDS_HOOK_TWICE").is_some());
        if unless.is_empty()
            && let Some(k) = Self::stores_of(&Self::pts(st, v)).into_iter().find(|k| {
                info_of(st, *k).has(LIVE)
                    && ((opt_in && st.dropped_must.contains(k))
                        || (in_pass
                            && st
                                .hooked_this_pass
                                .iter()
                                .any(|(s, w)| s == k && (*w == v || any_name))))
            })
        {
            let name = self.var_name(v);
            let at = self.sites[k.site as usize].line;
            self.find(
                "hook-twice",
                u32::MAX,
                format!(
                    "{} runs its drop hook on `{name}`, whose value (made at line {at}) already \
                     had its hook run on every path here: one value, two drops",
                    self.data.def(d).name()
                ),
            );
        }
        // The cascade of the record a fn field's rewrite displaces (`___oldrec_N`, read in place
        // from its host) releases a record the host does not hold: it is no drop of the host's
        // store that a return of the host repeats.  `LOFT_RECORDS_NO_DISPLACED_NOT_HOST_DROP=1`
        // counts it as one.
        let function = &self.data.body(self.d_nr).variables;
        let displaced = v < function.count()
            && function
                .name(v)
                .trim_start_matches('_')
                .starts_with("oldrec")
            && matches!(function.tp(v).base(), crate::data::Type::Reference(r, _)
                if self.data.def(*r).label().starts_with("__closure_"))
            && !crate::env_once!(
                std::env::var_os("LOFT_RECORDS_NO_DISPLACED_NOT_HOST_DROP").is_some()
            );
        for k in Self::stores_of(&Self::pts(st, v)) {
            st.owed.remove(&k);
            if unless.is_empty() {
                st.dropped.insert(k);
                if !displaced {
                    st.dropped_must.insert(k);
                    st.hooked_this_pass.insert((k, v));
                }
            } else {
                st.dropped_unless.insert((k, unless.clone()));
            }
        }
        let function = &self.data.body(self.d_nr).variables;
        let flag = function.var(crate::variables::VarName::made(&format!(
            "__hoff_{}",
            function.name(v)
        )));
        if flag == u16::MAX || st.flags.get(&flag) != Some(&true) || st.emptied.contains(&flag) {
            return;
        }
        let name = self.var_name(v);
        self.find(
            "copied-lease",
            u32::MAX,
            format!(
                "`{name}`'s value was handed on, and {} runs its drop hook again: one value, two \
                 drops",
                self.data.def(d).name()
            ),
        );
    }

    /// Does the frame release `src` by its type's cascade, with no hand-off flag beside it?
    fn releases_without_a_flag(&self, src: u16) -> bool {
        let function = &self.data.body(self.d_nr).variables;
        src < function.count()
            && self.data.release_cascade_nr(function.tp(src)) != u32::MAX
            && function.var(crate::variables::VarName::made(&format!(
                "__hoff_{}",
                function.name(src)
            ))) == u16::MAX
    }

    /// The record variable a member copy's source projects out of: `OpGetField(w, …)`, or out of
    /// a block whose value is `w` (`OpGetField({#ncr w = mk(); …; w}, …)`, a `!`-unwrapped call),
    /// or a member of a tuple that only views the stored tuple in `w` (`__tconv_1.0`, read out of a
    /// call's record), or `None` for any other source (a whole value, a member its tuple owns),
    /// whose copy moves its lease.
    fn member_copy_source(&self, src: &Value) -> Option<u16> {
        if let Value::TupleGet(t, i) = src.unspan() {
            return self.stored_tuple_viewed(*t, *i);
        }
        let Value::Call(g, gargs) = src.unspan() else {
            return None;
        };
        if *g != self.ops.get_field {
            return None;
        }
        let mut base = gargs.first()?;
        while let Value::Block(bl) = base.unspan() {
            base = bl.operators.last()?;
        }
        match base.unspan() {
            Value::Var(w) => Some(*w),
            _ => None,
        }
    }

    /// The variable holding the stored tuple member `i` of tuple local `t` is a view into.
    fn stored_tuple_viewed(&self, t: u16, i: u16) -> Option<u16> {
        let vars = &self.data.body(self.d_nr).variables;
        if t >= vars.count() {
            return None;
        }
        let crate::data::Type::Tuple(members) = vars.tp(t).base() else {
            return None;
        };
        let deps = members.get(usize::from(i))?.depend();
        let [w] = deps.as_slice() else {
            return None;
        };
        matches!(vars.tp(*w).base(), crate::data::Type::Reference(d, _)
            if self.data.def(*d).name().starts_with("__tuple<"))
        .then_some(*w)
    }

    /// Does a copy into `dst` make a second structure whose release runs the hook again: its
    /// type owns a droppable, has a release function, and declares no `OpCopy` to give the copy
    /// a lease of its own.  `LOFT_RECORDS_NO_LEASE=1` turns it off with the other lease checks.
    fn copy_shares_a_lease(&self, dst: u16) -> bool {
        let tp = self.data.body(self.d_nr).variables.tp(dst).clone();
        self.type_shares_a_lease(&tp)
    }

    /// Does an append of what vector `v` holds leave each element's lease with `v` too: they
    /// are records [`Self::copy_shares_a_lease`] answers for?
    fn elements_share_a_lease(&self, v: u16) -> bool {
        match self.data.body(self.d_nr).variables.tp(v).base() {
            crate::data::Type::Vector(element, _) => self.type_shares_a_lease(element),
            _ => false,
        }
    }

    fn type_shares_a_lease(&self, tp: &crate::data::Type) -> bool {
        let Some(def) = tp.heap_def_nr() else {
            return false;
        };
        super::lease_on()
            && self.data.any_drop_hook()
            && self.data.type_owns_droppable_anywhere(tp)
            && self.data.drop_cascade_nr(def) != u32::MAX
            && crate::lease::copy_cascade_nr(self.data, def) == u32::MAX
            && crate::lease::copy_hook_nr(self.data, def) == u32::MAX
    }

    /// The values an append may take, each with whether a branch chooses it.
    fn appended_arms<'v>(value: &'v Value, chosen: bool, out: &mut Vec<(&'v Value, bool)>) {
        match value.unspan() {
            Value::If(_, t, f) => {
                Self::appended_arms(t, true, out);
                Self::appended_arms(f, true, out);
            }
            Value::Null => {}
            v => out.push((v, chosen)),
        }
    }

    /// Is `x` a local vector literal's backing store (`main_vector<T>`)?
    fn is_vector_backing(&self, x: u16) -> bool {
        !self.params.contains(&x)
            && self
                .data
                .body(self.d_nr)
                .variables
                .tp(x)
                .heap_def_nr()
                .is_some_and(|n| self.data.def(n).name().starts_with("main_vector<"))
    }

    /// Does this op put no element in a vector it is given: it reads the header or the length,
    /// writes the empty header, sets room aside, or releases it?
    fn reads_no_element(name: &str, args: &[Value]) -> bool {
        matches!(
            name,
            "OpGetField"
                | "OpPreAllocVector"
                | "OpLengthVector"
                | "OpVectorIsNull"
                | "OpConvBoolFromRef"
                | "OpFreeRef"
                | "t_6vector_len"
        ) || name == "OpSetInt4" && matches!(args.last().map(Value::unspan), Some(Value::Int(0)))
    }

    /// The list a hook or a free is given as a tuple's member (`t.0`): its type, and the key its
    /// stores are recorded under.
    fn list_member(&self, args: &[Value]) -> Option<(&crate::data::Type, u16)> {
        let Value::TupleGet(t, i) = args.first()?.unspan() else {
            return None;
        };
        let function = &self.data.body(self.d_nr).variables;
        let crate::data::Type::Tuple(elems) = function.tp(*t).base() else {
            return None;
        };
        let tp = elems.get(*i as usize)?;
        matches!(tp.base(), crate::data::Type::Vector(..))
            .then(|| super::member_key(*t, *i))?
            .map(|k| (tp, k))
    }

    /// `@FR-H-Drop`: a record whose type owns a droppable is released with its hook — the hook
    /// (or its cascade) runs, then the store goes.  An `OpFreeRef` of such a variable on a store
    /// no path here ran the hook on releases the resource's record without running it
    /// (a fallback literal freed beside a chain arm, its hook dropped with the guard around
    /// it).  Not inside a drop function: its own frees are the cascade.
    /// `LOFT_RECORDS_NO_LEASE=1` turns it off (`@PLN228` P9).
    pub(super) fn hook_skipped(&mut self, d: u32, args: &[Value], st: &State) {
        if self.data.def(d).name() != "OpFreeRef"
            || !self.data.any_drop_hook()
            || self.data.is_drop_function(self.d_nr)
            || !super::lease_on()
        {
            return;
        }
        if let Some((tp, k)) = self.list_member(args) {
            if self.data.type_owns_droppable_anywhere(tp)
                && self.data.release_cascade_nr(tp) != u32::MAX
                && Self::stores_of(&Self::pts(st, k)).iter().any(|s| {
                    info_of(st, *s).has(LIVE)
                        && !info_of(st, *s).has(HANDED)
                        && !st.dropped.contains(s)
                })
            {
                let name = self.var_name(k);
                self.find(
                    "copied-lease",
                    u32::MAX,
                    format!(
                        "the list `{name}` is released by OpFreeRef without the drop hooks of its \
                         items: the resource leaks"
                    ),
                );
            }
            return;
        }
        let Some(v) = Self::first_var(args, 0) else {
            return;
        };
        // A free the code generator does not emit releases nothing.
        if self.free_not_emitted(v) {
            return;
        }
        let function = &self.data.body(self.d_nr).variables;
        let tp = function.tp(v).clone();
        // A type with no release function (a closure record that only borrows its captures)
        // holds no lease: its drop site runs nothing.  A collection's release is its own
        // cascade over the elements, as the scope pass emits it (`Data::release_cascade_nr`);
        // `LOFT_RECORDS_NO_COLLECTION_HOOK=1` asks records alone.
        let collection = matches!(tp.base(), crate::data::Type::Vector(..));
        if collection
            && crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_COLLECTION_HOOK").is_some())
        {
            return;
        }
        if !self.data.type_owns_droppable_anywhere(&tp)
            || self.data.release_cascade_nr(&tp) == u32::MAX
        {
            return;
        }
        // A value handed on (its hand-off flag may be true here) is freed bare: its lease went
        // with it to the structure that took it.
        let flag = function.var(crate::variables::VarName::made(&format!(
            "__hoff_{}",
            function.name(v)
        )));
        if flag != u16::MAX && st.flags.get(&flag) != Some(&false) {
            return;
        }
        let stores = Self::stores_of(&Self::pts(st, v));
        let live: Vec<SKey> = stores
            .iter()
            .copied()
            .filter(|k| info_of(st, *k).has(LIVE) && !info_of(st, *k).has(HANDED))
            .collect();
        // A store that reaches this free live and undropped leaks on the path that brought it,
        // whatever the other stores the variable may name: a self-update in a loop leaves the
        // variable naming its first record and the copy the last pass bound.
        if live.iter().all(|k| {
            st.dropped.contains(k)
                || st.dropped_unless.iter().any(|(d, _)| d == k)
                || st.placeholders.contains(k)
        }) {
            return;
        }
        let name = self.var_name(v);
        self.find(
            "copied-lease",
            u32::MAX,
            format!("`{name}` is released by OpFreeRef without its drop hook: the resource leaks"),
        );
    }

    /// What the slot at `off` of the record `w` holds names, as this frame's records know it:
    /// a capture slot's store, or a reference this frame wrote into the holder (`a.next = b`).
    pub(super) fn slot_names_at(st: &State, w: u16, off: Option<i32>) -> Pts {
        let mut h = Self::held_by_record(st, w, off);
        h.extend(st.points.get(&w).into_iter().flatten().copied());
        h
    }

    /// [`Self::slot_names_at`] at a known offset: what a callee's `Slot` answer names here.
    pub(super) fn slot_names(st: &State, w: u16, off: i32) -> Pts {
        Self::slot_names_at(st, w, Some(off))
    }

    /// Where the operands of a record copy stand, as `(source, destination)`.  `OpSetChildRec` writes
    /// its source as a record of its own behind the field that names it, in the store of the field's
    /// record (`handoff::record_copy`): the lease moves as it does with `OpCopyRecord`.
    fn copied_operands(&self, d: u32, args: &[Value]) -> Option<(usize, usize)> {
        if d == self.ops.copy_record {
            Some((0, 1))
        } else if d == self.ops.set_child_rec && args.len() == 3 {
            Some((1, 0))
        } else {
            None
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one branch per op family the records give a meaning to"
    )]
    pub(super) fn call(
        &mut self,
        node: &Value,
        d: u32,
        args: &[Value],
        st: State,
    ) -> Option<(State, Val)> {
        let ops = self.ops;
        let mut st = st;
        // `@FR-G-Call` — the closure moves into the generator's frame, whose end releases it and
        // what it captured: this frame is done with it, and the name holds nothing.
        if self.data.def(d).name() == "OpCoroutineAdopt"
            && let [handle, Value::Var(f)] = args
        {
            let (mut s, val) = self.eval(handle, st)?;
            let closure = Self::read(&s, *f);
            Self::hand_on(&mut s, &closure);
            self.bind(&mut s, *f, &Val::null());
            return Some((s, val));
        }
        self.handed_off_drop(d, args, &mut st);
        self.buffer_written(d, args, &mut st);
        self.emptied_at_scope_end(d, args, &st);
        self.record_emptied(d, args, &st);
        self.written_over(d, args, &mut st);
        self.buffer_held(d, args, &mut st);
        self.pointer_overwritten(d, args);
        // An append moves the source's elements, and their lease with them, into the
        // destination (a tuple member's move, `OpAppendVector(_tupcopy_N, t.0)`): the source's
        // wrapper is freed bare after it.  An adoption is the same move, of a returned answer into
        // the caller's buffer (`OpAdoptVector(__retbuf, __fwd)`, loft#2984), and so is a whole
        // write of a list a temporary carries (`OpReplaceVector(b.v, __p154_rhs_N)`).
        if matches!(
            self.data.def(d).name(),
            "OpAppendVector" | "OpAdoptVector" | "OpReplaceVector"
        ) && let Some(src) = args.get(1)
        {
            for k in Self::stores_of(&Self::copy_source_pts(&st, src)) {
                st.dropped.insert(k);
                st.owed.remove(&k);
            }
        }
        // A cleared collection holds nothing a hook releases: a hook after the clear finds it
        // empty, so the per-pass record starts over for its store (`OpClearVector(w)` after
        // `w`'s cascade, before its scope end).
        if self.data.def(d).name() == "OpClearVector"
            && let Some(x) = args.first()
        {
            // A literal's backing is emptied through its one field (`emptied_backing`).
            let cleared = match self.backing_of_field(x) {
                Some(b) => Self::stores_of(&Self::pts(&st, b)),
                None => Self::stores_of(&Self::copy_source_pts(&st, x)),
            };
            for k in &cleared {
                st.hooked_this_pass.retain(|(h, _)| h != k);
                st.owed.remove(k);
            }
            self.hand_offs_emptied(&cleared, &mut st);
        }
        if let Some((from_at, to_at)) = self.copied_operands(d, args)
            && let Some(src) = args.get(from_at)
        {
            // A record copy moves the source's lease to the copy: the displacement before a
            // rebind (`OpCopyRecord(x, __disp_N)`, `x` re-minted after it) and a tuple member's
            // fill (`OpCopyRecord(t.0, __ref_p2_N)`, the source freed bare) both run the hook
            // on the copy alone.
            let from = Self::stores_of(&Self::copy_source_pts(&st, src));
            // An ELEMENT copied out of a vector takes that element's lease alone: the vector still
            // owes the hooks of the others (`[two()[1]!]`, loft#3008).
            let whole: Vec<SKey> = from
                .iter()
                .copied()
                .filter(|k| !self.element_of_a_vector(&st, src, *k))
                .collect();
            for k in &whole {
                st.owed.remove(k);
            }
            st.dropped.extend(whole);
            // The destination holds new content, with a lease of its own — or the lease a
            // code-generator copy already took, carried on (a displacement of that copy's
            // source still names it).
            let carried = from.iter().find_map(|k| st.lease_copied.get(k).copied());
            if let Some(dst) = Self::first_var(args, to_at) {
                for k in Self::stores_of(&Self::pts(&st, dst)) {
                    st.dropped.remove(&k);
                    st.dropped_must.remove(&k);
                    st.hooked_this_pass.retain(|(h, _)| *h != k);
                    st.dropped_unless.retain(|(d, _)| *d != k);
                    st.lease_copied.remove(&k);
                    if let Some(c) = carried {
                        st.lease_copied.insert(k, c);
                    }
                }
            }
        }
        // `@FR-R-HostStore`: a result its function drops is released by record — its store whole
        // where that is not the answer's, as `OpFreeRefIfDistinct(rec, answer)` frees it; a record
        // of the answer's store goes and the store lives on.
        if self.data.def(d).name() == "OpReleaseRecIfDistinct"
            && let Some(free_if) = ops
                .conditional
                .iter()
                .copied()
                .find(|c| self.data.def(*c).name() == "OpFreeRefIfDistinct")
        {
            return Some((
                self.free_op(free_if, &args[..args.len().min(2)], st),
                Val::null(),
            ));
        }
        if ops.unconditional.contains(&d) || d == ops.text_free || ops.conditional.contains(&d) {
            let mut st = self.free_op(d, args, st);
            if self.resets.contains(&(std::ptr::from_ref(node) as usize))
                && let Some(x) = Self::first_var(args, 0)
            {
                // The free's variable is reset to null right after it.  Where it had (maybe)
                // ended a store, the store keeps that fact under a placeholder name, so a
                // later free of the same store by another name still reads as a second one.
                for info in st.stores.values_mut() {
                    forget_holder(info, x);
                    if info.ended.remove(&x) {
                        info.ended.insert(FREED_NAME);
                    }
                    if let Some(sn) = info.stale.as_mut()
                        && sn.remove(&x)
                    {
                        sn.insert(FREED_NAME);
                    }
                    // A record local reset to null names no record: a store said to be live
                    // only where it names one says nothing any more, as at a bind.
                    // `LOFT_RECORDS_NO_RESET_FORGETS_SOME=1` keeps it.
                    if info.live_some.contains(&x)
                        && !crate::env_once!(
                            std::env::var_os("LOFT_RECORDS_NO_RESET_FORGETS_SOME").is_some()
                        )
                    {
                        info.live_some.clear();
                    }
                }
                st.vars.remove(&x);
                super::pairs::forget_var(&mut st, x);
            }
            // Reset where the guard let the free run: `x` names only what the witness may name
            // (the guard declined there), or null.
            if self
                .cond_resets
                .contains(&(std::ptr::from_ref(node) as usize))
                && let (Some(x), Some(w)) = (Self::first_var(args, 0), Self::first_var(args, 1))
            {
                let wp = Self::pts(&st, w);
                let kept: Pts = Self::pts(&st, x)
                    .into_iter()
                    .filter(|p| {
                        matches!(p, Pt::Store(_) | Pt::Param(_) | Pt::Slot(..)) && wp.contains(p)
                    })
                    .chain(std::iter::once(Pt::Null))
                    .collect();
                for (k, info) in &mut st.stores {
                    if !kept.contains(&Pt::Store(*k)) {
                        forget_holder(info, x);
                        if info.ended.remove(&x) {
                            info.ended.insert(FREED_NAME);
                        }
                    }
                }
                if kept.len() == 1 {
                    st.vars.remove(&x);
                } else {
                    st.vars.insert(x, kept);
                }
                super::pairs::forget_var(&mut st, x);
            }
            return Some((st, Val::null()));
        }
        // `OpFnRefDetachShared(old, new)` (loft#1609): the closure half of `old` is nulled where
        // it shares a store with `new` — the rebind or link write handed that closure on, so
        // the release of `old` that follows finds nothing.  Followed where the share is
        // certain: `old` names exactly the one store `new` names; and where `new` names exactly
        // one store `old` may hold among others, `old` lets go of that one; where `new` names
        // that one store or something `old` never holds (null, a caller's store, another one),
        // the two are its alternative holders.  Elsewhere `old` keeps its stores.
        // `LOFT_RECORDS_NO_DETACH_PART=1` reads the partial case as keeping every store, and
        // `LOFT_RECORDS_NO_DETACH_MAYBE=1` the alternative one.
        if self.data.def(d).name() == "OpFnRefDetachShared"
            && let (Some(old), Some(new)) = (Self::first_var(args, 0), Self::first_var(args, 1))
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_DETACH_SHARED").is_some())
        {
            let held = Self::pts(&st, old);
            let mut named = Self::pts(&st, new);
            // A store `new` reaches through a factory's capture (`factory_shared`, @C180) is
            // the CAPTURED argument's, not the closure record `new` holds, and the run-time
            // test compares records: `old` keeps it (loft#2831).
            if !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_FN_FRESH").is_some()) {
                named.retain(|p| !matches!(p, Pt::Store(k) if self.borrowed_by(new, *k)));
            }
            // …and one `old` reaches that way is no record of `old`'s: `b = wrap(f)` stands beside
            // `f` as a closure of its own.  `LOFT_RECORDS_NO_TAKER_GONE=1` reads the two as one.
            if !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_TAKER_GONE").is_some()) {
                named.retain(|p| !matches!(p, Pt::Store(k) if self.fn_borrows(old, *k)));
            }
            let mut s = st;
            // `old` may also be null on some path: a null fn-ref releases nothing, so standing it
            // down there changes nothing (`LOFT_RECORDS_NO_DETACH_NULL=1` asks for the store alone).
            let null_ok =
                !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_DETACH_NULL").is_some());
            let one = matches!(Self::stores_of(&held)[..], [k]
                if held.iter().all(|p| *p == Pt::Store(k) || (null_ok && *p == Pt::Null))
                    && named.iter().all(|p| *p == Pt::Store(k))
                    && !named.is_empty());
            // …or several, where both names must-hold each of them (a copy `k = h` of a
            // fn-ref built in branches): wherever one of those stores is live, both name it.
            let same = !held.is_empty()
                && held == named
                && held.iter().all(|p| matches!(p, Pt::Store(_)))
                && Self::stores_of(&held).iter().all(|k| {
                    let info = info_of(&s, *k);
                    info.has(LIVE) && info.live.contains(&old) && info.live.contains(&new)
                });
            // …or `new` is a plain copy of `old` neither has been bound away from since
            // (`k = h`): the two name one value on every path, so they share every store.
            let copy = copy_alias()
                && s.copies.contains(&(old.min(new), old.max(new)))
                && !held.is_empty()
                && held == named;
            if copy {
                // Wherever `old` held a store, its copy `new` holds it too: `new` takes over
                // `old`'s holder role before `old` lets go.
                for info in s.stores.values_mut() {
                    if info.live.contains(&old) {
                        info.live.insert(new);
                    }
                    for alt in &mut info.alts {
                        if alt.contains(&old) {
                            alt.insert(new);
                        }
                    }
                    // A name now in every alternative holds the store on every path.
                    if let Some(first) = info.alts.first() {
                        let every: BTreeSet<u16> = info
                            .alts
                            .iter()
                            .skip(1)
                            .fold(first.clone(), |m, a| m.intersection(a).copied().collect());
                        info.live.extend(every);
                        let live = info.live.clone();
                        info.alts = normal_alts(std::mem::take(&mut info.alts), &live);
                    }
                }
            }
            if one || same || copy {
                self.bind(&mut s, old, &Val::null());
            } else if let [k] = Self::stores_of(&named)[..]
                && named.iter().all(|p| *p == Pt::Store(k))
                && held.contains(&Pt::Store(k))
                && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_DETACH_PART").is_some())
            {
                // …or `new` names exactly one store `old` MAY hold among others (`pick = if c {
                // fwd } else { inner }`, loft#2923): on the path where `old` names it the detach
                // nulls `old`, so after it `old` names that store on no path and keeps the rest.
                let mut rest = held;
                rest.remove(&Pt::Store(k));
                rest.insert(Pt::Null);
                s.vars.insert(old, rest);
                if let Some(info) = s.stores.get_mut(&k) {
                    forget_holder(info, old);
                }
            } else if let [k] = Self::stores_of(&named)
                .into_iter()
                .filter(|k| held.contains(&Pt::Store(*k)))
                .collect::<Vec<_>>()[..]
                && !named.contains(&Pt::Unknown)
                && s.stores
                    .get(&k)
                    .is_some_and(|i| i.live.contains(&old) && i.alts.is_empty())
                && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_DETACH_MAYBE").is_some())
            {
                // …or `new` names that one store or one `old` does not hold (`pick = if c { fwd }
                // else { inner }`, `inner` capturing nothing, loft#2925; `r = larger(p, f)`, `p` a
                // parameter) while `old` holds it on every path: on
                // each path exactly one of the two names it after the detach, so `old` keeps it
                // as one alternative and `new` is the other, and a release of `old` ends it only
                // where `old` still names it.
                let mut maybe = held;
                maybe.insert(Pt::Null);
                s.vars.insert(old, maybe);
                if let Some(info) = s.stores.get_mut(&k) {
                    info.live.remove(&old);
                    let with = |n: u16| {
                        let mut a = info.live.clone();
                        a.insert(n);
                        a
                    };
                    let alts = vec![with(old), with(new)];
                    let live = info.live.clone();
                    info.alts = normal_alts(alts, &live);
                }
            }
            return Some((s, Val::null()));
        }
        // `OpInitRefSentinel(v)`: `v` is reset to null and names no store from here.
        if self.data.def(d).name() == "OpInitRefSentinel"
            && let Some(x) = Self::first_var(args, 0)
        {
            let mut s = st;
            self.bind(&mut s, x, &Val::null());
            return Some((s, Val::null()));
        }
        // `OpPutRef(dst, src)`: a raw copy of the reference — `dst` names exactly the stores
        // `src` names.  A never-free `dst` is a witness (an entry snapshot `__ref_1 = v`,
        // `ensure_rebind_witness`) and owns none of them; any other takes them over (a buffer
        // rotation `__ref_1 = __ref_2; __ref_2 = l`).
        if self.data.def(d).name() == "OpPutRef"
            && let Some(dst) = Self::first_var(args, 0)
            && let Some(src) = args.get(1)
        {
            let (mut s, value) = self.eval(src, st)?;
            let witness = dst < self.data.body(self.d_nr).variables.count()
                && self.data.body(self.d_nr).variables.is_skip_free(dst);
            let bound = if witness {
                Val {
                    pts: value.pts,
                    corr: BTreeSet::new(),
                }
            } else {
                value
            };
            self.bind(&mut s, dst, &bound);
            if !witness && let Some(sv) = Self::first_var(args, 1) {
                Self::copy_alts(&mut s, dst, sv);
            }
            return Some((s, Val::null()));
        }
        if d == ops.database
            && let Some(x) = Self::first_var(args, 0)
        {
            // `OpDatabase` re-inits a LIVE store in place and mints only where the variable is
            // null (or names a freed store): a callee filling its hidden buffer answers the
            // caller's store, not one of its own (`state/io.rs::database`).
            let cur = Self::pts(&st, x);
            // A keyed re-mint through a view of a field of the CALLER's record clears the
            // caller's store (`keyed_remint_container`): a store this frame does not own ends.
            for p in &cur {
                if let Pt::Param(r) = *p
                    && self.keyed_remint_container(x, r)
                {
                    let (xn, rn) = (self.var_name(x), self.var_name(r));
                    self.find(
                        "wrong-end",
                        u32::MAX,
                        format!("the re-mint of {xn} clears the caller's store `{rn}`"),
                    );
                }
            }
            if let Some(source) = self.copy_source_in(&st, x) {
                let (xn, sn) = (self.var_name(x), self.var_name(source));
                self.find(
                    "wrong-end",
                    u32::MAX,
                    format!("the re-mint of {xn} clears `{sn}`, which the copy after it reads"),
                );
            }
            let kept: Pts = cur
                .iter()
                .copied()
                .filter(|p| match p {
                    Pt::Param(_) | Pt::Slot(..) => true,
                    // A store this frame handed on (written back through a `&` parameter,
                    // into a field) still exists: the slot naming it is re-initialised in place.
                    Pt::Store(k) => {
                        let info = info_of(&st, *k);
                        (info.has(LIVE) || info.has(HANDED)) && !info.has(ENDED)
                    }
                    _ => false,
                })
                .collect();
            let mut st = st;
            self.keyed_ended.clear();
            self.remint_ends_placed(&mut st, x, &kept, true);
            // A re-minted store holds new content, with a lease of its own.
            for k in Self::stores_of(&kept) {
                st.dropped.remove(&k);
                st.dropped_must.remove(&k);
                st.hooked_this_pass.retain(|(h, _)| *h != k);
                st.dropped_unless.retain(|(d, _)| *d != k);
                st.lease_copied.remove(&k);
                st.tagged.remove(&k);
            }
            // A loop pass that freed this site's store and reset `x` joins, at the head, a pass
            // that kept it: live where `x` names it, ended where `x` is null.  Re-initialised in
            // place on the first paths and minted on the others, `x` names a live store from
            // this site after either, and only `x` must-holds it.  The ended store a stale name
            // may still reach moves to the older generation.
            let here = self
                .site_of
                .get(&(std::ptr::from_ref(node) as usize))
                .copied();
            if let Some(site) = here
                && let [k] = Self::stores_of(&cur)[..]
                && k.site == site
                && !k.older
                && cur.iter().all(|p| matches!(p, Pt::Null | Pt::Store(_)))
                && !st.slots.contains_key(&k)
                && let info = info_of(&st, k)
                && info.has(LIVE)
                && info.has(ENDED)
                && !info.has(HANDED)
                && info.live.contains(&x)
                && info.captured_by.is_empty()
            {
                let old = SKey { site, older: true };
                let mut ended = info.ended.clone();
                ended.remove(&x);
                let part = SInfo {
                    status: info.status & !LIVE,
                    ended,
                    ..Default::default()
                };
                let merged = match st.stores.get(&old) {
                    Some(o) => join_info(o, &part),
                    None => part,
                };
                st.stores.insert(old, merged);
                for (&v, p) in &mut st.vars {
                    if v != x && p.contains(&Pt::Store(k)) {
                        p.insert(Pt::Store(old));
                    }
                }
                for p in st.points.values_mut() {
                    if p.contains(&Pt::Store(k)) {
                        p.insert(Pt::Store(old));
                    }
                }
                st.stores.insert(
                    k,
                    SInfo {
                        status: LIVE,
                        ..Default::default()
                    },
                );
                let val = Val {
                    pts: [Pt::Store(k)].into(),
                    corr: [k].into(),
                };
                self.bind(&mut st, x, &val);
                return Some((st, Val::null()));
            }
            // A HIDDEN buffer parameter is null where the caller handed the sentinel, and this
            // `OpDatabase` mints there (`Origin::MintInto`): read as re-initialised only, the
            // function answered the parameter alone (`Arg`), and a caller handing null lost the
            // store it made (`tail = if … { unspan(…) } else { NdNull }`).
            // `LOFT_RECORDS_NO_HIDDEN_PARAM_MINT=1` reads it as re-initialised.
            let hidden_param = !crate::env_once!(
                std::env::var_os("LOFT_RECORDS_NO_HIDDEN_PARAM_MINT").is_some()
            ) && cur.contains(&Pt::Param(x))
                // A RECORD return's buffer: a collection's is minted by the caller before the
                // call (`@FR-O-LazyBuffer`), so the callee never meets its null.
                && !crate::parser::vectors::is_collection(
                    self.data.def(self.d_nr).returned().base(),
                )
                && self.params.iter().position(|q| *q == x).is_some_and(|i| {
                    self.data
                        .def(self.d_nr)
                        .attributes()
                        .get(i)
                        .is_some_and(|a| a.hidden)
                });
            let val = if !kept.is_empty() && kept.len() == cur.len() && !hidden_param {
                Val {
                    corr: Self::stores_of(&kept).into_iter().collect(),
                    pts: kept,
                }
            } else if let Some(own) = {
                // A loop's head joins the null of the first pass with the store an earlier
                // pass made here: on the null path this `OpDatabase` makes that same store
                // (later passes find it live and re-init it in place), not another generation.
                let site = self
                    .site_of
                    .get(&(std::ptr::from_ref(node) as usize))
                    .copied();
                site.and_then(|site| {
                    kept.iter().find_map(|p| match p {
                        Pt::Store(k) if k.site == site && !k.older => Some(*k),
                        _ => None,
                    })
                })
            } {
                // A store of another site `x` must-holds is re-initialised in place where `x`
                // names it, so it stays correlated with `x` as well.
                let mut corr: BTreeSet<SKey> = Self::stores_of(&kept)
                    .into_iter()
                    .filter(|k| info_of(&st, *k).live.contains(&x))
                    .collect();
                corr.insert(own);
                Val { pts: kept, corr }
            } else {
                let origin = self
                    .params
                    .iter()
                    .position(|p| *p == x)
                    .map_or(Origin::Mint, |i| Origin::MintInto(i as u16));
                let site = self.site(node, origin);
                // A store that may also have ended (a loop that ran no pass joins the store an
                // earlier pass freed) is still `x`'s where it is live, when `x` names it wherever
                // it is live: re-initialised in place there, minted on the other paths.
                let mut kept = kept;
                for p in &cur {
                    if let Pt::Store(k) = p
                        && k.site != site
                        && let info = info_of(&st, *k)
                        && info.has(LIVE)
                        && info.live.contains(&x)
                    {
                        kept.insert(*p);
                    }
                }
                // A store `x` holds is re-initialised in place, so it stays live exactly where
                // `x` names it — as correlated with `x` as the store the null path makes.
                let mut corr: BTreeSet<SKey> = Self::stores_of(&kept)
                    .into_iter()
                    .filter(|k| info_of(&st, *k).live.contains(&x))
                    .collect();
                let k = Self::fresh(&mut st, site);
                let backing = self.is_vector_backing(x);
                self.sites[site as usize].backing = backing;
                if (backing || self.data.body(self.d_nr).variables.is_caller_hidden_buf(x))
                    && super::placeholder_on()
                {
                    st.placeholders.insert(k);
                }
                corr.insert(k);
                let mut pts = kept;
                pts.insert(Pt::Store(k));
                Val { pts, corr }
            };
            // Compared with what `x` names NOW: a mint at the site of a store `x` named moved
            // that store to the older generation, so `x` names the older key while the new
            // store took the key `x` named before.
            if val.pts != Self::pts(&st, x) {
                self.bind(&mut st, x, &val);
            }
            return Some((st, Val::null()));
        }
        match self.data.def(d).name() {
            // A variant written into a record's tag: present (non-zero) or absent (zero) from
            // here, until the store is minted again (`State::tagged`).
            "OpSetEnum" if args.len() == 3 && matches!(args[1].unspan(), Value::Int(0)) => {
                if let (Value::Var(x), Value::Enum(n, _)) = (args[0].unspan(), args[2].unspan()) {
                    for k in Self::stores_of(&Self::pts(&st, *x)) {
                        if *n == 0 {
                            st.tagged.remove(&k);
                        } else {
                            st.tagged.insert(k);
                        }
                    }
                }
            }
            _ => {}
        }
        // @C180 — a fn-ref's own operations (its release, its cascade, its record read out)
        // touch the closure RECORD alone, never the stores it borrows through a factory's
        // capture (`Self::borrowed_by`): those are read only by a call through it.  Read as a
        // use of every store it names, the release after the captured owner's own was a read
        // after the end that no run makes.
        let fn_ref_arg = if let Some(Value::Var(x)) = args.first().map(Value::unspan) {
            let var_tp = self.data.body(self.d_nr).variables.tp(*x);
            matches!(var_tp.base(), crate::data::Type::Function(..))
        } else {
            false
        };
        // The closure an identity test asks for: compared, not read, as a bare operand is.
        let compared_closure =
            std::mem::take(&mut self.identity_operand) && d == self.ops.fnref_closure;
        let own_record_op = fn_ref_arg
            && !compared_closure
            && !self.factory_shared.is_empty()
            && matches!(
                self.data.def(d).name(),
                "OpDropFnRef" | "OpFreeRef" | "OpFnRefClosure"
            );
        // A holder's own release — the bare free, a cascade with no `drop` hook of its type —
        // reads none of the records its stored references name (`@FR-H-RefHome`: a reference
        // owns nothing, `use_points`); a `drop` hook may, and is a read.
        // `LOFT_RECORDS_RELEASE_READS_POINTS=1` counts every argument as a read.
        let releasing = {
            let name = self.data.def(d).name();
            (name.starts_with("OpFree") || name.ends_with("_OpDropAll"))
                && !crate::env_once!(
                    std::env::var_os("LOFT_RECORDS_RELEASE_READS_POINTS").is_some()
                )
        };
        let outer_releasing = std::mem::replace(&mut self.releasing, releasing);
        let evaluate = || -> Option<(State, Vec<Val>)> {
            Some(if own_record_op {
                let mut s = st;
                let mut vals = Vec::with_capacity(args.len());
                for a in args {
                    let (s2, value) = self.eval(a, s)?;
                    if let Value::Var(x) = a.unspan() {
                        self.use_var_except_borrowed(&s2, *x, "a call");
                    }
                    vals.push(value);
                    s = s2;
                }
                (s, vals)
            } else if self.summaries.contains_key(&d) {
                self.user_call_args(args, st)?
            } else if matches!(
                self.data.def(d).name(),
                "OpEqRef" | "OpNeRef" | "OpStoreLive" | "OpRefIsNull" | "OpConvBoolFromRef"
            ) || (d == self.ops.distinct && identity_test_no_use())
                || compared_closure
            {
                // A reference COMPARISON reads the two references, never the stores they name:
                // comparing a freed store's reference with another is no use of it — the store
                // identity test (`OpDistinctStore`, `a.store_nr != b.store_nr`) too.  So are the
                // tests of a reference itself — null, naming a record — and the liveness test
                // (`@FR-L-CapOwn`'s guard), which exists to be asked of a store that may be freed.
                // A walk's snapshot release is NOT one of these: it reads the store the snapshot
                // lives in, so the scope sweep releases it before the collection it walks
                // (`get_free_vars`, `LOFT_NO_SCRATCH_FIRST`), and a release after that is a use
                // after the store's end.
                let mut s = st;
                let mut vals = Vec::with_capacity(args.len());
                for a in args {
                    self.identity_operand = d == self.ops.distinct;
                    let (s2, value) = self.eval(a, s)?;
                    self.identity_operand = false;
                    vals.push(value);
                    s = s2;
                }
                self.stale_identity(&s, d, args);
                (s, vals)
            } else if d == self.ops.set_dbref && args.len() == 3 && !set_dbref_value_use() {
                // A reference WRITTEN into a slot is handed over, not read: the record (written)
                // and the offset are uses, the value's store is not touched.
                let (s, mut vals) = self.args(&args[..2], st)?;
                let (mut s, value) = self.eval(&args[2], s)?;
                // The graphs still follow what the value names into the slot (`Run::operand`).
                self.shapes_arg(&mut s, &args[2]);
                vals.push(value);
                (s, vals)
            } else {
                self.args(args, st)?
            })
        };
        let evaluated = evaluate();
        self.releasing = outer_releasing;
        let (mut s, vals) = evaluated?;
        // (Comparing two stores puts nothing in either.)
        if d != self.ops.distinct && !Self::reads_no_element(self.data.def(d).name(), args) {
            for k in vals.iter().flat_map(|v| Self::stores_of(&v.pts)) {
                let site = &self.sites[k.site as usize];
                if site.backing || site.of_null {
                    s.placeholders.remove(&k);
                }
            }
        }
        // A copy that frees its source store (`COPY_FREE_SOURCE`, `OpSets::freed_source`):
        // the source's stores end here, except one the destination names, one a trailing
        // or one a trailing operand holds (the keyed replace's guarded arguments, compared
        // after the call): the runtime declines each.  A source that is no variable (a
        // join `if c { keep } else { mk() }`) frees what its value names.
        if let Some((src, dst)) = self.data.op_sets().freed_source(d, args) {
            let x = Self::first_var(args, src).or_else(|| args.get(src).and_then(Self::tail_var));
            let params = self.data.def(d).attributes().len();
            let held = || vals.iter().skip(params).map(|v| v.pts.clone());
            let kept: BTreeSet<SKey> = vals
                .get(dst)
                .map(|v| v.pts.clone())
                .into_iter()
                .chain(held())
                .flat_map(|pts| Self::stores_of(&pts))
                .collect();
            let name = format!("{} (its source)", self.data.def(d).name());
            // A source that may be a PARAMETER's store — a call that answers its argument on
            // some path (`@FR-F-Ret`'s join) — is released on that path too: the source-free
            // has no runtime guard but the destination and the trailing operands.  The caller still
            // owns that store.  `LOFT_RECORDS_NO_PARAM_SOURCE_FREE=1` leaves it unreported.
            let kept_params: BTreeSet<Pt> = vals
                .get(dst)
                .map(|v| v.pts.clone())
                .into_iter()
                .chain(held())
                .flat_map(|pts| {
                    pts.into_iter()
                        .filter(|p| matches!(p, Pt::Param(_) | Pt::Slot(..)))
                })
                .collect();
            let src_pts = x.map_or_else(
                || vals.get(src).map(|v| v.pts.clone()).unwrap_or_default(),
                |x| Self::pts(&s, x),
            );
            if src_pts
                .iter()
                .any(|p| matches!(p, Pt::Param(_) | Pt::Slot(..)) && !kept_params.contains(p))
                && !crate::env_once!(
                    std::env::var_os("LOFT_RECORDS_NO_PARAM_SOURCE_FREE").is_some()
                )
            {
                let what = x.map_or_else(
                    || "the value".to_string(),
                    |x| format!("`{}`", self.var_name(x)),
                );
                let detail = format!("{what} may be the caller's store, and {name} releases it");
                // The store is the caller's, in another frame: the graphs of this one do not
                // follow it, and may not veto the finding (loft#3582).
                self.caller_contract_found.insert(super::Finding {
                    kind: "wrong-end",
                    site: u32::MAX,
                    detail: detail.clone(),
                });
                self.find("wrong-end", u32::MAX, detail);
            }
            if let Some(x) = x {
                let freed: BTreeSet<SKey> = Self::stores_of(&Self::pts(&s, x))
                    .into_iter()
                    .filter(|k| !kept.contains(k))
                    .collect();
                if !freed.is_empty() {
                    self.end_only(&mut s, x, &name, true, Some(&freed));
                }
            } else if let Some(v) = vals.get(src) {
                // A store correlated with the value is live only where the value names it, so
                // the free ends it outright; any other only where the value may name it.
                for k in Self::stores_of(&v.pts) {
                    if kept.contains(&k) {
                        continue;
                    }
                    let pts = if v.corr.contains(&k) {
                        [Pt::Store(k)].into()
                    } else {
                        v.pts.clone()
                    };
                    s.vars.insert(FREED_NAME - 1, pts);
                    self.end_only(&mut s, FREED_NAME - 1, &name, true, Some(&[k].into()));
                }
                s.vars.remove(&(FREED_NAME - 1));
            }
        }
        let def = self.data.def(d);
        let def_body = self.data.body(d);
        if def.name().ends_with("_OpDropAll")
            && let Some(w) = Self::first_var(args, 0)
            && Self::is_record(&s, w)
        {
            self.end_slots(&mut s, w, "its cascade");
        } else if def.name().ends_with("_OpDropAll")
            && !def.name().contains("__closure_")
            && let Some(h) = Self::first_var(args, 0)
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_HOST_CASCADE_END").is_some())
        {
            // `@FR-L-CapOwn` (loft#2961) — the cascade of a struct runs the cascade of each
            // closure record in its fn fields: what such a record took over ends here.  (The
            // record a rewritten field displaces has a cascade of its own, `___oldrec_N`.)
            // `LOFT_RECORDS_NO_HOST_CASCADE_END=1` reads it as ending nothing.
            self.end_field_records(&mut s, h, "the cascade of its struct");
        }
        // `OpDropFnRef(f)` runs the same cascade on the record the fn-ref names
        // (`@FR-L-CapOwn`): where the record's own release stood down (`___clos_N` reset because
        // a fn-ref still names it), this is where its captures end.
        // `LOFT_RECORDS_NO_DROP_FNREF_CASCADE=1` leaves them live.
        // A closure type whose cascade was retired (`Data::retire_def_name`: an earlier build
        // owns the capture) releases nothing, so only a record every one of whose possible
        // types keeps a live `_OpDropAll` is cascaded; a mix is left alone, which can only
        // keep a finding.
        if def.name() == "OpDropFnRef"
            && !self
                .standdown_drops
                .contains(&(std::ptr::from_ref(node) as usize))
            && let Some(f) = Self::first_var(args, 0)
            && Self::is_record(&s, f)
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_DROP_FNREF_CASCADE").is_some())
        {
            // The emitter's own split (`get_free_vars::fnref_stand_down`): while a local
            // closure-record variable the frame releases still names the record, that record's
            // release (its hook) is the cascade, and the fn-ref's drop is the one that stands
            // down.  A record the frame never releases itself (written into a fn-ref through a
            // link) ends by the fn-ref's drop alone.
            // And a record another name may still hold (`k = h`, then `return k`) is not this
            // drop's: the detach ahead of it (`OpFnRefDetachShared`) nulls `f` wherever the two
            // share, which the records may not have followed.  A link onto `f`'s variable is not
            // another holder, nor is a closure variable the frame never releases.
            let function = &self.data.body(self.d_nr).variables;
            let records: Vec<SKey> = Self::stores_of(&Self::pts(&s, f))
                .into_iter()
                .filter(|k| {
                    !s.vars.iter().any(|(&v, p)| {
                        v != f
                            && p.contains(&Pt::Store(*k))
                            // A factory's answer borrows the record; it is no holder of it.
                            && !self.fn_borrows(v, *k)
                            && (v >= function.count()
                                || self.released_records.contains(&v)
                                || !(super::decide::is_record_name(function.label(v))
                                    || matches!(
                                        function.tp(v).base(),
                                        crate::data::Type::RefVar(_)
                                    )))
                    })
                })
                .collect();
            let freed: Option<Vec<(SKey, BTreeSet<i32>)>> = records
                .iter()
                .map(|k| self.cascade_frees(*k).map(|offs| (*k, offs)))
                .collect();
            if let Some(freed) = freed {
                let name = self.var_name(f);
                let f_may_be_null = Self::pts(&s, f).contains(&Pt::Null);
                // `f` names ONE record at run time, so its drop is one cascade: a store the
                // slots of two records it may name both hold (two generations of one build
                // site, after a loop) is ended once, not read as freed again by the second.
                // `LOFT_RECORDS_NO_DROP_ONCE=1` ends it per record.
                let once_off =
                    crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_DROP_ONCE").is_some());
                let mut ended_here = BTreeSet::new();
                for (k, offs) in freed {
                    let shared_in_live_slot = f_may_be_null
                        && s.slots.iter().any(|(&r, m)| {
                            r != k
                                && super::info_of(&s, r).has(super::LIVE)
                                && m.values().any(|v| v.pts.contains(&Pt::Store(k)))
                        });
                    if once_off {
                        ended_here.clear();
                    }
                    self.end_record_slots(
                        &mut s,
                        k,
                        &offs,
                        &name,
                        shared_in_live_slot,
                        &mut ended_here,
                    );
                }
            }
        }
        // A MEMBER copied out (`OpCopyRecord(OpGetField(w, …), dst)`) leaves its record whole: `w`'s
        // cascade still releases the member, so a copy of a type that owns a droppable and declares
        // no `OpCopy` takes `w`'s lease beside it, and a hook run on `w` after is the second drop
        // of one value (`@FR-H-Lease`, the copy a read through a member of a call result once
        // made).  Read once the arguments ran: a `!`-unwrapped call binds `w` inside the source.
        if let Some((from_at, to_at)) = self.copied_operands(d, args)
            && let Some(src) = args.get(from_at)
            && let Some(dst) = args.get(to_at).and_then(Value::base_var)
            && let Some(w) = self.member_copy_source(src)
            && self.copy_shares_a_lease(dst)
        {
            for k in Self::stores_of(&Self::pts(&s, w)) {
                s.lease_copied.insert(k, dst);
            }
        }
        // So does an ELEMENT copied out of a vector literal's own backing: the backing's cascade
        // still releases it (`q = [q[1]!]`, read out of the snapshot of `q`, loft#2993).
        // `LOFT_RECORDS_NO_ELEMENT_LEASE=1` turns it off.
        if d == ops.copy_record
            && let Some(Value::Var(src)) = args.first().map(Value::unspan)
            && let Some(dst) = args.get(1).and_then(Value::base_var)
            && !self.is_vector_backing(*src)
            && self.copy_shares_a_lease(*src)
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_ELEMENT_LEASE").is_some())
        {
            let into = Self::stores_of(&Self::pts(&s, dst));
            for k in Self::stores_of(&Self::pts(&s, *src)) {
                if self.sites[k.site as usize].backing && !into.contains(&k) {
                    s.lease_copied.insert(k, dst);
                }
            }
        }
        // So does a struct written over another that holds closures: the place's closures are
        // released as displaced and the copy takes `src`'s over, so `src`'s own cascade is the
        // second release of one closure (`@FR-L-CapOwn`, loft#3565).  Where a hand-off flag tells
        // which paths wrote it, the flag's guard spares it.
        if d == ops.copy_record
            && let Some(Value::Var(src)) = args.first().map(Value::unspan)
            && let Some(Value::Block(b)) = args.get(1).map(Value::unspan)
            && b.name == "displaced_closures"
            && let Some(host) = self.holder_root(b.operators.last())
            && self.releases_without_a_flag(*src)
        {
            for k in Self::stores_of(&Self::pts(&s, *src)) {
                s.lease_copied.insert(k, host);
            }
        }
        // A copy's source computed by its argument (a literal built in a work reference and
        // copied into a field, `OpCopyRecord({ …; __ref_p2_3 }, o.inner.h)`) names its store
        // only once evaluated: its lease moves to the copy as a variable's does (`call`).
        if let Some((from_at, to_at)) = self.copied_operands(d, args)
            && args
                .get(from_at)
                .is_some_and(|a| matches!(a.unspan(), Value::Block(_) | Value::Insert(_)))
            && let Some(v) = vals.get(from_at)
        {
            for k in Self::stores_of(&v.pts) {
                s.dropped.insert(k);
            }
            if let (Some(built), Some(host)) = (
                args.get(from_at).and_then(Self::tail_var),
                self.holder_root(args.get(to_at)),
            ) {
                self.placed_in.entry(host).or_default().insert(built);
            }
        }
        // …and so does the lease of what a copied CALL answers (`[mk(2), mk(3)]` of vectors: each
        // answer is copied into its element, and the buffer it came in is freed bare).  A read of
        // a place is no answer: its host still releases what it reads.
        // `LOFT_RECORDS_NO_COPIED_ANSWER_LEASE=1` leaves the lease with the buffer.
        if let Some((from_at, _)) = self.copied_operands(d, args)
            && args.get(from_at).is_some_and(|a| match a.unspan() {
                Value::Call(f, _) => !self.data.def(*f).is_operator(),
                Value::CallRef(..) => true,
                _ => false,
            })
            && let Some(answer) = vals.get(from_at)
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_COPIED_ANSWER_LEASE").is_some())
        {
            for k in Self::stores_of(&answer.pts) {
                s.dropped.insert(k);
                s.owed.remove(&k);
            }
        }
        // `OpCopyRecord(src, dst, tp)` copies the record's reference fields: a closure record
        // displaced into a copy (`__disp_N`, a captured type with a drop hook) leaves the stores
        // its slots name to the copy, whose cascade then releases them.
        if d == ops.copy_record
            && let (Some(src), Some(dst)) = (Self::first_var(args, 0), Self::first_var(args, 1))
        {
            let from: Vec<SKey> = Self::stores_of(&Self::pts(&s, src));
            let merged: Option<BTreeMap<i32, Val>> = from
                .iter()
                .filter_map(|k| s.slots.get(k))
                .fold(None, |acc: Option<BTreeMap<i32, Val>>, m| match acc {
                    None => Some(m.clone()),
                    Some(mut a) => {
                        for (o, v) in m {
                            let e = a.entry(*o).or_default();
                            e.pts.extend(v.pts.iter().copied());
                            e.corr = e.corr.intersection(&v.corr).copied().collect();
                        }
                        Some(a)
                    }
                });
            if let Some(merged) = merged {
                let frees: Option<BTreeSet<i32>> = from
                    .iter()
                    .map(|k| self.cascade_frees(*k))
                    .collect::<Option<Vec<_>>>()
                    .map(|each| each.into_iter().flatten().collect());
                for k in Self::stores_of(&Self::pts(&s, dst)) {
                    self.copied_cascades
                        .entry(k.site)
                        .and_modify(|known| match (known.as_mut(), &frees) {
                            (Some(known), Some(more)) => known.extend(more),
                            _ => *known = None,
                        })
                        .or_insert_with(|| frees.clone());
                    // The stores a call's answer held (`held_by_answer`) stay with the
                    // destination's store beside the copy's: a vector's store holds what each
                    // element copied into it brought.
                    let mut slots = merged.clone();
                    if let Some(before) = s.slots.get(&k).and_then(|m| m.get(&super::HELD_SLOT)) {
                        let held = slots.entry(super::HELD_SLOT).or_default();
                        held.pts.extend(before.pts.iter().copied());
                        held.corr.clear();
                    }
                    s.slots.insert(k, slots);
                    super::pairs::forget_store(&mut s, k);
                }
            }
        }
        // …and what a call's answer held for its callee (`held_by_answer`) moves with the copy to
        // the destination's store, a field's or an element's host included, and the place an
        // overwrite's block ends in (`{ <release the displaced closure>; g.h }`): the copy
        // takes the record's captures over, and the source is freed bare.
        let place = args.get(1).map(|a| match a.unspan() {
            Value::Block(b) => b.operators.last().unwrap_or(a),
            _ => a,
        });
        if d == ops.copy_record
            && let (Some(src), Some(dst)) = (Self::first_var(args, 0), self.holder_root(place))
        {
            let held = Self::held_in_answer(&s, src);
            if !held.is_empty() {
                for k in Self::stores_of(&Self::pts(&s, src)) {
                    if let Some(m) = s.slots.get_mut(&k) {
                        m.remove(&super::HELD_SLOT);
                    }
                }
                for k in Self::stores_of(&Self::pts(&s, dst)) {
                    let into = s
                        .slots
                        .entry(k)
                        .or_default()
                        .entry(super::HELD_SLOT)
                        .or_default();
                    into.pts.extend(held.iter().map(|h| Pt::Store(*h)));
                    into.corr.clear();
                }
            }
        }
        // …and its stored references: the copy points where the source did (`out.s = s`,
        // `@FR-H-RefHome`'s copy route).
        if d == ops.copy_record
            && let (Some(src), Some(dst)) =
                (Self::first_var(args, 0), self.holder_root(args.get(1)))
        {
            Self::carry_points(&mut s, src, dst);
        }
        // The lease of what an appended CALL answers moves with its elements too (`q += f(2)`), and
        // that of one that replaces a field's list (`H { l: f(2) }`): only the evaluated argument
        // says which store that is.
        if matches!(def.name(), "OpAppendVector" | "OpReplaceVector")
            && let (Some(Value::Call(..)), Some(answer)) =
                (args.get(1).map(Value::unspan), vals.get(1))
        {
            for k in Self::stores_of(&answer.pts) {
                s.dropped.insert(k);
                s.owed.remove(&k);
            }
        }
        // …and so does a literal's, whose bare free after the append releases no element.  A
        // local that a branch inside the value chooses is no move: it still releases the
        // elements it named, which the destination now holds too (`k += r ?? []`, loft#3097).
        if matches!(def.name(), "OpAppendVector" | "OpReplaceVector")
            && let Some(value) = args.get(1)
        {
            let into = self.holder_root(args.first());
            let mut arms = Vec::new();
            Self::appended_arms(value, false, &mut arms);
            for (arm, chosen) in arms {
                let Some(v) = Self::tail_var(arm) else {
                    continue;
                };
                let moves = !matches!(arm.unspan(), Value::Var(_));
                let shared = into.filter(|_| !moves && chosen && self.elements_share_a_lease(v));
                for k in Self::stores_of(&Self::pts(&s, v)) {
                    if moves {
                        s.dropped.insert(k);
                        s.owed.remove(&k);
                    } else if let Some(into) = shared {
                        s.lease_copied.insert(k, into);
                    }
                }
            }
        }
        // …and a whole collection's: the copied elements point where the source's did
        // (`out.items = v`, `out.items += v`, a keyed `out.m = m`; loft#2907).
        let coll = match def.name() {
            "OpAppendVector" | "OpReplaceVector" => Some((1, 0)),
            "OpReplaceKeyed" => Some((0, 1)),
            _ => None,
        };
        if let Some((from, to)) = coll
            && let (Some(src), Some(dst)) = (
                self.holder_root(args.get(from)),
                self.holder_root(args.get(to)),
            )
            && src != dst
        {
            Self::carry_points(&mut s, src, dst);
        }
        // A callee makes its answer anew in the buffer it is handed: what the record there
        // referred to before is gone.
        let refilled = if super::helper_links() {
            def.hidden_return_buffer_attr()
                .and_then(|i| match args.get(i).map(Value::unspan) {
                    Some(Value::Var(b)) => Some(*b),
                    _ => None,
                })
        } else {
            None
        };
        if let Some(b) = refilled {
            s.points.remove(&b);
            s.carried.remove(&b);
            s.linked.remove(&b);
        }
        // …and a callee's copy between two of its arguments (`fn put(o: Bag, v: vector<H>) {
        // o.items = v }`), from the callee's own records (`Run::carries`).
        if let Some(pairs) = self.carries.pairs.get(&d) {
            for &(from, to) in pairs {
                if let (Some(src), Some(dst)) = (
                    self.holder_root(args.get(from as usize)),
                    self.holder_root(args.get(to as usize)),
                ) && src != dst
                {
                    Self::carry_points(&mut s, src, dst);
                }
            }
        }
        // …and a callee's link of one argument's own record into another (`fn made(w: Win) ->
        // Mesh { w.mesh(9) }` links `w` into the buffer it answers): the holder argument
        // names the store the linked argument holds, which the caller still releases
        // (`Carries::links`, `@FR-H-RefHome`, loft#2859).
        if super::helper_links()
            && let Some(links) = self.carries.links.get(&d)
        {
            for &(from, to) in links {
                if let (Some(value), Some(dst)) = (
                    vals.get(from as usize),
                    self.holder_root(args.get(to as usize)),
                ) {
                    let stores: Pts = Self::stores_of(&value.pts)
                        .into_iter()
                        .map(Pt::Store)
                        .collect();
                    let params: Vec<u16> = value
                        .pts
                        .iter()
                        .filter_map(|p| match p {
                            Pt::Param(q) if *q != dst => Some(*q),
                            _ => None,
                        })
                        .collect();
                    if !stores.is_empty() {
                        s.points.entry(dst).or_default().extend(stores);
                    }
                    if !params.is_empty() {
                        s.linked.entry(dst).or_default().extend(params);
                    }
                }
            }
        }
        self.refilled = refilled.map(|b| super::Refill {
            buffer: b,
            points: s.points.get(&b).cloned(),
            carried: s.carried.get(&b).cloned(),
            linked: s.linked.get(&b).cloned(),
        });
        // A null written into a capture slot (`OpSetDbRef(w, off, OpNullRefSentinel())`, a
        // stand-down letting a record give up its capture): the slot holds null from here.
        if d == ops.set_dbref
            && slot_null()
            && let Some(value) = vals.get(2)
            && !value
                .pts
                .iter()
                .any(|p| matches!(p, Pt::Store(_) | Pt::Param(_) | Pt::Slot(..) | Pt::Unknown))
            && let Some(w) = Self::first_var(args, 0)
            && let Some(off) = Self::const_offset(args.get(1))
        {
            let recs = Self::stores_of(&Self::pts(&s, w));
            let strong = recs.len() == 1;
            self.pairs_slot_written(&mut s, w, Some(off), None, true);
            for k in recs {
                // The slot gives up what it held: the record holds none of it from here, on
                // the path where `w` names this record (`hold` reads the slot after this).
                // `LOFT_RECORDS_NO_NULL_SLOT_FORGETS=1` keeps the record as a holder.
                if !crate::env_once!(
                    std::env::var_os("LOFT_RECORDS_NO_NULL_SLOT_FORGETS").is_some()
                ) {
                    let held: Vec<SKey> = s
                        .slots
                        .get(&k)
                        .and_then(|m| m.get(&off))
                        .map(|v| Self::stores_of(&v.pts))
                        .unwrap_or_default();
                    for old in held {
                        if let Some(info) = s.stores.get_mut(&old) {
                            super::forget_holder(info, w);
                        }
                    }
                }
                if let Some(v) = s.slots.get_mut(&k).and_then(|m| m.get_mut(&off)) {
                    if strong {
                        v.pts = [Pt::Null].into();
                        v.corr.clear();
                    } else {
                        v.pts.insert(Pt::Null);
                    }
                }
            }
        }
        // A reference to a record a re-mint wiped, written into a field: every read of that
        // field from here finds the store re-initialised under it (`@FR-H-RefHome`).
        if d == ops.set_dbref
            && let Some(value) = vals.get(2)
            && !value.pts.is_empty()
            && value.pts.iter().all(|p| match p {
                Pt::Store(k) => self.reminted.contains(k) && !info_of(&s, *k).has(LIVE),
                _ => false,
            })
        {
            let what = Self::first_var(args, 2).map_or_else(
                || "a record".to_string(),
                |w| format!("`{}`", self.var_name(w)),
            );
            let host = Self::first_var(args, 0).map_or_else(
                || "a record".to_string(),
                |h| format!("`{}`", self.var_name(h)),
            );
            let ended_at = Self::stores_of(&value.pts)
                .first()
                .map(|k| self.ended_note(*k))
                .unwrap_or_default();
            self.find(
                "use-after-end",
                u32::MAX,
                format!(
                    "{what} is written into a field of {host} after the store it was built in \
                     was re-initialised: the field names a wiped record{ended_at}"
                ),
            );
        }
        if d == ops.set_dbref
            && let Some(value) = vals.get(2)
        {
            self.place_taken(args, &value.pts);
            if let Some(w) = Self::first_var(args, 0) {
                self.report_relay_into_leaving(w, Self::const_offset(args.get(1)), value);
            }
            let exit_hand = super::exit_slot_hand()
                && Self::first_var(args, 0).is_none()
                && self.owning_field_record_slot(args.first(), Self::const_offset(args.get(1)));
            match Self::first_var(args, 0) {
                // `@FR-L-CapOwn` (loft#2889) — a store the frame hands, at its release, to the
                // slot of the record its fn field holds: that record releases it.
                None if exit_hand => {
                    Self::hand_on_var(&mut s, Self::first_var(args, 2), value);
                }
                // A capture into a closure record that stays in this frame: the record holds
                // the store for as long as it lives, and the frame still releases it.
                Some(w) if self.is_closure_record(w) && !self.leaving.contains(&w) => {
                    self.hold(
                        &mut s,
                        w,
                        Self::const_offset(args.get(1)),
                        value,
                        Self::first_var(args, 2),
                    );
                }
                // A reference written into another store's field: that store holds it now —
                // unless a variable the program named still holds it, or it is the host's own
                // store.  A stored reference then only points (`reference<T>`), and the named
                // owner still releases the store (`u`'s child linked into `k.to`).
                // A capture into a fn field's record whose cascade does not release that slot
                // (a BORROWED capture, `@FR-L-CapOwn`, loft#2764): the record takes nothing
                // over, and the frame still owes the store its release.
                Some(w)
                    if self.is_closure_record(w)
                        && super::borrowed_capture_hold()
                        && Self::const_offset(args.get(1)).is_some_and(|at| {
                            let recs = Self::stores_of(&Self::pts(&s, w));
                            !recs.is_empty()
                                && recs.iter().all(|&k| {
                                    self.cascade_frees(k)
                                        .is_some_and(|offs| !offs.contains(&at))
                                })
                        }) =>
                {
                    self.hold(
                        &mut s,
                        w,
                        Self::const_offset(args.get(1)),
                        value,
                        Self::first_var(args, 2),
                    );
                }
                // `@FR-L-CapOwn` — a capture into a fn field's record whose host the captured
                // store holds, itself or through the records built in it: the record's cascade
                // runs only at its host's release, which waits on the capture's, so it takes
                // nothing over: the slot holds the store, and the frame still releases it.
                Some(w)
                    if self.is_closure_record(w)
                        && super::hosted_capture_hold()
                        && Self::capture_holds_host(&s, w, value) =>
                {
                    s.field_captures
                        .entry(w)
                        .or_default()
                        .extend(value.pts.iter().copied());
                    for k in Self::stores_of(&value.pts) {
                        if let Some(info) = s.stores.get_mut(&k) {
                            info.captured_by.insert(w);
                        }
                    }
                }
                // A capture into a record built inside another store (a fn field): the
                // record takes it over, and its slot still answers a guard that reads it.
                Some(w) if self.is_closure_record(w) => {
                    s.field_captures
                        .entry(w)
                        .or_default()
                        .extend(value.pts.iter().copied());
                    for k in Self::stores_of(&value.pts) {
                        if let Some(info) = s.stores.get_mut(&k) {
                            info.captured_by.insert(w);
                        }
                    }
                    Self::hand_on_var(&mut s, Self::first_var(args, 2), value);
                }
                _ => {
                    let function = &self.data.body(self.d_nr).variables;
                    let host: BTreeSet<SKey> = vals
                        .first()
                        .map(|h| Self::stores_of(&h.pts).into_iter().collect())
                        .unwrap_or_default();
                    // …or a compiler temporary the function frees: a stored reference only points
                    // (`@FR-H-RefHome`), and the temporary is the record's home.
                    let freed_temps = &self.freed_temps;
                    // `@FR-G-Hold`: a generator handle written into a field is that holder's own
                    // hold, released by its cascade — the variable that held it gives it up.
                    let handle = Self::first_var(args, 2).is_some_and(|v| {
                        v < function.count()
                            && matches!(function.tp(v).base(), crate::data::Type::Iterator(..))
                    });
                    let owned_elsewhere = |k: &SKey| {
                        host.contains(k)
                            || (!handle
                                && info_of(&s, *k).live.iter().any(|w| {
                                    *w < function.count()
                                        && (!function.is_compiler_generated(*w)
                                            || freed_temps.contains(w))
                                }))
                    };
                    let handed = Val {
                        pts: value
                            .pts
                            .iter()
                            .copied()
                            .filter(|p| !matches!(p, Pt::Store(k) if owned_elsewhere(k)))
                            .collect(),
                        corr: value
                            .corr
                            .iter()
                            .copied()
                            .filter(|k| !owned_elsewhere(k))
                            .collect(),
                    };
                    // What the frame still owns, the holder only points at.
                    let pointed: Pts = value
                        .pts
                        .iter()
                        .copied()
                        .filter(|p| matches!(p, Pt::Store(k) if owned_elsewhere(k)))
                        .collect();
                    Self::hand_on(&mut s, &handed);
                    // The holder is the variable the place is rooted at: a field of it, or a
                    // struct enum's variant inline in it, is written there too.
                    if let Some(h) = self.holder_root(args.first()) {
                        uncover_all(&mut s, &pointed);
                        if self.writes_its_only_reference(args.first()) {
                            s.points.remove(&h);
                        }
                        s.points.entry(h).or_default().extend(pointed);
                        // A parameter's own record written into the holder: the caller's
                        // argument store is what the holder names (`State::linked`).
                        if super::helper_links() {
                            let params: Vec<u16> = value
                                .pts
                                .iter()
                                .filter_map(|p| match p {
                                    Pt::Param(q) if *q != h => Some(*q),
                                    _ => None,
                                })
                                .collect();
                            if !params.is_empty() {
                                s.linked.entry(h).or_default().extend(params);
                            }
                        }
                    }
                }
            }
        }
        // `@FR-G-Call` — a handle written into a holder: the holder reads what its frame reads.
        if self.data.def(d).name() == "OpSetDbRef"
            && let Some(h) = self.holder_root(args.first())
            && let Some(value) = args.get(2)
        {
            self.frame_reads(&mut s, h, value);
        }
        // `OpReplaceKeyed(src, dst, tp)` wipes `dst`'s records and any co-located iteration
        // scratch in place (`@FR-I-Replace`), just as `OpDatabase` re-initialises a host store.
        if def.name() == "OpReplaceKeyed"
            && let Some(dst) = Self::first_var(args, 1)
            && Self::first_var(args, 0) != Some(dst)
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_REMINT_ENDS_PLACED").is_some())
        {
            let kept = Self::pts(&s, dst);
            self.remint_ends_placed(&mut s, dst, &kept, false);
        }
        // `OpEvacuate(h, fld, owner, tp)` copies the record `h`'s reference names, where it
        // lives in `owner`'s store, into `h`'s own and re-points the reference there
        // (`@FR-H-RefHome`): from here `h` points into `owner`'s store no more.
        if d == ops.evacuate
            && let (Some(h), Some(owner)) = (Self::first_var(args, 0), Self::first_var(args, 2))
        {
            let gone = Self::stores_of(&Self::pts(&s, owner));
            if let Some(p) = s.points.get_mut(&h) {
                p.retain(|x| !matches!(x, Pt::Store(k) if gone.contains(k)));
            }
        }
        // A fn-ref answer carries its closure record's store (`FnRef(_, w)` reads `w`), which
        // its type does not say: a callee handing its fn-typed parameter back (`fn pass(f) ->
        // fn(…) { f }`, summary `Arg`) answers the record its CALLER built, and the caller's
        // holder then names it beside the record's own local (loft#2512).  So does one that builds
        // its answer on another path (`Join`, loft#2929).  A closure the callee
        // always builds (`Fresh`) still reads as holding nothing: following it through a
        // rebind and a branch join is a step the records do not take yet.
        // `LOFT_RECORDS_NO_FN_RETURN=1` reads every fn-ref answer as holding nothing.
        let fn_answer = matches!(def.returned().base(), crate::data::Type::Function(..))
            && matches!(
                self.summaries.get(&d),
                Some(Summary::Arg(_) | Summary::Args(_) | Summary::Join(_))
            )
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_FN_RETURN").is_some());
        // A `par` loop's queue names the vector it iterates and its worker; the rows the body
        // reads answer from them until the results are dropped (`Run::par_row`).
        if def.name().starts_with("n_parallel_queue") {
            let worker = match args.get(4).map(Value::unspan) {
                Some(Value::Int(w)) => u32::try_from(*w).unwrap_or(u32::MAX),
                _ => u32::MAX,
            };
            s.par_open.push(super::ParQueue {
                refs: def.name() == "n_parallel_queue_ref",
                input: vals.first().cloned().unwrap_or_else(Val::unknown),
                worker,
            });
        } else if def.name().starts_with("n_parallel_buf_drop") {
            s.par_open.pop();
        }
        // `@FR-G-Hold` — an inline generator handle passed to a call that does not adopt it
        // (`inline_handle_needs_holder`) has no holder to release an unexhausted frame once
        // `LOFT_NO_INLINE_GEN_LIFT=1` leaves it unlifted.
        if crate::use_analysis::inline_handle_needs_holder(self.data, d) {
            for a in args {
                self.check_unlifted_inline_generator_arg(a);
            }
        }
        // `@FR-G-Own` — an advance answers a record or vector the consumer owns, fresh, or null once the
        // cursor is exhausted: whatever takes it releases it, and an inline read nothing takes
        // leaks it.  The op declares no answer, so it read as no store at all and
        // an unowned advance was invisible.  `LOFT_RECORDS_NO_ADVANCE_MINT=1` reads it so.
        // `(G-Own)` — an advance of a generator that yields what an argument brought in (`yield
        // p`) answers that argument's store: the closure record the caller built, which the
        // consumer then releases while the caller still holds it (loft#2909).  Null once the
        // cursor is exhausted.
        if def.name() == "OpCoroutineNext"
            && let Some(c) = Self::first_var(args, 0)
        {
            let handed: Pts = Self::stores_of(&Self::pts(&s, c))
                .into_iter()
                .flat_map(|k| self.sites[k.site as usize].yields.iter().copied())
                .collect();
            if !handed.is_empty() {
                for k in Self::stores_of(&handed) {
                    self.yield_shared.insert(k.site);
                }
                let mut pts = handed;
                pts.insert(Pt::Null);
                return Some((
                    s,
                    Val {
                        pts,
                        corr: BTreeSet::new(),
                    },
                ));
            }
        }
        if def.name() == "OpCoroutineNext"
            && self.steps_a_store(args)
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_ADVANCE_MINT").is_some())
        {
            let site = self.site(node, Origin::Call(d));
            self.sites[site as usize].advances = Self::first_var(args, 0);
            let k = Self::fresh(&mut s, site);
            return Some((
                s,
                Val {
                    pts: [Pt::Store(k), Pt::Null].into(),
                    corr: [k].into(),
                },
            ));
        }
        // `@FR-I-Peek` — a look answers the item the cursor keeps, or null: whatever takes it holds
        // a view of the cursor's store, and a release through that name ends it under the cursor.
        // `LOFT_RECORDS_NO_PEEK_VIEW=1` reads it as no store.
        if def.name() == "OpCursorPeek"
            && self.steps_a_store(args)
            && let Some(cursor) = vals.first()
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_PEEK_VIEW").is_some())
        {
            let mut pts = cursor.pts.clone();
            pts.insert(Pt::Null);
            return Some((
                s,
                Val {
                    pts,
                    corr: BTreeSet::new(),
                },
            ));
        }
        // `@FR-G-Hold` — a generator call answers a handle that holds a frame of its own: the
        // one hold the call hands over, which the handle's holder releases (`OpFreeRef`) or
        // hands on.  The type says no heap, so it read as no store, and two holders of one hold
        // releasing it each were invisible (loft#2748: `held = g` with no retain of its own).
        // `LOFT_RECORDS_NO_GENERATOR_FRAME=1` reads it so.
        if self.is_generator(d)
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_GENERATOR_FRAME").is_some())
        {
            let site = self.site(node, Origin::Call(d));
            // `(G-Own)` — what the arguments its yields hand over name (`Carries::yields`).
            let yields: Pts = self
                .carries
                .yields
                .get(&d)
                .into_iter()
                .flatten()
                .filter_map(|&i| vals.get(i as usize))
                .flat_map(|v| v.pts.iter().copied())
                .collect();
            self.sites[site as usize].yields = yields;
            let k = Self::fresh(&mut s, site);
            return Some((
                s,
                Val {
                    pts: [Pt::Store(k)].into(),
                    corr: [k].into(),
                },
            ));
        }
        let bodied =
            !matches!(def_body.code.unspan(), Value::Null) && !def.name().starts_with("Op");
        // @C180 — a factory's closure shares the arguments it captured (`(L-CapHeap)`): the
        // answer names their stores, so the owner's release before a read through the closure
        // is a read after the end.  `LOFT_RECORDS_NO_FACTORY_CAPTURE=1` reads it as holding none.
        if let Some(answer) = self.factory_answer(d, &vals) {
            if bodied {
                self.call_write_backs(&mut s, d, args);
            }
            // A factory may take over one argument while it captures another.
            self.take_moved(d, &vals, &mut s);
            return Some((s, answer));
        }
        // loft#2831 — a closure the callee builds and answers (`Fresh`) is a store of its own:
        // the holder releases it or hands it on, and a factory's answer that captured it reads
        // it.  Without it the
        // records saw no store a fn-ref local owns, so its release under a closure that still
        // read it was no read after the end.  `LOFT_RECORDS_NO_FN_FRESH=1` reads it as before.
        let fn_fresh = matches!(def.returned().base(), crate::data::Type::Function(..))
            && matches!(self.call_summary(d), Some(Summary::Fresh))
            && self
                .fn_fresh_calls
                .contains(&(std::ptr::from_ref(node) as usize))
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_FN_FRESH").is_some());
        // `@FR-L-CapOwn` — so is a tuple's closure member a callee built and answers (`t = q()`):
        // the tuple local's mirror releases it (`tuple_fn_mirror`), and without one nothing does.
        // `LOFT_RECORDS_NO_TUPLE_FN_FRESH=1` reads such an answer as holding nothing.
        let tuple_fn_fresh = matches!(def.returned().base(), crate::data::Type::Tuple(ms)
                if ms.iter().any(|m| matches!(m.base(), crate::data::Type::Function(..))))
            && matches!(self.summaries.get(&d), Some(Summary::Fresh))
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_TUPLE_FN_FRESH").is_some());
        let fn_fresh = fn_fresh || tuple_fn_fresh;
        if def.returned().heap_dep().is_none() && !fn_answer && !fn_fresh {
            if bodied {
                self.call_write_backs(&mut s, d, args);
            }
            return Some((s, Val::null()));
        }
        if !bodied {
            // An operator answering a reference answers one into its first argument's store;
            // a native's answer is not followed.
            if d == ops.place {
                let host = vals.into_iter().next().unwrap_or_else(Val::unknown);
                return Some(self.place(node, &host, s));
            }
            let val = if d == ops.get_dbref {
                // A stored reference read answers its REFERENT, which lives in another store
                // than the record holding it (`cur = cur.next`): what the records know that
                // slot holds, or nothing they follow.
                let held = match Self::first_var(args, 0) {
                    Some(w) => Self::slot_names_at(&s, w, Self::const_offset(args.get(1))),
                    None => Pts::new(),
                };
                // A slot of a record the CALLER brought in names a store the caller reaches
                // through it: never this function's to end or to hand back as fresh.  loft#2504
                // — the lambda's own closure record (its hidden `__closure` parameter): a capture
                // read out of it and relayed into a record this frame builds;
                // `LOFT_RECORDS_NO_CLOSURE_SLOT_PARAM=1` leaves that read unknown.  loft#2511 —
                // any other parameter (`h.link ?? S { … }` answered to the caller, who then
                // released the holder's record): `LOFT_RECORDS_NO_STORED_REF_PARAM=1` leaves it
                // unknown.  Not in a drop function: a cascade's `self` is a parameter too, and
                // ending what it holds is its job.
                let relayed = Self::first_var(args, 0).filter(|&w| {
                    let frame = &self.data.body(self.d_nr).variables;
                    frame.is_argument(w)
                        && (if frame.label(w) == "__closure" {
                            !crate::env_once!(
                                std::env::var_os("LOFT_RECORDS_NO_CLOSURE_SLOT_PARAM").is_some()
                            )
                        } else {
                            !self.data.is_drop_function(self.d_nr)
                                && !crate::env_once!(
                                    std::env::var_os("LOFT_RECORDS_NO_STORED_REF_PARAM").is_some()
                                )
                        })
                });
                if held.is_empty()
                    && let Some(w) = relayed
                {
                    // The closure's slot is followed as the closure record itself, the way its
                    // captures are relayed; another holder's slot names a record of its own.
                    let frame = &self.data.body(self.d_nr).variables;
                    let pt = match Self::const_offset(args.get(1)) {
                        Some(off) if frame.label(w) != "__closure" => Pt::Slot(w, off),
                        _ => Pt::Param(w),
                    };
                    Val {
                        pts: [pt].into(),
                        corr: BTreeSet::new(),
                    }
                } else if held.is_empty() {
                    Val::unknown()
                } else {
                    Val {
                        pts: held,
                        corr: BTreeSet::new(),
                    }
                }
            } else if def.name() == "OpStoreBufOnly" {
                // `@FR-R-HostStore`: the buffer where it is a store buffer, else null.
                let mut v = vals.into_iter().next().unwrap_or_else(Val::unknown);
                v.pts.insert(Pt::Null);
                v.corr.clear();
                v
            } else if matches!(def.name(), "OpNullRefSentinel" | "OpSlotTag") {
                // The null reference, or a tagged out-of-line field slot (`@PLN219`): neither
                // names an independent store of its own.
                Val::null()
            } else if def.name() == "OpCoroutineRetain"
                && self
                    .retain_binds
                    .contains(&(std::ptr::from_ref(node) as usize))
            {
                // A generator handle retained for a binding (`@FR-G-Hold`, including inside a
                // branch arm): a hold of its own, which the destination's holder frees or hands
                // on.
                let site = self.site(node, Origin::Call(d));
                let k = Self::fresh(&mut s, site);
                Val {
                    pts: [Pt::Store(k)].into(),
                    corr: [k].into(),
                }
            } else if def.name().starts_with("Op")
                && def
                    .attributes
                    .first()
                    .is_some_and(|a| matches!(a.typedef.base(), crate::data::Type::Text(_)))
            {
                // …unless that argument holds no store to answer into: a parse
                // (`OpCastVectorFromText(text, tp, checked)`) builds its answer in a store of its
                // own.  A checked one answers null for a text that does not fit, its store freed
                // by the parse (`Stores::record_from_text`); what it does answer is a value, its
                // variant's tag set.
                let site = self.site(node, Origin::Call(d));
                let k = Self::fresh(&mut s, site);
                let mut pts: Pts = [Pt::Store(k)].into();
                if matches!(args.get(2).map(Value::unspan), Some(Value::Int(c)) if c & 1 != 0) {
                    pts.insert(Pt::Null);
                    s.tagged.insert(k);
                }
                Val {
                    pts,
                    corr: [k].into(),
                }
            } else if def.name().starts_with("Op") {
                vals.into_iter().next().unwrap_or_else(Val::unknown)
            } else if def.name() == "n_parallel_buf_get_ref" {
                self.par_row(&s)
            } else {
                self.native_answer(node, d, &vals, &mut s)
            };
            return Some((s, val));
        }
        self.take_moved(d, &vals, &mut s);
        let summary = self.call_summary(d).unwrap_or(Summary::Unknown);
        self.buffer_handed(summary, args, &mut s);
        let mut val = match summary {
            Summary::Bottom => Val::null(),
            Summary::Unknown => Val::unknown(),
            Summary::Fresh => {
                let site = self.site(node, Origin::Call(d));
                if fn_fresh {
                    self.fn_fresh_sites.insert(site);
                }
                let k = Self::fresh(&mut s, site);
                // A `-> T?` callee may answer null instead: the store is live only where the
                // answer names it.
                let mut pts: Pts = [Pt::Store(k)].into();
                if matches!(def.returned(), crate::data::Type::Optional(_)) {
                    pts.insert(Pt::Null);
                }
                Val {
                    pts,
                    corr: [k].into(),
                }
            }
            // loft#2677 — handed a NULL buffer, the callee mints the record it answers on that
            // path, or answers the argument's store, borrowed: the answer owns only what the
            // callee made.  Handed a live buffer the answer is the buffer or the argument, a
            // store this frame already follows by another name, and it stays not followed.
            Summary::BufArg(buf, arg)
                if vals
                    .get(buf as usize)
                    .is_none_or(|v| v.pts.iter().all(|p| *p == Pt::Null)) =>
            {
                let mut pts = vals
                    .get(arg as usize)
                    .map(|v| v.pts.clone())
                    .unwrap_or_default();
                let mut corr = BTreeSet::new();
                let site = self.site(node, Origin::Call(d));
                let minted = Self::fresh(&mut s, site);
                pts.insert(Pt::Store(minted));
                corr.insert(minted);
                // A `-> T?` callee may answer null instead, as `Fresh` says: the stores are
                // named only where the answer is present.
                if matches!(def.returned(), crate::data::Type::Optional(_)) {
                    pts.insert(Pt::Null);
                }
                Val { pts, corr }
            }
            Summary::BufArg(..) => Val::unknown(),
            // The argument's store, BORROWED: the answer owns none of it, so a copy or a join
            // guard that consumes what its value owns leaves it with the argument's owner.
            Summary::Arg(i) => vals.get(i as usize).map_or_else(Val::unknown, |v| Val {
                pts: v.pts.clone(),
                corr: BTreeSet::new(),
            }),
            // A join over an argument that is NULL here is the callee's own mint: a callee
            // that answers its hidden buffer or a store it made, handed a null buffer, makes one
            // (`OpDatabase` on null).
            // One of several arguments' stores, borrowed: the answer owns none of them.
            Summary::Args(m) => {
                let mut pts = Pts::new();
                for (i, v) in vals.iter().enumerate() {
                    if i < 32 && m & (1u32 << i) != 0 {
                        pts.extend(v.pts.iter().copied());
                    }
                }
                Val {
                    pts,
                    corr: BTreeSet::new(),
                }
            }
            // `@FR-R-HostStore`: a callee handed a STORE buffer (`OpStoreBuf(host)`, never null)
            // claims every answer in that store, so it answers `host`'s store and mints none.
            Summary::Join(i) | Summary::Buf(i)
                if args.get(i as usize).is_some_and(|a| {
                    matches!(a.unspan(), Value::Call(sb, _)
                        if self.data.def(*sb).name() == "OpStoreBuf")
                }) && vals.get(i as usize).is_some_and(|v| !v.pts.is_empty()) =>
            {
                let pts: Pts = vals[i as usize]
                    .pts
                    .iter()
                    .copied()
                    .filter(|p| *p != Pt::Null)
                    .collect();
                Val {
                    pts,
                    corr: BTreeSet::new(),
                }
            }
            // A buffer-filler handed "null, or the store this same call made on an earlier
            // pass" (a loop's head): the null path makes that store's role again, so the call
            // answers that store — not one more generation of it.
            Summary::Buf(i)
                if vals.get(i as usize).is_some_and(|v| {
                    let site = self
                        .site_of
                        .get(&(std::ptr::from_ref(node) as usize))
                        .copied();
                    let stores = Self::stores_of(&v.pts);
                    !stores.is_empty()
                        && stores.iter().all(|k| Some(k.site) == site && !k.older)
                        && v.pts.iter().all(|p| matches!(p, Pt::Null | Pt::Store(_)))
                }) =>
            {
                let v = &vals[i as usize];
                let pts: Pts = v.pts.iter().copied().filter(|p| *p != Pt::Null).collect();
                Val {
                    corr: Self::stores_of(&pts).into_iter().collect(),
                    pts,
                }
            }
            Summary::Join(i) | Summary::Buf(i)
                if vals
                    .get(i as usize)
                    .is_some_and(|v| v.pts.iter().all(|p| *p == Pt::Null)) =>
            {
                let site = self.site(node, Origin::Call(d));
                let k = Self::fresh(&mut s, site);
                // A `-> T?` callee may answer null instead (`if … { return null; } T { … }`),
                // as `Fresh` says: the store is named only where the answer is present.
                // `LOFT_RECORDS_NO_BUF_NULL_ANSWER=1` answers the store alone.
                let mut pts: Pts = [Pt::Store(k)].into();
                if matches!(def.returned(), crate::data::Type::Optional(_))
                    && !crate::env_once!(
                        std::env::var_os("LOFT_RECORDS_NO_BUF_NULL_ANSWER").is_some()
                    )
                {
                    pts.insert(Pt::Null);
                }
                Val {
                    pts,
                    corr: [k].into(),
                }
            }
            // A buffer-filling callee handed a store answers that store, borrowed, as `Arg`.
            Summary::Buf(i)
                if vals.get(i as usize).is_some_and(|v| {
                    !v.pts.is_empty()
                        && v.pts
                            .iter()
                            .all(|p| matches!(p, Pt::Store(_) | Pt::Param(_) | Pt::Slot(..)))
                }) =>
            {
                let v = &vals[i as usize];
                let mut pts = v.pts.clone();
                let mut corr = BTreeSet::new();
                // A PARAMETER buffer is null where this function's caller handed null: the
                // callee mints there, into the parameter, as `OpDatabase` on it does — this
                // function then answers `Buf` of that parameter, not `Arg` (`field_get` filling
                // its hidden buffer through `cl`).  Read as `Arg`, a caller handing a null
                // buffer saw a null answer and lost the store.
                // `LOFT_RECORDS_NO_PARAM_BUF_MINT=1` answers the parameter alone.
                if !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_PARAM_BUF_MINT").is_some())
                    // The parameter itself, not a place in it (`OpPlaceRecord(sc)`, never null).
                    && let Some(Value::Var(x)) = args.get(i as usize).map(Value::unspan)
                    && v.pts.contains(&Pt::Param(*x))
                    && let Some(param_at) = self.params.iter().position(|q| q == x)
                {
                    let site = self.site(node, Origin::MintInto(param_at as u16));
                    let minted = Self::fresh(&mut s, site);
                    if let Some(info) = s.stores.get_mut(&minted) {
                        info.status = LIVE | ABSENT;
                    }
                    pts.insert(Pt::Store(minted));
                    // The answer owns what the callee minted, as on the `OpDatabase` path.
                    corr.insert(minted);
                }
                Val { pts, corr }
            }
            // The record the argument's slot names, as this frame's records know that slot: the
            // caller's, borrowed — or nothing followed where the slot is not known here.
            Summary::Slot(i, off) => {
                let held = Self::first_var(args, i as usize)
                    .map(|w| Self::slot_names(&s, w, off))
                    .unwrap_or_default();
                if held.is_empty() {
                    Val::unknown()
                } else {
                    Val {
                        pts: held,
                        corr: BTreeSet::new(),
                    }
                }
            }
            // Fresh on some paths, that record on others: a runtime join's witness is the
            // HOLDER, whose store the record is not in, so the join adopts it (`join_adopts_held`).
            Summary::JoinSlot(i, off) => {
                let mut pts = Self::first_var(args, i as usize)
                    .map(|w| Self::slot_names(&s, w, off))
                    .unwrap_or_default();
                if pts.is_empty() {
                    pts.insert(Pt::Unknown);
                }
                let site = self.site(node, Origin::Call(d));
                let k = Self::fresh(&mut s, site);
                if let Some(info) = s.stores.get_mut(&k) {
                    info.status = LIVE | ABSENT;
                }
                pts.remove(&Pt::Null);
                if matches!(def.returned(), crate::data::Type::Optional(_)) {
                    pts.insert(Pt::Null);
                }
                pts.insert(Pt::Store(k));
                Val {
                    pts,
                    corr: [k].into(),
                }
            }
            Summary::Join(i) | Summary::Buf(i) => {
                let viewed = vals.get(i as usize).cloned().unwrap_or_else(Val::unknown);
                let site = self.site(node, Origin::Call(d));
                let k = Self::fresh(&mut s, site);
                if let Some(info) = s.stores.get_mut(&k) {
                    info.status = LIVE | ABSENT;
                }
                // A null argument is the path the callee mints on: it answers the fresh store
                // there, never null — unless its answer is `-> T?` itself.
                let mut pts = viewed.pts;
                pts.remove(&Pt::Null);
                if matches!(def.returned(), crate::data::Type::Optional(_)) {
                    pts.insert(Pt::Null);
                }
                pts.insert(Pt::Store(k));
                Val {
                    pts,
                    corr: [k].into(),
                }
            }
        };
        // A `-> T?` callee with a return that answers null does so whichever store it answers
        // otherwise: its summary names the stores alone.  Read as never null, the default of a `??` over the call was
        // an arm that cannot run, and what that arm released was followed by nothing (loft#3276).
        // `LOFT_RECORDS_NO_NULL_ANSWER=1` adds the null to a store the callee made only.
        if matches!(def.returned(), crate::data::Type::Optional(_))
            && self.nulls.contains(&d)
            && !val.pts.contains(&Pt::Unknown)
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_NULL_ANSWER").is_some())
        {
            val.pts.insert(Pt::Null);
        }
        self.held_by_answer(&mut s, node, d, &val);
        // A callee that fills a hidden buffer gives the store it answers new content, with a
        // lease of its own: a hook run on the value it held before settles nothing now.
        let function = &self.data.body(self.d_nr).variables;
        let buffers: BTreeSet<SKey> = args
            .iter()
            .filter_map(|a| match a.unspan() {
                Value::Var(b) if function.label(*b).starts_with("__ref_") => Some(*b),
                _ => None,
            })
            .flat_map(|b| Self::stores_of(&Self::pts(&s, b)))
            .collect();
        // A buffer's store stays a placeholder only through a callee that answers a store of
        // its own; one that may answer the buffer, or answers what is not followed, fills it.
        for k in &buffers {
            if !matches!(summary, Summary::Fresh) || val.pts.contains(&Pt::Store(*k)) {
                s.placeholders.remove(k);
            }
        }
        self.handed_no_buffer(d, args, &s);
        self.buffer_refilled(d, args, &val.pts, &mut s);
        // A local of the program is such a buffer too, where the call's answer is bound to it
        // (`a = take(2)`): what `a` held may have moved, and the answer has a lease of its own.
        let handed = self
            .data
            .def(d)
            .hidden_return_buffer_attr()
            .and_then(|a| args.get(a))
            .and_then(|a| match a.unspan() {
                Value::Var(b) => Some(Self::stores_of(&Self::pts(&s, *b))),
                _ => None,
            })
            .unwrap_or_default();
        for k in Self::stores_of(&val.pts) {
            if buffers.contains(&k) || handed.contains(&k) {
                s.dropped.remove(&k);
                s.dropped_must.remove(&k);
                s.hooked_this_pass.retain(|(h, _)| *h != k);
                s.dropped_unless.retain(|(x, _)| *x != k);
                s.lease_copied.remove(&k);
            }
        }
        self.call_write_backs(&mut s, d, args);
        Some((s, val))
    }

    /// `@FR-F-ParamRef` at the call: a callee that writes a fresh value through its `&`
    /// parameter on every path ([`writes_back_fresh`]) hands that value to the variable the
    /// argument links (`f(OpCreateStack(w))`), and releases the store `w` held (the callee's
    /// `OpFreeRefIfDistinct`).  A callee that writes on some paths only, or
    /// writes a borrowed value, is not followed: `w` keeps what it held, which can only keep a
    /// finding (`LOFT_RECORDS_NO_CALL_WRITE_BACK=1` leaves every write-back unfollowed).
    pub(super) fn call_write_backs(&mut self, s: &mut State, d: u32, args: &[Value]) {
        self.call_field_rewrites(s, d, args);
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_CALL_WRITE_BACK").is_some()) {
            return;
        }
        for (i, a) in args.iter().enumerate() {
            let Value::Call(op, cargs) = a.unspan() else {
                continue;
            };
            if self.data.def(*op).name() != "OpCreateStack" {
                continue;
            }
            let Some(Value::Var(w)) = cargs.first().map(Value::unspan) else {
                continue;
            };
            if is_slot_cell(self.data, self.d_nr, *w) {
                continue;
            }
            if !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_REMINT_ENDS_PLACED").is_some())
                && replaces_keyed_in_place(self.data, d, i, 0)
            {
                let kept = Self::pts(s, *w);
                self.remint_ends_placed(s, *w, &kept, false);
            }
            self.sibling_views_of_written(s, d, i, args, *w);
            let write = write_back_of(self.data, d, i);
            if write == WriteBack::None {
                continue;
            }
            // A write inside a branch happens on some runs: the caller's state after the call
            // is the join of the written one and the one that kept the old store (`join_arms`).
            let kept = matches!(write, WriteBack::Maybe | WriteBack::NullMaybe).then(|| s.clone());
            let w_pts = Self::pts(s, *w);
            if w_pts.iter().any(|p| matches!(p, Pt::Param(_)))
                && !crate::env_once!(
                    std::env::var_os("LOFT_RECORDS_NO_PARAM_WRITE_BACK_END").is_some()
                )
            {
                self.find(
                    "wrong-end",
                    u32::MAX,
                    format!(
                        "`{}` may be the caller's store, and the write-back through its `&` \
                         argument releases it",
                        self.var_name(*w)
                    ),
                );
            }
            let gone: BTreeSet<SKey> = Self::stores_of(&w_pts).into_iter().collect();
            if !gone.is_empty() {
                self.end_only(
                    s,
                    *w,
                    "the write-back through its `&` argument",
                    true,
                    Some(&gone),
                );
            }
            let value = if matches!(write, WriteBack::NullAlways | WriteBack::NullMaybe) {
                Val::null()
            } else {
                let site = self.site(a, Origin::Call(d));
                let k = Self::fresh(s, site);
                Val {
                    pts: [Pt::Store(k)].into(),
                    corr: [k].into(),
                }
            };
            self.bind(s, *w, &value);
            if let Some(kept) = kept {
                *s = join_arms(s, &kept);
            }
        }
    }

    /// `@FR-B-Ref-Reshape` at the call: a callee that writes a whole value through its `&`
    /// parameter `i` replaces, inside the call, what the argument `w` held.  The record itself
    /// is overwritten in place, so a sibling given `w` or one of its fields reads the
    /// replacement (`@FR-F-ParamHeap`); a vector it held is released.  Another argument that
    /// views an element of such a vector (`reset(h, h.items[1])`), read by the callee after
    /// that write, reads a released record.  The compiler refuses such a call, so a program
    /// that holds one was built without the refusal.  `LOFT_RECORDS_NO_SIBLING_WRITE_END=1` reads
    /// the call as ending nothing its other arguments view.
    fn sibling_views_of_written(&mut self, s: &State, d: u32, i: usize, args: &[Value], w: u16) {
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_SIBLING_WRITE_END").is_some()) {
            return;
        }
        for (j, b) in args.iter().enumerate() {
            let Value::Call(op, _) = b.unspan() else {
                continue;
            };
            if j == i
                || self.data.def(*op).name() == "OpCreateStack"
                || !views_an_element(self.data, b)
            {
                continue;
            }
            let Some(bv) = b.base_var() else {
                continue;
            };
            let held = Self::stores_of(&Self::pts(s, w));
            if (bv != w
                && !Self::stores_of(&Self::pts(s, bv))
                    .iter()
                    .any(|k| held.contains(k)))
                || !heap_view_param(self.data, d, j)
                || !reads_param_after_write(self.data, d, i, j)
            {
                continue;
            }
            let detail = format!(
                "the call hands `{}` and a view into it: the callee's whole write through its `&` \
                 parameter releases the record the view is read from afterwards",
                self.var_name(w)
            );
            self.sibling_write_found.insert(super::Finding {
                kind: "use-after-end",
                site: u32::MAX,
                detail: detail.clone(),
            });
            self.find("use-after-end", u32::MAX, detail);
        }
    }

    /// loft#2885, `@FR-L-CapOwn` at the call: a callee that writes a fn field of its struct
    /// parameter `i` again ([`rewrites_fn_field`]) releases the record that field held by its
    /// cascade.  A record this frame built in a field of the struct it passes there ends with
    /// it, and so does every store that record took over: a later read of one is a read after
    /// its end.  `LOFT_RECORDS_NO_FIELD_REWRITE_END=1` reads the call as ending nothing.
    fn call_field_rewrites(&mut self, s: &mut State, d: u32, args: &[Value]) {
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_FIELD_REWRITE_END").is_some()) {
            return;
        }
        for (i, a) in args.iter().enumerate() {
            let Some(h) = a.base_var() else {
                continue;
            };
            if s.field_captures.is_empty() || !rewrites_fn_field(self.data, d, i, 0) {
                continue;
            }
            self.end_field_records(s, h, "the fn field rewrite in the call");
        }
    }

    /// The closure records this frame built in a field of the struct `h` end by `how`, and so does
    /// every store they took over (`@FR-L-CapOwn`).
    fn end_field_records(&mut self, s: &mut State, h: u16, how: &str) {
        if s.field_captures.is_empty() {
            return;
        }
        let mut host = Self::stores_of(&Self::pts(s, h));
        for v in self.placed_in.get(&h).into_iter().flatten() {
            host.extend(Self::stores_of(&Self::pts(s, *v)));
        }
        let built: Vec<u16> = s
            .field_captures
            .keys()
            .copied()
            .filter(|w| {
                Self::stores_of(&Self::pts(s, *w))
                    .iter()
                    .any(|k| host.contains(k))
            })
            .collect();
        let count = self.data.body(self.d_nr).variables.count();
        for w in built {
            s.stale_records.insert(w);
            self.end_slots(s, w, "its cascade");
            // A store the record took over (`HANDED`, captured by it) is the frame's no
            // longer, so `end_slots` passed it by; the cascade ends it under
            // every variable here that still names it.
            for k in s
                .field_captures
                .get(&w)
                .map(Self::stores_of)
                .unwrap_or_default()
            {
                let info = info_of(s, k);
                if !info.has(HANDED) || !info.captured_by.contains(&w) {
                    continue;
                }
                let mut next = info.clone();
                next.ended = (0..count)
                    .filter(|v| Self::pts(s, *v).contains(&Pt::Store(k)))
                    .collect();
                next.status = (info.status & !(HANDED | LIVE)) | ENDED;
                next.captured_by.remove(&w);
                let label = format!("{how}({})", self.var_name(w));
                self.sites[k.site as usize].ends.insert(label);
                s.stores.insert(k, next);
            }
            // Ended above: a later cascade of the host does not reach them again.
            s.field_captures.remove(&w);
        }
    }

    /// loft#2889, `@FR-L-CapOwn` — an identity test (`OpEqRef`, `OpNeRef`) of a record local a
    /// callee may have released by writing its fn field again: the callee's record can take the
    /// released one's place, so the test answers "the frame's own" for a record the frame never
    /// built, and what the callee's record captured is never released.
    /// `LOFT_RECORDS_NO_STALE_IDENTITY=1` turns it off.
    fn stale_identity(&mut self, s: &State, d: u32, args: &[Value]) {
        if s.stale_records.is_empty()
            || !matches!(self.data.def(d).name(), "OpEqRef" | "OpNeRef")
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_STALE_IDENTITY").is_some())
        {
            return;
        }
        if let Some(w) = (0..args.len())
            .filter_map(|i| Self::first_var(args, i))
            .find(|w| s.stale_records.contains(w))
        {
            let name = self.var_name(w);
            self.find(
                "leak",
                u32::MAX,
                format!(
                    "`{name}` is compared by identity after a call that writes its fn field again                      may have released its record: a record minted in its place matches it, and                      what that record captured is never released"
                ),
            );
        }
    }

    /// Does a step or a look with these operands answer one STORE (a record, a struct enum or a
    /// vector)?  The op carries no type: the place that holds its cursor does (`iterator<R>`).
    fn steps_a_store(&self, args: &[Value]) -> bool {
        let items: Vec<crate::data::Type> = args
            .first()
            .map(|place| self.place_types(place))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|t| match t.base() {
                crate::data::Type::Iterator(step, _, _) => Some((**step).clone()),
                _ => None,
            })
            .collect();
        !items.is_empty()
            && items.iter().all(|t| {
                matches!(
                    t.base(),
                    crate::data::Type::Reference(..)
                        | crate::data::Type::Enum(_, true, _)
                        | crate::data::Type::Vector(..)
                )
            })
    }

    /// The types the value at `place` may have.  A field is read by its position, which only the
    /// layout names, so a field read answers every field's type: a caller acts where they agree.
    fn place_types(&self, place: &Value) -> Vec<crate::data::Type> {
        use crate::data::Type;
        let frame = &self.data.body(self.d_nr).variables;
        let peel = |t: &Type| match t.base() {
            Type::RefVar(inner) => inner.base().clone(),
            t => t.clone(),
        };
        match place.unspan() {
            Value::Var(v) if *v < frame.count() => vec![peel(frame.tp(*v))],
            Value::TupleGet(v, i) if *v < frame.count() => match frame.tp(*v).base() {
                Type::Tuple(m) => m.get(*i as usize).map(peel).into_iter().collect(),
                _ => Vec::new(),
            },
            Value::Call(d, args) if !args.is_empty() => {
                let held = |of: &Value| self.place_types(of).into_iter();
                match self.data.def(*d).name() {
                    "OpGetVector" => held(&args[0])
                        .filter_map(|t| match t.base() {
                            Type::Vector(elem, _) => Some(peel(elem)),
                            _ => None,
                        })
                        .collect(),
                    "OpGetField" | "OpGetDbRef" => held(&args[0])
                        .flat_map(|t| match t.base() {
                            Type::Reference(r, _) => self
                                .data
                                .def(*r)
                                .attributes()
                                .iter()
                                .map(|a| peel(&a.typedef))
                                .collect(),
                            _ => vec![t],
                        })
                        .collect(),
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    fn check_unlifted_inline_generator_arg(&mut self, arg: &Value) {
        match arg.unspan() {
            Value::Insert(ops) => {
                if let Some(last) = ops.last() {
                    self.check_unlifted_inline_generator_arg(last);
                }
            }
            Value::Tuple(members) => {
                for m in members {
                    self.check_unlifted_inline_generator_arg(m);
                }
            }
            Value::Call(g_nr, cargs) if (*g_nr as usize) < self.data.definitions.len() => {
                let gdef = self.data.def(*g_nr);
                if gdef.name().starts_with("OpCursorKeep") {
                    if let Some(inner) = cargs.first() {
                        self.check_unlifted_inline_generator_arg(inner);
                    }
                } else if self.data.loft_defined(*g_nr)
                    && matches!(gdef.returned.base(), crate::data::Type::Iterator(..))
                {
                    let site = self.site(arg, Origin::Call(*g_nr));
                    self.find(
                        "leak",
                        site,
                        "an inline generator handle argument has no holder to release its frame"
                            .to_string(),
                    );
                }
            }
            _ => {}
        }
    }
}

/// loft#2885 — does callee `d` write a fn field of its parameter `i` again, directly or through
/// a call it passes the parameter to?  The write binds the record the field held as
/// `___oldrec_N` before its cascade releases it (`emit_fn_field_set`).
fn rewrites_fn_field(data: &Data, d: u32, i: usize, depth: u8) -> bool {
    if depth > 6 || (d as usize) >= data.definitions.len() {
        return false;
    }
    let def = data.def(d);
    let def_body = data.body(d);
    if i >= def.attributes.len() || def.is_operator() || data.is_drop_function(d) {
        return false;
    }
    let vars = &def_body.variables;
    let p = i as u16;
    def_body.code.any_node(&mut |n| match n.unspan() {
        Value::Set(x, rhs) => {
            (*x as usize) < vars.count() as usize
                && vars.name(*x).starts_with("___oldrec")
                && rhs.base_var() == Some(p)
        }
        Value::Call(c, cargs) if *c != d && !data.def(*c).is_operator() => cargs
            .iter()
            .enumerate()
            .any(|(j, a)| a.base_var() == Some(p) && rewrites_fn_field(data, *c, j, depth + 1)),
        _ => false,
    })
}

/// Is `w` a compiler slot cell (`__ref_p2_N` / `_slot_…`) bound from `OpSlotTag` (`@PLN219`)?
fn is_slot_cell(data: &Data, d_nr: u32, w: u16) -> bool {
    data.body(d_nr).code.any_node(&mut |n| {
        matches!(n.unspan(), Value::Set(v, rhs) if *v == w
            && matches!(rhs.unspan(), Value::Call(op, _) if data.def(*op).name() == "OpSlotTag"))
    })
}

/// Does `d` write a FRESH value through its `i`-th parameter, a `&` link to a store, on every
/// path — a whole write (`p = P { … }`) at the top level of its body?  The code generator
/// releases the store the parameter displaced there (`@FR-F-ParamRef`).  A write inside a
/// branch or a loop, or of a value the function does not own, answers no: the caller then
/// keeps reading what its variable held, which can only keep a finding.
/// How a callee writes a whole value through a `&` parameter: never, fresh on every/some paths,
/// or null (`p = null`) on every/some paths.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WriteBack {
    None,
    Always,
    Maybe,
    NullAlways,
    NullMaybe,
}

fn is_null_write_rhs(data: &Data, rhs: &Value) -> bool {
    match rhs.unspan() {
        Value::Null => true,
        Value::Call(c, args) if args.is_empty() => {
            matches!(
                data.def(*c).name(),
                "OpNullRefSentinel" | "OpConvRefFromNull"
            )
        }
        _ => false,
    }
}

/// [`writes_back_fresh`] for the top level, and the same write found inside an `if` arm for
/// `Maybe` (`LOFT_RECORDS_NO_BRANCH_WRITE_BACK=1` reads such a write as none).  A write inside a
/// loop body counts as `Maybe` too: the loop may run no pass.
/// Whether the call `d` may write a value back through its `&` argument `i` (`write_back_of`).
pub(super) fn may_write_back(data: &Data, d: u32, i: usize) -> bool {
    write_back_of(data, d, i) != WriteBack::None
}

fn write_back_of(data: &Data, d: u32, i: usize) -> WriteBack {
    write_back_of_depth(data, d, i, 0)
}

fn write_back_of_depth(data: &Data, d: u32, i: usize, depth: u8) -> WriteBack {
    if depth >= 8 || (d as usize) >= data.definitions.len() {
        return WriteBack::None;
    }
    let top = top_write_back_depth(data, d, i, depth);
    if top != WriteBack::None {
        return top;
    }
    if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_BRANCH_WRITE_BACK").is_some()) {
        return WriteBack::None;
    }
    let def = data.def(d);
    let def_body = data.body(d);
    let Some(p) = def.attributes.get(i).map(|_| i as u16) else {
        return WriteBack::None;
    };
    if !fresh_write_target(data, d, p) {
        return WriteBack::None;
    }
    if def_body
        .code
        .any_node(&mut |n| fresh_write_or_forward(data, d, p, n, depth, false))
    {
        WriteBack::Maybe
    } else if def_body
        .code
        .any_node(&mut |n| fresh_write_or_forward(data, d, p, n, depth, true))
    {
        WriteBack::NullMaybe
    } else {
        WriteBack::None
    }
}

/// Does callee `d` run `OpReplaceKeyed` into its `&` parameter `i` (directly or forwarded)?
pub(super) fn replaces_keyed_in_place(data: &Data, d: u32, i: usize, depth: u8) -> bool {
    if depth > 6 || (d as usize) >= data.definitions.len() {
        return false;
    }
    let def = data.def(d);
    let def_body = data.body(d);
    let Some(p) = def.attributes.get(i).map(|_| i as u16) else {
        return false;
    };
    let crate::data::Type::RefVar(inner) = def_body.variables.tp(p).base() else {
        return false;
    };
    if !crate::data::is_keyed(inner.base()) {
        return false;
    }
    let mut hit = false;
    def_body.code.walk(&mut |n| {
        if hit {
            return;
        }
        if let Value::Call(callee, args) = n {
            let name = data.def(*callee).name();
            if name == "OpReplaceKeyed"
                && args.len() >= 2
                && matches!(args[1].unspan(), Value::Var(v) if *v == p)
                && !matches!(args[0].unspan(), Value::Var(v) if *v == p)
            {
                hit = true;
            } else if !name.starts_with("Op") {
                for (j, a) in args.iter().enumerate() {
                    if matches!(a.unspan(), Value::Var(v) if *v == p)
                        && replaces_keyed_in_place(data, *callee, j, depth + 1)
                    {
                        hit = true;
                        break;
                    }
                }
            }
        }
    });
    hit
}

/// Does the accessor chain `a` go through an element of a vector (`v[i]`, `o.items[i]`)?
fn views_an_element(data: &Data, a: &Value) -> bool {
    match a.unspan() {
        Value::Call(op, args) => {
            matches!(data.def(*op).name(), "OpGetVector" | "OpVectorRef")
                || args.first().is_some_and(|x| views_an_element(data, x))
        }
        _ => false,
    }
}

/// Is parameter `j` of `d` a view of a heap value (a record, a vector, a struct enum), not a
/// `&` link and not a scalar copy?
fn heap_view_param(data: &Data, d: u32, j: usize) -> bool {
    let vars = &data.body(d).variables;
    let Ok(q) = u16::try_from(j) else {
        return false;
    };
    if !vars.is_argument(q) {
        return false;
    }
    let tp = vars.tp(q).base();
    !matches!(tp, crate::data::Type::RefVar(_))
        && (tp.heap_def_nr().is_some()
            || matches!(
                tp,
                crate::data::Type::Vector(..) | crate::data::Type::Enum(_, true, _)
            ))
}

/// Does `callee` read its parameter `read` in a top-level statement after the first one that
/// writes a whole value through its `&` parameter `written` (`p = v`, or the record copied into
/// it in place, `OpCopyRecord(v, p, …)`)?  A read inside that same statement is not seen, which can only miss
/// a finding.
fn reads_param_after_write(data: &Data, callee: u32, written: usize, read: usize) -> bool {
    let (Ok(written), Ok(read)) = (u16::try_from(written), u16::try_from(read)) else {
        return false;
    };
    let Value::Block(body) = data.body(callee).code.unspan() else {
        return false;
    };
    let names = |op: u32, name: &str| data.def(op).name() == name;
    let Some(at) = body.operators.iter().position(|stmt| {
        stmt.any_node(&mut |node| match node {
            Value::Set(var, rhs) => {
                *var == written
                    && !matches!(rhs.unspan(), Value::Call(op, _)
                        if names(*op, "OpCreateStack") || names(*op, "OpVarRef"))
            }
            Value::Call(op, args) => {
                names(*op, "OpCopyRecord")
                    && matches!(args.get(1).map(Value::unspan),
                        Some(Value::Var(var)) if *var == written)
            }
            _ => false,
        })
    }) else {
        return false;
    };
    body.operators[at + 1..]
        .iter()
        .any(|stmt| stmt.any_node(&mut |node| matches!(node, Value::Var(var) if *var == read)))
}

/// Is parameter `p` of `d` a `&` link to a store a whole write can replace?
fn fresh_write_target(data: &Data, d: u32, p: u16) -> bool {
    let vars = &data.body(d).variables;
    if !vars.is_argument(p) {
        return false;
    }
    let crate::data::Type::RefVar(inner) = vars.tp(p).base() else {
        return false;
    };
    inner.heap_def_nr().is_some()
        || matches!(
            inner.base(),
            crate::data::Type::Vector(..)
                | crate::data::Type::Enum(_, true, _)
                | crate::data::Type::Iterator(..)
        )
        || crate::data::is_keyed(inner.base())
}

/// Is `op` a whole write of a value `d` owns (or null when `null_rhs`) through parameter `p`,
/// or a forwarded `&` call that writes one?
fn fresh_write_or_forward(
    data: &Data,
    d: u32,
    p: u16,
    op: &Value,
    depth: u8,
    null_rhs: bool,
) -> bool {
    if let Value::Set(v, rhs) = op.unspan()
        && *v == p
        && !matches!(rhs.unspan(), Value::Call(c, _)
            if matches!(data.def(*c).name(), "OpCreateStack" | "OpVarRef"))
    {
        let is_null = is_null_write_rhs(data, rhs);
        if null_rhs {
            if is_null {
                return true;
            }
        } else if !is_null
            && matches!(
                crate::use_analysis::ownership_of(data, d, rhs),
                crate::use_analysis::Own::Owned
            )
        {
            return true;
        }
    }
    if let Value::Call(callee, args) = op.unspan()
        && (*callee as usize) < data.definitions.len()
        && !matches!(data.body(*callee).code.unspan(), Value::Null)
        && !data.def(*callee).name().starts_with("Op")
    {
        return args.iter().enumerate().any(|(j, a)| {
            matches!(a.unspan(), Value::Var(v) if *v == p) && {
                let inner = write_back_of_depth(data, *callee, j, depth + 1);
                if null_rhs {
                    matches!(inner, WriteBack::NullAlways | WriteBack::NullMaybe)
                } else {
                    matches!(inner, WriteBack::Always | WriteBack::Maybe)
                }
            }
        });
    }
    false
}

fn top_write_back_depth(data: &Data, d: u32, i: usize, depth: u8) -> WriteBack {
    let def = data.def(d);
    let def_body = data.body(d);
    let Some(p) = def.attributes.get(i).map(|_| i as u16) else {
        return WriteBack::None;
    };
    if !fresh_write_target(data, d, p) {
        return WriteBack::None;
    }
    let ops = match def_body.code.unspan() {
        Value::Block(b) => &b.operators,
        _ => return WriteBack::None,
    };
    let mut saw_null = false;
    for op in ops {
        if let Value::Set(v, rhs) = op.unspan()
            && *v == p
            && !matches!(rhs.unspan(), Value::Call(c, _)
                if matches!(data.def(*c).name(), "OpCreateStack" | "OpVarRef"))
        {
            if is_null_write_rhs(data, rhs) {
                saw_null = true;
                continue;
            }
            if matches!(
                crate::use_analysis::ownership_of(data, d, rhs),
                crate::use_analysis::Own::Owned
            ) {
                return WriteBack::Always;
            }
        }
        if let Value::Call(callee, args) = op.unspan()
            && (*callee as usize) < data.definitions.len()
            && !matches!(data.body(*callee).code.unspan(), Value::Null)
            && !data.def(*callee).name().starts_with("Op")
        {
            for (j, a) in args.iter().enumerate() {
                if matches!(a.unspan(), Value::Var(v) if *v == p) {
                    match write_back_of_depth(data, *callee, j, depth + 1) {
                        WriteBack::Always => return WriteBack::Always,
                        WriteBack::NullAlways => saw_null = true,
                        _ => {}
                    }
                }
            }
        }
    }
    if saw_null {
        WriteBack::NullAlways
    } else {
        WriteBack::None
    }
}

/// `LOFT_RECORDS_NO_KEYED_REMINT_ENDS=1`: a keyed collection's in-place re-mint ends no record
/// of the store it clears (`Run::remint_ends_placed`).
fn keyed_remint_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_KEYED_REMINT_ENDS").is_some())
}

/// `@FR-L-CapOwn` — a closure a call takes over goes with what its record captured, as one the frame
/// answers does; off with `LOFT_RECORDS_NO_HANDED_CAPTURES=1`.
fn handed_captures() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_HANDED_CAPTURES").is_some())
}

impl Run<'_> {
    /// A moved variant (`variants`, `@FR-F-ParamHeap` as a move) is handed the store of each
    /// argument its mask names: the callee releases it or answers it, so for the caller it
    /// has ended under every name that held it, and a later free or read through one of them
    /// is the caller's fault (`Run::own_moved_params` is the callee's half).
    fn take_moved(&self, d: u32, vals: &[Val], s: &mut State) {
        let def = self.data.def(d);
        let moved = def.moved_params();
        for (i, v) in vals.iter().enumerate() {
            if i >= 64 || moved & (1 << i) == 0 {
                continue;
            }
            // A closure the answer keeps on every exit goes on for as long as the answer does.
            let kept = Self::answer_keeps(self.data, d, i);
            Self::ended_by_call(v, kept, s);
            if handed_captures()
                && matches!(
                    def.attributes().get(i).map(|a| a.typedef.base()),
                    Some(crate::data::Type::Function(..))
                )
            {
                Self::hand_on(s, v);
            }
        }
    }

    /// `@FR-L-CapOwn` — a closure a call through a function value hands over (`variants::by_value`)
    /// is the callee's: which function that is nothing says, so its store may end in the call.
    pub(super) fn take_handed(args: &[Value], vals: &[Val], s: &mut State) {
        for (a, v) in args.iter().zip(vals) {
            if crate::variants::by_value::is_handed(a) {
                Self::ended_by_call(v, false, s);
                if handed_captures() {
                    Self::hand_on(s, v);
                }
            }
        }
    }

    /// `@FR-L-CapOwn` — the stores of the closures the call through `g` is only lent: its answer
    /// may hold them, whichever function `g` is.  `LOFT_RECORDS_NO_LENT_CLOSURES=1` names none.
    pub(super) fn lent_to(&mut self, g: u16, args: &[Value], vals: &[Val]) -> Pts {
        let taken =
            crate::variants::by_value::taken_through(&self.data.body(self.d_nr).variables, g);
        if taken == 0
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_LENT_CLOSURES").is_some())
        {
            return Pts::new();
        }
        let pts: Pts = args
            .iter()
            .zip(vals)
            .take(64)
            .enumerate()
            .filter(|(i, (a, _))| taken & (1 << i) != 0 && !crate::variants::by_value::is_handed(a))
            .flat_map(|(_, (_, v))| v.pts.iter().copied())
            .filter(|p| *p != Pt::Null)
            .collect();
        for k in Self::stores_of(&pts) {
            self.factory_shared.insert(k.site);
        }
        pts
    }

    /// The stores of `v` are the callee's from this call on; `kept`: its answer holds them.
    fn ended_by_call(v: &Val, kept: bool, s: &mut State) {
        for k in Self::stores_of(&v.pts) {
            if let Some(info) = s.stores.get_mut(&k)
                && info.status & LIVE != 0
            {
                let live = std::mem::take(&mut info.live);
                info.status = (info.status & !LIVE) | HANDED;
                if !kept {
                    info.ended = live;
                    info.status |= ENDED;
                }
                info.alts.clear();
            }
        }
    }

    /// Does the closure a call of moved variant `d` answers hold the one of parameter `i`, whichever
    /// way the callee leaves?
    pub(super) fn answer_keeps(data: &crate::data::Data, d: u32, i: usize) -> bool {
        matches!(
            data.def(d).attributes().get(i).map(|a| a.typedef.base()),
            Some(crate::data::Type::Function(..))
        ) && crate::closure_depth::kept_by_each_exit(data, d, i, &mut Vec::new())
    }
}
