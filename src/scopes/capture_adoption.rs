// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! Closure records that ADOPT a captured store: which record keeps a store several records
//! captured, which records leave the frame, and the frees a record owes on the arms that do not
//! hand it out.

use super::capture_builds::{CaptureBuilds, capture_build_backings};
use super::insert_free::expr_ends_in_return;
use super::returns::{collect_return_sources, last_non_free_result};
use super::tuple_fn_mirror::{given_to, is_mirror, mirror_read, mirrors_of};
use crate::data::{Data, DefType, Deps, Type, Value, v_if, v_set};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

/// #682 — decide, per closure-record capture, whether the record ADOPTS the
/// captured store (`free_named`'s cascade reclaims it) or merely BORROWS it, and
/// mark the borrowed ones on the record's attribute.
///
/// Adoption exists for exactly one reason: a store the DEFINING frame owned and
/// would otherwise free at scope exit.  `get_free_vars` suppresses that free for
/// a captured reference and hands the store to the record, which is what keeps an
/// escaping factory closure's capture alive past the frame that minted it (#323).
/// A capture with no such free to hand over is a BORROW — a PARAMETER (whose
/// caller owns the store and outlives this frame) or a projection local viewing
/// into someone else's store — and cascading there is a second free of a live
/// store: the caller's value went dangling and the crash surfaced thousands of
/// ops later in whatever function next touched it.
///
/// Why here and not at record synthesis: a capture's ownership is not knowable
/// while parsing.  `ch = pick(w, 1)` parses as "borrows `w`" from the callee's
/// declared return, and only the scan above rewrites it to OWNED once it knows
/// the return ABI deep-copies into a fresh store (`make_independent`, the
/// `!adopts_fresh_store` arm).  Reading the parse-time dep leaked that copy.
///
/// The record is reached through the enclosing frame's `___clos_N` variable
/// rather than by walking the IR: `emit_lambda_code` always mints one, and it
/// lives in exactly the frame whose variables decide the verdict.
///
/// Only the functions of `fresh` are read and patched: one decoded from the program cache holds
/// this pass's verdicts and releases already, and a release a later pass decided away would be
/// placed again.
pub(super) fn mark_borrowed_captures(
    data: &mut Data,
    database: &crate::database::Stores,
    fresh: &[u32],
) {
    let mut borrowed: Vec<(u32, usize)> = Vec::new();
    // @C180 — the borrowed captures whose walk runs where the record took the store over.
    let mut owned_by_takeover: Vec<(u32, usize)> = Vec::new();
    for &d_nr in fresh {
        if !matches!(data.def(d_nr).def_type, DefType::Function) {
            continue;
        }
        let function = &data.body(d_nr).variables;
        let mut builds = capture_build_backings(data, function, data.body(d_nr).code());
        // The body has its releases by now; which record borrows was settled before them.
        if let Some(read) = function.capture_builds() {
            builds
                .stays_beside_a_leaver
                .clone_from(&read.stays_beside_a_leaver);
            builds.handed_host.extend(&read.named_beside_a_call);
        }
        let (mut adopters, mut never_adopted) = capture_store_adopters(data, function, &builds);
        owned_by_takeover.extend(
            never_adopted
                .iter()
                .filter(|&&(record, a)| vector_param_with_owner_slot(data, function, record, a)),
        );
        borrowed.append(&mut never_adopted);
        relayed_union_slots(data, database, function, &builds, &mut borrowed);
        // `@FR-L-CapOwn`, `@FR-H-FreeTwice` — a JOIN-bound capture reassigned after its build
        // (`c = mk(n) ?? []; h = |…| c…; c = [9]`) whose record STAYS in the frame: the frame
        // releases both arm owners (`__ref_N`, the literal's `__vdb_N`) itself, and no identity
        // witness can order them against a record the frame releases too
        // (`reassigned_join_capture_slot` serves a record that leaves).  So the record borrows
        // the capture, and each arm's store has its one release (loft#1725's `r2`).
        if crate::keys::staying_join_capture_borrows() {
            let delivered = claimed_into_delivered(data, function, d_nr);
            for group in adopters.values_mut() {
                group.retain(|&(local, record, a)| {
                    let c = super::capture_builds::captured_local(
                        data, function, &builds, local, record, a,
                    );
                    let stays = !record_store_leaves_frame(data, function, d_nr, local)
                        && !delivered.contains(&local);
                    let borrows = c != u16::MAX
                        && builds.reassigned_after_build.contains(&c)
                        && builds.join_bound_builds.contains(&(local, c))
                        && frame_releases_a_join_arm(function, &builds, c)
                        && stays;
                    // …and a capture the LOOP reassigns from a call whose buffer the frame keeps
                    // releasing (`v = build_v(|i| v[0] + i)` swaps two `__ref_N` buffers): the
                    // frame's own release stands for it (`backs_an_adopted_capture` declines a
                    // capture rebound in a loop), so the record that stays only borrows it
                    // (O-Witness `test_a_vector_capture_in_a_loop`).
                    // …unless the rebind detaches the buffer from under the record
                    // (`rebound_captures`, `LOFT_NO_CALL_BUFFER_REBIND_DETACH`): the record then
                    // keeps a store no frame name holds, and owns it.
                    let borrows = borrows
                        || (crate::keys::loop_buffer_capture_borrows()
                            && (!crate::keys::call_buffer_rebind_detach()
                                || super::backings::rotated_through_buffers(
                                    data.body(d_nr).code(),
                                    data,
                                    c,
                                ))
                            && c != u16::MAX
                            && stays
                            && builds.rebound_in_loop.contains(&c)
                            // …from a CALL's buffer: a capture the loop reassigns from literals
                            // is released by identity (`rebound_captures`) with the record
                            // owning, and a borrow there leaves its stores to nobody (2357).
                            && assigned_from_call_buffer(data.body(d_nr).code(), function, c)
                            && builds.backing.get(&c).is_some_and(|&b| {
                                (function.label(b).starts_with("__ref_")
                                    || function.label(b).starts_with("__vdb_"))
                                    && !super::capture_builds::capture_adoption_owns_free(
                                        data, function, &builds, b,
                                    )
                            }));
                    if borrows {
                        borrowed.push((record, a));
                    }
                    !borrows
                });
            }
        }
        // @FR-L-CapOwn — one STORE, one owner.  Two closures over one store both adopted it,
        // and their deaths are independent: where one record escapes and the other is left
        // behind, the one left behind released the store the escaped record still holds and the
        // caller read a released record.  So among the records that adopted ONE
        // store, exactly one keeps it — the one that LEAVES the frame, because the frame is
        // gone by the time the question is asked; where none leaves, the first, which is the
        // single-record case unchanged.  The rest BORROW: their cascade stops there, and the
        // free-suppression is per LOCAL, so the store still has its one release.
        //
        // The grouping is by the store each record ADOPTED (`adopted_store_key`), not by the
        // capture's name: a local assigned between two builds hands the two records different
        // stores, and grouping by name made the second borrow one the first never held —
        // measured as a leaked `S` in
        // `a-captured-local-reassigned-after-the-build-frees-its-own-store.loft`.
        let held = held_closures(data, function, data.body(d_nr).code(), &builds, &adopters);
        for (_, group) in adopters {
            if group.len() < 2 {
                continue;
            }
            // …unless the records CANNOT COEXIST (`@FR-L-CapOne`).  "One store, one owner"
            // answers two records built in a straight line, where both exist; records in opposite
            // arms of one branch are the other case, and there at most one is ever built, so each
            // is the sole owner on its own run.  Demoting either leaves the run that builds it
            // with no release at all — the frame gave its free away to a record that this run
            // never made.
            if group_is_pairwise_exclusive(data, function, d_nr, &builds, &group)
                || group_every_record_leaves(data, function, d_nr, &group)
                || group_leaver_is_per_run(data, function, d_nr, &builds, &group)
            {
                continue;
            }
            let owners = adoption_owners(data, function, d_nr, &group, &held);
            // loft#2764 — the borrow marker is the record TYPE's, so a member sharing the
            // owner's type and slot (a fn field's union record) cannot be demoted alone: the
            // owner would stop releasing too.  Every member borrows, and the frame keeps its
            // own release (`shared_slot_keeps_frame_release`).
            let shared = shared_owner_slot(&group, owners[0]);
            for (i, (_, record, a)) in group.into_iter().enumerate() {
                if shared || !owners.contains(&i) {
                    borrowed.push((record, a));
                }
            }
        }
    }
    placed_borrowed_slots(data, &mut borrowed, &mut owned_by_takeover);
    for &(record, a) in &borrowed {
        data.mark_capture_borrowed(record, a);
        let own = owned_by_takeover
            .contains(&(record, a))
            .then(|| format!("{}__own", data.attr_name(record, a)));
        strip_borrowed_capture_walk(data, database, record, a, own.as_deref());
    }
    if crate::keys::borrowed_displaced_strip() {
        strip_borrowed_displaced_releases(data, database, &borrowed);
    }
    prune_empty_cascades(data);
    cascade_before_record_frees(data, database, fresh);
}

/// `@FR-L-CapOwn` — the slots a placed file's closures only borrow in a record closures of several
/// files share (`Parser::settle_field_fills`), added to `borrowed`: that file's scope pass decided
/// it, and this one writes the release of the whole record.  One with an owner slot beside it is
/// released through that slot.
fn placed_borrowed_slots(
    data: &Data,
    borrowed: &mut Vec<(u32, usize)>,
    owned_by_takeover: &mut Vec<(u32, usize)>,
) {
    for f in &data.field_fills {
        if !data.def(f.record).is_program_record()
            || !data.placed_sources.contains(&data.def(f.lambda).source)
        {
            continue;
        }
        for (_, slot) in &f.slots {
            let a = data.attr(f.record, slot);
            let marked = a != usize::MAX
                && (data.attr_type(f.record, a).deps_ref()).is_some_and(Deps::is_borrowed_share);
            if !marked || borrowed.contains(&(f.record, a)) {
                continue;
            }
            borrowed.push((f.record, a));
            if data.attr(f.record, &format!("{slot}__own")) != usize::MAX {
                owned_by_takeover.push((f.record, a));
            }
        }
    }
}

/// `@FR-L-CapOwn` — the slots of a fn field's union record that a build in a lambda fills from
/// the lambda's own closure record, added to `borrowed`: the store belongs further out, and the
/// record that relays it releases nothing.  [`capture_store_adopters`] asks about a union
/// record's slot only where the build captured a LOCAL into it, so it gives these no verdict.
/// A record of one lambda needs no help: [`record_adopts_capture`] answers borrow for a relay.
/// `LOFT_NO_RELAY_CAPTURE_BORROW=1` leaves them to the record.
fn relayed_union_slots(
    data: &Data,
    database: &crate::database::Stores,
    function: &Function,
    builds: &CaptureBuilds,
    borrowed: &mut Vec<(u32, usize)>,
) {
    if crate::env_once!(std::env::var_os("LOFT_NO_RELAY_CAPTURE_BORROW").is_some()) {
        return;
    }
    for &(w, pos) in &builds.relayed {
        if let Type::Reference(record, _) = function.tp(w).base()
            && data.def(*record).is_union_record()
        {
            let known = data.def(*record).known_type();
            borrowed.extend(
                (0..data.attributes(*record))
                    .filter(|&a| {
                        capture_attr_is_cascade_relevant(data, *record, a)
                            && i32::from(database.position(known, &data.attr_name(*record, a)))
                                == pos
                    })
                    .map(|a| (*record, a)),
            );
        }
    }
}

/// A closure record whose release runs a cascade (`@FR-L-CapOwn`): what it adopted is released
/// before it, at every plain `OpFreeRef` of it ([`cascade_before_record_frees`]).
pub(super) fn cascades_on_release(data: &Data, tp: &Type) -> bool {
    matches!(tp.base(), Type::Reference(r, _)
        if data.def(*r).label().starts_with("__closure_") && data.drop_cascade_nr(*r) != u32::MAX)
}

/// `@FR-L-CapOwn` — every release of a closure RECORD runs the record's cascade first, so
/// what the record adopted is released wherever the record is: the one rule, emitted at the
/// one point that sees every release after adoption is final (CODEGEN_METHOD.md § Ownership
/// and copy semantics are emitted code).  The scope pass releases a record on many routes —
/// at its scope end, per arm of a branch that hands out another (loft#1476), before a
/// rebuild — and each was written while the store runtime cascaded on any free.  A free whose
/// statement is already preceded by the record's cascade is left as it is.
fn cascade_before_record_frees(data: &mut Data, database: &crate::database::Stores, fresh: &[u32]) {
    let ops = ReleaseOps {
        free_ref: data.def_nr("OpFreeRef"),
        live: data.def_nr("OpStoreLive"),
        conv: data.def_nr("OpConvBoolFromRef"),
        eq_ref: data.def_nr("OpEqRef"),
        null_ref: data.def_nr("OpNullRefSentinel"),
    };
    // Paid only where a closure record can owe a release: this runs over every function the
    // scope pass checked — the whole stdlib on every compile — so a program, or a function,
    // with no closure record of a type that has a cascade is left untouched and unread.
    if ops.free_ref == u32::MAX || ops.live == u32::MAX || !data.any_closure_drop() {
        return;
    }
    for &d in fresh {
        if data.def(d).def_type != DefType::Function
            || !ReleaseOps::holds_a_record(data, &data.body(d).variables)
        {
            continue;
        }
        let mut code = std::mem::replace(&mut data.bodies[d as usize].code, Value::Null);
        {
            let data: &Data = data;
            let vars = &data.body(d).variables;
            // `@PLN239` P1c S3 — a Confined or OneHolder record is released on one route only,
            // so its cascade needs no liveness test: its own null test says whether it holds a
            // store.  `LOFT_NO_CLASSED_CASCADE=1` keeps the liveness test.
            let plain: HashSet<u16> =
                if crate::env_once!(std::env::var_os("LOFT_NO_CLASSED_CASCADE").is_some()) {
                    HashSet::default()
                } else {
                    crate::scopes::closure_classes(data, vars, &code)
                        .into_iter()
                        .filter(|&(_, k)| {
                            matches!(
                                k,
                                crate::scopes::ClosureClass::Confined
                                    | crate::scopes::ClosureClass::OneHolder
                            )
                        })
                        .map(|(r, _)| r)
                        .collect()
                };
            // loft#2889 — the record locals built in a fn field of a struct this frame hands to a
            // call: the callee may free that record and mint another at its place, so the local
            // does not name the field's record by identity.
            let handed: HashSet<u16> = if crate::keys::handed_build_identity() {
                field_host_builds(data, vars, &code)
                    .into_iter()
                    .filter(|b| b.handed)
                    .map(|b| b.record_local)
                    .collect()
            } else {
                HashSet::default()
            };
            let own = OwnBuilds {
                handed,
                took: super::pass_handover::taken_by(&code, vars, data),
                owns: super::displaced_owner::released_with_record(data, vars, &code, database),
                ends: super::displaced_owner::released_behind_the_block(data, vars, &code),
            };
            patch_statement_lists(&mut code, &mut |list| {
                ops.patch(list, data, vars, database, &plain, &own);
            });
        }
        data.bodies[d as usize].code = code;
    }
}

/// The operators [`cascade_before_record_frees`] reads and writes.
struct ReleaseOps {
    free_ref: u32,
    /// The free that runs the cascade is the one that RELEASES: a release protocol that frees
    /// a store twice (`@FR-H-FreeTwice`) must not run its cascade twice.
    live: u32,
    conv: u32,
    /// loft#2284 — the record a fn-field reset displaces is compared with this frame's own
    /// builds of its type, by identity.
    eq_ref: u32,
    null_ref: u32,
}

/// What the frame's own builds into a fn field say about the record a write displaces.
struct OwnBuilds {
    /// loft#2889 — the record locals built in a struct the frame hands to a call.
    handed: HashSet<u16>,
    /// loft#2961 — what each record local took from the frame (`pass_handover::taken_by`).
    took: HashMap<u16, Vec<(u16, u16)>>,
    /// loft#3736 — the owner slots that end with each record (`displaced_owner`).
    owns: HashMap<u16, Vec<(i32, Type)>>,
    /// The capture slots that end with a record, by the displaced record's local and the record's.
    ends: HashMap<(u16, u16), Vec<(i32, Type)>>,
}

impl ReleaseOps {
    /// Does function `vars` have a local of a closure-record type with a cascade — the only
    /// kind of local a release in it can owe a cascade for?
    fn holds_a_record(data: &Data, vars: &Function) -> bool {
        (0..vars.count()).any(|v| cascades_on_release(data, vars.tp(v)))
    }

    /// Place the cascades one statement list owes: before each release of a closure record,
    /// and after each bind of a displaced one.  The list is rebuilt only when it holds such a
    /// statement.
    fn patch(
        &self,
        list: &mut Vec<Value>,
        data: &Data,
        vars: &Function,
        database: &crate::database::Stores,
        plain: &HashSet<u16>,
        own: &OwnBuilds,
    ) {
        let owes = list.iter().any(|op| {
            self.owed(data, vars, op).is_some() || Self::old_record(op, data, vars).is_some()
        });
        if !owes {
            return;
        }
        let mut out: Vec<Value> = Vec::with_capacity(list.len() + 2);
        let ops_in = std::mem::take(list);
        for (at, op) in ops_in.iter().cloned().enumerate() {
            if let Some((t, c)) = Self::old_record(&op, data, vars) {
                out.push(op);
                let cascade = v_if(
                    Value::Call(self.conv, vec![Value::Var(t)]),
                    Value::Call(c, vec![Value::Var(t)]),
                    Value::Null,
                );
                let placed = self.unless_own_build(t, cascade, data, vars, own);
                // Placed once, as the free side's cascade is: a warm load restores the code
                // this pass already patched and runs the pass over it again, and a second copy
                // found its own build's record local emptied by the first, so it cascaded the
                // record the frame then released itself (`@FR-H-FreeTwice`).
                if ops_in.get(at + 1) != Some(&placed) {
                    out.push(placed);
                }
                continue;
            }
            if let Some((v, c)) = self.owed(data, vars, &op) {
                // A cascade the scope pass already placed ahead of this free is re-guarded on
                // the store rather than run a second time beside a new one.
                let placed = if out.last().is_some_and(|prev| runs_cascade(prev, v, c)) {
                    out.pop()
                } else {
                    None
                };
                // The shared names let go BEFORE the cascade, while the slots still read.
                if crate::keys::record_release_detach() {
                    out.extend(self.detach_shared_names(
                        v,
                        data,
                        vars,
                        database,
                        &ops_in[at + 1..],
                    ));
                }
                if let Some(prev) = placed {
                    let reguard = matches!(prev.unspan(), Value::If(test, _, _)
                        if matches!(test.unspan(), Value::Call(d, _)
                            if *d == self.conv || *d == self.live));
                    out.push(if reguard {
                        self.guarded(v, c, plain.contains(&v))
                    } else {
                        prev
                    });
                } else {
                    out.push(self.guarded(v, c, plain.contains(&v)));
                }
            }
            out.push(op);
        }
        *list = out;
    }

    /// The cascade a free of local `v` owes: `v`'s type is a closure record with a cascade.
    fn owed(&self, data: &Data, vars: &Function, op: &Value) -> Option<(u16, u32)> {
        let Value::Call(d, args) = op.unspan() else {
            return None;
        };
        let [arg] = args.as_slice() else {
            return None;
        };
        let Value::Var(v) = arg.unspan() else {
            return None;
        };
        if *d != self.free_ref || *v >= vars.count() {
            return None;
        }
        let Type::Reference(r, _) = vars.tp(*v).base() else {
            return None;
        };
        if !data.def(*r).label().starts_with("__closure_") {
            return None;
        }
        let c = data.drop_cascade_nr(*r);
        (c != u32::MAX).then_some((*v, c))
    }

    /// A displaced closure record, bound so its cascade can run before its bytes go
    /// (`___oldrec_N = OpRefFromChildRec(field)`): a fn field's reset, and a struct-valued
    /// field's overwrite (loft#1877).  Its cascade runs right after the bind, and releases
    /// what the record adopted.
    fn old_record(op: &Value, data: &Data, vars: &Function) -> Option<(u16, u32)> {
        let Value::Set(t, rhs) = op.unspan() else {
            return None;
        };
        // A null pre-init displaces nothing (and the interpreter lowers a borrowed reference's
        // null as a stack-frame DbRef, which a liveness test reads as a record).
        if matches!(rhs.unspan(), Value::Null) {
            return None;
        }
        if *t >= vars.count() || !vars.name(*t).trim_start_matches('_').starts_with("oldrec") {
            return None;
        }
        let Type::Reference(r, _) = vars.tp(*t).base() else {
            return None;
        };
        let c = data.drop_cascade_nr(*r);
        (c != u32::MAX).then_some((*t, c))
    }

    /// loft#2284, `@FR-L-CapOwn` — a displaced fn-field record `t` that is one this frame
    /// BUILT (a `___clos_N` of its type, by identity) is left behind: its captures are the
    /// frame's to release, at its end, conditional on the record local
    /// (`capture_builds::captures_of_displaced_records`).  So its cascade does not run, and the
    /// record local is emptied — the record it named is about to be cleared, and an empty one
    /// is what tells the frame's release it is the one.  Any other displaced record cascades.
    /// The record's own bytes are freed by the reset's clear either way.
    ///
    /// A record built in a fn field of a struct the frame hands to a call (`handed`) is left
    /// out: the callee may have freed it and minted another at the same place, which the stale
    /// local would match, so the callee's captures would never be released.  Such a record
    /// borrows every capture (`handed_host_records`), so its own cascade releases nothing the
    /// frame still releases.
    fn unless_own_build(
        &self,
        t: u16,
        cascade: Value,
        data: &Data,
        vars: &Function,
        own: &OwnBuilds,
    ) -> Value {
        if self.eq_ref == u32::MAX || self.null_ref == u32::MAX {
            return cascade;
        }
        let Type::Reference(r, _) = vars.tp(t).base() else {
            return cascade;
        };
        let r = *r;
        (0..vars.count())
            .filter(|&w| {
                super::capture_builds::is_record_local(vars, w)
                    && !own.handed.contains(&w)
                    && matches!(vars.tp(w).base(), Type::Reference(x, _) if *x == r)
            })
            .fold(cascade, |rest, w| {
                let emptied = super::pass_handover::give_back(
                    v_set(w, Value::Call(self.null_ref, Vec::new())),
                    own.took.get(&w),
                    data,
                );
                let behind = own.ends.get(&(t, w)).map_or(&[][..], Vec::as_slice);
                let emptied = super::displaced_owner::end_captures(t, behind, emptied, data);
                let ends = own.owns.get(&w).map_or(&[][..], Vec::as_slice);
                v_if(
                    Value::Call(self.eq_ref, vec![Value::Var(t), Value::Var(w)]),
                    super::displaced_owner::end_slots(t, ends, emptied, data),
                    rest,
                )
            })
    }

    /// `@FR-H-FreeTwice`, `@FR-O-Latest` — before record `v`'s cascade releases what its OWNED
    /// capture slots hold, a frame local of the capture's name that still names that store
    /// lets go of it (`x = null`), so the local's own release, later in the sweep, frees nothing.
    /// A capture reassigned after the build only on SOME paths (`if p { c = mk(9) }`) leaves the
    /// local sharing the record's store on the others.  A
    /// BORROWED slot is skipped: there the local's release is the store's one release.
    fn detach_shared_names(
        &self,
        v: u16,
        data: &Data,
        vars: &Function,
        database: &crate::database::Stores,
        rest: &[Value],
    ) -> Vec<Value> {
        let Type::Reference(r, _) = vars.tp(v).base() else {
            return Vec::new();
        };
        let r = *r;
        let kt = data.def(r).known_type();
        let (get, distinct) = (data.def_nr("OpGetDbRef"), data.def_nr("OpDistinctStore"));
        let mut out = Vec::new();
        for a in 0..data.attributes(r) {
            let slot_tp = data.attr_type(r, a);
            let Type::Reference(_, deps) = slot_tp.base() else {
                continue;
            };
            if deps.is_borrowed_share() {
                continue;
            }
            let name = data.attr_name(r, a);
            // Two blocks may each declare the name (loft#3140): each such local is asked, and the
            // test the statement makes says which one the slot holds.
            for x in
                (0..vars.next_var()).filter(|&x| super::capture_builds::goes_by(vars, x, &name))
            {
                if x == v || vars.is_argument(x) {
                    continue;
                }
                // Only a local the rest of this list releases with a PLAIN free, and reads nowhere
                // else: one an identity free compares against (`unless r names it`) is a witness,
                // and nulling it would turn that free into a second release.
                let plain_free = rest.iter().any(|op| {
                    matches!(op.unspan(), Value::Call(d, a) if *d == self.free_ref
                        && matches!(a.as_slice(), [arg] if matches!(arg.unspan(), Value::Var(y) if *y == x)))
                });
                let read_elsewhere = rest.iter().any(|op| {
                    !matches!(op.unspan(), Value::Call(d, a) if *d == self.free_ref
                        && matches!(a.as_slice(), [arg] if matches!(arg.unspan(), Value::Var(y) if *y == x)))
                        && op.reads_var(x)
                });
                if !plain_free || read_elsewhere {
                    continue;
                }
                let pos = database.position(kt, &name);
                if pos == u16::MAX {
                    continue;
                }
                let slot = Value::Call(get, vec![Value::Var(v), Value::Int(i32::from(pos))]);
                let same = v_if(
                    Value::Call(distinct, vec![Value::Var(x), slot]),
                    Value::Null,
                    v_set(x, Value::Call(self.null_ref, Vec::new())),
                );
                out.push(v_if(
                    Value::Call(self.live, vec![Value::Var(v)]),
                    same,
                    Value::Null,
                ));
            }
        }
        out
    }

    /// The cascade of record `v` as its release runs it: behind the store's liveness test, or
    /// — `plain`, a record only one route releases — behind its own null test.
    fn guarded(&self, v: u16, c: u32, plain: bool) -> Value {
        let test = if plain { self.conv } else { self.live };
        v_if(
            Value::Call(test, vec![Value::Var(v)]),
            Value::Call(c, vec![Value::Var(v)]),
            Value::Null,
        )
    }
}

/// Does `op` call cascade `c` on local `v`?
fn runs_cascade(op: &Value, v: u16, c: u32) -> bool {
    let mut hit = false;
    op.walk(&mut |n| {
        if let Value::Call(d, args) = n.unspan()
            && *d == c
            && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == v)
        {
            hit = true;
        }
    });
    hit
}

/// Hand every statement list in `v` — a block's, a loop's, an `Insert`'s — to `patch`,
/// innermost first.
fn patch_statement_lists(v: &mut Value, patch: &mut dyn FnMut(&mut Vec<Value>)) {
    v.for_each_child_mut(&mut |c| patch_statement_lists(c, patch));
    match v {
        Value::Block(bl) | Value::Loop(bl) => patch(&mut bl.operators),
        Value::Insert(ops) => patch(ops),
        // The value a `Span` wraps is one of its children, patched by the walk above.
        Value::Span(_) => {}
        _ => {}
    }
}

/// A drop cascade left with nothing to do is no cascade (`@FR-L-CapOwn`, loft#1867).
///
/// A closure record's cascade is synthesized at parse time with a release for every capture
/// that holds a store; the scope pass removes the release of each capture the record only
/// BORROWS (`strip_borrowed_capture_walk`).  Where every capture is borrowed the cascade
/// is left empty, and so is every cascade whose only work was calling it.  Unregistered, the
/// type has no release to run: no `OpDropFnRef` arm, no copy treated as a lease, no call made
/// for nothing.  Renamed as well as unregistered, because a cached program rebuilds the name
/// index from the definitions' names.
fn prune_empty_cascades(data: &mut Data) {
    fn effectless(v: &Value, pruned: &[u32]) -> bool {
        match v.unspan() {
            Value::Null => true,
            Value::Call(d, _) => pruned.contains(d),
            Value::If(_, t, f) => effectless(t, pruned) && effectless(f, pruned),
            Value::Block(bl) | Value::Loop(bl) => {
                bl.operators.iter().all(|o| effectless(o, pruned))
            }
            Value::Insert(ops) => ops.iter().all(|o| effectless(o, pruned)),
            _ => false,
        }
    }
    let mut pruned: Vec<u32> = Vec::new();
    loop {
        let before = pruned.len();
        for d in 0..data.definitions() {
            if pruned.contains(&d)
                || data.def(d).def_type != DefType::Function
                || !data.def(d).name.ends_with("_OpDropAll")
                // Every file calls it, whatever its own closures borrow.
                || data.is_cascade_of_program_record(d)
            {
                continue;
            }
            if matches!(data.body(d).code(), Value::Block(bl) if bl.name == "drop_cascade")
                && effectless(data.body(d).code(), &pruned)
            {
                pruned.push(d);
            }
        }
        if pruned.len() == before {
            break;
        }
    }
    if pruned.is_empty() {
        return;
    }
    // Every call of a pruned cascade does nothing, so it is dropped: no analysis after this
    // reads it as a call that uses its argument.
    fn drop_calls(v: &mut Value, pruned: &[u32]) {
        if matches!(v.unspan(), Value::Call(d, _) if pruned.contains(d)) {
            *v = Value::Null;
            return;
        }
        v.for_each_child_mut(&mut |c| drop_calls(c, pruned));
    }
    for d in 0..data.definitions() {
        if !pruned.contains(&d) {
            drop_calls(&mut data.bodies[d as usize].code, &pruned);
        }
    }
    for d in pruned {
        data.retire_def_name(d);
    }
}

/// `@FR-H-FreeTwice` — a record that BORROWS a capture releases nothing it holds, at its
/// rebuild either.  The build releases the store the capture slot DISPLACES
/// (`OpFreeRefIfDistinct(OpGetDbRef(w, off), fill)`, loft#1483), written at parse time for a
/// record that adopts its capture; where this pass decided the record borrows, the frame's own
/// free released that store already, at the end of the pass that built it (loft#1869's
/// `test_built_every_pass`).  One walk over every function's builds of the borrowing records.
fn strip_borrowed_displaced_releases(
    data: &mut Data,
    database: &crate::database::Stores,
    borrowed: &[(u32, usize)],
) {
    if borrowed.is_empty() {
        return;
    }
    let mut offs: HashMap<u32, Vec<i32>> = HashMap::default();
    for &(record, a) in borrowed {
        let off = database.position(data.def(record).known_type(), &data.attr_name(record, a));
        if off != u16::MAX {
            offs.entry(record).or_default().push(i32::from(off));
        }
    }
    let get_dbref = data.def_nr("OpGetDbRef");
    let frees = [data.def_nr("OpFreeRef"), data.def_nr("OpFreeRefIfDistinct")];
    fn strip(
        v: &mut Value,
        vars: &Function,
        offs: &HashMap<u32, Vec<i32>>,
        gd: u32,
        frees: [u32; 2],
    ) {
        // The release of slot `o` of the record `holder` reads: the build's local `w`, or —
        // in a fn field's write, `fn_ref_field_set` — the record IN the field, which the
        // write's leading ops read in its place (`parser::closures`), so any holder there.
        let release_of = |then: &Value, w: Option<u16>, slots: &[i32]| {
            let Value::Call(d, args) = then.unspan() else {
                return false;
            };
            frees.contains(d)
                && matches!(args.first().map(Value::unspan),
                    Some(Value::Call(g, ga)) if *g == gd
                        && w.is_none_or(|w| matches!(ga.first().map(Value::unspan), Some(Value::Var(x)) if *x == w))
                        && matches!(ga.get(1).map(Value::unspan), Some(Value::Int(o)) if slots.contains(o)))
        };
        if let Value::Block(bl) = v.unspan_mut()
            && bl.name == "fn_ref_with_closure"
            && let Some(Value::FnRef(_, w, _)) = bl.operators.last().map(Value::unspan)
            && let Type::Reference(r, _) = vars.tp(*w).base()
            && let Some(slots) = offs.get(r)
        {
            let w = *w;
            bl.operators.retain(|op| {
                let Value::If(_, then, _) = op.unspan() else {
                    return true;
                };
                !release_of(then, Some(w), slots)
            });
        }
        // loft#2884 — a fn field's write: the release is `{ free; detach }` there, and the
        // borrowed slot keeps both, the store and its place in the record the cascade reads.
        if let Value::Block(bl) = v.unspan_mut()
            && matches!(
                bl.name,
                "fn_ref_field_set" | crate::parser::FN_FIELD_REPLACE
            )
            && let Some(slots) = bl.operators.iter().find_map(|op| match op.unspan() {
                Value::Set(w, rhs) if matches!(rhs.unspan(), Value::Call(..)) => {
                    match vars.tp(*w).base() {
                        Type::Reference(r, _) if vars.label(*w).starts_with("___clos_") => {
                            offs.get(r)
                        }
                        _ => None,
                    }
                }
                _ => None,
            })
        {
            bl.operators.retain(|op| {
                let Value::If(_, then, _) = op.unspan() else {
                    return true;
                };
                let first = match then.unspan() {
                    Value::Insert(ops) => ops.first().unwrap_or(then),
                    _ => then,
                };
                !release_of(first, None, slots)
            });
        }
        v.for_each_child_mut(&mut |c| strip(c, vars, offs, gd, frees));
    }
    for d_nr in 0..data.definitions() {
        if !matches!(data.def(d_nr).def_type, DefType::Function) {
            continue;
        }
        let mut code = data.body(d_nr).code().clone();
        strip(
            &mut code,
            data.body(d_nr).variables(),
            &offs,
            get_dbref,
            frees,
        );
        data.bodies[d_nr as usize].code = code;
    }
}

/// `@FR-L-CapOne` for the HOOKS — a record that BORROWS a capture runs no drop over it.
///
/// Parse-time cascade synthesis walks every capture slot; once capture adoption marks a
/// shared slot as borrowed (`mark_capture_borrowed` handles the free side), strip every
/// drop walk guarded on that slot's `OpGetDbRef(self, offset)` from the record's cascade
/// and its `Except` variant so shared captures drop at most once.
///
/// @C180 — with `own`, the capture is a VECTOR parameter whose store the record takes over on
/// some runs (`capture_takeover`): its walk is kept, under the test that the owner slot `own`
/// holds a store, so the elements' hooks run once, where the record owns them — and nowhere
/// else, since that owner slot is released without a walk of its own (`cascade_fields_for`).
fn strip_borrowed_capture_walk(
    data: &mut Data,
    database: &crate::database::Stores,
    record: u32,
    a: usize,
    own: Option<&str>,
) {
    let kt = data.def(record).known_type();
    let off = database.position(kt, &data.attr_name(record, a));
    let get_dbref = data.def_nr("OpGetDbRef");
    if off == u16::MAX || get_dbref == u32::MAX {
        return;
    }
    let own_off = own.map_or(u16::MAX, |o| database.position(kt, o));
    let conv_bool = data.def_nr("OpConvBoolFromRef");
    if own_off != u16::MAX && conv_bool != u32::MAX {
        let cascade = data.drop_cascade_nr(record);
        if cascade != u32::MAX {
            guard_on_owner(
                &mut data.bodies[cascade as usize].code,
                (get_dbref, conv_bool),
                off,
                own_off,
            );
        }
        return;
    }
    fn guards_on_slot(cond: &Value, get_dbref: u32, off: u16) -> bool {
        let mut hit = false;
        cond.walk(&mut |n| {
            if let Value::Call(d, args) = n.unspan()
                && *d == get_dbref
                && matches!(args.get(1).map(Value::unspan), Some(Value::Int(o)) if *o == i32::from(off))
            {
                hit = true;
            }
        });
        hit
    }
    // Wherever the guarded walk sits — at the cascade's top, or under the Except variant's
    // `skip` test — the guard is replaced by nothing.
    fn scrub(v: &mut Value, get_dbref: u32, off: u16) {
        if matches!(v.unspan(), Value::If(cond, _, _) if guards_on_slot(cond, get_dbref, off)) {
            *v = Value::Null;
            return;
        }
        v.for_each_child_mut(&mut |c| scrub(c, get_dbref, off));
    }
    let cascade = data.drop_cascade_nr(record);
    if cascade != u32::MAX {
        scrub(&mut data.bodies[cascade as usize].code, get_dbref, off);
    }
}

/// @C180 — is capture `a` of `record` a VECTOR parameter of `function` with an owner slot
/// (`Parser::add_capture_owner_slots`)?  Its store is the caller's until a take-over moves it
/// into the slot, so its elements' walk belongs under that slot (`strip_borrowed_capture_walk`).
fn vector_param_with_owner_slot(data: &Data, function: &Function, record: u32, a: usize) -> bool {
    if data.attr(record, &format!("{}__own", data.attr_name(record, a))) == usize::MAX {
        return false;
    }
    let name = super::capture_builds::capture_name(data, function, record, a);
    let v = function.var_by_own_name(&name);
    v != u16::MAX
        && function.is_argument(v)
        && matches!(function.tp(v).peel_link().base(), Type::Vector(..))
}

/// Put each cascade walk guarded on the capture slot at `off` under the test that the owner
/// slot at `own_off` holds a store: `if OpConvBoolFromRef(OpGetDbRef(self, own_off)) { walk }`.
/// The `self` read is the walk's own (the first argument of its slot read), so the test reads
/// the same record.  A walk not guarded on `off` is left as it is: it is no walk of this capture.
fn guard_on_owner(v: &mut Value, (get_dbref, conv_bool): (u32, u32), off: u16, own_off: u16) {
    let mut base = None;
    if let Value::If(cond, _, _) = v.unspan() {
        cond.walk(&mut |n| {
            if let Value::Call(d, args) = n.unspan()
                && *d == get_dbref
                && matches!(args.get(1).map(Value::unspan), Some(Value::Int(o)) if *o == i32::from(off))
                && base.is_none()
            {
                base = args.first().cloned();
            }
        });
    }
    if let Some(base) = base {
        // The capture slot's own RELEASE stays stripped, as for every borrowed capture: the
        // owner slot's release (`push_closure_releases`) is the store's one free.
        if let Value::If(_, then, _) = v.unspan()
            && matches!(then.unspan(), Value::Block(b) if b.name == "release")
        {
            *v = Value::Null;
            return;
        }
        let owned = Value::Call(
            conv_bool,
            vec![Value::Call(
                get_dbref,
                vec![base, Value::Int(i32::from(own_off))],
            )],
        );
        let walk = std::mem::replace(v, Value::Null);
        *v = Value::If(Box::new(owned), Box::new(walk), Box::new(Value::Null));
        return;
    }
    v.for_each_child_mut(&mut |c| guard_on_owner(c, (get_dbref, conv_bool), off, own_off));
}

/// Does this ARM VALUE hand out closure record `r`?
///
/// Answers `true` unless the shape is one this can read and that demonstrably names something
/// else.  The fallback is the SAFE direction and that is the whole of its design: a `true` here
/// costs a leak the caller already has, while a wrong `false` frees a record the run is handing
/// out, which is a use-after-free.  So only three shapes answer no — a bare def-number (a
/// non-capturing lambda), a `FnRef` naming a different record, and a fn-ref LOCAL whose own type
/// deps do not mention `r` and that no bind in `code` gives it: the type names what the local
/// was last bound to, and an earlier bind may be the one this arm hands out.
pub(super) fn arm_value_delivers_record(
    data: &Data,
    leaf: &Value,
    r: u16,
    function: &Function,
    code: &Value,
) -> bool {
    match leaf.unspan() {
        Value::Int(_) | Value::Long(_) => false,
        Value::FnRef(_, w, _) => *w == r,
        // Asked through `base()`: a `fn(…)?` local is the same twenty-byte fn-ref slot as a
        // `fn(…)`, so the wrapper is not a distinction "does this hand out record r" may make.
        // Read bare it would answer the conservative `true` for a nullable fn-ref and leave its
        // record unfreed on every omitting path.
        Value::Var(v) if (*v as usize) < function.count() as usize => {
            match function.tp(*v).base() {
                Type::Function(_, _, deps, ..) => {
                    deps.as_slice().contains(&r)
                        || (crate::keys::arm_capture_release()
                            && possible_records(function, code, *v).contains(&r))
                }
                // A tuple local hands out what its function members hold.
                Type::Tuple(_) if !mirrors_of(function, *v).is_empty() => mirrors_of(function, *v)
                    .into_iter()
                    .any(|m| possible_records(function, code, m).contains(&r)),
                // A member of a tuple that is no function hands out no closure.
                tp => !super::returns::is_value_return_type(tp),
            }
        }
        // A tuple hands out what its members do (loft#3260).
        // `LOFT_NO_TUPLE_ARM_DELIVERY=1` takes every tuple to hand out every record.
        Value::Tuple(members)
            if !crate::env_once!(crate::keys::env_set("LOFT_NO_TUPLE_ARM_DELIVERY")) =>
        {
            members
                .iter()
                .any(|m| arm_value_delivers_record(data, m, r, function, code))
        }
        // A member that is built where it stands hands out what the building ends in.
        Value::Block(bl) => bl
            .operators
            .last()
            .is_none_or(|last| arm_value_delivers_record(data, last, r, function, code)),
        Value::Insert(ops) => ops
            .last()
            .is_none_or(|last| arm_value_delivers_record(data, last, r, function, code)),
        Value::Float(_) | Value::Single(_) | Value::Boolean(_) | Value::Enum(_, _) => false,
        Value::Call(d, _) => !super::returns::is_value_return_type(data.def(*d).returned()),
        _ => true,
    }
}

/// The fn local an arm hands out where the text cannot say which of several closures it holds
/// (`s2 = if p { fn… } else { s1 }; return s2`).  Which one leaves is a fact of the run, so each
/// release of the arm is told apart from it by store ([`unless_it_leaves`]).
pub(super) fn chosen_closure(leaf: &Value, function: &Function, code: &Value) -> Option<u16> {
    match leaf.unspan() {
        Value::Var(v)
            if *v < function.count()
                && matches!(function.tp(*v).base(), Type::Function(..))
                && captured_record(function, code, *v).is_none()
                && possible_records(function, code, *v).len() > 1 =>
        {
            Some(*v)
        }
        // In a tuple with one function in it, that member.
        Value::Tuple(members) => {
            let mut held = members.iter().filter(|m| match m.unspan() {
                Value::FnRef(..) => true,
                Value::Var(v) => {
                    *v < function.count() && matches!(function.tp(*v).base(), Type::Function(..))
                }
                _ => false,
            });
            match (held.next(), held.next()) {
                (Some(one), None) => chosen_closure(one, function, code),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Does the exit that answers fn local `v` settle every record of this frame `v` may hold: the
/// text names the one that leaves, or the arm tells them apart by store ([`chosen_closure`])?
pub(super) fn answer_settles_records(function: &Function, code: &Value, v: u16) -> bool {
    captured_record(function, code, v).is_some()
        || chosen_closure(&Value::Var(v), function, code).is_some()
}

/// `ops`, on the runs where fn local `v` holds the closure of none of `records`.
pub(super) fn unless_it_leaves(
    v: u16,
    records: &[u16],
    ops: Vec<Value>,
    data: &Data,
) -> Vec<Value> {
    if records.is_empty() || ops.is_empty() {
        return ops;
    }
    let mut out = Value::Insert(ops);
    for &r in records {
        let held = Value::Call(data.def_nr("OpFnRefClosure"), vec![Value::Var(v)]);
        out = v_if(
            Value::Call(data.def_nr("OpDistinctStore"), vec![Value::Var(r), held]),
            out,
            Value::Null,
        );
    }
    vec![out]
}

/// `@FR-L-CapOwn` — give each arm of `op` whose value is a call that brings back no closure of
/// this frame a local of its own (`stage`), so a release placed after the call runs after what
/// it reads: `if d { g } else { pick(len(x)) }`.  A callee hands back a closure of this frame
/// only where a parameter can bring it one, and any other arm is left as it is.
pub(super) fn stage_arm_calls(op: &mut Value, data: &Data, stage: &mut dyn FnMut() -> u16) {
    match op {
        Value::Span(b) => stage_arm_calls(&mut b.1, data, stage),
        Value::Drop(inner) => stage_arm_calls(inner, data, stage),
        Value::If(_, t, f) => {
            stage_arm_calls(t, data, stage);
            stage_arm_calls(f, data, stage);
        }
        Value::Block(bl) => stage_last(&mut bl.operators, data, stage),
        Value::Insert(ops) => stage_last(ops, data, stage),
        leaf if brings_no_closure(leaf, data) => {
            let tmp = stage();
            let call = std::mem::replace(leaf, Value::Null);
            *leaf = Value::Insert(vec![crate::data::v_set(tmp, call), Value::Var(tmp)]);
        }
        _ => {}
    }
}

/// [`stage_arm_calls`] for a statement list: the call becomes a statement before its value.
fn stage_last(ops: &mut Vec<Value>, data: &Data, stage: &mut dyn FnMut() -> u16) {
    let Some(mut last) = ops.pop() else {
        return;
    };
    if brings_no_closure(&last, data) {
        let tmp = stage();
        ops.push(crate::data::v_set(tmp, last));
        last = Value::Var(tmp);
    } else {
        stage_arm_calls(&mut last, data, stage);
    }
    ops.push(last);
}

/// Is `v` a call of a loft function none of whose parameters can carry a closure?
fn brings_no_closure(v: &Value, data: &Data) -> bool {
    matches!(v.unspan(), Value::Call(d, _)
        if matches!(data.def(*d).def_type, DefType::Function)
            && data.def(*d).name.starts_with("n_")
            && (0..data.attributes(*d)).all(|a| holds_no_closure(&data.attr_type(*d, a))))
}

/// Can a value of `tp` hold no closure, read off the type alone?  A record or an unlisted type
/// answers no, which keeps the caller's hands off.
fn holds_no_closure(tp: &Type) -> bool {
    match tp.base() {
        Type::Integer(..)
        | Type::Boolean
        | Type::Float
        | Type::Single
        | Type::Character
        | Type::Text(_) => true,
        Type::Vector(inner, _) => holds_no_closure(inner),
        _ => false,
    }
}

/// Free closure record `r` inside each arm of `op` that does NOT hand it out.
///
/// `@FR-L-CapOwn` — the frame gives its release up to the record's cascade, and that handover is
/// only right on the runs where the record actually LEAVES.  Delivery through a branch is a
/// per-run fact: `if p { g1 } else { |…| 7 }` hands the record out on one path and drops it on
/// the other, while the suppression is one static decision for both, so the run that does not
/// deliver leaks the record AND the capture its cascade would have taken (measured: `n_f` emits
/// no frees at all).
///
/// Placing the free INSIDE the omitting arm is what makes it per-run without a runtime witness:
/// the arm IS the path.  On that path nothing escaped holding the record, so the cascade into
/// its capture is exactly right.
///
/// Sound only where `r` is the SOLE adopter of its store — see the caller.  Where several
/// records adopt one store, the one left behind may be the static OWNER while the delivered one
/// borrows, and freeing it would cascade into a capture the escaping record still holds.
pub(super) fn free_record_in_omitting_arms(
    data: &Data,
    op: &mut Value,
    r: u16,
    function: &Function,
    code: &Value,
    tp: &Type,
    release: &dyn Fn(&Value) -> Vec<Value>,
) {
    match op {
        Value::Span(b) => {
            free_record_in_omitting_arms(data, &mut b.1, r, function, code, tp, release)
        }
        // `@FR-H-FreeTwice` — an explicit `return` was swept by its own `free_vars` (the scan's
        // `Return` case), which put this release before its value already; the body's tail sweep
        // reaching it again released the record twice (attic 1444, `if pick { return a; }
        // return b;`).  `LOFT_NO_RETURN_ARM_SWEPT_ONCE=1` releases it twice.
        Value::Return(inner) => {
            if crate::env_once!(std::env::var_os("LOFT_NO_RETURN_ARM_SWEPT_ONCE").is_some()) {
                free_record_in_omitting_arms(data, inner, r, function, code, tp, release);
            }
        }
        Value::Drop(inner) => {
            free_record_in_omitting_arms(data, inner, r, function, code, tp, release);
        }
        Value::If(_, t, f) => {
            free_record_in_omitting_arms(data, t, r, function, code, tp, release);
            free_record_in_omitting_arms(data, f, r, function, code, tp, release);
        }
        // A BLOCK takes the free as a STATEMENT before its value, never as a wrapper around it.
        // Wrapping produces an `Insert` standing in value position, and native then emitted the
        // free itself as the block's result (`let __ret_1: (u32, DbRef) = OpFreeRef(…)`).  A
        // preceding statement is the shape the emitters already handle everywhere.
        Value::Block(bl) => {
            let Some(last) = bl.operators.last() else {
                return;
            };
            if arm_value_delivers_record(data, last, r, function, code)
                && chosen_closure(last, function, code).is_none()
            {
                let idx = bl.operators.len() - 1;
                free_record_in_omitting_arms(
                    data,
                    &mut bl.operators[idx],
                    r,
                    function,
                    code,
                    tp,
                    release,
                );
            } else {
                let idx = bl.operators.len() - 1;
                for (n, op) in release(&bl.operators[idx]).into_iter().enumerate() {
                    bl.operators.insert(idx + n, op);
                }
            }
        }
        Value::Insert(ops) => {
            let Some(last) = ops.last() else {
                return;
            };
            if arm_value_delivers_record(data, last, r, function, code)
                && chosen_closure(last, function, code).is_none()
            {
                let idx = ops.len() - 1;
                free_record_in_omitting_arms(data, &mut ops[idx], r, function, code, tp, release);
            } else {
                let idx = ops.len() - 1;
                for (n, op) in release(&ops[idx]).into_iter().enumerate() {
                    ops.insert(idx + n, op);
                }
            }
        }
        leaf => {
            if arm_value_delivers_record(data, leaf, r, function, code)
                && chosen_closure(leaf, function, code).is_none()
            {
                return;
            }
            let mut ops = release(leaf);
            let mut held = std::mem::replace(leaf, Value::Null);
            if ops.is_empty() {
                *leaf = held;
                return;
            }
            // Widen before wrapping: an arm that omits the record commonly holds a
            // non-capturing lambda as a bare `Value::Int` def-number.  Wrapping it in an
            // `Insert` hides the bare `Int` from the block-result fn-ref pair completion, so
            // widen it to the complete fn-ref representation here first (loft#1469).
            crate::parser::widen_bare_fn_ref(&mut held, tp);
            ops.push(held);
            *leaf = Value::Insert(ops);
        }
    }
}

/// The closure record captured fn local `c` holds on EVERY run, or `None`: `c` and each local it
/// was bound from is bound once, to a lambda or to another fn local.  A branch's choice, a name
/// bound again or a call's answer has none the text can name.
pub(super) fn captured_record(function: &Function, code: &Value, c: u16) -> Option<u16> {
    fn holds(v: &Value) -> Option<Result<u16, u16>> {
        match v.unspan() {
            Value::Var(w) => Some(Err(*w)),
            Value::FnRef(_, w, _) if *w != u16::MAX => Some(Ok(*w)),
            Value::Block(bl) => bl.operators.last().and_then(holds),
            Value::Insert(ops) => ops.last().and_then(holds),
            _ => None,
        }
    }
    let mut at = c;
    // A chain of names is shorter than the variable table, and a name bound once cannot cycle.
    for _ in 0..function.count() {
        if at >= function.count() || !matches!(function.tp(at).base(), Type::Function(..)) {
            return None;
        }
        match given_to(function, code, at)[..] {
            [one] => match holds(one)? {
                Ok(w) if super::capture_builds::is_record_local(function, w) => return Some(w),
                Ok(_) => return None,
                Err(w) => at = w,
            },
            _ => return None,
        }
    }
    None
}

/// The closure records of fn local `c` where lambdas are all it is ever bound to: on a run it
/// holds one of these, or a function without captures, which has no record.  Empty for any other.
fn lambdas_of(function: &Function, code: &Value, c: u16) -> Vec<u16> {
    let mut out: Vec<u16> = Vec::new();
    let mut known = c != u16::MAX && matches!(function.tp(c).base(), Type::Function(..));
    for value in given_to(function, code, c) {
        match value.tail().unspan() {
            Value::Int(_) => {}
            Value::FnRef(_, w, _) if super::capture_builds::is_record_local(function, *w) => {
                if !out.contains(w) {
                    out.push(*w);
                }
            }
            _ => known = false,
        }
    }
    if known { out } else { Vec::new() }
}

/// Every closure record captured fn local `c` may hold on some run: what [`captured_record`]
/// names, and each arm of a branch and each earlier bind besides.
pub(super) fn possible_records(function: &Function, code: &Value, c: u16) -> Vec<u16> {
    fn tails(v: &Value, work: &mut Vec<u16>, out: &mut Vec<u16>) {
        match v.unspan() {
            Value::Var(w) => work.push(*w),
            Value::FnRef(_, w, _) if *w != u16::MAX && !out.contains(w) => out.push(*w),
            Value::If(_, t, f) => {
                tails(t, work, out);
                tails(f, work, out);
            }
            Value::Block(bl) => bl
                .operators
                .iter()
                .rev()
                .take(1)
                .for_each(|l| tails(l, work, out)),
            Value::Insert(ops) => ops.iter().rev().take(1).for_each(|l| tails(l, work, out)),
            // `r = same(f)`: a callee may hand back a closure it was handed.
            Value::Call(_, args) | Value::CallRef(_, args)
                if !crate::keys::hand_back_name_off() =>
            {
                for a in args {
                    tails(a, work, out);
                }
            }
            _ => {}
        }
    }
    // A bind further on in the text cannot be the value taken here, unless a loop comes round.
    let looped = code.any_node(&mut |n| matches!(n, Value::Loop(_)));
    let mut out = Vec::new();
    let mut seen = Vec::new();
    let mut work = vec![(c, usize::MAX)];
    while let Some((at, before)) = work.pop() {
        if at >= function.count()
            || seen.contains(&(at, before))
            || !matches!(function.tp(at).base(), Type::Function(..))
        {
            continue;
        }
        seen.push((at, before));
        let mut place = 0usize;
        let mut member = is_mirror(function, at);
        code.walk(&mut |n| {
            place += 1;
            if let Value::Set(v, rhs) = n.unspan()
                && *v == at
                && place < before
            {
                member |= matches!(rhs.tail().unspan(), Value::TupleGet(..));
                let mut named = Vec::new();
                tails(rhs, &mut named, &mut out);
                let from = if looped { usize::MAX } else { place };
                work.extend(named.into_iter().map(|w| (w, from)));
            }
        });
        if member {
            let mut named = Vec::new();
            for value in given_to(function, code, at) {
                tails(value, &mut named, &mut out);
            }
            work.extend(named.into_iter().map(|w| (w, usize::MAX)));
        }
    }
    out
}

/// The closure records fn local `c` may hold where the text names every one: each value it, and
/// each local it was given, ever takes is a lambda of this frame or one without captures.  Empty
/// where a call's answer or a parameter is among them.
pub(super) fn records_behind(function: &Function, code: &Value, c: u16) -> Vec<u16> {
    let mut out = Vec::new();
    let mut known = true;
    let mut work = vec![c];
    let mut at = 0;
    while let Some(&v) = work.get(at) {
        at += 1;
        if v >= function.count()
            || function.is_argument(v)
            || !matches!(function.tp(v).base(), Type::Function(..))
        {
            return Vec::new();
        }
        let mut leaves = given_to(function, code, v);
        while let Some(leaf) = leaves.pop() {
            match leaf.unspan() {
                Value::If(_, t, f) => leaves.extend([&**t, &**f]),
                Value::Block(b) => leaves.extend(b.operators.last()),
                Value::Insert(ops) => leaves.extend(ops.last()),
                Value::Null | Value::Int(_) | Value::FnRef(_, u16::MAX, _) => {}
                Value::FnRef(_, w, _) if !out.contains(w) => out.push(*w),
                Value::FnRef(..) => {}
                Value::Var(from) if !work.contains(from) => work.push(*from),
                Value::Var(_) => {}
                _ => known = false,
            }
        }
    }
    if known { out } else { Vec::new() }
}

/// `@FR-L-CapOwn` — the closure records a return releases in its arms, each with the records
/// that may hold it as a capture: an arm that hands out one of those may hand the record out with
/// it, and keeps its hands off.
///
/// `leaving` are the records the return delivers on some path.  A closure they captured is
/// among them where the lambda that captured it is not built on every run: its release went to
/// a record that may never exist, and no other place in the frame has it.
pub(super) fn arm_released_records(
    data: &Data,
    function: &Function,
    d_nr: u32,
    builds: &CaptureBuilds,
    adopters: &HashMap<(u16, u32), Vec<(u16, u32, usize)>>,
    leaving: &[u16],
) -> std::collections::BTreeMap<u16, Vec<u16>> {
    let code = data.body(d_nr).code();
    let mut out: std::collections::BTreeMap<u16, Vec<u16>> =
        leaving.iter().map(|&v| (v, Vec::new())).collect();
    if !crate::keys::arm_capture_release() {
        return out;
    }
    let held = held_closures(data, function, code, builds, adopters);
    // A store with an owner per arm is released in the arms by every one of them, so an owner
    // that leaves inside another closure is stood down where that closure stays.
    for group in adopters.values() {
        if group.len() > 1
            && !group_is_pairwise_exclusive(data, function, d_nr, builds, group)
            && !group_every_record_leaves(data, function, d_nr, group)
            && !group_leaver_is_per_run(data, function, d_nr, builds, group)
        {
            let owners = adoption_owners(data, function, d_nr, group, &held);
            if owners.len() > 1 {
                for o in owners {
                    out.entry(group[o].0).or_default();
                }
            }
        }
    }
    if out.is_empty() {
        return out;
    }
    // What each closure name may hold, where it is bound to more than one.
    let choices: Vec<Vec<u16>> = (0..function.next_var())
        .filter(|&v| matches!(function.tp(v).base(), Type::Function(..)))
        .map(|v| possible_records(function, code, v))
        .filter(|records| records.len() > 1)
        .collect();
    // To a fixed point: a closure captured by a captured closure ends with it, and a name whose
    // release the arms take over (`arm_released`) has every closure it may hold released there.
    loop {
        let before = out.len();
        for records in &choices {
            if records.iter().any(|r| out.contains_key(r)) {
                for &r in records {
                    out.entry(r).or_default();
                }
            }
        }
        for &(w, r, conditional) in &held {
            if conditional && out.contains_key(&r) {
                out.entry(w).or_default();
            }
        }
        if out.len() == before {
            break;
        }
    }
    for (&w, holders) in &mut out {
        *holders = records_reaching(&held, w);
    }
    out
}

/// The closure records captured by a closure record, each with the record that captured it, and
/// whether it is certain and that lambda not built on every run.
fn held_closures(
    data: &Data,
    function: &Function,
    code: &Value,
    builds: &CaptureBuilds,
    adopters: &HashMap<(u16, u32), Vec<(u16, u32, usize)>>,
) -> Vec<(u16, u16, bool)> {
    let mut held = Vec::new();
    for &(r, record, a) in adopters.values().flatten() {
        let c = super::capture_builds::captured_local(data, function, builds, r, record, a);
        if let Some(w) = captured_record(function, code, c)
            && w != r
        {
            held.push((w, r, builds.built_conditionally.contains(&c)));
        }
        for w in possible_records(function, code, c) {
            if w != r {
                held.push((w, r, false));
            }
        }
    }
    held
}

/// `@FR-L-CapOwn` — the closure records that captured the closure whose record is `w`, each with
/// the fn local it took it from — or that captured the fn local `name`, whose closure a call may
/// have answered.  Only a capture certain to hold `w` counts, and a record a `&fn(…)` link hands
/// out leaves with what it captured.
pub(super) fn captors_of_record(
    data: &Data,
    function: &Function,
    d_nr: u32,
    builds: &CaptureBuilds,
    w: Option<u16>,
    name: u16,
) -> Vec<(u16, u16)> {
    let code = data.body(d_nr).code();
    let linked = link_written_closure_records(data, function, d_nr);
    let (adopters, _) = capture_store_adopters(data, function, builds);
    let mut out: Vec<(u16, u16)> = Vec::new();
    for &(r, record, a) in adopters.values().flatten() {
        let c = super::capture_builds::captured_local(data, function, builds, r, record, a);
        if c == u16::MAX || linked.contains(&r) || w == Some(r) {
            continue;
        }
        let held = |w: u16| match captured_record(function, code, c) {
            Some(at) => at == w,
            None => lambdas_of(function, code, c).contains(&w),
        };
        if c == name || w.is_some_and(held) {
            out.push((r, c));
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// The records that may reach closure record `w` through the closures they captured: handing one
/// of them out hands `w` out with it.
fn records_reaching(held: &[(u16, u16, bool)], w: u16) -> Vec<u16> {
    let mut out: Vec<u16> = Vec::new();
    let mut work = vec![w];
    while let Some(at) = work.pop() {
        for &(_, r, _) in held.iter().filter(|(of, r, _)| *of == at && *r != w) {
            if !out.contains(&r) {
                out.push(r);
                work.push(r);
            }
        }
    }
    out.sort_unstable();
    out
}

/// `@FR-L-CapOne` — the captures of `r` its release leaves to another record, in the arm whose
/// value is `arm`: `(record, attribute)` positions of `groups` that `r` lets go of first.
///
/// Asked store by store and arm by arm.  Where the arm hands out another record of the store's
/// group, or one that reaches it through a captured closure, the store leaves with it.  Where it
/// hands out none, one record of the group releases it: the owner the marking chose, or the first
/// where every record owns.  A capture only `r` adopted is `r`'s own to release in every arm.
pub(super) struct ArmLetsGo {
    /// One entry per store `r` adopted: the capture's attribute and local, the records an
    /// arm may hand out that hold or reach that store, and whether `r` releases it where none of
    /// them leaves.
    shared: Vec<(usize, u16, Vec<u16>, bool)>,
    /// The captures the frame releases itself on the runs no record is there to
    /// (`free_unless_record_built`, and `free_unless_slot_holds` for each arm of a choice), a
    /// captured closure too (`Scopes::frame_releases_capture`).  `r`'s
    /// release in the arm leaves none there, so the arm lets go of the capture and the frame's
    /// release is the one.  A local of a block or a pass that has ended is not among them: this
    /// exit's sweep does not reach it, and its record is the only one left to release it.
    frame: Vec<usize>,
}

/// What a closure record does with one of its captures in one arm ([`ArmLetsGo::releases`]).
pub(super) enum ArmCapture {
    Releases,
    LetsGo,
    /// It releases the capture on the runs where the closure handed out is none of these.
    Unless(Vec<u16>),
}

impl ArmLetsGo {
    #[expect(
        clippy::too_many_arguments,
        reason = "the marking's facts, each held by the caller for every record it asks about"
    )]
    pub(super) fn new(
        data: &Data,
        function: &Function,
        d_nr: u32,
        builds: &CaptureBuilds,
        adopters: &HashMap<(u16, u32), Vec<(u16, u32, usize)>>,
        released: &std::collections::BTreeMap<u16, Vec<u16>>,
        frame_releases: &dyn Fn(u16) -> bool,
        r: u16,
    ) -> Self {
        let mut out = ArmLetsGo {
            shared: Vec::new(),
            frame: Vec::new(),
        };
        let held = held_closures(data, function, data.body(d_nr).code(), builds, adopters);
        for group in adopters.values() {
            for &(_, record, a) in group.iter().filter(|(l, _, _)| *l == r) {
                let c = super::capture_builds::captured_local(data, function, builds, r, record, a);
                if c != u16::MAX && frame_releases(c) {
                    out.frame.push(a);
                    continue;
                }
                let others: Vec<u16> = group
                    .iter()
                    .map(|(l, _, _)| *l)
                    .filter(|l| *l != r)
                    .collect();
                // A captured closure this exit's arms release or hand out by themselves is
                // released there, never by a record that stays (`if d { g } else { fwd }`).
                let code = data.body(d_nr).code();
                let by_itself = if let Some(w) = captured_record(function, code, c) {
                    released.contains_key(&w)
                } else {
                    let own = lambdas_of(function, code, c);
                    !own.is_empty() && own.iter().all(|w| released.contains_key(w))
                };
                let keeps = if by_itself {
                    false
                } else if others.is_empty() {
                    true
                } else if group_leaver_is_per_run(data, function, d_nr, builds, group) {
                    // The frame releases the store itself, once every record let go of it.
                    false
                } else if group_is_pairwise_exclusive(data, function, d_nr, builds, group) {
                    true
                } else if group_every_record_leaves(data, function, d_nr, group) {
                    group[0].0 == r
                } else {
                    let owners = adoption_owners(data, function, d_nr, group, &held);
                    !shared_owner_slot(group, owners[0]) && group[owners[0]].0 == r
                };
                let mut leaving = others;
                for w in leaving.clone() {
                    leaving.extend(records_reaching(&held, w));
                }
                leaving.retain(|&l| l != r);
                leaving.sort_unstable();
                leaving.dedup();
                out.shared.push((a, c, leaving, keeps));
            }
        }
        out
    }

    /// Does `r` still release its capture `a` in the arm that yields `arm`?  `None` for a capture
    /// `r` did not adopt; [`ArmCapture::Unless`] where the arm hands out a closure the run chose
    /// ([`chosen_closure`]), with the records that take the capture along.
    pub(super) fn releases(
        &self,
        data: &Data,
        a: usize,
        arm: &Value,
        function: &Function,
        code: &Value,
    ) -> Option<ArmCapture> {
        if self.frame.contains(&a) {
            return Some(ArmCapture::LetsGo);
        }
        let (_, c, others, keeps) = self.shared.iter().find(|(at, ..)| *at == a)?;
        if !*keeps || matches!(arm.unspan(), Value::Var(v) if v == c) {
            return Some(ArmCapture::LetsGo);
        }
        let taking: Vec<u16> = others
            .iter()
            .copied()
            .filter(|&o| arm_value_delivers_record(data, arm, o, function, code))
            .collect();
        Some(if taking.is_empty() {
            ArmCapture::Releases
        } else if chosen_closure(arm, function, code).is_some() {
            ArmCapture::Unless(taking)
        } else {
            ArmCapture::LetsGo
        })
    }
}

/// Is closure record `r` built anywhere inside `n`?
///
/// The build is the `FnRef(d_nr, r, _)` node `emit_lambda_code` leaves — the only thing that
/// mints into the record local — so the presence of that node IS the presence of the build.
fn subtree_builds_record(n: &Value, r: u16) -> bool {
    let mut hit = false;
    n.walk(&mut |m| {
        if let Value::FnRef(_, w, _) = m.unspan()
            && *w == r
        {
            hit = true;
        }
    });
    hit
}

/// Can closure records `a` and `b` ever exist on the SAME run?
///
/// `@FR-L-CapOne` — the coexistence condition on `@FR-L-CapOwn`'s single owner.  "One store,
/// one owner" is a statement about records that COEXIST: two records built in a straight
/// line, one escaping and one left behind, where the one left
/// behind released the store the escaped one still held.  Records in OPPOSITE arms of one branch
/// are the other case — at most one of them is ever built — so each is the sole owner on its own
/// run, and demoting either to a borrow leaves that run's store with no release at all.
///
/// Answers "yes, exclusive" only on a branch that builds `a` in one arm and `b` in the other and
/// NEITHER in both.  A `match` lowers to nested `If`s, so its arms are covered by the same walk;
/// two sequential `if`s are not, and must not be — `if p { k1 } if q { k2 }` over one store can
/// run both, and calling that exclusive would hand one store to two cascades.
///
/// Inside a LOOP the arms exclude each other on one pass only: `f` built on the first pass and `g`
/// on the second both hold `v` behind the loop.  So a loop that builds both says nothing, unless it
/// makes the captured value `of` itself: the records of two passes then hold two stores.
///
/// The fallback is `false`, which is the conservative direction: an exclusive pair reported as
/// coexisting keeps today's single-owner behaviour, while a coexisting pair reported as exclusive
/// would double-free.
pub(super) fn builds_are_mutually_exclusive(
    data: &Data,
    body: &Value,
    a: u16,
    b: u16,
    of: &[u16],
) -> bool {
    builds_exclusive(
        body,
        &|n: &Value, first: bool| subtree_builds_record(n, if first { a } else { b }),
        &|n: &Value| n.any_node(&mut |m| of.iter().any(|&v| gives_value(data, m, v))),
    )
}

/// Does `n` itself give local `v` a value: an assignment of anything but null, or the store a
/// literal is built in?
fn gives_value(data: &Data, n: &Value, v: u16) -> bool {
    match n.unspan() {
        Value::Set(x, rhs) => {
            *x == v
                && !matches!(rhs.unspan(), Value::Null)
                && !matches!(rhs.unspan(), Value::Call(d, _)
                    if data.def(*d).name() == "OpNullRefSentinel")
        }
        Value::Call(d, args) => {
            data.def(*d).name() == "OpDatabase"
                && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == v)
        }
        _ => false,
    }
}

/// [`builds_are_mutually_exclusive`] for two LAMBDAS, by definition number: can lambdas `a`
/// and `b` never both be built on one run?  What `(L-CapOne)` asks of two records, asked
/// before the records have locals — on pass 1, by the @C74 refusal of two closures over one
/// written scalar, whose reason (no single owner of the cell) holds only for closures that
/// coexist (P17-G4).  `of` is the captured scalar.
pub(crate) fn lambdas_are_mutually_exclusive(
    data: &Data,
    body: &Value,
    a: u32,
    b: u32,
    of: u16,
) -> bool {
    let builds = |n: &Value, first: bool| {
        let d = if first { a } else { b };
        let mut hit = false;
        n.walk(&mut |m| {
            if let Value::FnRef(x, _, _) = m.unspan()
                && u32::try_from(*x).is_ok_and(|x| x == d)
            {
                hit = true;
            }
        });
        hit
    };
    builds_exclusive(body, &builds, &|n: &Value| made_within(data, body, n, of))
}

/// The walk both ask through: `builds(n, true)` is whether `n` builds the first, `(n, false)`
/// the second, and `makes(n)` whether `n` makes the value they capture.
fn builds_exclusive(
    n: &Value,
    builds: &dyn Fn(&Value, bool) -> bool,
    makes: &dyn Fn(&Value) -> bool,
) -> bool {
    let n = n.unspan();
    let mut found = false;
    match n {
        // Two passes run two arms.
        Value::Loop(_)
            if crate::keys::loop_builds_coexist()
                && builds(n, true)
                && builds(n, false)
                && !makes(n) =>
        {
            return false;
        }
        Value::If(_, t, f) => {
            let (ta, tb) = (builds(t, true), builds(t, false));
            let (fa, fb) = (builds(f, true), builds(f, false));
            if (ta && fb && !tb && !fa) || (tb && fa && !ta && !fb) {
                return true;
            }
            // An arm that TERMINATES is exclusive with everything after the branch, not just
            // with its sibling.  `if p { return fn() { … e.a }; } return fn() { … e.a };` builds
            // one record inside the arm and one after it — never in opposite arms, so the test
            // above says nothing — yet the arm returns, so the code after it does not run on the
            // path that built the first.  Reading only sibling arms left this pair sharing an
            // owner, and the run that delivered the demoted one read a released capture
            // (visible only under `LOFT_POISON=1`).
            //
            // Exactly one of the two must be inside the terminating arm: two records BOTH built
            // inside it are ordinary coexisting siblings, and the arm's own termination says
            // nothing about them.
            for arm in [t, f] {
                if !expr_ends_in_return(arm) {
                    continue;
                }
                let (ia, ib) = (builds(arm, true), builds(arm, false));
                if ia != ib {
                    return true;
                }
            }
        }
        _ => {}
    }
    n.for_each_child(&mut |c| found = found || builds_exclusive(c, builds, makes));
    found
}

/// Is local `v` given its values in loop `n` only: a variable of the pass?
fn made_within(data: &Data, body: &Value, n: &Value, v: u16) -> bool {
    let count = |n: &Value| {
        let mut sets = 0;
        n.walk(&mut |m| sets += usize::from(gives_value(data, m, v)));
        sets
    };
    let inside = count(n);
    inside > 0 && inside == count(body)
}

/// Does EVERY record adopting this store leave the frame — as a fn-ref value of its own?
///
/// Records CLAIMED into one delivered struct (loft#1867) leave TOGETHER and coexist in the
/// caller, so they are not this group: they keep one owner like records that stay
/// (`claimed_into_delivered`).
///
/// `@FR-L-CapOne`'s second admissible group.  The single owner exists because a record left
/// BEHIND would otherwise release what the escaping one still holds — but that
/// premise needs the left-behind record to be FREED, and one the return delivers on some path is
/// exempt from the frame's sweep on all of them.  Where every member is delivered, none of them
/// is ever released by this frame, so no cascade can run here and each may own: the run hands
/// one out, its cascade frees the capture in the CALLER, and the others simply die with the
/// frame having released nothing.
///
/// Without this the group keeps a statically chosen owner, and the run that delivers a demoted
/// BORROWER leaves the capture with no cascade at all — it is freed by nobody (loft#1476).
fn group_every_record_leaves(
    data: &Data,
    function: &Function,
    d_nr: u32,
    group: &[(u16, u32, usize)],
) -> bool {
    group
        .iter()
        .all(|(local, _, _)| record_store_leaves_frame(data, function, d_nr, *local))
}

/// Are the records adopting one store pairwise unable to coexist?
///
/// `@FR-L-CapOne` — the condition under which every member of the group OWNS: on any given run at most one of
/// them is built, so each one's cascade is that run's only release.  Pairwise and not merely
/// "every build is conditional", because conditional is not exclusive — see
/// [`builds_are_mutually_exclusive`].  The records hold one store, so what one captured says
/// which value that is.
fn group_is_pairwise_exclusive(
    data: &Data,
    function: &Function,
    d_nr: u32,
    builds: &CaptureBuilds,
    group: &[(u16, u32, usize)],
) -> bool {
    let of: Vec<u16> = group
        .iter()
        .flat_map(|&(local, record, a)| {
            let c = super::capture_builds::captured_local(data, function, builds, local, record, a);
            let mut names = if c < function.count() {
                function.tp(c).depend()
            } else {
                Vec::new()
            };
            names.push(c);
            names
        })
        .collect();
    let body = data.body(d_nr).code();
    group.iter().enumerate().all(|(i, (la, _, _))| {
        group[i + 1..]
            .iter()
            .all(|(lb, _, _)| builds_are_mutually_exclusive(data, body, *la, *lb, &of))
    })
}

/// This function's closure records, grouped by the STORE each adopted.
///
/// One home for `@FR-L-CapOwn`'s "which records are in the running for this store", read by
/// [`mark_borrowed_captures`] (which makes the losers borrow) and by [`owning_record_locals`]
/// (which asks the winner whether it exists at run time).  The two have to agree by
/// construction: a record the marking makes borrow while the free-suppression still credits it
/// leaves the store with no release at all, which is the shape loft#1464 is.
///
/// Returns the groups keyed by [`adopted_store_key`], plus the `(record, attribute)` pairs that
/// adopt NOTHING — those borrow outright and never enter a group.
pub(super) fn capture_store_adopters(
    data: &Data,
    function: &Function,
    builds: &CaptureBuilds,
) -> (
    HashMap<(u16, u32), Vec<(u16, u32, usize)>>,
    Vec<(u32, usize)>,
) {
    let mut adopters: HashMap<(u16, u32), Vec<(u16, u32, usize)>> = HashMap::default();
    let mut never_adopted = Vec::new();
    for v in 0..function.next_var() {
        // The DEFINING frame holds the record in the `___clos_N` local `emit_lambda_code`
        // mints for it.  A frame that receives the record as an ARGUMENT is the closure BODY
        // (its hidden `__closure` parameter), whose own variable table knows nothing about who
        // owns the captures — reading it flipped the verdict depending on definition order.
        // …and a displaced-record SNAPSHOT (`__disp_N`, `displaced_drop`) is a transient copy
        // released where it is taken, never an adopter: named one, it became the witness the
        // frame's conditional release reads, and the frame freed the capture under the live
        // record.
        // …and a record local nothing fills took no store over: in a group of its own it would
        // answer for the record that did (loft#3642).
        if !super::capture_builds::is_record_local(function, v) || builds.never_built.contains(&v) {
            continue;
        }
        let Type::Reference(record, _) = function.tp(v) else {
            continue;
        };
        let record = *record;
        if !data.def(record).label().starts_with("__closure_") {
            continue;
        }
        // loft#1874 — a fn field's UNION record carries every lambda's captures; this local's
        // build writes only its own, and an attribute it does not write is not its question.
        let united = data.def(record).is_union_record();
        for a in 0..data.attributes(record) {
            if !capture_attr_is_cascade_relevant(data, record, a) {
                continue;
            }
            if united
                && !builds.adopted.get(&v).is_some_and(|caps| {
                    caps.iter().any(|(c, _)| {
                        super::capture_builds::goes_by(
                            function,
                            *c,
                            &super::capture_builds::capture_name(data, function, record, a),
                        )
                    })
                })
            {
                continue;
            }
            // loft#2889 — an EXIT slot is always the record's: only the frame's release writes
            // it (`exit_handover`), and a slot nobody wrote is null.
            if data.attr_name(record, a).ends_with(crate::data::EXIT_SLOT) {
                continue;
            }
            // loft#2131, `@FR-L-CapOwn` — an OWNER slot is the record's when its capture is
            // witnessed: the build hands it the witness's store, so each store reaches one
            // record by IDENTITY and the slot never enters the one-store grouping below.  With
            // no witness nothing writes it, and it leaves the cascade.
            if let Some(cap) = super::capture_builds::owner_slot_capture(data, record, a) {
                let slot = data.attr(record, &cap);
                let c =
                    super::capture_builds::captured_local(data, function, builds, v, record, slot);
                // @C180 — a captured PARAMETER's owner slot is filled by the CALLER, where the
                // closure outlives the argument's owner (`capture_takeover`): the record's.
                if c != u16::MAX && function.is_argument(c) {
                    continue;
                }
                if c == u16::MAX || !owner_slot_takes(data, function, builds, record, c) {
                    never_adopted.push((record, a));
                }
                continue;
            }
            if record_adopts_capture(data, function, builds, record, a) {
                adopters
                    .entry(adopted_store_key(data, function, builds, v, record, a))
                    .or_default()
                    .push((v, record, a));
            } else {
                never_adopted.push((record, a));
            }
        }
    }
    if crate::keys::one_capture_slot() {
        for (&(root, _), group) in &mut adopters {
            // An OWNER slot beside the root's own capture takes the store whenever the record is
            // its owner (loft#2131), and is in no group: a view of the root only borrows.
            group.retain(|&(_, record, a)| {
                let takes = root < function.count()
                    && owner_slot_takes(data, function, builds, record, root);
                if takes {
                    never_adopted.push((record, a));
                }
                !takes
            });
            keep_one_slot(data, function, builds, root, group, &mut never_adopted);
        }
        adopters.retain(|_, group| !group.is_empty());
    }
    (adopters, never_adopted)
}

/// `@FR-L-CapOne` within ONE record — `q = o.i; fn() { q.a + o.k }` captures one store in two
/// slots.  They live and die with the record, so neither the arm nor the exit that tells two
/// RECORDS apart (`group_every_record_leaves`) says anything of them, and a release of each frees
/// the store twice.  One slot keeps it and the rest borrow.
///
/// The keeper's release runs the hooks of its own type, so it is the slot that holds the whole
/// value: `root`'s own capture, or the collection over its hidden backing (`v` over `__vdb_1`).
/// Where only views were captured, any of them keeps a store with no hooks; one WITH hooks has
/// no slot that runs them all, and the group is left as it is:
/// such a value is captured beside the views (`Function::viewed_values`).
fn keep_one_slot(
    data: &Data,
    function: &Function,
    builds: &CaptureBuilds,
    root: u16,
    group: &mut Vec<(u16, u32, usize)>,
    never_adopted: &mut Vec<(u32, usize)>,
) {
    if group.len() < 2 || root >= function.count() {
        return;
    }
    let whole = |&(local, record, a): &(u16, u32, usize)| {
        let c = super::capture_builds::captured_local(data, function, builds, local, record, a);
        c == root
            || (c != u16::MAX
                && match function.tp(c).base() {
                    Type::Reference(..) => false,
                    Type::Function(..) => true,
                    _ => function.tp(c).depend().contains(&root),
                })
    };
    let hooks = data.type_owns_droppable_anywhere(function.tp(root));
    let members = group.clone();
    group.retain(|m| {
        let mut same = members.iter().filter(|n| n.0 == m.0);
        let first = same.clone().next();
        let keeper = same
            .find(|n| whole(n))
            .or(if hooks { Some(m) } else { first });
        if keeper != Some(m) {
            never_adopted.push((m.1, m.2));
        }
        keeper == Some(m)
    });
}

/// loft#2281, `@FR-L-CapOne` — is WHICH record of `group` leaves the frame a fact of the RUN?
///
/// "Exactly one owns: the one that leaves" assumes the leaver is known here.  It is not where one
/// fn-ref local is bound to builds of two or more of the group's records and the return hands
/// that fn-ref out: `h = |…| e.a; if q { h = |…| e.a; } h` returns the first record on one run and
/// the second on the next, while the declared return names only the last build.  Every record
/// of such a group adopts, and the frame decides at run time which keeps the store
/// ([`per_run_capture_owners`]): a record left behind is detached from it before its release.
/// So too where the fn-ref leaves inside a closure that captured it (`fn() { h() }` returned,
/// [`leaving_captors`]): the captor holds whichever record the fn-ref held at its build.
pub(super) fn group_leaver_is_per_run(
    data: &Data,
    function: &Function,
    d_nr: u32,
    builds: &CaptureBuilds,
    group: &[(u16, u32, usize)],
) -> bool {
    // Records that cannot coexist each own on their own run already (`@FR-L-CapOne`).
    if group.len() < 2 || group_is_pairwise_exclusive(data, function, d_nr, builds, group) {
        return false;
    }
    let locals: Vec<u16> = group.iter().map(|(r, _, _)| *r).collect();
    // The return carries the fn-ref out: its declared type names a record of the group.
    let returned = data.def(d_nr).returned.deps_ref().is_some_and(|d| {
        d.entries()
            .any(|e| matches!(e, crate::data::DepEntry::CalleeFrame(w) if locals.contains(&w)))
    });
    if function.count() == 0 || !returned && crate::keys::captor_leaver_off() {
        return false;
    }
    let database = data.def_nr("OpDatabase");
    let mut bound: HashMap<u16, Vec<u16>> = HashMap::default();
    data.body(d_nr).code().walk(&mut |n| {
        if let Value::Set(h, rhs) = n.unspan()
            && let Value::Block(b) = rhs.unspan()
            && b.name == "fn_ref_with_closure"
        {
            for op in &b.operators {
                if let Value::Call(d, args) = op.unspan()
                    && *d == database
                    && let Some(Value::Var(r)) = args.first().map(Value::unspan)
                    && locals.contains(r)
                {
                    let rs = bound.entry(*h).or_default();
                    if !rs.contains(r) {
                        rs.push(*r);
                    }
                }
            }
        }
    });
    bound.iter().any(|(&h, rs)| {
        rs.len() > 1 && (returned || !leaving_captors(data, function, d_nr, h).is_empty())
    }) || !crate::keys::captor_leaver_off()
        && a_name_decides_the_leaver(data, function, d_nr, &locals)
}

/// Do the exits hand out two or more of `locals` between them, and does one of them name a fn
/// local that holds such a record on some runs only (`s2 = if p { s1 } else { outer }; s2`)?
/// Not for a build in a loop: its records coexist, and the capture's owner slot carries the store
/// from one to the next (`ClosureKeep::kept_captures`).
fn a_name_decides_the_leaver(data: &Data, function: &Function, d_nr: u32, locals: &[u16]) -> bool {
    let code = data.body(d_nr).code();
    let mut handed: Vec<u16> = returned_records_by_arm(data, function, d_nr).concat();
    handed.retain(|r| locals.contains(r));
    handed.sort_unstable();
    handed.dedup();
    if handed.len() < 2 || built_in_a_loop(data, code, locals) {
        return false;
    }
    let mut names = Vec::new();
    for leaf in returned_leaves(data, function, code, &mut Vec::new()) {
        collect_return_sources(leaf, data, &mut names);
    }
    names.iter().any(|&v| {
        v < function.count()
            && matches!(function.tp(v).base(), Type::Function(..))
            && !function.label(v).starts_with("__ret_")
            && captured_record(function, code, v).is_none()
            && possible_records(function, code, v)
                .iter()
                .any(|r| locals.contains(r))
    })
}

/// Does `code` build one of the closure records `records` inside a loop?
pub(super) fn built_in_a_loop(data: &Data, code: &Value, records: &[u16]) -> bool {
    let database = data.def_nr("OpDatabase");
    code.any_node(&mut |n| {
        matches!(n, Value::Loop(_))
            && n.any_node(&mut |m| {
                matches!(m, Value::Call(d, args) if *d == database
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(r))
                        if records.contains(r)))
            })
    })
}

/// `@FR-L-CapOne` — the closure records that captured fn-ref `h` and leave the frame, each with
/// the offset of the slot that holds `h`'s record (`OpSetDbRef(R, off, OpFnRefClosure(h))`).
fn leaving_captors(data: &Data, function: &Function, d_nr: u32, h: u16) -> Vec<(u16, i32)> {
    let set_dbref = data.def_nr("OpSetDbRef");
    let fn_closure = data.def_nr("OpFnRefClosure");
    let mut out: Vec<(u16, i32)> = Vec::new();
    data.body(d_nr).code().walk(&mut |n| {
        if let Value::Call(d, args) = n.unspan()
            && *d == set_dbref
            && let [into, at, held] = args.as_slice()
            && let (Value::Var(r), Value::Int(off)) = (into.unspan(), at.unspan())
            && let Value::Call(c, inner) = held.unspan()
            && *c == fn_closure
            && matches!(inner.first().map(Value::unspan), Some(Value::Var(f)) if *f == h)
            && super::capture_builds::is_record_local(function, *r)
            && !out.contains(&(*r, *off))
        {
            out.push((*r, *off));
        }
    });
    if !out.is_empty() {
        // The declared return names the last closure built for a fn-ref; an earlier bind may be
        // the one a run hands out (`g = fn() { f() }; if q { g = … } g`).
        let handed: Vec<u16> = returned_records_by_arm(data, function, d_nr)
            .into_iter()
            .flatten()
            .collect();
        out.retain(|&(r, _)| handed.contains(&r) || record_leaves_frame(data, function, d_nr, r));
    }
    out
}

/// `@FR-L-CapOne` — where record local `record` may be held at an exit that hands out the
/// fn-refs `rets`: in one of those, or in the slot of a closure that captured the fn-ref the
/// record was bound to and is handed out itself.  Each place is `(guards, slot)`: the slot counts
/// where every guard — the captor is one of `rets`, or in the slot of its own captor — holds.
/// A captor named by a fn-ref this exit does not hand out stays, and holds nothing for it.
pub(super) fn leaver_slots(
    data: &Data,
    function: &Function,
    d_nr: u32,
    record: u16,
    rets: &[u16],
) -> Vec<LeaverSlot> {
    // Every fn-ref local that may hold record `r`, a copy of one included.
    let code = data.body(d_nr).code();
    let names: Vec<(u16, Vec<u16>)> = (0..function.count())
        .filter(|&h| {
            matches!(function.tp(h).base(), Type::Function(..))
                && !function.label(h).starts_with("__ret_")
        })
        .map(|h| (h, possible_records(function, code, h)))
        .collect();
    let mut out = Vec::new();
    if !crate::keys::captor_leaver_off() {
        walk_captors((data, function, d_nr), rets, &names, record, &[], &mut out);
    }
    out
}

/// [`leaver_slots`] from record `r` outward: `path` is the captors met so far.
fn walk_captors(
    frame: (&Data, &Function, u32),
    rets: &[u16],
    named: &[(u16, Vec<u16>)],
    r: u16,
    path: &[(u16, i32)],
    out: &mut Vec<LeaverSlot>,
) {
    let (data, function, d_nr) = frame;
    let holders: Vec<u16> = named
        .iter()
        .filter(|(_, rs)| rs.contains(&r))
        .map(|(h, _)| *h)
        .collect();
    for &h in &holders {
        for (big, off) in leaving_captors(data, function, d_nr, h) {
            if big != r && path.iter().all(|&(p, _)| p != big) && path.len() < 8 {
                let mut next = path.to_vec();
                next.push((big, off));
                walk_captors(frame, rets, named, big, &next, out);
            }
        }
    }
    if path.is_empty() {
        return;
    }
    if holders.is_empty() {
        // Built as it is returned: no name holds it but the return.
        out.push(LeaverSlot {
            path: path.to_vec(),
            ret: None,
        });
    } else {
        let handed = rets.iter().copied().filter(|h| holders.contains(h));
        out.extend(handed.map(|h| LeaverSlot {
            path: path.to_vec(),
            ret: Some(h),
        }));
    }
}

/// One place [`leaver_slots`] found: the captors from the record outward, each with the slot that
/// holds the one before it, and the fn-ref the exit hands the outermost out by (`None` where it
/// is built as it is returned).
pub(super) struct LeaverSlot {
    pub(super) path: Vec<(u16, i32)>,
    pub(super) ret: Option<u16>,
}

/// loft#2281 — the records whose capture of local `v` the frame decides at run time
/// ([`group_leaver_is_per_run`]): `(record local, record type, attribute)` for each, or empty.
pub(super) fn per_run_capture_owners(
    data: &Data,
    function: &Function,
    d_nr: u32,
    builds: &CaptureBuilds,
    v: u16,
) -> Vec<(u16, u32, usize)> {
    let (adopters, _) = capture_store_adopters(data, function, builds);
    for group in adopters.values() {
        let holds = |&(local, record, a): &(u16, u32, usize)| {
            let c = super::capture_builds::captured_local(data, function, builds, local, record, a);
            c == v || super::capture_builds::may_take_backing(builds, local, c, v)
        };
        if group.iter().any(holds) && group_leaver_is_per_run(data, function, d_nr, builds, group) {
            return group.iter().copied().filter(holds).collect();
        }
    }
    // A record built in a loop gets a grouping key of its own (a pass may capture another
    // store), so a build before the loop and one inside it never share a group.  Where `v` is
    // assigned once, every record captured the one store, and the records are one group.
    let union: Vec<(u16, u32, usize)> = adopters
        .values()
        .flat_map(|g| g.iter().copied())
        .filter(|&(local, record, a)| {
            let c = super::capture_builds::captured_local(data, function, builds, local, record, a);
            c == v || super::capture_builds::may_take_backing(builds, local, c, v)
        })
        .collect();
    if union.len() > 1 && assigned_once(data.body(d_nr).code(), v) && {
        let mut sorted = union.clone();
        sorted.sort_unstable();
        group_leaver_is_per_run(data, function, d_nr, builds, &sorted)
    } {
        return union;
    }
    Vec::new()
}

/// Does the body assign local `v` exactly once?
fn assigned_once(body: &Value, v: u16) -> bool {
    let mut n = 0usize;
    body.walk(&mut |node| {
        if let Value::Set(x, _) = node.unspan()
            && *x == v
        {
            n += 1;
        }
    });
    n == 1
}

/// Which of one store's adopters KEEPS it — `@FR-L-CapOwn`'s "exactly one".
///
/// The record that LEAVES the frame, because the frame is gone by the time the question is
/// asked; where none leaves, the first, which is the single-record case unchanged.
fn adoption_owner_index(
    data: &Data,
    function: &Function,
    d_nr: u32,
    group: &[(u16, u32, usize)],
) -> usize {
    group
        .iter()
        .position(|(v, _, _)| record_leaves_frame(data, function, d_nr, *v))
        .unwrap_or(0)
}

/// The members of a store's group that KEEP it (`@FR-L-CapOwn`, `@FR-L-CapOne`): of the records
/// that leave with the value a return hands out, exactly one, whichever arm runs.
///
/// Where one record is that one in every arm it is the only owner ([`adoption_owner_index`]).
/// Where the arms hand out different records — one returns the lambda that captured the store,
/// the other a lambda that captured THAT closure — no single member is, and the smallest set
/// that has one in each arm owns.  A member of such a set that stays is stood down in the arm
/// ([`ArmLetsGo`]).  Where no set fits, the single owner stands and the arm it does not leave in
/// keeps the store: a leak, never a second release.
fn adoption_owners(
    data: &Data,
    function: &Function,
    d_nr: u32,
    group: &[(u16, u32, usize)],
    held: &[(u16, u16, bool)],
) -> Vec<usize> {
    let first = adoption_owner_index(data, function, d_nr, group);
    if !crate::keys::arm_capture_release() || held.is_empty() || group.len() > 8 {
        return vec![first];
    }
    // One bit per member, one mask per arm: the members that leave with it.
    let arms: Vec<u32> = returned_records_by_arm(data, function, d_nr)
        .into_iter()
        .map(|recs| {
            (0..group.len())
                .filter(|&i| {
                    recs.contains(&group[i].0)
                        || records_reaching(held, group[i].0)
                            .iter()
                            .any(|r| recs.contains(r))
                })
                .fold(0, |m, i| m | 1 << i)
        })
        .filter(|&m| m != 0)
        .collect();
    let fits = |set: u32| arms.iter().all(|m| (m & set).is_power_of_two());
    let split =
        |set: u32| -> Vec<usize> { (0..group.len()).filter(|i| set >> i & 1 == 1).collect() };
    if fits(1 << first) {
        return vec![first];
    }
    (1..1u32 << group.len())
        .filter(|&set| fits(set) && !split(set).iter().any(|&o| shared_owner_slot(group, o)))
        .min_by_key(|set| set.count_ones())
        .map_or_else(|| vec![first], split)
}

/// The closure records each value in return position may hand out, one entry per arm.
fn returned_records_by_arm(data: &Data, function: &Function, d_nr: u32) -> Vec<Vec<u16>> {
    let body = data.body(d_nr).code();
    let mut sources = Vec::new();
    let leaves = returned_leaves(data, function, body, &mut sources);
    leaves
        .into_iter()
        // The scope pass's return temp stands for the arms it was given, each read by itself.
        .filter(|leaf| {
            !matches!(leaf.unspan(), Value::Var(t)
                if *t < function.count() && function.label(*t).starts_with("__ret_"))
        })
        .map(|leaf| {
            let mut out = Vec::new();
            if let Value::FnRef(_, w, _) = leaf.unspan() {
                out.push(*w);
            } else {
                let mut from = Vec::new();
                collect_return_sources(leaf, data, &mut from);
                for v in from {
                    closure_records_of_source(data, function, v, &mut out);
                    out.extend(possible_records(function, body, v));
                }
            }
            out
        })
        .collect()
}

/// Does the slot named `attr` of the record `local` hold the store of `v`, by name or through
/// `v` as its backing?  A slot is looked up by its capture's name, and a pass's own copy of a
/// value bears the name of what it copies (`loop_captures::copy`): the build says which of the
/// two locals it took, and a record holding the copy holds nothing of the original.
fn slot_takes_store_of(
    data: &Data,
    function: &Function,
    builds: &CaptureBuilds,
    (local, record, a): (u16, u32, usize),
    v: u16,
) -> bool {
    let attr = super::capture_builds::capture_name(data, function, record, a);
    let named = super::capture_builds::captured_local(data, function, builds, local, record, a);
    let taken = builds.adopted.get(&local).and_then(|caps| {
        caps.iter().map(|(c, _)| *c).find(|&c| {
            c != named
                && function.is_skip_free(c)
                && super::capture_builds::goes_by(function, c, &attr)
        })
    });
    match taken {
        Some(copy) => copy == v,
        None => {
            named == v
                || super::capture_builds::may_take_backing(builds, local, named, v)
                || super::capture_builds::viewed_without_a_backing(function, builds, named, v)
        }
    }
}

/// The closure-record local whose cascade releases the store capture `v` names, if any.
///
/// `@FR-L-CapOwn` — the frame gives up its own release only because some record's cascade takes
/// it over, and this names that record.  [`capture_adoption_owns_free`] answers *whether* the
/// handover happened; this answers *to whom*, which is the fact a build that may not RUN needs:
/// the record local is null until its build executes, so it is the runtime witness for
/// "the cascade that replaces the frame's free will actually happen" (loft#1464).
///
/// Reads the same grouping the borrow-marking reads, so the record named here is the record
/// whose cascade still follows the capture.  Asking it any other way is how the two drift:
/// naming an adopter the marking made BORROW would decline the frame's free in favour of a
/// cascade that stops at that attribute.
pub(super) fn owning_record_locals(
    data: &Data,
    function: &Function,
    d_nr: u32,
    builds: &CaptureBuilds,
    v: u16,
) -> Vec<u16> {
    // Both spellings of "the record took this local's store", the pair `CaptureBuilds` carries:
    // a STRUCT capture names the local outright, a COLLECTION capture names a view whose
    // backing local is this one.
    let name = function.name(v).to_string();
    // A captured closure is held through the closure half of its fn-ref.
    let clos_half = (crate::keys::captured_fn_conditional_release()
        && matches!(function.tp(v).base(), Type::Function(..)))
    .then(|| format!("{name}__clos"));
    let (adopters, _) = capture_store_adopters(data, function, builds);
    let held = held_closures(data, function, data.body(d_nr).code(), builds, &adopters);
    for group in adopters.values() {
        // `@FR-L-CapOne` — every member owns where the records CANNOT COEXIST, the same condition
        // `mark_borrowed_captures` uses to leave them all owning.  The two must agree by
        // construction: a record the marking left owning while this side declined to name it
        // would have the frame free the store out from under that run's cascade.
        let owners: Vec<usize> = if group_is_pairwise_exclusive(data, function, d_nr, builds, group)
            || group_leaver_is_per_run(data, function, d_nr, builds, group)
            || (crate::keys::arm_capture_release()
                && group_every_record_leaves(data, function, d_nr, group))
        {
            (0..group.len()).collect()
        } else {
            let owners = adoption_owners(data, function, d_nr, group, &held);
            // loft#2764 — a group whose owner shares its type and slot owns nothing: every
            // member borrows and the frame releases the store itself.
            if shared_owner_slot(group, owners[0])
                && !group_every_record_leaves(data, function, d_nr, group)
            {
                continue;
            }
            owners
        };
        let mut locals = Vec::new();
        for owner in owners {
            let (local, record, a) = group[owner];
            let attr = super::capture_builds::capture_name(data, function, record, a);
            if clos_half.as_deref() == Some(attr.as_str())
                || slot_takes_store_of(data, function, builds, (local, record, a), v)
            {
                locals.push(local);
            }
        }
        if !locals.is_empty() {
            return locals;
        }
    }
    Vec::new()
}

/// `@FR-L-CapOwn` (loft#2764) — does another member of an adopting group share the owner's
/// record TYPE and capture slot?  Two closures written into one fn field share its union record
/// (`__closure_0u_…`), so their records are two instances of one type, and the borrow marker
/// ([`Data::mark_capture_borrowed`]) is the type's: demoting one demotes the owner as well.
/// Such a group cannot be split between an owner and borrowers; none of it can leave the frame
/// either, since a struct holding a capturing closure is not returned (#318).
pub(super) fn shared_owner_slot(group: &[(u16, u32, usize)], owner: usize) -> bool {
    if !crate::keys::shared_slot_frame_release() {
        return false;
    }
    let (_, record, a) = group[owner];
    group
        .iter()
        .enumerate()
        .any(|(i, &(_, r, b))| i != owner && r == record && b == a)
}

/// `@FR-L-CapOwn` (loft#2764) — does the frame keep its own release of `v`, because the records
/// that adopted it form a group no single member can own ([`shared_owner_slot`])?  Then every
/// member borrows, and the release the build would have taken over stays the frame's.
pub(super) fn shared_slot_keeps_frame_release(
    data: &Data,
    function: &Function,
    d_nr: u32,
    builds: &CaptureBuilds,
    v: u16,
) -> bool {
    let (adopters, _) = capture_store_adopters(data, function, builds);
    adopters.values().any(|group| {
        group.len() > 1
            && !group_is_pairwise_exclusive(data, function, d_nr, builds, group)
            && !group_every_record_leaves(data, function, d_nr, group)
            && !group_leaver_is_per_run(data, function, d_nr, builds, group)
            && shared_owner_slot(group, adoption_owner_index(data, function, d_nr, group))
            && group.iter().any(|&(local, record, a)| {
                slot_takes_store_of(data, function, builds, (local, record, a), v)
            })
    })
}

/// The STORE a record adopted for capture attribute `a`, as a grouping key.
///
/// `(L-CapOwn)` is about a store, and a capture's NAME is not one: `s = S{…}; k1 = |…| s.a;
/// s = S{…}; k2 = |…| s.a` gives the two records two different stores under one name, and
/// treating them as one made the second borrow what the first never held.  The build walk
/// counts assignments, so `(capture local, generation at the build)` identifies the store; a
/// record whose build this body does not contain — a relayed capture, a rebuilt loop slot —
/// gets a key of its own and is never grouped.
fn adopted_store_key(
    data: &Data,
    function: &Function,
    builds: &CaptureBuilds,
    record_local: u16,
    record: u32,
    a: usize,
) -> (u16, u32) {
    // "Groups with nothing" has to be unique per FIELD, not per record: keyed by the record
    // local alone, two captures of ONE record collided, read as one store with two adopters,
    // and the second was demoted to a borrow its cascade then skipped — a leaked store per
    // build.  Reached where a build names no capture the field's name resolves to: a yielded
    // lambda's record names the COPY it took (loft#1676), and a record rebuilt in a loop.
    let unique = (
        u16::MAX,
        (u32::from(record_local) << 16) | (a as u32 & 0xFFFF),
    );
    // loft#3736 — a copy the build took is a store no other record holds.
    if super::capture_builds::captured_a_copy(data, function, builds, record_local, record, a) {
        return unique;
    }
    let capture =
        super::capture_builds::captured_local(data, function, builds, record_local, record, a);
    // `@FR-L-CapOne` — a capture the loop re-assigns still names ONE store between two of its
    // assignments, on every pass: two records built there (`h.f`, `h.g` over `v`) coexist and
    // adopt it, so the build walk's generation groups them like any other pair.  The stores of
    // different passes stay apart because each record is one local across passes.
    if capture == u16::MAX
        || (builds.rebuilt_in_loop.contains(&capture) && !crate::keys::loop_capture_group())
    {
        return unique;
    }
    // Two captures over one ROOT (a view of it, a fn alias of it) adopted that root's store.
    if let Some(&root) = builds.adopted_root.get(&(record_local, capture)) {
        return root;
    }
    match builds
        .adopted
        .get(&record_local)
        .and_then(|pairs| pairs.iter().find(|(c, _)| *c == capture))
    {
        Some((_, generation)) => (capture, *generation),
        // No build for it in this body: key it uniquely so it groups with nothing.
        None => unique,
    }
}

/// Does the closure record held by local `v` LEAVE the frame that built it?
///
/// `@FR-L-CapOwn` — the record that outlives the frame is the one that must keep a store they
/// both adopted.  The fn-ref's own spelling of "this value carries that record" is a
/// `DepEntry::CalleeFrame` in the declared return type; a record written out through a `&fn(…)`
/// link leaves by the free's own reading ([`link_written_closure_records`]).
///
/// The declared type's note is the FALLBACK only: it is published once per lambda and
/// OVERWRITTEN, so wherever a function builds more than one it names the last one BUILT rather
/// than the one the return delivers.  `returned_closure_records` reads the values
/// in RETURN POSITION instead, and the note is asked only where that finds nothing — the
/// `return fn() { … }` written straight out, where the two agree.
pub(super) fn record_leaves_frame(data: &Data, function: &Function, d_nr: u32, v: u16) -> bool {
    record_leaves_frame_at(data, function, d_nr, v, 0)
}

/// [`record_leaves_frame`], `depth` records deep into the records that hold one another.
fn record_leaves_frame_at(data: &Data, function: &Function, d_nr: u32, v: u16, depth: u8) -> bool {
    record_store_leaves_frame(data, function, d_nr, v)
        || claimed_into_delivered(data, function, d_nr).contains(&v)
        // loft#1869, `@FR-L-CapOwn` — a record held by a captured fn-ref leaves with the record
        // that captured it.  The bound is a guard against a cycle, not a depth the language sets.
        || (depth < 8
            && records_holding(data, function, d_nr, v)
                .into_iter()
                .any(|w| w != v && record_leaves_frame_at(data, function, d_nr, w, depth + 1)))
}

/// loft#1869, `@FR-L-CapOwn` — is record local `v` held, through a captured fn-ref, by a record
/// that leaves the frame?  Then it leaves with it, and the frame's release of it is that
/// record's cascade.  The frame-side half of [`record_leaves_frame`]'s holding clause.
pub(super) fn record_held_by_a_leaving_record(
    data: &Data,
    function: &Function,
    d_nr: u32,
    v: u16,
) -> bool {
    records_holding(data, function, d_nr, v)
        .into_iter()
        .any(|w| w != v && record_leaves_frame_at(data, function, d_nr, w, 1))
}

/// `@FR-L-CapOwn` — does closure-record local `v` leave this frame, so that the frame owes it
/// no release: its own store delivered ([`record_store_leaves_frame`]), or held through a
/// captured fn-ref by a record that is ([`record_held_by_a_leaving_record`], loft#1869)?
/// The ONE answer the free emitter (`get_free_vars`) and its debug mirror (`check_ref_leaks`)
/// both ask; the mirror reading only the first half called the record a returned closure
/// holds a leak.  Gated on `v` being a closure record — `τ?` peeled, the same shape
/// (`@FR-N-Shape`) — so it says nothing about any other reference local.
pub(super) fn closure_record_leaves_frame(
    data: &Data,
    function: &Function,
    d_nr: u32,
    v: u16,
) -> bool {
    matches!(function.tp(v).base(), Type::Reference(r, _) if data.def(*r).label().starts_with("__closure_"))
        && (record_store_leaves_frame(data, function, d_nr, v)
            || record_held_by_a_leaving_record(data, function, d_nr, v))
}

/// loft#1869 — the closure-record locals whose build captured a fn-ref (`OpSetDbRef(w, _,
/// OpFnRefClosure(f))`) while that fn-ref held record local `v`.  Which record a fn-ref holds
/// is followed in program order through its binds, so a fn-ref rebound before the build
/// answers with the record it holds there (`@FR-O-Latest`).
fn records_holding(data: &Data, function: &Function, d_nr: u32, v: u16) -> Vec<u16> {
    // Every record a value can deliver: a build's, or any arm's of a branch — at most one arm
    // runs, and whichever did is the record the fn-ref holds.
    fn built(v: &Value, out: &mut Vec<u16>) {
        match v.unspan() {
            Value::FnRef(_, rec, _) if *rec != u16::MAX => out.push(*rec),
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last() {
                    built(last, out);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last() {
                    built(last, out);
                }
            }
            Value::If(_, then, other) => {
                built(then, out);
                built(other, out);
            }
            _ => {}
        }
    }
    let set_dbref = data.def_nr("OpSetDbRef");
    let fn_closure = data.def_nr("OpFnRefClosure");
    let mut latest: HashMap<u16, Vec<u16>> = HashMap::default();
    let mut out = Vec::new();
    data.body(d_nr).code().walk(&mut |n| match n.unspan() {
        Value::Set(f, rhs) if matches!(function.tp(*f).base(), Type::Function(..)) => {
            let held = match rhs.unspan() {
                Value::Var(g) => latest.get(g).cloned().unwrap_or_default(),
                other => {
                    let mut recs = Vec::new();
                    built(other, &mut recs);
                    recs
                }
            };
            if held.is_empty() {
                latest.remove(f);
            } else {
                latest.insert(*f, held);
            }
        }
        Value::Call(d, args) if *d == set_dbref => {
            if let (Some(Value::Var(w)), Some(Value::Call(c, inner))) = (
                args.first().map(Value::unspan),
                args.get(2).map(Value::unspan),
            ) && *c == fn_closure
                && let Some(Value::Var(f)) = inner.first().map(Value::unspan)
                && latest.get(f).is_some_and(|recs| recs.contains(&v))
                && !out.contains(w)
            {
                out.push(*w);
            }
        }
        _ => {}
    });
    out
}

/// The closure records CLAIMED into a struct the return delivers (loft#1867,
/// `@FR-L-CapOwn` with `@FR-L-Escape`): built into the caller's return buffer — a literal in
/// return position, or the local `ref_return` promoted into it — or into a returned local.
/// The claim is `record = OpChildRec(<field of the host>, _)`, which builds the record IN the
/// struct (`Stores::new_child_rec`), so its captures live there.  So such a record leaves
/// for the question of who owns what it captured ([`record_leaves_frame`]) and stays for
/// the question of who frees its own, now emptied, store
/// ([`record_store_leaves_frame`]).
pub(super) fn claimed_into_delivered(data: &Data, function: &Function, d_nr: u32) -> Vec<u16> {
    let body = data.body(d_nr).code();
    let mut sources: Vec<u16> = Vec::new();
    body.walk(&mut |n| {
        if let Value::Return(inner) = n.unspan() {
            collect_return_sources(inner, data, &mut sources);
        }
    });
    if let Some(tail) = last_non_free_result(std::slice::from_ref(body), data) {
        collect_return_sources(tail, data, &mut sources);
    }
    let mut out: Vec<u16> = Vec::new();
    let def = data.def(d_nr);
    let retbuf = def
        .hidden_return_buffer_attr()
        .map_or(u16::MAX, |a| function.var(def.attributes()[a].var_name()));
    body.walk(&mut |n| {
        if let Value::Set(w, value) = n.unspan()
            && let Value::Call(op, args) = value.unspan()
            && data.def(*op).name() == "OpChildRec"
            && let Some(host) = args.first()
            && let Some(base) = host.base_var()
            && (base == retbuf || sources.contains(&base) || function.is_argument(base))
            && !out.contains(w)
        {
            out.push(*w);
        }
    });
    // loft#2961 — a struct delivered under another name, in a tuple, inside another struct or
    // captured by a closure that is delivered takes its records along as one named by the return.
    if crate::keys::frame_host_borrows() {
        for b in field_host_builds(data, function, body) {
            if b.leaves && !out.contains(&b.record_local) {
                out.push(b.record_local);
            }
        }
    }
    out
}

/// loft#2885, loft#2961, `@FR-L-CapOwn` — the closure record TYPES built IN a fn field of a
/// local struct (`W = OpChildRec(OpGetField(h, …), …)`) that stays in this frame.  The record
/// ends with the struct: at the end of the block or the pass that made it, at the next write of
/// the field, or inside a callee that writes it.  Where the frame still names what the record
/// captured then ("whichever outlives the other"), the record borrows it; a local made in a
/// block inside the struct's life, or given another value during it, is the record's to
/// release.  A host that leaves is left out: its record leaves with it and takes the release
/// over.
///
/// `LOFT_NO_FRAME_HOST_BORROW=1` keeps the rule to the hosts the frame hands to a call.
pub(crate) fn handed_host_records(data: &Data, function: &Function, code: &Value) -> HashSet<u32> {
    let builds = field_host_builds(data, function, code);
    let record_of = |w: u16| match function.tp(w).base() {
        Type::Reference(r, _) => Some(*r),
        _ => None,
    };
    // One type may serve several closures of one text, and the answer is the type's: a closure
    // of it that is in no staying struct keeps the adoption for all of them.
    let made = built_records(data, function, code);
    let stays = |r: u32| {
        crate::keys::frame_host_borrows()
            && made.iter().filter(|&&w| record_of(w) == Some(r)).all(|&w| {
                builds
                    .iter()
                    .any(|b| b.record_local == w && !b.leaves && b.outlived)
            })
    };
    builds
        .iter()
        .filter(|b| !b.leaves)
        .filter_map(|b| record_of(b.record_local).filter(|&r| b.handed || stays(r)))
        .chain(
            super::mixed_names::frame_builds(data, function, code)
                .into_iter()
                .map(|(_, tp)| tp),
        )
        .collect()
}

/// `@FR-L-CapOwn` — the `(record local, capture)` pairs of the structs that stay in the frame whose
/// local still holds the captured value when the struct ends ("whichever outlives the other").
pub(super) fn outlives_its_host(
    data: &Data,
    function: &Function,
    code: &Value,
) -> HashSet<(u16, u16)> {
    let mut out = HashSet::default();
    if crate::keys::stayer_witness_off() {
        return out;
    }
    for b in field_host_builds(data, function, code) {
        if !b.leaves {
            out.extend(b.outlived_by.iter().map(|&c| (b.record_local, c)));
        }
    }
    out
}

/// `@FR-L-CapOwn` — the closure-record locals of the frame that `code` gives a value.  A literal
/// the parser reads twice leaves the record local of its first reading behind: no closure is ever
/// in it, so it says nothing about where the closures of its type live.
/// `LOFT_NO_BUILT_RECORDS_ONLY=1` counts it.
fn built_records(data: &Data, function: &Function, code: &Value) -> Vec<u16> {
    // Most frames hold no closure record, and nothing of theirs is worth a walk of the body.
    let record = |w: &u16| super::capture_builds::is_record_local(function, *w);
    if !(0..function.next_var()).any(|w| record(&w)) {
        return Vec::new();
    }
    let mut lives = Lifetimes::default();
    let ops = (data.def_nr("OpDatabase"), data.def_nr("OpSetDbRef"));
    lives.read(code, data, ops);
    (0..function.next_var())
        .filter(record)
        .filter(|w| lives.fills.contains_key(w) || crate::keys::built_records_only_off())
        .collect()
}

/// The closure-record locals [`built_records`] leaves out (`CaptureBuilds::never_built`).
pub(super) fn never_built_records(data: &Data, function: &Function, code: &Value) -> HashSet<u16> {
    let made = built_records(data, function, code);
    (0..function.next_var())
        .filter(|w| super::capture_builds::is_record_local(function, *w) && !made.contains(w))
        .collect()
}

/// `@FR-L-CapOwn` — `(record type, captured local)`: a closure in a struct that stays in this frame
/// reads the local beside a value of its own pass, and the frame names the local for as long as
/// the struct lives.  The record releases what its pass made and borrows this one.
pub(super) fn borrowed_beside_its_own(
    data: &Data,
    function: &Function,
    code: &Value,
    whole: &HashSet<u32>,
) -> Vec<(u32, u16)> {
    let mut out = Vec::new();
    if !crate::keys::frame_host_borrows() || !crate::keys::staying_borrows_beside_own() {
        return out;
    }
    let record_of = |w: u16| match function.tp(w).base() {
        Type::Reference(r, _) => Some(*r),
        _ => None,
    };
    let builds = field_host_builds(data, function, code);
    let made = built_records(data, function, code);
    for b in builds.iter().filter(|b| !b.leaves) {
        let Some(r) = record_of(b.record_local).filter(|r| !whole.contains(r)) else {
            continue;
        };
        for &c in &b.outlived_by {
            // The type's answer again: each closure of it is in a staying struct the local outlives.
            let borrows = matches!(
                function.tp(c).base(),
                Type::Vector(..) | Type::Reference(..) | Type::Enum(_, true, _)
            ) && !matches!(function.tp(c).base(), Type::Reference(cell, _)
                    if data.def(*cell).label().starts_with("__cell_"))
                && made.iter().filter(|&&w| record_of(w) == Some(r)).all(|&w| {
                    builds.iter().any(|o| {
                        o.record_local == w
                            && !o.leaves
                            && (o.outlived_by.contains(&c) || !o.captured.contains(&c))
                    })
                });
            if borrows {
                out.push((r, c));
            }
        }
    }
    out
}

/// One closure record built in a fn field of a local struct.
#[expect(
    clippy::struct_excessive_bools,
    reason = "six independent facts of one build, each read by its own caller"
)]
pub(crate) struct HandedBuild {
    /// The `___clos_N` local the build fills.
    pub(crate) record_local: u16,
    /// The struct the field is in.
    pub(crate) host: u16,
    /// Does the frame pass the host to a function?
    pub(crate) handed: bool,
    /// The field's place, `OpGetField(host, …)`, as the build reads it.
    pub(crate) field: Value,
    /// The field's record type, as `OpChildRec` names it.
    pub(crate) tp: u16,
    /// Does the host leave the frame — its answer, or an argument?
    pub(crate) leaves: bool,
    /// Does the frame name what the record captured for as long as the host lives
    /// ([`Lifetimes::outlive`])?
    pub(crate) outlived: bool,
    /// The locals the record captured, and those among them the frame names for that long.
    captured: Vec<u16>,
    outlived_by: Vec<u16>,
    /// Does a loop inside the host's life build the record?
    pub(crate) repeated: bool,
    /// …and the host with it, its old value going as a whole?
    pub(crate) rebuilt: bool,
    /// Is the record built in a loop, in a host that is stored nowhere else?
    pub(crate) each_pass: bool,
}

/// Where the frame gives its locals their values, read off the block structure: what a closure
/// record in a struct may borrow (`@FR-L-CapOwn`, "whichever of the two outlives the other").
#[derive(Default)]
pub(super) struct Lifetimes {
    at: u32,
    /// The blocks around the walk, outermost first, each with whether it is a loop's.
    path: Vec<(u32, bool)>,
    /// Each local's values: when, and in which blocks.
    fills: HashMap<u16, Vec<(u32, Vec<(u32, bool)>)>>,
    /// Each capture: the record, the captured local, when and in which blocks.
    captures: Vec<(u16, u16, u32, Vec<(u32, bool)>)>,
}

impl Lifetimes {
    pub(super) fn read(&mut self, n: &Value, data: &Data, ops: (u32, u32)) {
        let n = n.unspan();
        self.at += 1;
        let (database, set_ref) = ops;
        match n {
            Value::Set(v, rhs) if !matches!(rhs.unspan(), Value::Null) => self.fill(*v),
            Value::Call(d, args) if *d == database => {
                if let Some(Value::Var(v)) = args.first().map(Value::unspan) {
                    self.fill(*v);
                }
            }
            Value::Call(d, args) if *d == set_ref && args.len() > 2 => {
                if let Some(record) = args[0].base_var() {
                    let mut held = Vec::new();
                    carried_locals(&args[2], data, &mut |c| held.push(c));
                    for c in held {
                        self.captures.push((record, c, self.at, self.path.clone()));
                    }
                }
            }
            _ => {}
        }
        let looped = matches!(n, Value::Loop(_));
        let nested = looped || matches!(n, Value::Block(_));
        if nested {
            self.path.push((self.at, looped));
        }
        n.for_each_child(&mut |c| self.read(c, data, ops));
        if nested {
            self.path.pop();
        }
    }

    fn fill(&mut self, v: u16) {
        self.fills
            .entry(v)
            .or_default()
            .push((self.at, self.path.clone()));
    }

    fn built_in_a_loop(&self, record: u16) -> bool {
        self.captures
            .iter()
            .any(|(w, _, _, around)| *w == record && around.iter().any(|(_, looped)| *looped))
    }

    /// Is `record` built in a loop inside the life of its struct `host`, so that a pass builds
    /// it over what the pass before captured?
    fn rebuilt_in_a_loop(&self, record: u16, host: u16) -> bool {
        let Some((_, made)) = self.fills.get(&host).and_then(|f| f.first()) else {
            return false;
        };
        self.captures
            .iter()
            .filter(|(w, ..)| *w == record)
            .any(|(_, _, _, around)| {
                around.starts_with(made) && around[made.len()..].iter().any(|(_, looped)| *looped)
            })
    }

    /// Does every local `record` captured keep its value while one of `holders` lives?  The
    /// blocks that made it enclose the holders', and nothing gives it another value from the
    /// capture on — or anywhere in a loop inside the holders' block that captures it again.
    pub(super) fn outlive(&self, record: u16, holders: &[u16]) -> bool {
        self.outlived_by(record, holders).len() == self.captured(record).len()
    }

    /// The locals `record` captured.
    fn captured(&self, record: u16) -> Vec<u16> {
        let mut out: Vec<u16> = Vec::new();
        for (_, c, ..) in self.captures.iter().filter(|(w, ..)| *w == record) {
            if !out.contains(c) {
                out.push(*c);
            }
        }
        out
    }

    /// Those among them that do.
    fn outlived_by(&self, record: u16, holders: &[u16]) -> Vec<u16> {
        let mut life: Option<Vec<(u32, bool)>> = None;
        for (_, made) in holders.iter().filter_map(|h| self.fills.get(h)?.first()) {
            let same = life.as_ref().map_or(made.len(), |l| {
                l.iter().zip(made).take_while(|(a, b)| a == b).count()
            });
            life = Some(made[..same].to_vec());
        }
        let life = life.unwrap_or_default();
        let outlives = |at: &u32, c: u16, around: &[(u32, bool)]| {
            let Some(fills) = self.fills.get(&c) else {
                return true;
            };
            let encloses = fills
                .first()
                .is_some_and(|(_, made)| life.starts_with(made));
            encloses
                && !fills.iter().any(|(when, inside)| {
                    inside.starts_with(&life)
                        && (when > at
                            || inside
                                .iter()
                                .zip(around)
                                .skip(life.len())
                                .take_while(|(a, b)| a == b)
                                .any(|((_, looped), _)| *looped))
                })
        };
        self.captured(record)
            .into_iter()
            .filter(|&c| {
                self.captures
                    .iter()
                    .filter(|(w, held, ..)| *w == record && *held == c)
                    .all(|(_, _, at, around)| outlives(at, c, around))
            })
            .collect()
    }
}

/// loft#2885, loft#2889 — every closure record this frame builds IN a fn field of a struct,
/// with whether the frame passes the struct to a function and whether it leaves the frame
/// ([`handed_host_records`] keeps the handed hosts that stay).
#[expect(
    clippy::too_many_lines,
    reason = "one walk that gathers every fact, then one literal that reads them"
)]
pub(crate) fn field_host_builds(
    data: &Data,
    function: &Function,
    code: &Value,
) -> Vec<HandedBuild> {
    let child_rec = data.def_nr("OpChildRec");
    let get_field = data.def_nr("OpGetField");
    let create_stack = data.def_nr("OpCreateStack");
    let copy_record = data.def_nr("OpCopyRecord");
    let mut host_of: Vec<(u16, u16, Value, u16)> = Vec::new();
    let mut handed: HashSet<u16> = HashSet::default();
    // A struct literal nested in another is built in a temporary and copied into its field
    // (`OpCopyRecord({…; tmp}, o.h, _)`): the copy's record lives in `o`, so the temporary is
    // handed wherever `o` is.
    let mut copied_into: Vec<(u16, u16)> = Vec::new();
    // `(from, to)`: what `from` holds is reached through `to` as well.
    let mut reached: Vec<(u16, u16)> = Vec::new();
    let mut sources: Vec<u16> = Vec::new();
    let set_ref = data.def_nr("OpSetDbRef");
    code.walk(&mut |n| match n.unspan() {
        Value::Set(w, rhs) if function.label(*w).starts_with("___clos_") => {
            if let Value::Call(d, args) = rhs.unspan()
                && *d == child_rec
                && let Some(Value::Call(g, gargs)) = args.first().map(Value::unspan)
                && *g == get_field
                && let Some(h) = gargs.first().and_then(Value::base_var)
                && let Some(Value::Int(tp)) = args.get(1).map(Value::unspan)
            {
                host_of.push((*w, h, args[0].clone(), *tp as u16));
                reached.push((*w, h));
            }
        }
        Value::Set(to, rhs) | Value::TuplePut(to, _, rhs) => {
            if holds_a_store(function.tp(*to)) {
                carried_locals(rhs, data, &mut |from| reached.push((from, *to)));
            }
            // A view of a struct is that struct: what is written through it is in there.
            if let Value::Call(d, args) = rhs.unspan()
                && (*d == get_field || *d == create_stack)
                && matches!(
                    function.tp(*to).base(),
                    Type::Reference(..) | Type::RefVar(_)
                )
                && let Some(of) = args.first().and_then(Value::base_var)
            {
                reached.push((*to, of));
            }
        }
        Value::Call(d, args) if *d == set_ref && args.len() > 2 => {
            if let Some(record) = args[0].base_var() {
                carried_locals(&args[2], data, &mut |from| reached.push((from, record)));
            }
        }
        Value::Call(d, args) if *d == copy_record && args.len() > 1 => {
            let src = match args[0].unspan() {
                Value::Block(bl) => bl.operators.last().and_then(Value::base_var),
                other => other.base_var(),
            };
            if let (Some(src), Some(dst)) = (src, args[1].base_var()) {
                copied_into.push((src, dst));
            }
        }
        Value::Call(d, args) if !data.def(*d).is_operator() && !data.is_drop_function(*d) => {
            // The host itself, a `&` to it (`OpCreateStack(h)`) or a place inside it (`h.inner`):
            // each lets the callee reach the field.
            handed.extend(args.iter().filter_map(Value::base_var));
        }
        Value::Return(inner) => {
            carried_locals(inner, data, &mut |v| sources.push(v));
        }
        _ => {}
    });
    if host_of.is_empty() {
        return Vec::new();
    }
    if let Some(tail) = last_non_free_result(std::slice::from_ref(code), data) {
        carried_locals(tail, data, &mut |v| sources.push(v));
    }
    // A host copied into a struct the frame returns leaves with it, and so does one reached
    // through a name, a closure or a tuple that leaves; one copied into a handed struct is
    // handed.  Each is followed until nothing is added.
    let mut leaving: HashSet<u16> = sources.into_iter().collect();
    if crate::keys::frame_host_borrows() {
        reached.extend(&copied_into);
        follow_back(&reached, &mut leaving);
    } else {
        follow_back(&copied_into, &mut leaving);
    }
    let mut lives = Lifetimes::default();
    lives.read(code, data, (data.def_nr("OpDatabase"), set_ref));
    // The records a struct literal builds, the struct's old value going as a whole.
    let mut whole: HashSet<u16> = HashSet::default();
    code.walk(&mut |n| {
        if let Value::Block(bl) = n.unspan()
            && bl.name == "fn_ref_field_set"
        {
            whole.extend(bl.operators.iter().filter_map(|op| match op.unspan() {
                Value::Set(w, _) => Some(*w),
                _ => None,
            }));
        }
    });
    let mut held_in = copied_into.clone();
    held_in.extend(&reached);
    follow_back(&copied_into, &mut handed);
    // A copy a `return` makes leaves with the frame's answer: it is no place the struct stays in.
    let mut kept_in = reached;
    code.walk(&mut |n| {
        if let Value::Return(inner) = n.unspan() {
            inner.walk(&mut |m| {
                if let Value::Call(d, args) = m.unspan()
                    && *d == copy_record
                    && let [src, dst, ..] = args.as_slice()
                    && let (Some(src), Some(dst)) = (src.base_var(), dst.base_var())
                    && let Some(at) = kept_in.iter().position(|p| *p == (src, dst))
                {
                    kept_in.swap_remove(at);
                }
            });
        }
    });
    let owns_a_copy = |w: u16| {
        (lives.captured(w).iter()).any(|&c| super::capture_builds::copied_for_a_build(function, c))
    };
    host_of
        .into_iter()
        .map(|(w, h, field, tp)| HandedBuild {
            record_local: w,
            host: h,
            handed: handed.contains(&h),
            field,
            tp,
            leaves: function.is_argument(h) || leaving.contains(&h),
            // (A copy the build took is the record's own, wherever the frame made it.)
            outlived: lives.outlive(w, &follow_on(&held_in, h)) && !owns_a_copy(w),
            captured: lives.captured(w),
            outlived_by: {
                let mut by = lives.outlived_by(w, &follow_on(&held_in, h));
                by.retain(|&c| !super::capture_builds::copied_for_a_build(function, c));
                by
            },
            repeated: lives.rebuilt_in_a_loop(w, h),
            rebuilt: whole.contains(&w) && lives.rebuilt_in_a_loop(w, h),
            each_pass: lives.built_in_a_loop(w) && follow_on(&kept_in, h).len() == 1,
        })
        .collect()
}

/// Add to `found` every local whose value moves on, over the pairs `(from, to)`, into one that is
/// in it.
fn follow_back(pairs: &[(u16, u16)], found: &mut HashSet<u16>) {
    loop {
        let before = found.len();
        for (from, to) in pairs {
            if found.contains(to) {
                found.insert(*from);
            }
        }
        if found.len() == before {
            return;
        }
    }
}

/// loft#2961, `@FR-L-CapOwn` — the structs a loop builds on each pass that leave by a `return`
/// inside it, each with its closure records and the slots they captured into.  On a pass that
/// does not return, the struct ends and the loop reads the captures again, so the record lets go
/// of them first ([`super::Scopes::let_go_at_pass_end`]).
pub(super) fn pass_hosts(
    data: &Data,
    function: &Function,
    code: &Value,
) -> crate::fxhash::FxHashMap<u16, Vec<(u16, Value)>> {
    let mut out: crate::fxhash::FxHashMap<u16, Vec<(u16, Value)>> =
        crate::fxhash::FxHashMap::default();
    if !crate::keys::frame_host_borrows() {
        return out;
    }
    for b in field_host_builds(data, function, code) {
        if !b.leaves || !b.outlived || !b.each_pass || function.is_argument(b.host) {
            continue;
        }
        let set_ref = data.def_nr("OpSetDbRef");
        code.walk(&mut |n| {
            if let Value::Call(d, args) = n.unspan()
                && *d == set_ref
                && let [record, slot, _] = args.as_slice()
                && matches!(record.unspan(), Value::Var(w) if *w == b.record_local)
            {
                out.entry(b.host)
                    .or_default()
                    .push((b.record_local, slot.clone()));
            }
        });
    }
    out
}

/// `from` and every local that what it holds is reached through.
fn follow_on(pairs: &[(u16, u16)], from: u16) -> Vec<u16> {
    let mut found = vec![from];
    let mut at = 0;
    while let Some(&v) = found.get(at) {
        at += 1;
        for &(_, to) in pairs.iter().filter(|(f, _)| *f == v) {
            if !found.contains(&to) {
                found.push(to);
            }
        }
    }
    found
}

/// Can a local of type `tp` hold a store, or a tuple or a closure that reaches one?
fn holds_a_store(tp: &Type) -> bool {
    crate::data::is_dbref(tp.base()) || matches!(tp.base(), Type::Function(..) | Type::Tuple(_))
}

/// Name to `out` each local the value `v` may be, or be a part of: a local by its name, the
/// record of a closure, the base of a place, on every arm of a choice.
fn carried_locals(v: &Value, data: &Data, out: &mut dyn FnMut(u16)) {
    match v.unspan() {
        Value::Var(x) | Value::FnRef(_, x, _) | Value::TupleGet(x, _) => out(*x),
        Value::Return(inner) | Value::Drop(inner) => carried_locals(inner, data, out),
        Value::Block(b) => {
            if let Some(last) = last_non_free_result(&b.operators, data) {
                carried_locals(last, data, out);
            }
        }
        Value::Insert(ops) => {
            if let Some(last) = last_non_free_result(ops, data) {
                carried_locals(last, data, out);
            }
        }
        Value::If(_, then, other) => {
            carried_locals(then, data, out);
            carried_locals(other, data, out);
        }
        Value::Tuple(members) => {
            for m in members {
                carried_locals(m, data, out);
            }
        }
        Value::Call(d, args)
            if holds_a_store(data.def(*d).returned()) && data.def(*d).is_operator() =>
        {
            if let Some(place) = args.first() {
                carried_locals(place, data, out);
            }
        }
        // A user function answers a store of its own: one that hands a parameter holding a
        // closure back is refused (`copy-of-droppable`).  Every other value is no store.
        _ => {}
    }
}

/// `@FR-L-CapOwn` — the records among `records` (those whose build takes `v`'s release over)
/// that are LEFT BEHIND for `v`: each is built in a fn field of a struct that stays in this
/// frame, and that host's own release leads back to `v`'s.  The host IS `v`
/// (`h.f = fn(n) { n + h.x }`), or its release waits, in the same way, on a record built in a
/// store whose release does (two structs, each with a closure over the other).  The record's
/// cascade runs only when its host is released, so it never releases `v`: the frame keeps the
/// release, and the record lets go of its capture first (a record left behind never frees).
/// `LOFT_NO_HOSTED_CAPTURE_RELEASE=1` leaves them all in place, so the store leaks.
pub(super) fn left_behind_records(
    data: &Data,
    function: &Function,
    d_nr: u32,
    builds: &CaptureBuilds,
    v: u16,
    records: &[u16],
) -> Vec<u16> {
    if crate::env_once!(std::env::var_os("LOFT_NO_HOSTED_CAPTURE_RELEASE").is_some()) {
        return Vec::new();
    }
    let hosts = field_host_builds(data, function, data.body(d_nr).code());
    if hosts.is_empty() {
        return Vec::new();
    }
    let host_of = |r: u16| {
        hosts
            .iter()
            .find(|b| b.record_local == r && !b.leaves)
            .map(|b| b.host)
    };
    // Does the release of `host` wait, through records hosted in stores that stay, on `v`'s?
    let reaches = |host: u16| {
        let mut seen: HashSet<u16> = HashSet::default();
        let mut todo = vec![host];
        while let Some(h) = todo.pop() {
            if h == v {
                return true;
            }
            if !seen.insert(h) {
                continue;
            }
            todo.extend(
                owning_record_locals(data, function, d_nr, builds, h)
                    .into_iter()
                    .filter_map(host_of),
            );
        }
        false
    };
    records
        .iter()
        .copied()
        .filter(|&r| host_of(r).is_some_and(reaches))
        .collect()
}

/// Does the closure record held by local `v` itself leave the frame — the record's own STORE,
/// handed out as a fn-ref value through the return or a `&fn(…)` link?  The frame does not
/// free such a record.  A record whose contents were CLAIMED into a delivered struct does not
/// leave by this question: the frame frees its emptied store ([`claimed_into_delivered`]).
pub(super) fn record_store_leaves_frame(
    data: &Data,
    function: &Function,
    d_nr: u32,
    v: u16,
) -> bool {
    if function.is_argument(v) {
        return false;
    }
    let mut delivered = returned_closure_records(data, function, d_nr);
    // The second route out, the one this doc comment reserved a place for.  Both are
    // DELIVERY — the value leaves this frame and the caller holds it — so they union
    // rather than take turns: a function that both returns one closure and writes another
    // out through a link delivers both, and asking only the returns would free the one the
    // link handed over.
    delivered.extend(link_written_closure_records(data, function, d_nr));
    if !delivered.is_empty() {
        return delivered.contains(&v);
    }
    // Nothing in return position names a record — fall back to the declared type's note, which
    // is what a `return fn() { … }` written straight out publishes.
    data.def(d_nr).returned().depend().iter().any(|raw| {
        matches!(crate::data::DepEntry::decode(*raw), crate::data::DepEntry::CalleeFrame(w) if w == v)
    })
}

/// The closure records a function's RETURN can DELIVER, read off the values in return position.
///
/// `@FR-L-CapOwn` needs "which record outlives the frame", and the declared type's
/// `DepEntry::CalleeFrame` note cannot answer it: that note is published once per lambda and
/// OVERWRITTEN, so wherever a function builds more than one it names the last one BUILT rather
/// than the one the return hands out.  The values themselves do know — a fn-ref
/// local carries its record in its own type's deps, and a `return fn() { … }` written straight
/// out is a `FnRef` naming it — so this reads them instead.
///
/// Every arm counts: a branch may deliver either, and each of those records outlives the frame
/// on the path that returns it.
fn returned_closure_records(data: &Data, function: &Function, d_nr: u32) -> Vec<u16> {
    let mut out = Vec::new();
    let mut sources: Vec<u16> = Vec::new();
    let body = data.body(d_nr).code();
    let returns_fn = matches!(data.def(d_nr).returned().base(), Type::Function(..));
    if crate::env_once!(crate::keys::env_set("LOFT_NO_EXPLICIT_RETURN_DELIVERED")) {
        body.walk(&mut |n| {
            if let Value::Return(inner) = n.unspan() {
                inner.walk(&mut |m| {
                    if let Value::FnRef(_, w, _) = m.unspan()
                        && *w != u16::MAX
                        && !out.contains(w)
                    {
                        out.push(*w);
                    }
                });
            }
        });
    }
    for leaf in returned_leaves(data, function, body, &mut sources) {
        match leaf.unspan() {
            Value::FnRef(_, w, _) => {
                if !out.contains(w) {
                    out.push(*w);
                }
            }
            // A closure that captures nothing is its function's number: this return delivers no
            // record, which is an answer (`u16::MAX`, as an `FnRef` without one gives) and not
            // a reason to ask the declared type's note.
            Value::Int(_) if returns_fn && !out.contains(&u16::MAX) => out.push(u16::MAX),
            other => {
                sources.extend(mirror_read(function, other));
                collect_return_sources(other, data, &mut sources);
            }
        }
    }
    for v in sources {
        closure_records_of_source(data, function, v, &mut out);
        records_of_mirror(function, body, v, &mut out);
    }
    out
}

/// The values in RETURN POSITION of `body`, one per arm: what [`returned_closure_records`] reads
/// all together and [`returned_records_by_arm`] one by one.  `sources` takes the locals each
/// `return` names.
fn returned_leaves<'a>(
    data: &Data,
    function: &Function,
    body: &'a Value,
    sources: &mut Vec<u16>,
) -> Vec<&'a Value> {
    let mut leaves = Vec::new();
    // RETURN POSITION only: the body's tail, and the value of every `return`.  A `FnRef`
    // anywhere else is a closure this frame keeps — collecting those made the record a KEPT
    // lambda builds look delivered, which hands it a capture the escaping one owns.
    let mut delivered: Vec<&Value> = vec![body];
    body.walk(&mut |n| {
        if let Value::Return(inner) = n.unspan() {
            collect_return_sources(inner, data, sources);
            // `@FR-L-CapOwn` — only closures in the `return`'s RESULT position escape the frame
            // (a direct `return fn() { … }`, an `if`/`match` arm, or a block tail).  Walking the
            // entire `inner` subtree treated a synchronous callback argument in
            // `return run(fn(x) { … });` as escaping and leaked its captures on both backends.
            // `LOFT_NO_EXPLICIT_RETURN_DELIVERED=1` restores the full-subtree walk (`@catches`).
            if !crate::env_once!(crate::keys::env_set("LOFT_NO_EXPLICIT_RETURN_DELIVERED")) {
                delivered.push(inner);
            }
        }
    });
    // The scope pass hoists a tail it must free things after into a return temp
    // (`__ret_tail_N = <value>; …; return __ret_tail_N`).  The temp names no record of its
    // own: what the return delivers is the value it was given, read like any tail.
    let hoisted: Vec<u16> = sources
        .iter()
        .copied()
        .filter(|&t| t < function.count() && function.label(t).starts_with("__ret_"))
        .collect();
    if !hoisted.is_empty() {
        body.walk(&mut |n| {
            if let Value::Set(t, value) = n.unspan()
                && hoisted.contains(t)
            {
                delivered.push(value);
            }
        });
    }
    while let Some(v) = delivered.pop() {
        match v.unspan() {
            Value::Block(bl) => {
                if let Some(last) = last_non_free_result(&bl.operators, data) {
                    delivered.push(last);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = last_non_free_result(ops, data) {
                    delivered.push(last);
                }
            }
            Value::If(_, t, f) => {
                delivered.push(t);
                delivered.push(f);
            }
            Value::Return(inner) => delivered.push(inner),
            // A tuple in return position delivers each member: `(fn() { … }, 3)` hands the
            // caller the closure as a bare `fn() { … }` would, and its record leaves with it.
            // `LOFT_NO_TUPLE_FN_DELIVERY=1` (STORE_RECORDS.md § The checks) leaves them kept.
            Value::Tuple(members) if !super::returns::tuple_fn_delivery_off() => {
                delivered.extend(members.iter());
            }
            _ => leaves.push(v),
        }
    }
    leaves
}

/// The closure records a SOURCE VARIABLE stands for, appended to `out`.
///
/// Two spellings reach a record through a variable, and both count: a fn-ref LOCAL, whose
/// own type names the record it holds, and the record itself handed over directly.
///
/// One home because two deliveries ask it — [`returned_closure_records`] for a `return` and
/// [`link_written_closure_records`] for a write through a `&fn(…)` link — and a record the
/// two disagreed about would be freed by the frame on one route and kept on the other. That
/// is the `is_dbref` / `deps_mut` / `is_keyed` family's failure mode, and this list is
/// exactly the shape that drifts when it is written out twice.
pub(super) fn closure_records_of_source(
    data: &Data,
    function: &Function,
    v: u16,
    out: &mut Vec<u16>,
) {
    if v >= function.count() {
        return;
    }
    match function.tp(v) {
        // A fn-ref LOCAL: its own type names the record it holds.
        //
        // Read space-agnostically, which is what this position needs.  A fn-ref VARIABLE
        // holds a FRAME-space list when its value is a lambda built here, and it holds the
        // callee's DEF-space list verbatim when the value came from a call — a returned
        // fn-ref publishes its closure work var as a tagged `CalleeFrame` note, and
        // `call_dependencies` hands a `Type::Function` return back unchanged.  Asking
        // `frame_vars()` therefore trips the space assert on a list that is simply INERT
        // here: every entry of a def-space list names the CALLEE's attributes or the
        // CALLEE's frame, never a record of this function, so nothing it carries can pass
        // the caller's membership test (`85-closure-factory-discarded-free`).
        Type::Function(_, _, deps, ..) => {
            for w in deps.as_slice() {
                if !out.contains(w) {
                    out.push(*w);
                }
            }
        }
        // The record itself, delivered directly.
        Type::Reference(record, _)
            if data.def(*record).label().starts_with("__closure_") && !out.contains(&v) =>
        {
            out.push(v);
        }
        _ => {}
    }
}

/// `@FR-L-CapOwn` — the records the mirror `v` of a tuple's member, each mirror of the tuple `v`, or the
/// fn local `v` that was given one may hold, added to `out`.  Its type names none: what the tuple
/// was written with does.
fn records_of_mirror(function: &Function, body: &Value, v: u16, out: &mut Vec<u16>) {
    let names = if is_mirror(function, v) || names_a_member(function, v) {
        vec![v]
    } else {
        mirrors_of(function, v)
    };
    for m in names {
        for w in possible_records(function, body, m) {
            if !out.contains(&w) {
                out.push(w);
            }
        }
    }
}

/// Is the fn local `v` typed after a tuple that has mirrors (`g = t.0`), so that no closure record
/// stands in its type?
fn names_a_member(function: &Function, v: u16) -> bool {
    v < function.count()
        && matches!(function.tp(v).base(), Type::Function(_, _, deps, ..)
            if deps.as_slice().iter().any(|d| !mirrors_of(function, *d).is_empty()))
}

/// The closure records a function writes OUT through a `&fn(…)` LINK.
///
/// [`record_leaves_frame`]'s second source.  Without it the record the write handed to the
/// caller is freed at the callee's scope exit — `OpFreeRef(___clos_N)` directly after the
/// write — and the caller calls a closure over its own poison; silent without
/// `LOFT_POISON=1`, because a freed arena slot still reads back the bytes it held.
///
/// A write through a link IS a delivery, exactly as a `return` is: `@FR-B-Ref-Uniform` says a
/// `&τ` variable is used exactly like a τ variable, and the caller holds what the callee
/// wrote. So the reading is the one [`returned_closure_records`] already does — the records
/// the assigned value can YIELD, on every arm it may take — asked at each `Set` whose
/// destination is a `RefVar` over a function type.
///
/// Narrow on purpose. Only a `RefVar` destination counts: a plain `fn`-typed LOCAL
/// (`g = fn() { … }`) is a closure this frame keeps, and collecting those would hand a
/// kept lambda the capture an escaping one owns — the same trap `returned_closure_records`
/// documents for a `FnRef` outside return position.
pub(super) fn link_written_closure_records(
    data: &Data,
    function: &Function,
    d_nr: u32,
) -> Vec<u16> {
    let is_fn_link = |v: u16| matches!(function.tp(v), Type::RefVar(inner) if matches!(**inner, Type::Function(..)));
    // Almost no function has a `&fn(…)` at all, and this walks a whole body — so ask the
    // variable table first, which is a scan of the one thing already in hand.  The sweep that
    // calls this runs once per scope exit.
    if !(0..function.count()).any(is_fn_link) {
        return Vec::new();
    }
    let mut out: Vec<u16> = Vec::new();
    let mut superseded: Vec<u16> = Vec::new();
    // `@FR-L-CapOwn` — a function that releases what this parameter holds at each write to it hands
    // every one of them out: the later write is where the earlier one ends, never the frame too.
    let releases = |v: u16| {
        let def = data.def(d_nr);
        (0..def.attributes().len())
            .any(|i| def.releases_param(i) && function.var(def.attributes()[i].var_name()) == v)
    };
    let body = data.body(d_nr).code();
    body.walk(&mut |n| {
        if let Value::Set(v, value) = n.unspan()
            && is_fn_link(*v)
        {
            records_of_link_write(data, function, body, value, &mut out);
        }
        // A write DISPLACED by a later write to the same link, in the same straight line of
        // operators, never reaches the caller: the second write overwrites the slot before
        // the frame returns, so that record is this frame's to free after all. Only a
        // sibling supersedes — an `if`'s two arms are separate lists and BOTH deliver, on
        // the path that runs, which is the same reading `returned_closure_records` gives a
        // branching return.
        let ops: &[Value] = match n.unspan() {
            Value::Block(bl) => &bl.operators,
            Value::Insert(ops) => ops,
            _ => return,
        };
        let writes: Vec<(u16, &Value)> = ops
            .iter()
            .filter_map(|o| match o.unspan() {
                Value::Set(v, value) if is_fn_link(*v) && !releases(*v) => Some((*v, &**value)),
                _ => None,
            })
            .collect();
        for (idx, (dest, value)) in writes.iter().enumerate() {
            if writes[idx + 1..].iter().any(|(later, _)| later == dest) {
                records_of_link_write(data, function, body, value, &mut superseded);
            }
        }
    });
    out.retain(|r| !superseded.contains(r));
    out
}

/// The closure records ONE write through a `&fn(…)` link hands to the caller.
///
/// The value's own yield, on every arm it may take — a `FnRef` built in place, an `if` that
/// chooses between two, a block whose tail is one — plus the second stage for the records a
/// value only NAMES: `out = h`, where the record lives in the fn-ref local's type.
fn records_of_link_write(
    data: &Data,
    function: &Function,
    body: &Value,
    value: &Value,
    out: &mut Vec<u16>,
) {
    let mut sources: Vec<u16> = Vec::new();
    let mut delivered: Vec<&Value> = vec![value];
    while let Some(cur) = delivered.pop() {
        match cur.unspan() {
            Value::FnRef(_, w, _) => {
                if !out.contains(w) {
                    out.push(*w);
                }
            }
            Value::Block(bl) => {
                if let Some(last) = last_non_free_result(&bl.operators, data) {
                    delivered.push(last);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = last_non_free_result(ops, data) {
                    delivered.push(last);
                }
            }
            Value::If(_, t, f) => {
                delivered.push(t);
                delivered.push(f);
            }
            other => {
                sources.extend(mirror_read(function, other));
                collect_return_sources(other, data, &mut sources);
            }
        }
    }
    for v in sources {
        closure_records_of_source(data, function, v, out);
        records_of_mirror(function, body, v, out);
    }
}

/// Is capture attribute `a` of `record` one the record's death CASCADES through?
///
/// Only the two share markers are: the attribute holds a 12-byte DbRef for `free_named` to
/// follow. An inline-bytes capture — a `text` copy, empty deps — holds no reference, so there
/// is nothing to reclaim and nothing to suppress.
///
/// One home because two callers must agree exactly. `mark_borrowed_captures` uses it to decide
/// which captures get a verdict at all, and `capture_is_adopted` to decide whether a frame-exit
/// free may be suppressed; a capture the first skips must not be one the second adopts, or the
/// store is freed twice.
pub(super) fn capture_attr_is_cascade_relevant(data: &Data, record: u32, a: usize) -> bool {
    matches!(data.attr_type(record, a).base(), Type::Reference(_, deps) if !deps.is_empty())
}

/// loft#2131, loft#2132, `@FR-L-CapOwn` — does the build of `record` hand capture `c`'s
/// ownership to the record's OWNER slot (`Parser::add_capture_owner_slots`), per run?
///
/// Where the record would otherwise BORROW the capture slot and the frame has a holder that
/// names the store on the runs where `c` owns it: `c`'s owner witness (a local rebound before
/// the build), or the compiler's arm temps of the join `c` was bound from
/// ([`join_arm_holders`]).  At the build the holder that names the capture's store gives it to
/// the owner slot and is reset, so the frame and the record release it once between them,
/// whichever outlives the other, and a view the capture holds is released by neither.
///
/// A record that borrows for the struct it is built in ([`handed_host_records`]) takes nothing
/// here either: the frame outlives it and keeps each holder's release.  Nor does one over a local
/// the frame releases by its own name (loft#3239), or one that stays while another over the same
/// local may leave ([`stays_beside_a_leaver`]).
pub(super) fn owner_slot_takes(
    data: &Data,
    function: &Function,
    builds: &CaptureBuilds,
    record: u32,
    c: u16,
) -> bool {
    // @FR-O-Proxy asks free — a capture that owns what it holds keeps the frame's own release, and
    // one with a witness leaves that to the witness.
    let frees_itself = function.proxy_says_owned(c)
        && function.owner_witness(c).is_none()
        && function.join_owners(c).is_empty();
    if frees_itself
        || builds.handed_host.contains(&record) && crate::keys::handed_host_borrows()
        || builds.stays_beside_a_leaver.contains(&(record, c))
    {
        return false;
    }
    let a = super::capture_builds::local_slot(data, function, record, c, "");
    a != usize::MAX
        && super::capture_builds::local_slot(data, function, record, c, "__own") != usize::MAX
        && (function.owner_witness(c).is_some()
            || builds.branch_bound.contains(&c)
            || holds_a_copy_in_a_loop(function, builds, c)
            || !join_arm_holders(function, builds, c).is_empty())
        && !record_adopts_capture(data, function, builds, record, a)
}

/// `@FR-L-CapOwn` — the closure records left behind on every path, each with a captured local that
/// a record which may leave captured too: "a record left BEHIND never frees at all, so there the
/// frame's release is the store's only one".  The one that stays borrows the local, wherever it was
/// built, and the holder's store goes to the one that leaves, or ends with the frame on the runs
/// that build none.
///
/// Only a local given its value once, outside every loop: a store a later value displaces is ended
/// there, and the record that stays may still read it.
///
/// Only records that hold the local's store: a reader of a value struct has a copy of its own
/// (`@FR-L-CapScalar`), so it takes nothing over when it leaves.
///
/// `LOFT_NO_STAYING_CLOSURE_BORROW=1` gives the store to the first of them that is built.
pub(super) fn stays_beside_a_leaver(
    data: &Data,
    function: &Function,
    builds: &CaptureBuilds,
    d_nr: u32,
    code: &Value,
) -> HashSet<(u32, u16)> {
    let mut out = HashSet::default();
    if crate::env_once!(crate::keys::env_set("LOFT_NO_STAYING_CLOSURE_BORROW")) {
        return out;
    }
    let records: Vec<(u16, u32)> = (0..function.next_var())
        .filter(|&w| super::capture_builds::is_record_local(function, w))
        .filter_map(|w| match function.tp(w).base() {
            Type::Reference(r, _) => Some((w, *r)),
            _ => None,
        })
        .collect();
    if records.len() < 2 {
        return out;
    }
    let out_of_frame = carried_out(data, function, code);
    let leaves: Vec<bool> = records
        .iter()
        .map(|&(w, _)| out_of_frame.contains(&w) || record_leaves_frame(data, function, d_nr, w))
        .collect();
    if !leaves.contains(&true) || !leaves.contains(&false) {
        return out;
    }
    for c in 0..function.count() {
        if !function.is_captured(c) || function.is_argument(c) {
            continue;
        }
        let over = |r: u32| {
            let slot = super::capture_builds::local_slot(data, function, r, c, "");
            slot != usize::MAX
                && !data.inline_value_capture(&data.attr_type(r, slot))
                && !records
                    .iter()
                    .any(|&(w, of)| of == r && builds.records_built_in_loop.contains(&w))
        };
        let may_leave = |r: u32| {
            records
                .iter()
                .zip(&leaves)
                .any(|(&(_, of), &leaves)| of == r && leaves)
        };
        if !records.iter().any(|&(_, r)| over(r) && may_leave(r)) || !assigned_once(code, c) {
            continue;
        }
        out.extend(
            records
                .iter()
                .filter(|&&(_, r)| over(r) && !may_leave(r))
                .map(|&(_, r)| (r, c)),
        );
    }
    out
}

/// Where a value goes: into a local or a closure record of this frame, past the frame, or nowhere.
#[derive(Clone, Copy)]
enum Goes {
    Into(u16),
    Out,
    Nowhere,
}

/// `@FR-L-CapOwn` — the locals whose closure may leave the frame, on some path and under any name:
/// what no one of them can carry out stays.  A name bound to another, an arm of a branch and a
/// closure's captures are followed; a use that is not known to keep the closure here counts as
/// carrying it out.
fn carried_out(data: &Data, function: &Function, code: &Value) -> HashSet<u16> {
    let mut flows: Vec<(u16, Goes)> = Vec::new();
    closure_flows(data, code, Goes::Out, &mut flows);
    let mut out: HashSet<u16> = HashSet::default();
    loop {
        let before = out.len();
        for &(from, to) in &flows {
            let leaves = match to {
                Goes::Out => true,
                Goes::Into(v) => {
                    out.contains(&v)
                        || function.is_argument(v)
                        || matches!(function.tp(v).base(), Type::RefVar(_))
                }
                Goes::Nowhere => false,
            };
            if leaves {
                out.insert(from);
            }
        }
        if out.len() == before {
            return out;
        }
    }
}

/// Can a value of this type hold a closure?
fn may_hold_closure(tp: &Type) -> bool {
    !matches!(
        tp.base(),
        Type::Void
            | Type::Null
            | Type::Integer(..)
            | Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Text(_)
    )
}

/// The flows of [`carried_out`]: each local read in `n`, with where the value of `n` goes.
fn closure_flows(data: &Data, n: &Value, goes: Goes, flows: &mut Vec<(u16, Goes)>) {
    match n.unspan() {
        Value::Var(v) | Value::FnRef(_, v, _) | Value::TupleGet(v, _) => flows.push((*v, goes)),
        Value::Set(to, value) => closure_flows(data, value, Goes::Into(*to), flows),
        Value::Return(value) => closure_flows(data, value, Goes::Out, flows),
        Value::Drop(value) => closure_flows(data, value, Goes::Nowhere, flows),
        Value::If(test, t, f) => {
            closure_flows(data, test, Goes::Nowhere, flows);
            closure_flows(data, t, goes, flows);
            closure_flows(data, f, goes, flows);
        }
        Value::Block(bl) => closure_flows_in(data, &bl.operators, goes, flows),
        Value::Insert(ops) => closure_flows_in(data, ops, goes, flows),
        Value::Loop(bl) => closure_flows_in(data, &bl.operators, Goes::Nowhere, flows),
        Value::Call(d, args) => {
            let def = data.def(*d);
            let sets = data.op_sets();
            let into = |a: Option<&Value>| a.and_then(Value::base_var).map(Goes::Into);
            // Where the first operand goes, and where the others do.
            let (first, rest) = if sets.frees.contains(d) || sets.drop_functions.contains(d) {
                (Goes::Nowhere, Goes::Nowhere)
            } else if sets.projections.contains(d) {
                (goes, Goes::Nowhere)
            } else if def.name().starts_with("Op") {
                // An operator keeps an operand in the place it writes, or answers it.
                if sets.write_first_arg.contains(d) {
                    (Goes::Nowhere, into(args.first()).unwrap_or(Goes::Out))
                } else if matches!(def.returned().base(), Type::Void) {
                    let other = args.iter().skip(1).find_map(|a| into(Some(a)));
                    (
                        other.unwrap_or(Goes::Nowhere),
                        into(args.first()).unwrap_or(Goes::Out),
                    )
                } else if may_hold_closure(def.returned()) {
                    (goes, goes)
                } else {
                    (Goes::Nowhere, Goes::Nowhere)
                }
            } else if may_hold_closure(def.returned())
                || def
                    .attributes()
                    .iter()
                    .any(|a| matches!(a.typedef.base(), Type::RefVar(_)))
            {
                (Goes::Out, Goes::Out)
            } else {
                (Goes::Nowhere, Goes::Nowhere)
            };
            for (i, a) in args.iter().enumerate() {
                closure_flows(data, a, if i == 0 { first } else { rest }, flows);
            }
        }
        // What a closure's call answers may be a closure it captured.
        Value::CallRef(f, args) => {
            flows.push((*f, goes));
            for a in args {
                // The closure's own record is handed to its body, as any other argument.
                let own = matches!(a.unspan(), Value::Call(d, of)
                    if data.def(*d).name() == "OpFnRefClosure"
                        && matches!(of.first().map(Value::unspan), Some(Value::Var(g)) if g == f));
                closure_flows(data, a, if own { goes } else { Goes::Out }, flows);
            }
        }
        other => other.for_each_child(&mut |c| closure_flows(data, c, Goes::Out, flows)),
    }
}

/// [`closure_flows`] of statements, the last of which is the value.
fn closure_flows_in(data: &Data, ops: &[Value], goes: Goes, flows: &mut Vec<(u16, Goes)>) {
    let last = ops.len().saturating_sub(1);
    for (i, op) in ops.iter().enumerate() {
        closure_flows(
            data,
            op,
            if i == last { goes } else { Goes::Nowhere },
            flows,
        );
    }
}

/// loft#3125 — is `c`, captured by a build in a loop, bound from a place it copies (`x = v[0]!`)?
/// The copy is held by a `__lift_N` that `c`'s deps name, so `c` reads as a view of it, and the
/// temp is the holder that gives the store to the record and takes it back at a rebuild.
fn holds_a_copy_in_a_loop(function: &Function, builds: &CaptureBuilds, c: u16) -> bool {
    builds.rebuilt_in_loop.contains(&c)
        && matches!(function.tp(c).base(), Type::Reference(..))
        && function.tp(c).depend().iter().any(|&t| {
            // @FR-O-Proxy asks free — an owner's store is handed over, and its free with it.
            t < function.count()
                && function.label(t).starts_with("__lift_")
                && !function.is_skip_free(t)
                && function.tp(t).depend().is_empty()
        })
}

/// loft#2131 — the frame-owned compiler temps among the stores join-bound capture `c` may be
/// AT THE BUILD (`CaptureBuilds::join_arms_at_build`): a call's or a literal's arm owner.  A
/// local the author named is never one — the frame cannot reset it at the build.
pub(super) fn join_arm_holders(function: &Function, builds: &CaptureBuilds, c: u16) -> Vec<u16> {
    builds
        .join_arms_at_build
        .get(&c)
        .map_or_else(Vec::new, |arms| {
            arms.iter()
                .copied()
                .filter(|&h| {
                    h < function.count()
                        && h != c
                        && function.label(h).starts_with("__")
                        && !function.is_argument(h)
                        && function.tp(h).base().heap_def_nr().is_some()
                        && frame_owns_capture_store(function, h)
                })
                .collect()
        })
}

/// Does the frame release one of the stores join-bound capture `c` may be at the build — a temp
/// [`join_arm_holders`] names, or a name of the collection's own type: the BUFFER a call delivered
/// it in (`v = listed(n) ?? plain(0)`), the `_vec_N` a literal default is released by?  Neither is
/// a holder: it hands nothing to an owner slot, but its release stands (loft#3118).
fn frame_releases_a_join_arm(function: &Function, builds: &CaptureBuilds, c: u16) -> bool {
    !join_arm_holders(function, builds, c).is_empty()
        || builds.join_arms_at_build.get(&c).is_some_and(|arms| {
            arms.iter().any(|&h| {
                h < function.count()
                    && h != c
                    && ["__ref_", "_vec_"]
                        .iter()
                        .any(|p| function.label(h).starts_with(p))
                    && !function.is_argument(h)
                    && matches!(function.tp(h).base(), Type::Vector(..))
                    && frame_owns_capture_store(function, h)
            })
        })
}

/// `@FR-L-CapOwn` — the compiler temps capture `c` only VIEWS after a second bind through `!` or
/// `??`: the `__lift_N` that holds the copy of a place (`k = b.o!`, `lifts`), the buffer of a call
/// the place is read out of (`k = mk().o!`) and a `??` subject (`k = mk() ?? d`), which `c`'s deps
/// name.  The frame releases each at its end, under a record that leaves.
///
/// Not a temp whose value owns a droppable: its hook runs where the temp is released, and the
/// owner slot has only the capture's type to run hooks of.
pub(super) fn viewed_temp_holders(
    data: &Data,
    function: &Function,
    c: u16,
    lifts: &[u16],
) -> Vec<u16> {
    let label = |t: u16, of: &[&str]| of.iter().any(|p| function.label(t).starts_with(p));
    let frees = |t: u16| {
        !function.is_argument(t)
            && !function.is_skip_free(t)
            && function.tp(t).base().heap_def_nr().is_some()
            // @FR-O-Proxy asks free — an owner's store is handed over, and its free with it.
            && function.tp(t).depend().is_empty()
    };
    let lifted = lifts.iter().copied().filter(|&t| label(t, &["__lift_"]));
    let read =
        function.tp(c).depend().into_iter().filter(|&t| {
            t != c && t < function.count() && label(t, &["__ref_", "__ncc_"]) && frees(t)
        });
    lifted
        .chain(read)
        .filter(|&t| !data.type_owns_droppable_anywhere(function.tp(t)))
        .collect()
}

/// Does the build of `record` in this frame write nothing for local `o`, whose slot it has
/// (`loop_captures`, loft#3125)?
fn build_leaves_out(function: &Function, builds: &CaptureBuilds, record: u32, o: u16) -> bool {
    builds.adopted.iter().any(|(&w, held)| {
        matches!(function.tp(w).base(), Type::Reference(r, _) if *r == record)
            && held.iter().all(|&(c, _)| c != o)
    })
}

/// Does the closure record own the store behind capture `a` of `record`, as seen
/// from the defining frame `function`?  See [`mark_borrowed_captures`].
pub(super) fn record_adopts_capture(
    data: &Data,
    function: &Function,
    builds: &CaptureBuilds,
    record: u32,
    a: usize,
) -> bool {
    // loft#3803 — a copy made for the build has no other owner, whatever the local it copies holds.
    if !crate::keys::shared_owner_slots_off()
        && super::capture_builds::captures_only_copies(data, function, builds, record, a)
    {
        return true;
    }
    // loft#2885 — a record built in a fn field of a struct this frame hands to a call: the
    // callee may write the field again and release this record while the frame still names
    // what it captured, so the record does not outlive the capture's owner and borrows —
    // a `__cell_` the frame reads through as well.
    if builds.handed_host.contains(&record) && crate::keys::handed_host_borrows() {
        return false;
    }
    // A `__cell_<T>` boxes a mutated scalar or text capture specifically for this
    // closure, making the record its sole owner regardless of how the original
    // binding was reached — provided this frame actually declares that binding.
    // A nested lambda that relays a capture outward has no local binding of that
    // name and reads the handle from its enclosing closure record; adopting there
    // would free an outer cell when the enclosing lambda returns (loft#1236).
    // The binding is this frame's only where a statement of it ASSIGNS it: a write through the
    // capture inside the enclosing lambda, or one in a lambda nested in it, leaves a variable of
    // the name behind that names the enclosing record's cell (P17-D11, the relay below).
    if let Type::Reference(cell, _) = data.attr_type(record, a)
        && data.def(cell).label().starts_with("__cell_")
    {
        let bound = function.var_by_own_name(&super::capture_builds::capture_name(
            data, function, record, a,
        ));
        if bound != u16::MAX
            && (builds.assigned.contains(&bound)
                || crate::env_once!(std::env::var_os("LOFT_NO_RELAY_CAPTURE_BORROW").is_some()))
        {
            return true;
        }
        if bound != u16::MAX {
            return false;
        }
    }
    // loft#1610 — a record confined to one loop pass outlives nothing it captured, so the frame
    // keeps every release it HAS (`@FR-L-CapOwn`'s "whichever outlives the other").  Asked after
    // the `__cell_` arm above: a cell is minted for the closure, the frame has no release of it
    // to keep, and the record is its only owner wherever it lives.
    if builds.pass_confined.contains(&record) {
        return false;
    }
    let v = super::capture_builds::captured_local_of_type(data, function, builds, record, a);
    // An unresolvable name defaults to BORROW: an unfreed store is a leak the
    // store checker reports, while an extra free silently corrupts a caller.
    // A parameter never enters the scope-exit sweep at all (`variables()`:
    // "never return function arguments"), so it has no free to hand over.
    if v == u16::MAX || function.is_argument(v) {
        return false;
    }
    // loft#3007, `@FR-L-CapOne` — a place in values this record captures by name as well: their
    // slots own the stores, whichever of them the place is in.
    if crate::keys::viewed_value_capture() {
        let mut values = Vec::new();
        function.viewed_values(v, &|t| data.type_owns_droppable_anywhere(t), &mut values);
        if !values.is_empty()
            && values.iter().all(|&o| {
                super::capture_builds::local_slot(data, function, record, o, "") != usize::MAX
            })
            && !values
                .iter()
                .any(|&o| build_leaves_out(function, builds, record, o))
        {
            return false;
        }
    }
    // loft#2929 — a closure a branch may have chosen for another record as well: this one never
    // leaves, so the frame, or the one record that leaves, releases it (`borrow_branch_shared`).
    if builds.branch_shared.contains(&(record, v)) {
        return false;
    }
    // loft#3254 — nor does one that stays while another over the same local may leave: that one
    // releases it, or the frame on a run that built none ([`stays_beside_a_leaver`]).
    if builds.stays_beside_a_leaver.contains(&(record, v)) {
        return false;
    }
    // A self-reading comprehension / `map` / `filter` snapshots its destination into a
    // block-scoped `_build_src_N` and redirects `OpSetDbRef(___clos_N, _, v)` onto that
    // snapshot (`snapshot_read_destination`).  The comprehension block owns and frees
    // `_build_src_N`'s store at block exit while `v` receives the newly built store, so
    // `record` neither holds `v`'s store nor owns `_build_src_N`'s.
    let redirected_to_snapshot = (0..function.next_var()).any(|rv| {
        super::capture_builds::is_record_local(function, rv)
            && matches!(function.tp(rv).base(), Type::Reference(r, _) if *r == record)
            && builds.adopted.get(&rv).is_some_and(|caps| {
                caps.iter().all(|(c, _)| *c != v)
                    && caps
                        .iter()
                        .any(|(c, _)| super::capture_builds::is_build_snapshot(function, *c))
            })
    });
    if redirected_to_snapshot {
        return false;
    }
    // loft#2504 — the same RELAY as the `__cell_` arm above, for a capture of any kind: a
    // lambda nested in a lambda reads the capture out of its own closure record
    // (`OpGetDbRef(__closure, off)`), a store that belongs further out.  The enclosing lambda
    // can still carry a variable of the name — a write through the capture (`ok[0] = …`)
    // resolves the name and leaves the variable behind — but no statement of this frame
    // assigns it, so it is no binding of this frame and its empty dep list says nothing.  Read
    // as owned, the record adopted the store and the enclosing lambda's end freed it under the
    // record that holds it.  `LOFT_NO_RELAY_CAPTURE_BORROW=1` reads the variable instead.
    if !builds.assigned.contains(&v)
        && !crate::env_once!(std::env::var_os("LOFT_NO_RELAY_CAPTURE_BORROW").is_some())
    {
        return false;
    }
    // loft#2131 — a WITNESSED capture with an owner slot.  Its empty dep list says nothing: the
    // witness is there because what the local holds changes from run to run.  The capture slot
    // is the record's only where the build named a FRAME-OWNED backing (`x = b.inner`, `b` a
    // local here), which the frame hands over as it does for any capture; everything else the
    // record owns arrives through the owner slot (`owner_slot_takes`).
    if function.owner_witness(v).is_some()
        && !function.taken_at_build(record, v)
        && data.attr(record, &format!("{}__own", data.attr_name(record, a))) != usize::MAX
    {
        return builds
            .backing
            .get(&v)
            .is_some_and(|&b| !function.is_argument(b) && frame_owns_capture_store(function, b));
    }
    // A struct reference with deps is a VIEW into another binding's store (an element, a
    // field), and one the loop binds again names a different place each pass: the frame keeps
    // the backing's release (`backs_an_adopted_capture` declines a capture rebound in a loop),
    // so the record borrows it — adopted, its cascade freed the walked vector a second time.
    // @FR-O-Proxy asks copy — view or owner: a view only withholds the record's free, and an
    // owner falls through to `frame_owns_capture_store`, which asks the free question.  Not
    // `proxy_says_owned`: a captured local the loop rebinds from a literal is `skip_free` (its
    // stores are released by identity) and owned, and its record must still adopt it.
    // A copy its `__lift_N` holds arrives through the owner slot instead (`owner_slot_takes`).
    if crate::keys::captured_view_borrows()
        && (builds.rebound_in_loop.contains(&v) || holds_a_copy_in_a_loop(function, builds, v))
        && matches!(function.tp(v).base(), Type::Reference(..))
        && !function.tp(v).depend().is_empty()
    {
        return false;
    }
    // Match `get_free_vars`' `owns` test so the two stay aligned: empty deps means
    // owned, and a keyed collection's self-dep is an ownership marker rather than a
    // borrow — checked on the local the capture names and then on whatever backs it.
    frame_owns_capture_store(function, v)
}

/// Does the defining frame own the store behind local `v` — directly, or through the
/// backing local a collection VIEW depends on?  See [`mark_borrowed_captures`].
///
/// A struct local owns its store outright (`s: ref(726) OWNS`, empty deps) and the plain
/// `dep.is_empty()` test saw that.  A vector local does not: `v = [7,2,3]` compiles to a
/// VIEW whose deps name a separate `__vdb_N` local — `v: vec<int> deps=[__vdb_1(2)]`
/// beside `__vdb_1: ref(467) OWNS` — and the frame frees the BACKING local at scope exit.
/// Reading only `v`'s own deps therefore answered "borrow" for a store this frame really
/// does own and really does free, so the record declined the handover and the escaped
/// closure read a released store.
///
/// Ownership is what is being followed, not merely a dep edge: the walk stops at an
/// ARGUMENT, whose store belongs to the caller and outlives this frame, so a capture that
/// projects into a parameter stays the BORROW that #682 made it. The bound is a guard
/// against a cyclic dep chain, not a depth the language imposes.
fn frame_owns_capture_store(function: &Function, start: u16) -> bool {
    // @FR-O-Proxy asks free — the answer decides whether the frame's scope-exit free stands
    // or the capture record's cascade takes it over, so a free follows either way and this is
    // the free question asked about the BACKING local rather than the binding.
    let mut v = start;
    for _ in 0..8 {
        // loft#1721 — a `??` temp may deliver its default arm's store instead: owned only
        // when that store is the frame's too.
        if function
            .join_owners(v)
            .iter()
            .any(|&o| o == v || function.is_argument(o) || !frame_owns_capture_store(function, o))
        {
            return false;
        }
        let tp = function.tp(v);
        let dep = tp.depend();
        if dep.is_empty() {
            return true;
        }
        // A keyed collection's self-dep is an ownership marker, not a borrow.
        if dep.len() == 1 && dep[0] == v && crate::parser::vectors::is_keyed(tp) {
            return true;
        }
        // loft#1721 — more than one dep is a JOIN: the value is whichever arm ran (`f() ??
        // []`, a value branch), so the frame owns its store when it owns EVERY arm's.  Which
        // one the capture ends up holding is a per-run fact, settled at the release
        // (`join_capture_witness`).
        if dep.len() > 1 {
            return dep.iter().all(|&d| {
                d != v && !function.is_argument(d) && frame_owns_capture_store(function, d)
            });
        }
        // A self-dep that is not the keyed marker names no backing store to follow.
        if dep[0] == v {
            return false;
        }
        // The caller owns a parameter's store and outlives this frame: no free to hand over.
        if function.is_argument(dep[0]) {
            return false;
        }
        v = dep[0];
    }
    false
}

/// Is local `c` assigned anywhere in `code` from a call handed a hidden buffer
/// (`c = f(…, __ref_N)`)?
fn assigned_from_call_buffer(code: &Value, function: &Function, c: u16) -> bool {
    let mut hit = false;
    code.walk(&mut |n: &Value| {
        if let Value::Set(v, rhs) = n.unspan()
            && *v == c
            && super::backings::call_buffer_of(rhs, function).is_some()
        {
            hit = true;
        }
    });
    hit
}
