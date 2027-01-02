// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! One scan PHASE over one function: gather the facts the scan reads, scan the body, install the
//! result and run the debug checks.  `check` runs it once, or twice when a store is confined to a
//! block.

use super::Scopes;
use super::arm_lift::is_discharge_hoist;
use super::backings::{
    producer_owned_vectors, snapshot_backings, vector_call_buffers, vector_literal_backings,
};
use super::buffers::{PoolFacts, body_block_mut, lazy_buffer_mints, reuse_record_buffers};
use super::capture_builds::capture_build_backings;
use super::closure_keep::closure_keep_set;
use super::disturbance::DisturbedParams;
use super::handles::{mixed_handle_views, owned_handle_members};
use super::handoff::{
    arm_container_handoffs, assigns_a_self_stopping_copy, caller_record_locals,
    collection_handoffs, local_copy_pairs, loop_self_stopping_copies, per_path_handoffs,
    per_path_stops, refilled_deeper,
};
#[cfg(debug_assertions)]
use super::leak_check::{check_arg_ref_allocs, check_ref_leaks};
use super::scan_set::materialise_buffer_type;
#[cfg(debug_assertions)]
use super::text_return_check::check_text_return;
use super::tuple_members::written_tuple_members_in;
use super::view_walk::collect_views_to_materialise;
use super::witness::{
    displaces_return_buffer, may_be_unbuilt, mixed_ownership_locals, nullable_locals_that_displace,
    nullable_view_locals, owner_witness_locals,
};
use crate::data::{Data, Deps, Type, Value, v_set};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;
use std::collections::BTreeMap;

/// Which DEFINITION each fn-ref variable in `code` was assigned, `u32::MAX` where the
/// assignments disagree or the target cannot be named.
///
/// `pub(crate)` because two readers need the same answer and a second spelling of it could
/// only agree by accident: the scope pass decides here whether a `CallRef` result may be
/// lifted, and the ownership oracle needs the same target to resolve that call through the
/// callee's return summary (`@FR-O-Oracle`).
pub(crate) fn collect_fnref_targets(code: &Value, function: &Function) -> HashMap<u16, u32> {
    let mut out: HashMap<u16, u32> = HashMap::default();
    code.walk(&mut |v| {
        let Value::Set(var, rhs) = v else { return };
        if !matches!(function.tp(*var).base(), Type::Function(..)) {
            return;
        }
        // Which definition this right-hand side names is read by
        // `use_analysis::fnref_target_in` — the one home, shared with
        // `Ownership::classify`'s `CallRef` arm, which resolves the same question off
        // its own `Defs` table.  `Some(u32::MAX)` is its "names two" answer and joins
        // the disagreement below rather than reading as a target.
        //
        // A bind that names no function — a parameter, another local, a call's answer — may
        // hold any, so the local is unknown from then on: read as the one function its other
        // binds name, `g = noop; if c { g = p }` was taken to remove nothing, and a walk over
        // the vector `g` removed from read the next element (@C187).
        match crate::use_analysis::fnref_target_in(rhs) {
            Some(d) => {
                let slot = out.entry(*var).or_insert(d);
                if d == u32::MAX || *slot != d {
                    *slot = u32::MAX;
                }
            }
            None if !matches!(rhs.unspan(), Value::Null) => {
                out.insert(*var, u32::MAX);
            }
            None => {}
        }
    });
    out
}

/// The CALLER variables written into each fn-ref's closure record, in capture-slot order.
///
/// A capturing lambda's assignment is a BLOCK that mints the record, writes each captured
/// value into it and then yields the `FnRef` — so `OpSetDbRef(___clos_N, <slot>, <var>)`
/// already says which caller variable a capture slot holds, and nothing else has to be
/// derived to know it.
///
/// Only the `DbRef` writes are collected, and that is the question rather than a shortcut:
/// this exists to answer *"which caller store might the closure hand back?"*, and a capture
/// that is not a store cannot be handed back as one.  A scalar capture is written with
/// `OpSetInt` and correctly contributes nothing.
///
/// `pub(crate)` for the same reason as [`collect_fnref_targets`] beside it: the ownership
/// oracle needs the same answer, and a second spelling of it could only agree by accident.
pub(crate) fn collect_fnref_captures(
    code: &Value,
    function: &Function,
    data: &Data,
) -> HashMap<u16, Vec<(i32, u16)>> {
    let set_dbref = data.def_nr("OpSetDbRef");
    let mut out: HashMap<u16, Vec<(i32, u16)>> = HashMap::default();
    code.walk(&mut |v| {
        let Value::Set(var, rhs) = v else { return };
        if !matches!(function.tp(*var).base(), Type::Function(..)) {
            return;
        }
        // The closure variable this assignment builds — named by the `FnRef` it yields, so a
        // block that happens to touch another record contributes nothing.
        let mut clos: Option<u16> = None;
        rhs.walk(&mut |inner| {
            if let Value::FnRef(_, c, _) = inner {
                clos = Some(*c);
            }
        });
        let Some(clos) = clos else { return };
        let mut slots: Vec<(i32, u16)> = Vec::new();
        rhs.walk(&mut |inner| {
            let Value::Call(d, args) = inner else { return };
            if *d != set_dbref || args.len() < 3 {
                return;
            }
            let (Some(Value::Var(target)), Some(Value::Int(slot)), Some(Value::Var(src))) = (
                args.first().map(Value::unspan),
                args.get(1).map(Value::unspan),
                args.get(2).map(Value::unspan),
            ) else {
                return;
            };
            if *target == clos {
                slots.push((*slot, *src));
            }
        });
        slots.sort_by_key(|(slot, _)| *slot);
        out.insert(*var, slots);
    });
    out
}

#[allow(clippy::too_many_arguments)]
#[expect(clippy::too_many_lines, reason = "inherited")]
pub(super) fn run_scan_phase(
    data: &mut Data,
    database: &mut crate::database::Stores,
    d_nr: u32,
    orig_code: &Value,
    orig_vars: &Function,
    confined: &HashMap<u16, u16>,
    disturbed: Option<&DisturbedParams>,
    sunk: &HashSet<u16>,
    late_owners: &HashSet<u16>,
) -> (Vec<(usize, u16)>, HashSet<u16>) {
    // Open callee ownership memoization across the pre-scan local analyses as well as `scan`:
    // no function body in `data` changes between here and `drop(own_memo)` below.
    let own_memo = crate::use_analysis::ownership_memo_scope(data);
    // @PLN85 `local_source` over-free fix (gated): the heap slots whose OWNED store
    // is displaced by a later borrow/join reassignment. Computed on the pre-scope
    // code so the dep classification is read before any dep-strip below mutates it.
    crate::data::checkpoint_def("scopes/scan/displaced", data, d_nr);
    let displaced_owned = if crate::keys::join_own_enabled() {
        crate::use_analysis::displaced_owned_slots(orig_code, orig_vars, data)
    } else {
        HashSet::default()
    };
    // Computed BEFORE the struct takes its `&mut` on the store: the walk reads the store to
    // convert a field NUMBER into the byte OFFSET a view carries, and the two borrows cannot
    // overlap inside one initialiser.
    crate::data::checkpoint_def("scopes/scan/views", data, d_nr);
    let (views_to_materialise, write_backs) =
        collect_views_to_materialise(orig_code, orig_vars, data, database, disturbed);
    // `view-written-back` — told where the walk saw it, as a copied view is.
    for w in write_backs {
        let def = data.def(d_nr);
        let at = def.position();
        let view_type = data.display_type_name(orig_vars.tp(w.view).base());
        crate::copy_manifest::note_written_back_view(
            data,
            orig_vars.name(w.view),
            orig_vars.name(w.container),
            &def.original_name(),
            &view_type,
            w.written_at,
            (at.file.as_str(), if w.line == 0 { at.line } else { w.line }),
        );
    }
    // Read by `literal_moves_in` as well as kept in the scan's state: computed once.
    crate::data::checkpoint_def("scopes/scan/literal-moves", data, d_nr);
    let null_led_first = null_led_first_binds_in(orig_code, data);
    let (literal_moves, linked_moves, bound_buffers) =
        literal_moves_in(orig_code, orig_vars, data, &null_led_first);
    let mut scopes = Scopes {
        database,
        fn_targets: collect_fnref_targets(orig_code, orig_vars),
        appending: std::collections::HashMap::new(),
        d_nr,
        captured_fnref_sets: None,
        max_scope: 1,
        scope: 0,
        stack: Vec::new(),
        var_scope: BTreeMap::new(),
        var_order: Vec::new(),
        binding_now: Vec::new(),
        var_mapping: HashMap::default(),
        confined: confined.clone(),
        loops: vec![],
        loop_refills: vec![],
        vector_backings: vector_literal_backings(orig_code, orig_vars, data),
        snapshot_backings: snapshot_backings(orig_code, orig_vars, data),
        vector_call_buffers: vector_call_buffers(orig_code, orig_vars),
        producer_owned: HashMap::default(),
        promoted_filled: HashSet::default(),
        link_snapshot: None,
        scan_depth: 0,
        lift_counter: 0,
        lift_vars: Vec::new(),
        pre_lifts: HashMap::default(),
        ncc_lifts: Vec::new(),
        ncc_home: HashMap::default(),
        ncc_holder_of: HashMap::default(),
        read_blocks: Vec::new(),
        ncc_bound: HashMap::default(),
        lift_texts: Vec::new(),
        cond_in_scope: false,
        cond_stack: Vec::new(),
        entry_inits: Vec::new(),
        ret_temp_counter: 0,
        paired_witness: HashMap::default(),
        minted_pairs: HashSet::default(),
        handed_out: HashSet::default(),
        literal_buffer: HashMap::default(),
        adopter_released: HashSet::default(),
        lift_join_witness: HashMap::default(),
        lift_store_leaves: HashMap::default(),
        lift_extra_witnesses: HashMap::default(),
        lift_viewers: HashMap::default(),
        lift_let_go: Vec::new(),
        late_owners: late_owners.clone(),
        skipped_viewers: HashSet::default(),
        value_hoists: Vec::new(),
        pending_join_witness: std::cell::Cell::new(u16::MAX),
        pending_extra_witnesses: std::cell::RefCell::new(Vec::new()),
        multi_assigned: multi_assigned_in(orig_code),
        dep_reserved: HashSet::default(),
        view_temps: view_temps_in(orig_code, orig_vars, data),
        construction_temps: construction_temps_in(orig_code, orig_vars),
        bound_buffers,
        pending_fkeep: None,
        first_set: u16::MAX,
        whole_value_hoists: whole_value_hoists_in(orig_code, orig_vars, data),
        arm_projection_temps: arm_projection_temps_in(orig_code, orig_vars, data),
        null_led: null_led_in(orig_code, data),
        null_led_first,
        literal_moves,
        linked_moves,
        moved_buffer: None,
        moved_temps: Vec::new(),
        moved_join_vars: HashSet::default(),
        split_binds: HashMap::default(),
        mentions: var_mentions_in(orig_code),
        sunk: sunk.clone(),
        assigned: assigned_in(orig_code),
        read_only_locals: read_and_never_told(orig_code, orig_vars, data),
        written_through: super::view_walk::frame_writes(orig_code, orig_vars, data),
        // Filled below, from the working copy that records which views are materialised.
        capture_build_backing: crate::variables::CaptureBuilds::default(),
        arm_released_records: HashSet::default(),
        closure_keep: closure_keep_set(data, orig_vars, orig_code),
        keep_build_target: None,
        lift_decl_depth: HashMap::default(),
        callref_join_bases: callref_join_bases_in(orig_code, data, d_nr),
        snapshot_witness: HashMap::default(),
        witness_buffer: HashMap::default(),
        owned_refs: HashMap::default(),
        rbuf_witness: None,
        entry_witness: None,
        local_owns: HashMap::default(),
        owner_witness: HashMap::default(),
        store_flow: super::store_flow::StoreFlow::default(),
        flow_here: None,
        returns_seen: 0,
        prefix_released: Vec::new(),
        displaced_owned,
        owned_in_block: HashSet::default(),
        views_to_materialise,
        materialise_buffers: HashMap::default(),
        text_views_reported: HashSet::default(),
        fnref_target: collect_fnref_targets(orig_code, orig_vars),
        // Empty, and filled in SCAN ORDER (`Scopes::convert` arms each statement's hand-offs
        // after that statement is scanned).  A hand-off belongs to the assignment it follows
        // (`@FR-O-Latest`): seeded for the whole body, `b = mk(1); b = mk(2); y = b` read
        // `b`'s later hand-off at the earlier reassignment and never released `mk(1)`.  A loop
        // body is the exception — see the `Value::Loop` arm of `scan_inner`.
        drop_transferred: HashSet::default(),
        refilled_by_value: HashSet::default(),
        tuple_call_mint: HashMap::default(),
        tuple_moved: HashMap::default(),
        tuple_returned: HashSet::default(),
        tuple_depth: HashMap::default(),
        tuple_member_now: HashMap::default(),
        fnref_bound: Vec::new(),
        written_tuple_members: written_tuple_members_in(orig_code),
        tuple_claimants: super::tuple_members::tuple_claimants_in(orig_code, orig_vars, data),
        view_backing: HashMap::default(),
        construction_backing: HashMap::default(),
        arm_backings: HashMap::default(),
        bind_backing: HashMap::default(),
        join_holders: HashMap::default(),
        witness_aliases: HashMap::default(),
        arm_lift_temps: HashSet::default(),
        handed_off: HashMap::default(),
        par_rows: HashMap::default(),
        par_unreached: HashMap::default(),
        per_path_pairs: HashSet::default(),
        handle_views: HashSet::default(),
        owned_handle_members: HashSet::default(),
        free_transferred: HashSet::default(),
        consumed_lifts: Vec::new(),
        place_operand: false,
        disturbed,
        fn_defs: None,
        witness_reach: HashMap::default(),
        written_out: Vec::new(),
    };
    crate::data::checkpoint_def("scopes/scan/setup", data, d_nr);
    let mut function = Function::copy(orig_vars);
    // loft#2245 — the materialise verdict goes on the function, where every reader of its
    // capture builds (this pass, `witness`, `capture_adoption`, `leak_check`) finds it.
    function.materialised_views = scopes.views_to_materialise.keys().copied().collect();
    scopes.capture_build_backing = capture_build_backings(data, &function, orig_code);
    scopes.capture_build_backing.stays_beside_a_leaver =
        super::capture_adoption::stays_beside_a_leaver(
            data,
            &function,
            &scopes.capture_build_backing,
            d_nr,
            orig_code,
        );
    (
        scopes.capture_build_backing.named_when_displaced,
        scopes.capture_build_backing.handed_at_rebind,
        scopes.capture_build_backing.let_go_when_displaced,
    ) = super::displaced_owner::kept_by_the_frame(data, &function, orig_code);
    let ended = super::closure_keep::captures_lent_to_a_call(data, &function, orig_code);
    scopes
        .capture_build_backing
        .stays_beside_a_leaver
        .extend(ended);
    for a in function.arguments() {
        scopes.var_scope.insert(a, 0);
    }
    super::tuple_members::settle_rebound_tuples(orig_code, &mut function, data);
    // `@FR-B-Disturb`'s materialise buffers, made before the scan for the reason the witnesses
    // below are: the scan places each exit's frees as it reaches it, so a buffer made later —
    // at the bind — is missing from every exit before that bind (`Scopes::materialise_buffers`).
    let mut materialised: Vec<u16> = scopes.views_to_materialise.keys().copied().collect();
    materialised.sort_unstable();
    for v in materialised {
        if let Some(tp) = materialise_buffer_type(&function, v) {
            let buffer = scopes.new_buffer_var(&mut function, &tp);
            // The BODY's scope, which every exit frees down to (`free_vars(…, 1)`); scope 0
            // holds the arguments, which no exit frees.  `new_buffer_var` reads it off the
            // scan's stack, which is empty here.
            scopes.var_scope.insert(buffer, 1);
            scopes.materialise_buffers.insert(v, buffer);
            super::capture_builds::note_materialised_backing(
                &mut scopes.capture_build_backing,
                v,
                buffer,
            );
        }
    }
    // The holders of the step vectors a borrowing binding takes, for the same reason.
    let step = data.def_nr("OpCoroutineNext");
    let mut held_steps = Value::Null;
    let orig_code = if orig_code.any_node(&mut |n| matches!(n, Value::Call(d, _) if *d == step)) {
        held_steps.clone_from(orig_code);
        scopes.hold_borrowed_steps(&mut held_steps, &mut function, data);
        &held_steps
    } else {
        orig_code
    };
    // loft#1128 — mint the return-buffer's runtime ownership witness BEFORE the scan, so the
    // first assignment that has to maintain it already has a flag to write.  Only for a body
    // that actually reaches a displacing site: everywhere else the static `owned_refs` answer
    // is complete and the slot would be dead weight.
    if let Some(buf) = hidden_return_buffer_var(d_nr, &function, data)
        && displaces_return_buffer(orig_code, buf, data)
    {
        let name = format!("__rbo_{}", function.name(buf));
        let flag = function.add_temp_var(&name, &Type::Boolean);
        scopes.var_scope.insert(flag, 0);
        scopes.var_order.push(flag);
        scopes.rbuf_witness = Some((buf, flag));
    }
    // @PLN164 B1b / `@FR-O-Buffer` — the promoted buffer's ENTRY WITNESS.  Once the caller's
    // record-buffer pool hands such a callee a live store, "a promoted buffer is a local this
    // function mints" stops being true on every run, and the snapshot is what tells the two
    // apart.  Minted for every promoted record buffer, because every such body can free it
    // (the exit legs of `free_vars` and the interpreter's rebind) — with the pool switched off
    // too (`LOFT_NO_ADOPT_BUFFER_REUSE`): a rebind frees what it displaces only through this
    // witness (`bind_lowering`), so without it the store a rebind displaced leaked.
    if let Some(buf) = hidden_return_buffer_var(d_nr, &function, data)
        && function.label(buf) != "__retbuf"
        && let Some(record) = function.tp(buf).heap_def_nr()
    {
        let name = Function::entry_witness_name(function.name(buf));
        let w = function.add_temp_var(&name, &Type::Reference(record, Deps::none()));
        // A self-dep: not a borrow, and not the empty list @FR-O-Proxy reads as "owner", so no
        // site frees the snapshot on its own (the owner witness's construction).
        function.depend(w, w);
        scopes.var_scope.insert(w, 0);
        scopes.var_order.push(w);
        scopes.entry_witness = Some((buf, w));
    }
    // `@FR-H-Drop` (loft#2976) — a local whose type runs a hook is null until it is built.
    // Renamed onto the buffer it starts as the caller's store, cleared and holding no value: an
    // exit ahead of its build ran the hook on that, and a rebuild that only some paths reach
    // built could not tell the record it displaced from it, so that record's hook was lost.  Set
    // null at entry it is owned from there on, as any other local is, and its build mints a store
    // of its own (`@FR-O-Buffer`).
    let starts_null = scopes
        .entry_witness
        .is_some_and(|(buf, _)| starts_unbuilt(&function, buf, orig_code, data));
    if starts_null && let Some((buf, _)) = scopes.entry_witness {
        scopes.owned_refs.insert(buf, 0);
    }
    // loft#1200 — the same construction one scope in: a boolean per nullable heap-record LOCAL
    // that a minting call reassigns, recording whether the store it holds is this frame's sole
    // property.  Minted BEFORE the scan for the reason the buffer's is: the first assignment
    // that has to maintain it already needs a flag to write.
    crate::data::checkpoint_def("scopes/scan/mixed-ownership", data, d_nr);
    for v in mixed_ownership_locals(orig_code, &function, data, d_nr) {
        function.mark_borrow_arm(v);
    }
    // `@FR-O-Owner` — the droppable vector locals whose producers own their values: their
    // buffers release through themselves from here on, the scan's rebinds and the exit sweep
    // alike.
    scopes.producer_owned = producer_owned_vectors(
        orig_code,
        orig_vars,
        data,
        &scopes.vector_call_buffers,
        &scopes.vector_backings,
    );
    for bufs in scopes.producer_owned.values() {
        for &b in bufs {
            function.mark_self_dropping_buffer(b);
        }
    }
    // loft#1336 / @FR-O-Witness — the OWNER WITNESS of a local whose assignments MIX
    // ownership.  Minted before the scan for the same reason the two flags above are: the
    // first assignment that has to maintain it already needs somewhere to write.  The local
    // is marked never-free (@FR-O-Override) here, so every static free site — the pre-`Set`
    // free, the transition frees, the scope-exit sweep — declines it and the witness is the
    // ONE thing that releases its stores.  Minted BEFORE the loft#1200 displacement flags
    // below for the same reason: `nullable_locals_that_displace` excludes a never-free local,
    // so a witnessed local is never also given a `__lbo_` flag whose guarded free the codegen
    // veto would drop anyway — one release mechanism per local, and no dead free in the IR.  The witness carries a self-dep: not a borrow, and
    // not the empty list @FR-O-Proxy reads as "owner", so no site frees it on its own.
    crate::data::checkpoint_def("scopes/scan/owner-witness", data, d_nr);
    let witness_locals = owner_witness_locals(
        orig_code,
        &function,
        data,
        d_nr,
        &scopes.views_to_materialise,
        &scopes.null_led_first,
    );
    for &v in &witness_locals {
        if !crate::keys::owner_witness_enabled() {
            break;
        }
        let Some(record) = function.tp(v).base().heap_def_nr() else {
            continue;
        };
        let name = format!("__own_{}", function.name(v));
        let w = function.add_temp_var(&name, &Type::Reference(record, Deps::none()));
        function.depend(w, w);
        function.set_skip_free(v);
        function.set_owner_witness(v, w);
        scopes.var_scope.insert(w, 0);
        scopes.var_order.push(w);
        scopes.owner_witness.insert(v, w);
        // `@FR-O-Witness` — the one dep list a witnessed local carries names the place
        // its LAST-parsed assignment read, so a view bound earlier (`t = x.tp` beside a later
        // `t = f()`) lost its base, and nothing kept that base's store alive for the local's
        // reads: a per-statement `x` was released under `t` (loft#2443).  Every named local a
        // view bind into `v` is rooted at joins the list, so its lifetime covers `v`'s.
        // A JOIN, not one dep per base: `depend` REPLACES the list, so a loop of it kept only
        // the last base — `t = x.tp` beside a never-run `t = m.tp` kept `m` alive and released
        // the per-statement `x` under `t` (loft#2628).
        let bases = crate::scopes::witness::view_bind_bases(orig_code, v, &function, data);
        if !bases.is_empty() {
            let mut joined: Vec<u16> = function.tp(v).depend();
            for b in bases {
                if !joined.contains(&b) {
                    joined.push(b);
                }
            }
            function.depend_on_all(v, &joined);
        }
    }
    // `@FR-O-Borrow` — a view must not outlive its source, and a local bound to a view more than
    // once views every source one of its binds named.  The parser's dep list names the place
    // the LAST-parsed bind read (`Function::change_var_type` adopts the incoming deps), so
    // `bl = match f(n) { B { b } => b[0]!, … }` followed by a rebind in a loop kept only the
    // second match's subject alive, and the first subject — a copy of `f`'s borrowed answer —
    // was released at its own `match` block's end while `bl` still read it.  The join is the
    // one the witnessed locals above take, less the bases that name no store of their own: a
    // view temp whose every source the local already reaches (`rnd = cx.p.nodes[i]!` binds
    // through an `_ncr_N` view of `cx`).  Joined, such a temp only narrows the local's scope to
    // the temp's own, which splits the local and gives the copy an owner witness that frees the
    // view (`covered_by_deps`).
    if crate::keys::rebind_view_base() {
        for v in rebound_view_locals(
            orig_code,
            &function,
            &scopes.owner_witness,
            &scopes.views_to_materialise,
        ) {
            let mut joined: Vec<u16> = function.tp(v).depend();
            let before = joined.len();
            for b in crate::scopes::witness::view_bind_bases(orig_code, v, &function, data) {
                if !joined.contains(&b) && !covered_by_deps(&function, b, &joined) {
                    joined.push(b);
                }
            }
            if joined.len() > before {
                function.depend_on_all(v, &joined);
            }
        }
    }
    scopes.store_flow = super::store_flow::StoreFlow::of(orig_code, function.count(), d_nr);
    // @PLN219 `@FR-B-Ref-Repoint` — the cell a `&` PARAMETER is re-pointed to (`slot =
    // &slot.left` names the field through a compiler-made cell, `Parser::repoint_slot_param`)
    // is read through the parameter for the rest of the call, where its own name is not
    // mentioned, so it lives for the whole function: a cell scoped to a loop body would give its
    // bytes to the next temporary while the parameter still points at them.  A LOCAL `&S` link
    // to a whole variable re-points through a cell the same way (`cur = &l; cur = &cur.next`,
    // `@FR-B-OutOfLine`), and is read through it after the loop that re-pointed it.
    let create_stack = data.def_nr("OpCreateStack");
    let mut slot_cells: Vec<u16> = Vec::new();
    orig_code.walk(&mut |nd| {
        if let Value::Set(p, val) = nd
            && (function.is_argument(*p) || data.slot_link_def(function.tp(*p)).is_some())
            && let Value::Call(op, args) = val.unspan()
            && *op == create_stack
            && let [Value::Var(c)] = args.as_slice()
            && function.is_compiler_generated(*c)
            && !function.is_argument(*c)
            && !slot_cells.contains(c)
        {
            slot_cells.push(*c);
        }
    });
    for &c in &slot_cells {
        scopes.var_scope.insert(c, 0);
        scopes.var_order.push(c);
    }
    // ⚠ @FR-N-Road (@PLN160) — this mechanism is NULLABLE BY CONSTRUCTION, and the dense
    // spelling of the same mixed-ownership local answers the identical question by STORE
    // IDENTITY (`OpFreeRefIfDistinct`, plus the `_old_` guard at the rebind).  @C90 makes the two
    // spellings the same slot, so nullability does not require a runtime flag here and the
    // divergence is an accident of this site.  Reach: 5 of 1311 corpus files emit a `__lbo_`.
    // Not folded — whether it CAN be is unmeasured (the falsification was attempted and its own
    // control caught it going vacuous), and it belongs to @PLN155's question, "a limited amount
    // of code that verifies if a free is needed", rather than to @PLN160's.  Note also that
    // `__own_` has `LOFT_NO_OWNER_WITNESS=1` and this one has no `LOFT_NO_*` switch at all, so
    // the one of the three whose necessity cannot be shown is the one with no bisect step.
    // loft#1515 — the per-path hand-offs an author wrote, and one boolean per STOPPED variable
    // to record whether the copy that stops it actually ran.  Minted here rather than during
    // the scan for the reason `local_owns` is: the flag has to exist before the body is walked,
    // so its `false` initialiser can be placed at the top.  The stopped side is the SOURCE for
    // a copy that takes its release and the DESTINATION for a copy off a PARAMETER, because the
    // caller owns what it holds (`per_path_stops`).  Stopped on every path instead, the second
    // lost a release: after `x = mk(); if c { x = p; }` the stopped `x` left `mk()` unreleased
    // on the path where the copy did not run (heap-history.md `D-heap-7`, the branch not taken).
    // `(H-Drop)` — the locals that hold the caller's record on every path, marked before any reader
    // of `copy_moves_drop_from` runs: the per-path registration just below, the statement scan, and
    // the double-move lint after the scope pass all read the mark through that one decider.
    let caller_records = caller_record_locals(orig_code, &function, data);
    for v in caller_records {
        function.mark_caller_record(v);
    }
    // A copy that stops its DESTINATION written in a LOOP body is per path too — per iteration: the
    // next pass displaces what this one copied, so the answer is the flag's (heap-history.md `D-heap-7`, the
    // loop).  A copy that moves its source's release keeps the loop's early seed.
    crate::data::checkpoint_def("scopes/scan/loop-copies", data, d_nr);
    let loop_copies = loop_self_stopping_copies(orig_code, &function, data);
    let refilled = refilled_deeper(orig_code, &function);
    scopes.per_path_pairs = per_path_handoffs(orig_code, &refilled)
        .into_iter()
        .chain(loop_copies)
        .filter(|&(dst, src)| per_path_stops(&function, data, dst, src).is_some())
        .collect();
    for v in hooked_par_rows(orig_code, &function, data) {
        function.mark_par_row(v);
    }
    let mut stopped: Vec<u16> = scopes
        .per_path_pairs
        .iter()
        .filter_map(|&(dst, src)| per_path_stops(&function, data, dst, src))
        .collect();
    stopped.sort_unstable();
    stopped.dedup();
    for var in stopped {
        scopes.mint_handoff_flag(&mut function, var);
    }
    // D-heap-14 — the same per-path fact for a copy that hands a droppable to a CONTAINER inside
    // a branch arm: a field, an element, a construction or a return buffer.  Recorded as the pair
    // `(u16::MAX, source)` beside the `Set` pairs above, so the collector keeps the source out of
    // the static set, and the scan sets the source's flag where the copy runs.
    crate::data::checkpoint_def("scopes/scan/handoffs", data, d_nr);
    for src in arm_container_handoffs(orig_code, &function, data, &refilled) {
        scopes.per_path_pairs.insert((u16::MAX, src));
        scopes.mint_handoff_flag(&mut function, src);
    }
    scopes.owned_handle_members = owned_handle_members(orig_code, &function, data);
    for v in mixed_handle_views(orig_code, &function, data) {
        function.clear_skip_free(v);
        scopes.mint_handoff_flag(&mut function, v);
        scopes.handle_views.insert(v);
    }
    // D-heap-23 — the store behind a collection the function owns, whose elements a
    // whole-collection copy moved elsewhere, stops releasing them on the path the copy ran.
    let backings = [&scopes.vector_backings, &scopes.producer_owned];
    for backing in collection_handoffs(orig_code, &function, data, backings) {
        scopes.per_path_pairs.insert((u16::MAX, backing));
        scopes.mint_handoff_flag(&mut function, backing);
    }
    // loft#1336 / `(H-Drop)` — a witnessed local assigned a copy off a PARAMETER, anywhere in the
    // body: the witness releases the store the copy is and must skip its hook, so the local gets
    // the same flag.  Sorted, so the flags are minted in one order on every compile.
    let mut witnessed_by_owner: Vec<u16> = scopes.owner_witness.keys().copied().collect();
    witnessed_by_owner.sort_unstable();
    for v in witnessed_by_owner {
        if assigns_a_self_stopping_copy(orig_code, &function, data, v) {
            scopes.mint_handoff_flag(&mut function, v);
        }
    }
    // `(H-Drop)` — a local assigned a copy off a FLAGGED local inherits that flag at the copy
    // (`scan_set`), so it needs a flag of its own: the record it takes is not its to release on
    // exactly the paths it was not the source's.  A fixpoint, because a copy of such a copy
    // inherits in turn.
    crate::data::checkpoint_def("scopes/scan/copy-pairs", data, d_nr);
    let copy_pairs = local_copy_pairs(orig_code, &function, data);
    loop {
        let mut minted = false;
        for &(dst, src) in &copy_pairs {
            if scopes.handed_off.contains_key(&src) && !scopes.handed_off.contains_key(&dst) {
                scopes.mint_handoff_flag(&mut function, dst);
                minted = true;
            }
        }
        if !minted {
            break;
        }
    }
    crate::data::checkpoint_def("scopes/scan/displace", data, d_nr);
    let displace_locals =
        nullable_locals_that_displace(orig_code, &function, data, &scopes.null_led_first);
    for &v in &displace_locals {
        // loft#1522 — keyed by the VAR, not by its name.  `add_temp_var` identifies a temp by
        // name and hands back the existing one, so two locals of the same name in SIBLING
        // scopes (`for … { y: S? = … }` twice, which is ordinary) shared one ownership bit —
        // and the second got no guarded free at all, leaving its displaced store to whatever
        // free site happened to be left.  A per-run ownership fact belongs to one binding; the
        // `#` matches the compiler's own `i#index` spelling and cannot collide with a user
        // name.
        let name = format!("__lbo_{}#{v}", function.name(v));
        let flag = function.add_temp_var(&name, &Type::Boolean);
        scopes.var_scope.insert(flag, 0);
        scopes.var_order.push(flag);
        scopes.local_owns.insert(v, flag);
    }
    // A nullable heap local that holds a PROJECTION VIEW owns no store it must free (a view
    // is never owned, @FR-O-Owner).  Mark it never-free (@FR-O-Override) so no free releases
    // the viewed store it displaces at a reassignment (the caller's nested record, or a
    // local's field).  The two mixed-ownership shapes that DO own a store are
    // excluded: a solely-owned minting call keeps its loft#1200 runtime flag, and a view+mint
    // mix its owner witness (loft#1336).  What remains frees nothing of its own, so this
    // leaks nothing.
    for v in nullable_view_locals(orig_code, &function, data) {
        if !displace_locals.contains(&v)
            && !witness_locals.contains(&v)
            && !scopes.views_to_materialise.contains_key(&v)
        {
            function.set_skip_free(v);
        }
    }
    // The scan reads `orig_code` and writes the body back only below, so the
    // ownership oracle's whole-function walk holds for the whole scan: done once, not once per
    // call site `inline_struct_return` asks about.
    crate::data::checkpoint_def("scopes/scan/param-mints", data, d_nr);
    let defs_memo = crate::use_analysis::defs_memo_scope(data, d_nr);
    crate::data::checkpoint_def("scopes/scan/walk", data, d_nr);
    let mut code = scopes.scan(orig_code, &mut function, data);
    crate::data::checkpoint_def("scopes/scan/after", data, d_nr);
    drop(own_memo);
    drop(defs_memo);
    // The witness starts FALSE: on entry the buffer holds the CALLER's store, which this
    // function must never release.  A transition site is reachable with no prior assignment at
    // all (`fn g() -> Res { mk(2) }`), and `needs_pre_init` does not cover `boolean`, so an
    // uninitialised slot would read as garbage and free the caller's buffer.
    if let Some((_, flag)) = scopes.rbuf_witness
        && let Some(bl) = body_block_mut(&mut code)
    {
        bl.operators.insert(0, v_set(flag, Value::Boolean(false)));
    }
    // The entry witness names what the buffer holds BEFORE any statement can rebind it.
    if let Some((buf, w)) = scopes.entry_witness
        && let Some(bl) = body_block_mut(&mut code)
    {
        if starts_null {
            bl.operators.insert(
                0,
                v_set(
                    buf,
                    Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new()),
                ),
            );
        }
        bl.operators.insert(
            0,
            v_set(
                w,
                Value::Call(data.def_nr("OpRefAlias"), vec![Value::Var(buf)]),
            ),
        );
    }
    // Every per-local witness starts FALSE for the same reason: before the local's first
    // assignment there is no store of its own to release, and an uninitialised boolean slot
    // would read as garbage and free one.
    if !scopes.local_owns.is_empty()
        && let Some(bl) = body_block_mut(&mut code)
    {
        let mut flags: Vec<u16> = scopes.local_owns.values().copied().collect();
        flags.sort_unstable();
        for flag in flags.into_iter().rev() {
            bl.operators.insert(0, v_set(flag, Value::Boolean(false)));
        }
    }
    // loft#1515 — and every hand-off flag, for the same reason: before the branch runs no
    // copy has taken the source's release, so an uninitialised slot would read as garbage and
    // suppress a release that is owed.
    if !scopes.tuple_moved.is_empty()
        && let Some(bl) = body_block_mut(&mut code)
    {
        let mut flags: Vec<u16> = scopes.tuple_moved.values().copied().collect();
        flags.sort_unstable();
        for flag in flags.into_iter().rev() {
            bl.operators.insert(0, v_set(flag, Value::Boolean(false)));
        }
    }
    if !scopes.handed_off.is_empty()
        && let Some(bl) = body_block_mut(&mut code)
    {
        let mut flags: Vec<u16> = scopes.handed_off.values().copied().collect();
        flags.sort_unstable();
        for flag in flags.into_iter().rev() {
            bl.operators.insert(0, v_set(flag, Value::Boolean(false)));
        }
    }
    // An owner witness starts at the null SENTINEL (`store_nr == u16::MAX`): before the
    // local's first owning assignment there is no store of its own to release, and
    // `OpFreeRef` of the sentinel is a no-op (@FR-H-FreeNull).  Spelled as the sentinel
    // call and not as `null`, because a heap local's `= null` lowers to `OpInitRef` — a
    // stack-record placeholder the allocator is expected to replace — and a free of THAT is
    // the `#306` refusal.
    // @PLN219 — a slot cell is declared at the top, where every backend gives it the frame's
    // lifetime; a cell first set in a loop body was otherwise declared inside it.
    if !slot_cells.is_empty()
        && let Some(bl) = body_block_mut(&mut code)
    {
        for &c in slot_cells.iter().rev() {
            bl.operators.insert(
                0,
                v_set(c, Value::Call(data.def_nr("OpNullRefSentinel"), vec![])),
            );
        }
    }
    if !scopes.owner_witness.is_empty()
        && let Some(bl) = body_block_mut(&mut code)
    {
        let mut witnesses: Vec<u16> = scopes.owner_witness.values().copied().collect();
        witnesses.sort_unstable();
        witnesses.dedup();
        for w in witnesses.into_iter().rev() {
            bl.operators.insert(
                0,
                v_set(w, Value::Call(data.def_nr("OpNullRefSentinel"), vec![])),
            );
        }
    }
    // @FR-O-Override — a temp whose value a consuming op takes over (`mark_lift_handoff`'s
    // store hand-off: `OpReplaceKeyed` with its source-free bit) owns nothing at ANY later
    // free, not only at scope exit.  The op either freed the store or declined because it
    // was a protected borrow, and neither is the temp's to release.  Marked never-free, the
    // rebind on the next pass through a loop emits no displaced-store free on either
    // backend — that free released the slot the op had already freed, which by then was
    // whatever the allocator had handed it to next.
    let mut transferred: Vec<u16> = scopes.free_transferred.iter().copied().collect();
    transferred.sort_unstable();
    for v in transferred {
        function.set_skip_free(v);
    }
    // lift vars from `scan_args` are assigned inside conditional branches but
    // their `OpFreeRef` lives at function exit; prepend the null-inits so codegen
    // reserves their slot along every path (see the original comment in check).
    if !scopes.lift_vars.is_empty()
        && let Some(bl) = body_block_mut(&mut code)
    {
        for &v in scopes.lift_vars.iter().rev() {
            bl.operators.insert(0, v_set(v, Value::Null));
        }
    }
    if !scopes.entry_inits.is_empty() {
        let mut inits: Vec<(u16, u16)> = scopes
            .entry_inits
            .iter()
            .filter_map(|v| scopes.var_scope.get(v).map(|s| (*s, *v)))
            .collect();
        inits.sort_unstable();
        inits.dedup();
        prepend_scope_inits(&mut code, &inits);
    }
    if !scopes.lift_texts.is_empty()
        && let Some(bl) = body_block_mut(&mut code)
    {
        for &v in scopes.lift_texts.iter().rev() {
            bl.operators.insert(0, v_set(v, Value::Text(String::new())));
        }
    }
    reuse_record_buffers(
        &mut code,
        &mut function,
        data,
        d_nr,
        &PoolFacts {
            witness_buffer: &scopes.witness_buffer,
            minted_pairs: &scopes.minted_pairs,
            handed_out: &scopes.handed_out,
            reassigned: &reassigned_locals(&scopes),
        },
    );
    lazy_buffer_mints(&mut code, &mut function, data);
    super::capture_builds::insert_lift_let_go(&mut code, &function, data, &scopes.lift_let_go);
    function.set_capture_builds(std::mem::take(&mut scopes.capture_build_backing));
    function.set_adopter_released(scopes.adopter_released.drain().collect());
    data.bodies[d_nr as usize].code = code;
    data.set_body(d_nr, function);
    crate::data::checkpoint_def("scopes/scan/checks", data, d_nr);
    // The locals the exit sweep passes over because their store moved on: to a bind, or (a closure
    // record, `@FR-L-CapKeep`) to the fn-ref it was built for.
    #[cfg(debug_assertions)]
    let moved: HashSet<u16> = (scopes.var_scope.keys().copied())
        .filter(|&v| scopes.moved_join_vars.contains(&v) || scopes.closure_keep.record_moved(v))
        .collect();
    #[cfg(debug_assertions)]
    check_ref_leaks(
        &data.bodies[d_nr as usize].code,
        &data.bodies[d_nr as usize].variables,
        data,
        &data.definitions[d_nr as usize].name.clone(),
        &data.definitions[d_nr as usize].returned.clone(),
        &scopes.var_scope,
        &moved,
    );
    #[cfg(debug_assertions)]
    check_arg_ref_allocs(
        &data.bodies[d_nr as usize].code,
        &data.bodies[d_nr as usize].variables,
        &data.definitions[d_nr as usize].name.clone(),
    );
    #[cfg(debug_assertions)]
    check_text_return(
        &data.bodies[d_nr as usize].code,
        &data.bodies[d_nr as usize].variables,
        &data.definitions[d_nr as usize].name.clone(),
        &data.definitions[d_nr as usize].returned.clone(),
        data,
    );
    let written_out = std::mem::take(&mut scopes.written_out);
    // Skipped by a sweep as a view, and an owner by the end of the scan: a later bind
    // stripped its deps.  The caller rescans with these read as owners from the start.
    let late: HashSet<u16> = if crate::keys::late_owner_rescan_off() {
        HashSet::default()
    } else {
        let vars = &data.bodies[d_nr as usize].variables;
        scopes
            .skipped_viewers
            .iter()
            .copied()
            // @FR-O-Proxy asks oracle — which skipped viewers ended the scan as owners, for the
            // rescan; it emits nothing, and the rescan's own frees consult the override.
            .filter(|&v| !late_owners.contains(&v) && v < vars.count() && vars.proxy_says_owned(v))
            .collect()
    };
    for (v_nr, scope) in scopes.var_scope {
        data.bodies[d_nr as usize].variables.set_scope(v_nr, scope);
    }
    (written_out, late)
}

/// For every `Set(v, CallRef)` in `node`, the `Join` base the oracle names for it, grouped by
/// `v`.  Sets whose value is not a nameable `Join` contribute nothing.
fn callref_join_bases_in(node: &Value, data: &Data, d_nr: u32) -> HashMap<u16, HashSet<u16>> {
    fn walk(node: &Value, data: &Data, d_nr: u32, out: &mut HashMap<u16, HashSet<u16>>) {
        if let Value::Set(v, rhs) = node.unspan()
            && matches!(rhs.unspan(), Value::CallRef(_, _))
            && let crate::use_analysis::Own::Join { base } =
                crate::use_analysis::ownership_of(data, d_nr, rhs)
            && base != u16::MAX
        {
            out.entry(*v).or_default().insert(base);
        }
        node.for_each_child(&mut |c| walk(c, data, d_nr, out));
    }
    let mut out = HashMap::default();
    walk(node, data, d_nr, &mut out);
    out
}

/// Variables that are the target of ANY `Set` node in `node`.  For a PARAMETER this is the
/// rebind test: its own bind is the call, so a single `Set` already means it stops naming
/// the caller's store (`v = other` on a value-const vector copies into a fresh buffer and
/// re-points the slot), and a witness compared against it afterwards names the wrong
/// store — @PLN157 § V-g's c11 freed the caller's vector that way.
pub(crate) fn assigned_in(node: &Value) -> HashSet<u16> {
    fn collect(node: &Value, out: &mut HashSet<u16>) {
        if let Value::Set(v, _) = node.unspan() {
            out.insert(*v);
        }
        node.for_each_child(&mut |c| collect(c, out));
    }
    let mut out = HashSet::default();
    collect(node, &mut out);
    out
}

/// The locals assigned more than once, as the record-buffer pool asks it (`@FR-O-LazyBuffer`
/// with `@FR-O-Buffer`): a result local bound again releases the store it displaces, which
/// under reuse is the pooled buffer.  A local whose other binds are the nulls in front of it
/// on every pass displaces nothing (`null_led_first_binds_in`, loft#1643).
///
/// The body counts are keyed by the ORIGINAL variable and cover every sibling scope at once,
/// so the original is answered from them (an over-count, in the safe direction).  A SPLIT
/// COPY is a variable of its own that no body count names, so it is answered from its own
/// binds: two sibling loops binding `y`, the second twice, left the second loop's copy out of
/// the set, and its buffer was pooled and freed by its own rebind (loft#1954).  A copy of a
/// null-led local keeps the exemption, because the one real bind and the nulls leading it sit
/// in one enclosing block and so in one copy.
fn reassigned_locals(scopes: &Scopes) -> HashSet<u16> {
    let mut out: HashSet<u16> = scopes
        .multi_assigned
        .difference(&scopes.null_led_first)
        .copied()
        .collect();
    for (&copy, &(orig, binds)) in &scopes.split_binds {
        if binds >= 2 && !scopes.null_led_first.contains(&orig) {
            out.insert(copy);
        }
    }
    out
}

/// Variables that are the target of two or more `Set` nodes anywhere in `node`.
pub(crate) fn multi_assigned_in(node: &Value) -> HashSet<u16> {
    fn count(node: &Value, out: &mut HashMap<u16, usize>) {
        if let Value::Set(v, _) = node.unspan() {
            *out.entry(*v).or_insert(0) += 1;
        }
        node.for_each_child(&mut |c| count(c, out));
    }
    let mut counts = HashMap::default();
    count(node, &mut counts);
    counts
        .into_iter()
        .filter(|&(_, n)| n >= 2)
        .map(|(v, _)| v)
        .collect()
}

/// The `??` hoists (`__ncc_N`) whose every bind is a whole LOCAL or a null — never a projection,
/// a call or a construction.  `@FR-B-Copy` / `@FR-B-View`.
///
/// A subject that is not a variable is hoisted into a temp that VIEWS what the subject
/// evaluated to, and whether the binding of the `??` copies it depends on what that was.  A
/// projection (`v[i] ?? d`, `o.inner ?? d`) is a place, and the binding views it as its plain
/// spelling does.  A whole local reached through a cast or a branch (`(e as B?) ?? d`,
/// `(if c { s } else { null }) ?? d`) is a VALUE, and the plain bind of a value copies — so
/// the hoist has to be read as the local it holds, or the binding aliases it (loft#1752).
///
/// Read off the hoist's own `Set`s, so both the parser's single bind (`__ncc = if c { s }
/// else { null }`) and the per-arm binds the sink writes out of it are seen.  A local counts
/// only when the author wrote it: a compiler temp is a slot inside something else.
fn whole_value_hoists_in(code: &Value, function: &Function, data: &Data) -> HashSet<u16> {
    // `Some(true)`: a whole local on some path; `Some(false)`: only nulls; `None`: anything else.
    fn tails(v: &Value, function: &Function, data: &Data) -> Option<bool> {
        match v.unspan() {
            Value::Var(x) => (!function.is_compiler_generated(*x)).then_some(true),
            Value::Null => Some(false),
            Value::Call(d, a)
                if a.is_empty()
                    && matches!(
                        data.def(*d).name(),
                        "OpNullRefSentinel" | "OpConvRefFromNull"
                    ) =>
            {
                Some(false)
            }
            Value::If(_, t, f) => {
                let (t, f) = (tails(t, function, data)?, tails(f, function, data)?);
                Some(t || f)
            }
            Value::Block(bl) if !matches!(bl.result.base(), Type::Void | Type::Null) => {
                tails(bl.operators.last()?, function, data)
            }
            _ => None,
        }
    }
    // The hoists with a whole local on some path, then minus any with a bind that is neither a
    // local nor null.  In this order the set stays unallocated for the (usual) function whose
    // hoists hold no whole local, which is every hoist in the stdlib (`frontend_counts`).
    let mut whole: HashSet<u16> = HashSet::default();
    code.walk(&mut |n| {
        if let Value::Set(v, rhs) = n.unspan()
            && is_discharge_hoist(function, *v)
            && tails(rhs, function, data) == Some(true)
        {
            whole.insert(*v);
        }
    });
    if !whole.is_empty() {
        // A `None` bind disqualifies; a bind that is only null neither makes nor breaks it.
        code.walk(&mut |n| {
            if let Value::Set(v, rhs) = n.unspan()
                && whole.contains(v)
                && tails(rhs, function, data).is_none()
            {
                whole.remove(v);
            }
        });
    }
    // A `par` loop's result is a whole value of its row under a name of the lowering's, bound
    // once: a hoist by the same reading.
    let row = data.def_nr("n_parallel_buf_get_ref");
    code.walk(&mut |n| {
        if let Value::Set(v, rhs) = n.unspan()
            && reads_par_row(rhs, row)
        {
            whole.insert(*v);
        }
    });
    whole
}

/// `@FR-H-Drop`, loft#3053 — the rows whose hook the scope pass runs at their round's end.
/// `LOFT_NO_PAR_ROW_HOOK=1` finds none.
fn hooked_par_rows(code: &Value, function: &Function, data: &Data) -> Vec<u16> {
    if crate::env_once!(std::env::var_os("LOFT_NO_PAR_ROW_HOOK").is_some()) {
        return Vec::new();
    }
    droppable_par_rows(code, function, data)
}

/// `@FR-H-Drop` — the variables bound to a row of a `par` loop that owns its rows (the row count is
/// all they view) and whose type runs a hook at its end.  A worker's answer that is the caller's own
/// record views that record too, and the caller releases it.
pub(crate) fn droppable_par_rows(code: &Value, function: &Function, data: &Data) -> Vec<u16> {
    let mut out = Vec::new();
    let row = data.def_nr("n_parallel_buf_get_ref");
    code.walk(&mut |n| {
        if let Value::Set(v, rhs) = n.unspan()
            && reads_par_row(rhs, row)
            && matches!(function.tp(*v).depend()[..], [len] if function.label(len).starts_with("_par_len_"))
            && data.release_cascade_nr(function.tp(*v)) != u32::MAX
        {
            out.push(*v);
        }
    });
    out
}

/// Does `rhs` read a whole row of a `par` queue (`row` is `n_parallel_buf_get_ref`), itself or the
/// collection its result record holds?
fn reads_par_row(rhs: &Value, row: u32) -> bool {
    match rhs.unspan() {
        Value::Call(d, _) if *d == row => true,
        Value::Call(_, args) => args.first().is_some_and(|a| reads_par_row(a, row)),
        _ => false,
    }
}

/// The compiler temps a value block binds from a PROJECTION and hands back as its tail — `{
/// _mv_inner = OpRefFromChildRec(..); _mv_inner }`, a `match` arm's payload binding.
/// `@FR-B-View`, `@FR-H-Materialise`.
///
/// Such a tail is the projection wearing a compiler name, exactly as a `??` hoist is
/// ([`is_discharge_hoist`]), so an arm that ends in it copies where the projection spelled
/// inline would (`Scopes::arm_bind`).  Read off the block that binds it, not off the name: a
/// temp counts only when every bind of it that is not null is a projection.
fn arm_projection_temps_in(code: &Value, function: &Function, data: &Data) -> HashSet<u16> {
    let is_projection = |rhs: &Value| matches!(rhs.unspan(), Value::Call(d, _) if crate::use_analysis::is_projection_op(data, *d));
    let mut temps: HashSet<u16> = HashSet::default();
    code.walk(&mut |n| {
        if let Value::Block(bl) = n.unspan()
            && let Some(Value::Var(x)) = bl.operators.last().map(Value::unspan)
            && function.is_compiler_generated(*x)
            && !is_discharge_hoist(function, *x)
            && bl
                .operators
                .iter()
                .any(|op| matches!(op.unspan(), Value::Set(v, rhs) if v == x && is_projection(rhs)))
        {
            temps.insert(*x);
        }
    });
    if temps.is_empty() {
        return temps;
    }
    code.walk(&mut |n| {
        if let Value::Set(v, rhs) = n.unspan()
            && temps.contains(v)
            && !matches!(rhs.unspan(), Value::Null)
            && !is_projection(rhs)
        {
            temps.remove(v);
        }
    });
    temps
}

/// Variables with exactly ONE bind that is not a `null` (a `Value::Null` or the
/// `OpNullRefSentinel` an explicit `x: T? = null` lowers to), and at least one that is.
/// On every path that reaches the one real bind the local holds the sentinel, so that bind
/// is a FIRST bind in `@FR-O-Move`'s sense, whoever wrote the null before it.
pub(crate) fn null_led_in(node: &Value, data: &Data) -> HashSet<u16> {
    fn is_null(v: &Value, data: &Data) -> bool {
        match v.unspan() {
            Value::Null => true,
            Value::Call(d, a) => a.is_empty() && data.def(*d).name() == "OpNullRefSentinel",
            _ => false,
        }
    }
    fn count(node: &Value, data: &Data, out: &mut HashMap<u16, (usize, usize)>) {
        if let Value::Set(v, value) = node.unspan() {
            let e = out.entry(*v).or_insert((0, 0));
            if is_null(value, data) {
                e.0 += 1;
            } else {
                e.1 += 1;
            }
        }
        node.for_each_child(&mut |c| count(c, data, out));
    }
    let mut counts = HashMap::default();
    count(node, data, &mut counts);
    counts
        .into_iter()
        .filter(|&(_, (nulls, real))| nulls >= 1 && real == 1)
        .map(|(v, _)| v)
        .collect()
}

/// Variables whose one real bind can hold nothing but the sentinel it overwrites: every bind
/// but one writes `null`, and a null is written EARLIER in a block that ENCLOSES that real bind
/// with no loop between the two.  So every path to the real bind wrote the null first, on
/// every pass, and the bind displaces no store — the author's `x: T? = null; if c { x = mk() }`
/// inside a loop body, which `(B-Scope)` makes the spelling of a local an arm assigns and a
/// later statement reads.  Two nulls that do not qualify: one written only OUTSIDE the loop
/// the real bind sits in (the second pass's bind displaces the first pass's store), and one in
/// a sibling arm (the path through the other arm reaches the bind without it).  A record literal
/// is a null and then an `OpDatabase` that fills the local in place, with no second `Set`: the
/// bind after `c = Rec { … }` displaces that record, so such a local is not one of these either.
///
/// Stricter than [`null_led_in`], which counts binds and reads no position.
pub(crate) fn null_led_first_binds_in(node: &Value, data: &Data) -> HashSet<u16> {
    fn is_null(v: &Value, data: &Data) -> bool {
        match v.unspan() {
            Value::Null => true,
            Value::Call(d, a) => a.is_empty() && data.def(*d).name() == "OpNullRefSentinel",
            _ => false,
        }
    }
    /// A region is a block, a loop body or an `if` arm: `(id, is_loop)`.
    type Regions = Vec<(usize, bool)>;
    #[derive(Default)]
    struct Binds {
        nulls: Vec<Regions>,
        reals: usize,
        led: bool,
        null_after_real: bool,
        filled_in_place: bool,
    }
    struct Walk<'a> {
        data: &'a Data,
        database: u32,
        regions: Regions,
        next: usize,
        out: HashMap<u16, Binds>,
    }
    impl Walk<'_> {
        fn region(&mut self, node: &Value, is_loop: bool) {
            self.next += 1;
            self.regions.push((self.next, is_loop));
            self.node(node);
            self.regions.pop();
        }
        fn node(&mut self, node: &Value) {
            match node.unspan() {
                Value::If(test, t, f) => {
                    self.node(test);
                    self.region(t, false);
                    self.region(f, false);
                    return;
                }
                Value::Loop(_) | Value::Block(_) => {
                    let is_loop = matches!(node.unspan(), Value::Loop(_));
                    self.next += 1;
                    self.regions.push((self.next, is_loop));
                    node.unspan().for_each_child(&mut |c| self.node(c));
                    self.regions.pop();
                    return;
                }
                _ => {}
            }
            node.unspan().for_each_child(&mut |c| self.node(c));
            if let Value::Call(d, args) = node.unspan()
                && *d == self.database
                && let Some(Value::Var(v)) = args.first().map(Value::unspan)
            {
                self.out.entry(*v).or_default().filled_in_place = true;
            }
            if let Value::Set(v, value) = node.unspan() {
                let here = self.regions.clone();
                let e = self.out.entry(*v).or_default();
                if is_null(value, self.data) {
                    if e.reals == 0 {
                        e.nulls.push(here);
                    } else {
                        e.null_after_real = true;
                    }
                } else {
                    e.reals += 1;
                    e.led = e
                        .nulls
                        .iter()
                        .any(|n| here.starts_with(n) && here[n.len()..].iter().all(|&(_, lp)| !lp));
                }
            }
        }
    }
    let mut w = Walk {
        data,
        database: data.def_nr("OpDatabase"),
        regions: Vec::new(),
        next: 0,
        out: HashMap::default(),
    };
    w.node(node);
    w.out
        .into_iter()
        .filter(|(_, b)| b.reals == 1 && b.led && !b.null_after_real && !b.filled_in_place)
        .map(|(v, _)| v)
        .collect()
}

/// How many nodes of `node` name each variable: a read, a write, a tuple member read or
/// write, a fn-ref's closure slot or projection, a call through a fn-ref local and an
/// iterator's own variable.  A count, so a region's share of it says whether a variable is
/// mentioned anywhere else.
pub(crate) fn var_mentions_in(node: &Value) -> HashMap<u16, usize> {
    fn count(node: &Value, out: &mut HashMap<u16, usize>) {
        let named = match node.unspan() {
            Value::Var(v)
            | Value::Set(v, _)
            | Value::TupleGet(v, _)
            | Value::TuplePut(v, _, _)
            | Value::FnRefDnr(v)
            | Value::CallRef(v, _)
            | Value::Iter(v, _, _, _) => Some(*v),
            Value::FnRef(_, v, _) if *v != u16::MAX => Some(*v),
            _ => None,
        };
        if let Some(v) = named {
            *out.entry(v).or_insert(0) += 1;
        }
        node.for_each_child(&mut |c| count(c, out));
    }
    let mut counts = HashMap::default();
    count(node, &mut counts);
    counts
}

/// Does this reassignment displace a store the function OWNS through a callee that
/// mints its own?
///
/// The shape is `v = f(…, v, …)` with `v` sitting at `f`'s hidden return-buffer
/// attribute — the NRVO hand-off that lets a callee build its result straight into
/// the destination instead of into a work-ref of its own.  The hand-off is only
/// taken when `f` actually delivers through that buffer.  A callee whose return
/// ADOPTS a fresh store (`Definition::return_adopts_fresh_store`, the carried
/// adopt-vs-copy fact) allocates for itself and never reads the buffer, so the store
/// `v` held before the call is displaced and unreachable.
///
/// Answering "yes" only licenses the free; whether the displaced store is this
/// function's to release is a separate question that @FR-O-Latest answers (the caller
/// checks `owned_refs` first).  `v` must not be read anywhere ELSE in the call — a
/// pre-Set free would then destroy data the call still reads.
/// The hidden return-buffer PARAMETER of `d_nr`, as a variable number — or `None` when the
/// function has none.
///
/// Which attribute is the buffer is `Definition::hidden_return_buffer_attr`'s question; this
/// resolves it to the slot the body actually assigns.
pub(crate) fn hidden_return_buffer_var(d_nr: u32, function: &Function, data: &Data) -> Option<u16> {
    let def = data.def(d_nr);
    let idx = def.hidden_return_buffer_attr()?;
    let v = function.var(def.attributes().get(idx)?.var_name());
    (v != u16::MAX).then_some(v)
}

/// `@FR-O-Borrow` — does joining `b` into a local's deps `deps` name no new store?  True for
/// a view `b` (deps other than itself) whose every source is already in `deps` or reached
/// from them through the deps of the variables `deps` names: such a `b` holds no store, so the
/// stores the local must keep are already kept.  A `b` that owns its store (no other deps) is
/// never covered — it is the store the join exists to keep.
fn covered_by_deps(function: &Function, b: u16, deps: &[u16]) -> bool {
    let count = function.count() as usize;
    let sources: Vec<u16> = function
        .tp(b)
        .depend()
        .into_iter()
        .filter(|&d| d != b)
        .collect();
    if sources.is_empty() {
        return false;
    }
    let mut reached: Vec<u16> = deps.to_vec();
    let mut i = 0;
    // Each round reads one variable's deps; a variable enters `reached` once, so the walk ends
    // after at most `count` rounds.
    while i < reached.len() {
        let x = reached[i];
        i += 1;
        if (x as usize) < count {
            for d in function.tp(x).depend() {
                if !reached.contains(&d) {
                    reached.push(d);
                }
            }
        }
    }
    sources.iter().all(|d| reached.contains(d))
}

/// `@FR-O-Borrow` — the locals bound to a VIEW more than once: a record or a struct-enum that
/// borrows from another variable (its deps name one) and is assigned by two or more binds.  A
/// local bound once already carries its one bind's deps.  A witnessed local takes the join by
/// its own protocol, and a MATERIALISED one owns the copy its bind took (`@FR-B-Copy`), so
/// neither is one; an argument's binds are the caller's, and a compiler temp releases its own
/// store by its own rule.
fn rebound_view_locals(
    code: &Value,
    function: &Function,
    owner_witness: &HashMap<u16, u16>,
    materialised: &HashMap<u16, crate::scopes::disturbance::Disturbance>,
) -> Vec<u16> {
    let mut binds: HashMap<u16, usize> = HashMap::default();
    fn count(v: &Value, out: &mut HashMap<u16, usize>) {
        if let Value::Set(x, _) = v.unspan() {
            *out.entry(*x).or_insert(0) += 1;
        }
        v.for_each_child(&mut |c| count(c, out));
    }
    count(code, &mut binds);
    let mut out: Vec<u16> = binds
        .into_iter()
        .filter(|&(v, n)| {
            n > 1
                && (v as usize) < function.count() as usize
                && !function.is_argument(v)
                && !function.is_compiler_generated(v)
                && !owner_witness.contains_key(&v)
                && !materialised.contains_key(&v)
                && matches!(
                    function.tp(v).base(),
                    Type::Reference(_, _) | Type::Enum(_, true, _)
                )
                && function.tp(v).depend().iter().any(|&d| d != v)
        })
        .map(|(v, _)| v)
        .collect();
    out.sort_unstable();
    out
}

/// Per local, the frame temporaries its assignments bind it to a view of — see
/// `Scopes::view_temps`.
pub(crate) fn view_temps_in(node: &Value, vars: &Function, data: &Data) -> HashMap<u16, Vec<u16>> {
    let mut out: HashMap<u16, Vec<u16>> = HashMap::default();
    node.walk(&mut |n: &Value| {
        if let Value::Set(v, rhs) = n.unspan()
            && let Some(t) = super::backings::literal_backing_of(rhs, vars, data)
                .or_else(|| super::backings::call_buffer_of(rhs, vars))
            && t != *v
        {
            let e = out.entry(*v).or_default();
            if !e.contains(&t) {
                e.push(t);
            }
        }
    });
    out
}

/// Per local, the record CONSTRUCTION work-refs its assignments adopt
/// (`lt = {#Object … __ref_p2_N}`, `construction_work_ref`) — see `Scopes::construction_temps`.
/// Only a local adopting two or more is listed: with one, the scan names the construction it
/// holds and disarms that work-ref itself.
pub(crate) fn construction_temps_in(node: &Value, vars: &Function) -> HashMap<u16, Vec<u16>> {
    let mut out: HashMap<u16, Vec<u16>> = HashMap::default();
    node.walk(&mut |n: &Value| {
        if let Value::Set(v, rhs) = n.unspan()
            && let Some(t) = super::backings::construction_work_ref(rhs, vars)
            && t != *v
        {
            let e = out.entry(*v).or_default();
            if !e.contains(&t) {
                e.push(t);
            }
        }
    });
    out.retain(|_, ts| ts.len() > 1);
    out
}

/// Is `rhs` an owning bind of the local `v` (`literal_moves_in`): does `v` have a store of its own
/// after it, on every path?
fn literal_owning_bind(rhs: &Value, v: u16, vars: &Function, data: &Data) -> bool {
    match rhs.unspan() {
        Value::Null => true,
        // loft#3344, `@FR-B-Copy` — a plain bind of another whole record the program named copies
        // it, so the local has a store of its own after it too (`y = other ?? S { … }` is such a
        // bind on one path and the literal on the other).
        Value::Var(x) => *x == v || copied_whole(*x, vars),
        Value::Call(d, _) => {
            let def = data.def(*d);
            let def_body = data.body(*d);
            def.name == "OpNullRefSentinel"
                || (def.name.starts_with("n_")
                    && (def_body.code != Value::Null || data.bodied_elsewhere.contains(d)))
        }
        // loft#3293 — a choice owns where every arm of it does: each arm's store is the
        // local's, and an arm's literal is moved out of its buffer as one bound directly is.
        Value::If(_, t, f) => {
            literal_owning_bind(t, v, vars, data) && literal_owning_bind(f, v, vars, data)
        }
        // A `??` whose holders the bind took (loft#3291).
        Value::Block(_) if super::binds_a_moved_join(vars, rhs) => true,
        Value::Block(b)
            if b.name != "ncc"
                && matches!(
                    b.operators.last().map(Value::unspan),
                    Some(Value::If(..) | Value::Call(..) | Value::Block(_) | Value::Null)
                ) =>
        {
            b.operators
                .last()
                .is_some_and(|tail| literal_owning_bind(tail, v, vars, data))
        }
        Value::Block(_) | Value::Insert(_) => {
            super::backings::construction_work_ref(rhs, vars).is_some()
        }
        _ => false,
    }
}

/// Is `x` a record or struct-enum the program named, which a plain bind copies whole?
fn copied_whole(x: u16, vars: &Function) -> bool {
    x < vars.count()
        && !vars.is_compiler_generated(x)
        && matches!(
            vars.tp(x).base(),
            Type::Reference(_, _) | Type::Enum(_, true, _)
        )
}

/// The local that every arm of `n` binds with its last statement, else `None`.
fn bound_by_every_arm(n: &Value) -> Option<u16> {
    match n.unspan() {
        Value::Set(v, _) => Some(*v),
        Value::Block(b) => bound_by_every_arm(b.operators.last()?),
        Value::Insert(ops) => bound_by_every_arm(ops.last()?),
        Value::If(_, t, f) => bound_by_every_arm(t).filter(|v| bound_by_every_arm(f) == Some(*v)),
        _ => None,
    }
}

/// loft#2594, `@FR-B-Copy` — the record locals a scope MOVES a literal's store into: bound two
/// or more times in their first binding (loft#2688: a bind after that binding's block ended is
/// another binding, `(B-Scope)`) (not counting the nulls that lead a single bind), every bind an owning one —
/// `null`, the local itself, a call (whose answer the bind copies or adopts), or a literal's
/// construction.  Such a local owns its store on every path, so where it adopts a literal built
/// in an outer-scope buffer (`scan_set`), the buffer hands it the store at the bind and is reset
/// to null behind it: the local is an ordinary owner, each rebind frees what it displaces, and
/// no pairing with the buffer (its exit compare, its displacement veto, its self-read lift) is
/// made.  A local with another kind of bind — a projection (`k = h.u`, a view, `@FR-B-View`),
/// a `??` that lends, a branch with such an arm, or with one a temp of its own releases
/// (`witness::has_an_arm_that_names_its_argument`) — keeps the pairing, as does a local bound once,
/// which keeps the buffer's store reuse across passes.  Decided before the scan because the scan's own type
/// of the local says whether it owns only after its last bind is read.
///
/// The third answer is `Scopes::bound_buffers`, over the same binds: a local whose first binding
/// has one bind is not in it, as nothing there displaces a store.
///
/// Only a local that can qualify — not an argument, not compiler-made, of a record or
/// struct-enum type — is counted, and a function with none is answered empty without a walk:
/// the pass runs on every function the scope pass sees, the standard library's among them.
fn literal_moves_in(
    code: &Value,
    vars: &Function,
    data: &Data,
    null_led_first: &HashSet<u16>,
) -> (HashSet<u16>, HashSet<u16>, HashMap<u16, Vec<u16>>) {
    /// The walk's state: the blocks around the node (`path`, each by the order it was entered),
    /// the next block's number, and per local the binds of its FIRST binding — the block path of
    /// its first bind, how many binds lie inside that block, and whether all of the local's
    /// binds own.
    struct Walk<'a> {
        candidate: &'a dyn Fn(u16) -> bool,
        path: Vec<usize>,
        next: usize,
        binds: HashMap<u16, (Vec<usize>, usize, bool)>,
        /// P3-D17 — the locals a `&` links (`OpCreateStack(l)`, a `&` argument or a local
        /// link): a whole write through the link rebinds the local, so its one bind is not
        /// its last.
        linked: HashSet<u16>,
        /// Per local, the buffers of the literals the binds of its first binding take
        /// (`Scopes::bound_buffers`).
        buffers: HashMap<u16, Vec<u16>>,
    }
    fn walk(n: &Value, vars: &Function, data: &Data, w: &mut Walk) {
        if let Value::Set(v, rhs) = n.unspan()
            && (w.candidate)(*v)
        {
            let owning = literal_owning_bind(rhs, *v, vars, data)
                && !super::witness::has_an_arm_that_names_its_argument(rhs, data);
            let path = w.path.clone();
            let e = w.binds.entry(*v).or_insert((path, 0, true));
            // loft#2688, `(B-Scope)` — a bind outside the block of the local's first bind starts
            // a NEW binding of the name (`for … { x = P { … }; }  x = id(p)`): it is not a
            // rebind of the first, so it does not count toward the first binding's binds.
            // `LOFT_NO_MOVE_PER_BINDING=1` counts every bind of the name again.
            if w.path.starts_with(&e.0) || !crate::keys::move_per_binding() {
                e.1 += 1;
                literal_buffers_of(*v, rhs, vars, data, &mut w.buffers);
            }
            e.2 &= owning;
        }
        if let Value::Call(d, args) = n.unspan()
            && data.def(*d).name == "OpCreateStack"
            && let Some(Value::Var(v)) = args.first().map(Value::unspan)
            && (w.candidate)(*v)
        {
            w.linked.insert(*v);
        }
        // loft#3293 — a bind every arm of an `if` makes (`rewrite_written_out`) is ONE bind, of
        // the block around the `if`: a later one there rebinds the local, whichever arm ran.
        let every_arm = match n.unspan() {
            Value::If(..) => bound_by_every_arm(n).filter(|&v| (w.candidate)(v)),
            _ => None,
        };
        if let Some(v) = every_arm {
            let path = w.path.clone();
            w.binds.entry(v).or_insert((path, 0, true));
        }
        let block = matches!(n.unspan(), Value::Block(_) | Value::Loop(_));
        if block {
            w.path.push(w.next);
            w.next += 1;
        }
        n.for_each_child(&mut |c| walk(c, vars, data, w));
        if let Some(v) = every_arm
            && let Some(e) = w.binds.get_mut(&v)
            && (w.path.starts_with(&e.0) || !crate::keys::move_per_binding())
        {
            e.1 -= 1;
        }
        if block {
            w.path.pop();
        }
    }
    let candidate = |v: u16| {
        v < vars.count()
            && !vars.is_argument(v)
            && !vars.is_compiler_generated(v)
            && matches!(
                vars.tp(v).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
    };
    if !(0..vars.count()).any(candidate) {
        return (HashSet::default(), HashSet::default(), HashMap::default());
    }
    let mut w = Walk {
        candidate: &candidate,
        path: Vec::new(),
        next: 0,
        binds: HashMap::default(),
        linked: HashSet::default(),
        buffers: HashMap::default(),
    };
    walk(code, vars, data, &mut w);
    let mut moves = HashSet::default();
    let mut linked = HashSet::default();
    let mut buffers = w.buffers;
    for (v, (_, count, owning)) in w.binds {
        // A local bound once has no rebind that could displace anything.
        if count < 2 {
            buffers.remove(&v);
        }
        if !owning || null_led_first.contains(&v) {
            continue;
        }
        if count >= 2 {
            moves.insert(v);
        } else if w.linked.contains(&v)
            && crate::keys::linked_literal_move()
            && !matches!(vars.tp(v).base(), Type::Reference(t, _) if data.is_tuple_def(*t))
        {
            moves.insert(v);
            linked.insert(v);
        }
    }
    (moves, linked, buffers)
}

/// Add to `out[v]` the buffers of the literals the bind `v = rhs` takes, without the ones it
/// moves into `v` itself.
fn literal_buffers_of(
    v: u16,
    rhs: &Value,
    vars: &Function,
    data: &Data,
    out: &mut HashMap<u16, Vec<u16>>,
) {
    let mut buffers = Vec::new();
    super::capture_builds::adopted_work_refs(rhs, vars, data, &mut buffers);
    if buffers.is_empty() {
        return;
    }
    let moved = super::scan_set::moved_join_holders(rhs, vars, data);
    let known = out.entry(v).or_default();
    for b in buffers {
        if b != v && !moved.contains(&b) && !known.contains(&b) {
            known.push(b);
        }
    }
}

/// loft#2761 — put `Set(v, Null)` at the head of the block whose scope is `s`, for
/// each `(s, v)` in `inits` (sorted by scope): a hoisted value block's null-init that stands in a
/// conditional position of its scope then also runs on the paths that skip it.
fn prepend_scope_inits(code: &mut Value, inits: &[(u16, u16)]) {
    match code {
        Value::Block(bl) | Value::Loop(bl) => {
            for op in &mut bl.operators {
                prepend_scope_inits(op, inits);
            }
            let scope = bl.scope;
            for &(_, v) in inits.iter().rev().filter(|(s, _)| *s == scope) {
                bl.operators.insert(0, v_set(v, Value::Null));
            }
        }
        Value::Set(_, v)
        | Value::Return(v)
        | Value::Drop(v)
        | Value::Yield(v)
        | Value::TuplePut(_, _, v) => prepend_scope_inits(v, inits),
        Value::Call(_, args)
        | Value::CallRef(_, args)
        | Value::Insert(args)
        | Value::Tuple(args)
        | Value::Parallel(args) => {
            for a in args {
                prepend_scope_inits(a, inits);
            }
        }
        Value::If(c, t, f) => {
            prepend_scope_inits(c, inits);
            prepend_scope_inits(t, inits);
            prepend_scope_inits(f, inits);
        }
        Value::Iter(_, a, b, c) => {
            prepend_scope_inits(a, inits);
            prepend_scope_inits(b, inits);
            prepend_scope_inits(c, inits);
        }
        Value::Span(sp) => prepend_scope_inits(&mut sp.1, inits),
        _ => {}
    }
}

/// Is `buf` a local the program named, or the temp a `??` binds its value to, renamed onto the
/// return buffer, whose type runs a hook at its release and which some path has not built where
/// that matters ([`may_be_unbuilt`])?
/// `LOFT_NO_UNBUILT_LOCAL_NULL=1` answers no, and the caller's store stays in it.
fn starts_unbuilt(function: &Function, buf: u16, code: &Value, data: &Data) -> bool {
    let tp = function.tp(buf).base();
    let label = function.label(buf);
    (label.is_empty() || label.starts_with("__ncc_"))
        && matches!(tp, Type::Reference(_, _) | Type::Enum(_, true, _))
        && data.release_cascade_nr(tp) != u32::MAX
        && may_be_unbuilt(code, buf, data)
        && !crate::env_once!(std::env::var_os("LOFT_NO_UNBUILT_LOCAL_NULL").is_some())
}

/// The record locals that are only read, and whose copy nothing tells from its place.
fn read_and_never_told(code: &Value, vars: &Function, data: &Data) -> Vec<bool> {
    let mut read = crate::use_analysis::read_only_record_locals(code, vars.var_count(), data);
    for v in crate::use_analysis::told_locals(code, vars, data) {
        if let Some(only) = read.get_mut(usize::from(v)) {
            *only = false;
        }
    }
    read
}
