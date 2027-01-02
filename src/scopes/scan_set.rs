// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! One ASSIGNMENT: `scan_set` decides what a `Set` owns, borrows, releases and witnesses.

use super::alias_partition::type_holds_store;
use super::arm_lift::is_discharge_hoist;
use super::backings::{
    bind_backing_of, construction_work_ref, construction_work_refs, delivered_lift,
    delivered_work_ref, member_backing,
};
use super::buffers::{coalesce_tail_calls, tail_calls};
use super::capture_builds::adopted_work_refs;
use super::disturbance::{disturbance_site, disturbance_via, report_materialised_view};
use super::drops::drop_hook;
use super::handles::{handle_rhs_kinds, tag_handle_leaves};
use super::handoff::{copy_moves_drop_from, per_path_stops, value_moves_its_target, var_copy_owns};
use super::join_rewrite::branch_tail_vars;
use super::places::{answers_a_place, keyed_payload_view};
use super::returns::projection_root;
use super::tuple_members::{
    MemberFacts, branch_tuple_call_mints, tuple_call_mints, tuple_owned_elem_frees,
};
use super::witness::{
    WitnessSet, displaces_owned_through_fresh_callee, mints_a_store_the_target_does_not_hold,
    release_witness, witness_points_at, witness_set_kind,
};
use super::{Adopts, BindShape};
use super::{Scopes, call};
use crate::data::{Data, Deps, Type, Value, v_block, v_if, v_set};
use crate::fxhash::FxHashMap as HashMap;
use crate::variables::Function;

/// Perform scope analysis on all currently known functions.
/// One scan pass for [`check`]: scan `orig_code`/`orig_vars`, prepend the
/// lift-var null-inits, apply the result to `def`, run the debug ref/leak checks,
/// and set each variable's scope.  Runs once normally; plan-57 cluster I re-runs
/// it with a non-empty `confined` map (`__vdb`/local → block scope) so a confined
/// store registers — and therefore frees — at its block exit (`put_scope`).
/// Map each fn-ref VARIABLE to the definition assigned to it.
///
/// A non-capturing lambda is stored as a bare definition number, a capturing one
/// as `FnRef(d_nr, closure)`; both forms are searched.  A variable that receives
/// two different definitions maps to `u32::MAX` (ambiguous), and a caller that
/// cannot name one definition must not lift — see `callref_owned_return`.
/// @PLN130 F2 — the container variable an element/field read ultimately reads OUT of.
///
/// One line, because the derivation is [`crate::use_analysis::projection_container_var`]'s:
/// the lowering that copies a materialised view reads the same home
/// (`bind_lowering::first_arm`), and a walk that named a container the emitter
/// cannot is a copy the compiler reports and does not make.
pub(super) fn base_container_var(value: &Value, data: &Data) -> Option<u16> {
    crate::use_analysis::projection_container_var(data, value)
}

/// The specific keyed collection's store type — what `OpReplaceKeyed` and a keyed
/// `OpNewRecord` dispatch on.  The same registration the parser's `keyed_known_type` makes,
/// which is idempotent for a type the program already uses.
/// The type of the buffer a materialised view `v` is copied into — its own collection type
/// without the deps that made it a view — or `None` for a view that needs only its deps
/// stripped (a record).  Read off the type's shape alone, so it can run before the scan
/// without minting a type (`Scopes::materialise_buffers`); the bind still decides whether
/// the copy is made.
pub(super) fn materialise_buffer_type(function: &Function, v: u16) -> Option<Type> {
    if keyed_payload_view(function, v) {
        return Some(function.tp(v).without_deps());
    }
    if let Type::Vector(inner, _) = function.tp(v).base() {
        return Some(Type::Vector(inner.clone(), Deps::none()));
    }
    None
}

pub(super) fn keyed_type_id(
    database: &mut crate::database::Stores,
    data: &Data,
    tp: &Type,
) -> Option<u16> {
    let tp = tp.peel_link();
    let content = match tp {
        Type::Sorted(td, _, _)
        | Type::Hash(td, _, _)
        | Type::Index(td, _, _)
        | Type::Radix(td, _, _)
        | Type::Trie(td, _, _) => data.def(*td).known_type(),
        _ => return None,
    };
    if content == u16::MAX {
        return None;
    }
    Some(match tp {
        Type::Sorted(_, key, _) => database.sorted(content, key),
        Type::Hash(_, key, _) => database.hash(content, key),
        Type::Index(_, key, _) => database.index(content, key),
        Type::Radix(_, key, _) => database.spatial(content, key),
        Type::Trie(_, key, _) => database.trie(content, key),
        _ => return None,
    })
}

/// The backing each VECTOR member of a tuple literal lives in, by member index — read off the
/// member's own block, whose result type names it ([`member_backing`]).  `None` where `rhs` is
/// not a tuple literal.
fn tuple_member_backings_of(rhs: &Value, function: &Function) -> Option<HashMap<u16, u16>> {
    let Value::Tuple(members) = rhs.unspan() else {
        return None;
    };
    let mut out = HashMap::default();
    for (idx, m) in members.iter().enumerate() {
        if let Value::Block(b) = m.unspan()
            && matches!(b.result.base(), Type::Vector(_, _))
            && let Some(backing) = member_backing(function, &b.result)
        {
            out.insert(idx as u16, backing);
        }
    }
    Some(out)
}

/// Is `v = value` a bind that COPIES a record into a `v` that owns it — a dep-empty `v` bound
/// to a variable whose record codegen copies at this bind (`record_copy_source`, the question
/// its copy arm asks; `@FR-B-Copy`)?  The copy is a structure this function OWNS
/// (`@FR-H-Copy-Lease`) however its SOURCE is owned — a parameter's included — so the record a
/// later rebind displaces is `v`'s own, and its hook runs then (`@FR-H-Drop`).
/// Not for a copy `@FR-H-Copy-Refuse` refuses — a droppable inside it has no `OpCopy` — which
/// only runs with that refusal switched off (`LOFT_NO_LEASE_REFUSE`): no lease was taken, so the
/// copy shares the source's resource and its release is the source owner's.
fn var_bind_copies(function: &Function, data: &Data, v: u16, value: &Value) -> bool {
    let Value::Var(src) = value.unspan() else {
        return false;
    };
    // @FR-O-Proxy asks free — the answer licenses the rebind's release of the displaced copy,
    // so it is `proxy_says_owned`, which carries the @FR-O-Override veto beside the proxy.
    // Asked of every `v = w` the scope pass meets: the tests that allocate nothing go first.
    function.tp(v).base().heap_def_nr().is_some()
        && function.proxy_says_owned(v)
        && function.record_copy_source(data, v, *src).is_some()
        && !crate::lease::copy_reach(data, function.tp(v)).refused
}

impl Scopes<'_> {
    /// Is `v = value` a copy off a PARAMETER written in a branch arm — a copy that stops `v`
    /// itself, with a per-path flag (loft#1515) to record that it ran?  Such a `v` holds a record
    /// of its own (`@FR-B-Copy`) whose release is the caller's on the path that copied and the
    /// release of `v`'s earlier record on the path that did not.  An ownership verdict read off
    /// the parameter calls the copy a view, which cannot say both, so the displaced release and
    /// the ownership memo read this copy as owned and leave the release to the flag.
    fn copy_flagged_on_target(
        &self,
        function: &Function,
        data: &Data,
        v: u16,
        value: &Value,
    ) -> bool {
        matches!(value.unspan(), Value::Var(src)
            if self.per_path_pairs.contains(&(v, *src))
                && per_path_stops(function, data, v, *src) == Some(v)
                && self.handed_off.contains_key(&v))
    }

    /// Is `v = value` a copy off a PARAMETER into a local the loft#1336 owner witness releases?
    /// The copy is a store of the local's own (`@FR-B-Copy`), so the witness names it, but its
    /// resource is the caller's (`(H-Drop)`), so the witness must not hook it.  The local's
    /// `__hoff_` flag records which of the two the witnessed record is.
    fn witnessed_copy_stops_itself(
        &self,
        function: &Function,
        data: &Data,
        v: u16,
        value: &Value,
    ) -> bool {
        self.owner_witness.contains_key(&v)
            && self.handed_off.contains_key(&v)
            && matches!(value.unspan(), Value::Var(src)
                if per_path_stops(function, data, v, *src) == Some(v))
    }

    /// `@FR-O-Witness` — what a bind of witnessed local `v` (written `ov`) does to its witness:
    /// [`witness_set_kind`] with this function's ownership oracle, computed once per function.
    fn witness_kind(
        &mut self,
        value: &Value,
        v: u16,
        ov: u16,
        function: &Function,
        data: &Data,
    ) -> WitnessSet {
        let d_nr = self.d_nr;
        let defs = self
            .fn_defs
            .get_or_insert_with(|| crate::use_analysis::function_defs(data, d_nr));
        witness_set_kind(value, v, ov, function, data, d_nr, &mut |val| {
            crate::use_analysis::ownership_of_with(data, d_nr, val, defs)
        })
    }

    /// Does a bind of witnessed local `v` hand its witness the store it delivers — a MINT, the
    /// arm of [`witness_kind`] that points the witness at the new store?
    fn witness_takes(
        &mut self,
        value: &Value,
        v: u16,
        ov: u16,
        function: &Function,
        data: &Data,
    ) -> bool {
        matches!(
            self.witness_kind(value, v, ov, function, data),
            WitnessSet::Mint | WitnessSet::MintReading
        )
    }

    /// `@FR-O-Owner`, `@FR-O-Witness` — a witnessed local that MINTS by reading a field of a
    /// call's result (`pv = mkw(i).x`) holds a view into the store the scan lifted that call
    /// into, and its witness adopts that store.  The lift then owns nothing: its scope-exit
    /// free would release the store a second time, at the end of the arm or loop body the
    /// call ran in, while the local still reads it.  The store is handed to the witness as a
    /// consuming copy hands a lift's store to its op (`free_transferred`), and the call's
    /// buffer is unpaired, so the callee mints the store the witness adopts and the buffer
    /// never enters the reuse pool, whose store the callee would refill under the witness.
    fn transfer_lift_to_witness(&mut self, set_value: &Value, data: &Data) {
        let projections = &data.op_sets().projections;
        let mut root = set_value.unspan();
        while let Value::Call(d, args) = root
            && projections.contains(d)
            && let Some(base) = args.first()
        {
            root = base.unspan();
        }
        let Value::Var(tmp) = root else {
            return;
        };
        if std::ptr::eq(root, set_value.unspan()) || !self.lift_vars.contains(tmp) {
            return;
        }
        self.free_transferred.insert(*tmp);
        self.witness_buffer.remove(tmp);
        self.paired_witness.retain(|_, w| w != tmp);
    }

    /// `@FR-B-Copy` / `@FR-O-Witness` — an OWNING record local bound more than once, handed a
    /// block whose value is another VARIABLE, takes a COPY of it, as the bare whole-value bind
    /// does: a literal built in a compiler work-ref (`t = TVoid` is `{OpDatabase(__ref_N); …;
    /// __ref_N}`), an unwrap (`tp = t!` is `{if t == null { panic }; t}`).  Aliased, the local
    /// and the variable's owner both owned the store: the local's next rebind freed it as the
    /// store it displaced, the work-ref re-made the freed slot at its next literal, and once the
    /// allocator had handed that slot to another store the re-make wiped it (the C-built
    /// self-host elaborator's `parse_block`).  A store a compiler temp holds is the temp's
    /// (`(O-Witness)`), and a local that owns its stores — a materialised view is one — cannot
    /// also view it.  Written as the whole-value bind `{…}; t = r`, which both backends copy.
    /// A local bound once keeps the alias: its exit free is guarded by store identity.
    ///
    /// A WITNESSED local — rebound from a call anywhere in the function, so its stores are its
    /// owner witness's to account for — takes the same rewrite (loft#2372).  Left aliased, the
    /// witness never claimed the block's store, and an unwrap of a block-local optional
    /// (`code = delivered!`) left the local naming the store that block's end freed.  The
    /// whole-value bind it becomes is one the witness already accounts for.  So does a local
    /// renamed onto the hidden return buffer: it is an argument by slot, and the same unwrap left
    /// the caller's buffer naming the freed store.
    fn copy_temp_held_bind(
        &self,
        ov: u16,
        v: u16,
        value: &Value,
        function: &Function,
        data: &Data,
    ) -> Option<Value> {
        self.copy_temp_held_bind_if(ov, v, value, false, function, data)
    }

    fn copy_temp_held_bind_if(
        &self,
        ov: u16,
        v: u16,
        value: &Value,
        stripped_to_owner: bool,
        function: &Function,
        data: &Data,
    ) -> Option<Value> {
        // A local renamed onto the hidden return buffer (`RetPromotion::Rename`) is an argument
        // by slot and takes the rewrite as the local it was (loft#2372); a parameter keeps the
        // caller's value.
        let return_buffer = function.is_argument(v)
            && data
                .def(self.d_nr)
                .attributes()
                .iter()
                .any(|a| a.hidden && a.name == function.name(v));
        let skip_free = !stripped_to_owner && function.is_skip_free(v);
        let has_deps = !stripped_to_owner && !function.tp(v).depend().is_empty();
        if !self.multi_assigned.contains(&ov)
            || function.is_compiler_generated(v)
            || (function.is_argument(v) && !return_buffer)
            // A witnessed local is never-free too, and takes the rewrite all the same (loft#2372).
            || (skip_free && function.owner_witness(v).is_none() && !return_buffer)
            || !matches!(
                function.tp(v),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
            // @FR-O-Proxy asks copy — an owner copies the block's variable, a view keeps it
            || has_deps
        {
            return None;
        }
        let ops = match value.unspan() {
            Value::Block(b) => &b.operators,
            Value::Insert(ops) => ops,
            _ => return None,
        };
        let (last, init) = ops.split_last()?;
        let Value::Var(r) = last.unspan() else {
            return None;
        };
        // Only a value's own statements (a work-ref's reset among them): a block that binds
        // locals keeps its scope.
        // A witnessed local and the return buffer already adopt a store a compiler temp built
        // fresh (a literal's work-ref); only a variable the program named hands them a store
        // another owner still frees (loft#2372).
        if *r == v
            || *r == ov
            || ((function.owner_witness(v).is_some() || return_buffer)
                && function.is_compiler_generated(*r))
            || init
                .iter()
                .any(|op| matches!(op.unspan(), Value::Set(x, _) if x != r))
        {
            return None;
        }
        let mut out = init.to_vec();
        out.push(crate::data::v_set(ov, Value::Var(*r)));
        Some(Value::Insert(out))
    }

    /// `@FR-H-Move` — does the store of lift `t`, which an arm of `v`'s value hands up, move into
    /// `v`?  The one answer the arm lifts ([`Scopes::lift_join_arm_tails`]) and the bind
    /// ([`Scopes::scan_set`]) read: `v` then releases it plainly, and elsewhere `v`'s frees decline
    /// where it names the lift ([`Scopes::note_lift_viewers`]).
    pub(super) fn lift_moves_into(&self, v: u16, t: u16, function: &Function, data: &Data) -> bool {
        self.owns_what_moves_in(v, function, data) && is_movable_lift(t, function, data)
    }

    /// The binding's half of [`Scopes::lift_moves_into`]: a record that no owner witness and no
    /// closure capture holds, with no hook anywhere.  A witness or a capture keeps a release of
    /// its own that a move would double, and `v`'s release runs its own type's hook, which is not
    /// the lift record's.  `LOFT_NO_LIFT_VIEW_MOVE=1` answers no.
    fn owns_what_moves_in(&self, v: u16, function: &Function, data: &Data) -> bool {
        !crate::keys::env_set("LOFT_NO_LIFT_VIEW_MOVE")
            && !self.owner_witness.contains_key(&v)
            && !function.is_captured(v)
            // @FR-O-Proxy asks free — `v` releases what moves in: a borrower or an
            // @FR-O-Override binding releases nothing, and the lift would leak.
            && function.tp(v).depend().is_empty()
            && !function.is_skip_free(v)
            && is_movable_record(function.tp(v), data)
    }

    /// `@FR-H-FreeTwice` — `v` names the store of a `__lift_N` its value handed it on some
    /// path (a hoisted arm block, or an arm the lift copied for a binding assigned elsewhere
    /// too), which the lift releases: record the lifts in `lift_viewers`, so `v`'s own frees
    /// decline where it names one, and give each lift `v`'s turn in the sweep just ahead of it —
    /// `v`'s guarded free compares with the lift while the lift still names its store, as a
    /// tuple's backings take the tuple's turn.  `keys::lift_view_guard`.
    pub(super) fn note_lift_viewers(&mut self, v: u16, lifts: &[u16]) {
        if !crate::keys::lift_view_guard() || lifts.is_empty() {
            return;
        }
        let e = self.lift_viewers.entry(v).or_default();
        for &l in lifts {
            if l != v && !e.contains(&l) {
                e.push(l);
            }
        }
        for &l in lifts {
            if l != v
                && let Some(lpos) = self.var_order.iter().position(|&x| x == l)
            {
                self.var_order.remove(lpos);
                let at = self.var_order.iter().position(|&x| x == v).unwrap_or(lpos);
                self.var_order.insert(at, l);
            }
        }
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(super) fn scan_set(
        &mut self,
        ov: u16,
        value: &Value,
        function: &mut Function,
        data: &Data,
    ) -> Value {
        assert_ne!(
            ov,
            u16::MAX,
            "Incorrect variable in {} fn {}",
            function.file,
            function.name
        );
        self.split_ended_name(ov, value, function);
        let v = *self.var_mapping.get(&ov).unwrap_or(&ov);
        // `@FR-L-CapOwn` — a closure's record local that lets go of its record: the name the closure
        // was built for holds it from here on, so nothing is displaced and nothing is released
        // (`replaced_builds::let_go_where_kept`).
        if super::replaced_builds::lets_go(ov, value, function, data) {
            return v_set(v, value.clone());
        }
        // Did THIS bind start a new binding of a name whose earlier one has ended
        // (`(B-Scope)`)?  Its split is registered by this bind.  Read by the written-out join
        // below (loft#2687).
        let split_here = v != ov && !self.var_scope.contains_key(&v);
        // `v`'s own FIRST bind, though a dependent's bind registered it already (`dep_reserved`).
        let reserved_first = self.dep_reserved.remove(&v);
        if v != ov {
            self.split_binds.entry(v).or_insert((ov, 0)).1 += 1;
        }
        if let Value::Call(d, _) = value.unspan()
            && let Some(kind) = data.def(*d).name.strip_prefix("n_parallel_queue")
        {
            let drop = data.def_nr(&format!("n_parallel_buf_drop{kind}"));
            self.par_rows.insert(v, drop);
        }
        self.par_row_bound(v, value, function, data);
        // Read before any rewrite below rescans the value as statements of its own: after that
        // the value is the buffer alone, and the copy that moved `v` is a statement before it.
        if *value != Value::Null
            && value_moves_its_target(value, function, data, &self.per_path_pairs, &[v, ov])
        {
            self.refilled_by_value.insert(v);
        }
        // A handle view given a member's handle on one arm and one of its own on another
        // (loft#1585) records which in the arm itself: after the `Set` nothing tells them apart.
        let tagged;
        let value = if self.handle_views.contains(&v)
            && let Some(&flag) = self.handed_off.get(&v)
            && handle_rhs_kinds(value, data) == (true, true)
        {
            tagged = tag_handle_leaves(value, flag, data);
            &tagged
        } else {
            value
        };
        // A scope copy of a witnessed local (`copy_variable` above) is the same binding under
        // a new id: it keeps the witness and the never-free mark, or its own Sets would go
        // back to the static frees the witness replaced.
        if v != ov
            && let Some(&w) = self.owner_witness.get(&ov)
            && !self.owner_witness.contains_key(&v)
        {
            function.set_skip_free(v);
            function.set_owner_witness(v, w);
            self.owner_witness.insert(v, w);
        }
        if let Some(copy) = self.copy_temp_held_bind(ov, v, value, function, data) {
            return self.scan(&copy, function, data);
        }
        // `@FR-B-View` — a tuple local bound ONCE from a record's unbox (`t: (S?, integer) =
        // mk()`, the declared spelling that unboxes a call's `__tuple` record): its heap
        // members are reads of the record the unbox's work-ref holds, so they borrow it, as
        // the parser's own holders of an unbox do (`Parser::unboxed_member_types`).  Left
        // owning, the scope end freed `t.0` — a DbRef into that store — and then the
        // work-ref.  A local bound more than once keeps its type: another bind may own.
        // @FR-O-Proxy asks copy — view or owner; adding the dep authorises no free.
        if !self.multi_assigned.contains(&ov)
            && !unbox_member_deps_off()
            && matches!(function.tp(v).base(), Type::Tuple(_))
            && function.tp(v).depend().is_empty()
            && let Some(w) = unbox_work_ref(value)
            && w != v
        {
            function.depend(v, w);
        }
        // `@FR-O-Complete` / `@FR-B-Copy` — a REASSIGNMENT of a heap local from a value
        // branch is lowered to the statement form, `if c { x = a } else { x = b }`, so each
        // arm's `Set` gets the lowering a single bind of that tail has: a whole variable is
        // COPIED, a projection views, a call is copied or adopted by its own arm.  Bound as
        // one value, the branch handed the local the chosen arm's STORE: `x = if c { a }
        // else { b }` on an owned `x` aliased `a` (a write through `x` reached it) and then
        // freed it as its own at scope exit.  The FIRST bind keeps its per-arm lift
        // (`lift_join_arm_tails`), whose temps the binding borrows — a binding assigned
        // elsewhere cannot borrow them (`@FR-O-Latest`), which is exactly why the
        // reassignment is written out per arm instead.
        //
        // Except a first bind of a type that owns a DROPPABLE (`formal/heap.md` (H-Move)): the
        // lift keeps each arm's release with the arm's SOURCE and makes the binding a borrow, so
        // the binding cannot hand the value on — `y = x`, `S { h: x }`, `v += [x]` and `return x`
        // each stopped a binding that released nothing while the source still did, and one
        // resource was released twice.  Written out, the binding OWNS what its arm moved into it,
        // as the author's own `if c { x = a } else { x = b }` does.  Not where an arm's source
        // outlives the loop the bind runs in: that places one name on every iteration, which
        // `@FR-H-Spent` refuses, and until that error exists the lift's keep-with-the-source is the
        // answer that releases once ([`Self::arm_source_outlives_loop`]).  Arms that hand back a compiler temp
        // (a `??` hoist, a literal's work-ref) keep the value form: the join they express is a
        // runtime fact (`Own::Join`), not a copy — except a call arm the parser gave an owner for
        // the value form, which is written out as the call itself, because that owner served the
        // join.  RECORDS only: a vector keeps the value form, which already copies the chosen arm.
        // …and the FIRST bind of a binding assigned again later is written out too, where every
        // arm hands back a WHOLE variable (each arm's `Set` then copies, and the binding owns):
        // the lift's temps released their copies at scope exit while the later bind's displaced
        // free released the one the binding names — the same store twice (`at = if c { a }
        // else { a }; at = reset(at)`).  A projection arm is not written out: it would leave the
        // binding a VIEW for its later whole-value binds too, and `x = y` would alias `y`.
        // `LOFT_NO_MULTI_FIRST_WRITES_OUT=1` keeps the lift there.
        // A binding a dependent's bind registered ahead of its own (`dep_reserved`: a `??` on
        // `t.next` reserves `t` from its temp's head null-init) is at its FIRST bind here, not
        // a reassignment: the parser typed it a VIEW of its projection arms, and written out each
        // arm bound that view where `@FR-B-Copy` owes a copy (`t = if c { h.node } else { h.alt
        // }; h.node.p.x = 50` read 50).  `LOFT_NO_RESERVED_FIRST_LIFT=1` writes it out again.
        // Where no arm is a view the bind is written out: in a loop it runs again, and bound as
        // one value the binding took a literal arm's work store, which the next pass released as
        // the displaced record and the exit released again (`@FR-H-FreeTwice`).
        let rebind = self.var_scope.contains_key(&v)
            && !(reserved_first
                && crate::keys::reserved_first_lift()
                && (some_arm_views(value, data) || reserved_lift_every_arm()));
        let writes_out = (rebind
            || (self.multi_assigned.contains(&ov)
                && !multi_first_writes_out_off()
                && every_arm_tail_is_var(value))
            || (data.type_owns_droppable_anywhere(function.tp(v))
                && !self.arm_source_outlives_loop(value, function))
            // The holder of a `??` whose store the bound local takes (`@FR-H-Move`) is the one
            // owner of what each arm makes: bound as one value, a call through a function value
            // keeps an owner of its own beside it (loft#3177).
            || function.is_join_moved(v))
            && (Self::is_value_branch(value)
                // `[for x in g() { x }]`: the block hands on a local made outside it.  Bound as one
                // value, a temp of the block held the record beside the element copied from it, and
                // the hook ran for both (`@FR-H-DropOnce`).
                || (data.type_owns_droppable_anywhere(function.tp(v))
                    && block_hands_local(value, function)))
            && !matches!(function.tp(v), Type::RefVar(_))
            // Written out, a call arm's owner block becomes `v = call`: the binding is then the
            // call's only owner.  A never-freed holder with no owner witness (a `??` over a
            // subject that views on one path and mints on another) has nothing that releases
            // for it, so the store the mint arm made had no owner (`@FR-O-Complete`); kept as a
            // value, the owner block keeps it.  A witnessed local is never-freed too, but its
            // witness releases what it mints (`@FR-O-Witness`).
            // `LOFT_NO_HOLDER_ARM_OWNERS=1` writes it out.
            && (!function.is_skip_free(v)
                || function.owner_witness(v).is_some()
                || crate::env_once!(std::env::var_os("LOFT_NO_HOLDER_ARM_OWNERS").is_some()))
            // @FR-O-Proxy asks copy — a holder that views nothing is written out as any local is; authorises no free.
            // The holder of a `!` or a `?? return` that views a place on one arm is the same: what
            // stands around its block borrows it, and nothing releases for it.
            && (!is_discharge_hoist(function, v)
                || function.tp(v).depend().is_empty()
                || crate::env_once!(std::env::var_os("LOFT_NO_HOLDER_ARM_OWNERS").is_some()))
            && matches!(
                function.tp(v).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            );
        // Recorded by the address of the value node, the node inside the code this scan was
        // handed, for `rewrite_written_out` — with every arm shape the rewrite accepts, a
        // projection arm beside an owned call included: the rescan's analyses see that
        // projection's assignment, which this scan's could not.
        //
        // A join that starts a NEW binding of an ended name (`split_here`) is not recorded:
        // the rewrite turns it into the author's per-arm spelling, where `(B-Scope)` makes each
        // arm's bind a local of that arm, and the rescan split the name inside each arm — the
        // read after the statement then found the arm's released store (loft#2687).  Left in
        // its value form, the rescan splits it at the statement, as this scan does.
        let new_binding = split_here && crate::keys::split_join_statement_scope();
        if writes_out
            && !new_binding
            && Self::sink_set_into_arms(v, ov, value, function, data, true).is_some()
        {
            self.written_out
                .push((std::ptr::from_ref(value).addr(), ov));
        }
        if writes_out
            && let Some(mut sunk) = Self::sink_set_into_arms(v, ov, value, function, data, false)
        {
            if !self.loops.is_empty() {
                super::arm_lift::release_ahead_of_null_arms(&mut sunk, ov, function, data);
            }
            // The written-out arms are copies the author could have spelled, so they get what
            // that spelling gets, BEFORE the first arm is scanned: a per-path flag for each source
            // a copy hands off (loft#1515 — minted here, because the pre-scan pass saw one
            // `Set(v, <branch>)` and no copies), and a binding whose type no longer names those
            // sources, because the first arm reads that type to decide whether it owns the record
            // it displaces.
            for src in branch_tail_vars(value) {
                // The identity arm hands nothing over, and the binding does not view itself.
                if src == v || src == ov {
                    function.make_independent(v, src);
                    continue;
                }
                let Some(stopped) = per_path_stops(function, data, v, src) else {
                    continue;
                };
                self.per_path_pairs.insert((ov, src));
                self.per_path_pairs.insert((v, src));
                if stopped == src {
                    self.mint_handoff_flag(function, src);
                    if var_copy_owns(function, data, v, src) {
                        function.make_independent(v, src);
                    }
                } else {
                    // A parameter arm stops the binding itself, so the flag is the binding's —
                    // under both of its ids, the one the pre-scan saw and the one this scan uses.
                    let flag = self.mint_handoff_flag(function, ov);
                    self.handed_off.insert(v, flag);
                }
            }
            // `@FR-B-Scope` — the new binding belongs to the STATEMENT's block, so it is
            // declared here, ahead of the written-out arms.  Left to the `if`'s own pre-init it
            // was declared at the scope that `if` runs in, which for a `match` is the value
            // block holding its subject: released at that block's end, before the read
            // (loft#2687).
            // So does a first bind whose value is a block (`[for x in g() { D { … } }]`, the element
            // of a comprehension): `LOFT_NO_BLOCK_BIND_DECLARED=1` leaves it to the block.
            let first_from_block = !self.var_scope.contains_key(&v)
                && matches!(value.unspan(), Value::Block(_))
                && !crate::env_once!(std::env::var_os("LOFT_NO_BLOCK_BIND_DECLARED").is_some());
            if new_binding || first_from_block {
                self.register_binding(v, function);
                let init = if !function.tp(v).is_optional()
                    && matches!(function.tp(v).base(), Type::Text(_))
                {
                    Value::Text(String::new())
                } else {
                    Value::Null
                };
                let scanned = self.scan(&sunk, function, data);
                return Value::Insert(vec![v_set(v, init), scanned]);
            }
            return self.scan(&sunk, function, data);
        }
        // #316 — capture BEFORE put_scope below: an ownership-transition free
        // only applies to a REassignment.
        let was_in_scope = self.var_scope.contains_key(&v);
        let lifts_in_scope: Vec<u16> = self
            .lift_viewers
            .get(&v)
            .into_iter()
            .flatten()
            .copied()
            .filter(|l| self.var_scope.contains_key(l))
            .collect();
        // Read before the retirement below clears it: a generator handle moved into a
        // container (loft#1585) is the container's, and its rebind must not free it.
        let handle_moved = self.drop_transferred.contains(&v);
        // The record this reassignment DISPLACES is released through its hook before the
        // new value lands — read here, while `owned_refs` still describes the previous
        // assignment.
        // A value that moved `v`'s own record (a self-update built apart) displaces nothing:
        // that record is in the value (`refilled_by_value`, taken here).
        let refilled = self.refilled_by_value.remove(&v);
        let displaced = if was_in_scope && *value != Value::Null && !refilled {
            let rhs_owned = matches!(self.ref_rhs_ownership(value, data), RefRhs::Owned)
                || self.copy_flagged_on_target(function, data, v, value)
                || var_bind_copies(function, data, v, value);
            self.displaced_drop(v, rhs_owned, function, data)
        } else {
            None
        };
        // An UNCONDITIONAL reassignment retires the hand-off of the record it displaces:
        // what `v` holds from here on is its own to release again.  A reassignment inside a
        // deeper scope (one arm of a branch, a loop body) is not certain to run, so the
        // hand-off stays — the leak direction, never a second release.
        //
        // Scope depth only stands in for "certain to run", and an arm lift temp is where the
        // stand-in fails: its Set IS the per-path copy its hand-off was recorded for
        // (`arm_lift_temps`, `@FR-O-Complete`), and a `??` arm is a bare `Insert` that opens
        // no scope of its own, so that Set arrives at the temp's own scope depth.
        if was_in_scope
            && *value != Value::Null
            && self.var_scope.get(&v) == Some(&self.scope)
            && !self.arm_lift_temps.contains(&v)
        {
            self.drop_transferred.remove(&v);
        }
        // A redundant re-init `Set(v, Null)` for an already-in-scope var is
        // elided (Reference/Vector/Enum/Text locals don't need re-null-ing).
        // EXCEPTION (@P302): keyed collections — `s = []` lowers to
        // `Set(s, Null)`, which on a reassignment is a genuine CLEAR (codegen
        // emits an in-place `OpDatabase`).  Eliding it left the old contents
        // intact (silent no-op) and leaked `s`'s store.  Let keyed Set-Null
        // through so codegen's keyed reassign arm clears in place.
        // And a function value (`@FR-H-FreeTwice`): the closure it held has just been released, or
        // another name releases it, so a name that keeps it would release it again.
        // `LOFT_NO_CLOSURE_RENULL=1` elides it.
        if self.var_scope.contains_key(&v)
            && *value == Value::Null
            && !crate::parser::vectors::is_keyed(function.tp(v))
            && (!matches!(function.tp(v).base(), Type::Function(..))
                || crate::env_once!(std::env::var_os("LOFT_NO_CLOSURE_RENULL").is_some()))
        {
            return Value::Insert(Vec::new());
        }
        // #316 — ownership-transition free.  When this var's latest scanned
        // assignment gave it an OWNED store and this reassignment installs a
        // BORROW, the merged static type already carries deps, so codegen's
        // dep-empty pre-Set free never fires and the owned store is orphaned
        // (`chosen = m_none(); chosen = pool[i] ?? m_none()` leaked one store
        // per call).  Emit the free here, in the IR, before the new value
        // lands.  Depth guard: only at the loop depth that owned the store —
        // inside a deeper loop the free would re-run on iterations 2+ and
        // release the previous iteration's VIEWED store.
        let mut transition_free: Option<Value> = None;
        // The store this rebind displaces is released ahead of it, on every run: nothing behind
        // the bind releases it once more ([`Self::kept_displaced_free`]).
        let mut released_ahead = false;
        // The same transition for a TUPLE: reassigning a tuple local installs new
        // elements over the old ones, and without this the previous turn's owned
        // element stores are named by nobody.  Invisible until a call-site return
        // buffer stopped being pre-allocated by the caller: before that
        // the callee ADOPTED the caller's `__ref_N` store, so the caller's own
        // scope-exit free covered every iteration's element and one store served
        // the whole loop.  A first-iteration free is a no-op — the entry null-init
        // leaves the elements at the sentinel, which `free` ignores.
        if was_in_scope
            && let Type::Tuple(elems) = function.tp(v).base()
            && !value.reads_var(v)
            && !value.reads_var(ov)
        {
            let elems = elems.clone();
            let mut frees = tuple_owned_elem_frees(
                &elems,
                v,
                data,
                function,
                MemberFacts {
                    call_mints: self.tuple_call_mint.get(&v),
                    handed: Some(&self.drop_transferred),
                    moved: Some(&self.tuple_moved),
                    returned: None,
                    claimants: Some(&self.tuple_claimants),
                },
                None,
            );
            frees.extend(self.tuple_handle_frees(v, function, data));
            // What the tuple holds after this rebind is its own again.
            let mut resets: Vec<(u16, u16)> = self
                .tuple_moved
                .iter()
                .filter(|((t, _), _)| *t == v)
                .map(|(&(_, i), &f)| (i, f))
                .collect();
            resets.sort_unstable();
            frees.extend(
                resets
                    .into_iter()
                    .map(|(_, f)| v_set(f, Value::Boolean(false))),
            );
            if !frees.is_empty() {
                transition_free = Some(Value::Insert(frees));
            }
        }
        // loft#1601, @FR-G-Hold — a keyed collection rebound releases the generator frames its
        // records hold before they are cleared, through its type's walk; the records run no
        // hook (`@FR-H-Drop-Not`).
        if transition_free.is_none()
            && was_in_scope
            && data.keyed_holds_generator(function.tp(v))
            && !value.reads_var(v)
            && !value.reads_var(ov)
            // Its own store, not a view of another's: a keyed local lists itself.
            && function.tp(v).depend().iter().all(|&d| d == v || d == ov)
        {
            let walk = data.def_nr(&data.keyed_frames_name(function.tp(v)));
            if walk != u32::MAX {
                let live = Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(v)]);
                transition_free = Some(v_if(
                    live,
                    Value::Call(walk, vec![Value::Var(v)]),
                    Value::Null,
                ));
            }
        }
        // A generator HANDLE owns its frame (@FR-G-Hold), so reassigning one releases the frame it held
        // — as its scope end would have (loft#835).  Nothing did: `g = steps(1); g =
        // steps(5)` kept the first frame, and every heap local it owned, to program exit.
        // Not for a view of a member (`skip_free`), nor for a handle moved into a container
        // before this line, nor where the right-hand side reads the handle it replaces.  One
        // moved in a branch arm, or a view (`handle_views`), is released on the paths where
        // its flag says it owns.
        if transition_free.is_none()
            && was_in_scope
            && matches!(function.tp(v).base(), Type::Iterator(..))
            && !function.is_skip_free(v)
            && !handle_moved
            && !value.reads_var(v)
            && !value.reads_var(ov)
        {
            let free = call("OpFreeRef", v, data);
            transition_free = Some(match self.handed_off.get(&v) {
                Some(&flag) => v_if(Value::Var(flag), Value::Null, free),
                None => free,
            });
        }
        // loft#1126 / @FR-O-Latest — the ownership-transition free for the OTHER
        // reassignment shape: `v = f(…, v, …)` with `v` at `f`'s hidden
        // return-buffer position, where `f` mints a store of its own and never
        // delivers into the buffer.  The hand-off is not taken, so `v`'s current
        // store is displaced with nothing left naming it.
        //
        // Codegen cannot decide this one.  `v` is the function's hidden
        // return-buffer PARAMETER, so `state/codegen.rs`'s `is_hidden_buf_arg`
        // reads "argument → the CALLER owns that store → never free" — the
        // BINDING-level reading.  @FR-O-Latest says ownership is a property of the
        // LATEST ASSIGNMENT: the caller's store is gone the moment this function
        // assigns `v`, and what `v` holds from then on is this function's to
        // release.  `owned_refs` is that fact (@FR-O-Oracle memoised per path and
        // per loop depth), and it lives here, so the free is emitted here.
        //
        // `--native` reaches the same verdict at runtime through its entry-buffer
        // witness (`_rb_w_<name>`), which is why only the
        // interpreter reported the leak — an @FR-O-NoDiverge asymmetry, with the
        // interpreter on the deviating side.  Its own guarded free is a no-op after
        // this one: the `OpFreeRef` emitter resets a freed Var to the null
        // sentinel, so the store it captures is already NULL.
        //
        // `@FR-O-Buffer` — NOT where the buffer has an ENTRY WITNESS.  Then the rebind's own
        // free (`generate_set`, native's `_rb_w_` twin) releases the displaced store AFTER the
        // call, declining on the entry store and on a store the callee filled in place, and
        // it is the one home for it.  A free here runs BEFORE the call that is handed `v` as
        // its buffer: a callee that fills a live buffer then filled the freed store on the
        // interpreter, which does not reset `v`, and the caller read whatever took that slot
        // next.  It was also unguarded, so a caller-handed store died with it.
        if transition_free.is_none()
            && was_in_scope
            && matches!(function.tp(v), Type::Reference(_, _) | Type::Enum(_, true, _))
            // @FR-O-Proxy asks free — the ownership-TRANSITION free, releasing the store `v`
            // is about to stop naming.  The proxy is unsound alone, so it is asked with its
            // @FR-O-Override veto as one question and never separately.
            && function.proxy_says_owned(v)
            && self.owned_refs.get(&v) == Some(&self.loops.len())
            && displaces_owned_through_fresh_callee(value, v, ov, data)
            && function.entry_witness(v).is_none()
        {
            transition_free = Some(call("OpFreeRef", v, data));
        }
        // A `??` hoist that OWNS its subject (a record from a call, `parser/operators.rs`)
        // is a function-scoped work-ref re-bound on every pass of a loop, and the store it
        // displaces is released HERE, in the IR, rather than left to codegen's pre-Set free:
        // the interpreter emits that free for a dep-empty owned Reference and `--native` does
        // not for a fn-ref re-bind, so without this op the displaced stores were held to
        // frame exit on one backend only (`@FR-O-NoDiverge`).  The op is a no-op on the first
        // pass (the slot holds the sentinel) and the interpreter's own pre-Set free then finds
        // the slot already reset.  A copy of a value struct that a `??` reads behind its block, a
        // pattern's payload, is re-bound the same way: `value_struct_copy` writes its null as a value.
        // The temp that pass names after the copy's source tells it from a temp nulled behind a
        // release of its own (`_hash_scratch_N`).
        let emptied_copy = is_null_rebind(value, data)
            && matches!(function.tp(v), Type::Reference(d, _) if data.is_value_struct(*d))
            && {
                let source = format!("__vs_src_{ov}");
                (0..function.count()).any(|t| function.label(t) == source)
            };
        if transition_free.is_none()
            && was_in_scope
            && (function.label(v).starts_with("__ncc_") || emptied_copy)
            // @FR-O-Override, consulted first: a hoist the parser marked never-free (a
            // projection subject) releases nothing here.
            && matches!(
                function.tp(v).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
            // @FR-O-Proxy asks free — the ownership-TRANSITION free of the store the hoist
            // is about to stop naming, with its @FR-O-Override veto as one question.
            && function.proxy_says_owned(v)
            // `@FR-O-Buffer`, loft#2673 — and not where the hoist was promoted onto the return
            // buffer (`palt(p) ?? p` as a tail): the store it holds on entry is the CALLER's, and
            // the rebind's own free, guarded by the entry witness, is the one home for the
            // displaced store, as for the transition frees above.  Unguarded here it released
            // the caller's buffer, which the caller freed again.
            && (function.entry_witness(v).is_none() || !crate::keys::ncc_entry_guard())
        {
            transition_free = Some(call("OpFreeRef", v, data));
        }
        let mut witness_snapshot: Option<Value> = None;
        // loft#1128 — the PATH-SENSITIVE half of the same fact.  `owned_refs` above is
        // intersect-merged at every join (@FR-O-Complete), so an assignment inside ONE `if`
        // arm answers "not owned on every path" and the branch above emits nothing: sound,
        // and incomplete — the store that assignment minted is displaced here with nothing
        // naming it, one per call.  The runtime witness carries the same @FR-O-Latest fact
        // per RUN, so the free is emitted GUARDED instead of not at all.  `--native` has
        // reached this answer all along through its entry-buffer witness `_rb_w_<name>`,
        // which is why only the interpreter reported the leak.  Stands down under an entry
        // witness for the reason the free above does.
        if transition_free.is_none()
            && was_in_scope
            && let Some((buf, flag)) = self.rbuf_witness
            && buf == v
            && matches!(
                function.tp(v),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
            // @FR-O-Proxy asks free — the same transition free, emitted GUARDED on the
            // runtime witness where the static fact is sound but incomplete.
            && function.proxy_says_owned(v)
            && displaces_owned_through_fresh_callee(value, v, ov, data)
            && function.entry_witness(v).is_none()
        {
            transition_free = Some(v_if(
                Value::Var(flag),
                call("OpFreeRef", v, data),
                Value::Null,
            ));
        }
        // loft#1200 — the displaced-store free for a nullable heap-record local, GUARDED by
        // the per-local witness.  See `nullable_locals_that_displace` for why the guard is a
        // runtime flag and not a predicate: the local's first store is shared with a work-ref
        // that frees it too, and no static site separates that iteration from the rest.
        // Keyed by the ORIGINAL var `ov`, which is what built the map: the flags are minted
        // from `orig_code` before the scan, while a second local of the same NAME in a sibling
        // scope is split into a var of its own by the time it reaches here (`v=19 ov=3`).
        // Looking it up by `v` found nothing for that half, so its rebinds got no guarded free
        // at all and the displaced store fell to whatever other site was left (loft#1522).  The
        // two locals never overlap in time — sibling scopes — so the one flag answers for
        // whichever is live, which is exactly what @FR-O-Latest says it records.
        if transition_free.is_none()
            && was_in_scope
            && let Some(&flag) = self.local_owns.get(&ov)
            && mints_a_store_the_target_does_not_hold(value, v, ov, data)
        {
            transition_free = Some(v_if(
                Value::Var(flag),
                call("OpFreeRef", v, data),
                Value::Null,
            ));
        }
        // A record ENUM is the second spelling of a struct-like heap store, and this
        // transition — and the `owned_refs` tracking below that licenses it — reads the
        // same @FR-O-Latest fact for both.  The two blocks above already pair the
        // spellings; these two did not, so a record-enum local that OWNED a store and is
        // then assigned a VIEW never freed what it displaced (loft#1202).
        if was_in_scope
            && matches!(
                function.tp(v),
                Type::Reference(_, d) | Type::Enum(_, true, d) if !d.is_empty()
            )
            // @FR-O-Proxy asks free — @FR-O-Override applies here as at every other free
            // site: a witnessed local (loft#1336) releases through its witness only.
            && !function.is_skip_free(v)
            && self.owned_refs.get(&v) == Some(&self.loops.len())
            && matches!(
                self.ref_rhs_ownership(value, data),
                RefRhs::View
            )
            // `value` is pre-scan IR: reads may name the original id (`ov`)
            // or the remapped one (`v`) — guard against both.  A self-
            // reading borrow (`x = x.next`, #328) keeps its owned store
            // until scope exit — a bounded, documented residual of this
            // conservatism (LIFETIME.md § Ownership-transition free).
            && !value.reads_var(v)
            && !value.reads_var(ov)
        {
            // loft#1510 / D-heap-4 — this releases a store the frame minted, so where the
            // mint is a CONSTRUCTION whose backing work-ref is known, the type's cascade runs
            // first and the work-ref is disarmed: the hand-off to this view-typed binding was
            // vetoed (`drop_handoff_node`), so the work-ref still owns the drop, and without
            // the sentinel its scope-end cascade would run on the store freed here.  The
            // sentinel also makes a loop's next `OpDatabase` mint fresh instead of reusing
            // the freed slot.  A value join names one work-ref per arm, and each is disarmed
            // (loft#2726).  A backing this scan could not track — a STATEMENT join that
            // dropped it — keeps the bare free, and with it the work-ref's second release.
            released_ahead = ahead_is_the_one_release();
            let hookless = released_ahead && drop_hook(function, v, data).is_none();
            transition_free = Some(match self.construction_backing.get(&v) {
                // `@FR-O-Buffer` — of a choice, the arm that did not run keeps in its work-ref what
                // an earlier pass of a loop built there.  Where every arm built in one, the
                // work-refs are released, each its own store, and the local names one of them.
                Some(ws) if hookless && self.arm_backings.get(&v) == Some(ws) => {
                    let null = || Value::Call(data.def_nr("OpNullRefSentinel"), vec![]);
                    let mut ops: Vec<Value> = ws
                        .iter()
                        .flat_map(|&w| [call("OpFreeRef", w, data), v_set(w, null())])
                        .collect();
                    // The local's own rebind releases what it names: it names nothing.
                    ops.push(call("OpInitRefSentinel", v, data));
                    Value::Insert(ops)
                }
                Some(ws) => {
                    let mut ops = Vec::with_capacity(2 + ws.len());
                    if let Some(hook) = drop_hook(function, v, data) {
                        ops.push(hook);
                    }
                    ops.push(call("OpFreeRef", v, data));
                    for &w in ws {
                        ops.push(v_set(
                            w,
                            Value::Call(data.def_nr("OpNullRefSentinel"), vec![]),
                        ));
                    }
                    Value::Insert(ops)
                }
                None => call("OpFreeRef", v, data),
            });
        }
        // Track the LATEST assignment's ownership for this var.  Through `base()`: a nullable
        // record local holds the same record behind a nullability marker (`@FR-L-Null`), and
        // the memo is what [`Self::displaced_drop`] reads for it; the transition free above
        // keeps its own bare test and is unchanged by the wider memo.
        if matches!(
            function.tp(v).base(),
            Type::Reference(_, _) | Type::Enum(_, true, _)
        ) {
            // A copy off a parameter whose per-path flag decides its release is recorded as
            // owned: `v` holds a copy of its own, and whether that record's release is `v`'s is
            // the flag's to answer, per path.  Recorded as a view, the arm that copied and the
            // arm that did not disagreed at the join, so a later rebind released neither
            // (heap-history.md `D-heap-7`).
            // loft#2698, `@FR-O-Witness`, `@FR-O-Owner` — a `??` every store of which a COMPILER
            // TEMP holds (its subject `__ncc_N`, a default literal's work-ref) is a view of that
            // temp, which releases it: the local does not own it, whatever the oracle says of
            // the value.  Recorded as owned, the next bind of a view freed it as the store the
            // local displaced (the transition free below), and the temp freed it again at exit
            // (`x = alt(p) ?? p; x = alt(x) ?? P { … }; x = alt(p) ?? p`).  Only a `??`: a
            // literal bound directly is owned through its tracked work-ref, which the
            // transition free disarms (`construction_backing`).
            // `LOFT_NO_TEMP_HELD_VIEW=1` records it as owned again.
            // A `??` whose temps the bind TOOK (`Parser::bind_moves_owned_join`, `@FR-H-Move`)
            // is no such view: the temps are reset behind the bind and the store is `v`'s.
            let temp_held = crate::keys::temp_held_view()
                && super::witness::coalesce_subject_temp(value, function)
                    .is_some_and(|t| !function.is_join_moved(t))
                && super::witness::held_by_compiler_temp(value, function, data);
            if self.copy_flagged_on_target(function, data, v, value)
                || var_bind_copies(function, data, v, value)
                || (matches!(self.ref_rhs_ownership(value, data), RefRhs::Owned) && !temp_held)
            {
                self.owned_refs.insert(v, self.loops.len());
            } else {
                self.owned_refs.remove(&v);
            }
        }
        // loft#1510 / D-heap-4 — remember which work-ref backs the record a CONSTRUCTION
        // just delivered to a binding that will not run its scope-end drop (the hand-off is
        // vetoed for it, see `drop_handoff_node`).  The owned→view transition free reads
        // this to run the cascade and disarm the work-ref; any other assignment retires the
        // pairing (@FR-O-Latest — the fact belongs to the latest assignment).
        //
        // loft#1513 — where the hand-off IS taken (the binding owns, so its scope-end
        // drop+free covers the record — the same predicate as `drop_handoff_node`'s Set arm,
        // negated, so the two cannot drift), the work-ref must also stop NAMING the store:
        // its scope-end `OpFreeRef` still claimed it, and whenever the binding is declared
        // BEFORE the work-ref (a rebind, `r = CfH{…}; r = mk().h`) that bare free ran before
        // the binding's hook, which then read freed memory.  The sentinel makes the binding
        // the store's ONE claimant on this path; a path that skips this Set leaves the
        // work-ref holding its record, and its own scope-end free still covers that.
        //
        // Only where the binding's type carries a HOOK (`drop_hook`): the disarm exists to
        // keep that hook off freed memory, and for a hookless type the double claim is a
        // benign no-op free — while the sentinel is not free there: it defeats the work-ref's
        // in-place reuse (`OpFreeRefIfDistinct` reads "distinct" against a sentinel and
        // frees, so a comprehension minted per PASS instead of rebuilding one store —
        // `value_struct_alloc`'s O(1) promise measured it at N cycles).
        let mut handoff_disarm: Vec<Value> = Vec::new();
        // A handle view's flag says what it holds NOW (`@FR-O-Latest`): a view of a member's
        // handle, or a frame of its own.  Every other flagged variable is retired to `false`
        // at its assignment, further down.
        if self.handle_views.contains(&v)
            && let Some(&flag) = self.handed_off.get(&v)
            && let (view, own) = handle_rhs_kinds(value, data)
            && view != own
        {
            handoff_disarm.push(v_set(flag, Value::Boolean(view)));
        }
        match delivered_work_ref(value, function, data) {
            Some(w) if w != v && !function.proxy_says_owned(v) => {
                self.construction_backing.insert(v, vec![w]);
            }
            Some(w) if w != v => {
                // …and where the construction READS the binding: the reuse rebuilds the
                // work-ref's store in place on the next pass, and after this `Set` that store
                // IS the binding's, so a literal computed from the binding would read the
                // record its own re-init just cleared (`@FR-E-Asgn`: `s = S { n: s.n + 1 }.f()`
                // in a loop answered 1 for 7).  Only a self-reading construction gives the
                // reuse up.
                if drop_hook(function, v, data).is_some()
                    || value.reads_var(v)
                    || value.reads_var(ov)
                {
                    handoff_disarm.push(v_set(
                        w,
                        Value::Call(data.def_nr("OpNullRefSentinel"), vec![]),
                    ));
                }
                self.construction_backing.remove(&v);
            }
            // loft#2726, `@FR-H-FreeTwice` — a value JOIN whose arms are constructions
            // (`coll: Node = if c { NdNull } else { NdVar { … } }`) delivers the one arm's
            // record that ran, and each arm's work-ref still names its own: every one is
            // disarmed at the transition free, as for a single construction.  Left unknown,
            // the bare free released the store and the arm's work-ref released it again at
            // the scope end, which freed the next store minted under that number.
            // `LOFT_NO_JOIN_BACKING_DISARM=1` records none.
            None if crate::keys::join_backing_disarm() && !function.proxy_says_owned(v) => {
                let ws: Vec<u16> = construction_work_refs(value, function, data)
                    .into_iter()
                    .filter(|&w| w != v)
                    .collect();
                if ws.is_empty() {
                    self.construction_backing.remove(&v);
                } else {
                    if ws.len() > 1 && built_in_every_arm(value, &ws, data) {
                        self.arm_backings.insert(v, ws.clone());
                    }
                    self.construction_backing.insert(v, ws);
                }
            }
            _ => {
                self.construction_backing.remove(&v);
            }
        }
        // D-heap-3 (loft#1506) — remember the member a view-bound local NAMES, so a
        // `return e` can hand its release to the copy it publishes.  Retired from BOTH
        // ends: writing `v` replaces what it views, and rebuilding a BASE leaves every
        // view of it naming a record that no longer holds what the path said.
        self.view_backing.remove(&v);
        self.view_backing.retain(|_, (base, _)| *base != v);
        if let Some((base, path)) = projection_root(value, data.def_nr("OpGetField"))
            && base != v
            && !function.is_argument(base)
        {
            self.view_backing.insert(v, (base, path));
        }
        // loft#1588 — which backing each vector member of this value lives in, where the
        // assignment runs in the variable's own scope (a first binding registers it there).
        if matches!(function.tp(v).base(), Type::Tuple(_)) {
            match tuple_member_backings_of(value, function) {
                Some(now) if self.var_scope.get(&v).is_none_or(|s| *s == self.scope) => {
                    self.tuple_member_now.insert(v, now);
                }
                _ => {
                    self.tuple_member_now.remove(&v);
                }
            }
        }
        // loft#1511 — remember which elements of a tuple-literal RHS were minted by their
        // own call, for the element frees at reassignment and scope exit.
        if matches!(function.tp(v).base(), Type::Tuple(_)) {
            // A `match` arrives as a block that binds its subject and ends in the `if` chain
            // (`scalar_match`); its arms join the same way (`@FR-H-FreeTwice`: the arms'
            // construction work-refs were never retired, and each freed its member again).
            // `LOFT_NO_MATCH_TUPLE_JOIN=1` reads only a bare `if`.
            let advance = matches!(value.unspan(), Value::Block(b) if b.name == "next_tuple");
            let joined = if matches!(value.unspan(), Value::If(..))
                || (!advance
                    && !crate::env_once!(std::env::var_os("LOFT_NO_MATCH_TUPLE_JOIN").is_some())
                    && ends_in_branch(value))
            {
                branch_tuple_call_mints(value, function, data, data.def_nr("OpNullRefSentinel"))
            } else {
                tuple_call_mints(value, function, data).map(|m| (m, Vec::new()))
            };
            if let Some((_, disarms)) = &joined {
                handoff_disarm.extend(disarms.iter().cloned());
            }
            match joined.map(|(m, _)| m) {
                Some(mut m) => {
                    // `@FR-H-FreeTwice` — a `null` member names no store, so what a later member
                    // write puts there is the tuple's ALONE (a sole owner, no claimant): unpaired,
                    // `member_write` kept the plain put, and the write's work-ref freed the
                    // member the tuple frees too, while the displaced member leaked.
                    // `LOFT_NO_NULL_MEMBER_OWNED=1` leaves it unpaired.
                    // A list written there later stays in its buffer, which the member's type names
                    // and which releases it (`Parser::member_names_its_list`).
                    if let Value::Tuple(members) = value.unspan()
                        && let Type::Tuple(elems) = function.tp(v).base()
                        && !crate::env_once!(
                            std::env::var_os("LOFT_NO_NULL_MEMBER_OWNED").is_some()
                        )
                    {
                        let sentinel = data.def_nr("OpNullRefSentinel");
                        for (idx, member) in members.iter().enumerate() {
                            let idx = idx as u16;
                            let null = match member.unspan() {
                                Value::Null => true,
                                Value::Call(d, a) => a.is_empty() && *d == sentinel,
                                _ => false,
                            };
                            let buffered = elems
                                .get(usize::from(idx))
                                .is_some_and(|t| !t.depend().is_empty());
                            if null && !buffered && self.written_tuple_members.contains(&(ov, idx))
                            {
                                m.entry(idx).or_insert(None);
                            }
                        }
                    }
                    // loft#1532 — an element a later member assignment writes is handed to the
                    // tuple ALONE here: its claimant is disarmed after the `Set`, with the other
                    // hand-off disarms, and it is paired as a sole owner.  See
                    // `written_tuple_members`.
                    if let Type::Tuple(elems) = function.tp(v).base() {
                        let elems = elems.clone();
                        let mut idxs: Vec<u16> = m.keys().copied().collect();
                        idxs.sort_unstable();
                        for idx in idxs {
                            let owned = !tuple_owned_elem_frees(
                                &elems,
                                v,
                                data,
                                function,
                                MemberFacts::NONE,
                                Some(idx as usize),
                            )
                            .is_empty();
                            if owned
                                && self.written_tuple_members.contains(&(ov, idx))
                                && let Some(claim) = m.get_mut(&idx)
                                && let Some(w) = claim.take()
                            {
                                handoff_disarm.push(v_set(
                                    w,
                                    Value::Call(data.def_nr("OpNullRefSentinel"), vec![]),
                                ));
                            }
                        }
                    }
                    // The members this statement minted are the tuple's own: a copy that took an
                    // EARLIER member's release does not reach them.  Retired only where the
                    // refill is certain to run, as a record's hand-off is (above).
                    if self.var_scope.get(&v) == Some(&self.scope) {
                        for b in m.values().flatten() {
                            self.drop_transferred.remove(b);
                        }
                    }
                    self.tuple_call_mint.insert(v, m);
                }
                None => {
                    self.tuple_call_mint.remove(&v);
                }
            }
        }
        // remember the scope of the variable
        let mut depend = Vec::new();
        // @FR-O-Borrow — a borrower must not outlive its source, and the source's source is a
        // source too: a dep reserved here for `v` reserves ITS deps as well, or the owner at the
        // end of the chain keeps the inner scope it was first assigned in and is freed at that
        // scope's exit while `v` still reads through the chain (`ops = block[0].operators` for
        // a `match` capture `block` of a call's result: `ops` → `_mv_block` → `_match_subj`).
        let mut pending: Vec<u16> = function.tp(v).depend().clone();
        // `v` itself is bound here, not reserved: two locals can each borrow from the other
        // (`tl = f(c); c = tl!`), and a `v` reserved in its own bind had its next one read as the
        // first (loft#3247).
        let mut seen: Vec<u16> = vec![v];
        while let Some(d) = pending.pop() {
            if seen.contains(&d) {
                continue;
            }
            seen.push(d);
            // Skip deps that reference variables from another function's scope
            // (e.g., closure work vars embedded in a fn-ref return type).
            if d >= function.count() {
                continue;
            }
            // loft#1135 — a LOOP VARIABLE reserves its own slot, in its own scope.
            //
            // This prefix exists for a dep whose only other mention is its FREE: a lift var
            // assigned inside a conditional arm needs its slot reserved along every path, or
            // the path that skips the arm reads an uninitialised one.  A `for` loop's
            // variable has no such gap — its header assigns it unconditionally, every
            // iteration, inside the loop.
            //
            // `e`'s type carries ONE dep list while `e` may be assigned in two disjoint
            // scopes (`Function::depend` replaces rather than accumulates), so the surviving
            // dep is whichever assignment parsed LAST.  Two `for` loops over the same keyed
            // type give the FIRST loop's `e` a dep on the SECOND loop's collection, and
            // pre-initialising it here put a `Set(c#1, Null)` — and `var_scope[c#1]` — inside
            // the first loop's body.  The second loop then read its own variable as
            // out-of-scope and copied it, leaving the original a keyed local nothing writes
            // and nothing reads: a store-backed slot, allocated by that init and freed by
            // nobody.  One orphan per program, on `--interpret`.
            //
            // The dep list being wrong is the defect above this one; not reserving a slot for
            // a loop variable is right regardless of which dep names it.
            //
            // ⚠ The predicate is `was_loop_var` and NOT "assigned somewhere in the body",
            // which is the first thing to reach for and is wrong: a lift var IS assigned, in
            // a conditional arm, which is exactly the case the prefix is for.  Measured —
            // `890-consumed-lift-double-free.loft` returned a garbage record under
            // `LOFT_POISON`.
            if !self.var_scope.contains_key(&d) && !function.was_loop_var(d) {
                depend.push(d);
                self.dep_reserved.insert(d);
                self.put_scope(d);
                self.var_order.push(d);
                pending.extend(function.tp(d).depend());
            }
        }
        let first_binding = !self.var_scope.contains_key(&v);
        if first_binding && matches!(function.tp(v).base(), Type::Tuple(_)) {
            self.tuple_depth.insert(v, self.loops.len());
        }
        if first_binding {
            self.register_binding(v, function);
        }
        self.ncc_in_binding_turn(v, value, function, first_binding);
        if matches!(function.tp(v).base(), Type::Vector(_, _)) {
            match bind_backing_of(value, function, data) {
                Some(b) => {
                    self.bind_backing.insert(v, b);
                }
                None => {
                    self.bind_backing.remove(&v);
                }
            }
        }
        // When a Reference variable is assigned from a user-function call,
        // codegen has two sub-paths (state/codegen.rs gen_set_first_at_tos /
        // gen_set_first_ref_call_copy), keyed on the SAME carried adopt-vs-copy
        // fact `Definition::return_adopts_fresh_store()` (Cluster A.3,
        // OWNERSHIP_MODEL row 102):
        // - adopts_fresh_store == false → the return is tied to a passed
        //   buffer/param (a visible arg it aliases, or a hidden ref_return
        //   work-ref the caller reuses); gen_set_first_ref_call_copy deep-copies
        //   into a FRESH store `v` owns.
        // - adopts_fresh_store == true → the return is genuinely fresh (empty
        //   dep or the `["??"]` one-buffer marker); `v` adopts the callee's
        //   store (the callee's `__ref_N` store IS the returned struct's store),
        //   OR the callee minted a different fresh store and the caller's
        //   `__ref_N` pre-alloc is orphaned.
        // This reads the precise carried adopt-vs-copy fact rather than the
        // coarse "callee has any visible ref param" proxy `has_ref_params` the
        // 11 sites used to re-derive (A.3): a callee with a ref param that
        // returns a *fresh* store (`fn mk_from(seed) -> Box { Box { v: [...] } }`)
        // now adopts instead of wastefully deep-copying, while a hidden
        // work-ref return (`fn render(p) -> Canvas { cv = …; cv }`, dep
        // `["cv"]`) still copies — the coarse proxy lumped both as "copy".
        // P198 — most operators are wrapped in Value::Span by the parser
        // for diagnostics.  Unwrap before pattern-matching so the
        // deep-copy / make_independent logic fires for Span(Call(...))
        // assignments — without this, OpFreeRef is never emitted for the
        // freshly-allocated store and Database N leaks at scope exit.
        let unspanned_value = value.unspan();
        // loft#759 — a `&` parameter is `RefVar(Reference|Enum)`, so the bare
        // `matches!` above read it as "not a record" and skipped this whole
        // block.  Peel the `&` for the record-KIND question (one question,
        // one peel) and carry the `&`-ness
        // separately, because the two halves below want opposite answers:
        //
        // - the deep-copy dep-strips are LOCAL-only.  They exist because
        //   `gen_set_first_ref_call_copy` copies the callee's buffer into a
        //   fresh store `v` owns — but a set THROUGH a `&` never reaches that
        //   path (codegen writes the returned DbRef straight into the caller's
        //   slot with `SetStackRef`), and `v` is a parameter the caller owns,
        //   so stripping its deps would only make the callee free it.
        // - the witness pairing is exactly what the `&` case needs, and needs
        //   it whatever `adopts_fresh_store` says.  With no copy in between,
        //   the buffer the callee filled IS what the caller now holds, so the
        //   scope-exit `OpFreeRef(__ref_N)` freed the record the caller went
        //   on reading and writing through.
        let publishes_through_ref = matches!(function.tp(v), Type::RefVar(_));
        // Asked BARE on purpose, not through `base()`: the two strips below make `v` an
        // OWNER, which is right only where a copy is emitted, and a `-> S?` callee's
        // delivery does not yet materialise what a `-> S` one does — a capture, a parameter's
        // element, a witnessed local's view are handed up raw (loft#1337's selector copies
        // only what this frame frees).  Peeled, a nullable local bound from such a call
        // became an owner of a store it only viewed and freed it (a capture).  The
        // nullable spelling copies through the join guard instead (`nullable_join_first_bind`,
        // whose own strip sits below), which copies exactly the borrow it can witness.
        let mut record_target = crate::use_analysis::first_bind_shape(function.tp(v));
        while let Type::RefVar(inner) = record_target {
            record_target = inner.base();
        }
        // The WITNESS PAIRING below asks *did the callee adopt the buffer I handed it, or
        // mint its own?*, and that question is the same for a vector: a `vector<T>` is
        // delivered through a `__ref_N` exactly as a record is, and its per-iteration free
        // has the same two cases to tell apart.  Without it a vector local bound from such
        // a call got a PLAIN `OpFreeRef`, which in the adoption case releases the caller's
        // own buffer — reused every iteration, so the next one wrote into a freed store.
        //
        // The two dep-STRIPS in this block do NOT generalise and keep the record-shaped
        // test they had: both exist for `gen_set_first_ref_call_copy`, the Reference-only
        // deep-copy path, and a vector never reaches it.
        let record_shaped = matches!(
            record_target,
            Type::Reference(_, _) | Type::Enum(_, true, _)
        );
        let vector_shaped = matches!(record_target, Type::Vector(_, _));
        // loft#1245 — BOTH spellings, because this decision and codegen's copy-or-adopt
        // one have to name the SAME set of callees (see below), and codegen now reaches a
        // `CallRef`.  While this read `Value::Call` alone the two disagreed for a fn-ref
        // bind: codegen deep-copied into a store `v` owns and the deps stayed, so
        // `get_free_vars` emitted no `OpFreeRef` and every copy leaked.
        // @PLN157 § V-af (`@FR-O-Buffer`, per path under `@FR-O-Complete`) — the right-hand
        // side is a value BRANCH whose arms
        // end in buffer-delivering calls: `v = if c { mk(i) } else { mk2(i) }`.  Each arm's
        // call delivers through a hidden buffer of its own and `v` adopts whichever ran, so
        // every arm's buffer is `v`'s witness — the same pairing a direct call takes below,
        // applied per tail call.  Without it `v`'s per-iteration free released the buffer's
        // store, the buffers stayed unreused, and every call minted a store (16 % of the
        // consumer's `smooth` row).  Records only: a vector's alias rules are the direct
        // call's own case.  Whether the callee adopts a fresh store or fills the one it is
        // handed makes no difference here: a branch binds the arm's `DbRef` as it is, with
        // none of the copy a direct call's set lowering interposes, so `v` aliases the
        // buffer either way.
        // loft#2219 — and the block a diverging `??` lowers to (`x = f() ?? return`, `break`,
        // `continue`) delivers its call's answer the same way: `v` adopts the temp the call
        // was bound to, so a loop-body `v` freed every pass released the buffer's store.  Only
        // the inner-scope pairing applies to it: the block's diverging exit runs before `v` is
        // bound, so the buffer's own free there cannot be guarded by `v`.
        let branch = matches!(unspanned_value, Value::If(_, _, _));
        let arm_calls = if !record_shaped
            || publishes_through_ref
            || !crate::keys::join_buffer_witness_enabled()
        {
            Vec::new()
        } else {
            // Each call with whether a block that may leave delivers it.
            let mut calls: Vec<(&Value, bool)> = Vec::new();
            if branch {
                calls.extend(tail_calls(unspanned_value).into_iter().map(|c| (c, false)));
            }
            calls.extend(
                coalesce_tail_calls(unspanned_value)
                    .into_iter()
                    .map(|c| (c, true)),
            );
            calls
        };
        if !arm_calls.is_empty() {
            let v_scope = self.var_scope.get(&v).copied().unwrap_or(u16::MAX);
            for (call, may_leave) in arm_calls {
                let Value::Call(fn_nr, args) = call else {
                    continue;
                };
                if (*fn_nr as usize) >= data.definitions.len() || !data.loft_defined(*fn_nr) {
                    continue;
                }
                for arg in args {
                    let Value::Var(av) = arg.unspan() else {
                        continue;
                    };
                    let n = function.label(*av);
                    if !(n.starts_with("__ref_") || n.starts_with("__rref_")) || *av == v {
                        continue;
                    }
                    let av_scope = self.var_scope.get(av).copied().unwrap_or(u16::MAX);
                    // A coalesce bound in the buffer's OWN scope (`q = mq(4) ?? return` at a
                    // function's top) takes `v`-side guard as well: `v`'s free declines while it
                    // names the buffer, whose own free then releases it once.  Unguarded, both
                    // freed it (`@FR-H-FreeTwice`).  `LOFT_NO_COALESCE_SAME_SCOPE_WITNESS=1`.
                    let same_scope_coalesce = may_leave
                        && v_scope == av_scope
                        && !crate::env_once!(
                            std::env::var_os("LOFT_NO_COALESCE_SAME_SCOPE_WITNESS").is_some()
                        );
                    if v_scope <= av_scope && v_scope != u16::MAX && !same_scope_coalesce {
                        // `@FR-O-Buffer` — a local renamed onto the return buffer is a parameter by
                        // slot: it holds a store ahead of its bind too, so the buffer's free may
                        // ask it at every exit, the one the coalesce leaves by included.
                        if !may_leave || self.entry_witness.is_some_and(|(buf, _)| buf == v) {
                            self.paired_witness.entry(*av).or_insert(v);
                        }
                    } else if v_scope != u16::MAX && av_scope != u16::MAX && v_scope >= av_scope {
                        let buffers = self.witness_buffer.entry(v).or_default();
                        if !buffers.contains(av) {
                            buffers.push(*av);
                        }
                    }
                }
            }
        }
        // loft#1643 — a NULLABLE record local whose one real bind follows its null on every
        // pass (`x: T? = null; if c { x = mk() }`, the spelling `(B-Scope)` requires) is a
        // first bind of the call's answer exactly as the bare local's is, so it takes that
        // bind's witness PAIRING: its free declines against the call's buffer by identity.  Only the pairing: the dep strips below stay
        // bare-record-only for the reason `record_target` gives.
        let nullable_first_adopt = !record_shaped
            && !publishes_through_ref
            && matches!(function.tp(v), Type::Optional(_))
            && matches!(
                function.tp(v).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
            && self.null_led_first.contains(&ov);
        if (record_shaped || vector_shaped || nullable_first_adopt)
            && matches!(unspanned_value, Value::Call(_, _) | Value::CallRef(_, _))
            && let Some(fn_nr) = crate::use_analysis::callee_of(data, self.d_nr, unspanned_value)
            // A loft-defined callee — an `n_` global OR a `t_` method / generic
            // monomorph (@PLN85 generic-tuple-return-fix.md — a generic tuple return
            // is a `t_<Type>_<fn>` monomorph; without `t_` the adopts-fresh /
            // OpFreeRefIfDistinct pairing was skipped and the caller freed the
            // aliased return with a plain OpFreeRef, orphaning its text fields).
            // This decision and codegen's copy-or-adopt one have to name the SAME set
            // of callees, which is why the predicate lives in one place (loft#810).
            && data.loft_defined(fn_nr)
        {
            let adopts_fresh_store = data.def(fn_nr).return_adopts_fresh_store();
            // @PLN164 B1 (`@FR-O-Move`) — a plain local bound from a callee that returns
            // its own promoted local takes the SAME pairing a fresh-adopting callee's result
            // takes: the deps are stripped below (the local OWNS the store the callee
            // minted) and its free is guarded by identity against the call's buffer.  One
            // home decides it for the two backends' bind arms too.
            let adopts_minted = crate::use_analysis::adopts_minted_at_bind(
                data,
                self.d_nr,
                function,
                v,
                unspanned_value,
            );

            // @PLN85 `local_source` over-free fix (LOFT_JOIN_OWN): `v` holds an OWNED
            // store (this adopts-fresh call) that a later borrow/join reassignment
            // displaces. Strip `v`'s declared deps so it is OWNED everywhere — the
            // owned path then deep-copies the borrow into `v`'s store and frees it at
            // scope exit; without this the displaced owned store is orphaned (it was
            // bound to `v`, not to the source retbuf the cleanup guards) and leaks.
            if record_shaped
                && !publishes_through_ref
                && (self.displaced_owned.contains(&ov)
                    || self.owned_in_block.contains(&v))
                && !function.tp(v).depend().is_empty()
                // @FR-O-Proxy asks free.  @FR-O-Override vetoes it at every site that frees
                // on it, and stripping the deps IS such a site: `get_free_vars` reads the dep list, so
                // emptying it here is what makes the scope-exit sweep emit `OpFreeRef(v)`.
                // A binding the parser marked never-free keeps its deps and its store.
                //
                // ⚠ NOT [`crate::variables::Function::proxy_says_owned`], and the difference is
                // the whole reason it stays apart (@PLN155 phase 1): that predicate is
                // `empty && !veto`, while this is `!empty && !veto`.  The negated proxy here is
                // not an ownership answer at all — it asks *"is there a dep list left to
                // strip"*, which is a question about WORK TO DO.  Only the veto is this rule's
                // obligation, and it is read on its own for that reason.
                && !function.is_skip_free(v)
            {
                let deps: Vec<u16> = function.tp(v).depend().clone();
                for d in deps {
                    function.make_independent(v, d);
                }
            }
            if record_shaped
                && !adopts_fresh_store
                && !publishes_through_ref
                && !data.def(fn_nr).returned_ref
            {
                if let Some(base) = crate::use_analysis::view_elision_bind(
                    data,
                    self.d_nr,
                    function,
                    v,
                    unspanned_value,
                    &crate::use_analysis::BodyFacts {
                        read_only: &self.read_only_locals,
                        multi_assigned: &self.multi_assigned,
                        assigned: &self.assigned,
                        written_through: &self.written_through,
                    },
                ) {
                    // @PLN157 § V-g — the copy is unobservable here, so the dep STAYS (a
                    // view) and the local takes the COLLECTION join's route: `get_free_vars`
                    // releases the callee's per-execution minted store by identity against
                    // the argument at scope exit, and a re-Set in scope releases the store
                    // it displaces the same way.  Both backends read the mark and deliver
                    // the result directly instead of copying.
                    function.mark_view_elided(v);
                    let w = function.rebind_orig(base).unwrap_or(base);
                    self.lift_join_witness.insert(v, w);
                    let slot_live = match self.lift_decl_depth.get(&v) {
                        Some(&depth) => depth < self.loops.len(),
                        None => true,
                    };
                    if was_in_scope && transition_free.is_none() && slot_live {
                        transition_free = Some(Value::Call(
                            data.def_nr("OpFreeRefIfDistinct"),
                            vec![Value::Var(v), Value::Var(w)],
                        ));
                    }
                } else {
                    // codegen will take gen_set_first_ref_call_copy —
                    // OpConvRefFromNull +
                    // OpDatabase + lock-args + OpCopyRecord deep-copy into a
                    // FRESH store owned by `v`.  Strip v's declared deps so
                    // get_free_vars emits OpFreeRef at scope exit; otherwise
                    // the parser's "borrows from arg N" inference suppresses
                    // emission and the deep-copied store leaks (the
                    // `dep_empty=false` path in scopes.rs:906).
                    let deps: Vec<u16> = function.tp(v).depend().clone();
                    for d in deps {
                        function.make_independent(v, d);
                    }
                }
            }
            // `adopts_fresh_store == true` call whose result is assigned
            // to a Reference variable `v`.  At runtime the callee either:
            //   - **adopts** the placeholder (writes into the passed
            //     `__ref_N` and returns the same DbRef) — then `v`
            //     and `__ref_N` share a store;
            //   - **allocates fresh** (e.g. `return map_empty()` or
            //     `T.parse(text)` with an internal fresh alloc) —
            //     then `v`'s store and `__ref_N`'s placeholder store
            //     are distinct, and the placeholder is orphaned.
            //
            // The compiler cannot resolve the choice statically: a
            // single callee (`map_from_json`) branches both ways on
            // `json == ""`.  Both patterns must work.
            //
            // Plain `OpFreeRef(__ref_N)` at scope exit is wrong in
            // the adoption case when `v` flows into the enclosing
            // function's return — the placeholder free happens
            // BEFORE the caller reads `v`, corrupting `v`'s shared
            // store.  Unconditionally skipping the free is wrong in
            // the fresh-store case — placeholder orphaned.
            //
            // Record `__ref_N → v` in `paired_witness`.  At scope
            // exit, `get_free_vars` emits `OpFreeRefIfDistinct(__ref_N,
            // v)` instead of `OpFreeRef(__ref_N)`: the runtime
            // store-nr comparison settles the two cases per execution
            // path (match → skip; differ → free).
            //
            // loft#759 — a set THROUGH a `&` parameter needs the same pairing
            // whatever `adopts_fresh_store` says.  For a LOCAL target the flag
            // decides whether a deep copy stands between the buffer and `v`
            // (`!adopts_fresh_store` copies, so the two are always distinct and
            // the pairing would be a no-op).  No copy stands in the `&` case,
            // so the buffer and the caller's slot alias whenever the callee
            // returned the buffer it was handed — the majority shape, and the
            // one `file()` has (`result = File{..}; result`).
            // ⚠ A VECTOR pairs whatever `adopts_fresh_store` says, and the asymmetry is
            // the whole point.  The flag means *the callee mints its own store rather than
            // filling the one I passed*, so for a RECORD its false case is safe on its own:
            // `gen_set_first_ref_call_copy` interposes a deep copy, and `v` and the buffer
            // cannot alias.  A vector has no such copy path — it is PutRef-ALIASED to the
            // work-ref argument — so there the false case is the one where they DEFINITELY
            // alias, and a plain `OpFreeRef(v)` releases the caller's own buffer.  Hoisted
            // out of a loop and reused every iteration, that buffer is then written after
            // the free.  `OpFreeRefIfDistinct` answers both cases at run time
            // and is conservative in the direction that matters: it frees exactly as the
            // plain free did when the stores DIFFER, and only skips when they alias.
            self.pair_call_buffers(
                v,
                unspanned_value,
                function,
                BindShape {
                    adopts: if adopts_fresh_store {
                        Adopts::Fresh
                    } else if adopts_minted {
                        Adopts::Minted
                    } else {
                        Adopts::Neither
                    },
                    publishes_through_ref,
                    vector_shaped,
                },
            );
        }
        // @PLN85 over-free class — a VECTOR return-buffer (the hidden SRet arg,
        // NRVO'd into a source local like `best`) bound from a call that
        // DETERMINISTICALLY returns its OWN buffer (`!return_adopts_fresh_store()`,
        // e.g. `best = rows(b, __ref_1)` where `rows` returns its `__retbuf`) is
        // PutRef-ALIASED to the work-ref arg `__ref_1` — no deep copy (unlike the
        // Reference path above, which `gen_set_first_ref_call_copy` copies). A plain
        // `OpFreeRef(__ref_1)` at scope exit then whole-store-frees the RETURNED
        // buffer. Pair `__ref_1 → ov` so the free becomes
        // `OpFreeRefIfDistinct(__ref_1, ov)`: a no-op since they alias (the caller
        // owns + frees the returned buffer). Restricted to the return-buffer ARG —
        // a dead vector LOCAL (e.g. `other`) is not an argument, so it keeps its
        // plain free (its borrowed source must still be released, else it leaks).
        // Extended to Reference (struct) + struct-Enum return-buffers too: a struct
        // retbuf `ns = sim_new_gen_s(…, __ref_1)` that ADOPTS the buffer-returning
        // callee's `__ref_1` has the SAME plain-`OpFreeRef(__ref_1)` over-free (#462's
        // sim_descend driver, tp=194). The witness-pair is conservative —
        // `OpFreeRefIfDistinct(__ref_1, ov)` frees `__ref_1` exactly as the plain free
        // did when they are DISTINCT (the deep-copy case), and only skips when they
        // alias (the adopt case, the bug) — so this can only fix, never regress.
        if matches!(
            function.tp(ov),
            Type::Vector(_, _) | Type::Reference(_, _) | Type::Enum(_, true, _)
        ) && function.is_argument(ov)
            && data
                .def(self.d_nr)
                .attributes
                .iter()
                .any(|a| a.hidden && a.name == function.name(ov))
            && let Value::Call(fn_nr, args) = unspanned_value
            && data.def(*fn_nr).name.starts_with("n_")
            && !data.is_native_callee(*fn_nr)
            && !data.def(*fn_nr).return_adopts_fresh_store()
        {
            for arg in args {
                let av = match arg {
                    Value::Var(a) => Some(*a),
                    Value::Set(a, _) => Some(*a),
                    _ => None,
                };
                if let Some(av) = av {
                    let n = function.label(av);
                    if n.starts_with("__ref_") || n.starts_with("__rref_") {
                        self.paired_witness.entry(av).or_insert(ov);
                    }
                }
            }
        }
        // loft#1317 — an inline record literal bound to a NULLABLE local mints into a
        // `__ref_N` work-ref and then ALIASES it into the local: `c: S? = S { x: 5 }` lowers
        // to `c = { OpDatabase(__ref_1); OpSetInt(__ref_1, …); __ref_1 }`, so the two names
        // hold ONE store.  The dense twin never gets here — `OpDatabase` builds straight into
        // `c` and there is no buffer — which is why only the nullable spelling had the fault.
        //
        // A work-ref's scope-exit free is FORCED (`is_work_ref` in `get_free_vars`), so it
        // runs even where `leaves_frame` suppressed the local's own.  A returned nullable record was
        // therefore handed back through a store this frame had already released:
        // `fn f() -> S? { c: S? = S { x: 5 }; c }` answered `0xDEADBEEF` under `LOFT_POISON=1`
        // on both backends, and the right value on an ordinary build, which is why it stood.
        //
        // Pairing the buffer with the local turns that free into
        // `OpFreeRefIfDistinct(__ref_1, c)`, and the run-time comparison answers all four
        // combinations — the same trade the call-shaped pairings above take:
        //
        //   returned, local still names the store  -> alias  -> decline; the caller owns it
        //   returned, local reassigned since       -> differ -> free; the literal store is dead
        //   not returned, still named              -> alias  -> decline; `OpFreeRef(c)` above
        //                                                       it already released the store
        //   not returned, reassigned since         -> differ -> free
        //
        // So it frees exactly where the plain free did whenever the stores differ, and only
        // declines where the plain free was releasing a store someone else still owns.
        //
        // The SAME two names, the other way round, where the local is INNER-scoped — a loop
        // body — and the buffer is the function's: that is @P378(a)'s shape, and it takes
        // @P378(a)'s answer (`witness_buffer`).  The local dies once per iteration, and a plain
        // free there releases the buffer's store while the buffer keeps naming it; the next
        // pass re-mints through `OpDatabase`, which REUSES the slot's store in place — a number
        // the free handed back and another record has since taken.  `for … { o = O { opt: S {
        // n: 6 } }; y: S? = S { n: 3 }; }` wrote the second iteration's literal over `o`'s
        // record on both backends, and nothing reported it: the store was live, just not the
        // buffer's.  With the pairing, the local's free is `OpFreeRefIfDistinct(y, buffer)`:
        // declined while they alias (the buffer keeps its store, reuses it in place, frees it
        // once at exit), a real free where the local moved on.  Every arm of a value branch
        // minted a buffer of its own and the local adopted whichever ran, so the pairing
        // carries them all and the free declines against each.
        self.pair_adopted_literal_buffers(v, ov, unspanned_value, true, function, data);
        // @PLN130 F2 — an element view that is live across a RESHAPE of its container cannot
        // stay an alias.  `remove` renumbers the positions in the container's store and the
        // view is a `DbRef` pinned to one, so it silently starts naming a different element:
        // measured, a pure READ answered `44/444` where its element held `33/333`, and a
        // write tore a live record (`99/444` — n from the stray write, tag from the real
        // element).  No detector sees it: nothing is freed and the pointer is live.
        //
        // Strip the container dep so the binding materialises into a store it owns (the same
        // F1 arm in `state/codegen.rs` picks it up, and native's generator already
        // materialises off empty deps).  The alias is LOST for this binding, so say so —
        // constraint 2, where rustc errors on a use-after-move loft copies and warns.
        //
        // Only fires for a view that is still USED after the reshape. A view whose last use
        // precedes it is not at risk, and materialising it would lose a write that lands
        // today — see `collect_views_to_materialise`.
        let mut collection_copy: Option<(u16, i32)> = None;
        let mut keyed_copy: Option<(u16, i32)> = None;
        // Asked once, here: the arm below clears the never-free mark this reads, because a
        // materialised binding is no longer a view.
        let keyed_view = keyed_payload_view(function, v);
        let mut told = false;
        // A part of a choice (`(v[0] ?? d).inner`) has no one variable at its root: the walk
        // names the container that is disturbed, and the copy ends the borrow of every arm.
        let from_choice = crate::use_analysis::projects_from_choice(data, unspanned_value);
        let is_loop_view = from_choice
            || matches!(unspanned_value, Value::Var(src) if function.is_loop_step_view(*src));
        if (matches!(
            function.tp(v).base(),
            Type::Reference(_, _) | Type::Enum(_, true, _) | Type::Vector(_, _)
        ) || keyed_view)
            && let Some(cause) = self.views_to_materialise.get(&v).copied()
            // `@FR-E-Place` — the place of a write whose address stands: a copy would take the write.
            && !function.standing_places.contains(&v)
            // `@FR-B-View-Base` — a read out of a top-level constant has an `OpConstRef` root,
            // no variable; the walk names the anchor that stands for the constant store
            // (`Function::const_views`) as its container.
            && let Some(container) = if is_loop_view
                || function.const_views.contains(&cause.container)
            {
                Some(cause.container)
            } else {
                // `@FR-B-RefType-Return` — a call that answers a place reads out of its
                // argument, which a `&` parameter takes through a temp (`__ref_n = n.es`)
                // that names no container: the walk followed it, so its answer stands.
                base_container_var(unspanned_value, data).or_else(|| {
                    answers_a_place(data, function, unspanned_value).then_some(cause.container)
                })
            }
            // Every dep this binding carries names the container being disturbed — a VIEW
            // test, not an ownership one, and deliberately not the empty-deps proxy: what
            // makes the binding a view here is the walk's answer plus `base_container_var`,
            // and a dep would only be restating it.  A payload binding written
            // `if sh is Holder { inner }` carries NO dep where its `match` twin does, and one
            // with nothing to strip still has a mark to lift and emitters to steer, so both
            // must pass.  A binding whose deps name something ELSE is declined: that one is
            // not a view of what was disturbed.
            // A dep may also name what the container itself VIEWS: a capture read out of a
            // `match` subject's temp (`_match_subj_N = o.items`) borrows `o`, the subject's
            // source, which is the container one view out (`@FR-P-Cap-View`).
            // `@FR-I-Item`: a loop variable bound from `{id}#cur` may hold a parser dep on the
            // loop's temp (`_vector_N` or `_hash_scratch_N`) rather than on `cause.container`.
            // `@FR-B-Copy`: a dep THIS bind's value does not read is another bind's.  A body
            // local bound in two loops is one variable to the parser, which keeps the LAST
            // bind's deps; the `(B-Scope)` split comes later.  Declined on it, the first
            // loop's view of a container it empties stayed a view and read the released
            // child.  `LOFT_NO_OTHER_BIND_DEP=1` declines on it again.
            && (is_loop_view
                || function.tp(v).depend().iter().all(|d| {
                    *d == container
                        || function.tp(container).depend().contains(d)
                        || (!crate::keys::other_bind_dep_off()
                            && !unspanned_value.reads_var(*d))
                }))
        {
            let vname = function.name(v).to_string();
            let deps: Vec<u16> = function.tp(v).depend().clone();
            for d in deps {
                function.make_independent(v, d);
            }
            // The binding has stopped being a view, so the NEVER-FREE mark it was given as
            // one goes with the deps (@FR-O-Override marks a borrow; this is no longer one).
            // A `match`/`is` payload binding (`_mv_<field>_N`) is marked by the parser, and
            // stripping only the deps left it owning a store nothing released — one leaked
            // record per call on `--native`, measured.  Two facts, one statement: an owner
            // frees what it owns.
            // A witnessed local keeps its never-free mark: the witness is the one thing that
            // frees its stores (`@FR-O-Witness`, `witness::owner_witness_locals`).  Cleared, a
            // VALUE-BRANCH bind's rebind freed the store it displaced — the arm temp's, which the
            // temp's exit free released again — and a local rebound to a stored reference read
            // freed the record it borrowed.  A CAPTURED local's element copy is the exception
            // outside a value branch: it holds its copy itself, and the capture's record takes it.
            if function.owner_witness(v).is_none()
                || function.is_captured(v) && !super::witness::is_value_branch(unspanned_value)
            {
                function.clear_skip_free(v);
            }
            // ...and the VECTOR arm below gives it back, for a different fact: there the
            // local names a buffer that owns the store, so the clear must precede the set or
            // the local frees the buffer's store at scope exit.
            // A COLLECTION view needs the copy EMITTED, where a record view only needs its
            // dep stripped.  The record bind reads the deps at emit time and copies; the
            // collection bind decides copy-vs-view at PARSE time (`classify_vec_bind`'s
            // `depend().is_empty()`, the `(B-View-Base)` citation), which runs before this
            // pass, so a strip here arrives too late to be heard.  The buffer + refill is the
            // shape a whole-vector copy already takes (`ArmBind::CopyVector`): a `__lift_N`
            // that owns its store for the function's life and is refilled in place, so a
            // materialise inside a loop costs one store rather than one per iteration.
            // A KEYED payload binding is copied the same way through the keyed twin of the
            // refill, `OpReplaceKeyed` (loft#1664): a collection bind is decided at PARSE time,
            // so a scope-pass strip alone would leave the binding a view of a store its
            // subject no longer owns.
            if keyed_view && let Some(ktp) = keyed_type_id(self.database, data, function.tp(v)) {
                let tp = function.tp(v).without_deps();
                let tmp = self.materialise_buffer(function, &tp, v);
                super::capture_builds::note_materialised_backing(
                    &mut self.capture_build_backing,
                    v,
                    tmp,
                );
                function.set_skip_free(v);
                if crate::keys::captured_copy_backing() {
                    function.depend(v, tmp);
                }
                keyed_copy = Some((tmp, i32::from(ktp)));
            }
            if let Type::Vector(inner, _) = function.tp(v).base().clone() {
                let wrapper = data.vector_wrapper_name(&inner);
                if data.name_type(&wrapper, data.def(self.d_nr).source) != u16::MAX
                    && let Some(elem) = data.vector_element_type(&inner, self.database)
                {
                    let tp = Type::Vector(inner.clone(), Deps::none());
                    let tmp = self.materialise_buffer(function, &tp, v);
                    super::capture_builds::note_materialised_backing(
                        &mut self.capture_build_backing,
                        v,
                        tmp,
                    );
                    // The local NAMES the buffer; the buffer owns the store and frees it once
                    // at function exit.  Left owning, the local's own scope-exit `OpFreeRef`
                    // releases the buffer's store — harmless at function scope and fatal in a
                    // LOOP, where the next iteration refills a freed store and the read comes
                    // back poisoned (`rec=3735928559`).  This is the same borrow the snapshot
                    // witness takes, for the same reason (@FR-O-Borrow: naming a store is not
                    // owning it).
                    function.set_skip_free(v);
                    // …and its type says so.  A closure that captures the local takes the store
                    // over from the buffer it depends on (`backs_an_adopted_capture`); read as
                    // owning, the record released the copy and the frame released the buffer.
                    if crate::keys::captured_copy_backing() {
                        function.depend(v, tmp);
                    }
                    collection_copy = Some((tmp, i32::from(elem)));
                }
            }
            told = true;
            let fname = data.def(self.d_nr).original_name();
            // The container the ADVICE names is the one that was DISTURBED, carried on the
            // walk's own answer.  `cname` above is the one the binding's deps name, which the
            // strip needs and the sentence does not: for a binding that views two containers
            // they are different, and only one of them was reassigned.
            let cname = function.name(cause.container).to_string();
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
        // Companion to the !adopts_fresh_store (deep-copy) branch above for the
        // var-to-var deep-copy path.  When `Set(v, Var(src))` and
        // both are References to the same struct, codegen takes
        // `gen_set_first_ref_var_copy` (state/codegen.rs:1025-1033)
        // which OpConvRefFromNull + OpDatabase + OpCopyRecord
        // deep-copies src into a FRESH store owned by `v`.  This
        // path is hit by the I13 iterator protocol's hidden
        // `__iter_obj_N = c` setup (parser/collections.rs:209).
        // Strip v's declared deps so get_free_vars emits OpFreeRef.
        //
        // Through `base()` on both sides: `S?` is the same storage behind a nullability
        // marker (@FR-L-Null), and both emitters copy the nullable spelling of this bind
        // exactly as the dense one (`gen_set_first_ref_var_copy` reads `base()`).  Asked
        // bare, a nullable local reassigned from a value branch kept the join deps the parser
        // typed it with once the branch was written out per arm, and the per-arm copies
        // then read as borrows: an alias on both backends, where the dense twin copied.
        if let Value::Var(src) = unspanned_value
            && var_copy_owns(function, data, v, *src)
        {
            // @PLN130 F1 — this strip is LOAD-BEARING FOR NATIVE, which is why the obvious
            // narrowing does not work.  Skipping it when both sides are borrows fixes the
            // interpreter (probe 30 goes green) and BREAKS native (`len 0 want 3`, the same
            // destruction the other way round): the emptied deps are exactly what makes the
            // native generator materialise `_own_store_k` at the bind, so leaving them makes
            // native alias the container instead.  Measured, then reverted.
            //
            // The real fix therefore cannot be "stop promoting the borrow" — it has to
            // materialise at the BIND for both backends, which is what native already does
            // as a side effect of this strip. See @PLN130 § F1 + F2 design.
            let deps: Vec<u16> = function.tp(v).depend().clone();
            for d in deps {
                function.make_independent(v, d);
            }
        }
        // loft#1320 — a value joined from BRANCH ARMS whose tails are fn-ref `??` calls.  The
        // joined binding carries every arm's dep and so reads as a borrow, which is right for
        // the arm that hands back a caller's store and leaves the arm that MINTED with no
        // owner.  Give each such arm its own owner: rewrite the tail call into the BOUND
        // spelling on a temp declared in THIS statement's scope, so the branch borrows from
        // the temp and the temp frees by store identity against its one base (or, for a
        // record, owns unconditionally through `OpBindOrCopy`).  `(O-Complete)` asks for the
        // fact per binding, per path; this gives each path a binding.
        // A value BLOCK that ends in a local record (`t = { s }`) hands the binding that local as an
        // arm would, and `(B-Copy)` copies it the same way: without it the block spelling
        // aliased what the bare `t = s` copies.
        let rewritten_arms;
        // The arm bind reads whether this is the binding's first assignment (`first_set`).
        self.first_set = if was_in_scope { u16::MAX } else { v };
        let lift = self.lifts_arm_tails(value, v, function, data);
        let value: &Value = if lift {
            // In a block the temp is what the local names, as in an arm; bound to it straight,
            // the emitters copy the temp once more.
            let mut rw = if self.witnessed_copy(value, v, function, data) {
                v_block(
                    vec![value.clone()],
                    function.tp(v).without_deps(),
                    "place copy",
                )
            } else {
                value.clone()
            };
            // The temps live where the BINDING lives: a binding declared outside a loop and
            // re-Set inside it still names the arm's store after the loop, so a temp scoped
            // to the statement would be freed under it.
            let home = self.var_scope.get(&v).copied().unwrap_or(self.scope);
            // `(H-Materialise)` promises the author is TOLD when a view is copied out of its
            // container, and for a branch- or discharge-valued right-hand side the copy is
            // made here rather than by the deps strip above — so the report is owed here too.
            // Keyed on the lift actually TAKEN under the walk's gate, never on the walk's
            // answer alone: a sentence that asserts "writes through `c` no longer reach `v`"
            // over a binding that still aliases is worse than the silence it replaces.
            if self.lift_join_arm_tails(&mut rw, home, v, function, data)
                && !told
                && let Some(cause) = self.views_to_materialise.get(&v).copied()
            {
                let via = disturbance_via(data, &cause);
                report_materialised_view(
                    data,
                    cause.reported_cause(),
                    function.name(v),
                    function.name(cause.container),
                    &data.def(self.d_nr).original_name(),
                    via.as_deref(),
                    disturbance_site(data, self.d_nr, &cause),
                    self.copy_is_observable(v),
                    function.var_source(v),
                    function.was_loop_var(v),
                );
            }
            rewritten_arms = rw;
            &rewritten_arms
        } else if matches!(value.unspan(), Value::Tuple(_)) {
            let mut rw = value.clone();
            let home = self.var_scope.get(&v).copied().unwrap_or(self.scope);
            let tp = function.tp(v).clone();
            if self.lift_viewed_member_arms(&mut rw, Some(&tp), home, function, data) {
                rewritten_arms = rw;
                &rewritten_arms
            } else {
                value
            }
        } else {
            value
        };
        self.first_set = u16::MAX;
        // A branch JOIN hands over each arm's construction the way a single construction does
        // above: the binding adopts the one that ran, and the other arms' work-refs hold
        // nothing, so every one is disarmed (`construction_work_refs`).  Decided HERE, after the
        // arm lift, because the lift can turn the binding into a borrow of its per-arm temps —
        // `x = a ?? H {…}` lifts `a` — and then the binding releases nothing, so a work-ref
        // disarmed before the lift was released by nobody.  After it, this reads the same
        // ownership fact the drop hand-off reads once the statement is scanned.
        if delivered_work_ref(value, function, data).is_none()
            // @FR-O-Proxy asks free — the answer places the binding's hook and free as the
            // store's one claimant (the disarm above does the same for a single construction),
            // and the @FR-O-Override veto rides inside `proxy_says_owned` as one question.
            && function.proxy_says_owned(v)
            && drop_hook(function, v, data).is_some()
        {
            for w in construction_work_refs(value, function, data) {
                if w != v {
                    handoff_disarm.push(v_set(
                        w,
                        Value::Call(data.def_nr("OpNullRefSentinel"), vec![]),
                    ));
                }
            }
        }
        if first_binding {
            self.binding_now.push(v);
        }
        // The records this statement's prefix will release (below), known before the value is
        // scanned so the rebuild inside it does not release them a second time.
        let prefix_from = self.prefix_released.len();
        let built_before = captures_built_in_value(value, data);
        if !built_before.is_empty()
            && built_before
                .iter()
                .all(|(_, c)| self.owner_witness.contains_key(c))
        {
            self.prefix_released
                .extend(built_before.iter().map(|(rec, _)| *rec));
        }
        let outer_hoists = std::mem::take(&mut self.value_hoists);
        // The `_place` temp a compound write binds its place to once (`@FR-E-Asgn-Compound`,
        // `vi[f(1)] += 3`) reads and writes through that place: the element call it binds
        // addresses the live vector, as the write's own place does.  So does a `&` link
        // (`@FR-B-Ref-Write`), and the temp a `-> &T` body holds its answer in.
        self.place_operand = function.names_a_place(v)
            || data.def(self.d_nr).returned_ref && function.is_return_tail(v);
        let scanned = self.scan(value, function, data);
        self.place_operand = false;
        // `@FR-H-FreeTwice` — an arm of the value that reads a projection out of a lifted call
        // result leaves `v` naming that lift's store, which the lift's own free releases.
        let mut viewed = std::mem::replace(&mut self.value_hoists, outer_hoists);
        // `@FR-H-FreeTwice` — a BRANCH whose arm is a `?? return` chain hands the binding the
        // chain's `_ncr_N` temp, which the scan keeps at an outer scope and releases there: the
        // binding views it on that path, as it views a hoisted lift — its hook and free run only
        // where it names none of them (`r = if c { f() ?? return } else { g() ?? return }`,
        // released by the temp and again by `r`).
        // Only an ARM's chain: a chain bound by itself (`t = f()!`, `t = f() ?? return`) hands its
        // temp's record to the binding and releases the temp nowhere, so a guard on it would
        // release nothing.  `LOFT_NO_CHAIN_ARM_VIEW=1` leaves it out.
        fn ends_in_if(v: &Value) -> bool {
            match v.unspan() {
                Value::If(..) => true,
                Value::Block(bl) => bl.operators.last().is_some_and(ends_in_if),
                Value::Insert(ops) => ops.last().is_some_and(ends_in_if),
                _ => false,
            }
        }
        if ends_in_if(value)
            && !crate::env_once!(std::env::var_os("LOFT_NO_CHAIN_ARM_VIEW").is_some())
        {
            for t in branch_tail_vars(value) {
                if t != v
                    && function.label(t).starts_with("_ncr_")
                    && self.var_scope.contains_key(&t)
                    && !viewed.contains(&t)
                {
                    viewed.push(t);
                }
            }
        }
        // loft#2577's owner — a slot read off a call's tuple (`t0 = f().0`) binds the call to a
        // work ref and answers a view of it (`Parser::emit_nullable_slot_read`): the binding
        // views that owner as it views a hoisted lift, so its free runs only where it names
        // another store.
        if let Value::Block(bl) = value.unspan()
            && bl.name == "nullable_slot_read"
        {
            for d in bl.result.depend() {
                if d != v && function.label(d).starts_with("__ref_") && !viewed.contains(&d) {
                    viewed.push(d);
                }
            }
        }
        // @PLN239 P3 S3 — a `?? return` arm's chain temp the value hands `v` WHOLE is moved
        // into `v`: reset behind the bind, so `v` owns that store as it owns the other arms'
        // and releases it plainly, where it used to stand down wherever it named the temp's
        // store.  A witnessed local keeps the view (its witness releases).
        // `LOFT_NO_NCR_ARM_MOVE=1` keeps the view.
        // Only where every other arm hands `v` a fresh value: an arm that hands it another local
        // (`else { x }`) makes `v` a view there, which releases nothing (S5's mixed local); and a
        // captured `v` keeps the capture's own lowering (`insert_lift_let_go`).
        let tails = branch_tail_vars(value);
        if !crate::keys::env_set("LOFT_NO_NCR_ARM_MOVE")
            && !self.owner_witness.contains_key(&v)
            && !function.is_captured(v)
            // @FR-O-Proxy asks free — a local that an arm made a view (`if c { o.p } else { f()! }`)
            // releases nothing, so the temp keeps what it took.
            && (function.proxy_says_owned(v)
                || crate::env_once!(std::env::var_os("LOFT_NCR_MOVES_INTO_VIEW").is_some()))
            // A record's store moves; a text value is copied, its temp owns no store to hand on.
            && matches!(
                function.tp(v).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
            && tails.iter().all(|&t| function.label(t).starts_with("_ncr_"))
        {
            let mut moved = Vec::new();
            viewed.retain(|&t| {
                let taken = function.label(t).starts_with("_ncr_") && tails.contains(&t);
                if taken {
                    self.moved_temps.push((ov, t));
                    moved.push(t);
                }
                !taken
            });
            for t in moved {
                self.move_buffer_pairing(t, v);
            }
        }
        // `@FR-H-Move` — the owned-join `??` a bind took (`Parser::bind_moves_owned_join`)
        // moves into `v`: its subject temp and the compiler temps holding its defaults (a call
        // default's owner, a literal's work-ref) are reset behind the bind, so none of them
        // releases what `v` now owns.
        let moved_joins = moved_join_holders(value, function, data);
        viewed.retain(|t| !moved_joins.contains(t));
        self.keep_copied_arguments_buffer(v, &scanned, &moved_joins, function, data);
        for t in moved_joins {
            self.moved_join_vars.insert(t);
            if !self.moved_temps.contains(&(ov, t)) {
                self.moved_temps.push((ov, t));
            }
        }
        self.move_discharged_literals(v, ov, value, &scanned, function, data);
        // @PLN239 P3 S5 (A2) — an arm that reads a projection out of a lifted call (`d = if c {
        // mk(5).x } else { fresh(6) }`) leaves `d` naming the lift's store on that path, and `d`
        // owns what the other arms hand it.  The lift MOVES into `d` — reset behind the bind,
        // as a `?? return` arm's chain temp moves above — so `d` releases plainly on every path
        // (a rebind's displaced free, the scope end) instead of declining where it names the
        // lift.  Only a lift an arm's TAIL names (the lift, or a projection of it): a lift the
        // value merely reads (`np(mk(0))`, whose answer is a store of its own) is not `d`'s, and
        // moved it would leak.
        if self.owns_what_moves_in(v, function, data) {
            // A lift made for the arm's own call (`ident(V { … })`) is hoisted by nobody, and `v`
            // names its store on that path all the same.
            for t in branch_tail_vars(&scanned) {
                if t != v && !viewed.contains(&t) && function.is_lift_temp(t) {
                    viewed.push(t);
                }
            }
            viewed.retain(|&t| {
                let moves = is_movable_lift(t, function, data)
                    && arm_tail_names_store_of(&scanned, t, data);
                if moves {
                    self.moved_temps.push((ov, t));
                }
                !moves
            });
        }
        self.note_lift_viewers(v, &viewed);
        self.prefix_released.truncate(prefix_from);
        if first_binding {
            self.binding_now.pop();
        }
        // loft#1588 — the backings a tuple's vector members live in take the TUPLE's turn in the
        // sweep, just ahead of it.  Scanning the literal placed each one at its own temp
        // (`_vec_N`, D-heap-21), which for a REFILL is this statement rather than where the
        // tuple was declared; reading them after the scan is what lets this have the last word.
        if matches!(function.tp(v).base(), Type::Tuple(_))
            && let Some(now) = tuple_member_backings_of(value, function)
        {
            let mut now: Vec<u16> = now.into_values().collect();
            now.sort_unstable();
            for b in now {
                if let Some(bpos) = self.var_order.iter().position(|&x| x == b) {
                    self.var_order.remove(bpos);
                    let at = self.var_order.iter().position(|&x| x == v).unwrap_or(bpos);
                    self.var_order.insert(at, b);
                }
            }
        }
        // Flatten: if the scanned value is Insert([preamble..., final_call]),
        // hoist the preamble out so the IR becomes
        // Insert([preamble..., Set(v, final_call)]) instead of
        // Set(v, Insert([preamble..., final_call])).
        // This keeps Set(v, Call(...)) as a bare Call, which codegen's
        // gen_set_first_at_tos can handle correctly.
        // The scanned value may carry its source position: a `Span` around the `Insert` hid the
        // shape from the flatten (the `unspan` contract), so a call bound after an argument's
        // preamble reached the bind dispatch as `Set(v, Insert(…))` and never had its result
        // copied or adopted per `@FR-O-Move` — a callee answering its by-value parameter was
        // ALIASED and then freed as the local's own.  The position stays on the
        // final value.  Not where the scan already reads the value as a construction DELIVERED
        // through the call (`delivered_work_ref`, loft#1575's `s = me(Bx { … })`): the binding
        // adopts that work-ref's store and the work-ref is disarmed, so the bind must stay the
        // plain adopt — flattened, the split would copy and the disarmed store would leak.
        let delivered_in = delivered_work_ref(value, function, data);
        let delivered = delivered_in.is_some();
        // A value with no position hides nothing, and the same answer goes for it where `v` is
        // paired with that work-ref: its free is the pairing's to drop.
        let kept_whole = delivered_in.is_some_and(|w| self.literal_buffer.get(&w) == Some(&v));
        let scanned = match scanned {
            Value::Span(b)
                if !delivered && matches!(&b.1, Value::Insert(ops) if ops.len() >= 2) =>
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
        let (mut ls, mut set_value) = if let Value::Insert(mut ops) = scanned {
            if ops.len() >= 2 && !kept_whole {
                let final_val = ops.pop().unwrap();
                (ops, final_val)
            } else {
                (Vec::new(), Value::Insert(ops))
            }
        } else {
            (Vec::new(), scanned)
        };
        // loft#1106 — a NULLABLE heap local first-bound from a call whose return may
        // borrow an argument.  `S?` is `Optional(Reference(S))`, and the shape questions the
        // heap first-bind dispatch asks are asked against the BARE type, so the nullable
        // spelling of the same storage never reached the deps strip: the local kept the
        // argument's dep, read as a permanent borrow, and nothing freed the store the callee
        // minted on its other arm.  Both backends bind it through the runtime join guard,
        // which leaves the local owning a store either way — so the deps have to go, or the
        // free that guard exists to make correct is never emitted.
        //
        // The collection materialise decided above, emitted here because it wraps the SCANNED
        // right-hand side: `OpReplaceVector(buffer, <the view>, elem)` clears the buffer and
        // refills it from what the view names, and the local then binds the buffer.  Writes
        // through the local land in the copy, which is what `(B-View)`'s materialise means and
        // what the advice already told the author.
        if let Some((tmp, ktp)) = keyed_copy {
            let view = std::mem::replace(&mut set_value, Value::Null);
            set_value = Value::Insert(vec![
                Value::Call(
                    data.def_nr("OpReplaceKeyed"),
                    vec![view, Value::Var(tmp), Value::Int(ktp)],
                ),
                Value::Var(tmp),
            ]);
        }
        if let Some((tmp, elem)) = collection_copy {
            let view = std::mem::replace(&mut set_value, Value::Null);
            set_value = Value::Insert(vec![
                Value::Call(
                    data.def_nr("OpReplaceVector"),
                    vec![Value::Var(tmp), view, Value::Int(elem)],
                ),
                Value::Var(tmp),
            ]);
        }
        // Asked against `set_value`, the SCANNED right-hand side, not the raw one: `scan`
        // has just LIFTED any argument the @P290 bracket could not name into a temp, and the
        // witness the join resolves is that temp.  Read before the lift the same call answers
        // "no nameable witness" and the strip declines, while codegen — which only ever sees
        // the scanned form — emits the guard anyway.  Then the local owns a store with no
        // free: one leaked record per call on the minting arm, from the two readers of ONE
        // predicate disagreeing about which value they were reading.
        //
        // loft#1248 — and the same sentence for a bind from a CLOSURE call, which reaches
        // neither this strip's sibling above nor the `Value::Call` strip earlier in this
        // function: both are keyed on the call spelling that names its definition, and a
        // `CallRef` names a runtime value.  So a closure whose return may be its argument or
        // may be a store it minted kept the argument's dep, read as a permanent borrow, and
        // the minted arm's store was owned by nobody — one per call, to FRAME exit, which a
        // loop turns into the 65535-store ceiling.
        if crate::use_analysis::nullable_join_first_bind(
            data,
            self.d_nr,
            function.tp(v),
            &set_value,
        )
        .is_some()
            || crate::use_analysis::callref_join_first_bind(
                data,
                self.d_nr,
                function.tp(v),
                &set_value,
            )
            .is_some()
            // loft#2078 — an UNRESOLVED closure call: `OpBindFnRefResult` copies or adopts,
            // so the local owns either way and `@FR-O-Opaque`'s assumed borrow must not make
            // it an alias of the argument handed back (`@FR-B-Copy`).
            || (!function.is_argument(v)
                && !place_return_callref(function, &set_value)
                && crate::use_analysis::opaque_callref_record(
                    data,
                    self.d_nr,
                    function.tp(v),
                    &set_value,
                )
                .is_some())
        {
            let deps: Vec<u16> = function.tp(v).depend().clone();
            for d in deps {
                function.make_independent(v, d);
            }
        } else if let Some(base) = crate::use_analysis::callref_collection_join_base(
            data,
            self.d_nr,
            function.tp(v),
            &set_value,
        ) && !function.is_skip_free(v)
            && !function.is_argument(v)
        {
            // loft#1257 / loft#1320 — the COLLECTION twin of the strip above, and it goes
            // the other way: the dep STAYS, because it names the witness.  A collection has
            // no `OpBindOrCopy`, so the local may hold the caller's store or one the closure
            // minted, and only the store number can say which.  `get_free_vars` frees it by
            // identity at scope exit; a RE-Set of a named local releases the store it is
            // about to stop naming the same way, before the new value is computed.  A lift
            // temp gets no transition free: its only Set runs once per scope and the scope's
            // own exit already freed the slot.
            //
            // The witness is the store the base named AT THE BIND.  Where the base is
            // assigned once and this local has one base, the base variable itself still
            // names that store at every later free, so it is the witness.  Where it does not
            // — the base is reassigned in this function, or the local is bound at two sites
            // from two different bases — the witness is a SNAPSHOT of the base taken beside
            // the bind (`@FR-O-Latest`: the fact belongs to the assignment, and here it is
            // carried by a slot the way @PLN87's entry stash carries a rebindable
            // parameter's).  Comparing against the LIVE base instead freed a caller's store
            // on the other site's arm (sum 4034 for 12500), and against a base already
            // re-pointed it could free whatever store reused the slot; comparing against the
            // snapshot, two stale numbers still agree and decline.
            // A parameter with any `Set` is rebound after entry (its bind is the call), so
            // it cannot stand witness for the store it named at the bind.
            let base_rebound = function.is_argument(base) && self.assigned.contains(&base);
            let stable = !self.multi_assigned.contains(&base)
                && !base_rebound
                && self.callref_join_bases.get(&v).is_none_or(|b| b.len() <= 1);
            let w = if stable {
                function.rebind_orig(base).unwrap_or(base)
            } else {
                let wit = self.snapshot_witness_for(v, base, function);
                witness_snapshot = Some(v_set(wit, Value::Var(base)));
                wit
            };
            self.lift_join_witness.insert(v, w);
            // A re-Set releases the store it displaces, guarded the same way — where the slot
            // is LIVE.  A named local's earlier Set in the same scope chain left it live; a
            // lift temp's slot is live only if the temp was created outside the innermost
            // loop that re-runs this Set, since a temp inside it is freed at that loop body's
            // exit and would be freed twice.
            let slot_live = match self.lift_decl_depth.get(&v) {
                Some(&depth) => depth < self.loops.len(),
                None => true,
            };
            if was_in_scope && transition_free.is_none() && slot_live {
                transition_free = Some(Value::Call(
                    data.def_nr("OpFreeRefIfDistinct"),
                    vec![Value::Var(v), Value::Var(w)],
                ));
            }
        } else if self.callref_delivers_collection(function.tp(v), &set_value, data)
            // @FR-O-Proxy asks free — read negated, *"this still looks like a borrow"*:
            // stripping the deps is what makes `get_free_vars` emit the free, so the site is
            // a free site and consults @FR-O-Override like every other.
            //
            // ⚠ NOT [`crate::variables::Function::proxy_says_owned`] — the sibling strip site
            // above carries the reason: `!empty && !veto` asks whether there is a dep list to
            // strip, not whether the binding owns its store (@PLN155 phase 1).
            && !function.tp(v).depend().is_empty()
            && !function.is_skip_free(v)
            // And NOT for a MIXED binding, one another path assigns a borrow.
            // The deps this would strip are that other path's, not this delivery's: the two
            // arms share one binding, so declaring it the owner of this buffer also declares
            // it the owner of the store the borrow arm merely views, and the displacement
            // free then released it.  @FR-O-Complete says the fact is per BINDING and per
            // PATH; where one static site cannot be both, the rule names the direction —
            // a retained buffer is recoverable, a premature free is not.
            && !function.has_borrow_arm(v)
        {
            // A collection a closure hands back is DELIVERED — copied by the callee into the
            // buffer minted for that call — unless it is a raw view (`returns_borrowed_view`)
            // or a `Join`, which the two arms above own.  The type inherited from the callee
            // still names the ARGUMENT the tail borrowed before the delivery copied it, so the
            // local read as a borrow and the buffer was freed by nobody: `t = h(bag)` with
            // `h = fn(q: Bag) -> vector<integer> { q.items }` held one store per call.  The
            // binding owns the buffer; say so, and `get_free_vars` frees it (`@FR-O-Move`).
            //
            // `@FR-O-Complete`, `@FR-H-FreeTwice` — a binding ANOTHER assignment binds to a view
            // (`x = mk(1)`, `x: vector<T> = []`: the store belongs to the call's buffer or the
            // literal's temp) cannot also be declared this delivery's owner: one binding for
            // every path, so its displaced free would release the temp's store, and the temp
            // frees it again.  The delivery gets an owner of its own instead — a `__lift_N`
            // declared where the binding is — and the binding views it, as it views the rest.
            if self.multi_assigned.contains(&v) && crate::keys::callref_lift() {
                let home = self.var_scope.get(&v).copied().unwrap_or(self.scope);
                let tp = function.tp(v).with_deps(&Deps::none());
                let tmp = self.new_lift_var(function, &tp);
                self.var_scope.insert(tmp, home);
                self.lift_decl_depth.insert(tmp, self.loop_depth_at(home));
                let call = std::mem::replace(&mut set_value, Value::Null);
                set_value = Value::Insert(vec![v_set(tmp, call), Value::Var(tmp)]);
                // `@FR-O-Complete` — an append's guarded mint (`v += […]` while `v` is absent)
                // marks its backing never-free because the LOCAL frees whatever it names
                // (loft#1486).  A view of the lift frees nothing, so the backing releases its
                // own store again; it is null where the mint did not run.  Kept never-free, a
                // null pass's backing was released by nobody (N-Shape/2248's fn-ref append, on
                // C; the interpreter's frame exit hid it).  `LOFT_NO_LIFT_BACKING_FREE=1`.
                if !crate::env_once!(std::env::var_os("LOFT_NO_LIFT_BACKING_FREE").is_some()) {
                    for d in function.tp(v).depend().clone() {
                        if function.is_inline_ref(d) && function.is_skip_free(d) {
                            function.clear_skip_free(d);
                        }
                    }
                }
                function.depend(v, tmp);
            } else {
                let deps: Vec<u16> = function.tp(v).depend().clone();
                for d in deps {
                    function.make_independent(v, d);
                }
            }
        }
        // Prepend dependency initializations.
        let mut prefix = Vec::new();
        // `@FR-H-FreeTwice` — a local an earlier bind left naming a hoisted lift's store
        // (`Scopes::lift_viewers`) is released by this rebind only where it names none of them;
        // where it does, the lift frees that store and the local lets go of it (a bare `Null`,
        // which displaces nothing it owns).  Either way the local holds the sentinel when the
        // code generator's own displaced free runs, so that free has nothing left to release.
        // A tuple names no store of its own: the release of each member asks that member's
        // claimants.
        let lifts: Vec<u16> =
            if crate::keys::lift_view_guard() && !matches!(function.tp(v).base(), Type::Tuple(_)) {
                self.lift_viewers
                    .get(&v)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|&l| l != v)
                    .collect()
            } else {
                Vec::new()
            };
        if transition_free.is_none()
            && was_in_scope
            && !lifts.is_empty()
            && matches!(
                function.tp(v).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
            && !value.reads_var(v)
            && !value.reads_var(ov)
            // @PLN239 P3 S5 — @FR-O-Proxy asks free, as the let-go below asks it: a never-free
            // local (an owner witness's, `@FR-O-Witness`; a view) takes no displaced free from
            // the code generator (`bind_lowering::re_bind`'s `owned_ref`), so letting go of the
            // lift's store guards nothing and the Set overwrites the local anyway.
            // `LOFT_NO_LIFT_VIEW_NULL_SKIP=1` lets it go regardless.
            && (!function.is_skip_free(v) || crate::keys::env_set("LOFT_NO_LIFT_VIEW_NULL_SKIP"))
        {
            // No free of its own here: where `v` names a lift's store it lets go of it, and
            // anywhere else the code generator's displaced free — with the hand-over a
            // construction's work-ref makes — stays as it was (loft#2475).
            let distinct = data.def_nr("OpDistinctStore");
            transition_free = Some(Value::Insert(
                lifts
                    .iter()
                    .map(|&l| {
                        v_if(
                            Value::Call(distinct, vec![Value::Var(v), Value::Var(l)]),
                            Value::Null,
                            v_set(v, Value::Null),
                        )
                    })
                    .collect(),
            ));
        } else if transition_free.is_none()
            && was_in_scope
            && !lifts.is_empty()
            && matches!(
                function.tp(v).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
            // Only an OWNER: the displaced free runs for a local that owns its store, and a view
            // (`code = got!`, deps `[got]`) is never freed by it, so the lift keeps its store.
            // `LOFT_LIFT_LET_GO_VIEWS=1` lets a view's lift go too (the elaborator's `member`
            // then leaked one `Node` per field read).
            // @FR-O-Proxy asks free — whether the displaced free releases the lift's store; a
            // never-free local (`@FR-O-Override`) releases nothing, so its lift keeps the store.
            && !function.is_skip_free(v)
            && (function.tp(v).depend().is_empty()
                || crate::env_once!(std::env::var_os("LOFT_LIFT_LET_GO_VIEWS").is_some()))
            && !crate::env_once!(std::env::var_os("LOFT_NO_LIFT_LET_GO").is_some())
        {
            // The value reads `v` (`x = ex(x.code, x.tp)`), so `v` cannot let go before it is
            // computed, and the code generator's displaced free releases what the owner `v`
            // held after the bind.  Where that is a lift's store, the LIFT lets go of it instead, so the
            // store is released once (loft#2477).  `LOFT_NO_LIFT_LET_GO=1` keeps both frees.
            let distinct = data.def_nr("OpDistinctStore");
            transition_free = Some(Value::Insert(
                lifts
                    .iter()
                    .map(|&l| {
                        v_if(
                            Value::Call(distinct, vec![Value::Var(v), Value::Var(l)]),
                            Value::Null,
                            v_set(l, Value::Null),
                        )
                    })
                    .collect(),
            ));
        } else if !lifts.is_empty()
            && let Some(free) = transition_free.take()
        {
            let distinct = data.def_nr("OpDistinctStore");
            transition_free = Some(lifts.iter().fold(free, |inner, &l| {
                v_if(
                    Value::Call(distinct, vec![Value::Var(v), Value::Var(l)]),
                    inner,
                    v_set(v, Value::Null),
                )
            }));
        }
        // `@FR-H-Read` — the let-go below may read a lift that the value computed after it writes
        // for the first time (`r = if c { make(1) ?? return … }`), a slot nothing has written: such
        // a lift, in no scope yet, is null from its scope's head.
        // `LOFT_NO_LET_GO_ENTRY_INIT=1` leaves the read as it was.
        if transition_free.is_some()
            && !crate::env_once!(std::env::var_os("LOFT_NO_LET_GO_ENTRY_INIT").is_some())
        {
            let unwritten = lifts.iter().filter(|l| !lifts_in_scope.contains(l));
            self.entry_inits.extend(unwritten.copied());
        }
        // #316 — the ownership-transition free runs FIRST: before the dep
        // inits, the hoisted RHS preamble, and the Set itself, so the owned
        // store is released before any part of the new value is computed.
        if let Some(free) = transition_free {
            // `@FR-H-FreeTwice`, `@FR-O-Complete` — a store a frame TEMPORARY owns (the backing or
            // call buffer another assignment of `v` viewed) is that temporary's to release: the
            // displaced free declines while `v` still names it (`x: vector<T> = []` then
            // `x = fwd(none)`, a forwarding fn-ref whose declared return borrows `none`, freed
            // the literal's store and `__vdb_N` freed it again).
            let free = if crate::keys::view_temp_transition_guard() {
                let distinct = data.def_nr("OpDistinctStore");
                self.view_temps
                    .get(&v)
                    .into_iter()
                    .flatten()
                    .filter(|&&t| t != v)
                    .fold(free, |inner, &t| {
                        v_if(
                            Value::Call(distinct, vec![Value::Var(v), Value::Var(t)]),
                            inner,
                            Value::Null,
                        )
                    })
            } else {
                free
            };
            // `@FR-H-FreeTwice`, loft#2680 — the displaced store may be one of several record
            // constructions' work-refs' (`lt = TyVoid; if c { lt = TyRef {…} }; lt = …`): where
            // the free releases it here, at the rebind, whichever work-ref names it is disarmed
            // with it, so the frame's exit does not release it again.  ONLY where it releases:
            // the free above may be guarded (a lift, a view temporary) and decline, and a work-ref
            // disarmed beside a free that did not run is a store nobody releases.  A work-ref
            // naming another store keeps it.  Where the scan names the one construction it
            // disarms that itself.
            let temps: Vec<u16> = self
                .construction_temps
                .get(&v)
                .into_iter()
                .flatten()
                .copied()
                .filter(|&t| t != v)
                .collect();
            let free = if temps.is_empty() {
                free
            } else {
                disarm_at_release(free, v, &temps, data)
            };
            prefix.push(free);
        }
        // …and the witness snapshot is written AFTER it, so the free compares against the
        // store the PREVIOUS bind named and the snapshot then names this bind's base.
        if let Some(snap) = witness_snapshot {
            prefix.push(snap);
        }
        for d in depend {
            if d == v {
                continue;
            }
            if matches!(function.tp(d), Type::Text(_)) {
                prefix.push(v_set(d, Value::Text(String::new())));
            } else {
                prefix.push(v_set(d, Value::Null));
            }
            self.put_scope(d);
        }
        // loft#1128 — keep the runtime witness in step with what `v` now holds.  A call that
        // DELIVERS into the buffer (`v` at the callee's buffer position and the callee does
        // NOT adopt a fresh store) leaves `v` holding whatever it held, so the flag is left
        // alone; every other assignment sets it to the same @FR-O-Latest verdict `owned_refs`
        // records statically.
        let mut witness_update = match self.rbuf_witness {
            Some((buf, flag)) if buf == v && !delivers_into_buffer(value, v, ov, data) => {
                let owned = matches!(self.ref_rhs_ownership(value, data), RefRhs::Owned);
                Some(v_set(flag, Value::Boolean(owned)))
            }
            _ => None,
        };
        // loft#1200 — the per-local witness records SOLE ownership, which is a narrower
        // question than `owned_refs`'s.  An inline mint into a work-ref is `Owned` and still
        // not solely owned: the work-ref frees it too.  Only a MINTING CALL hands the local a
        // store nothing else names, so that is the one shape that sets the flag true.
        // By `ov` for the reason the guarded free above is: the map's keys are original vars.
        if let Some(&flag) = self.local_owns.get(&ov) {
            let sole = mints_a_store_the_target_does_not_hold(value, v, ov, data);
            witness_update = Some(match witness_update {
                Some(prev) => Value::Insert(vec![prev, v_set(flag, Value::Boolean(sole))]),
                None => v_set(flag, Value::Boolean(sole)),
            });
        }
        // loft#1515 — this copy is one of the per-path hand-offs, so record that it RAN, on the
        // side it stops.  That side's scope-end release reads the flag: on this path the other
        // side owns the resource, on the path that did not copy the stopped side owes its own.
        // A copy off a parameter into a witnessed local sets the local's flag on every path it
        // runs, branch or not: the witness names the copy and must not hook it.
        let stops_target = self.copy_flagged_on_target(function, data, v, value)
            || self.witnessed_copy_stops_itself(function, data, v, value);
        // A copy that takes a FLAGGED local's release takes its flag too, read before this
        // statement writes the source's: the record is not the destination's to release on
        // exactly the paths it was not the source's — a copy off a parameter made in a branch
        // arm and handed on after it, or a record a branch arm already handed to another copy.
        let inherited = match value.unspan() {
            Value::Var(src)
                if !stops_target
                    && *src != v
                    && *src != ov
                    && copy_moves_drop_from(function, data, v, *src, false) == Some(*src) =>
            {
                match (self.handed_off.get(src), self.handed_off.get(&v)) {
                    (Some(&from), Some(&to)) => Some(v_set(to, Value::Var(from))),
                    _ => None,
                }
            }
            _ => None,
        };
        let inherits = inherited.is_some();
        if let Some(write) = inherited {
            witness_update = Some(match witness_update {
                Some(prev) => Value::Insert(vec![prev, write]),
                None => write,
            });
        }
        if let Value::Var(src) = value.unspan()
            && (stops_target || self.per_path_pairs.contains(&(v, *src)))
            && let Some(stopped) = per_path_stops(function, data, v, *src)
            && let Some(&flag) = self.handed_off.get(&stopped)
        {
            witness_update = Some(match witness_update {
                Some(prev) => Value::Insert(vec![prev, v_set(flag, Value::Boolean(true))]),
                None => v_set(flag, Value::Boolean(true)),
            });
        }
        // `@FR-O-Latest` — assigning a flagged variable retires its hand-off: what it holds
        // from here on is its own to release, whichever arm ran before.  Except the copy that
        // has just set the variable's OWN flag, a copy off a parameter: what it holds from here
        // on is the caller's.
        if !stops_target
            && !inherits
            && !self.handle_views.contains(&v)
            && let Some(&flag) = self.handed_off.get(&v)
        {
            witness_update = Some(match witness_update {
                Some(prev) => Value::Insert(vec![prev, v_set(flag, Value::Boolean(false))]),
                None => v_set(flag, Value::Boolean(false)),
            });
        }
        // The buffer a call fills is assigned by it, with no `Set` of its own: it holds this call's
        // answer, whatever a copy moved out of it on an earlier pass of a loop (loft#2983).
        if let Some(b) = super::backings::call_buffer_of(value, function)
            && b != v
            && let Some(&flag) = self.handed_off.get(&b)
        {
            witness_update = Some(match witness_update {
                Some(prev) => Value::Insert(vec![prev, v_set(flag, Value::Boolean(false))]),
                None => v_set(flag, Value::Boolean(false)),
            });
        }
        // loft#1336 / @FR-O-Witness — keep the OWNER WITNESS naming exactly the store the
        // local minted and still holds.  Three shapes, read off the value being assigned:
        //
        // - the local MINTS and the value does not read it: release the witnessed store
        //   first (the store it is about to stop naming), then point the witness at what the
        //   local now holds;
        // - the local MINTS from a value that READS it (`c = mk(c.x)`, a materialised
        //   `x = x.inner`): @FR-O-Detach — the old store stays live until the value is
        //   computed, so the release comes AFTER the `Set`, and by store identity, because
        //   a callee that filled the store the local already owned displaced nothing;
        // - anything else — a view, a join, a null, a store somebody else owns: the local
        //   stops owning, so release the witnessed store where the local no longer names it.
        //   A view INTO the witnessed store (`x = x.inner` over an owned `x`) keeps it, and
        //   the witness keeps naming it, so scope exit still frees it exactly once.
        //
        // Identity, not a flag, so both backends read one fact from the IR and the two
        // sentinels — a witness that never took a store beside a local holding none — compare
        // EQUAL and release nothing.
        let mut witness_ops: Vec<Value> = Vec::new();
        // @FR-O-Latest — the HAND-OFF, and it comes FIRST.  A closure build in this value
        // makes the record the owner of the store its capture names AT THE BUILD, so from
        // here the frame owes nothing for it and the witness gives it up — a clear, never a
        // free: `free_named`'s cascade owns it now.  Ahead of the guarded release below,
        // because for an INLINE closure argument the capture and the target are the SAME
        // local (`s = build(|i| { s.a + i })`): the record adopts the old store and the local
        // moves to a new one in one statement, so a release asked before the clear would free
        // the store the record has just taken.  That is `@FR-O-Detach` in ownership clothing,
        // and it is what made dropping the veto answer `a=1` where `a=2` is right.
        let built_here = captures_built_in_value(value, data);
        // ...and the record this build is about to OVERWRITE gives up what it already holds.
        // A build inside a loop reaches the same work-ref every pass and `OpDatabase` records
        // into the store it already names, so the capture slot is rewritten and the store it
        // held is orphaned — a 5-pass loop kept four (loft#1388).  `free_named`'s cascade is
        // the adopted store's releaser, so freeing the record here is what hands it back; on
        // the first pass the work-ref is `Null` and this is a no-op.
        //
        // Gated on EVERY capture in the build having a witness, and that gate is the whole
        // soundness argument: a capture without one is still owned by the FRAME, so the
        // cascade and the frame would free one store between them.  Measured exactly there —
        // a VECTOR capture can hold no witness (`heap_def_nr` is `None` for a vector, so the
        // record-typed witness variable cannot be made), and with the release ungated its
        // loop answered `1,2` where `4,5` is right, on `--native` alone.  `@FR-O-Derived`: one
        // decision, one home.
        if !built_here.is_empty()
            && built_here
                .iter()
                .all(|(_, c)| self.owner_witness.contains_key(c))
        {
            for (rec, c) in &built_here {
                // loft#2131 — an OWNER slot still naming the store its capture holds goes back
                // to the frame's holder first, and leaves the record: the local is not done
                // with it, and this build hands it to the new record again.  Released with the
                // record, the next pass read a freed store wherever the local was not
                // reassigned between the builds.
                if let Some(give_back) = self.owner_slot_give_back(function, data, *rec, *c) {
                    prefix.push(give_back);
                }
                // `@FR-L-CapOwn` — the record gives up what it adopted through its own
                // cascade, emitted here; the store free releases only the record.
                // `@FR-H-FreeTwice` — the `(L-CapKeep)` snapshot of the fn-ref being rebound
                // (`__fkeep_N = g`, taken before this statement) still names the record released
                // here, and its check after the build releases what no live name holds: the
                // record again, once the build has minted a new one (O-Witness
                // `rebuilt_reassigned`, strict stores).  It lets go of the record first — ahead
                // of the hook, so the cascade stays next to the free it belongs to.
                if let Some(f) = self.pending_fkeep
                    && crate::keys::fkeep_rebuild_detach()
                {
                    let closure = Value::Call(data.def_nr("OpFnRefClosure"), vec![Value::Var(f)]);
                    prefix.push(v_if(
                        Value::Call(
                            data.def_nr("OpDistinctStore"),
                            vec![closure, Value::Var(*rec)],
                        ),
                        Value::Null,
                        v_set(f, Value::Null),
                    ));
                }
                if let Some(hook) = super::drops::drop_hook(function, *rec, data) {
                    prefix.push(hook);
                }
                prefix.push(call("OpFreeRef", *rec, data));
            }
        }
        // loft#1628, `@FR-H-Drop` — a REBIND of a witnessed local that still holds a record it took
        // over from a plain local (`x: H = s.h ?? b; …; x = mk(9)`) displaces THAT record, whose
        // lease `(H-Move)` gave to `x`: its hook runs here, after the new value has landed, and
        // the local's `__hoff_` flag keeps its scope-end hook from running it a second time.  The
        // store is still freed at the local's scope end, with its call buffer, exactly as before.
        if was_in_scope && self.owner_witness.contains_key(&v) {
            for h in self.witness_aliases.get(&v).cloned().unwrap_or_default() {
                let Some(hook) = drop_hook(function, h, data) else {
                    continue;
                };
                let held = function.add_temp_var(
                    &format!("__hdsp_{}_{}", function.name(v), function.name(h)),
                    &Type::Boolean,
                );
                self.var_scope.insert(held, 0);
                self.var_order.push(held);
                let flag = self.mint_handoff_flag(function, h);
                prefix.insert(
                    0,
                    v_set(
                        held,
                        Value::Call(data.def_nr("OpEqRef"), vec![Value::Var(v), Value::Var(h)]),
                    ),
                );
                witness_ops.push(v_if(
                    Value::Var(held),
                    v_if(
                        Value::Var(flag),
                        Value::Null,
                        Value::Insert(vec![hook, v_set(flag, Value::Boolean(true))]),
                    ),
                    Value::Null,
                ));
            }
        }
        // loft#1628, `(H-Move)` — the frame's own locals a witnessed local may ALIAS: a value
        // branch whose arm is a plain local hands that local's record over as it is, so at a
        // return of `v` it is that local's record the caller takes.  Read at the return by
        // [`return_moved_holders`].
        if self.owner_witness.contains_key(&v) {
            let mut arms = Vec::new();
            crate::use_analysis::join_var_arms(value, &mut arms);
            for h in arms {
                // @FR-O-Proxy asks free — a holder recorded here has its hook RUN at a rebind of
                // `v` and guarded at a return, so only a local that owns its record may be one:
                // a view arm (`__ncc_N` over `s.h`) holds no lease, and running its hook would
                // release the container's member.  The @FR-O-Override veto rides inside
                // `proxy_says_owned` as one question.
                if h != v
                    && !function.is_argument(h)
                    && matches!(function.tp(h).base(), Type::Reference(_, _))
                    && function.proxy_says_owned(h)
                {
                    let slot = self.witness_aliases.entry(v).or_default();
                    if !slot.contains(&h) {
                        slot.push(h);
                    }
                }
            }
        }
        // loft#2697, `@FR-O-Move`, `@FR-O-Owner` — a renamed return buffer handed to a call as
        // its buffer, where the call answers a LIFTED argument whole (`x = id(mk(n))`, lowered
        // `__lift_1 = mk(n); x = id(__lift_1, x)`), binds that answer as it is: `x` names the
        // lift's store (asked of the SCANNED value, whose argument is lifted by now).  The
        // buffer releases what it holds — its rebind's displaced free, or the return hands it
        // out — and the lift's exit free, keyed on `x`, released it a second time once a rebind
        // had moved `x` on.  So the store MOVES, as a delivered literal's
        // does: the lift is reset to null behind the bind.  A witnessed local releases through
        // its witness, which this does not reach.  `LOFT_NO_LIFT_DELIVERED_MOVE=1` keeps the
        // lift's free.
        if crate::keys::lift_delivered_move()
            && !self.owner_witness.contains_key(&v)
            && crate::bind_lowering::is_promoted_return_buffer(data, self.d_nr, function, v)
            && let Some(lift) = delivered_lift(&set_value, function, data, v)
        {
            self.moved_buffer = Some((ov, lift));
        }
        if let Some(&w) = self.owner_witness.get(&v) {
            let kind = self.witness_kind(value, v, ov, function, data);
            let kind = self.kind_past_moved_literals(kind, v, ov, &set_value, function, data);
            let plain_release = release_witness(w, self.witness_hook(function, data, v, w), data);
            let guarded_release = v_if(
                Value::Call(
                    data.def_nr("OpDistinctStore"),
                    vec![Value::Var(w), Value::Var(v)],
                ),
                plain_release.clone(),
                Value::Null,
            );
            let local_projection_apart = matches!(kind, WitnessSet::Other)
                && !crate::env_once!(
                    std::env::var_os("LOFT_NO_WITNESS_LOCAL_PROJECTION").is_some()
                )
                && crate::use_analysis::projection_container_var(data, value).is_some_and(|r| {
                    r != v
                        && r != ov
                        && !function.is_argument(r)
                        && self
                            .witness_reach_of(data, v, ov)
                            .is_some_and(|reach| !reach.contains(&r))
                });
            match kind {
                // `(H-Drop)`: the record a reassignment displaces is released AFTER the new
                // value has been computed — so a mint releases what the witness held exactly as
                // a mint that reads the local does.  Every copy into a witnessed local lands in
                // a fresh store (`(O-Witness)`), so the witness never names the new value's store
                // and the release is plain (@PLN239 P3 S2): no store-identity test.  The store
                // records read the same fact off the writers' reset before every such copy
                // (`store_records::eval`'s `reset_copies_fresh`).
                // `LOFT_NO_WITNESS_PLAIN_MINT=1` guards it again.
                WitnessSet::Mint | WitnessSet::MintReading => {
                    self.transfer_lift_to_witness(&set_value, data);
                    witness_ops.push(if crate::keys::env_set("LOFT_NO_WITNESS_PLAIN_MINT") {
                        guarded_release
                    } else {
                        plain_release
                    });
                    witness_ops.push(witness_points_at(w, v, data));
                }
                // @PLN239 P3 S5 (A2) — a rebind to NULL leaves `v` naming no store, so the
                // witness never names `v`'s and what it holds is displaced (`@FR-H-Drop`, a
                // rebind to null): released plainly, no store-identity test.  Every other view
                // keeps the test until the classifier knows whether it lands inside the store
                // the witness holds.  `LOFT_NO_WITNESS_NULL_PLAIN=1` guards it again.
                WitnessSet::Other
                    if is_null_rebind(value, data)
                        && !crate::env_once!(
                            std::env::var_os("LOFT_NO_WITNESS_NULL_PLAIN").is_some()
                        ) =>
                {
                    witness_ops.push(plain_release);
                }
                // @PLN239 P3 S5 (A2) — a projection of the local ITSELF (`x = x.next`): every
                // projection op answers a place in its container's store
                // (`use_analysis::is_projection_op`), and the witness is the sentinel or holds the
                // store `x` names (`@FR-O-Witness`).  So `x` lands in the witness's store unless
                // the projection answered null, which moves it off: a null test of the local
                // decides what the store-identity test did.  `LOFT_NO_WITNESS_SELF_PROJECTION=1`
                // keeps the identity test.
                WitnessSet::Other
                    if crate::use_analysis::projection_container_var(data, value)
                        .is_some_and(|r| r == v || r == ov)
                        && matches!(value.unspan(), Value::Call(..))
                        && !crate::env_once!(
                            std::env::var_os("LOFT_NO_WITNESS_SELF_PROJECTION").is_some()
                        ) =>
                {
                    witness_ops.push(v_if(
                        Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(v)]),
                        Value::Null,
                        plain_release,
                    ));
                }
                // @PLN239 P3 S5 (A2) — a projection of a PARAMETER (`s = c[5]`): it lands in the
                // store the parameter names, which the caller made before this frame ran, and
                // the witness holds only a store a mint of `v` made in this frame
                // (`@FR-O-Witness`).  So the two stores differ, and a projection that answered
                // null names none: what the witness holds is displaced, released plainly.  A
                // hidden parameter (`__retbuf`, `__ref_*`) is a hand-over the frame may place its
                // own values in, so it keeps the test.  `LOFT_NO_WITNESS_PARAM_PROJECTION=1`
                // keeps the identity test.
                // @PLN239 P3 S5 (A2) — a projection of another LOCAL (`x = o.f`): it lands in
                // `o`'s store.  The witness holds a store a mint of `v` made, fresh
                // (`@FR-O-Witness`), so `o` names it only if `o` took it from `v`: a value of `v`,
                // or of a local that did, flowed into `o` (`witness_reach_of`).  Where none can,
                // the stores differ and the release is plain.
                //  `LOFT_NO_WITNESS_LOCAL_PROJECTION=1` keeps the identity test.
                WitnessSet::Other if local_projection_apart => {
                    witness_ops.push(plain_release);
                }
                WitnessSet::Other
                    if crate::use_analysis::projection_container_var(data, value)
                        .is_some_and(|r| is_user_parameter(function, r))
                        && !crate::env_once!(
                            std::env::var_os("LOFT_NO_WITNESS_PARAM_PROJECTION").is_some()
                        ) =>
                {
                    witness_ops.push(plain_release);
                }
                WitnessSet::Other => {
                    // loft#2699, `@FR-O-Witness`, `@FR-O-Owner` — a `??` in a LOOP whose local
                    // outlives the pass: on the run that takes the subject temp's store the local
                    // views it, and the temp releases it at its re-entry, which comes BEFORE the
                    // next pass's value reads the local (`for … { x = alt(x) ?? x }` read a freed
                    // store).  So the temp hands that store to the witness, which releases it after
                    // the value that displaces it is computed, and is reset behind the bind.
                    // `LOFT_NO_NCC_WITNESS_HANDOVER=1` leaves it the temp's.
                    // Only a temp that OWNS its store hands it over: a projection subject views
                    // its container and is never freed (`@FR-O-Override`).  And only where the
                    // value reads the local: otherwise nothing reads it between the re-entry free
                    // and the rebind, and the temp's release stands.
                    let hand_over = if crate::keys::ncc_witness_handover()
                        && (value.reads_var(v) || value.reads_var(ov))
                        && let Some(t) = super::witness::coalesce_subject_temp(value, function)
                        // @FR-O-Proxy asks free — the temp's store moves to the witness, which
                        // frees it; a viewing subject stays the temp's (@FR-O-Override above).
                        && function.proxy_says_owned(t)
                        && let Some(&loop_scope) = self.loops.last()
                        && self.var_scope.get(&v).is_some_and(|&vs| vs < loop_scope)
                    {
                        Some(t)
                    } else {
                        None
                    };
                    // @PLN239 P3 S6 (A2) — a view whose store the compiler cannot place leaves
                    // the witness as it is: what it holds goes at the next owning assignment, a
                    // null rebind, a plain release or the scope's end (`@FR-O-Witness`).
                    // Holding is never earlier than the store-identity test, so no value still
                    // in the store loses it.  It is later, which two readers see, so those keep
                    // the test: a drop hook runs at the displacement (`@FR-H-Drop`), and a
                    // captured local or the hand-over repoints the witness.  A returned local
                    // needs nothing: its return copies a view into the caller's buffer and the
                    // witness is released at the exit, and a mint before the return released
                    // what the witness held.
                    // `LOFT_NO_WITNESS_HOLD=1` keeps the test.
                    let holds = hand_over.is_none()
                        && !crate::env_once!(std::env::var_os("LOFT_NO_WITNESS_HOLD").is_some())
                        && self.witness_hook(function, data, v, w).is_none()
                        && !function.is_captured(v)
                        && !function.is_captured(w);
                    if !holds {
                        witness_ops.push(guarded_release);
                    }
                    if let Some(t) = hand_over {
                        let same = v_if(
                            Value::Call(
                                data.def_nr("OpDistinctStore"),
                                vec![Value::Var(v), Value::Var(t)],
                            ),
                            Value::Boolean(false),
                            Value::Boolean(true),
                        );
                        let not_null =
                            Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(v)]);
                        witness_ops.push(v_if(
                            v_if(not_null, same, Value::Boolean(false)),
                            Value::Insert(vec![
                                witness_points_at(w, v, data),
                                Value::Call(data.def_nr("OpInitRefSentinel"), vec![Value::Var(t)]),
                            ]),
                            Value::Null,
                        ));
                    }
                }
                // The witness takes the store only where no temp of the choice holds it: the
                // call made it into a null buffer, and the local is its one name (the
                // self-hosted elaborator's `member`, `x = match … { … expression(…) … }`).
                WitnessSet::MintUnless(temps) => {
                    witness_ops.push(guarded_release);
                    let distinct = data.def_nr("OpDistinctStore");
                    let cond = temps
                        .iter()
                        .map(|&t| Value::Call(distinct, vec![Value::Var(v), Value::Var(t)]))
                        .reduce(|a, b| v_if(a, b, Value::Boolean(false)))
                        .unwrap_or(Value::Boolean(true));
                    let not_null =
                        Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(v)]);
                    witness_ops.push(v_if(
                        v_if(not_null, cond, Value::Boolean(false)),
                        witness_points_at(w, v, data),
                        Value::Null,
                    ));
                }
            }
        }
        // `@FR-B-View` — a local bound ONCE to a projection of a lifted call result
        // (`own = mk(n).bounds`: `__lift_1 = mk(n); own = OpGetField(__lift_1, …)`) views the
        // lift's store, which the lift releases.  The parser typed it before the lift existed,
        // as an owner, and both freed the store (`@FR-H-FreeTwice`).  A local bound again keeps
        // its type: another bind may own.  `LOFT_NO_LIFT_PROJECTION_VIEW=1` keeps it owning.
        // @FR-O-Proxy asks copy — view or owner; adding the dep authorises no free.
        if !self.multi_assigned.contains(&ov)
            && !lift_projection_view_off()
            && function.tp(v).depend().is_empty()
            && crate::data::is_dbref(function.tp(v).base())
            && let Some(root) = lifted_view_root(&set_value, data)
            && root != v
            && root < function.count()
            && function.is_lift_temp(root)
        {
            function.depend(v, root);
            // A closure that captured `v` took the lift's store: where its build may not run, the
            // frame's release asks the record (loft#3125).
            super::capture_builds::note_materialised_backing(
                &mut self.capture_build_backing,
                v,
                root,
            );
        } else if self.multi_assigned.contains(&ov)
            && crate::data::is_dbref(function.tp(v).base())
            && let Some(root) = call_view_root(&set_value, data)
            && root != v
            && root < function.count()
            && function.is_lift_temp(root)
        {
            // Bound again elsewhere, the local keeps its owning type; on THIS bind it names the
            // lift's store, so its own frees decline while it does (`lift_viewers`).
            self.note_lift_viewers(v, &[root]);
        }
        // A KEPT local (loft#1522's veto: it adopted a construction buffer's store, which the
        // buffer releases) frees nothing at a rebind.  Since a projection rebound into it is
        // copied (`bind_lowering`'s kept copy), it can also hold a store of its own, and a
        // rebind dropped that copy (`cond = mc.cond` then `cond = NdIf { a: cond!, … }`).  The
        // store it held is released after the new value lands, unless it is the buffer's or
        // the one the local holds now.  `LOFT_NO_KEPT_DISPLACED_FREE=1` drops it as before.
        let kept = if released_ahead {
            None
        } else {
            self.kept_displaced_free(v, was_in_scope, &set_value, function, data)
        };
        let displaced = match (displaced, kept) {
            (d, None) => d,
            (None, Some((pre, post))) => Some((pre, post)),
            (Some((mut pre, mut post)), Some((p2, q2))) => {
                pre.extend(p2);
                post.extend(q2);
                Some((pre, post))
            }
        };
        if prefix.is_empty()
            && ls.is_empty()
            && witness_update.is_none()
            && witness_ops.is_empty()
            && displaced.is_none()
            && handoff_disarm.is_empty()
        {
            Value::Set(v, Box::new(set_value))
        } else {
            // The snapshot of the displaced record is taken FIRST — before the transition
            // free releases its store and before any part of the new value is computed —
            // and its hook runs LAST, after the new value has landed, so a right-hand side
            // that reads the old value (`s = grow(s)`) still finds the resource live.
            let (mut all, post) = match displaced {
                Some((pre, post)) => (pre, post),
                None => (Vec::new(), Vec::new()),
            };
            all.append(&mut prefix);
            all.append(&mut ls);
            all.push(Value::Set(v, Box::new(set_value)));
            // loft#1513 — the moment the binding has adopted the construction's store, the
            // work-ref that delivered it stops naming it, so its scope-end free cannot race
            // the binding's hook.
            all.extend(handoff_disarm);
            // The witness's release BEFORE the flag writes: a guarded release is of the record
            // the local held before this Set, and its hook reads THAT record's `__hoff_` flag,
            // which the writes below set or retire for the record the local holds now.
            all.append(&mut witness_ops);
            all.extend(witness_update);
            all.extend(post);
            Value::Insert(all)
        }
    }

    /// #316 — classify the (pre-scan) RHS of a `Set` into Reference var `v`.
    /// Only two shapes are provably OWNED: a user-fn call whose declared
    /// return carries no visible-attribute dep (the callee materialises /
    /// owns its result), and a same-struct `Var` copy (codegen deep-copies
    /// both first assignment and reassignment).  A `Block` whose result type
    /// carries deps is a view — unless a dep names `v` itself (the new value
    /// might point into the store about to be freed).
    /// The free-side owned-vs-view verdict for a Reference reassignment RHS,
    /// read from the CANONICAL `ownership_of` oracle (`@FR-O-Oracle` — the last
    /// per-site ownership re-derivation, folded onto the one fact the delivery
    /// side already reads).  Owned → track the var as owned.  Borrowed AND Join →
    /// View: a reassignment whose new value is a borrow OR a runtime join
    /// DISPLACES the var's prior owned store (freed by the #316 transition-free),
    /// and the var must NOT be tracked as owned afterward (a join might be a
    /// borrow — tracking it owned would over-free the NEXT transition).  So Join
    /// folds to View, not "don't-track" — the p462 conditional
    /// `chosen = t[i] ?? m_none()` reassign needs the prior-store free.
    /// loft#854 — the memoised form. `ownership_of` recomputes the whole-function
    /// summary per question; `scan_set` asks once per assignment, which made a
    /// function with n assignments cost n whole-function walks.
    fn ref_rhs_ownership(&mut self, value: &Value, data: &Data) -> RefRhs {
        let d_nr = self.d_nr;
        let defs = self
            .fn_defs
            .get_or_insert_with(|| crate::use_analysis::function_defs(data, d_nr));
        match crate::use_analysis::ownership_of_with(data, d_nr, value, defs) {
            // `Unknown` keeps `Owned`'s answer here (@PLN155 phase 2): to DECLINE instead,
            // this site would need a third `RefRhs` — "do not decide" — and every consumer of
            // `RefRhs` an arm for it.  That is phase 2b's question, not a transcription.
            crate::use_analysis::Own::Owned | crate::use_analysis::Own::Unknown => RefRhs::Owned,
            crate::use_analysis::Own::Borrowed { .. } | crate::use_analysis::Own::Join { .. } => {
                RefRhs::View
            }
        }
    }

    /// Does binding this fn-ref call hand the binding a collection store of its own — one the
    /// callee COPIED into the buffer minted for this call, or minted outright?  False for a
    /// call that is not a resolved, capture-free fn-ref, for a callee answering a raw VIEW of
    /// its argument (a keyed field, an index read — `returns_borrowed_view`), and for a `Join`,
    /// whose owner is decided per execution by the arms above.  The fallback is *"keep the
    /// borrow"*: a shape this cannot read costs the leak it already had, never a free of the
    /// caller's store.
    fn callref_delivers_collection(&self, tp: &Type, value: &Value, data: &Data) -> bool {
        let base_tp = tp.base();
        if !(matches!(base_tp, Type::Vector(_, _)) || crate::parser::vectors::is_keyed(base_tp)) {
            return false;
        }
        let Value::CallRef(v_nr, _) = value.unspan() else {
            return false;
        };
        let d_nr = match self.fnref_target.get(v_nr).copied() {
            Some(d) if d != u32::MAX => d,
            _ => return false,
        };
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        // The `["??"]` marker is the callee's own word that its return is a `Join` — the
        // buffer on one arm, the argument on the other — so it is excluded by name as well
        // as by the oracle's verdict.
        def_body.code != Value::Null
            && !def.returns_borrowed_view()
            && !def.returned().depend().contains(&u16::MAX)
            && !crate::use_analysis::callref_capture_blocks(data, self.d_nr, value)
            && !matches!(
                crate::use_analysis::ownership_of(data, self.d_nr, value),
                crate::use_analysis::Own::Join { .. }
            )
    }

    /// The witness SLOT for a collection local bound from a closure's `Join` return where the
    /// base variable cannot stand witness itself — one per local, written beside every bind
    /// of that local from that bind's base.  A borrow of the base's type (never freed, never
    /// allocated for), homed where the local lives so it is readable at every free of it.
    fn snapshot_witness_for(&mut self, v: u16, base: u16, function: &mut Function) -> u16 {
        if let Some(&w) = self.snapshot_witness.get(&v) {
            return w;
        }
        self.lift_counter += 1;
        let name = format!("__wit_{}", self.lift_counter);
        let tp = function.tp(base).base().with_deps(&Deps::frame1(base));
        let wit = function.add_temp_var(&name, &tp);
        function.set_skip_free(wit);
        let home = self.var_scope.get(&v).copied().unwrap_or(self.scope);
        self.var_scope.insert(wit, home);
        self.var_order.push(wit);
        self.lift_vars.push(wit);
        self.snapshot_witness.insert(v, wit);
        wit
    }
}

/// The capture variables a value's closure BUILDS write into their record.
///
/// The record owns the store each names from the build on (`free_named`'s cascade is its
/// releaser), so a capture with an owner witness gives that store up there.  Read off the
/// VALUE rather than the statement, because an INLINE closure argument builds inside the very
/// assignment that moves the local on.
fn captures_built_in_value(value: &Value, data: &Data) -> Vec<(u16, u16)> {
    let set_dbref = data.def_nr("OpSetDbRef");
    fn walk(node: &Value, set_dbref: u32, out: &mut Vec<(u16, u16)>) {
        if let Value::Call(d, args) = node.unspan()
            && *d == set_dbref
            && let (Some(Value::Var(rec)), Some(Value::Var(c))) = (
                args.first().map(Value::unspan),
                args.get(2).map(Value::unspan),
            )
        {
            out.push((*rec, *c));
        }
        node.unspan()
            .for_each_child(&mut |c| walk(c, set_dbref, out));
    }
    let mut out = Vec::new();
    walk(value, set_dbref, &mut out);
    out
}

/// Does this call DELIVER its result into `v`'s existing store?
///
/// The complement of [`displaces_owned_through_fresh_callee`] on the same two facts: `v` sits
/// at the callee's hidden buffer position AND the callee does not adopt a fresh store, so it
/// writes through the buffer it was handed.  `v` then holds exactly what it held before, which
/// is why the runtime ownership witness must be left UNCHANGED rather than recomputed from the
/// call's return (loft#1128).
fn delivers_into_buffer(value: &Value, v: u16, ov: u16, data: &Data) -> bool {
    let Value::Call(fn_nr, args) = value.unspan() else {
        return false;
    };
    let def = data.def(*fn_nr);
    if def.return_adopts_fresh_store() {
        return false;
    }
    let Some(buf_idx) = def.hidden_return_buffer_attr() else {
        return false;
    };
    args.get(buf_idx)
        .is_some_and(|a| matches!(a.unspan(), Value::Var(w) if *w == v || *w == ov))
}

/// #316 — what kind of store does the RHS of a `Set` into a Reference var
/// yield?  Derived from the `ownership_of` oracle (`@FR-O-Oracle`): `Own::Owned`
/// maps to `Owned`, `Borrowed`/`Join` to `View` — the oracle's `_ => Owned`
/// fallback means there is no third "unprovable" case at this site.
enum RefRhs {
    /// A store the variable will own (safe to free on a later transition).
    Owned,
    /// A borrowed view into someone else's store (must never be freed).
    View,
}

/// The work-ref a `tuple_unbox` block binds the unboxed record to, or `None` for any other
/// value.
fn unbox_work_ref(value: &Value) -> Option<u16> {
    match value.unspan() {
        Value::Block(b) if b.name == "tuple_unbox" => {
            match b.operators.first().map(Value::unspan) {
                Some(Value::Set(w, _)) => Some(*w),
                _ => None,
            }
        }
        _ => None,
    }
}

/// `LOFT_NO_UNBOX_MEMBER_DEPS=1` — the scope pass's half of the switch the parser reads
/// (`Parser::unboxed_member_types`).
fn unbox_member_deps_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_UNBOX_MEMBER_DEPS").is_some())
}

/// `LOFT_NO_MULTI_FIRST_WRITES_OUT=1` (STORE_RECORDS.md § The checks): the first bind of a
/// multiply-assigned record local from a value branch keeps the per-arm lift it borrows — the
/// re-free the store records must then report.
fn multi_first_writes_out_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_MULTI_FIRST_WRITES_OUT").is_some())
}

/// Does every arm of the value branch `value` end in a bare variable?
///
/// An arm that is itself a `??` is not one (`@FR-O-Complete`): its `__ncc_N` and its
/// default's work-ref are a join the run settles, so the bind keeps the value form.  Written
/// out with the bind, the closure build that captures the local lost the hand-off of that
/// `??`'s stores, and the frame freed them under the escaping closure.
/// `LOFT_NO_WRITE_OUT_NCC_ARM=1` reads through the `??`.
fn every_arm_tail_is_var(value: &Value) -> bool {
    match value.unspan() {
        Value::If(_, t, e) => every_arm_tail_is_var(t) && every_arm_tail_is_var(e),
        Value::Block(b)
            if b.name == "ncc"
                && !crate::env_once!(std::env::var_os("LOFT_NO_WRITE_OUT_NCC_ARM").is_some()) =>
        {
            false
        }
        Value::Block(b) => b.operators.last().is_some_and(every_arm_tail_is_var),
        Value::Var(_) => true,
        _ => false,
    }
}

/// Does some arm of the value branch `value` end in a view of a place (`h.node`, a declared view)?
/// A whole variable, a literal and a call's own answer are not one.
fn some_arm_views(value: &Value, data: &Data) -> bool {
    match value.unspan() {
        Value::If(_, t, e) => some_arm_views(t, data) || some_arm_views(e, data),
        Value::Block(b) => b.operators.last().is_some_and(|v| some_arm_views(v, data)),
        Value::Insert(ops) => ops.last().is_some_and(|v| some_arm_views(v, data)),
        v => lifted_view_root(v, data).is_some(),
    }
}

/// `LOFT_RESERVED_LIFT_EVERY_ARM=1` — a reserved first bind keeps its value form whatever its arms
/// are.
fn reserved_lift_every_arm() -> bool {
    crate::env_once!(std::env::var_os("LOFT_RESERVED_LIFT_EVERY_ARM").is_some())
}

/// The variable a value VIEWS: the root of a projection (`mk(n).bounds`), or — through a call
/// whose answer its declaration says views a parameter (`fn field(self: const JsonValue, …) ->
/// JsonValue[self]`, a declaration with no loft body) — the root of that argument, to any depth
/// (`parse(t).field("a").item(0)`).
/// The parser reads the same declaration when the argument is a variable; an argument that was
/// a call when it was typed had no variable to name, and the lift gives it one.
/// `LOFT_NO_LIFT_CALL_VIEW=1` follows projections only.
fn lifted_view_root(value: &Value, data: &Data) -> Option<u16> {
    crate::use_analysis::projection_root(value, data).or_else(|| call_view_root(value, data))
}

/// The lift's half of [`Scopes::lift_moves_into`]: a record with no hook anywhere.
fn is_movable_lift(t: u16, function: &Function, data: &Data) -> bool {
    function.is_lift_temp(t) && is_movable_record(function.tp(t), data)
}

/// A record or a payload enum's record, with no hook anywhere: one store, which a move resets one
/// name of.  `LOFT_NO_ENUM_LIFT_MOVE=1` leaves the enum's with the lift.
fn is_movable_record(tp: &Type, data: &Data) -> bool {
    let record = match tp.base() {
        Type::Reference(_, _) => true,
        Type::Enum(_, true, _) => !crate::keys::env_set("LOFT_NO_ENUM_LIFT_MOVE"),
        _ => false,
    };
    record && !data.type_owns_droppable_anywhere(tp)
}

/// Does some arm of `value` END in `t` or a projection of it, so that the binding it is assigned
/// to names `t`'s store on that path?  Through `if` arms and block tails only; any other tail
/// (a call, a literal) is a value of its own, and a lift it reads is not the binding's —
/// answering no keeps the lift's own release, which is always sound.
fn arm_tail_names_store_of(value: &Value, t: u16, data: &Data) -> bool {
    match value.unspan() {
        Value::If(_, a, b) => {
            arm_tail_names_store_of(a, t, data) || arm_tail_names_store_of(b, t, data)
        }
        Value::Block(bl) => bl
            .operators
            .last()
            .is_some_and(|l| arm_tail_names_store_of(l, t, data)),
        Value::Insert(ops) => ops
            .last()
            .is_some_and(|l| arm_tail_names_store_of(l, t, data)),
        Value::Var(x) => *x == t,
        other => crate::use_analysis::projection_container_var(data, other) == Some(t),
    }
}

/// The call half of [`lifted_view_root`]: the argument a declared view answers into.
fn call_view_root(value: &Value, data: &Data) -> Option<u16> {
    if crate::env_once!(std::env::var_os("LOFT_NO_LIFT_CALL_VIEW").is_some()) {
        return None;
    }
    let Value::Call(d, args) = value.unspan() else {
        return None;
    };
    let def = data.def(*d);
    // A DECLARED view (`-> T[p]` native or `@FR-B-RefType-Return` `-> &T` place return) answers
    // into its argument without copying; any other loft-defined function answers what its bind's
    // lowering decides (a copy, or a join on the argument), and the local then owns it.
    // Nor an operator: a field or element read is a projection, the other half's.
    if (data.loft_defined(*d) && !def.returned_ref) || def.name().starts_with("Op") {
        return None;
    }
    let attrs = def.attributes();
    let mut deps = def.returned().depend();
    if deps.is_empty() && def.returned_ref && def.returned_ref_param != u16::MAX {
        deps.push(def.returned_ref_param);
    }
    deps.into_iter().find_map(|dep| {
        let i = usize::from(dep);
        if i >= args.len() || i >= attrs.len() || attrs[i].label().starts_with("__") {
            return None;
        }
        match args[i].unspan() {
            Value::Var(r) => Some(*r),
            other => lifted_view_root(other, data),
        }
    })
}

/// `LOFT_NO_LIFT_PROJECTION_VIEW=1` (STORE_RECORDS.md § The checks): a local bound to a
/// projection of a lifted call result, or of a choice of them, keeps owning it — the re-free the store records must
/// then report.
fn lift_projection_view_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_LIFT_PROJECTION_VIEW").is_some())
}

/// Does every arm of `value` that answers a record build it in one of the work-refs `ws`?
fn built_in_every_arm(value: &Value, ws: &[u16], data: &Data) -> bool {
    let mut tails = Vec::new();
    super::witness::value_tails(value, &mut tails);
    tails.iter().all(|t| match t {
        Value::Var(w) => ws.contains(w),
        Value::Call(d, _) => data.def(*d).name() == "OpNullRefSentinel",
        Value::Null => true,
        _ => false,
    })
}

/// `LOFT_NO_ONE_DISPLACED_RELEASE=1` (STORE_RECORDS.md § The checks): a local whose displaced store
/// is released ahead of the rebind has it released behind it as well — the re-free the store
/// records must then report.
fn ahead_is_the_one_release() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_ONE_DISPLACED_RELEASE").is_some())
}

/// Does `value` end — through the tails of its blocks — in an `if`?
fn ends_in_branch(value: &Value) -> bool {
    match value.unspan() {
        Value::If(..) => true,
        Value::Block(b) => b.operators.last().is_some_and(ends_in_branch),
        _ => false,
    }
}

impl Scopes<'_> {
    /// The pre/post pair releasing what a KEPT local held before a rebind (see the call site):
    /// a snapshot ahead of the bind, and after it a free of the snapshot unless it names the
    /// store of a buffer paired with the local or the store the local holds now.  `None` when `v` is not
    /// kept or has no paired buffer.
    fn kept_displaced_free(
        &mut self,
        v: u16,
        was_in_scope: bool,
        value: &Value,
        function: &mut Function,
        data: &Data,
    ) -> Option<(Vec<Value>, Vec<Value>)> {
        if !was_in_scope
            || matches!(value, Value::Null)
            || !function.rebind_keeps_displaced(v)
            // A kept local with deps is a VIEW on some path (`k = h.u; k = S { … }`): what it
            // displaces is another's store, never its own copy.  A never-free local
            // (`@FR-O-Override`) releases nothing either.
            // @FR-O-Proxy asks free — a free follows, so the override is consulted beside it.
            || !function.tp(v).depend().is_empty()
            || function.is_skip_free(v)
            || !crate::keys::kept_element_copy()
            || crate::env_once!(std::env::var_os("LOFT_NO_KEPT_DISPLACED_FREE").is_some())
        {
            return None;
        }
        // The buffer: the literal this bind adopts (`{#Object … __ref_p2_N }`), else the one the
        // scan paired the local with.
        let from_literal = match value.unspan() {
            Value::Block(bl) if bl.name == "Object" => match bl.operators.last().map(Value::unspan)
            {
                Some(Value::Var(w)) => Some(*w),
                _ => None,
            },
            _ => None,
        };
        // Every buffer paired with `v` releases its own store, whichever bind paired it: a local
        // that took a call's buffer and then a literal's displaces the call's here (loft#3344).
        let mut buffers: Vec<u16> = from_literal.into_iter().collect();
        let mut paired: Vec<u16> = self
            .literal_buffer
            .iter()
            .filter_map(|(&b, &w)| (w == v).then_some(b))
            .collect();
        paired.sort_unstable();
        // A captured local's stores may be a closure's by now: only the two answers above.
        if !function.is_captured(v) {
            paired.extend(self.witness_buffer.get(&v).into_iter().flatten());
        }
        for b in paired {
            if !buffers.contains(&b) {
                buffers.push(b);
            }
        }
        if buffers.is_empty() {
            return None;
        }
        let tp = function.tp(v).clone();
        let snap = self.new_lift_var(function, &tp.without_deps());
        function.set_skip_free(snap);
        let distinct = data.def_nr("OpDistinctStore");
        let pre = vec![v_set(
            snap,
            Value::Call(data.def_nr("OpRefAlias"), vec![Value::Var(v)]),
        )];
        // The identity-guarded free, not a plain `OpFreeRef`: the bytecode writer drops a plain
        // free of a `skip_free` temporary.
        let free = buffers.into_iter().rev().fold(
            Value::Call(
                data.def_nr("OpFreeRefIfDistinct"),
                vec![Value::Var(snap), Value::Var(v)],
            ),
            |inner, b| {
                v_if(
                    Value::Call(distinct, vec![Value::Var(snap), Value::Var(b)]),
                    inner,
                    Value::Null,
                )
            },
        );
        Some((pre, vec![free]))
    }

    /// `@FR-O-Buffer`, `@FR-H-FreeTwice` — pre-arm literal-buffer pairings across `lp` for
    /// bindings already live on entry (`var_scope`), walking statements in scan order so a bind
    /// that first strips a view's deps into an owner (`views_to_materialise`, var/call deep-copy)
    /// lets a later `t = Literal` in the same loop take `copy_temp_held_bind` instead of pairing a
    /// copied work-ref (loft#2334, loft#2693).
    pub(super) fn pre_arm_loop_literal_buffers(
        &mut self,
        lp: &crate::data::Block,
        function: &mut Function,
        data: &Data,
    ) {
        let mut stripped_to_owner: super::HashSet<u16> = super::HashSet::default();
        for op in &lp.operators {
            self.walk_pre_arm_loop(op, &mut stripped_to_owner, function, data);
        }
    }

    fn walk_pre_arm_loop(
        &mut self,
        node: &Value,
        stripped_to_owner: &mut super::HashSet<u16>,
        function: &mut Function,
        data: &Data,
    ) {
        let Value::Set(ov, rhs) = node else {
            node.for_each_child(&mut |child| {
                self.walk_pre_arm_loop(child, stripped_to_owner, function, data);
            });
            return;
        };
        let v = *self.var_mapping.get(ov).unwrap_or(ov);
        let live_on_entry = self
            .var_scope
            .get(&v)
            .is_some_and(|&s| s == self.scope || self.stack.contains(&s));
        if !live_on_entry {
            self.walk_pre_arm_loop(rhs, stripped_to_owner, function, data);
            return;
        }
        let unspanned = rhs.unspan();
        if let Some(copy) = self.copy_temp_held_bind_if(
            *ov,
            v,
            unspanned,
            stripped_to_owner.contains(&v),
            function,
            data,
        ) {
            self.walk_pre_arm_loop(&copy, stripped_to_owner, function, data);
            return;
        }
        if Self::is_value_branch(unspanned)
            && matches!(
                function.tp(v).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
            && let Some(sunk) = Self::sink_set_into_arms(v, *ov, unspanned, function, data, false)
        {
            if !function.is_skip_free(v) && !matches!(function.tp(v), Type::Optional(_)) {
                let tails = branch_tail_vars(unspanned);
                let all_stripped = function.tp(v).depend().iter().all(|d| {
                    tails.iter().any(|&src| {
                        src == *d
                            && (src == v
                                || src == *ov
                                || (per_path_stops(function, data, v, src) == Some(src)
                                    && var_copy_owns(function, data, v, src)))
                    })
                });
                if all_stripped {
                    stripped_to_owner.insert(v);
                }
            }
            self.walk_pre_arm_loop(&sunk, stripped_to_owner, function, data);
            return;
        }
        self.walk_pre_arm_loop(rhs, stripped_to_owner, function, data);
        self.pair_adopted_literal_buffers(v, *ov, unspanned, false, function, data);
        if self.set_strips_to_owner(v, *ov, rhs, function, data) {
            stripped_to_owner.insert(v);
        }
    }

    fn set_strips_to_owner(
        &self,
        v: u16,
        ov: u16,
        value: &Value,
        function: &Function,
        data: &Data,
    ) -> bool {
        if matches!(function.tp(v), Type::Optional(_) | Type::RefVar(_))
            || !matches!(
                function.tp(v).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
        {
            return false;
        }
        let unspanned = value.unspan();
        if !keyed_payload_view(function, v)
            && self.views_to_materialise.contains_key(&v)
            && crate::use_analysis::projects_from_choice(data, unspanned)
        {
            return true;
        }
        if !keyed_payload_view(function, v)
            && self.views_to_materialise.contains_key(&v)
            && let Some(container) = base_container_var(unspanned, data)
            && function
                .tp(v)
                .depend()
                .iter()
                .all(|d| *d == container || function.tp(container).depend().contains(d))
        {
            return true;
        }
        if function.is_skip_free(v) {
            return false;
        }
        if let Value::Var(src) = unspanned
            && var_copy_owns(function, data, v, *src)
        {
            return true;
        }
        if matches!(unspanned, Value::Call(_, _) | Value::CallRef(_, _))
            && let Some(fn_nr) = crate::use_analysis::callee_of(data, self.d_nr, unspanned)
            && data.loft_defined(fn_nr)
            && (self.displaced_owned.contains(&ov)
                || (!data.def(fn_nr).return_adopts_fresh_store()
                    && crate::use_analysis::view_elision_bind(
                        data,
                        self.d_nr,
                        function,
                        v,
                        unspanned,
                        &crate::use_analysis::BodyFacts {
                            read_only: &self.read_only_locals,
                            multi_assigned: &self.multi_assigned,
                            assigned: &self.assigned,
                            written_through: &self.written_through,
                        },
                    )
                    .is_none()))
        {
            return true;
        }
        crate::use_analysis::callref_join_first_bind(data, self.d_nr, function.tp(v), unspanned)
            .is_some()
            || (!function.is_argument(v)
                && !place_return_callref(function, unspanned)
                && crate::use_analysis::opaque_callref_record(
                    data,
                    self.d_nr,
                    function.tp(v),
                    unspanned,
                )
                .is_some())
    }

    /// `@FR-O-Buffer`, `@FR-H-FreeTwice` — the store of temp `t` moves into `v`, and with it the
    /// question whether the callee answered in the buffer it was handed (`fn f(i) -> B? { if … {
    /// null } else { mk(i) } }`): the buffer is paired with `v` from here on.  Left with `t`, which
    /// names nothing after the move, the buffer and `v` each released that store.
    /// `LOFT_NO_MOVED_TEMP_PAIRING=1` leaves it there.
    fn move_buffer_pairing(&mut self, t: u16, v: u16) {
        if t == v || crate::env_once!(std::env::var_os("LOFT_NO_MOVED_TEMP_PAIRING").is_some()) {
            return;
        }
        let Some(&v_scope) = self.var_scope.get(&v) else {
            return;
        };
        for av in self.witness_buffer.remove(&t).unwrap_or_default() {
            if self.var_scope.get(&av).is_none_or(|&s| v_scope <= s) {
                self.paired_witness.entry(av).or_insert(v);
            } else {
                let buffers = self.witness_buffer.entry(v).or_default();
                if !buffers.contains(&av) {
                    buffers.push(av);
                }
            }
        }
        for w in self.paired_witness.values_mut() {
            if *w == t {
                *w = v;
            }
        }
    }

    /// `@FR-H-Move` — a record written out behind `!` or `?? return` moves into the `v` that is
    /// bound from it (loft#3525): the buffer it was built in is reset behind the bind of `ov`.
    /// The temporary it passed through hands its store on too, so it does not answer for the
    /// buffer of a call in an arm beside the literal, and that buffer is not kept for reuse.
    fn move_discharged_literals(
        &mut self,
        v: u16,
        ov: u16,
        value: &Value,
        scanned: &Value,
        function: &mut Function,
        data: &Data,
    ) {
        // @FR-O-Proxy asks free — only a `v` that owns releases what moves in.
        if function.is_skip_free(v) || !function.tp(v).depend().is_empty() {
            return;
        }
        let (mut buffers, temps) = discharged_literals(value, function);
        self.discharged_answers(v, scanned, function, data, &mut buffers, &temps);
        if buffers.is_empty() {
            return;
        }
        for t in buffers {
            if t != ov && !self.moved_temps.contains(&(ov, t)) {
                self.moved_temps.push((ov, t));
            }
        }
        for t in temps {
            self.witness_buffer.remove(&t);
        }
    }

    /// `@FR-H-Move` — [`discharged_literals`] of the calls that hand back the record written out as
    /// their argument (`ident(V { … })!`): the temporary of the discharge then holds that record's
    /// store.  Read off the scanned value, where the bind of the temporary stands as it is lowered:
    /// one that copies the call's answer (`bind_lowering::first_arm`) leaves the record its buffer's.
    /// A bind of `v` that would copy out of that buffer (a work-ref is null from the function's
    /// entry, so this bind is its second) takes the store too: the temporary is marked as taken.
    fn discharged_answers(
        &self,
        v: u16,
        scanned: &Value,
        function: &mut Function,
        data: &Data,
        buffers: &mut Vec<u16>,
        temps: &[u16],
    ) {
        if crate::keys::env_set("LOFT_NO_DISCHARGED_LITERAL_MOVE") {
            return;
        }
        let copied = function
            .label(v)
            .starts_with("__ref_")
            .then(|| crate::bind_lowering::join_base_c(data, self.d_nr, function, scanned, v))
            .flatten();
        let direct = discharge_temp(scanned).map(|(_, t)| t);
        let mut taken = Vec::new();
        scanned.walk(&mut |n| {
            let Some((b, tail)) = discharge_temp(n) else {
                return;
            };
            // One in an argument answers the call, not `v`.
            if !temps.contains(&tail) {
                return;
            }
            for op in &b.operators {
                op.walk(&mut |m| {
                    let Value::Set(x, held) = m else {
                        return;
                    };
                    if *x != tail
                        || crate::bind_lowering::first_arm(data, self.d_nr, function, tail, held)
                            .holds_own_store()
                    {
                        return;
                    }
                    let mut answers = Vec::new();
                    answered_calls(held, &mut answers);
                    for w in answers
                        .into_iter()
                        .filter_map(|a| delivered_work_ref(a, function, data))
                    {
                        let joined = copied == Some(w);
                        if buffers.contains(&w) || (joined && direct != Some(tail)) {
                            continue;
                        }
                        if joined {
                            taken.push(tail);
                        }
                        buffers.push(w);
                    }
                });
            }
        });
        for t in taken {
            function.set_join_moved(t);
        }
    }

    /// `@FR-O-Buffer` — a default `ident(V { … })` that a moved join answers through its lift: the
    /// lift copies what the call hands back, so `v` takes the COPY and the literal's buffer stays
    /// the owner of its own record.  Paired with `v` ahead of the lift, it was released by nobody
    /// once `v` was assigned more than once.
    fn keep_copied_arguments_buffer(
        &mut self,
        v: u16,
        scanned: &Value,
        lifts: &[u16],
        function: &Function,
        data: &Data,
    ) {
        let mut copied = Vec::new();
        scanned.walk(&mut |n| {
            if let Value::Set(t, call) = n
                && lifts.contains(t)
                && function.label(*t).starts_with("__lift_")
                && matches!(call.unspan(), Value::Call(..))
                && let Some(av) = delivered_work_ref(call, function, data)
                && crate::bind_lowering::first_arm(data, self.d_nr, function, *t, call)
                    .holds_own_store()
            {
                copied.push(av);
            }
        });
        for av in copied {
            if self.literal_buffer.get(&av) == Some(&v) {
                self.literal_buffer.remove(&av);
            }
        }
    }

    /// `@FR-O-Owner` — what a bind means to the owner witness of `v`, once the literals it moves
    /// into `v` are left out of the temps that may hold the store.  Such a buffer is reset behind
    /// the bind (`pair_adopted_literal_buffers`), so the witness takes the literal's store: read as
    /// still held by its buffer, the store had no owner and leaked at the next rebind.  A bind whose
    /// every store sat in temps is `Other` before them: the temps of its scanned value that did
    /// not move (another arm's lifted call) still release their own store.
    fn kind_past_moved_literals(
        &self,
        kind: WitnessSet,
        v: u16,
        ov: u16,
        scanned: &Value,
        function: &Function,
        data: &Data,
    ) -> WitnessSet {
        let witnessed = self.moved_buffer.is_some_and(|(local, av)| {
            local == ov && self.takes_witnessed_literal(v, scanned, av, function, data)
        });
        if !witnessed && !self.literal_moves.contains(&ov) && !self.literal_moves.contains(&v) {
            return kind;
        }
        let moved = |t: u16| {
            self.moved_temps.contains(&(ov, t)) || self.moved_buffer.is_some_and(|m| m == (ov, t))
        };
        match kind {
            WitnessSet::MintUnless(mut temps) => {
                temps.retain(|&t| !moved(t));
                WitnessSet::MintUnless(temps)
            }
            WitnessSet::Other
                if self.moved_buffer.is_some_and(|(local, _)| local == ov)
                    || self.moved_temps.iter().any(|&(local, _)| local == ov) =>
            {
                match super::witness::delivering_temps(scanned, function, data) {
                    Some((mut temps, _)) => {
                        temps.retain(|&t| !moved(t));
                        WitnessSet::MintUnless(temps)
                    }
                    None => WitnessSet::Other,
                }
            }
            kept => kept,
        }
    }

    /// Does the witness of `v` take over the record with a hook that the literal `value` builds in
    /// the buffer `av`?  Not where a closure captured `v`: the closure's record holds the value as well,
    /// and the buffer runs the hook in the order the two are released.
    /// `LOFT_NO_WITNESS_LITERAL_MOVE=1` leaves every one with the buffer.
    fn takes_witnessed_literal(
        &self,
        v: u16,
        value: &Value,
        av: u16,
        function: &Function,
        data: &Data,
    ) -> bool {
        self.owner_witness.contains_key(&v)
            && !function.is_captured(v)
            && construction_work_ref(value.unspan(), function) == Some(av)
            && data.type_owns_droppable_anywhere(function.tp(v))
            && !crate::env_once!(std::env::var_os("LOFT_NO_WITNESS_LITERAL_MOVE").is_some())
    }

    /// `@FR-O-Buffer`, `@FR-H-FreeTwice` — record the literal work-refs `rhs` delivers to `v`
    /// (`literal_buffer` when `v` outlives the buffer, `witness_buffer` when the buffer outlives
    /// `v` and the bind does not move it).  `at_bind` is true at the `Set` itself, which also
    /// arms `moved_buffer` for the statement wrapper in `scan`; false when `Value::Loop` pre-arms
    /// the pairings for bindings already live in an enclosing scope before scanning the loop body,
    /// so an exit lexically ahead of the rebind sees the same pairing a later iteration reaches it
    /// with (loft#2693).
    pub(super) fn pair_adopted_literal_buffers(
        &mut self,
        v: u16,
        ov: u16,
        rhs: &Value,
        at_bind: bool,
        function: &mut Function,
        data: &Data,
    ) {
        // P3-D17, `@FR-F-ParamRef` — a whole write through a `&` link or parameter of a struct or
        // struct-enum record built in a buffer (`slot = None`, `slot = Circle { r: 9 }`) hands the buffer's store
        // over: written back it moves into the place the link names, written into a field it
        // is copied there and released.  Either way the buffer owns nothing after the write,
        // so it is reset to null behind it, as a literal a local takes is (loft#2594).  A tuple
        // is written member by member into its place and its buffer keeps the store.
        if at_bind
            && matches!(function.tp(v).base(), Type::RefVar(inner)
                if matches!(inner.base(), Type::Reference(t, _) | Type::Enum(t, true, _)
                    if !data.is_tuple_def(*t)))
            && crate::keys::linked_literal_move()
            && !crate::scopes::link_set_repoints(data, function, v, rhs)
            && let Some(av) = construction_work_ref(rhs.unspan(), function)
            && av != v
        {
            self.moved_buffer = Some((ov, av));
            return;
        }
        if !matches!(
            function.tp(v).base(),
            Type::Reference(_, _) | Type::Enum(_, true, _)
        ) {
            return;
        }
        let Some(&v_scope) = self
            .var_scope
            .get(&v)
            .filter(|&&s| s == self.scope || self.stack.contains(&s))
        else {
            return;
        };
        // loft#3346, `@FR-O-Complete` — the buffers of `v`'s LATER binds are paired from its first
        // one: whether a rebind may release what it displaces is one answer for all of them
        // (`mark_buffer_witnessed`), so a rebind ahead of the literal has to ask the store itself
        // too (`kept_displaced_free`), or a copy made before the literal is released by nobody.
        if at_bind
            && !function.is_captured(v)
            && !self.owner_witness.contains_key(&v)
            && !self.literal_moves.contains(&ov)
            && !self.literal_moves.contains(&v)
            && !self.linked_moves.contains(&ov)
            && !self.linked_moves.contains(&v)
        {
            for av in self.bound_buffers.get(&ov).cloned().unwrap_or_default() {
                let outlives = self
                    .var_scope
                    .get(&av)
                    .is_some_and(|&s| s < v_scope && self.stack.contains(&s));
                if outlives && av != v {
                    let buffers = self.witness_buffer.entry(v).or_default();
                    if !buffers.contains(&av) {
                        buffers.push(av);
                    }
                    function.mark_buffer_witnessed(v);
                }
            }
        }
        let unspanned = rhs.unspan();
        let mut adopted: Vec<u16> = Vec::new();
        adopted_work_refs(unspanned, function, data, &mut adopted);
        // `@FR-H-Move` — a work-ref an owned-join bind took (`moved_join_holders`) is reset
        // behind the bind: it names nothing afterwards, so it is neither paired with `v` nor a
        // reason to veto `v`'s displacement free.
        let moved_joins = moved_join_holders(rhs, function, data);
        for av in adopted {
            if av == v || moved_joins.contains(&av) {
                continue;
            }
            // `@FR-O-Witness` — a WITNESSED local releases its stores through its
            // owner witness alone (the local itself frees nothing, so no pairing with the
            // buffer can apply).  Where this bind is a MINT the witness takes the store the
            // call delivers (`x = id(P { … })` hands the literal's buffer back), and the
            // buffer releasing it at exit as well freed it twice.  So the store MOVES, as
            // loft#2594's does: the buffer is reset to null behind the bind and the witness
            // is its one owner.  A bind the witness does not take keeps the buffer's free.
            // `LOFT_NO_WITNESS_DELIVERED_MOVE=1` leaves the buffer its free.
            // `@FR-H-Drop` — so does the store of a literal that one arm builds for a witnessed local
            // whose other arm views a part (`y = if c { o.p } else { P { … } }`): left with the buffer, a
            // value with a hook ran it when the buffer was built again, one pass late (loft#3347).  One
            // without a hook keeps the buffer, which a loop builds in again.
            let delivered = self.owner_witness.contains_key(&v)
                && crate::keys::witness_delivered_move()
                && construction_work_ref(unspanned, function).is_none()
                && delivered_work_ref(unspanned, function, data) == Some(av)
                && self.witness_takes(unspanned, v, ov, function, data);
            if delivered || self.takes_witnessed_literal(v, unspanned, av, function, data) {
                if at_bind {
                    self.moved_buffer = Some((ov, av));
                }
                continue;
            }
            let Some(&av_scope) = self
                .var_scope
                .get(&av)
                .filter(|&&s| s == self.scope || self.stack.contains(&s))
            else {
                continue;
            };
            let linked_move = (self.linked_moves.contains(&ov) || self.linked_moves.contains(&v))
                && construction_work_ref(unspanned, function) == Some(av);
            if v_scope <= av_scope && !linked_move {
                self.literal_buffer.entry(av).or_insert(v);
            } else if (self.literal_moves.contains(&ov) || self.literal_moves.contains(&v))
                && construction_work_ref(unspanned, function) == Some(av)
            {
                // loft#2594 — a MOVE, not a pairing (`literal_moves_in` says when and why):
                // the bind takes the literal's store and the buffer is reset to null behind it.
                if at_bind {
                    self.moved_buffer = Some((ov, av));
                }
            } else if (self.literal_moves.contains(&ov) || self.literal_moves.contains(&v))
                && arm_builds_literal(unspanned, av, function)
            {
                // loft#3293 — the same move out of an ARM's literal, where the bind stays one
                // choice: the buffer of an arm that did not run holds nothing, so each is reset.
                if at_bind && !self.moved_temps.contains(&(ov, av)) {
                    self.moved_temps.push((ov, av));
                }
            } else {
                let buffers = self.witness_buffer.entry(v).or_default();
                if !buffers.contains(&av) {
                    buffers.push(av);
                }
                // loft#1522 — the same pairing the scope-exit free asks about, carried to
                // the one fact BOTH backends read for the DISPLACEMENT free.  Recorded
                // here so the two cannot drift: a local gains the veto exactly when it
                // gains the guarded scope-exit free.
                function.mark_buffer_witnessed(v);
            }
        }
    }
}

/// Does an arm of the choice `value` end in a literal built in the work-ref `av`?
fn arm_builds_literal(value: &Value, av: u16, function: &Function) -> bool {
    match value.unspan() {
        Value::If(_, t, f) => {
            arm_builds_literal(t, av, function) || arm_builds_literal(f, av, function)
        }
        n if construction_work_ref(n, function) == Some(av) => true,
        Value::Block(b) if b.name != "ncc" => b
            .operators
            .last()
            .is_some_and(|tail| arm_builds_literal(tail, av, function)),
        _ => false,
    }
}

/// loft#2680 — `free` with each release of `v` it holds preceded by the disarm of every work-ref
/// in `temps` that names `v`'s store, so a disarm runs exactly where the release does.  A plain
/// `OpFreeRef(v)` is preceded by the disarms; an `OpFreeRefIfDistinct(v, w)` by the disarms under
/// its own test, since it releases only where `v` and `w` differ.  Any other node is rebuilt
/// with its children walked: a guard around a release keeps the disarm inside it, so a guard
/// that declines disarms nothing — the one direction that is safe, because a work-ref left
/// armed still releases the store at the frame's exit.
fn disarm_at_release(free: Value, v: u16, temps: &[u16], data: &Data) -> Value {
    let distinct = data.def_nr("OpDistinctStore");
    let sentinel = data.def_nr("OpNullRefSentinel");
    let free_ref = data.def_nr("OpFreeRef");
    let free_if = data.def_nr("OpFreeRefIfDistinct");
    let disarms = || -> Vec<Value> {
        temps
            .iter()
            .map(|&t| {
                v_if(
                    Value::Call(distinct, vec![Value::Var(v), Value::Var(t)]),
                    Value::Null,
                    v_set(t, Value::Call(sentinel, vec![])),
                )
            })
            .collect()
    };
    fn walk(n: &mut Value, f: &dyn Fn(&Value) -> Option<Value>) {
        if let Some(r) = f(n) {
            *n = r;
            return;
        }
        n.for_each_child_mut(&mut |c| walk(c, f));
    }
    let mut out = free;
    walk(&mut out, &|n: &Value| match n.unspan() {
        Value::Call(d, args)
            if *d == free_ref
                && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == v) =>
        {
            let mut ops = disarms();
            ops.push(n.clone());
            Some(Value::Insert(ops))
        }
        Value::Call(d, args)
            if *d == free_if
                && args.len() == 2
                && matches!(args[0].unspan(), Value::Var(x) if *x == v) =>
        {
            let guard = v_if(
                Value::Call(distinct, vec![Value::Var(v), args[1].clone()]),
                Value::Insert(disarms()),
                Value::Null,
            );
            Some(Value::Insert(vec![guard, n.clone()]))
        }
        _ => None,
    });
    out
}

/// Is `value` a call through a function value whose type returns a PLACE (`fn(…) -> &τ?`)?
/// Such a call hands back a place of an argument, never a value to own, so `(O-Opaque)`'s
/// copy-or-adopt (loft#2078) does not reach its bind: the bind views the place
/// (`@FR-B-RefType-Return`).
fn place_return_callref(function: &Function, value: &Value) -> bool {
    let Value::CallRef(f, _) = value.unspan() else {
        return false;
    };
    matches!(function.tp(*f).peel_link(), Type::Function(.., c) if c.ret_ref())
}

/// Is `r` a parameter the PROGRAM declared, not one the compiler added?  A hidden parameter is
/// named `__…` (`__retbuf`, `__ref_*`, `__work_*`): a buffer the caller hands over for this
/// frame's results, so this frame's own values may live in its store.  Anything else — a local,
/// a hidden parameter — answers false, which keeps the caller's store-identity test.
fn is_user_parameter(function: &Function, r: u16) -> bool {
    function.is_argument(r) && !function.label(r).starts_with("__")
}

/// Is `value` the null a rebind to null binds (`x = null`: the sentinel, or a bare `Null`)?
/// Anything else, a null-valued call included, is not: only these two name no store on every
/// run.
fn is_null_rebind(value: &Value, data: &Data) -> bool {
    match value.unspan() {
        Value::Null => true,
        Value::Call(d, args) => args.is_empty() && data.def(*d).name() == "OpNullRefSentinel",
        _ => false,
    }
}

impl Scopes<'_> {
    /// The locals that may come to name a store DERIVED from the witnessed local `v` (or its
    /// original `ov`): a flow-insensitive closure over the body the scan was handed.  A `Set` or
    /// a `TuplePut` whose value reads a member makes its target one; a call or an iteration that
    /// reads a member makes every variable it names one (a write through a `&` argument, an
    /// append, a field store).  `None` where the function makes a closure or calls a fn value:
    /// what flows through a capture is not named at the site.  Fallback direction: a member
    /// too many keeps an identity test, never drops one.
    fn witness_reach_of(
        &mut self,
        data: &Data,
        v: u16,
        ov: u16,
    ) -> Option<&crate::fxhash::FxHashSet<u16>> {
        let d_nr = self.d_nr;
        self.witness_reach
            .entry(v)
            .or_insert_with(|| {
                let def_body = data.body(d_nr);
                derived_locals(&def_body.code, def_body.variables(), &[v, ov])
            })
            .as_ref()
    }
}

/// [`Scopes::witness_reach_of`]'s walk: iterate to a fixpoint over the whole body.
fn derived_locals(
    code: &Value,
    vars: &Function,
    seeds: &[u16],
) -> Option<crate::fxhash::FxHashSet<u16>> {
    let mut closures = false;
    code.walk(&mut |n| {
        closures |= matches!(
            n,
            Value::FnRef(..) | Value::FnRefDnr(_) | Value::CallRef(..)
        );
    });
    if closures {
        return None;
    }
    // Only a variable that can hold a store's identity carries one: a scalar, a text, or a `&`
    // place of either (a format buffer `__work_N: &text`) does not, so a call that writes a
    // member into one and later reads it does not join the container it reads.
    let carries = |w: u16| match vars.tp(w).base() {
        Type::RefVar(inner) => type_holds_store(inner),
        tp => type_holds_store(tp),
    };
    let mut reach: crate::fxhash::FxHashSet<u16> = seeds.iter().copied().collect();
    loop {
        let mut add: Vec<u16> = Vec::new();
        let reads = |x: &Value, reach: &crate::fxhash::FxHashSet<u16>| {
            x.any_node(&mut |m| m.var_named_here().is_some_and(|w| reach.contains(&w)))
        };
        code.walk(&mut |n| match n {
            Value::Set(o, rhs) | Value::TuplePut(o, _, rhs)
                if !reach.contains(o) && carries(*o) && reads(rhs, &reach) =>
            {
                add.push(*o);
            }
            Value::Call(..) | Value::Iter(..) if reads(n, &reach) => n.walk(&mut |m| {
                if let Some(w) = m.var_named_here()
                    && !reach.contains(&w)
                    && carries(w)
                {
                    add.push(w);
                }
            }),
            _ => {}
        });
        if add.is_empty() {
            return Some(reach);
        }
        reach.extend(add);
    }
}

/// The compiler temps of each owned-join `??` in `value` a bind took (`Function::is_join_moved`):
/// the subject temp and the temps its default arms are held in.  The walk follows what
/// `Scopes::bound_ncc_temps` follows — `if` arms, a block's or insert's tail — and a `??` whose
/// temp the bind did not take adds nothing, so its holders keep their own releases.
/// `@FR-H-Move`, `@FR-O-Complete` — a moved `??` (`moved_join_holders`) whose default arm runs
/// leaves its subject temp holding what the subject answered: nothing, or a live store whose
/// tag reads null (a null element or field copied out of a container is such a store).  The
/// bind takes the default, and the temp is reset behind it, so that store has no owner left:
/// the default arm releases the subject first.  A true null makes the release a no-op.  Each
/// `??` of a chain (`f() ?? g() ?? P { … }`) whose subject was moved is treated, and a subject
/// not in `resets` keeps its view (its own release is elsewhere).
/// `LOFT_NO_MOVED_JOIN_DEFAULT_FREE=1` leaves the default arm as it is.
pub(super) fn release_moved_subject_on_default(set: &mut Value, resets: &[u16], data: &Data) {
    fn walk(val: &mut Value, resets: &[u16], data: &Data) {
        match val.unspan_mut() {
            Value::Set(_, inner) => walk(inner, resets, data),
            Value::If(_, t, f) => {
                walk(t, resets, data);
                walk(f, resets, data);
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    walk(last, resets, data);
                }
            }
            Value::Block(b) => {
                let subject = if b.name == "ncc" {
                    super::witness::coalesce_holder(b)
                } else {
                    None
                }
                .filter(|t| resets.contains(t));
                if let Some(last) = b.operators.last_mut() {
                    if let Some(t) = subject
                        && let Value::If(_, _, f) = last.unspan_mut()
                    {
                        let default = std::mem::replace(&mut **f, Value::Null);
                        **f = Value::Insert(vec![
                            Value::Call(data.def_nr("OpFreeRef"), vec![Value::Var(t)]),
                            default,
                        ]);
                    }
                    walk(last, resets, data);
                }
            }
            _ => {}
        }
    }
    if !crate::keys::env_set("LOFT_NO_MOVED_JOIN_DEFAULT_FREE") {
        walk(set, resets, data);
    }
}

/// The block of a discharge (`e!`, `e ?? return`) and the temporary it answers.
fn discharge_temp(n: &Value) -> Option<(&crate::data::Block, u16)> {
    match n.unspan() {
        Value::Block(b) if b.name == "ncr" => match b.operators.last()?.unspan() {
            Value::Var(t) => Some((b, *t)),
            _ => None,
        },
        // The scan leaves what it hoists ahead of the block.
        Value::Insert(ops) => ops.last().and_then(discharge_temp),
        _ => None,
    }
}

/// The calls `v` may be the answer of, through the arms and blocks it ends in.
fn answered_calls<'a>(v: &'a Value, out: &mut Vec<&'a Value>) {
    match v.unspan() {
        Value::If(_, yes, no) => {
            answered_calls(yes, out);
            answered_calls(no, out);
        }
        Value::Insert(ops) => {
            if let Some(last) = ops.last() {
                answered_calls(last, out);
            }
        }
        Value::Block(b) => {
            if let Some(last) = b.operators.last() {
                answered_calls(last, out);
            }
        }
        call @ Value::Call(..) => out.push(call),
        _ => {}
    }
}

/// `@FR-H-Move`, `@FR-O-Owner` — the buffers of the records written out in `value` that a discharge
/// (`e!`, `e ?? return`: an "ncr" block) hands on through its temporary.  The temporary hands
/// the store to what binds the block, and the buffer, a name of the same store, released it a
/// second time (loft#3525).  Answers those buffers, and the temporaries.
/// `LOFT_NO_DISCHARGED_LITERAL_MOVE=1` answers none.
fn discharged_literals(value: &Value, function: &Function) -> (Vec<u16>, Vec<u16>) {
    fn walk(
        val: &Value,
        function: &Function,
        inside: bool,
        out: &mut Vec<u16>,
        temps: &mut Vec<u16>,
    ) {
        match val.unspan() {
            Value::If(_, t, f) => {
                walk(t, function, inside, out, temps);
                walk(f, function, inside, out, temps);
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last() {
                    walk(last, function, inside, out, temps);
                }
            }
            Value::Block(b) => {
                let Some(last) = b.operators.last() else {
                    return;
                };
                let &Value::Var(tail) = last.unspan() else {
                    walk(last, function, inside, out, temps);
                    return;
                };
                if b.name == "ncr" {
                    temps.push(tail);
                    // Each arm of a branch may bind the temporary itself.
                    for op in &b.operators {
                        op.walk(&mut |n| {
                            if let Value::Set(x, held) = n
                                && *x == tail
                            {
                                walk(held, function, true, out, temps);
                            }
                        });
                    }
                } else if inside
                    && matches!(b.name, "Object" | "materialized_view_return")
                    && function.label(tail).starts_with("__")
                    && !function.is_argument(tail)
                    && !function.is_skip_free(tail)
                    && !out.contains(&tail)
                {
                    out.push(tail);
                }
            }
            _ => {}
        }
    }
    let (mut out, mut temps) = (Vec::new(), Vec::new());
    if !crate::keys::env_set("LOFT_NO_DISCHARGED_LITERAL_MOVE") {
        walk(value, function, false, &mut out, &mut temps);
    }
    (out, temps)
}

pub(super) fn moved_join_holders(value: &Value, function: &Function, data: &Data) -> Vec<u16> {
    fn walk(
        val: &Value,
        function: &Function,
        data: &Data,
        out: &mut Vec<u16>,
        arms: &mut Vec<u16>,
    ) {
        match val.unspan() {
            Value::If(_, t, f) => {
                walk(t, function, data, out, arms);
                walk(f, function, data, out, arms);
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last() {
                    walk(last, function, data, out, arms);
                }
            }
            Value::Block(b) => {
                // The record a literal or the copy of a borrowed answer stands in is such an
                // owner, unless it is the local itself.
                if let Some(&Value::Var(h)) = b.operators.last().map(Value::unspan)
                    && !function.is_skip_free(h)
                    && (b.name == crate::parser::Parser::JOIN_ARM_OWNER
                        || matches!(b.name, "Object" | "materialized_view_return")
                            && function.label(h).starts_with("__")
                            && !crate::keys::moved_arm_store_off())
                {
                    arms.push(h);
                }
                if b.name == "ncc"
                    && let Some(t) = super::witness::coalesce_holder(b)
                    && function.is_join_moved(t)
                {
                    // `@FR-H-Free` — a copy variant copies the subject into the buffer, so the
                    // block hands on the copy and the subject's record stays the temp's.
                    let mut answers = Vec::new();
                    super::witness::value_tails(b.operators.last().unwrap_or(val), &mut answers);
                    let handed = answers
                        .iter()
                        .any(|a| matches!(a.unspan(), Value::Var(x) if *x == t))
                        || crate::keys::env_set("LOFT_NO_COPIED_SUBJECT_KEPT");
                    if handed {
                        out.push(t);
                    }
                    // The buffers of a literal the subject's own arms build move with it, as a
                    // default's do (loft#3177), and so does one a call hands back whole
                    // (`ident(V { … }) ?? d`, loft#3538): what the temp holds is that buffer's record.
                    let mut holders = Scopes::ncc_fallback_holders(b);
                    for op in b.operators.iter().filter(|_| handed) {
                        op.walk(&mut |n| {
                            if let Value::Set(x, made) = n
                                && *x == t
                            {
                                let mut arms = Vec::new();
                                super::witness::value_tails(made, &mut arms);
                                super::arm_lift::copied_arm_calls(made, data, &mut arms);
                                holders.extend(arms.into_iter().filter_map(|a| match a {
                                    Value::Var(h) => (*h != t).then_some(*h),
                                    call if !super::capture_builds::call_delivered_pair_off() => {
                                        super::backings::delivered_work_ref(call, function, data)
                                    }
                                    _ => None,
                                }));
                            }
                        });
                    }
                    out.extend(holders.into_iter().filter(|&h| {
                        // `_ncr_N` holds the answer a default `b()!` checked (loft#3295).
                        let label = function.label(h);
                        (label.starts_with("__") || label.starts_with("_ncr_"))
                            && !function.is_skip_free(h)
                    }));
                }
                if let Some(last) = b.operators.last() {
                    walk(last, function, data, out, arms);
                }
            }
            _ => {}
        }
    }
    let (mut out, mut arms) = (Vec::new(), Vec::new());
    walk(value, function, data, &mut out, &mut arms);
    // The local that took a join owns what the arms beside it answer too: a call's owner there
    // is reset with the join's temps (loft#3291).
    if !out.is_empty() {
        for h in arms {
            if !out.contains(&h) {
                out.push(h);
            }
        }
    }
    out
}

/// A block whose value is a local of the program (`{ …; x }`), a plain name for its tail.
/// `LOFT_NO_BLOCK_LOCAL_BIND=1` answers no.
fn block_hands_local(v: &Value, function: &Function) -> bool {
    matches!(v.unspan(), Value::Block(b)
        if b.name == "block"
            && matches!(b.operators.last().map(Value::unspan), Some(Value::Var(x))
                if *x < function.count() && !function.is_compiler_generated(*x)))
        && !crate::env_once!(std::env::var_os("LOFT_NO_BLOCK_LOCAL_BIND").is_some())
}
