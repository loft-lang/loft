// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! The SCAN itself: the walk over a function body that opens and closes scopes, registers each
//! binding at its scope, and hands every node to the part that rewrites it.

use super::Scopes;
use super::backings::member_backing;
use super::convert::collect_sets_in;
use super::disturbance::{disturbance_site, disturbance_via, report_materialised_view};
use super::free_vars::Delivered;
use super::handoff::{collect_drop_transferred, drop_bearing_source};
use super::insert_free::scope_free_op_var;
use super::scan_set::release_moved_subject_on_default;
use super::witness::witness_points_at;
use super::{Adopts, BindShape};
use crate::data::{Block, Data, Type, Value, v_set};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

/// The binding a `text_mirror` block writes back: its one statement is
/// `OpSetText(subject, offset, Var(binding))`.
pub(super) fn mirrored_binding(b: &Block) -> Option<u16> {
    let [Value::Call(_, args)] = b.operators.as_slice() else {
        return None;
    };
    match args.get(2).map(Value::unspan) {
        Some(Value::Var(v)) => Some(*v),
        _ => None,
    }
}

/// The variables a loop body assigns on EVERY pass: a `Set` among the loop's own statements, or
/// the statements of a block that is one of them, so no branch can skip it.  A body with a
/// `continue` anywhere in it answers none, since a `continue` before the `Set` skips it on that
/// pass.
fn loop_body_refills(lp: &Block) -> HashSet<u16> {
    let mut out = HashSet::default();
    let mut continues = false;
    for op in &lp.operators {
        op.walk(&mut |n| {
            if matches!(n.unspan(), Value::Continue(_)) {
                continues = true;
            }
        });
    }
    if continues {
        return out;
    }
    let mut take = |ops: &[Value]| {
        for op in ops {
            if let Value::Set(v, _) = op.unspan() {
                out.insert(*v);
            }
        }
    };
    take(&lp.operators);
    for op in &lp.operators {
        if let Value::Block(bl) = op.unspan() {
            take(&bl.operators);
        }
    }
    out
}

/// loft#2131 — the frame side of an owner-slot hand-off: the local's owner witness, and the
/// compiler temps that may hold the store instead — a join's arm temps, the construction
/// buffer a literal was built in (`CaptureBuilds::buffer_adopted`).  On any one run at most one
/// of them names the store the capture holds.
pub(super) struct OwnerHolders {
    pub(super) witness: Option<u16>,
    pub(super) temps: Vec<u16>,
}

impl OwnerHolders {
    /// The holder a rebuild gives the owner slot BACK to while the capture still names it.
    pub(super) fn back(&self) -> u16 {
        self.witness.unwrap_or_else(|| self.temps[0])
    }
}

impl Scopes<'_> {
    /// loft#2131 — where the build of closure record local `rec` hands capture `c` to its
    /// OWNER slot (`super::capture_adoption::owner_slot_takes`): the slot's byte position and
    /// the frame's holder(s) of the store.
    pub(super) fn owner_slot_handoff(
        &self,
        function: &Function,
        data: &Data,
        rec: u16,
        c: u16,
    ) -> Option<(u16, OwnerHolders)> {
        let rec_v = *self.var_mapping.get(&rec).unwrap_or(&rec);
        let c = *self.var_mapping.get(&c).unwrap_or(&c);
        if !function.label(rec_v).starts_with("___clos_") {
            return None;
        }
        let Type::Reference(record, _) = function.tp(rec_v).base() else {
            return None;
        };
        if !super::capture_adoption::owner_slot_takes(
            data,
            function,
            &self.capture_build_backing,
            *record,
            c,
        ) {
            return None;
        }
        let own = self.record_slot_pos(function, data, rec, c, "__own")?;
        let mut temps =
            super::capture_adoption::join_arm_holders(function, &self.capture_build_backing, c);
        // The copy a place arm took of its own (`lift_join_arm_tails`, `@FR-B-Copy`): made in this
        // pass, so the builds read ahead of it name none.
        let lifts = self.join_holders.get(&c).into_iter().flatten();
        for &t in lifts.filter(|&&t| function.label(t).starts_with("__lift_")) {
            if !temps.contains(&t) {
                temps.push(t);
            }
        }
        if crate::keys::viewed_lift_handoff() {
            let lifts = self.lift_viewers.get(&c).map_or(&[][..], Vec::as_slice);
            for t in super::capture_adoption::viewed_temp_holders(data, function, c, lifts) {
                if !temps.contains(&t) {
                    temps.push(t);
                }
            }
        }
        let map = |v: u16| *self.var_mapping.get(&v).unwrap_or(&v);
        let mut buffers: Vec<u16> = self
            .capture_build_backing
            .buffer_adopted
            .iter()
            .filter(|(_, pairs)| pairs.iter().any(|&(r, cc)| map(r) == rec_v && map(cc) == c))
            .map(|(&b, _)| map(b))
            .filter(|b| !temps.contains(b))
            .collect();
        buffers.sort_unstable();
        temps.extend(buffers);
        // loft#3736 — the field is written again while the local still names the store: the frame's.
        if self
            .capture_build_backing
            .named_when_displaced
            .contains(&(rec, c))
        {
            return None;
        }
        let witness = self.owner_witness.get(&c).copied();
        if witness.is_none() && temps.is_empty() {
            return None;
        }
        Some((own, OwnerHolders { witness, temps }))
    }

    /// `@FR-L-CapOwn` — does the record in `rec` borrow capture `c`, so that its store stays with the
    /// local's witness, which the frame releases?  So where the record ends with a struct that stays
    /// in the frame, and the local outlives that with the captured value; and where all records over
    /// `c` borrow it, unless the local is given another value later: the witness would end a store
    /// that a record still reads.
    fn witness_keeps_the_store(&self, function: &Function, data: &Data, rec: u16, c: u16) -> bool {
        let builds = &self.capture_build_backing;
        if matches!(function.tp(rec).base(), Type::Reference(r, _) if builds.handed_host.contains(r))
            && builds.outlives_its_host.contains(&(rec, c))
        {
            return true;
        }
        !builds.reassigned_after_build.contains(&c)
            && !builds.rebound_in_loop.contains(&c)
            && super::capture_adoption::shared_slot_keeps_frame_release(
                data, function, self.d_nr, builds, c,
            )
    }

    /// `@FR-L-CapKeep`, loft#2131 — the statement that gives the OWNER slot of record `rec` for
    /// capture `c` back to the frame's holder where the capture still names the store it holds:
    /// the local is not done with that store, so a release of the record must not take it along.
    /// Run before every release of a live record that could have adopted `c` through its owner
    /// slot — a rebuild and the end of the pass the record was built in.  `None` where the
    /// record has no owner slot for `c`: then the record never adopted the frame's store, and
    /// its release releases only what it owns.
    pub(super) fn owner_slot_give_back(
        &self,
        function: &Function,
        data: &Data,
        rec: u16,
        c: u16,
    ) -> Option<Value> {
        let (own, holders) = self.owner_slot_handoff(function, data, rec, c)?;
        let c_v = *self.var_mapping.get(&c).unwrap_or(&c);
        let held = Value::Call(
            data.def_nr("OpGetDbRef"),
            vec![Value::Var(rec), Value::Int(i32::from(own))],
        );
        let live = crate::data::v_if(
            Value::Call(data.def_nr("OpRefIsNull"), vec![Value::Var(rec)]),
            Value::Boolean(false),
            Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(rec)]),
        );
        let back = holders.back();
        let give_back = crate::data::v_if(
            Value::Call(
                data.def_nr("OpDistinctStore"),
                vec![held.clone(), Value::Var(c_v)],
            ),
            Value::Null,
            Value::Insert(vec![
                v_set(back, held),
                Value::Call(
                    data.def_nr("OpSetDbRef"),
                    vec![
                        Value::Var(rec),
                        Value::Int(i32::from(own)),
                        Value::Call(data.def_nr("OpNullRefSentinel"), vec![]),
                    ],
                ),
            ]),
        );
        Some(crate::data::v_if(live, give_back, Value::Null))
    }

    /// The byte position of the slot the closure record in local `rec` holds capture `c` in,
    /// a slot of this frame's own in a fn field's union record included (`capture_slot`).
    pub(super) fn capture_release_slot(
        &self,
        function: &Function,
        data: &Data,
        rec: u16,
        c: u16,
    ) -> Option<i32> {
        let Type::Reference(record, _) = function.tp(rec).base() else {
            return None;
        };
        let a = super::capture_builds::local_slot(data, function, *record, c, "");
        if a == usize::MAX {
            return None;
        }
        let pos = self
            .database
            .position(data.def(*record).known_type(), &data.attr_name(*record, a));
        (pos != u16::MAX).then_some(i32::from(pos))
    }

    /// `@FR-L-CapOwn` — each closure record that captured the closure in record `w`, or the fn
    /// local `name` (`u16::MAX` for none), and is not among `except`, lets go of it: that closure
    /// leaves the frame or is released by itself.
    pub(super) fn captors_let_go(
        &self,
        data: &Data,
        function: &Function,
        w: Option<u16>,
        name: u16,
        except: &[u16],
    ) -> Vec<Value> {
        super::capture_adoption::captors_of_record(
            data,
            function,
            self.d_nr,
            &self.capture_build_backing,
            w,
            name,
        )
        .into_iter()
        .filter(|(r, _)| !except.contains(r))
        .filter_map(|(r, c)| {
            // A captured fn-ref lies in the record as its function's number and, four bytes on,
            // the closure it carries.
            let off = self.capture_release_slot(function, data, r, c)? + 4;
            Some(super::capture_builds::record_lets_go(r, off, data))
        })
        .collect()
    }

    /// The byte position of capture `c`'s own slot in the closure record local `rec` builds.
    fn capture_slot_pos(&self, function: &Function, data: &Data, rec: u16, c: u16) -> Option<i32> {
        let c = *self.var_mapping.get(&c).unwrap_or(&c);
        self.record_slot_pos(function, data, rec, c, "")
            .map(i32::from)
    }

    /// The byte position of the slot of record local `rec` that holds capture `c`, or of the one
    /// beside it that `suffix` names.
    pub(super) fn record_slot_pos(
        &self,
        function: &Function,
        data: &Data,
        rec: u16,
        c: u16,
        suffix: &str,
    ) -> Option<u16> {
        let rec = *self.var_mapping.get(&rec).unwrap_or(&rec);
        let Type::Reference(record, _) = function.tp(rec).base() else {
            return None;
        };
        let slot = super::capture_builds::local_slot(data, function, *record, c, suffix);
        if slot == usize::MAX {
            return None;
        }
        let pos = self.database.position(
            data.def(*record).known_type(),
            &data.attr_name(*record, slot),
        );
        (pos != u16::MAX).then_some(pos)
    }

    /// The per-path flag of the store behind collection `args[0]` when this call GROWS it — an
    /// append or a new element — and a whole-collection copy may have moved its elements out
    /// (`collection_handoffs`); `None` otherwise.
    fn regrown_flag(
        &self,
        d_nr: u32,
        args: &[Value],
        function: &Function,
        data: &Data,
    ) -> Option<u16> {
        if d_nr != data.def_nr("OpAppendVector") && d_nr != data.def_nr("OpNewRecord") {
            return None;
        }
        let Value::Var(x) = args.first()?.unspan() else {
            return None;
        };
        function.tp(*x).depend().iter().find_map(|b| {
            if self.per_path_pairs.contains(&(u16::MAX, *b)) {
                self.handed_off.get(b).copied()
            } else {
                None
            }
        })
    }

    fn enter_scope(&mut self) -> u16 {
        self.stack.push(self.scope);
        self.cond_stack
            .push(std::mem::replace(&mut self.cond_in_scope, false));
        self.scope = self.max_scope;
        self.max_scope += 1;
        self.scope
    }

    fn exit_scope(&mut self) {
        if let Some(scope) = self.stack.pop() {
            self.scope = scope;
        }
        if let Some(cond) = self.cond_stack.pop() {
            self.cond_in_scope = cond;
        }
    }

    pub(super) fn scan(&mut self, val: &Value, function: &mut Function, data: &Data) -> Value {
        // loft#1320 — a KEYED branch value is not a `Set` RHS: `r = if … { g(hs) } else …`
        // lowers to `Set(r, Null)` and then `OpReplaceKeyed(if …, r, tp)`, which COPIES the
        // chosen arm into `r`'s own store and leaves the arm that MINTED with no owner.  The
        // branch is that op's first argument, so the per-arm rewrite `scan_set` applies to a
        // vector branch is applied here, with the temps homed where `r` lives.
        if let Some(rewritten) = self.rewrite_keyed_replace_branch(val, function, data) {
            return self.scan(&rewritten, function, data);
        }
        self.scan_depth += 1;
        assert!(
            self.scan_depth <= crate::limits::TREE_DEPTH,
            "expression nesting limit exceeded at depth {}",
            self.scan_depth
        );
        let result = self.scan_inner(val, function, data);
        self.scan_depth -= 1;
        result
    }

    /// The binding spelling of a group write resolved to its origin field, where that binding
    /// is materialised (loft#1664): `OpNewRecord(owner, T, f)` bound to an element of the
    /// binding becomes `OpNewRecord(binding, V, u16::MAX)`, and `OpFinishRecord(owner, elm, T,
    /// f)` the same — `V` being the collection type the binding's own spelling passes, recorded
    /// by the parser in `group_write_views`.  `None` for anything else, including a write whose
    /// destination already is the binding.
    fn respelled_group_write(
        &self,
        elm: Option<u16>,
        value: &Value,
        function: &Function,
        data: &Data,
    ) -> Option<Value> {
        let Value::Call(d, args) = value.unspan() else {
            return None;
        };
        let name = data.def(*d).name();
        let (elm, rest) = match (name, elm) {
            ("OpNewRecord", Some(e)) if args.len() == 3 => (e, &args[1..]),
            ("OpFinishRecord", None) if args.len() == 4 => match args[1].unspan() {
                Value::Var(e) => (*e, &args[2..]),
                _ => return None,
            },
            _ => return None,
        };
        let binding = function
            .tp(elm)
            .depend()
            .into_iter()
            .find(|b| function.group_write_views.contains_key(b))?;
        if !self.views_to_materialise.contains_key(&binding)
            || matches!(args[0].unspan(), Value::Var(x) if *x == binding)
            || rest.len() != 2
        {
            return None;
        }
        let plain = i32::from(function.group_write_views[&binding]);
        let mut out = args.clone();
        out[0] = Value::Var(binding);
        let n = out.len();
        out[n - 2] = Value::Int(plain);
        out[n - 1] = Value::Int(i32::from(u16::MAX));
        Some(Value::Call(*d, out))
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn scan_inner(&mut self, val: &Value, function: &mut Function, data: &Data) -> Value {
        // `@FR-B-Ref-Write` — a place is the place of whatever answers it: the mark goes on to
        // the arms of a branch, the tail of a block and the operand of a `return`.
        let is_place = !matches!(val, Value::Call(..)) && std::mem::take(&mut self.place_operand);
        match val {
            // @PLN239 P4 S5 — a bound move's let-go (`variants::LET_GO`): the local handed its
            // store to the callee and lets it go with a bare null, which releases nothing in
            // either backend (`Function::owns_displaced_store`).  It is no re-init and no rebind:
            // read as a re-init it was dropped, and the local's scope-exit free released the
            // store the callee had already freed or handed up.  The local is in scope here, so
            // it starts no binding; it is spelled as this pass now names it (`(B-Scope)`'s
            // split), or the null lands on another binding of the same name.
            // `@FR-O-Witness`, `@FR-O-Owner` — a local with an owner witness holds its store in
            // that witness too, so the witness lets it go as well, back to the sentinel and with
            // no release: left pointing at the moved store, it released the store the callee
            // had handed on (`y = w(x)` answering `x`'s store) at `x`'s next bind.
            // `LOFT_NO_LET_GO_WITNESS=1` leaves the witness as it was.
            Value::Block(b) if b.name == crate::variants::LET_GO => {
                let mut out = (**b).clone();
                let mut witnesses = Vec::new();
                for op in &mut out.operators {
                    if let Value::Set(ov, _) = op {
                        if let Some(&v) = self.var_mapping.get(ov) {
                            *ov = v;
                        }
                        if let Some(&w) = self.owner_witness.get(ov) {
                            witnesses.push(w);
                        }
                    }
                }
                if !crate::env_once!(std::env::var_os("LOFT_NO_LET_GO_WITNESS").is_some()) {
                    for w in witnesses {
                        out.operators.push(v_set(
                            w,
                            Value::Call(data.def_nr("OpNullRefSentinel"), vec![]),
                        ));
                    }
                }
                Value::Block(Box::new(out))
            }
            // @FR-B-View — a `text` payload view MATERIALISES where its subject is disturbed
            // while it is still used: its value is the copy taken at the bind already, so what
            // ends is the write-through, which is the #673 mirror.  Dropped for that binding, at
            // every write, and reported as a record view's materialise is (loft#1665).  Where the
            // captures keep what they matched, `capture_keep` dropped the ones past the new value
            // and these stay.
            Value::Block(b)
                if b.name == "text_mirror"
                    && !super::capture_keep::enabled()
                    && let Some(v) = mirrored_binding(b)
                    && function.text_payload_views.contains(&v)
                    && let Some(cause) = self.views_to_materialise.get(&v).copied() =>
            {
                if self.text_views_reported.insert(v) {
                    let vname = function.name(v).to_string();
                    let cname = function.name(cause.container).to_string();
                    let fname = data.def(self.d_nr).original_name();
                    let via = disturbance_via(data, &cause);
                    report_materialised_view(
                        data,
                        cause.reported_cause(),
                        &vname,
                        &cname,
                        &fname,
                        via.as_deref(),
                        disturbance_site(data, self.d_nr, &cause),
                        self.copy_is_observable(v),
                        function.var_source(v),
                        function.was_loop_var(v),
                    );
                }
                Value::Null
            }
            // `@FR-L-Null` — a local whose type is `null` has one value and so no place in the frame:
            // a read of it is that value.  Read as a variable it asked for a slot that is not there,
            // which stopped the compiler at `y = null; y;`.
            Value::Var(ov) if matches!(function.tp(*ov).base(), Type::Null) => Value::Null,
            // And a bind of one keeps nothing: a branch or a block it is bound from is only run.
            Value::Set(ov, value)
                if matches!(function.tp(*ov).base(), Type::Null)
                    && matches!(value.unspan(), Value::If(..) | Value::Block(_)) =>
            {
                self.scan(&Value::Drop(value.clone()), function, data)
            }
            Value::Var(ov) => Value::Var(*self.var_mapping.get(ov).unwrap_or(ov)),
            // @FR-B-View with @FR-Col-Group — a write through a group-member binding is spelled
            // against the origin field so it reaches the group's siblings; where the binding is
            // MATERIALISED, that field belongs to the origin rather than the binding, so rewrite
            // the mutation onto the binding's own copy (loft#1664).  Recognised by its element,
            // whose type records the binding, so an author's own `e.f += [r]` is untouched.
            Value::Set(elm, value)
                if let Some(rewritten) =
                    self.respelled_group_write(Some(*elm), value, function, data) =>
            {
                self.scan_set(*elm, &rewritten, function, data)
            }
            Value::Call(_, _)
                if let Some(rewritten) = self.respelled_group_write(None, val, function, data) =>
            {
                self.scan_inner(&rewritten, function, data)
            }
            Value::Set(ov, value) => {
                let first = !self
                    .var_scope
                    .contains_key(self.var_mapping.get(ov).unwrap_or(ov));
                // loft#2674 — …except where the call DELIVERS the construction it was handed
                // (`delivered_work_ref`, loft#1575's `s = me(Bx { … })`): the binding adopts that
                // store at a rebind, and the construction's buffer is paired with the binding as
                // its adopter.  Hoisted, the first bind copied the answer instead, the pairing
                // still took the buffer's free, and the construction leaked once per first bind.
                // `LOFT_NO_DELIVERED_FIRST_ADOPT=1` hoists it again.
                let delivered = crate::keys::delivered_first_adopt()
                    && super::backings::delivered_work_ref(value, function, data).is_some();
                let mut bound = Vec::new();
                Self::bound_ncc_temps(data, value, &mut bound);
                // A first bind inside a nested block (an `if` arm, a loop body) owns its `??`'s
                // stores there (loft#2743); at the function's own scope the head already is.
                let owner =
                    (first && self.scope > 1).then(|| *self.var_mapping.get(ov).unwrap_or(ov));
                let fresh: Vec<u16> = bound
                    .into_iter()
                    .filter(|t| !self.ncc_bound.contains_key(t))
                    .collect();
                for t in &fresh {
                    self.ncc_bound.insert(*t, owner);
                }
                let set = self.scan_set(*ov, value, function, data);
                for t in fresh {
                    self.ncc_bound.remove(&t);
                }
                let mut ahead = if matches!(value.unspan(), Value::Null) {
                    Vec::new()
                } else {
                    let c = *self.var_mapping.get(ov).unwrap_or(ov);
                    self.hand_over_at_rebind(function, data, c)
                };
                if !ahead.is_empty() {
                    ahead.push(set);
                    return Value::Insert(ahead);
                }
                // A FIRST bind of a call whose arguments were hoisted (`{ INSERT <literals>; f(…) }`, `scan_args`)
                // is bound as the call itself, its preamble run first: the bind arm reads the
                // call (`bind_lowering::first_arm` asks `callee_of`, which an `Insert` hides) and
                // copies or adopts its answer as it does for `o = f(x, y)`.  Bound through the
                // `Insert` it read as a plain adopt, and a callee answering its second argument
                // left that argument's buffer freed beside the binding (loft#2638).
                // A rebind keeps it: its displaced store is released against the value it reads
                // (a loop's `s = me(Bx { … })` leaked one record split apart).
                // `LOFT_NO_SET_PREAMBLE_HOIST=1` keeps the `Insert` as the value.  Since loft#2674
                // this arm is reached only under `LOFT_NO_DELIVERED_FIRST_ADOPT=1`: `scan_set`
                // already flattens a bind no argument is delivered through, and a delivered one
                // keeps its preamble and adopts (`delivered` above).
                let set = match set {
                    Value::Set(v, val)
                        if first
                            && !delivered
                            && !crate::env_once!(
                                std::env::var_os("LOFT_NO_SET_PREAMBLE_HOIST").is_some()
                            )
                            && matches!(val.unspan(), Value::Insert(ops)
                            if ops.len() > 1
                                && matches!(ops.last().map(Value::unspan),
                                    Some(Value::Call(..) | Value::CallRef(..)))) =>
                    {
                        let Value::Insert(mut ops) = val.unspan().clone() else {
                            unreachable!("matched above")
                        };
                        let call = ops.pop().expect("matched above");
                        ops.push(Value::Set(v, Box::new(call)));
                        Value::Insert(ops)
                    }
                    other => other,
                };
                // loft#2594 — the bind took the buffer's store (`literal_moves`): the buffer's
                // slot is reset to the null sentinel behind it, freeing nothing.
                let mut resets: Vec<u16> = Vec::new();
                if let Some((_, av)) = self.moved_buffer.take_if(|(local, _)| *local == *ov) {
                    resets.push(av);
                }
                let mapped = self.var_mapping.get(ov).copied();
                self.moved_temps.retain(|&(local, t)| {
                    if local == *ov || Some(local) == mapped {
                        resets.push(t);
                        false
                    } else {
                        true
                    }
                });
                if resets.is_empty() {
                    set
                } else {
                    let mut set = set;
                    release_moved_subject_on_default(&mut set, &resets, data);
                    let mut ops = vec![set];
                    ops.extend(resets.into_iter().map(|t| {
                        Value::Call(data.def_nr("OpInitRefSentinel"), vec![Value::Var(t)])
                    }));
                    Value::Insert(ops)
                }
            }
            Value::Loop(lp) => {
                let scope = self.enter_scope();
                self.loops.push(scope);
                self.loop_refills.push(loop_body_refills(lp));
                function.mark_loop_scope(scope);
                // #316 — a loop body executes repeatedly: any ownership entry
                // the body touches is unreliable afterwards.  Keep only the
                // entries the body left unchanged.
                let owned_before = self.owned_refs.clone();
                // The backing a vector's latest bind filled is unknown in a body that binds it
                // (a later pass arrives with that bind's own) and after it (it may run no
                // pass): `collection_backings_at_end` then asks every one.
                if crate::keys::call_bind_backing() {
                    let mut bound = Vec::new();
                    for op in &lp.operators {
                        collect_sets_in(op, &self.var_mapping, &mut bound);
                    }
                    self.bind_backing.retain(|k, _| !bound.contains(k));
                }
                let binds_before = self.bind_backing.clone();
                let views_before = self.view_backing.clone();
                let backing_before = self.construction_backing.clone();
                let mints_before = self.tuple_call_mint.clone();
                let now_before = self.tuple_member_now.clone();
                // A loop body's hand-offs are armed BEFORE its statements are scanned, not in
                // scan order: on the next iteration an earlier statement displaces what a LATER
                // one handed off — `for … { x = mk(); x = p; }` reaches `x = mk()` holding the
                // parameter's copy — so the in-order fact would release a record the caller
                // owns.  Armed early, that displacement is suppressed on every iteration, which
                // loses the first iteration's release rather than doubling the later ones'.
                for op in &lp.operators {
                    let early = collect_drop_transferred(op, function, data, &self.per_path_pairs);
                    self.drop_transferred.extend(early);
                }
                // `@FR-O-Buffer`, `@FR-H-FreeTwice`, loft#2693 — a rebind inside the loop that
                // adopts a literal buffer into a binding already live on entry leaves both
                // names pointing at that store on the next pass, so an exit ahead of the
                // rebind needs the pairing before the body's statements are scanned.
                self.pre_arm_loop_literal_buffers(lp, function, data);
                self.pre_make_loop_arm_lifts(lp, function, data);
                self.pre_home_loop_text_tails(lp, function);
                let ls = self.convert(lp, function, data, false, false);
                // A local owned on entry to the loop AND at the end of its body is owned after
                // it, whether the body ran no passes or many, so it keeps its entry — at the
                // depth it had on entry.  Dropped for a body that REBOUND it (a changed depth),
                // a rebind after the loop released nothing for the last pass's record.  A local
                // whose body assignments mix owning and viewing releases through its owner
                // witness instead (loft#1336), which `displaced_drop` asks first.
                let owned_after_body = std::mem::replace(&mut self.owned_refs, owned_before);
                self.owned_refs
                    .retain(|k, _| owned_after_body.contains_key(k));
                if crate::keys::call_bind_backing() {
                    self.bind_backing
                        .retain(|k, b| binds_before.get(k) == Some(b));
                }
                self.view_backing
                    .retain(|k, b| views_before.get(k) == Some(b));
                self.construction_backing
                    .retain(|k, w| backing_before.get(k) == Some(w));
                self.tuple_call_mint
                    .retain(|k, m| mints_before.get(k) == Some(m));
                self.tuple_member_now
                    .retain(|k, m| now_before.get(k) == Some(m));
                self.loops.pop();
                self.loop_refills.pop();
                self.exit_scope();
                Value::Loop(Box::new(Block {
                    operators: ls,
                    result: Type::Void,
                    name: lp.name,
                    scope,
                    var_size: 0,
                }))
            }
            Value::If(test, t_val, f_val) => {
                self.scan_if(test, t_val, f_val, function, data, is_place)
            }
            Value::Break(lv) => {
                let mut ls = self.get_free_vars(
                    function,
                    data,
                    self.loops[self.loops.len() - *lv as usize - 1],
                    &Type::Void,
                    u16::MAX,
                    &Delivered::default(),
                );
                ls.splice(0..0, self.let_go_at_pass_end(&ls, data));
                if ls.is_empty() {
                    Value::Break(*lv)
                } else {
                    ls.push(Value::Break(*lv));
                    Value::Insert(ls)
                }
            }
            Value::Continue(lv) => {
                let mut ls = self.get_free_vars(
                    function,
                    data,
                    self.loops[self.loops.len() - *lv as usize - 1],
                    &Type::Void,
                    u16::MAX,
                    &Delivered::default(),
                );
                ls.splice(0..0, self.let_go_at_pass_end(&ls, data));
                if ls.is_empty() {
                    Value::Continue(*lv)
                } else {
                    ls.push(Value::Continue(*lv));
                    Value::Insert(ls)
                }
            }
            Value::Return(v) => {
                let here = self.store_flow.at_return(self.returns_seen, v);
                self.returns_seen += 1;
                // `@FR-B-RefType-Return` — a `-> &T` function answers the place itself.
                self.place_operand = data.def(self.d_nr).returned_ref;
                let expr = self.scan(v, function, data);
                let outer = std::mem::replace(&mut self.flow_here, here);
                let ls = self.free_vars(
                    true,
                    &expr,
                    function,
                    data,
                    &data.def(self.d_nr).returned,
                    1,
                );
                self.flow_here = outer;
                Value::Insert(ls)
            }
            Value::Block(bl) => {
                if let Some(turned) =
                    super::place_turn::turned_slot_write(bl, function, data, self.disturbed)
                {
                    return self.scan(&Value::Block(Box::new(turned)), function, data);
                }
                // pre-register a block-result Reference variable at the OUTER scope
                // before entering the block's inner scope.
                //
                // Without this, `scan_set(w, Null)` registers w at the inner scope.
                // At block exit, `free_vars` skips w (it is `ret_var`). At function exit,
                // `variables(outer_scope)` omits w (inner scope is not in the chain) →
                // OpFreeRef is never emitted → Database N not freed.
                //
                // Pre-registering at the outer scope causes `scan_set(w, Null)` inside the
                // block to see `var_scope.contains_key(&w) && *value == Null` → return
                // Insert([]) (the Set is suppressed from inside the block). We then hoist
                // Set(w, Null) to the outer level by returning Insert([Set(w,Null), Block]).
                //
                // This is necessary (not optional) because DbRef is 12 bytes (> 8) → Zone 2
                // of slot assignment handles it. Zone 2 of the outer scope's `process_scope`
                // walks its direct operators and finds Set(w, Null) in the Insert; Zone 2 of
                // the inner scope skips w (scope mismatch). If Set(w, Null) were left inside
                // the block, the outer Zone 2 would never see it and the slot would remain
                // u16::MAX → "variable never assigned a slot" panic at codegen.
                let mut hoisted_ref: Option<u16> = None;
                if let Some(Value::Var(orig_ret)) = bl.operators.last() {
                    let ret_v = *self.var_mapping.get(orig_ret).unwrap_or(orig_ret);
                    // @PLN164 B1 — a bind of the callee's minted record has its deps stripped
                    // by `scan_set` inside the block, after this decision, whether it ADOPTS
                    // or (under `LOFT_NO_ADOPT_FIRST_BIND`) copies; the parser's dep on the
                    // call's buffer is not a borrow (loft's inline container `f().pts[i]` over
                    // such a callee leaked one record per call — and again with the switch
                    // off while this asked the switched predicate).
                    let adopts = bl.operators.iter().any(|op| {
                        matches!(op.unspan(), Value::Set(w, value)
                        if w == orig_ret
                            && crate::use_analysis::binds_the_callees_minted_store(
                                data, self.d_nr, function, ret_v, value,
                            ))
                    });
                    if !self.var_scope.contains_key(&ret_v)
                        && let Type::Reference(_, dep)
                        | Type::Vector(_, dep)
                        | Type::Enum(_, true, dep) = function.tp(ret_v)
                        && (dep.is_empty() || adopts)
                    {
                        // The hoisted null-init below stands right in front of the block, so
                        // the block's one bind is the temp's first (`deferred_first_bind`).
                        if adopts
                            && crate::keys::adopt_first_bind_enabled()
                            && !self.multi_assigned.contains(orig_ret)
                        {
                            function.mark_deferred_first_bind(ret_v);
                        }
                        self.var_scope.insert(ret_v, self.scope);
                        self.var_order.push(ret_v);
                        hoisted_ref = Some(ret_v);
                        // On a path only some runs of this scope take — the right side of a
                        // `&&` — the in-place init below is skipped by the others, while the
                        // scope's end releases the temp on every path (`@FR-H-Free`).
                        if self.cond_in_scope && crate::keys::cond_hoist_entry_init() {
                            self.entry_inits.push(ret_v);
                        }
                    }
                }
                // `@FR-H-FreeTwice` — a `match` arm that answers `mk(i)!` hands out the record its
                // discharge temp owns.  The temps of all arms are homed in front of the block, as
                // those of an `if` statement's arms are: an arm not taken leaves a null, the
                // buffer the callee answers in is paired with the temp where both live, and the
                // release stands behind the value's last read.
                // `LOFT_NO_ARM_DISCHARGE_HOIST=1` leaves them in the block, released before the
                // value is read.
                let mut arm_temps: Vec<u16> = Vec::new();
                if hoisted_ref.is_none()
                    && self.scope >= 1
                    && matches!(
                        bl.result.base(),
                        Type::Reference(_, _) | Type::Enum(_, true, _)
                    )
                    && !crate::env_once!(std::env::var_os("LOFT_NO_ARM_DISCHARGE_HOIST").is_some())
                    && let Some(last) = bl.operators.last()
                {
                    let mut found = Vec::new();
                    arm_discharges(last, false, &mut found);
                    for (orig, value) in found {
                        let t = *self.var_mapping.get(&orig).unwrap_or(&orig);
                        let adopts = crate::use_analysis::binds_the_callees_minted_store(
                            data, self.d_nr, function, t, value,
                        );
                        // @FR-O-Proxy asks free, with @FR-O-Override's veto (`is_skip_free`) beside it:
                        // a temp that owns the store its call answers is released where it is homed.
                        if self.var_scope.contains_key(&t)
                            || function.is_skip_free(t)
                            || !matches!(
                                function.tp(t).base(),
                                Type::Reference(_, _) | Type::Enum(_, true, _)
                            )
                            || !(function.tp(t).depend().is_empty() || adopts)
                        {
                            continue;
                        }
                        if adopts
                            && crate::keys::adopt_first_bind_enabled()
                            && !self.multi_assigned.contains(&orig)
                        {
                            function.mark_deferred_first_bind(t);
                        }
                        self.var_scope.insert(t, self.scope);
                        self.var_order.push(t);
                        if self.cond_in_scope && crate::keys::cond_hoist_entry_init() {
                            self.entry_inits.push(t);
                        }
                        arm_temps.push(t);
                    }
                }
                // @FR-F-Call / @FR-F-Block — the TEXT twin of the hoist above.  A text value
                // block whose tail is a local first bound INSIDE it (`len({ s = "x{k}"; s })`,
                // and every `e ?? return|break|continue` over a text, whose `_ncr_N` temp is
                // that tail) hands its value out BY COPY: the reader appends or views the
                // bytes, nothing adopts the `String`.  Registered in the block, the local was
                // the block's `ret_var` — excluded from its exit frees — and no outer scope
                // knew it, so the interpreter never released it: one buffer per evaluation,
                // unbounded in a loop.  `--native` could not name it inside a
                // generator either, whose locals are state fields.
                //
                // Home it at the function body scope BEFORE the block is scanned, with its
                // init lifted to the root (the `__blk_N` hoist's home): every pass reuses the
                // one buffer and the function-exit sweep frees it once.  Registered first, so
                // an exit INSIDE the block (`?? continue` / `?? break`) does not free it on its
                // way out and leave the next pass, or the function exit, a second free.
                // The tail is looked for THROUGH trailing value blocks: a struct match's
                // field capture is bound in the match block and handed out by the arm's
                // `struct_match` block inside it, so the match block's last operator is that
                // block, not the capture — `x = match n { N { nm } => nm }; x` leaked `nm`
                // once per call.
                // …and through the arms of an `if`: a value `match` whose arm leaves by `return`
                // keeps its value form, an `if` chain whose leaves are the `_ncr_N` an element
                // read binds, a literal and the leaving arm.  Read through only the last
                // operator, that temp stayed the match block's, and its exit free ran after the
                // block's value — the interpreter read a released text.
                if hoisted_ref.is_none()
                    && self.scope >= 1
                    && matches!(bl.result.base(), Type::Text(_))
                {
                    let mut tails = Vec::new();
                    if let Some(last) = bl.operators.last() {
                        if crate::keys::text_tail_through_if_off() {
                            tails.extend(tail_var_through_blocks(last));
                        } else {
                            tail_vars_through_arms(last, &mut tails);
                        }
                    }
                    for orig_ret in tails {
                        self.home_text_tail(orig_ret, function);
                    }
                }
                // `@FR-H-Free` — a keyed value block answering a copy made in one of its arms
                // (a `match` arm, a `??` arm the return's copy-out reached: the block's type
                // names the copy, `Parser::keyed_field_leaves_copy_out`) hands that copy up to
                // the frame.  Homed at the function body scope as a text tail is above, its
                // release is the frame's exit, not this block's.
                // `LOFT_NO_KEYED_TAIL_HOME=1` leaves it in the block.
                if hoisted_ref.is_none()
                    && self.scope >= 1
                    && crate::parser::vectors::is_keyed(bl.result.base())
                    && !crate::env_once!(std::env::var_os("LOFT_NO_KEYED_TAIL_HOME").is_some())
                {
                    for d in bl.result.depend() {
                        let v = *self.var_mapping.get(&d).unwrap_or(&d);
                        if (v as usize) < function.count() as usize
                            && !self.var_scope.contains_key(&v)
                            && !function.is_argument(v)
                            && !function.is_skip_free(v)
                            && crate::parser::vectors::is_keyed(function.tp(v).base())
                        {
                            self.var_scope.insert(v, 1);
                            self.var_order.push(v);
                            // Null at the body's entry: an arm that does not run leaves its
                            // copy unwritten, and the return's release reads it.
                            self.entry_inits.push(v);
                        }
                    }
                }
                let subjects = if hoisted_ref.is_none() && self.scope >= 1 {
                    self.home_match_subjects(bl, function, data)
                } else {
                    Vec::new()
                };
                // The function body block (scope 0 → 1) with a non-void
                // result needs is_return=true so frees land between the
                // tail expression and the Return, not after it.
                let is_body_return = self.scope == 0
                    && bl.result != Type::Void
                    && data.def(self.d_nr).returned != Type::Void;
                // Before the `??` registers its own subject: this block's hoist then moves it.
                let ncc_watermark = self.ncc_lifts.len();
                self.ncc_statement_scope(bl, function);
                let outer_scope = self.scope;
                let lift_watermark = self.lift_vars.len();
                let scope = self.enter_scope();
                let is_read = bl.name == "read";
                if is_read {
                    self.read_blocks.push(scope);
                }
                // Move hoisted var from outer scope (0) to body scope so
                // get_free_vars at body exit can find and free it.
                if let Some(w) = hoisted_ref {
                    self.var_scope.insert(w, scope);
                }
                let mut ls = self.convert(
                    bl,
                    function,
                    data,
                    is_body_return,
                    is_place || is_body_return && data.def(self.d_nr).returned_ref,
                );
                if is_read {
                    self.read_blocks.pop();
                }
                self.exit_scope();
                // loft#722 — a lift temp minted INSIDE a value-producing block must
                // outlive the block, because the block's result can be a borrow INTO
                // it.  `x = f().items[0] ?? Fallback {}` lowers the `??` to a block;
                // the temp holding `f()`'s result was registered at that block's
                // scope and freed on the way out, while `x` — a binding in the
                // ENCLOSING scope — still pointed into it.  It read correctly once
                // and returned zeroes after the store was reused.
                //
                // Without the `??` the same expression is lifted at statement level
                // and is correct, which is exactly the behaviour restored here:
                // re-register at the ENCLOSING scope and drop the block-exit free,
                // so the outer scope frees it instead.
                //
                // The enclosing scope, not the function: a lift inside a LOOP body
                // then still frees once per iteration, which is what keeps a loop
                // over such an expression flat instead of accumulating a store per
                // round.
                // Not for a BODY return.  The hoist hands the temp to the enclosing
                // scope and drops the block-exit free on the promise that the outer
                // scope frees it instead — and when the value block IS the function
                // body, the enclosing scope is that same function, so the free it was
                // handed to is the one just dropped and nothing frees it at all.
                // `fn txt(n: integer) -> text { mk(n).label }` leaked one record per
                // call for exactly that reason.  A body return also does not need the
                // hoist: the return delivers its value into the CALLER's buffer, so
                // freeing the temp at body exit — the behaviour before loft#722 — is
                // both correct and what the caller's copy relies on.
                // A block that ENDS IN A JUMP (typed `never`: a `return`, `break` or `continue`)
                // yields no value for the enclosing scope to borrow, and the hoist's promise —
                // the outer scope frees the temp instead — is one control never reaches past the
                // jump.  A `return` binds its value before its frees (`bind_return_temp`), so the
                // jump's own free of the temp is the one that is owed (loft#2382).
                if !matches!(bl.result, Type::Void | Type::Never)
                    && !is_body_return
                    && (self.lift_vars.len() > lift_watermark
                        || self.ncc_lifts.len() > ncc_watermark)
                {
                    let fresh: Vec<u16> = self.lift_vars[lift_watermark..]
                        .iter()
                        .chain(&self.ncc_lifts[ncc_watermark..])
                        .copied()
                        .filter(|v| self.var_scope.get(v) == Some(&scope))
                        .collect();
                    // Only the temps the RESULT actually borrows from.  Hoisting
                    // every lift in a value block moves frees that nothing was
                    // waiting on, and those then went missing entirely (27 leaked
                    // `File` stores in the file suite) — the block, not the outer
                    // scope, is the right owner when the result does not point into
                    // the temp.
                    // A `read` block (one full expression) whose value holds no store borrows
                    // nothing: what it read dies at its end, which is the read clause.
                    let borrowed = if is_read && crate::data::is_scalar(&bl.result) {
                        HashSet::default()
                    } else {
                        Self::result_borrow_roots(
                            &ls,
                            crate::parser::vectors::is_keyed(bl.result.base())
                                && !crate::env_once!(
                                    std::env::var_os("LOFT_NO_KEYED_ARGUMENT_HOIST").is_some()
                                ),
                            data,
                        )
                    };
                    // What the block's own result says it views: a read through a field of the `??`
                    // (`(f() ?? g()).list[0]!`) names no variable, and the block's end leaves the
                    // temp to its reader (loft#3775).
                    let answered: Vec<u16> = if bl.name == "ncr" && reader_keeps_holder() {
                        bl.result.depend()
                    } else {
                        Vec::new()
                    };
                    // A `??` temp whose home lies further out (a `read` block's) is carried
                    // out whether or not this block's result borrows it.
                    let hoisted: Vec<u16> = fresh
                        .into_iter()
                        .filter(|v| {
                            borrowed.contains(v)
                                || answered.contains(v)
                                || self.ncc_home.get(v).is_some_and(|h| *h < scope)
                                || self
                                    .ncc_holder_of
                                    .get(v)
                                    .is_some_and(|t| borrowed.contains(t) || answered.contains(t))
                        })
                        .collect();
                    for v in &hoisted {
                        self.var_scope.insert(*v, outer_scope);
                    }
                    self.value_hoists.extend(hoisted.iter().copied());
                    if !hoisted.is_empty() {
                        drop_tail_frees(&mut ls, &hoisted, data);
                    }
                }
                let block = Value::Block(Box::new(Block {
                    operators: ls,
                    result: bl.result.clone(),
                    name: bl.name,
                    scope,
                    var_size: 0,
                }));
                if !arm_temps.is_empty() {
                    let mut ops: Vec<Value> =
                        arm_temps.iter().map(|t| v_set(*t, Value::Null)).collect();
                    ops.push(block);
                    Value::Insert(ops)
                } else if let Some(w) = hoisted_ref {
                    // Return Insert([Set(w, Null), Block]) so that:
                    // 1. Zone-2 slot assignment sees Set(w, Null) at the outer scope level.
                    // 2. get_free_vars at the outer scope emits OpFreeRef(w) on block exit.
                    Value::Insert(vec![v_set(w, Value::Null), block])
                } else if !subjects.is_empty() {
                    let mut ops: Vec<Value> = subjects
                        .into_iter()
                        .map(|w| v_set(w, Value::Null))
                        .collect();
                    ops.push(block);
                    Value::Insert(ops)
                } else {
                    block
                }
            }
            Value::Call(d_nr, args) => {
                if let Some(turned) =
                    super::place_turn::turned_removal(std::slice::from_ref(val), function, data)
                {
                    return self.scan(&Value::Insert(turned), function, data);
                }
                // loft#1510 / D-heap-4 — an IN-PLACE literal rebuild (`parse_object`'s
                // in-place arm) reaches the scan as a bare `OpDatabase` on the local, never
                // as a `Set`, so the owner witness would keep naming the store this clears
                // and the record's hook would be lost at the overwrite.  Run the hook first
                // — by identity, through the witness, which holds the sentinel whenever the
                // local does not own its store — and re-point the witness after: the rebuilt
                // record is a store the local mints.  The store itself is reused in place,
                // so nothing is freed here.
                if *d_nr == data.def_nr("OpDatabase")
                    && let Some(Value::Var(ov0)) = args.first().map(Value::unspan)
                {
                    let v = *self.var_mapping.get(ov0).unwrap_or(ov0);
                    if let Some(&w) = self.owner_witness.get(&v) {
                        let mut ops = Vec::new();
                        if let Some(hook) = self.witness_hook(function, data, v, w) {
                            ops.push(hook);
                        }
                        // The store to build in is the one the local owns.  A local that borrows
                        // another's on this path (`cur = cur.kids[0]!` in the arm beside, a pass
                        // earlier, names the read's own temp) would be built in that one
                        // (`@FR-B-View`).  `LOFT_NO_OWNED_REBUILD=1` builds in what it holds.
                        if !crate::env_once!(std::env::var_os("LOFT_NO_OWNED_REBUILD").is_some()) {
                            ops.push(witness_points_at(v, w, data));
                        }
                        ops.push(v_set(
                            w,
                            Value::Call(data.def_nr("OpNullRefSentinel"), vec![]),
                        ));
                        let mut call_args = vec![Value::Var(v)];
                        call_args.extend(args.iter().skip(1).cloned());
                        ops.push(Value::Call(*d_nr, call_args));
                        ops.push(witness_points_at(w, v, data));
                        // The rebuilt record is the local's own, whatever it held before, and a
                        // rebuild is no `Set`, so the `@FR-O-Latest` retire a `Set` writes is
                        // written here: left set by an earlier parameter copy, scope exit would
                        // skip this record's hook.
                        if let Some(&flag) = self.handed_off.get(&v) {
                            ops.push(v_set(flag, Value::Boolean(false)));
                        }
                        return Value::Insert(ops);
                    }
                }
                // loft#2131, loft#2132, `@FR-L-CapOwn` — a capture whose record has an OWNER
                // slot taking it (`owner_slot_takes`): the capture slot only reads, and the
                // frame's holder of the store — the local's owner witness, or a join's arm temp
                // — gives it to the owner slot and is reset.  Per run: the store the frame owned
                // at the build, or nothing where the capture holds a view.
                if *d_nr == data.def_nr("OpSetDbRef")
                    && let (Some(Value::Var(rec)), Some(Value::Var(c))) = (
                        args.first().map(Value::unspan),
                        args.get(2).map(Value::unspan),
                    )
                    && let Some((own, holders)) = self.owner_slot_handoff(function, data, *rec, *c)
                {
                    let (mut ops, ls, postamble) = self.scan_args(args, function, data, *d_nr);
                    let rec_arg = ls.first().cloned().unwrap_or(Value::Null);
                    let c_v = *self.var_mapping.get(c).unwrap_or(c);
                    ops.push(Value::Call(*d_nr, ls));
                    ops.extend(postamble);
                    let set_own = |v: Value| {
                        Value::Call(*d_nr, vec![rec_arg.clone(), Value::Int(i32::from(own)), v])
                    };
                    let sentinel = || Value::Call(data.def_nr("OpNullRefSentinel"), vec![]);
                    // The witness names the capture's store or nothing, so it is handed over
                    // whole; a temp only where it names that store.
                    if let Some(w) = holders.witness {
                        ops.push(set_own(Value::Var(w)));
                        ops.push(v_set(w, sentinel()));
                    } else {
                        ops.push(set_own(sentinel()));
                    }
                    for h in holders.temps {
                        ops.push(crate::data::v_if(
                            Value::Call(
                                data.def_nr("OpDistinctStore"),
                                vec![Value::Var(h), Value::Var(c_v)],
                            ),
                            Value::Null,
                            Value::Insert(vec![set_own(Value::Var(h)), v_set(h, sentinel())]),
                        ));
                    }
                    return Value::Insert(ops);
                }
                // loft#3736 — the store stays with the frame, so the record owns nothing yet.
                if *d_nr == data.def_nr("OpSetDbRef")
                    && let (Some(Value::Var(rec)), Some(Value::Var(c))) = (
                        args.first().map(Value::unspan),
                        args.get(2).map(Value::unspan),
                    )
                    && self
                        .capture_build_backing
                        .named_when_displaced
                        .contains(&(*rec, *c))
                    && let Some(own) = self.record_slot_pos(function, data, *rec, *c, "__own")
                {
                    let (mut ops, ls, postamble) = self.scan_args(args, function, data, *d_nr);
                    ops.push(Value::Call(*d_nr, ls));
                    ops.extend(postamble);
                    let none = Value::Call(data.def_nr("OpNullRefSentinel"), vec![]);
                    ops.push(super::displaced_owner::own_slot_gets(*rec, own, none, data));
                    return Value::Insert(ops);
                }
                // `@FR-L-CapOwn`, `@FR-O-Witness` — a capture written into a closure record hands
                // the local's store to the record: the witness stops naming it, so a later
                // reassignment of the local does not free what the record holds.  Here, at the
                // write, and not at the statement around it: a record built in place in a
                // struct's field (loft#1867) is no `Set` of a fn-ref local.
                if *d_nr == data.def_nr("OpSetDbRef")
                    && let (Some(Value::Var(rec)), Some(Value::Var(c))) = (
                        args.first().map(Value::unspan),
                        args.get(2).map(Value::unspan),
                    )
                    && function
                        .label(*self.var_mapping.get(rec).unwrap_or(rec))
                        .starts_with("___clos_")
                    && let Some(&cw) = self.owner_witness.get(self.var_mapping.get(c).unwrap_or(c))
                    // A record that only borrows the capture leaves the store with the witness.
                    && !matches!(function.tp(*rec).base(), Type::Reference(r, _)
                        if self.capture_build_backing.stays_beside_a_leaver.contains(&(*r, *c)))
                    && !self.witness_keeps_the_store(function, data, *rec, *c)
                    && !self.capture_build_backing.named_when_displaced.contains(&(*rec, *c))
                {
                    let (mut ops, ls, postamble) = self.scan_args(args, function, data, *d_nr);
                    ops.push(Value::Call(*d_nr, ls));
                    ops.extend(postamble);
                    ops.push(v_set(
                        cw,
                        Value::Call(data.def_nr("OpNullRefSentinel"), vec![]),
                    ));
                    return Value::Insert(ops);
                }
                // loft#2131 — a REBUILD releases what the record held before (the parse-time
                // `OpFreeRefIfDistinct(OpGetDbRef(record, pos), capture)`).  Where the owner slot
                // takes the capture, the record held its OWNER slot's store and the capture slot
                // is a read that may be a view, so the release reads the owner slot: freed when
                // the capture has moved on to another store, and handed BACK to the frame's
                // holder when it still names it, so this build hands it to the new record again.
                if *d_nr == data.def_nr("OpFreeRefIfDistinct")
                    && let (Some(Value::Call(get, get_args)), Some(Value::Var(c))) = (
                        args.first().map(Value::unspan),
                        args.get(1).map(Value::unspan),
                    )
                    && *get == data.def_nr("OpGetDbRef")
                    && let (Some(Value::Var(rec)), Some(Value::Int(at))) = (
                        get_args.first().map(Value::unspan),
                        get_args.get(1).map(Value::unspan),
                    )
                    && self.capture_slot_pos(function, data, *rec, *c) == Some(*at)
                    && let Some((own, holders)) = self.owner_slot_handoff(function, data, *rec, *c)
                {
                    let rec_v = *self.var_mapping.get(rec).unwrap_or(rec);
                    // The statement's rebuild PREFIX already released this record, after
                    // giving the owner slot back (`scan_set`, loft#1388): nothing is left to read.
                    if self.prefix_released.contains(&rec_v) {
                        return Value::Null;
                    }
                    let c_v = *self.var_mapping.get(c).unwrap_or(c);
                    let held =
                        Value::Call(*get, vec![Value::Var(rec_v), Value::Int(i32::from(own))]);
                    let back = holders.back();
                    return crate::data::v_if(
                        Value::Call(
                            data.def_nr("OpDistinctStore"),
                            vec![held.clone(), Value::Var(c_v)],
                        ),
                        Value::Call(data.def_nr("OpFreeRef"), vec![held.clone()]),
                        v_set(back, held),
                    );
                }
                let (preamble, ls, postamble) = self.scan_args(args, function, data, *d_nr);
                let call = Value::Call(*d_nr, ls);
                // `@FR-H-Drop` — a copy that FREES its source (`0x8000`) hands the work-ref's
                // record to the destination inside the op: from here the work-ref names a freed
                // store and holds nothing to release.  A statement's hand-offs are armed after
                // it is scanned (`convert`), so a disarm later in the SAME statement (`w =
                // OpNullRefSentinel()` after an element copy, `parse_vector`) read the work-ref
                // as owning, snapshotted the freed store and ran the hook on whatever took its
                // slot.  This one is armed where it runs.
                if *d_nr == data.def_nr("OpCopyRecord")
                    && matches!(args.get(2).map(Value::unspan), Some(Value::Int(tp)) if tp & 0x8000 != 0)
                    && let Some(w) = args.first().and_then(|a| drop_bearing_source(a, function))
                    && function.label(w).starts_with("__ref_")
                    && !self.per_path_pairs.contains(&(u16::MAX, w))
                {
                    self.drop_transferred
                        .insert(*self.var_mapping.get(&w).unwrap_or(&w));
                }
                // D-heap-14 — a copy that hands a droppable over inside a branch ARM records that
                // it RAN on the source's per-path flag (loft#1515), right after it: the source
                // keeps its release on every path where this copy did not run.
                let flags = self.arm_handoff_flags(*d_nr, args, function, data);
                if !flags.is_empty() {
                    let mut ops = preamble;
                    ops.extend(self.displaced_capture(&call, function, data));
                    ops.push(call);
                    ops.extend(postamble);
                    for flag in flags {
                        ops.push(v_set(flag, Value::Boolean(true)));
                    }
                    return Value::Insert(ops);
                }
                // A collection whose elements a copy moved out, GROWN again: its store holds
                // elements it must release once more.  `(H-Spent)` refuses the program — the name
                // was spent — and until that error exists the release is given back, which keeps
                // the answer such a program had before the move was honoured (D-heap-23).  Ahead
                // of the call, because `OpNewRecord` answers the element it adds.
                let regrown = self.regrown_flag(*d_nr, args, function, data);
                let displaced = self.displaced_capture(&call, function, data);
                let call = match regrown {
                    Some(flag) => Value::Insert(vec![v_set(flag, Value::Boolean(false)), call]),
                    None => call,
                };
                let call = match displaced {
                    Some(hook) => Value::Insert(vec![hook, call]),
                    None => call,
                };
                if preamble.is_empty() && postamble.is_empty() {
                    call
                } else if postamble.is_empty() {
                    let mut ops = preamble;
                    ops.push(call);
                    Value::Insert(ops)
                } else {
                    // loft#506 — run the store-back postamble AFTER the call.  For a
                    // non-void call, capture the result into a temp so the Insert still yields
                    // the CALL's value; a scalar must NOT be inline-ref (freeing a scalar-as-ref
                    // corrupts the store), so use a plain slotted temp.
                    let mut ops = preamble;
                    let ret = data.def(*d_nr).returned.clone();
                    if ret == Type::Void {
                        ops.push(call);
                        ops.extend(postamble);
                    } else {
                        let is_scalar = matches!(
                            ret,
                            Type::Integer(..)
                                | Type::Float
                                | Type::Single
                                | Type::Boolean
                                | Type::Character
                        );
                        let rtmp = if is_scalar {
                            self.lift_counter += 1;
                            let name = format!("__wbret_{}", self.lift_counter);
                            let t = function.add_temp_var(&name, &ret);
                            self.var_scope.insert(t, self.scope);
                            t
                        } else {
                            self.new_lift_var(function, &ret)
                        };
                        ops.push(self.lift_set(rtmp, call, function, data));
                        ops.extend(postamble);
                        ops.push(Value::Var(rtmp));
                    }
                    Value::Insert(ops)
                }
            }
            Value::CallRef(v_nr, args) => {
                let (preamble, ls, _postamble) = self.scan_args(args, function, data, u32::MAX);
                // The CALLEE slot is a READ of the variable, so it is remapped like every
                // other var-carrying node (`Var`, `TupleGet`, `FnRefDnr`, … below).  A `Set`
                // to a name whose block has ended starts a NEW binding (`@FR-B-Scope`) with a
                // slot of its own (`scan_set` → `copy_variable`), and a call through the name
                // must reach that binding, never the ended one.  `--native` names
                // its locals `var_<name>`, so both bindings share one Rust local there and a
                // missing remap is invisible: the interpreter is where it shows.
                let call = Value::CallRef(*self.var_mapping.get(v_nr).unwrap_or(v_nr), ls);
                if preamble.is_empty() {
                    call
                } else {
                    let mut ops = preamble;
                    ops.push(call);
                    Value::Insert(ops)
                }
            }
            Value::Insert(ops) => {
                let mut out = Vec::with_capacity(ops.len());
                for (i, v) in ops.iter().enumerate() {
                    self.place_operand = is_place && i + 1 == ops.len();
                    out.push(self.scan(v, function, data));
                }
                Value::Insert(out)
            }
            Value::Drop(inner) => {
                let mut opened = super::args::opened_value_call(inner);
                // `@FR-O-Complete` — a discarded branch: the arm that ran made the value, so
                // each arm's answer gets its owner here, as a branch in an argument's place does.
                if opened.is_none()
                    && crate::keys::opaque_call_tail_lift()
                    && Self::is_value_branch(inner)
                    && self.arm_tails_need_binding(inner, u16::MAX, data, function)
                {
                    let mut rw = (**inner).clone();
                    self.lift_join_arm_tails(&mut rw, self.scope, u16::MAX, function, data);
                    opened = Some(rw);
                }
                let scanned = self.scan(opened.as_ref().unwrap_or(inner), function, data);
                // loft#2677 — the scanned value may carry its source position: a `Span` around
                // the `Insert` a lifted argument made (`visit(t, []);`, the vector literal hoisted)
                // hid the shape below, so the discarded call's owned result was never lifted
                // and nothing freed it, one record per evaluation.  The position stays on the
                // final value, as `scan_set`'s flatten keeps it.
                // `LOFT_NO_DROP_SPAN_PEEL=1` leaves the span in place.
                let scanned = match scanned {
                    Value::Span(b)
                        if matches!(&b.1, Value::Insert(ops) if !ops.is_empty())
                            && !crate::env_once!(
                                std::env::var_os("LOFT_NO_DROP_SPAN_PEEL").is_some()
                            ) =>
                    {
                        let (pos, inner) = *b;
                        let Value::Insert(mut ops) = inner else {
                            unreachable!("matched as an Insert above")
                        };
                        if let Some(last) = ops.pop() {
                            ops.push(Value::Span(Box::new((pos, last))));
                        }
                        Value::Insert(ops)
                    }
                    other => other,
                };
                // #490 — a discarded statement result that owns a fresh store
                // (`json_parse(x);`, `mk();`) lowers to a plain stack-pop
                // (`FreeStack` on the interpreter, a dropped Rust return value
                // on native), which never frees the store — once per iteration
                // inside a loop.  Bind it to a `__lift_N` temp instead, so
                // `get_free_vars` emits the store's `OpFreeRef` at scope exit —
                // the same machinery `scan_args` uses for owned call-argument
                // temps.  A `Set` consumes the value, so the `Drop` wrapper is
                // dropped with it.
                if let Value::Insert(mut ops) = scanned {
                    // A call whose arguments were themselves lifted arrives as
                    // `Insert([Set(__lift_i, …)…, call])` — the owned result is
                    // the final op.
                    if let Some(last) = ops.last()
                        && let Some(tp) = self.inline_struct_return(last, data, u32::MAX, function)
                    {
                        let tmp = self.new_lift_var(function, &tp);
                        let last = ops.pop().unwrap();
                        ops.push(self.lift_set(tmp, last, function, data));
                        Value::Insert(ops)
                    } else {
                        Value::Drop(Box::new(Value::Insert(ops)))
                    }
                } else if let Some(tp) =
                    self.inline_struct_return(&scanned, data, u32::MAX, function)
                {
                    let tmp = self.new_lift_var(function, &tp);
                    self.lift_set(tmp, scanned, function, data)
                } else {
                    Value::Drop(Box::new(scanned))
                }
            }
            Value::Iter(idx, create, next, extra) => {
                let scanned_create = self.scan(create, function, data);
                // #316 — `next`/`extra` execute once per iteration: drop any
                // ownership entry they touch (same rationale as Value::Loop).
                let owned_before = self.owned_refs.clone();
                let views_before = self.view_backing.clone();
                let backing_before = self.construction_backing.clone();
                let mints_before = self.tuple_call_mint.clone();
                let now_before = self.tuple_member_now.clone();
                let scanned_next = self.scan(next, function, data);
                let scanned_extra = self.scan(extra, function, data);
                self.owned_refs
                    .retain(|k, depth| owned_before.get(k) == Some(depth));
                self.view_backing
                    .retain(|k, b| views_before.get(k) == Some(b));
                self.construction_backing
                    .retain(|k, w| backing_before.get(k) == Some(w));
                self.tuple_call_mint
                    .retain(|k, m| mints_before.get(k) == Some(m));
                self.tuple_member_now
                    .retain(|k, m| now_before.get(k) == Some(m));
                Value::Iter(
                    *idx,
                    Box::new(scanned_create),
                    Box::new(scanned_next),
                    Box::new(scanned_extra),
                )
            }
            Value::Tuple(elems) => {
                Value::Tuple(elems.iter().map(|v| self.scan(v, function, data)).collect())
            }
            Value::TupleGet(var, idx) => {
                Value::TupleGet(*self.var_mapping.get(var).unwrap_or(var), *idx)
            }
            Value::TuplePut(var, idx, inner) => {
                let v = *self.var_mapping.get(var).unwrap_or(var);
                let value = self.scan(inner, function, data);
                self.member_write(v, *idx, value, function, data)
            }
            // Remap the var numbers carried by `FnRefDnr` and `FnRef` through
            // `var_mapping` just like `Var`/`TupleGet`/`TuplePut` above, so a sibling
            // scope's renamed variable (`copy_variable`) reads its own slot for fn-ref
            // loop break-tests and closure captures (`clos_var == u16::MAX` for
            // non-capturing closures stays untouched since `var_mapping` never holds
            // `u16::MAX`).
            Value::FnRefDnr(var) => Value::FnRefDnr(*self.var_mapping.get(var).unwrap_or(var)),
            Value::FnRef(d_nr, clos_var, fn_type) => Value::FnRef(
                *d_nr,
                *self.var_mapping.get(clos_var).unwrap_or(clos_var),
                fn_type.clone(),
            ),
            Value::Yield(inner) => Value::Yield(Box::new(self.scan(inner, function, data))),
            Value::Span(b) => {
                self.place_operand = is_place;
                let scanned = self.scan(&b.1, function, data);
                // When scanning lifts an inline struct-returning-call argument, the
                // result is `Insert([Set(__lift_N, …), final])` — a statement sequence
                // whose inner ops carry their own positions.  Unwrapping the outer `Span`
                // exposes the `Value::Insert` directly to `scan_set` and `scan_args` so
                // native codegen hoists `Set(__lift_N, …)` to statement level instead of
                // emitting it inside an expression.
                //
                // Only unwrap when `Insert` starts with a lift `Set(__lift_N, …)` or a
                // pre-init `Set` sequence containing at least one owned-heap `Set(v, Null)`
                // ([`Self::is_null_init_preamble`]); other span-wrapped `Insert`s (such as
                // closure-record construction in struct fields) must keep their outer span
                // for native codegen.
                let is_lift_preamble = matches!(&scanned, Value::Insert(ops)
                    if ops.first().is_some_and(|op| super::args::runs_ahead(op, function, data))
                        || Self::is_null_init_preamble(ops, function));
                if is_lift_preamble {
                    scanned
                } else {
                    Value::with_span(b.0, scanned)
                }
            }
            _ => {
                // EVERY node that carries a variable index needs an arm above, because a
                // split binding (`scan_set`'s `copy_variable`) gives the second binding its
                // own slot and the index this walk copies through is the FIRST one's.  The
                // enumeration is what keeps failing — `FnRefDnr`/`FnRef` were added one
                // release after `Var`/`TupleGet`, `CallRef` one after those —
                // so name the set here: dropping an arm is then a failed assertion rather
                // than a wrong slot read on one backend.
                debug_assert!(
                    !matches!(
                        val,
                        Value::Var(_)
                            | Value::Set(..)
                            | Value::CallRef(..)
                            | Value::TupleGet(..)
                            | Value::TuplePut(..)
                            | Value::FnRef(..)
                            | Value::FnRefDnr(_)
                            | Value::Iter(..)
                    ),
                    "scan: a var-carrying node reached the pass-through arm, so its variable                      index escapes `var_mapping`"
                );
                val.clone()
            }
        }
    }

    /// Register `v`'s scope: normally `self.scope`, or `v`'s block scope when
    /// `self.confined` records block-level confinement so the block-exit
    /// `free_vars` sweep frees its store there rather than at function exit.
    pub(super) fn put_scope(&mut self, v: u16) {
        let scope = self.confined.get(&v).copied().unwrap_or(self.scope);
        self.var_scope.insert(v, scope);
    }

    /// Is `v` a temporary, and `store` the backing of a local the program declared before it?
    /// The store releases in that local's turn (`@FR-H-Drop`): the temporary a literal is built
    /// in, in an arm of the local's rebind, does not take it.
    fn held_by_a_name(&self, v: u16, store: u16, function: &Function) -> bool {
        function.is_compiler_generated(v)
            && !crate::keys::no_named_turn()
            && self.var_order.iter().any(|&x| {
                !function.is_compiler_generated(x) && function.tp(x).depend().contains(&store)
            })
    }

    /// Register `v` at the current scope, in its declaration turn.
    pub(super) fn register_binding(&mut self, v: u16, function: &Function) {
        self.put_scope(v);
        // `(H-Drop)` releases at a scope's end in REVERSE DECLARATION order.  A collection
        // local is a view of the store that holds its elements — its `__vdb_N` backing, or
        // the `__ref_N` buffer a call delivered it through — and that store is registered by
        // its null-init at the head of the function, so its release came after every other
        // local's, whatever the order they were declared in (D-heap-21).  The store is minted
        // where the local is bound, so its place in the sweep is there.  A RECORD local
        // releases through itself, and its buffer's free is guarded by identity, so a record
        // buffer keeps the place it has.  A TUPLE local releases through its members'
        // backings — a vector member's `__vdb_N`, a record member a whole-tuple bind copied
        // into a `__ref_N` (loft#1361) — so those take its place too (loft#1588).
        let collection = matches!(function.tp(v).base(), Type::Vector(_, _) | Type::Tuple(_));
        // A fn-ref's closure record releases in the fn-ref's turn, just BEFORE it (loft#1606):
        // the record's release runs its cascade and then frees its store, where the fn-ref's
        // free alone frees the store with no cascade — so run first, it left the record's
        // cascade to read a freed record.  The fn-ref's free after it finds the store gone.
        let fn_ref = matches!(function.tp(v).base(), Type::Function(..));
        let mut records = Vec::new();
        let mut backings = function.tp(v).depend().clone();
        if let Type::Tuple(elems) = function.tp(v).base() {
            backings.extend(elems.iter().filter_map(|e| member_backing(function, e)));
        }
        for d in backings {
            let name = function.label(d);
            if fn_ref
                && name.starts_with("___clos_")
                && let Some(pos) = self.var_order.iter().position(|&x| x == d)
            {
                self.var_order.remove(pos);
                records.push(d);
            } else if (name.starts_with("__vdb_") || (collection && name.starts_with("__ref_")))
                && let Some(pos) = self.var_order.iter().position(|&x| x == d)
                && !self.held_by_a_name(v, d, function)
            {
                self.var_order.remove(pos);
                self.var_order.push(d);
            }
        }
        self.var_order.push(v);
        self.var_order.extend(records);
    }

    /// `@FR-H-Drop` — a local bound to an owned `??` (`a = f() ?? d`, `a = next(g) ?? d`)
    /// views the `??` temp, which owns the subject's store, and the stores its default arms
    /// deliver (a literal's buffer, a call default's owner, a nested `??`'s own).  All are
    /// minted where the local is bound, so they release in the local's turn — just after it,
    /// in reverse declaration order — not in the temps' creation order at the head of the
    /// function, which released `a`'s record before `b`'s.  A borrowed subject's temp
    /// (`skip_free`) owns nothing and stays.  `LOFT_NO_NCC_BINDING_TURN=1` leaves them.
    /// `@FR-H-Drop`, `@FR-G-Own` — an owned `??` subject no other variable views (the value is
    /// read inline: formatted, passed, a field read off it) is the STATEMENT's, as an inline
    /// call's lift is: its record dies with the statement that read it.  Registered at the
    /// function's head, the temp held it to the frame's end, after the hooks of every local
    /// declared before it.  So the head registration is forgotten and the block's
    /// own bind is the temp's first, in the `??` block's scope; the block's result borrows it,
    /// so the value-block hoist hands it to the enclosing scope, exactly as it does a lift.
    /// Each default's holder (`?? mk(5)`'s buffer) goes with it, so its first bind in the arm
    /// takes a null-init there and a pass through a loop hands the callee no released store.
    /// Only a record subject qualifies (a `?? 0.0` temp owns no store).  A `??` a
    /// binding receives (`ncc_bound`: through `if` arms and a chain's inner `??`, which the
    /// local's deps do not name) stays at the head with its holders, where the releases know
    /// the local and `ncc_in_binding_turn` orders them.  `LOFT_NO_NCC_STATEMENT_SCOPE=1` keeps
    /// the head's for every `??`.
    fn ncc_statement_scope(&mut self, bl: &crate::data::Block, function: &Function) {
        if bl.name != "ncc"
            || self.scope < 1
            || crate::env_once!(std::env::var_os("LOFT_NO_NCC_STATEMENT_SCOPE").is_some())
        {
            return;
        }
        let Some(Value::Set(t0, _)) = bl.operators.first().map(Value::unspan) else {
            return;
        };
        let t = *self.var_mapping.get(t0).unwrap_or(t0);
        // `@FR-H-Drop`, loft#2743 — a `??` a local's first bind in a nested block receives is
        // that local's: its temps and holders take the same path, so they land in the local's
        // scope and release at its end, in its turn.  Any other binding keeps the head's.
        let owner = match self.ncc_bound.get(t0) {
            None => None,
            Some(Some(v))
                if !crate::env_once!(std::env::var_os("LOFT_NO_NCC_BOUND_SCOPE").is_some()) =>
            {
                Some(*v)
            }
            Some(_) => return,
        };
        if !function.label(t).starts_with("__ncc_")
            || !matches!(function.tp(t).base(), Type::Reference(_, _))
            || function.is_skip_free(t)
            || (0..function.count())
                .any(|u| u != t && Some(u) != owner && function.tp(u).depend().contains(&t))
        {
            return;
        }
        // A holder is a compiler temp the `??` minted for its default; a default that is a
        // program local (`?? d`) is that local's, with its own scope; and one a stored reference
        // names keeps the scope `scopes::keep_answers` gave it (`@FR-H-RefHome`).
        let holders = Self::ncc_fallback_holders(bl).into_iter().filter(|h| {
            function.label(*h).starts_with("__")
                && !function.is_skip_free(*h)
                && !function.is_ref_home(*h)
        });
        // `@FR-H-Drop`'s read clause: inside a `read` block (one full expression, which the read
        // scope makes around a statement that reads such a `??`) the record dies at that block's
        // end, after the call that reads it — not at the end of a format string's block or of
        // another value block between.  `LOFT_NO_READ_SCOPE=1` makes no such block.
        let home = self.read_blocks.last().copied().unwrap_or(self.scope);
        let subject = t;
        for t in std::iter::once(subject).chain(holders) {
            if t != subject && reader_keeps_holder() {
                self.ncc_holder_of.insert(t, subject);
            }
            self.var_scope.remove(&t);
            self.var_order.retain(|x| *x != t);
            self.ncc_lifts.push(t);
            self.ncc_home.insert(t, home);
        }
    }

    /// The temps of the `??` blocks `val` answers with: through `if` arms, a block's tail, and
    /// each `??`'s own arms (a chain's inner `??` is the outer's answer, even where the outer's
    /// subject is a borrowed local with no temp of its own).
    fn bound_ncc_temps(data: &Data, val: &Value, out: &mut Vec<u16>) {
        match val.unspan() {
            Value::If(_, t, f) => {
                Self::bound_ncc_temps(data, t, out);
                Self::bound_ncc_temps(data, f, out);
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last() {
                    Self::bound_ncc_temps(data, last, out);
                }
            }
            Value::Block(b) => {
                if b.name == "ncc"
                    && let Some(Value::Set(t, _)) = b.operators.first().map(Value::unspan)
                {
                    out.push(*t);
                }
                if let Some(last) = b.operators.last() {
                    Self::bound_ncc_temps(data, last, out);
                }
            }
            // `@FR-B-Scope` — a field of a `??` (`o = (f() ?? d).r`) lies in the store its temp or
            // its default's holder keeps, so the binding receives that `??` as a whole value's
            // does.  Read off the local's borrows instead, a later bind of the same local took
            // the holder from the list, and the holder died with its branch (loft#3276).
            Value::Call(op, args) if crate::use_analysis::is_projection_op(data, *op) => {
                if let Some(base) = args.first() {
                    Self::bound_ncc_temps(data, base, out);
                }
            }
            _ => {}
        }
    }

    /// `@FR-H-Drop` — a REBIND's `??` owners take the local's place in the sweep: just before
    /// it, where it was declared, so they release in its turn, not in the temps' creation order
    /// at the head (loft#2743).  Only the `??`'s compiler temps in the local's own scope: a
    /// default that is a program local (`c = f() ?? c`) keeps its own place, and moved, it was
    /// dropped from the sweep with its temp (a leak per run in `L-CapHeap/1085b`).
    /// `LOFT_NO_NCC_REBIND_TURN=1` leaves every rebind's.
    fn ncc_in_rebind_turn(&mut self, v: u16, owners: &[u16]) {
        if crate::env_once!(std::env::var_os("LOFT_NO_NCC_REBIND_TURN").is_some()) {
            return;
        }
        let home = self.var_scope.get(&v).copied();
        let owners: Vec<u16> = owners
            .iter()
            .copied()
            .filter(|o| self.var_order.contains(o) && self.var_scope.get(o).copied() == home)
            .collect();
        if owners.is_empty() || home.is_none() || !self.var_order.contains(&v) {
            return;
        }
        self.var_order.retain(|x| !owners.contains(x));
        if let Some(pos) = self.var_order.iter().position(|x| *x == v) {
            self.var_order
                .splice(pos..pos, owners.iter().rev().copied());
        }
    }

    pub(super) fn ncc_in_binding_turn(
        &mut self,
        v: u16,
        value: &Value,
        function: &Function,
        first: bool,
    ) {
        fn turn(bl: &crate::data::Block, function: &Function, out: &mut Vec<u16>) {
            let Some(Value::Set(t, _)) = bl.operators.first().map(Value::unspan) else {
                return;
            };
            if function.is_skip_free(*t) {
                return;
            }
            out.push(*t);
            // A holder is a compiler temp the `??` minted for its default; a default that is a
            // program local (`?? d`, `c = f() ?? c`) is that local's, with its own turn.
            out.extend(
                Scopes::ncc_fallback_holders(bl)
                    .into_iter()
                    .filter(|h| function.label(*h).starts_with("__") && !function.is_skip_free(*h)),
            );
            let mut arms = Vec::new();
            if let Some(last) = bl.operators.last() {
                Scopes::ncc_tail_arms(last, &mut arms);
            }
            for a in arms {
                if let Value::Block(inner) = a.unspan()
                    && inner.name == "ncc"
                {
                    turn(inner, function, out);
                }
            }
        }
        if crate::env_once!(std::env::var_os("LOFT_NO_NCC_BINDING_TURN").is_some()) {
            return;
        }
        // The `??` blocks the local receives: the value itself, or through `if` arms and block
        // tails (`y = if c { f() ?? d } else { e }`, loft#2743).
        fn tails<'a>(val: &'a Value, out: &mut Vec<&'a crate::data::Block>) {
            match val.unspan() {
                Value::Block(b) if b.name == "ncc" => out.push(b),
                Value::Block(b) => {
                    if let Some(last) = b.operators.last() {
                        tails(last, out);
                    }
                }
                Value::If(_, t, f) => {
                    tails(t, out);
                    tails(f, out);
                }
                Value::Insert(ops) => {
                    if let Some(last) = ops.last() {
                        tails(last, out);
                    }
                }
                _ => {}
            }
        }
        let mut blocks = Vec::new();
        tails(value, &mut blocks);
        let mut owners = Vec::new();
        for bl in &blocks {
            turn(bl, function, &mut owners);
        }
        if !first {
            self.ncc_in_rebind_turn(v, &owners);
            return;
        }
        if owners.is_empty() || self.var_order.last() != Some(&v) {
            return;
        }
        self.var_order.pop();
        // Pushed in reverse, so the sweep (which walks `var_order` backwards) releases the
        // subject's temp first, then each default's holder.
        for o in owners.iter().rev() {
            if let Some(pos) = self.var_order.iter().position(|x| x == o) {
                self.var_order.remove(pos);
                self.var_order.push(*o);
            }
        }
        self.var_order.push(v);
    }

    #[must_use]
    pub(super) fn variables(&self, to_scope: u16) -> Vec<u16> {
        let mut scopes = HashSet::default();
        let mut sc = self.scope;
        let mut scope_pos = self.stack.len();
        loop {
            if sc == 0 {
                // never return function arguments
                break;
            }
            scopes.insert(sc);
            if sc == to_scope {
                break;
            }
            if scope_pos == 0 {
                break;
            }
            scope_pos -= 1;
            sc = self.stack[scope_pos];
        }
        // Iterate var_order in reverse (most-recently-inserted first) so that
        // OpFreeRef/OpFreeText are emitted in reverse-allocation order, satisfying
        // the LIFO invariant enforced by database::free().
        let mut res = Vec::new();
        for &v_nr in self.var_order.iter().rev() {
            if let Some(sc) = self.var_scope.get(&v_nr)
                && scopes.contains(sc)
                && !self.binding_now.contains(&v_nr)
            {
                res.push(v_nr);
            }
        }
        res
    }

    /// A `__lift_N` that OWNS a vector store for the function's whole life — a per-site
    /// buffer like the parser's `__vdb_N`: allocated by its function-entry `Set(tmp, Null)`
    /// (an owned vector's null-init allocates), refilled IN PLACE by the arm that reaches it,
    /// and freed once at function exit.  Homed at the function's root scope for exactly that
    /// reason: freed per iteration, it would be refilled dead.
    /// The buffer materialised view `v` is copied into: the one made before the scan
    /// (`Scopes::materialise_buffers`), or a new one where that pass made none.
    pub(super) fn materialise_buffer(&mut self, function: &mut Function, tp: &Type, v: u16) -> u16 {
        if let Some(&buffer) = self.materialise_buffers.get(&v) {
            return buffer;
        }
        self.new_buffer_var(function, tp)
    }

    pub(super) fn new_buffer_var(&mut self, function: &mut Function, tp: &Type) -> u16 {
        self.lift_counter += 1;
        let name = format!("__lift_{}", self.lift_counter);
        let tmp = function.add_temp_var(&name, tp);
        let root = self.stack.get(1).copied().unwrap_or(self.scope);
        self.lift_decl_depth.insert(tmp, 0);
        self.var_scope.insert(tmp, root);
        self.var_order.push(tmp);
        self.lift_vars.push(tmp);
        tmp
    }

    /// Create a `__lift_N` temporary that OWNS an inline call result, so
    /// `get_free_vars` emits its `OpFreeRef` at scope exit.  Registers the
    /// var in the current scope and in `lift_vars` (which drives the
    /// function-entry `Set(v, Null)` slot reservation).  The caller emits
    /// the `Set(tmp, call)` itself — as an arg preamble (`scan_args`) or as
    /// the statement replacing a `Drop` (#490).
    /// The `__ref_N` / `__rref_N` buffers a call hands to a loft-defined callee, paired with
    /// the variable `v` its result is bound to — the identity-guarded frees `get_free_vars`
    /// emits (`OpFreeRefIfDistinct`) where the two may alias at run time.  One home for the
    /// named bind (`scan_set`) and the lifted one (`lift_set`): the pairing is a property of
    /// the call and its destination, not of how the destination was spelled.
    pub(super) fn pair_call_buffers(
        &mut self,
        v: u16,
        unspanned_value: &Value,
        function: &Function,
        bind: BindShape,
    ) {
        let BindShape {
            adopts,
            publishes_through_ref,
            vector_shaped,
        } = bind;
        let adopts_fresh_store = adopts == Adopts::Fresh;
        let adopts_minted = adopts == Adopts::Minted;
        if (adopts_fresh_store || adopts_minted || publishes_through_ref || vector_shaped)
            && let Value::Call(_, args) = unspanned_value
        {
            for arg in args {
                let arg_var = match arg.unspan() {
                    Value::Var(av) => Some(*av),
                    Value::Set(av, _) => Some(*av),
                    _ => None,
                };
                if let Some(av) = arg_var {
                    let n = function.label(av);
                    if n.starts_with("__ref_") || n.starts_with("__rref_") {
                        // `av`'s scope is inherited from the enclosing
                        // assignment: `self.scope`.  `v`'s scope was
                        // just written above.  Only pair when the
                        // witness `v` lives AT LEAST as long as
                        // `av` — i.e. `var_scope[v] <= var_scope[av]`.
                        // Otherwise, when codegen lowers the function
                        // to Rust, the witness's `let` falls out of
                        // its block scope before `av`'s OpFreeRef
                        // fires, and the emitted `var_f.store_nr`
                        // references a dead name (e.g. `f = file(…,
                        // __ref_1)` inside a nested `{}` block).
                        //
                        // loft#759 — a PARAMETER has no such block to fall
                        // out of: its `let` is the function signature, so
                        // it outlives every local including `av`, on both
                        // backends.  Its `var_scope` entry is written when
                        // the body first assigns it, which for a set inside
                        // an `if` reads as INNER-scoped and would route a
                        // valid witness into the inner-scoped-witness branch below.
                        let av_scope = self.var_scope.get(&av).copied().unwrap_or(u16::MAX);
                        // An inline `??` subject is bound inside its block but lives as the
                        // statement's (`ncc_statement_scope`): paired as that statement's local.
                        let v_scope = self
                            .ncc_home
                            .get(&v)
                            .or_else(|| self.var_scope.get(&v))
                            .copied()
                            .unwrap_or(u16::MAX);
                        // A buffer is never its own witness.  The pairing exists to
                        // skip the buffer's free when ANOTHER variable adopted its
                        // store; `__ref_N = f(__ref_N)` has no other variable, and
                        // the guard then compares the store with itself and never
                        // frees at all — the buffer's own store leaks (loft#1013,
                        // where capturing the call's answer into the buffer it was
                        // handed is what gives the value an owner).
                        if av == v {
                            continue;
                        }
                        if adopts_minted && !adopts_fresh_store {
                            self.minted_pairs.insert(av);
                        }
                        // A vector admitted here ONLY by the alias case below
                        // (`!adopts_fresh_store`, no `&`) takes the inner-slot branch
                        // and nothing else.  Making the BUFFER's own free conditional
                        // on the slot is the opposite trade and is wrong for it: the
                        // slot may have no free of its own, and then neither store is
                        // released.  Measured — widening both branches leaked across
                        // sixteen suites.
                        let vector_alias_only =
                            vector_shaped && !adopts_fresh_store && !publishes_through_ref;
                        if !vector_alias_only
                            && ((publishes_through_ref && function.is_argument(v))
                                || (v_scope <= av_scope && v_scope != u16::MAX))
                        {
                            self.paired_witness.entry(av).or_insert(v);
                        } else if v_scope != u16::MAX && av_scope != u16::MAX && v_scope > av_scope
                        {
                            // Witness `v` is INNER-scoped (e.g.
                            // a loop body) while the `__ref_N` buffer `av`
                            // is OUTER (function).  The buffer is reserved
                            // once but `v` (which adopts the buffer's
                            // store) is freed every iteration; that frees
                            // the buffer's store, which `find_free_slot`
                            // then recycles to a callee temp next
                            // iteration — two OpDatabase targets collide on
                            // one record (self-referential keyed insert →
                            // SIGSEGV).  Make `v`'s per-iteration free
                            // conditional on NOT aliasing the buffer:
                            // adoption → skip (store stays reserved, freed
                            // once by the buffer's function-exit OpFreeRef);
                            // fresh-store → real free.  Scope-safe for
                            // native because `av` (outer) outlives `v`.
                            let buffers = self.witness_buffer.entry(v).or_default();
                            if !buffers.contains(&av) {
                                buffers.push(av);
                            }
                        }
                    }
                }
            }
        }
    }

    /// `Set(tmp, call)` for a `__lift_N` temp — the bind of a call result the argument
    /// scan LIFTED out of its call (`use(mk(n), …)`).
    ///
    /// The temp is null-initialised in the function prologue (`lift_vars`), so its one bind
    /// here read as a REBIND, and a rebind of a record from a callee whose return carries its
    /// buffer's dep copies where a first bind adopts (`@FR-O-Move`): `pa_text(pa_decode(f),
    /// "op")` deep-copied the decoded tree into a store minted for the copy and freed the
    /// callee's, while `d = pa_decode(f); pa_text(d, "op")` took the callee's store as it
    /// was — 14 % of `check_request`'s profile in one `OpCopyRecord`.  The bind after the
    /// prologue's null-init is the temp's first on every path (`deferred_first_bind`, the
    /// fact @PLN164 B1 records for a local behind an `if` pre-init), and the buffer is paired
    /// for the identity-guarded free exactly as the named bind's is (`pair_call_buffers`).
    ///
    /// Only the callee shape that COPIED changes: a fresh (dep-empty) return already adopted
    /// at the rebind, a borrowed view is never lifted, and a temp `mark_lift_handoff` moved
    /// into its callee keeps the ownership the move relies on — the temp still owns one store
    /// exclusively, the callee's mint instead of a copy of it.
    pub(super) fn lift_set(
        &mut self,
        tmp: u16,
        value: Value,
        function: &mut Function,
        data: &Data,
    ) -> Value {
        let unspanned = value.unspan();
        // A leaf names its store where the lift ends only if nothing rebinds it in between:
        // it is assigned once in the function, or every write of it is inside this value but
        // the null slot reservation the function's prologue makes before any statement runs.
        let body = &data.body(self.d_nr).code;
        let leaves = lift_store_leaves(unspanned, data, &HashMap::default()).filter(|ls| {
            ls.iter().all(|&x| {
                !self.multi_assigned.contains(&x)
                    || writes_of(unspanned, x, data)
                        == writes_of(body, x, data) - prologue_reservations(body, x)
            })
        });
        self.lift_store_leaves.insert(tmp, leaves);
        // `@FR-H-FreeTwice`, `@FR-O-Witness` — a lifted `??` join holds the subject's store on
        // one path and its fallback's on the other.  The fallback's holder owns that store with
        // a free of its own: a literal's accumulator (`h() ?? []`, `__kvb_N`, freed at exit), a
        // literal's work reference (`next(it) ?? P {…}`, `__ref_p2_N`), a local (`?? d`), an
        // inner lift (`?? mk()`).  So the lift frees only where it holds another store: the
        // holder is its join witness.  Freed plainly, the lift released the fallback's store
        // and the holder's own free released it again (a generator's `next` in a format string,
        // an argument or a field read).  `LOFT_NO_NCC_LITERAL_WITNESS=1` frees the lift plainly.
        if let Value::Block(bl) = unspanned
            && bl.name == "ncc"
            && !self.lift_join_witness.contains_key(&tmp)
            && !crate::env_once!(std::env::var_os("LOFT_NO_NCC_LITERAL_WITNESS").is_some())
            && let [holder] = Self::ncc_fallback_holders(bl)[..]
        {
            self.lift_join_witness.insert(tmp, holder);
        }
        if let Value::Call(fn_nr, _) = unspanned
            && (*fn_nr as usize) < data.definitions.len()
            && data.loft_defined(*fn_nr)
            && !data.def(*fn_nr).return_adopts_fresh_store()
            && crate::use_analysis::adopts_minted_at_bind(data, self.d_nr, function, tmp, unspanned)
        {
            function.mark_deferred_first_bind(tmp);
            // A temp a copy CONSUMES (`keep += [mk(i)]`: the element copy's source-free bit
            // releases the temp's store, `mark_lift_handoff`) has no free of its own to guard,
            // so the buffer is not paired: pairing it in a loop enrolls it in the record-buffer
            // pool (`reuse_record_buffers` reads `witness_buffer`), and the consuming copy then
            // released the pooled store every turn — `164-forward-tuple`'s q6 read a freed
            // record on both backends.  Unpaired, the buffer stays null and the callee mints
            // per call, which the copy releases: the shape the named form has had all along.
            if self.drop_transferred.contains(&tmp) || self.free_transferred.contains(&tmp) {
                return v_set(tmp, value);
            }
            self.pair_call_buffers(
                tmp,
                unspanned,
                function,
                BindShape {
                    adopts: Adopts::Minted,
                    publishes_through_ref: false,
                    vector_shaped: false,
                },
            );
        }
        v_set(tmp, value)
    }

    pub(super) fn new_lift_var(&mut self, function: &mut Function, tp: &Type) -> u16 {
        let tmp = self.alloc_lift_var(function, tp);
        self.attach_pending_join_witness(tmp);
        self.lift_decl_depth.insert(tmp, self.loops.len());
        self.var_scope.insert(tmp, self.scope);
        tmp
    }

    /// A `__lift_N` temp: null-initialised in the prologue (`lift_vars`) and in the sweep's
    /// order (`var_order`).  The caller homes it (`var_scope`, `lift_decl_depth`).
    pub(super) fn alloc_lift_var(&mut self, function: &mut Function, tp: &Type) -> u16 {
        self.lift_counter += 1;
        let name = format!("__lift_{}", self.lift_counter);
        let tmp = function.add_temp_var(&name, tp);
        function.mark_inline_ref(tmp);
        self.var_order.push(tmp);
        self.lift_vars.push(tmp);
        tmp
    }

    /// The join witness a pending join hands the lift it binds (`pending_join_witness`).
    pub(super) fn attach_pending_join_witness(&mut self, tmp: u16) {
        let witness = self.pending_join_witness.replace(u16::MAX);
        let extra = self.pending_extra_witnesses.take();
        if witness != u16::MAX {
            self.lift_join_witness.insert(tmp, witness);
            if !extra.is_empty() {
                self.lift_extra_witnesses.insert(tmp, extra);
            }
        }
    }

    /// loft#722 — the variables a block's RESULT may point INTO.
    ///
    /// `OpGetField` / `OpGetVector` / `OpGetEnum` read into their first argument's
    /// record, so a chain of them still points at the variable the chain starts
    /// from — the same "walk the getters to the root" fact a `match` subject
    /// needs. A chain rooted in a CALL produces a value of its own and
    /// roots nothing.
    ///
    /// The result of a `??` block is a variable assigned EARLIER in the block
    /// (`__ncc_N = OpGetVectorNullable(OpGetField(tmp, …))`), so a var is resolved
    /// through its in-block assignment before being reported.  Assigned a branch, it may point
    /// into what any arm delivers (`__ncc_N = if … { __lift_N = e; __lift_N } else { null }`).
    fn result_borrow_roots(ops: &[Value], keyed: bool, data: &Data) -> HashSet<u16> {
        // var -> what its assignment points into, for Sets seen in this block.
        let mut from: HashMap<u16, Vec<u16>> = HashMap::default();
        for op in ops {
            if let Value::Set(v, rhs) = op.unspan() {
                let mut tails = Vec::new();
                super::witness::value_tails(rhs, &mut tails);
                let into: Vec<u16> = tails
                    .into_iter()
                    .flat_map(|t| {
                        let answered = if keyed {
                            Self::keyed_arguments_answered(t, data)
                        } else {
                            Vec::new()
                        };
                        answered.into_iter().chain(Self::borrow_root(t, data))
                    })
                    .collect();
                if !into.is_empty() {
                    from.insert(*v, into);
                }
            }
        }
        // The result is the last op that is not a scope-exit release — a free, or the guarded
        // drop hook before it (`@FR-H-Drop`; read as the result, one hoisted temp's hook hid the
        // result and the temps it borrows stayed behind); take every var it could
        // evaluate to (both arms of an `if`, etc.).
        let Some(result) = ops.iter().rev().find(|o| {
            scope_free_op_var(o, data).is_none()
                && super::drops::scope_hook_var(o, data).is_none()
                && !super::insert_free::is_emptying(o, data)
        }) else {
            return HashSet::default();
        };
        // A FREE inside the result is no borrow of what it frees: an early `return`'s own
        // scope-exit `OpFreeRef(__lift_1)` sits inside the block's last operator, and read as a
        // root it hoisted the lift and dropped that very free — the record the lift held leaked
        // once per call (loft#2382).  So the walk does not descend into a free.
        fn visit<'a>(n: &'a Value, data: &Data, f: &mut impl FnMut(&'a Value)) {
            let n = n.unspan();
            if scope_free_op_var(n, data).is_some() {
                return;
            }
            f(n);
            n.for_each_child(&mut |c| visit(c, data, f));
        }
        let mut roots = HashSet::default();
        visit(result, data, &mut |n| {
            if let Some(r) = Self::borrow_root(n, data) {
                // Follow the in-block assignments; a root met before is not followed again, so
                // a cycle cannot spin.
                let mut pending = vec![r];
                while let Some(cur) = pending.pop() {
                    if roots.insert(cur)
                        && let Some(next) = from.get(&cur)
                    {
                        pending.extend(next);
                    }
                }
            }
        });
        roots
    }

    /// The variables a call may answer as its own keyed collection (`w = same(__lift_1)`, `same`
    /// returning its argument): `w` then IS that argument's collection, and the block's exit
    /// released the lift under its reader (`@FR-H-FreeAll`: a release follows the last read).
    /// Through a function value every variable argument may be the one.
    /// `LOFT_NO_KEYED_ARGUMENT_HOIST=1` leaves the lift to the block.
    fn keyed_arguments_answered(val: &Value, data: &Data) -> Vec<u16> {
        let named = |a: &Value| match a.unspan() {
            Value::Var(v) => Some(*v),
            _ => None,
        };
        match val.unspan() {
            Value::Call(d, args)
                if data.loft_defined(*d)
                    && crate::parser::vectors::is_keyed(data.def(*d).returned().base())
                    && data.def(*d).returns_borrowed_view() =>
            {
                let deps = data.def(*d).returned().depend();
                deps.iter()
                    .filter_map(|&i| args.get(usize::from(i)).and_then(named))
                    .collect()
            }
            Value::CallRef(_, args) => args.iter().filter_map(named).collect(),
            _ => Vec::new(),
        }
    }

    /// The variable a value points INTO, following getter chains; `None` when it
    /// produces a value of its own.
    fn borrow_root(val: &Value, data: &Data) -> Option<u16> {
        match val.unspan() {
            Value::Var(v) => Some(*v),
            // loft#722 — a getter roots the chain only when it RETURNS A BORROW, and
            // the stdlib declaration already says which do: `OpGetField(v1, fld) ->
            // reference[v1]` and `OpGetVector(r, …) -> reference[r]` name the argument
            // they read into, while `OpGetInt(v1, fld) -> integer` names nothing
            // because it copies a scalar out.  Read that declared dep instead of the
            // `OpGet` name prefix: the prefix is a proxy, and it was too wide.
            //
            // `run() -> integer { make2().n }` lowers to `OpGetInt(__lift_1, 0)`, whose
            // result is an integer that cannot point into the temp. Treating it as a
            // borrow hoisted `__lift_1` to the enclosing scope and dropped its
            // block-exit free, so the call's store was never freed — one leaked record
            // per inline struct-returning call, on both backends.
            //
            // Every borrowing getter names its FIRST argument, so the walk itself is
            // unchanged; only which calls enter it.
            Value::Call(d, args)
                if data.def(*d).name().starts_with("OpGet")
                    && matches!(
                        data.def(*d).returned.base(),
                        Type::Reference(_, _)
                            | Type::Vector(_, _)
                            | Type::Text(_)
                            | Type::Enum(_, true, _)
                            | Type::Sorted(_, _, _)
                            | Type::Hash(_, _, _)
                            | Type::Index(_, _, _)
                    ) =>
            {
                args.first().and_then(|a| Self::borrow_root(a, data))
            }
            _ => None,
        }
    }
}

/// `LOFT_NO_READ_HOLDER=1` ends what a subscript reads from with the block that checks the element,
/// ahead of the read behind it (loft#3775).
pub(super) fn reader_keeps_holder() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_READ_HOLDER").is_some())
}

/// Drop the block-exit frees of `hoisted` from a value block's operators — at its own level and
/// down the chain of TAIL blocks: `insert_free` places an enclosing scope's frees into the
/// block that is that scope's value, so a lift hoisted twice (out of a block, then out of the
/// block whose value it is) had its first free planted inside the inner block ahead of the read
/// that still needed it, beside the one the outer scope then emitted (`@FR-O-Detach`).  Only the tail chain: a block elsewhere in the list is a statement whose
/// frees belong to its own scope.
fn drop_tail_frees(ops: &mut Vec<Value>, hoisted: &[u16], data: &Data) {
    // The hoist hands the whole release to the outer scope: the free, and the drop hook's
    // guarded call before it (`@FR-H-Drop`: once, at the structure's death).  Left behind, the
    // hook ran at the block's exit and again at the outer scope's.
    // `LOFT_NO_HOIST_DROP_HOOK=1` leaves the hook in the block.
    let hooks = !crate::env_once!(std::env::var_os("LOFT_NO_HOIST_DROP_HOOK").is_some());
    ops.retain(|op| {
        scope_free_op_var(op, data).is_none_or(|v| !hoisted.contains(&v))
            && !(hooks
                && super::drops::scope_hook_var(op, data).is_some_and(|v| hoisted.contains(&v)))
    });
    let tail = ops.iter_mut().rev().find(|o| {
        scope_free_op_var(o, data).is_none()
            && super::drops::scope_hook_var(o, data).is_none()
            && !super::insert_free::is_emptying(o, data)
    });
    if let Some(Value::Block(bl)) = tail {
        drop_tail_frees(&mut bl.operators, hoisted, data);
    }
}

/// The discharge temps (`{#ncr _ncr_N = f(…); <check>; _ncr_N }`) the arms of the `if` that `v`
/// ends in hand out, each with the value it is bound to.  Empty where `v` ends in no `if`: a
/// discharge bound by itself has no arm.
fn arm_discharges<'v>(v: &'v Value, in_arm: bool, out: &mut Vec<(u16, &'v Value)>) {
    match v.unspan() {
        Value::Block(bl) if bl.name == "ncr" => {
            if in_arm && let Some(Value::Set(t, value)) = bl.operators.first().map(Value::unspan) {
                out.push((*t, value));
            }
        }
        Value::Block(bl) if !matches!(bl.result.base(), Type::Void | Type::Never) => {
            if let Some(last) = bl.operators.last() {
                arm_discharges(last, in_arm, out);
            }
        }
        Value::If(_, t, f) => {
            arm_discharges(t, true, out);
            arm_discharges(f, true, out);
        }
        _ => {}
    }
}

/// The local a value expression ends in, looked for through trailing value blocks: `v`, or the
/// last operator of a non-void block, recursively.  `None` for any other tail — a call, a
/// literal, a branch — whose value is no local the block could leave unreleased.
/// Every local a value tail hands out: [`tail_var_through_blocks`] through both arms of an
/// `if` as well.  An arm that is not a local — a literal, a leaving `return`, a call — adds
/// nothing: what it delivers is not a local this block owns.
pub(super) fn tail_vars_through_arms(v: &Value, out: &mut Vec<u16>) {
    match v.unspan() {
        Value::Var(x) => {
            if !out.contains(x) {
                out.push(*x);
            }
        }
        Value::Block(bl) if !matches!(bl.result.base(), Type::Void | Type::Never) => {
            if let Some(last) = bl.operators.last() {
                tail_vars_through_arms(last, out);
            }
        }
        Value::If(_, t, f) => {
            tail_vars_through_arms(t, out);
            tail_vars_through_arms(f, out);
        }
        _ => {}
    }
}

fn tail_var_through_blocks(v: &Value) -> Option<u16> {
    match v.unspan() {
        Value::Var(x) => Some(*x),
        Value::Block(bl) if !matches!(bl.result.base(), Type::Void | Type::Never) => {
            bl.operators.last().and_then(tail_var_through_blocks)
        }
        _ => None,
    }
}

/// The variables whose STORE each leaf of a lift's value is, for `get_free_vars`' guarded lift
/// free: a variable names its own; a projection its container's (`projection_container_var`,
/// which reads only same-store ops); a variable assigned once in an enclosing block of the
/// value (a `??` subject temp) what its assignment names.  A choice answers each arm; a block
/// its tail, skipping the scratch releases a `match` leaves after it.  `None` for any other
/// leaf — a null, a call, a literal: a store the lift may hold alone.
pub(super) fn lift_store_leaves(
    n: &Value,
    data: &Data,
    local: &HashMap<u16, &Value>,
) -> Option<Vec<u16>> {
    match n.unspan() {
        Value::If(_, a, b) => {
            let mut out = lift_store_leaves(a, data, local)?;
            out.extend(lift_store_leaves(b, data, local)?);
            Some(out)
        }
        Value::Block(bl) => {
            let mut inner = local.clone();
            let mut twice: HashSet<u16> = HashSet::default();
            for op in &bl.operators {
                if let Value::Set(x, rhs) = op.unspan()
                    && inner.insert(*x, rhs).is_some()
                {
                    twice.insert(*x);
                }
            }
            for x in twice {
                inner.remove(&x);
            }
            let tail = bl.operators.iter().rev().find(|op| {
                !matches!(op.unspan(), Value::Line(_))
                    && !matches!(op.unspan(), Value::Call(d, _)
                        if matches!(data.def(*d).name(), "OpFreeText" | "OpFreeRef" | "OpFreeRefIfDistinct"))
            })?;
            lift_store_leaves(tail, data, &inner)
        }
        Value::Var(x) => match local.get(x) {
            Some(rhs) if !matches!(rhs.unspan(), Value::Null) => {
                lift_store_leaves(rhs, data, local)
            }
            _ => Some(vec![*x]),
        },
        Value::Call(..) => {
            let r = crate::use_analysis::projection_container_var(data, n)?;
            match local.get(&r) {
                Some(rhs) => lift_store_leaves(rhs, data, local),
                None => Some(vec![r]),
            }
        }
        _ => None,
    }
}

/// The null `Set`s of `x` in the leading run of null `Set`s that opens a function body: the
/// slot reservations, which run before any statement does.
fn prologue_reservations(body: &Value, x: u16) -> usize {
    let Value::Block(bl) = body.unspan() else {
        return 0;
    };
    bl.operators
        .iter()
        .take_while(|o| match o.unspan() {
            Value::Set(_, r) => matches!(r.unspan(), Value::Null),
            Value::Line(_) => true,
            _ => false,
        })
        .filter(|o| matches!(o.unspan(), Value::Set(y, _) if *y == x))
        .count()
}

/// How many times `node` writes variable `x`: a `Set` of it, or a store minted into its slot
/// (`OpDatabase(x, …)`).
fn writes_of(node: &Value, x: u16, data: &Data) -> usize {
    let mut n = 0;
    node.walk(&mut |m| match m {
        Value::Set(y, _) if *y == x => n += 1,
        Value::Call(d, args)
            if data.def(*d).name() == "OpDatabase"
                && args
                    .first()
                    .is_some_and(|a| matches!(a.unspan(), Value::Var(y) if *y == x)) =>
        {
            n += 1;
        }
        _ => {}
    });
    n
}
