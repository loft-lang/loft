// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! Owner WITNESSES: the locals whose assignments mix owning and borrowing, the runtime witness
//! that releases by store identity, and the reassignments that displace a store the target owns.

use super::backings::delivered_work_ref;
use super::call;
use super::capture_builds::{capture_build_backings, has_owner_slot};
use super::disturbance::Disturbance;
use crate::data::{Block, Data, Type, Value, v_set};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

/// Does `node` contain a `Value::Loop` anywhere inside it?
///
/// The `for` lowering wraps its loop in a block (`{#For block … loop {#For loop …} }`), so the
/// statement an enclosing block holds is a `Block`, not the `Loop` itself.
/// Does `node` contain a fn-ref call anywhere?  The cheap structural gate on
/// [`mixed_ownership_locals`]'s oracle walk — the fact it computes is read only where a
/// `CallRef` delivers a collection.
fn contains_callref(node: &Value) -> bool {
    if matches!(node.unspan(), Value::CallRef(_, _)) {
        return true;
    }
    let mut found = false;
    node.for_each_child(&mut |c| {
        if !found && contains_callref(c) {
            found = true;
        }
    });
    found
}

/// Which heap LOCALS are assigned a BORROW on one path and an owned value on another?
///
/// The single ownership fact such a binding carries cannot be right for both.  Its `deps` come
/// out EMPTY — the owned arm contributes none and the join drops the borrow's — so @FR-O-Proxy
/// answers "owned" and the displacement free releases a store the borrow arm only borrowed.
/// Measured: `if c { r = field_of(q) } else { r = fnref(7) }` in a loop freed `q`'s store on
/// the iteration that took the other arm, on both backends — the mix `@FR-O-Witness` names.
///
/// **A FOREIGN base is the borrow that counts, not any non-owned verdict.** `x: vector<τ> = []`
/// followed by `x = fnref(i)` also reads as non-owned on its first assignment, and there the
/// base is the `__vdb_N` that very literal minted — storage `x` is the sole user of, released
/// by that temp's own scope-exit free.  Marking such a binding withdraws the strip a fn-ref
/// rebind of a vector needs to free what it displaces (`@FR-O-NoDiverge`), and every cell of
/// its guard then exhausted the store table.  What separates them is
/// whether the base is the binding's own literal backing
/// ([`crate::variables::owns_literal_backing_store`]) or storage reached through somebody
/// else — a call's return buffer carrying a view of the callee's argument, which is the c3i
/// shape this closes.
///
/// **Why MIXED and not merely viewed.** A local every path views already carries a dep and
/// declines the free on its own; it is the disagreement that produces the empty list.  Keeping
/// the condition to mixed bindings is what stops this from suppressing frees that are correct.
pub(super) fn mixed_ownership_locals(
    code: &Value,
    function: &Function,
    data: &Data,
    d_nr: u32,
) -> Vec<u16> {
    let mut viewed: HashSet<u16> = HashSet::default();
    let mut owned: HashSet<u16> = HashSet::default();
    fn walk(
        node: &Value,
        data: &Data,
        d_nr: u32,
        function: &Function,
        viewed: &mut HashSet<u16>,
        owned: &mut HashSet<u16>,
    ) {
        if let Value::Set(t, val) = node.unspan() {
            match crate::use_analysis::ownership_of(data, d_nr, val) {
                // Membership in `owned` licenses a free downstream.  Under
                // `LOFT_OWN_DECLINES=owned-slot`, decline on `Unknown` (trading potential
                // leaks for withholding inconclusive frees); by default `Unknown` joins
                // `Owned` to preserve verified emission.
                crate::use_analysis::Own::Unknown if crate::keys::own_declines("owned-slot") => {}
                crate::use_analysis::Own::Owned | crate::use_analysis::Own::Unknown => {
                    owned.insert(*t);
                }
                crate::use_analysis::Own::Borrowed { base }
                | crate::use_analysis::Own::Join { base } => {
                    // A base that is the binding's OWN literal backing is not a foreign
                    // borrow: `x: vector<τ> = []` lowers to a read of the `__vdb_N` this very
                    // literal minted, and that temp's own scope-exit free releases it.  Any
                    // other base is storage reached through somebody else — a call's return
                    // buffer carrying a view of the callee's argument, or a named local.
                    if base != u16::MAX
                        && (base as usize) < function.count() as usize
                        && !crate::variables::owns_literal_backing_store(function.label(base))
                    {
                        viewed.insert(*t);
                    }
                }
            }
        }
        node.unspan()
            .for_each_child(&mut |c| walk(c, data, d_nr, function, viewed, owned));
    }
    // Only `callref_delivers_collection`'s strip reads this fact, so a body without a
    // fn-ref call never needs it; gate upfront to avoid running per-assignment
    // `ownership_of` queries across large vector literals (loft#854).
    if !contains_callref(code) {
        return Vec::new();
    }
    walk(code, data, d_nr, function, &mut viewed, &mut owned);
    let mut out: Vec<u16> = viewed.intersection(&owned).copied().collect();
    out.sort_unstable();
    // ⚠ Deliberately NOT filtered on an empty dep list.  This runs BEFORE the scan, where the
    // view arm's dep is still on the binding — the empty list is what the scan PRODUCES and
    // what this exists to prevent, so testing for it here would drop every var that matters.
    out.retain(|&v| {
        v < function.count()
            && matches!(
                function.tp(v).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _) | Type::Vector(_, _)
            )
            && !function.is_argument(v)
    });
    out
}

/// Which nullable heap-record LOCALS are reassigned from a call that mints?
///
/// The pre-scan answer to *"is a runtime ownership witness worth a slot here?"*, asked once
/// per function in the shape [`displaces_return_buffer`] already uses.  A body that reaches no
/// such site pays nothing.
///
/// **Why a witness and not a predicate.** A nullable RECORD return gets no delivery buffer —
/// `-> S?` is a synthetic `__nullable<S>` carrying its own delivery, and giving it a buffer as
/// well leaks one record per call — so every call MINTS and the caller owes the release of
/// what it displaces.  A static free at the reassignment cannot be placed, because the local's
/// FIRST store is normally an inline mint into a work-ref (`c: S? = S { x: 5 }` lowers to
/// `c = { Object -> __ref_p2_1 }`): the local and that work-ref name ONE store, and freeing
/// through the local double-frees it against the work-ref's own scope-exit free.  One static
/// site cannot separate the first iteration from the rest, which is what `formal/ownership.md`
/// D-own-16 records; the flag answers it per RUN.
/// Which nullable heap-record LOCALS hold a PROJECTION VIEW on some assignment — a field
/// read (`d = q.inner`), a vector-element read (`d = vs[i]`), a tuple element — a store the
/// local only borrows and never owns (@FR-O-Owner)?
///
/// Such a local is marked never-free (@FR-O-Override): a view owns nothing, so no free of the
/// store it DISPLACES at a reassignment — the caller's nested store, or a local's field — is
/// licensed, whatever its dep list reads as.
///
/// A DIRECT projection — a field read (`OpGetField`), a vector-element read (`OpGetVector`
/// &c) or a tuple element — ALIASES its base (@FR-B-View / @FR-B-View-Depth): the local
/// holds a store it does not own.  A whole-value bind of a heap variable COPIES (@FR-B-Copy,
/// pE) and a CALL that returns a borrowed view is COPIED into the local by the set-lowering
/// (@FR-F-Ret) — both mint the local a store of its own, so neither is matched
/// here; the set is exactly the ops in [`crate::use_analysis`]'s projection set plus a tuple
/// read.  The mixed-ownership shapes that own a store are excluded by the caller: a
/// solely-owned minting call by the loft#1200 runtime flag ([`nullable_locals_that_displace`]),
/// a view+mint mix by the owner witness ([`owner_witness_locals`], loft#1336), and a
/// MATERIALISED view (its container is disturbed while it is live, so it takes its own copy,
/// @FR-B-View) by `views_to_materialise`.
pub(super) fn nullable_view_locals(code: &Value, function: &Function, data: &Data) -> Vec<u16> {
    // Cost gate: restrict the walk to bodies that actually declare a nullable heap-record
    // local (the only thing this marks).
    let has_candidate = (0..function.count()).any(|v| {
        matches!(function.tp(v), Type::Optional(_))
            && matches!(
                function.tp(v).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
            && !function.is_argument(v)
            && !function.is_captured(v)
    });
    if !has_candidate {
        return Vec::new();
    }
    let projections = &data.op_sets().projections;
    let mut out: Vec<u16> = Vec::new();
    let mut walk = |node: &Value| {
        if let Value::Set(t, val) = node.unspan()
            && !out.contains(t)
            // A DIRECT projection that ALIASES: a tuple element, or one of the projection
            // reads.  NOT a bare `Var` (copies, @FR-B-Copy) and NOT a user/native call
            // returning a borrow (copied into the local, @FR-F-Ret).
            // A tagged slot read through its tag (`if <present> { <projection> } else {
            // nullref }`, the bind of `x = o.opt`) is the projection its present arm is.
            && match crate::use_analysis::through_null_arm(data, val).unspan() {
                Value::TupleGet(_, _) => true,
                Value::Call(fn_nr, _) => projections.contains(fn_nr),
                _ => false,
            }
        {
            out.push(*t);
        }
    };
    code.walk(&mut |n| walk(n));
    out.retain(|&v| {
        v < function.count()
            && matches!(function.tp(v), Type::Optional(_))
            && matches!(
                function.tp(v).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
            && !function.is_argument(v)
            && !function.is_captured(v)
            && !function.is_compiler_generated(v)
            // A local whose DEP LIST is empty is not a view, whatever its defining statement
            // looks like — something detached it deliberately, and the only honest reading of
            // an owner-with-no-dep is that it owns.  `make_independent` is that something: a
            // write to a KEY field through a keyed element view materialises the local
            // (@PLN130 F4), and from there it owns the copy and must free it.
            //
            // Classifying on the defining SHAPE alone saw the projection and marked it
            // never-free, so no copy was made, the key write reached the collection, and the
            // element was left reachable by NO key — the exact defect F4 exists to prevent.
            // A keyed lookup is nullable (`@FR-Col-Lookup`), which brings these locals into
            // this classifier, and the shape test cannot tell an owner from a view.
            && !function.tp(v).depend().is_empty()
    });
    out
}

pub(super) fn nullable_locals_that_displace(
    code: &Value,
    function: &Function,
    data: &Data,
    null_led_first: &HashSet<u16>,
) -> Vec<u16> {
    // `@FR-N-Road` — while a `τ?` record return takes the buffer, a nullable local's
    // bind takes the dense arm (`use_analysis::first_bind_shape`), which answers this question
    // by store identity.  A flag beside it is a second release mechanism whose writes that arm
    // never emits: two `y: S?` loops shared one stale flag and freed a buffer still in use.
    // The mechanism stays for `LOFT_NO_NULLABLE_RETBUF=1`, the buffer-less road that switch
    // restores as cure 1's falsifier (`tests/nullable_ret_buffer.rs`): there it is still what
    // releases loft#1200's displaced store.
    if crate::keys::nullable_ret_buffer() {
        return Vec::new();
    }
    fn walk(node: &Value, seen: &mut HashSet<u16>, out: &mut Vec<u16>, data: &Data) {
        if let Value::Set(t, val) = node.unspan() {
            // A SECOND assignment is what displaces; the first allocates.
            if !seen.insert(*t)
                && mints_a_store_the_target_does_not_hold(val, *t, *t, data)
                && !out.contains(t)
            {
                out.push(*t);
            }
        }
        node.unspan()
            .for_each_child(&mut |c| walk(c, seen, out, data));
    }
    let mut out = Vec::new();
    let mut seen = HashSet::default();
    walk(code, &mut seen, &mut out, data);
    // @FR-O-Proxy asks free — the locals this returns are the ones whose DISPLACED store is
    // released, so the proxy's answer is what licenses that free.  A local whose earlier binds
    // are nulls in front of the minting one on every pass displaces nothing: that bind is a
    // first bind (`@FR-O-Move`) and takes the first bind's pairing (loft#1643).
    out.retain(|&v| {
        !null_led_first.contains(&v)
            && v < function.count()
            && matches!(function.tp(v), Type::Optional(_))
            && matches!(
                function.tp(v).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
            // @FR-O-Proxy asks free — the pair, asked once ([`Function::proxy_says_owned`]),
            // plus the parameter carve-out this site shares with the scope-exit sweep.
            && function.proxy_says_owned(v)
            && !function.is_argument(v)
    });
    out
}

/// The locals some `Set` inside a loop body binds.
fn set_in_loops(node: &Value, in_loop: bool, out: &mut HashSet<u16>) {
    match node.unspan() {
        Value::Set(v, _) if in_loop => {
            out.insert(*v);
        }
        Value::Loop(_) => {
            node.unspan()
                .for_each_child(&mut |c| set_in_loops(c, true, out));
            return;
        }
        _ => {}
    }
    node.unspan()
        .for_each_child(&mut |c| set_in_loops(c, in_loop, out));
}

/// The binds of `code`'s witnessable locals, read one `Set` at a time: the locals some bind
/// hands a store of their own (`minted`), the ones some bind hands a view of other storage
/// (`viewed`), and the viewed ones whose view the copy rule leaves uncopied
/// (`viewed_uncopied`).  A local in both of the first two mixes ownership (`@FR-O-Witness`).
fn bind_kinds(
    code: &Value,
    function: &Function,
    data: &Data,
    d_nr: u32,
) -> (HashSet<u16>, HashSet<u16>, HashSet<u16>) {
    let mut defs: Option<crate::use_analysis::Defs> = None;
    let mut minted: HashSet<u16> = HashSet::default();
    let mut viewed: HashSet<u16> = HashSet::default();
    // The locals with a bind that views storage the copy rule does NOT copy: a call that answers
    // a borrow — a stored reference read (`s = a.next`), a place-returning call.  The materialise
    // copies a projection, a whole local and a value branch's arm; a call's result reaches the
    // local as it is.
    let mut viewed_uncopied: HashSet<u16> = HashSet::default();
    #[expect(
        clippy::too_many_arguments,
        reason = "one recursive walk, its four answer sets"
    )]
    fn walk(
        node: &Value,
        function: &Function,
        data: &Data,
        d_nr: u32,
        defs: &mut Option<crate::use_analysis::Defs>,
        minted: &mut HashSet<u16>,
        viewed: &mut HashSet<u16>,
        viewed_uncopied: &mut HashSet<u16>,
        bound: &mut HashSet<u16>,
    ) {
        if let Value::Set(t, val) = node.unspan()
            && (*t as usize) < function.count() as usize
            && !function.label(*t).starts_with("__")
            && !function.is_argument(*t)
            // loft#2131 — a captured local whose record carries an OWNER slot is witnessed
            // like any other: the build hands the witness to that slot.
            && (!function.is_captured(*t) || has_owner_slot(data, function, *t))
            && !function.was_loop_var(*t)
            && !matches!(function.tp(*t).base(), Type::RefVar(_))
            && function.tp(*t).base().heap_def_nr().is_some()
        {
            match witness_set_kind(val, *t, *t, function, data, d_nr, &mut |v| {
                let defs =
                    defs.get_or_insert_with(|| crate::use_analysis::function_defs(data, d_nr));
                crate::use_analysis::ownership_of_with(data, d_nr, v, defs)
            }) {
                WitnessSet::Mint | WitnessSet::MintReading => {
                    minted.insert(*t);
                }
                // A choice of buffer calls owns the store a call made into a null buffer: the
                // local is mixed where another bind views (`x = h.ex`), which is what a witness
                // is for (loft#2476).  `LOFT_NO_WITNESS_NULL_BUFFER=1` never answers `MintUnless`.
                WitnessSet::MintUnless(_) => {
                    minted.insert(*t);
                    // A local the parser typed as a view (`tail = if … { unspan(…) } else {
                    // NdNull }`, deps naming the buffer) frees nothing itself: mixed already.
                    // And the choice may view storage on an arm, as `Other` reads it
                    // (`member`'s `x` views a lift on one arm).
                    if !function.tp(*t).depend().is_empty()
                        || is_view_of_storage(val, function, data, d_nr)
                    {
                        viewed.insert(*t);
                    }
                }
                WitnessSet::Other => {
                    // A view of another variable's storage.  A null or a store nobody names
                    // is not a VIEW and does not make the ownership mixed on its own.
                    // A choice the parser typed as a view frees nothing of what its arms hold, so a
                    // local another bind gives a store of its own is mixed
                    // (`b = if c { d } else { null }; b = made()`).
                    if shows_an_arm_it_owns(val, *t, function, data, d_nr)
                        || !function.tp(*t).depend().is_empty()
                            && is_value_branch(val)
                            && !crate::env_once!(
                                std::env::var_os("LOFT_NO_VIEW_CHOICE_WITNESS").is_some()
                            )
                    {
                        viewed.insert(*t);
                    } else if is_view_of_storage(val, function, data, d_nr) {
                        viewed.insert(*t);
                        if matches!(val.unspan(), Value::Call(..))
                            && crate::use_analysis::projection_container_var(data, val).is_none()
                        {
                            viewed_uncopied.insert(*t);
                        }
                    }
                }
            }
        }
        if let Value::Set(t, _) = node.unspan() {
            bound.insert(*t);
        }
        node.unspan().for_each_child(&mut |c| {
            walk(
                c,
                function,
                data,
                d_nr,
                defs,
                minted,
                viewed,
                viewed_uncopied,
                bound,
            );
        });
    }
    walk(
        code,
        function,
        data,
        d_nr,
        &mut defs,
        &mut minted,
        &mut viewed,
        &mut viewed_uncopied,
        &mut HashSet::default(),
    );
    (minted, viewed, viewed_uncopied)
}

/// `@FR-O-Witness` — the locals some bind hands a store of their own while another hands a
/// view of other storage.  Such a local's store is the frame's on one run and another place's
/// on the next, so nothing static may take it over: `@PLN239`'s moved variant asks this on the
/// parser's body before it hands a local's store to a callee.  The scope pass's witness
/// further spares a local whose view the copy rule materialises; that map does not exist yet
/// where this is asked, so the answer is the wider one, which can only decline a move.
/// [`mixed_ownership_locals`] is another question (an `ownership_of` borrow beside an owned
/// verdict, read by the fn-ref strip); the two are kept apart.
pub(crate) fn witnessed_mix_locals(
    code: &Value,
    function: &Function,
    data: &Data,
    d_nr: u32,
) -> HashSet<u16> {
    let (minted, viewed, _) = bind_kinds(code, function, data, d_nr);
    minted.intersection(&viewed).copied().collect()
}

/// Which heap-record LOCALS have assignments that MIX ownership — at least one that hands
/// the local a store of its own and at least one that hands it a view?
///
/// The pre-scan answer to *"is an OWNER WITNESS worth a slot here?"* (loft#1336,
/// `@FR-O-Witness`), asked once per function like [`nullable_locals_that_displace`].
///
/// **Why a witness and not the dep list.** A binding carries ONE dep list, flow-insensitively,
/// and it records whichever assignment parsed LAST: `cur: Node? = a; cur = cur.next` leaves
/// `cur` reading as a borrow for the whole frame, so the store the copy minted is released by
/// nobody — and the inverse order leaves it reading as an owner while it holds a view, so the
/// view's record is freed as if it were the local's.  Neither static answer is right for both
/// assignments; the witness answers per RUN, by store identity.
///
/// A local with only owning assignments keeps the static free placement (the proxy is right
/// for it), and one with only views has nothing to release.  Excluded on purpose: a
/// parameter (its entry stash is the witness, `Function::rebind_orig`), a captured local whose
/// record has no OWNER slot (a closure reads the capture-time `DbRef`, @FR-L-CapHeap, and with
/// nowhere to put the per-run answer the record takes over the free statically), a loop
/// variable (bound by `Iter`, not by a `Set`), and the compiler's own temporaries.  A captured
/// local WITH an owner slot is witnessed when its assignments mix ownership or it is assigned
/// more than once, and the build hands the witness to that slot (loft#2131, loft#2132).
#[expect(
    clippy::too_many_lines,
    reason = "owner-witness candidate walk plus capture and loop-coalesce sources"
)]
pub(super) fn owner_witness_locals(
    code: &Value,
    function: &Function,
    data: &Data,
    d_nr: u32,
    materialised_views: &HashMap<u16, Disturbance>,
    null_led_first: &HashSet<u16>,
) -> Vec<u16> {
    let (mut minted, mut viewed, viewed_uncopied) = bind_kinds(code, function, data, d_nr);
    // @FR-O-Latest / @FR-O-Witness — a CAPTURED local reassigned after its build has mixed
    // ownership too, and between the same two parties the witness exists for: the closure
    // record owns the store the capture named AT THE BUILD, the frame owns every store the
    // local is given afterwards.  No static reading is right for both — `(O-Latest)` says a
    // type-level `deps` list can express neither which assignment nor the loop depth — so the
    // release has to be by STORE IDENTITY, which is exactly what this witness does.  Without
    // one, `owns_displaced_store`'s per-BINDING `!is_captured` veto is asked at two sites that
    // are statically identical and is right at only one of them (loft#1388).
    let builds = capture_build_backings(data, function, code);
    // loft#2132, `@FR-O-Latest` — a captured local with an owner slot that is ASSIGNED MORE THAN
    // ONCE: what a rebind displaces before the build is the frame's to release, and what the
    // local holds at the build is the record's.  Only store identity tells those apart once
    // the binding is captured, so it is witnessed even where every assignment mints.
    // Counted only where a local is captured at all: the walk allocates a map per function, and
    // the stdlib and most programs have no closure in most functions (the front end's pinned
    // allocation count, tests/frontend_counts.rs).
    let any_capture = (0..function.count()).any(|v| function.is_captured(v));
    // `@FR-B-Copy`, `@FR-L-CapHeap` — a CAPTURED local the copy rule materialised is admitted
    // too, where every other materialised local is not.  Materialised, every bind of it mints a
    // store, and the reason this witness exists holds unchanged: what a rebind displaces before
    // a build is the frame's, what the local holds at the build is the record's, and only
    // store identity tells them apart.  Left out, its rebinds kept the capture's per-BINDING
    // veto (`Function::owns_its_binding`) and leaked what they displaced, and a record kept
    // across loop passes freed the store the frame's exit free released too (P2-R1 r33–r53).
    // `LOFT_NO_MATERIALISED_CAPTURE_WITNESS=1` leaves such a local unwitnessed.
    let admit_materialised = !crate::keys::env_set("LOFT_NO_MATERIALISED_CAPTURE_WITNESS");
    let admits = |v: u16| admit_materialised || !materialised_views.contains_key(&v);
    let mut captured_witnesses: HashSet<u16> = HashSet::default();
    let multi = if any_capture {
        super::phase::multi_assigned_in(code)
    } else {
        HashSet::default()
    };
    let reassigned_captures: Vec<u16> = multi
        .into_iter()
        .filter(|&v| {
            v < function.count()
                && function.is_captured(v)
                // A null written ahead of the one bind, in the same pass, displaces nothing.
                && !null_led_first.contains(&v)
                && has_owner_slot(data, function, v)
                && !function.is_argument(v)
                && !function.label(v).starts_with("__")
                && !function.was_loop_var(v)
                && !matches!(function.tp(v).base(), Type::RefVar(_))
                && function.tp(v).base().heap_def_nr().is_some()
                && admits(v)
        })
        .collect();
    // loft#2699, `@FR-O-Witness` — a local that outlives a loop pass and is rebound in it from a
    // `??` that reads it (`for … { x = alt(x) ?? x }`) views the subject temp's store on the runs
    // that take it, and the temp releases that store at its re-entry, before the next pass reads
    // the local.  The temp hands the store over to a witness then (`scan_set`), so the local is
    // witnessed whatever its other binds are.  `LOFT_NO_NCC_WITNESS_HANDOVER=1` leaves it out.
    if crate::keys::ncc_witness_handover() {
        for v in loop_coalesce_locals(code, function) {
            if !function.is_argument(v)
                && !function.label(v).starts_with("__")
                && !function.is_captured(v)
                && !function.was_loop_var(v)
                && !matches!(function.tp(v).base(), Type::RefVar(_))
                && function.tp(v).base().heap_def_nr().is_some()
                && !materialised_views.contains_key(&v)
            {
                minted.insert(v);
                viewed.insert(v);
            }
        }
    }
    for v in reassigned_captures {
        captured_witnesses.insert(v);
    }
    // `@FR-L-CapKeep`, `@FR-L-CapOne` — a local captured by a record a fn-ref can keep from one
    // loop pass to the next (`first = f`): the records of two passes coexist, and among records
    // adopting one store exactly one may own it.  Without a witness each build's capture slot
    // owns, so two kept records free one store twice; witnessed, the capture slot borrows and
    // the one owner slot carries the store from record to record (`closure_keep_handover`).
    // `LOFT_NO_KEPT_CAPTURE_WITNESS=1` leaves such a local unwitnessed.
    if any_capture && crate::keys::kept_capture_witness() {
        // Only a local whose store outlives a pass: one bound inside a loop gives each run's
        // record a store of its own, and the capture slot's ownership is right for it.
        let mut in_loops: HashSet<u16> = HashSet::default();
        set_in_loops(code, false, &mut in_loops);
        for v in super::closure_keep::closure_keep_set(data, function, code).kept_captures() {
            if v < function.count()
                && !in_loops.contains(&v)
                && function.is_captured(v)
                && has_owner_slot(data, function, v)
                && !function.is_argument(v)
                && !function.label(v).starts_with("__")
                && !function.was_loop_var(v)
                && !matches!(function.tp(v).base(), Type::RefVar(_))
                && function.tp(v).base().heap_def_nr().is_some()
                && admits(v)
            {
                captured_witnesses.insert(v);
            }
        }
    }
    for &v in &builds.reassigned_after_build {
        // Both spellings of "the record took this local's store": a STRUCT capture names the
        // local outright, a COLLECTION capture names a view whose backing local is this one.
        // The backing needs the witness for the same reason and, once the record's own
        // release is emitted (`fn_ref_with_closure`'s pre-build free), for a sharper one: a
        // local left without one is still owned by the FRAME, so the two would free the same
        // store between them — measured as the vector loop answering `1,2` where `4,5` is
        // right, on `--native` alone.
        if (function.is_captured(v) || builds.backing.values().any(|b| *b == v))
            && !function.is_argument(v)
            && !function.label(v).starts_with("__")
            && !function.was_loop_var(v)
            // RECORD kinds only, and that boundary is measured rather than assumed.  A vector
            // witness was built — a `Vector`-typed `__own_` handle, admitted here and released
            // by the same identity guard — and it answers WRONG: the vector-capture loop read
            // `1,2` where `4,5` is right, on `--native`, because the witness releases a store
            // the record still holds.  A leak is the better trade, so the vector-capture loop
            // keeps one store (values right on both backends) until the release the record
            // owes is decided per SLOT rather than per local.
            && function.tp(v).base().heap_def_nr().is_some()
            && admits(v)
        {
            captured_witnesses.insert(v);
        }
    }
    // A materialised local owns the copy its bind took, so it is not mixed — except where that
    // bind is a VALUE BRANCH: the copy is taken in the arm, into the arm's own temp (`__lift_`),
    // which releases it, and the local only borrows it there.  Any other bind of the local then
    // gives it a store the arm's temp does not hold — a mint, a parameter's copy, a literal
    // delivered through its work-ref — so the local is mixed whatever that bind is, and without
    // the witness the exit released one store twice: the rebind's, or the arm temp's when the
    // rebind was copied into the store the local held (`@FR-B-Copy`, P2-R1 finding C-D2).
    // `LOFT_NO_BRANCH_COPY_WITNESS=1` leaves such a local unwitnessed.
    let branch_copies: Vec<u16> =
        if materialised_views.is_empty() || crate::keys::env_set("LOFT_NO_BRANCH_COPY_WITNESS") {
            Vec::new()
        } else {
            let multi = super::phase::multi_assigned_in(code);
            branch_bound_locals(code)
                .into_iter()
                .filter(|v| {
                    materialised_views.contains_key(v)
                        && multi.contains(v)
                        && !function.is_argument(*v)
                        && !function.label(*v).starts_with("__")
                        && !function.was_loop_var(*v)
                        && (!function.is_captured(*v) || has_owner_slot(data, function, *v))
                        && !matches!(function.tp(*v).base(), Type::RefVar(_))
                        && function.tp(*v).base().heap_def_nr().is_some()
                })
                .collect()
        };
    // A materialised local is mixed after all where another bind hands it a borrow the copy
    // does not reach — a stored reference read (`s: Node? = a; s.value = 11; s = a.next`): the
    // first bind's copy is the local's, the second names a record another binding owns, so the
    // release has to go by store identity (loft#1336's case, under `@FR-B-Copy`, P2-R1 finding
    // C-D3).  `LOFT_NO_UNCOPIED_BIND_WITNESS=1` leaves such a local unwitnessed.
    let uncopied = !crate::keys::env_set("LOFT_NO_UNCOPIED_BIND_WITNESS");
    let mut out: Vec<u16> = minted
        .intersection(&viewed)
        .copied()
        .filter(|v| !materialised_views.contains_key(v) || uncopied && viewed_uncopied.contains(v))
        .chain(captured_witnesses)
        .chain(branch_copies)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// `@FR-O-Owner` — does the return of the called `d` name an argument, so that what the call answers
/// is typed as a view of it?  An arm that is such a call has its record held by a temp, and the
/// local the choice is bound to does not own it.  `LOFT_NO_COPIED_VIEW_ARM=1` answers no.
fn names_its_argument(data: &Data, d: u32) -> bool {
    data.loft_defined(d)
        && data.def(d).returned().heap_def_nr().is_some()
        && data.def(d).returns_borrowed_view()
        && !crate::env_once!(std::env::var_os("LOFT_NO_COPIED_VIEW_ARM").is_some())
}

/// Does this call, whose class is `own`, COPY the argument its return names, on every run
/// (`fn nd(x) { if c { return x; } mk() }`, whose answer is always a record of its own)?  A name
/// typed by that return is a view, and the class says it owns.  The arm lift
/// (`Scopes::arm_call_owner`) and the witness both ask here.
pub(super) fn copies_what_it_names(data: &Data, d: u32, own: crate::use_analysis::Own) -> bool {
    own == crate::use_analysis::Own::Owned && names_its_argument(data, d)
}

/// The calls the arms of a choice answer, and none for a value that is no choice.
fn arm_calls(value: &Value) -> Vec<&Value> {
    let mut tails = Vec::new();
    if is_value_branch(value) {
        value_tails(value, &mut tails);
        tails.retain(|t| matches!(t, Value::Call(..)));
    }
    tails
}

/// Is `value` a choice with an arm whose record a temp of its own holds ([`names_its_argument`])?
pub(super) fn has_an_arm_that_names_its_argument(value: &Value, data: &Data) -> bool {
    arm_calls(value)
        .iter()
        .any(|t| matches!(t, Value::Call(d, _) if names_its_argument(data, *d)))
}

/// Is `t` a view of the choice `value` though an arm of it is such a call?  `t` is one where it is
/// typed so, and where another arm's store is held by a compiler temp: that arm got its owner for
/// the view the parser took the choice for.
fn shows_an_arm_it_owns(
    value: &Value,
    t: u16,
    function: &Function,
    data: &Data,
    d_nr: u32,
) -> bool {
    let copied = arm_calls(value).iter().any(|t| {
        let own = crate::use_analysis::ownership_of(data, d_nr, t);
        matches!(t, Value::Call(d, _) if copies_what_it_names(data, *d, own))
    });
    if !copied {
        return false;
    }
    let mut tails = Vec::new();
    value_tails(value, &mut tails);
    !function.tp(t).depend().is_empty()
        || tails.iter().any(|tail| {
            matches!(tail.unspan(), Value::Var(_)) && held_by_compiler_temp(tail, function, data)
        })
}

/// Does this value bind a VIEW of storage some other binding owns — a projection, a
/// call answering a borrow, a join?  The `viewed` half of [`owner_witness_locals`].
///
/// A CONSTRUCTION into its own work-ref is NOT one, and answering `true` for it fabricated the
/// VIEW half of a mix that does not exist (`formal/heap-history.md` D-heap-6).  The work-ref
/// is the compiler's own temp for this very literal, so no other BINDING owns what it names, and
/// the local adopts the store outright ([`Scopes::scan_set`]'s hand-off disarm) — which is also
/// `@FR-O-Owner`'s single owner, and it only holds once the local is NOT witnessed.
///
/// [`witness_set_kind`] answers `Other` for such a value on purpose: while the work-ref still
/// names the store it is not SOLELY the local's, which is the right answer to *"may the witness
/// POINT here?"*.  Reading that one `Other` as a view is what made `x: SE = A { k: 3 }; x = a`
/// — two OWNING assignments by `(B-Copy)` — carry a witness, after which
/// `Scopes::displaced_drop` declined on `@FR-O-Override` and neither record's `OpDrop` ran.
/// Two sites, two different questions, one answer: this is the `viewed` half only.
fn is_view_of_storage(value: &Value, function: &Function, data: &Data, d_nr: u32) -> bool {
    if delivered_work_ref(value, function, data).is_some() {
        return false;
    }
    match value.unspan() {
        Value::Null => false,
        Value::Call(nr, args) if args.is_empty() && data.def(*nr).name() == "OpNullRefSentinel" => {
            false
        }
        // A whole-value copy of a heap record never views (@FR-B-Copy).
        Value::Var(_) => false,
        Value::Call(_, _)
        | Value::CallRef(_, _)
        | Value::Block(_)
        | Value::Insert(_)
        | Value::TupleGet(_, _) => true,
        // A tagged slot read through its tag (`Parser::emit_nullable_slot_read`, the bind
        // of `x = o.opt` under `@FR-L-Null-Which`) answers as its present arm does.
        Value::If(_, _, _) => {
            let seen = crate::use_analysis::through_null_arm(data, value);
            if !matches!(seen.unspan(), Value::If(_, _, _)) {
                return is_view_of_storage(seen, function, data, d_nr);
            }
            // A CHOICE views storage where the oracle says its value borrows: `match v.tp {
            // TRv { inner } => inner, _ => v.tp }` hands the local a view on every path.  Read
            // as no view, a local also bound from a call was never mixed, took no witness, and
            // its deps were stripped: freed as an owner, it released the store it viewed.  A
            // choice of two mints (`if c { mk(i) } else { mk2(i) }`) is no view.
            // `LOFT_NO_CHOICE_VIEW=1` reads every choice as no view again.
            !crate::keys::choice_view_off()
                && matches!(
                    crate::use_analysis::ownership_of(data, d_nr, value),
                    crate::use_analysis::Own::Borrowed { .. }
                        | crate::use_analysis::Own::Join { .. }
                )
        }
        _ => false,
    }
}

/// `@FR-F-Ret`, `@FR-O-Witness` — does `fn_nr` hand its answer over with no buffer of the caller's?
/// No temp of the caller then holds the store: the bind adopts what the callee held, or copies what
/// it may have borrowed, and the local is its one owner whichever it was.  A generic's instance
/// answers so, where the same function written for one type fills a buffer; read off the oracle, an
/// answer out of one of the callee's own locals (`(a, b) = (id(x), id(z)); if c { b } else { a }`)
/// was a view, and a local bound from it beside another call's answer leaked it.
/// `LOFT_NO_BUFFERLESS_MINT=1` answers `false`.
fn answers_without_a_buffer(data: &Data, fn_nr: u32) -> bool {
    data.def(fn_nr).hidden_return_buffer_attr().is_none()
        && !crate::env_once!(std::env::var_os("LOFT_NO_BUFFERLESS_MINT").is_some())
}

/// What a `Set` hands a witnessed local (see [`owner_witness_locals`]).
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum WitnessSet {
    /// The local MINTS a store of its own and the value does not read the local.
    Mint,
    /// The local MINTS a store of its own from a value that READS it, so the store it
    /// displaces must stay live until the value is computed (@FR-O-Detach).
    MintReading,
    /// A view, a join, a null, or a store somebody else owns: the local stops owning.
    Other,
    /// A choice whose arms each deliver a store a compiler temp holds — a call's hidden
    /// buffer, or a temp itself — or none: the temp releases it, unless the call was handed a
    /// NULL buffer and made the store in its own frame.  Then the local holds the only name,
    /// so the witness takes it wherever the local names none of these temps' stores.
    MintUnless(Vec<u16>),
}

/// A block's value is its last operator that is not a release of a scratch local
/// (`match` binds its fields and frees the text ones after the choice: `OpFreeText(_mv_…)`).
fn value_tail<'a>(ops: &'a [Value], data: &Data) -> Option<&'a Value> {
    ops.iter().rev().find(|op| {
        !matches!(op.unspan(), Value::Line(_))
            && !matches!(op.unspan(), Value::Call(d, _)
                if matches!(data.def(*d).name(), "OpFreeText" | "OpFreeRef" | "OpFreeRefIfDistinct"))
    })
}

/// The temps a choice's arms deliver through, for [`WitnessSet::MintUnless`]: each leaf is a
/// null, a compiler temp ([`held_by_compiler_temp`], named by its tail variable), or a
/// loft-defined call handed a work-ref buffer it answers through (its deps name only
/// hidden attributes).  `None` when a leaf is anything else, or no leaf is such a call.
fn choice_delivering_temps(value: &Value, function: &Function, data: &Data) -> Option<Vec<u16>> {
    // A choice only: a lone call is a bind the call arms already lower.
    let mut choice = false;
    let mut at = value;
    loop {
        match at.unspan() {
            Value::If(..) => {
                choice = true;
                break;
            }
            Value::Block(bl) => match value_tail(&bl.operators, data) {
                Some(t) => at = t,
                None => break,
            },
            _ => break,
        }
    }
    let (temps, calls) = if choice {
        delivering_temps(value, function, data)?
    } else {
        return None;
    };
    (calls > 0).then_some(temps)
}

/// The temps `value` delivers its store through, one per leaf, and how many of its leaves are
/// calls (see [`choice_delivering_temps`]); `None` when a leaf is anything else.
pub(super) fn delivering_temps(
    value: &Value,
    function: &Function,
    data: &Data,
) -> Option<(Vec<u16>, usize)> {
    fn walk(n: &Value, f: &Function, data: &Data, out: &mut Vec<u16>, calls: &mut usize) -> bool {
        match n.unspan() {
            Value::If(_, a, b) => walk(a, f, data, out, calls) && walk(b, f, data, out, calls),
            Value::Block(bl) => {
                value_tail(&bl.operators, data).is_some_and(|t| walk(t, f, data, out, calls))
            }
            Value::Insert(ops) => {
                value_tail(ops, data).is_some_and(|t| walk(t, f, data, out, calls))
            }
            _ if crate::use_analysis::holds_no_store(data, n) => true,
            Value::Var(r) if held_by_compiler_temp(n, f, data) => {
                out.push(*r);
                true
            }
            Value::Call(d, args) if data.loft_defined(*d) => {
                let def = data.def(*d);
                let attrs = def.attributes();
                let deps = def.returned().depend();
                // Fresh (no deps) or through its hidden buffer: never a visible argument's store.
                let through_buffer = deps
                    .iter()
                    .all(|&x| x == u16::MAX || attrs.get(x as usize).is_some_and(|a| a.hidden));
                // The buffer this frame hands: a compiler work ref, never an argument.
                let buf = args.iter().find_map(|a| match a.unspan() {
                    Value::Var(w)
                        if (*w as usize) < f.count() as usize
                            && f.is_compiler_generated(*w)
                            && !f.is_argument(*w)
                            && f.label(*w).starts_with("__ref_") =>
                    {
                        Some(*w)
                    }
                    _ => None,
                });
                match (through_buffer, buf) {
                    (true, Some(w)) => {
                        out.push(w);
                        *calls += 1;
                        true
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }
    let mut out = Vec::new();
    let mut calls = 0;
    walk(value, function, data, &mut out, &mut calls).then_some((out, calls))
}

/// `@FR-B-RefType-Return` — is `value` a call to a `-> &…` place-returning function, by name or
/// through a function value?
fn returns_place(value: &Value, function: &Function, data: &Data, d_nr: u32) -> bool {
    match value.unspan() {
        Value::CallRef(fv, _) => function
            .tp(*fv)
            .function_consts()
            .is_some_and(crate::data::ConstParams::ret_ref),
        _ => crate::use_analysis::callee_of(data, d_nr, value)
            .is_some_and(|f| data.def(f).returned_ref),
    }
}

/// Classify the value assigned to witnessed local `v` (`ov` is its pre-scan id).
///
/// MINTS means *both emitters give the local a store of its own here*: a whole-value copy of
/// another heap variable (@FR-B-Copy, `gen_set_first_ref_var_copy` / native's record-copy
/// arm); a loft-defined callee whose return does NOT adopt a fresh store, which both emitters
/// deep-copy into the local (`state/codegen.rs`'s call-copy arm, the C's `OpCopyRecord`
/// arm); a value the oracle calls `Owned` — a minting call, an inline mint —
/// unless that mint lands in a work-ref that frees it itself (the `c = { Object → __ref_N }`
/// literal, whose store is the work-ref's and not solely the local's).
///
/// A PROJECTION is never a mint here, whatever its deps: @FR-B-View's materialise clause
/// (a view live across a reshape of its container) is decided from the binding's FINAL dep
/// list at codegen, which one `Set` cannot see mid-scan, so a witnessed local is kept out of
/// that clause altogether — [`owner_witness_locals`] excludes every binding
/// `collect_views_to_materialise` names, and both emitters decline the materialise arm for a
/// witnessed local.  The two mechanisms never meet on one binding.
///
/// The fallback is `Other`, and it is the SAFE direction: a value this does not recognise as
/// a mint is treated as a view, so the witness is released where the local stops naming it
/// and never pointed at a store the local does not own — a retained store is recoverable, a
/// premature free is not (@FR-O-Oracle's rule for an unnameable base).
pub(super) fn witness_set_kind(
    value: &Value,
    v: u16,
    ov: u16,
    function: &Function,
    data: &Data,
    d_nr: u32,
    own: &mut impl FnMut(&Value) -> crate::use_analysis::Own,
) -> WitnessSet {
    let reads = value.reads_var(v) || value.reads_var(ov);
    // `@FR-H-Move` — an owned-join `??` a bind took (`Parser::bind_moves_owned_join`): its temps
    // are reset behind the bind, so the store is the local's alone — a mint, not a store a
    // compiler temp holds.
    if binds_a_moved_join(function, value) {
        return if reads {
            WitnessSet::MintReading
        } else {
            WitnessSet::Mint
        };
    }
    if held_by_compiler_temp(value, function, data) {
        return WitnessSet::Other;
    }
    // `@FR-O-Complete`, `@FR-B-Copy` — a CHOICE bound into a local the parser typed as a view
    // (`x = alt(n) ?? d`), whose arms are compiler temps' stores or whole named locals.  The arm
    // lift copies each such local into a `__lift_N` that the compiler holds and frees
    // (`Scopes::arm_bind`, its whole-value-into-a-view clause), so once lowered every arm is a
    // temp's store, which is how [`held_by_compiler_temp`] reads it after the lift.  This scan
    // runs BEFORE the lift, where the local arm still reads as an owned copy; read as a mint,
    // a local minted before the choice was never mixed, and the store that choice displaced
    // had no owner.  `LOFT_NO_WITNESS_ARM_LIFT=1` reads such a choice as before.
    if !crate::env_once!(std::env::var_os("LOFT_NO_WITNESS_ARM_LIFT").is_some())
        && held_after_arm_lift(value, v, ov, function, data)
    {
        return WitnessSet::Other;
    }
    // `@FR-B-Copy` — a projection bound into a CAPTURED local the copy rule materialised is
    // copied into a fresh store at the bind by both backends (`bind_lowering::re_arm`'s captured
    // arm, the C writer's `element_copy`): a mint the witness takes over.  Read as the view it
    // spells, the witness released the store it held and never took the copy.
    if !reads
        && function.copies_captured_projection(v)
        && crate::use_analysis::projection_container_var(data, value).is_some()
    {
        return WitnessSet::Mint;
    }
    let mints = match value.unspan() {
        Value::Var(src) => {
            *src != v
                && *src != ov
                && (*src as usize) < function.count() as usize
                && function.tp(*src).base().heap_def_nr().is_some()
        }
        Value::Call(nr, args) if args.is_empty() && data.def(*nr).name() == "OpNullRefSentinel" => {
            false
        }
        // `@FR-B-RefType-Return` — a place return hands back a place inside its argument: the
        // local views that argument's storage, and owns nothing (a link bound to `nx(l)`).
        Value::Call(_, _) | Value::CallRef(_, _) if returns_place(value, function, data, d_nr) => {
            false
        }
        Value::Call(_, _) | Value::CallRef(_, _) => {
            let local_alone_holds =
                crate::use_analysis::callee_of(data, d_nr, value).is_some_and(|fn_nr| {
                    data.loft_defined(fn_nr)
                        && (!data.def(fn_nr).return_adopts_fresh_store()
                            || matches!(value.unspan(), Value::Call(..))
                                && answers_without_a_buffer(data, fn_nr))
                });
            // Spell `Unknown` alongside `Owned` at all three `mints` tests below so an
            // inconclusive oracle result still counts as potentially minting rather than
            // silently answering "does not mint".
            // A named call of a record is no view here either where its answer MAY be the
            // argument's: the bind's own lowering adopts it or copies it, by what the emitters read
            // (`FirstArm::holds_own_store`), so the local holds a store of its own on every run.
            local_alone_holds
                || matches!(
                    own(value),
                    crate::use_analysis::Own::Owned | crate::use_analysis::Own::Unknown
                )
                || (matches!(value.unspan(), Value::Call(nr, _) if data.loft_defined(*nr))
                    && crate::bind_lowering::first_arm(data, d_nr, function, v, value)
                        .holds_own_store())
        }
        // The `!` discharge (`{ _ncr_N = call(…); check; _ncr_N }`): `_ncr_N` is the value the
        // block hands out, so no scope frees it, and its first bind's lowering decides what it
        // holds.  Where that lowering leaves it a store of its own on every run (a copy, an
        // adopted answer, or the runtime choice of the two for a callee that may answer its
        // argument), the bind is a mint, whatever the oracle says the CALL may answer: read as
        // a view, the witness was released and never re-pointed, and the store was freed by
        // nobody (loft#2669).
        Value::Block(b) if b.name == "ncr" && ncr_tail_holds_own_store(b, function, data, d_nr) => {
            true
        }
        Value::Block(b) => {
            let into_work_ref = b.operators.last().is_some_and(|last| {
                matches!(last.unspan(), Value::Var(r)
                    if (*r as usize) < function.count() as usize
                        && (function.label(*r).starts_with("__ref_")
                            || function.label(*r).starts_with("__rref_")))
            });
            !into_work_ref
                && matches!(
                    own(value),
                    crate::use_analysis::Own::Owned | crate::use_analysis::Own::Unknown
                )
        }
        Value::Insert(_) => matches!(
            own(value),
            crate::use_analysis::Own::Owned | crate::use_analysis::Own::Unknown
        ),
        _ => false,
    };
    if !mints {
        // `LOFT_NO_WITNESS_NULL_BUFFER=1` leaves such a choice `Other`.
        if !reads
            && !crate::env_once!(std::env::var_os("LOFT_NO_WITNESS_NULL_BUFFER").is_some())
            && let Some(temps) = choice_delivering_temps(value, function, data)
        {
            return WitnessSet::MintUnless(temps);
        }
        WitnessSet::Other
    } else if reads {
        WitnessSet::MintReading
    } else {
        WitnessSet::Mint
    }
}

/// Is every store a choice can deliver held by a compiler temp once the arm lift has run — a
/// temp's store as [`held_by_compiler_temp`] reads it, or a whole named local (not `v`) that the
/// lift copies into a `__lift_N` of its own?  Asked of a value bound into a view-typed local
/// ([`witness_set_kind`]).  `false` for anything that is not a choice reached through block
/// tails: only a value branch's arms are lifted, and a bare `x = d` is a copy the local owns.
fn held_after_arm_lift(value: &Value, v: u16, ov: u16, function: &Function, data: &Data) -> bool {
    match value.unspan() {
        Value::Block(b) => b
            .operators
            .last()
            .is_some_and(|t| held_after_arm_lift(t, v, ov, function, data)),
        Value::Insert(ops) => ops
            .last()
            .is_some_and(|t| held_after_arm_lift(t, v, ov, function, data)),
        Value::If(_, a, b) => {
            let held = |arm: &Value| {
                crate::use_analysis::holds_no_store(data, arm)
                    || held_by_compiler_temp(arm, function, data)
                    || lifted_whole_local(arm, v, ov, function)
                    || held_after_arm_lift(arm, v, ov, function, data)
            };
            held(a)
                && held(b)
                && !(crate::use_analysis::holds_no_store(data, a)
                    && crate::use_analysis::holds_no_store(data, b))
        }
        _ => false,
    }
}

/// An arm whose tail is a whole named heap-record local other than `v`: the arm lift copies it
/// into a temp of its own (`Scopes::arm_bind`).  A compiler temp is not one (the lift skips
/// those), nor is `v` itself (`x = alt(x) ?? x` binds no copy).
fn lifted_whole_local(arm: &Value, v: u16, ov: u16, function: &Function) -> bool {
    let mut tail = arm.unspan();
    while let Value::Block(b) = tail {
        let Some(last) = b.operators.last() else {
            return false;
        };
        tail = last.unspan();
    }
    let Value::Var(x) = tail else {
        return false;
    };
    *x != v
        && *x != ov
        && (*x as usize) < function.count() as usize
        && !function.is_compiler_generated(*x)
        && matches!(
            function.tp(*x).base(),
            Type::Reference(_, _) | Type::Enum(_, true, _)
        )
}

/// The `!` discharge block's tail is its `_ncr_N`, and that temp's own bind in the block leaves
/// it holding a store of its own on every run (`FirstArm::holds_own_store`).
fn ncr_tail_holds_own_store(
    b: &crate::data::Block,
    function: &Function,
    data: &Data,
    d_nr: u32,
) -> bool {
    let Some(Value::Var(t)) = b.operators.last().map(Value::unspan) else {
        return false;
    };
    b.operators.iter().any(|op| {
        matches!(op.unspan(), Value::Set(x, rhs) if x == t
            && crate::bind_lowering::first_arm(data, d_nr, function, *t, rhs).holds_own_store())
    })
}

/// Does every store `value` can deliver belong to a COMPILER TEMP — a call's work-ref or
/// buffer (`__ref_N`, `__ref_p2_N`, `__rref_N`, `__vdb_N`) or a `??` subject (`__ncc_N`) — reached
/// through projections, block tails and both arms of a branch?  Such a temp releases its own
/// store at its own scope exit (`@FR-O-Buffer`: by store identity against the call's buffer),
/// so a binding of it is a VIEW of that temp, never a store the local owns (`@FR-O-Witness`):
/// read as a mint, the witness adopted the temp's store and released it a second time, and
/// read as a mint beside a real one it hid the mix the witness exists for.
pub(super) fn held_by_compiler_temp(value: &Value, function: &Function, data: &Data) -> bool {
    match value.unspan() {
        Value::Var(r) => {
            (*r as usize) < function.count() as usize
                && function.is_compiler_generated(*r)
                && (["__ref_", "__rref_", "__vdb_", "__ncc_"]
                    .iter()
                    .any(|p| function.label(*r).starts_with(p))
                    // The `!` unwrap's lift (`{ __lift_N = t; __lift_N }`) holds the store it
                    // took and frees it at its own scope exit, unless it is marked never-free.
                    // `LOFT_NO_LIFT_TEMP_VIEW=1` reads a bind of it as a mint again.
                    || (function.label(*r).starts_with("__lift_")
                        && !function.is_skip_free(*r)
                        && !crate::keys::lift_temp_view_off())
                    // The `!` unwrap's other spelling: a discharged PROJECTION
                    // (`def(e, n).attrs[i]!`) is checked in a `_ncr_N` that views what the
                    // projection reads, its deps naming the temporary that holds it (the
                    // inline container's `__ref_N`).  It is held where that temporary is; an
                    // `_ncr_N` that took an owned value names no such dep and stays a mint.
                    // `LOFT_NO_NCR_TEMP_VIEW=1` reads a bind of it as a mint again.
                    || (function.label(*r).starts_with("_ncr_")
                        && !crate::keys::ncr_temp_view_off()
                        && function.tp(*r).depend().iter().any(|&d| {
                            d != *r && held_by_compiler_temp(&Value::Var(d), function, data)
                        })))
        }
        Value::Block(b) => b
            .operators
            .last()
            .is_some_and(|t| held_by_compiler_temp(t, function, data)),
        Value::Insert(ops) => ops
            .last()
            .is_some_and(|t| held_by_compiler_temp(t, function, data)),
        Value::If(_, a, b) => {
            (crate::use_analysis::holds_no_store(data, a)
                || held_by_compiler_temp(a, function, data))
                && (crate::use_analysis::holds_no_store(data, b)
                    || held_by_compiler_temp(b, function, data))
                && !(crate::use_analysis::holds_no_store(data, a)
                    && crate::use_analysis::holds_no_store(data, b))
        }
        Value::Call(d, args) => {
            data.op_sets().projections.contains(d)
                && args
                    .first()
                    .is_some_and(|a| held_by_compiler_temp(a, function, data))
        }
        _ => false,
    }
}

/// Release the store an owner witness names and reset the witness to the sentinel — as ONE
/// unit, because `OpFreeRef` of a variable does not reset its slot on the interpreter, and a
/// witness left naming a freed store would release whatever the allocator hands that slot
/// next.
pub(super) fn release_witness(w: u16, hook: Option<Value>, data: &Data) -> Value {
    // `@FR-H-Drop` — the witness releases a store the FRAME minted, so the type's
    // cascade runs first: the bare free released the resource without its hook.  Guarded on
    // the witness holding a record (`ConvBoolFromRef` reads the sentinel's `rec == 0` as
    // false), so a witness that took no store hooks nothing.  Exactly one mechanism claims a
    // witnessed store — the witnessed local never drops (view-typed) and the call's hidden
    // buffer keeps a bare, hook-less free — so the hook here cannot double.  The hook is the
    // caller's to pass (`Scopes::witness_hook`): a store the frame minted can hold a record
    // whose resource it does not own, and the free below runs either way.
    let mut ops = Vec::with_capacity(3);
    if let Some(hook) = hook {
        ops.push(hook);
    }
    ops.push(call("OpFreeRef", w, data));
    ops.push(v_set(
        w,
        Value::Call(data.def_nr("OpNullRefSentinel"), vec![]),
    ));
    Value::Insert(ops)
}

/// Point owner witness `w` at the store local `v` now holds — an ALIAS, where a plain
/// `Set(w, Var(v))` would copy the record (@FR-B-Copy).
pub(super) fn witness_points_at(w: u16, v: u16, data: &Data) -> Value {
    v_set(
        w,
        Value::Call(data.def_nr("OpRefAlias"), vec![Value::Var(v)]),
    )
}

/// Does this call hand back a store the target does NOT already hold?
///
/// The complement of [`displaces_owned_through_fresh_callee`]'s NRVO shape.  There the target
/// sits at the callee's return-buffer attribute, so the callee fills the store the target
/// already owns and nothing is displaced.  Here the callee MINTS: it has no return buffer at
/// all — which is every nullable RECORD return — or it was handed someone else's.
///
/// The target must not be READ anywhere in the call: the free is emitted before the
/// assignment, so a call that still reads the old value would be handed a freed store.
pub(super) fn mints_a_store_the_target_does_not_hold(
    value: &Value,
    v: u16,
    ov: u16,
    data: &Data,
) -> bool {
    let Value::Call(fn_nr, args) = value.unspan() else {
        return false;
    };
    let def = data.def(*fn_nr);
    if !data.loft_defined(*fn_nr) || !def.return_adopts_fresh_store() {
        return false;
    }
    let names_v = |x: &Value| matches!(x.unspan(), Value::Var(w) if *w == v || *w == ov);
    if def
        .hidden_return_buffer_attr()
        .is_some_and(|i| args.get(i).is_some_and(names_v))
    {
        return false;
    }
    args.iter().all(|a| !a.reads_var(v) && !a.reads_var(ov))
}

/// Is there a path on which `buf`, a local renamed onto the return buffer, is not built yet where
/// this body leaves with another answer or builds it (loft#2976)?  No only where the first of the
/// body's own statements to do either is a build of `buf`: every later point then has it built.
/// A build in an arm or a loop is one some path skips; the null-guarded mint is a build, since
/// `buf` holds a store past it either way.
pub(super) fn may_be_unbuilt(code: &Value, buf: u16, data: &Data) -> bool {
    let mint = data.def_nr("OpDatabase");
    let builds = |n: &Value| match n {
        Value::Set(v, val) => *v == buf && !matches!(val.unspan(), Value::Null),
        Value::Call(d, args) => {
            *d == mint
                && matches!(args.first().map(Value::unspan), Some(Value::Var(v)) if *v == buf)
        }
        n => crate::live_buffer::buffer_mint_if_absent(n, buf, mint),
    };
    let answers = |e: &Value| matches!(e.tail().unspan(), Value::Var(v) if *v == buf);
    first_unbuilt(code, &builds, &answers).unwrap_or(!answers(code))
}

/// [`may_be_unbuilt`] over the statements of `node` in order: `Some(false)` at the build every
/// later statement passes, `Some(true)` at an exit or a build ahead of it, `None` past the end.
fn first_unbuilt(
    node: &Value,
    builds: &dyn Fn(&Value) -> bool,
    answers: &dyn Fn(&Value) -> bool,
) -> Option<bool> {
    match node.unspan() {
        Value::Block(bl) => bl
            .operators
            .iter()
            .find_map(|op| first_unbuilt(op, builds, answers)),
        Value::Insert(ops) => ops.iter().find_map(|op| first_unbuilt(op, builds, answers)),
        op if matches!(op, Value::If(..)) && builds(op) => Some(false),
        // The value of the build is evaluated before it.
        op => {
            let mut inner = false;
            op.for_each_child(&mut |c| {
                inner |=
                    c.any_node(&mut |n| builds(n) || matches!(n, Value::Return(e) if !answers(e)));
            });
            let leaves = matches!(op, Value::Return(e) if !answers(e));
            if inner || leaves {
                Some(true)
            } else {
                builds(op).then_some(false)
            }
        }
    }
}

/// Does this body ever displace a store held by the return-buffer parameter `v`?
///
/// The pre-scan answer to *"is a runtime ownership witness worth a slot here?"* — asked once
/// per function so the witness exists before the first assignment that has to maintain it, in
/// the same shape `displaced_owned` and `collect_views_to_materialise` already use.  A body
/// that never reaches such a site pays nothing.
pub(super) fn displaces_return_buffer(code: &Value, v: u16, data: &Data) -> bool {
    fn walk(node: &Value, v: u16, data: &Data) -> bool {
        if let Value::Set(t, val) = node.unspan()
            && *t == v
            && displaces_owned_through_fresh_callee(val, v, v, data)
        {
            return true;
        }
        let mut found = false;
        node.unspan().for_each_child(&mut |c| {
            if !found {
                found = walk(c, v, data);
            }
        });
        found
    }
    walk(code, v, data)
}

pub(super) fn displaces_owned_through_fresh_callee(
    value: &Value,
    v: u16,
    ov: u16,
    data: &Data,
) -> bool {
    let Value::Call(fn_nr, args) = value.unspan() else {
        return false;
    };
    let def = data.def(*fn_nr);
    if !def.return_adopts_fresh_store() {
        return false;
    }
    // WHICH attribute is the return buffer is `Definition::hidden_return_buffer_attr`'s
    // question — the same answer the substitution that put `v` there read.
    let Some(buf_idx) = def.hidden_return_buffer_attr() else {
        return false;
    };
    let names_v = |x: &Value| matches!(x.unspan(), Value::Var(w) if *w == v || *w == ov);
    if !args.get(buf_idx).is_some_and(names_v) {
        return false;
    }
    // Pre-scan IR can still name the ORIGINAL slot, so both spellings count as a read.
    args.iter()
        .enumerate()
        .all(|(i, a)| i == buf_idx || (!a.reads_var(v) && !a.reads_var(ov)))
}

/// The locals a VIEW bound into `v` is held by — for `@FR-O-Witness`: a witnessed local's view
/// binds keep what they view alive.  Two kinds of holder:
///
/// - the named local a PROJECTION is rooted at (`v = b.f`, `v = b.f.g`, `v = b[i]`, and
///   `v = b!.f`, through the null check's block: [`projection_roots`]).  A parameter is the caller's and outlives the frame; a compiler temp releases its own store
///   and hands it over where the local reads it ([`held_by_compiler_temp`]), so neither is one.
/// - the VIEW a value block hands out (`v = match s { V { f } => f, … }`, `v = if c { b.f }
///   else { … }`): each tail a branch can deliver is a projection (its named root, as above) or
///   a local that is itself a view — a `match` capture `_mv_f_N`, whose deps lead to the subject
///   temp `_match_subj_N` holding the call's answer.  Joined, the scope pass reserves that chain
///   at `v`'s own binding scope (`scan_set`'s `@FR-O-Borrow` dep walk), as the parser's deps do
///   for an un-witnessed local; left out, the subject is scoped to the `match` block and
///   released at its end, before `v` is read.
///
/// The fallback — a tail of any other shape, or a local that owns its store (no deps) — joins
/// nothing, and that is safe: such a tail is a mint the witness adopts, or a compiler temp that
/// releases its store by its own rule.  A join can only RETAIN a store longer, never free one.
/// `LOFT_NO_WITNESS_BLOCK_VIEW_BASE=1` reads only the bare projection bind, as before.
pub(super) fn view_bind_bases(code: &Value, v: u16, function: &Function, data: &Data) -> Vec<u16> {
    let mut out: Vec<u16> = Vec::new();
    collect_view_bases(code, v, function, data, &mut vec![v], &mut out);
    out.retain(|&b| b != v);
    out
}

/// [`view_bind_bases`] of `v`, added to `out`.  `seen` holds the locals already asked, so a
/// chain of view temps that names one of them again ends there.
fn collect_view_bases(
    code: &Value,
    v: u16,
    function: &Function,
    data: &Data,
    seen: &mut Vec<u16>,
    out: &mut Vec<u16>,
) {
    let in_frame = |b: u16| (b as usize) < function.count() as usize;
    let named_base = |b: u16| {
        !function.is_argument(b)
            && !function.is_compiler_generated(b)
            && function.tp(b).base().heap_def_nr().is_some()
    };
    // A local that VIEWS a store (its deps name a holder other than itself), and is not a
    // compiler temp that hands its store over by its own rule.
    let view_local = |b: u16| {
        !function.is_argument(b)
            && function.tp(b).base().heap_def_nr().is_some()
            && function.tp(b).depend().iter().any(|&d| d != b)
            && !held_by_compiler_temp(&Value::Var(b), function, data)
    };
    let block_views = crate::keys::witness_block_view_base();
    let mut temps: Vec<u16> = Vec::new();
    code.any_node(&mut |n| {
        if let Value::Set(t, val) = n.unspan()
            && *t == v
        {
            let mut tails: Vec<&Value> = Vec::new();
            match val.unspan() {
                Value::Call(..) => tails.push(val),
                Value::Block(_) | Value::Insert(_) | Value::If(..) if block_views => {
                    value_tails(val, &mut tails);
                }
                _ => {}
            }
            for tail in tails {
                match tail.unspan() {
                    Value::Call(..) => {
                        let mut roots: Vec<u16> = Vec::new();
                        projection_roots(tail, data, block_views, &mut roots);
                        for b in roots.into_iter().filter(|&b| in_frame(b)) {
                            if named_base(b) {
                                if !out.contains(&b) {
                                    out.push(b);
                                }
                            } else if block_views && function.is_compiler_generated(b) {
                                temps.push(b);
                            }
                        }
                    }
                    Value::Var(b) if in_frame(*b) && view_local(*b) && !out.contains(b) => {
                        out.push(*b);
                    }
                    _ => {}
                }
            }
        }
        false
    });
    // A view read through a compiler temp that is itself a view (`sa!.b!.p`: the inner `!`
    // checks `sa!.b` in an `_ncr_N`) is held by what the temp's own binds are rooted at.
    for t in temps {
        if !seen.contains(&t) {
            seen.push(t);
            collect_view_bases(code, t, function, data, seen, out);
        }
    }
}

/// The locals a projection chain can be rooted at.  A link whose operand is a block or a branch
/// (`sa!.f` reads `f` off the null check's block, `(if c { a } else { b }).f`) is rooted at
/// every local that operand can deliver; `through_blocks` false stops there.  A chain over any
/// other operand (a call's answer) names no local.
pub(crate) fn projection_roots(n: &Value, data: &Data, through_blocks: bool, out: &mut Vec<u16>) {
    match n.unspan() {
        Value::Var(b) => out.push(*b),
        // The child record an out-of-line field names is in its host's store (`@FR-L-OutOfLine`).
        Value::Call(d, args)
            if data.op_sets().projections.contains(d)
                || (through_blocks && crate::use_analysis::is_projection_op(data, *d)) =>
        {
            if let Some(a) = args.first() {
                projection_roots(a, data, through_blocks, out);
            }
        }
        Value::Block(_) | Value::Insert(_) | Value::If(..) if through_blocks => {
            let mut tails: Vec<&Value> = Vec::new();
            value_tails(n, &mut tails);
            for t in tails {
                projection_roots(t, data, through_blocks, out);
            }
        }
        _ => {}
    }
}

/// The expressions a value can deliver: through a block's (or insert's) last operator and both
/// arms of a branch.  Any other node is its own tail.
pub(super) fn value_tails<'a>(value: &'a Value, out: &mut Vec<&'a Value>) {
    match value.unspan() {
        Value::Block(b) => {
            if let Some(last) = b.operators.last() {
                value_tails(last, out);
            }
        }
        Value::Insert(ops) => {
            if let Some(last) = ops.last() {
                value_tails(last, out);
            }
        }
        Value::If(_, a, b) => {
            value_tails(a, out);
            value_tails(b, out);
        }
        other => out.push(other),
    }
}

/// The temporary an "ncc" block holds its subject in: what the present arm of its closing `if`
/// answers.  Read there and not off the statement that binds it, which is one `Set`, or a branch
/// with a `Set` in each arm once the bind is written out (loft#3177).  The releases of what the
/// subject's arguments held may stand behind that `if`.  A block whose close names no variable is read by its first `Set`; with neither it answers none, and the caller then
/// treats the block as one that holds nothing.
pub(crate) fn coalesce_holder(b: &Block) -> Option<u16> {
    let close = b.operators.iter().rev().find_map(|op| match op.unspan() {
        Value::If(_, present, _) => match present.unspan() {
            Value::Var(t) => Some(*t),
            _ => None,
        },
        _ => None,
    });
    if close.is_some() {
        return close;
    }
    b.operators.iter().find_map(|op| match op.unspan() {
        Value::Set(t, _) => Some(*t),
        _ => None,
    })
}

/// `@FR-H-Move` — did the bind of `value` take an owned-join `??` (`Function::is_join_moved` on the
/// "ncc" block's subject temp), as the value or in an arm of it (loft#3291)?  The parser marks a
/// temp only where every arm hands the local a store of its own, so a value with one is fresh on
/// every path.  Any other value answers no, and is read as the view or the mint it is.
pub(crate) fn binds_a_moved_join(function: &Function, value: &Value) -> bool {
    match value.unspan() {
        Value::If(_, t, f) => binds_a_moved_join(function, t) || binds_a_moved_join(function, f),
        Value::Block(b) if b.name == "ncc" => {
            coalesce_holder(b).is_some_and(|t| t < function.count() && function.is_join_moved(t))
        }
        // A discharge whose temporary took the store of a record written out (`move_discharged_literals`).
        Value::Block(b)
            if b.name == "ncr"
                && matches!(b.operators.last().map(Value::unspan), Some(Value::Var(t))
                    if *t < function.count() && function.is_join_moved(*t)) =>
        {
            true
        }
        // Any statement of a block, since releases may stand behind its value: a join inside a
        // `Set` is that bind's, and one no bind took carries no mark.
        Value::Block(b) => b
            .operators
            .iter()
            .any(|op| binds_a_moved_join(function, op)),
        Value::Insert(ops) => ops.iter().any(|op| binds_a_moved_join(function, op)),
        _ => false,
    }
}

/// The subject temp of a `??` value (`{#ncc __ncc_N = subject; if __ncc_N { __ncc_N } else { … } }`)
/// whose store the value hands over on its present arm, or `None` for any other value.  The temp
/// may OWN that store (a call's answer) or view it (a projection subject, never-free): a caller
/// that moves the store asks which (`Function::proxy_says_owned`).
pub(super) fn coalesce_subject_temp(value: &Value, function: &Function) -> Option<u16> {
    let Value::Block(b) = value.unspan() else {
        return None;
    };
    let Value::If(_, present, _) = b.operators.last()?.unspan() else {
        return None;
    };
    let Value::Var(t) = present.unspan() else {
        return None;
    };
    (function.label(*t).starts_with("__ncc_")
        && b.operators
            .iter()
            .any(|op| matches!(op.unspan(), Value::Set(x, _) if x == t)))
    .then_some(*t)
}

/// The locals bound before a loop and rebound inside it from a `??` that reads them — the shape
/// whose subject temp hands its store to the local's witness ([`coalesce_subject_temp`]).
///
/// "Bound before the loop" is read as: some bind earlier in program order sits at a SHALLOWER
/// loop depth than the rebind, so the local's store reaches the rebind's loop from outside it
/// and lives across its passes.  The depth of the FIRST bind is not that fact: a local first
/// bound inside an earlier sibling loop (`for … { x = S { … } }`), then bound again before this
/// one (`x = if c { mk() } else { p }`), had its first bind at the rebind's own depth, went
/// unwitnessed, and the temp's re-entry free released the store `x` held.
/// `LOFT_NO_COALESCE_SHALLOW_BIND=1` reads the first bind's depth again.
fn loop_coalesce_locals(code: &Value, function: &Function) -> Vec<u16> {
    fn walk(
        node: &Value,
        function: &Function,
        depth: usize,
        first: &mut HashMap<u16, usize>,
        out: &mut Vec<u16>,
    ) {
        if let Value::Set(t, val) = node.unspan() {
            let at = *first.entry(*t).or_insert(depth);
            if !crate::env_once!(std::env::var_os("LOFT_NO_COALESCE_SHALLOW_BIND").is_some()) {
                first.insert(*t, at.min(depth));
            }
            if at < depth
                // @FR-O-Proxy asks alloc — decides whether the local gets a witness, not a release
                && coalesce_subject_temp(val, function)
                    .is_some_and(|n| function.proxy_says_owned(n))
                && val.reads_var(*t)
                && !out.contains(t)
            {
                out.push(*t);
            }
        }
        let inner = depth + usize::from(matches!(node.unspan(), Value::Loop(_)));
        node.unspan()
            .for_each_child(&mut |c| walk(c, function, inner, first, out));
    }
    let mut first = HashMap::default();
    let mut out = Vec::new();
    walk(code, function, 0, &mut first, &mut out);
    out
}

/// The locals some statement binds from a value branch (`x = if c { a } else { b }`, a `match`
/// lowers to the same `If` chain): the arms deliver into a temp of their own, so what the local
/// holds after the bind is the arm's.  A block whose value is such a branch counts too.
/// So does a bind of a part read with `!` (`x = v[i]!`, [`is_checked_read`]), whose block copies the
/// part into a temp the same way.
fn branch_bound_locals(code: &Value) -> HashSet<u16> {
    let mut out: HashSet<u16> = HashSet::default();
    code.walk(&mut |n| {
        if let Value::Set(x, rhs) = n.unspan()
            && (is_value_branch(rhs) || is_checked_read(rhs))
        {
            out.insert(*x);
        }
    });
    out
}

/// A `!` read, `{ _ncr_N = <subject>; check; _ncr_N }` (loft#3457).
/// `LOFT_NO_UNWRAP_COPY_WITNESS=1` answers no.
fn is_checked_read(v: &Value) -> bool {
    matches!(v.unspan(), Value::Block(b) if b.name == "ncr")
        && !crate::env_once!(std::env::var_os("LOFT_NO_UNWRAP_COPY_WITNESS").is_some())
}

/// A value branch — an `If`, or a block whose value is one: what [`branch_bound_locals`] and the
/// materialise strip (`Scopes::scan_set`) both ask of a bind's right-hand side.
pub(super) fn is_value_branch(v: &Value) -> bool {
    match v.unspan() {
        Value::If(..) => true,
        Value::Block(b) => b.operators.last().is_some_and(is_value_branch),
        _ => false,
    }
}
