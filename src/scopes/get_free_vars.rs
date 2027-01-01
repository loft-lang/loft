// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! WHICH variables a scope exit frees: `get_free_vars` picks each local's release — plain,
//! identity-guarded or skipped — from the facts the scan gathered.

use super::backings::member_backing;
use super::capture_adoption::{
    closure_record_leaves_frame, closure_records_of_source, leaver_slots, left_behind_records,
    link_written_closure_records, owning_record_locals, per_run_capture_owners,
};
use super::capture_builds::{
    adoption_build_is_conditional, capture_adoption_owns_free, capture_store,
    escaping_record_holds, escaping_record_holds_buffer, free_unless_leaver_holds,
    free_unless_record_built, join_capture_witness, reassigned_join_capture_slot,
    rebound_capture_slots, record_lets_go,
};
use super::drops::{delivered_elsewhere, emptied_backing};
use super::free_vars::Delivered;
use super::tuple_members::{MemberFacts, tuple_owned_elem_frees};
use super::witness::release_witness;
use super::{Scopes, call};
use crate::data::{Data, Type, Value, v_if, v_set};
use crate::fxhash::FxHashSet as HashSet;
use crate::variables::Function;

/// Does local `v` own its text — a `String` of its own that a bind COPIED the bytes into?
///
/// Then a dep it carries names where the bytes came FROM (`s = r.name` reads `text["r"]`), not a
/// store it still views, so it keeps nothing alive.  A never-free text (`skip_free`, the `??`
/// temp whose present-path value is a view of its subject) is the one text local that does view.
/// @FR-F-Call — the store the bytes were copied out of is this frame's to free: read as the tail
/// value's backing, a block's record (`{ r = R { … }; s = r.name; s }`) was held past its scope
/// with nothing left to free it, one store per evaluation on both backends.
fn owns_text_copy(function: &Function, v: u16) -> bool {
    matches!(function.tp(v).base(), Type::Text(_)) && !function.is_skip_free(v)
}

/// The members of a TUPLE local whose values live in a backing registered in an OUTER scope,
/// as `(member index, backing)`: a vector member's `__vdb_N`, or the `__ref_N` a whole-tuple
/// bind copied a record member into (loft#1361).  Both are minted at the function's head so the
/// store is reused, so a tuple in a block or a loop body released them after the block had moved
/// on (loft#1588) — the tuple twin of [`super::backings::outer_collection_backing`].  Only a local the program
/// declared, never an argument backing, and a member whose ONE dep is that backing.
fn outer_tuple_backings(
    function: &Function,
    v: u16,
    exited: &std::collections::HashSet<u16>,
) -> Vec<(u16, u16)> {
    let Type::Tuple(elems) = function.tp(v).base() else {
        return Vec::new();
    };
    if function.is_compiler_generated(v) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (idx, e) in elems.iter().enumerate() {
        if let Some(b) = member_backing(function, e)
            && !exited.contains(&b)
            && !function.is_argument(b)
        {
            out.push((idx as u16, b));
        }
    }
    out
}

/// @PLN94 TEST-ONLY: the var name whose scope-exit free `get_free_vars` drops (injecting a genuine
/// leak, the store records' true-positive gate, `tests/ownership_oracle.rs`), or `None`. Cached — ONE env read per process, so the
/// production (unset) path pays nothing per-free. Never set outside tests.
fn inject_drop_free() -> Option<&'static str> {
    use std::sync::OnceLock;
    static V: OnceLock<Option<String>> = OnceLock::new();
    V.get_or_init(|| std::env::var("LOFT_OWN_INJECT_DROP_FREE").ok())
        .as_deref()
}

/// @PLN94 TEST-ONLY: the BORROWED var name whose scope-exit free `get_free_vars` is forced to emit
/// (injecting a genuine OVER-free — an unconditional `OpFreeRef` of a dep-carrying view), the
/// store records' re-free true-positive gate, or `None`. Cached like
/// [`inject_drop_free`]; the production (unset) path pays nothing. Never set outside tests.
fn inject_free_borrowed() -> Option<&'static str> {
    use std::sync::OnceLock;
    static V: OnceLock<Option<String>> = OnceLock::new();
    V.get_or_init(|| std::env::var("LOFT_OWN_INJECT_FREE_BORROWED").ok())
        .as_deref()
}

/// @FR-O-Override TEST-ONLY: the NEVER-FREE var name for which `get_free_vars` emits a
/// witness-guarded free against ITSELF — `OpFreeRefIfDistinct(v, v)`, a run-time no-op (one store on
/// both sides) that the IR nevertheless NAMES as a free of a never-free binding — and the work
/// reference beside it is then freed only where it is not `v`'s, so its store leaks, which the
/// store records must report.  Their true-positive gate; cached like [`inject_drop_free`];
/// never set outside tests.
fn inject_free_skipfree() -> Option<&'static str> {
    use std::sync::OnceLock;
    static V: OnceLock<Option<String>> = OnceLock::new();
    V.get_or_init(|| std::env::var("LOFT_OWN_INJECT_FREE_SKIPFREE").ok())
        .as_deref()
}

impl Scopes<'_> {
    /// Has @FR-O-Oracle DERIVED an owner fact for `v`, rather than defaulted to one?
    ///
    /// Answers what `owns_freeable_store` cannot determine from `deps` alone:
    /// `Own::Owned` with `OwnEvidence::Derived` or `Minted` is a positive answer,
    /// while `Fallback` (nothing to read) and `Own::Unknown` (inconclusive) are
    /// not.  Parameters answer `Borrowed` of themselves and are excluded by the
    /// carve-out above.
    fn oracle_derived_owner(
        &self,
        function: &crate::variables::Function,
        data: &Data,
        v: u16,
    ) -> bool {
        if usize::from(v) >= function.count() as usize {
            return true; // not a binding this can ask about — keep the existing answer
        }
        let defs = crate::use_analysis::function_defs(data, self.d_nr);
        let (own, evidence) =
            crate::use_analysis::ownership_evidence_with(data, self.d_nr, v, &defs);
        // The plan's refusal set, and NOT a wider one: *a free whose licence is proxy-only,
        // with no oracle agreement*.  So the refusal is `Fallback` (nothing to read) and
        // `Own::Unknown` (read, could not conclude) — the two the census calls `proxy-alone`
        // and `no-answer`.
        //
        // ⚠ An oracle DISAGREEMENT (`Borrowed`/`Join`) is deliberately NOT refused, and
        // getting that wrong is measured: refusing it too made the rung reject 9349 frees
        // instead of ~1600, and shrinking the proxy-only set by 77 % then moved the deny cost
        // by nothing at all, because the disagreements were carrying it.  Those are mostly
        // ownership-TRANSITION frees reading the `owned_refs` memo (@FR-O-Latest), a fact this
        // question cannot see — the census's own doc says so — so calling them unlicensed is
        // this predicate exceeding what it knows.
        !matches!(own, crate::use_analysis::Own::Unknown)
            && !matches!(evidence, crate::use_analysis::OwnEvidence::Fallback)
    }

    /// `@FR-H-FreeTwice` — a store two names hold is freed once.  A tuple member's release
    /// DISARMS the work-refs that claim it (its call's buffer, a literal member's `__kvb_N`
    /// accumulator: `tuple_owned_elem_frees` sets them to the sentinel), so a claimant's own
    /// scope-end free is only sound AFTER the tuple's.  The scope's variable list is in
    /// registration order, which put an accumulator ahead of its tuple wherever the tuple was
    /// registered later — `t: (hash<H[k]>, integer) = ([…], 3); (t.0["b"] ?? H {…}).n` freed
    /// the hash through `__kvb_1` and again through `t.0`.  A claimant that comes before one
    /// of its tuples moves to just after the last of them; every other variable keeps its turn
    /// (`@FR-H-Drop`: a scope releases its owners in reverse declaration order).
    fn claimants_after_their_tuples(&self, vars: Vec<u16>) -> Vec<u16> {
        // `LOFT_NO_CLAIMANT_ORDER=1` (STORE_RECORDS.md § The checks): registration order — the
        // claimant may be released ahead of the tuple that disarms it.
        if crate::env_once!(std::env::var_os("LOFT_NO_CLAIMANT_ORDER").is_some()) {
            return vars;
        }
        // Each claimant's tuples among `vars`: the claimant may not be released before any.
        let mut claims: std::collections::HashMap<u16, Vec<u16>> =
            std::collections::HashMap::default();
        for t in &vars {
            if let Some(m) = self.tuple_call_mint.get(t) {
                for w in m.values().flatten() {
                    claims.entry(*w).or_default().push(*t);
                }
            }
        }
        for ((t, _), ws) in &self.tuple_claimants {
            if vars.contains(t) {
                for w in ws {
                    claims.entry(*w).or_default().push(*t);
                }
            }
        }
        // Only a claimant that comes BEFORE one of its tuples moves, to just after the last of
        // them; every other variable keeps its turn (`@FR-H-Drop`: reverse declaration order).
        let pos = |v: u16| vars.iter().position(|x| *x == v);
        let mut moved: std::collections::HashMap<u16, Vec<u16>> =
            std::collections::HashMap::default();
        for (w, ts) in &claims {
            let (Some(at), Some(last)) = (pos(*w), ts.iter().filter_map(|t| pos(*t)).max()) else {
                continue;
            };
            if at < last {
                moved.entry(vars[last]).or_default().push(*w);
            }
        }
        if moved.is_empty() {
            return vars;
        }
        let deferred: std::collections::HashSet<u16> = moved.values().flatten().copied().collect();
        let mut out = Vec::with_capacity(vars.len());
        for v in &vars {
            if deferred.contains(v) {
                continue;
            }
            out.push(*v);
            if let Some(ws) = moved.get(v) {
                let mut ws = ws.clone();
                ws.sort_by_key(|w| pos(*w));
                out.extend(ws);
            }
        }
        out
    }

    /// Which variables this scope must free on the way out, as the `OpFreeRef` /
    /// `OpFreeText` / per-element ops to emit before leaving it.
    ///
    /// Enforces @FR-O-Derived — free placement is DERIVED, not decided: a local is freed
    /// iff it OWNS its store and does not transfer it out, once, at scope exit — and
    /// @FR-O-Owner, the single-owner invariant that makes "once" correct.  There is no
    /// per-site heuristic here; every arm answers from a carried fact.
    ///
    /// `ret_var` and `return_sources` are what "does not transfer it out" means in
    /// practice: a store handed to the caller is the caller's to free (@FR-O-Move), so its
    /// scope-exit free is suppressed.  `return_sources` is PATH-LOCAL — a source dead on a
    /// sibling path is absent from it and is still freed by that path's own sweep, which is
    /// what keeps @FR-O-Complete true without a global "skip" stamp that would over-suppress
    /// and leak.
    ///
    /// ⚠ Ownership is read here from a carried fact, but "empty deps" is only a PROXY for
    /// it — see [`crate::variables::Function::is_skip_free`], the second fact
    /// that vetoes the proxy for a borrow whose dep list was never populated.
    ///
    /// @C88 — this gate stays dep-derived; it is not simplified into "emit more frees and let
    /// a free be idempotent".  Simplifying it means promoting the ownership oracle to authority.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(super) fn get_free_vars(
        &mut self,
        function: &mut Function,
        data: &Data,
        to_scope: u16,
        tp: &Type,
        ret_var: u16,
        delivered: &Delivered,
    ) -> Vec<Value> {
        let Delivered {
            sources: return_sources,
            arm_dropped,
            moved_out,
            built,
        } = delivered;
        // loft#1628 — a holder's hook runs only where it holds a record other than the one
        // this return hands out.
        let unless_moved = |h: u16, hook: Option<Value>| match moved_out {
            Some((x, holders)) if holders.contains(&h) => hook.map(|hook| {
                v_if(
                    Value::Call(data.def_nr("OpNeRef"), vec![Value::Var(h), Value::Var(*x)]),
                    hook,
                    Value::Null,
                )
            }),
            _ => hook,
        };
        let scope_debug =
            crate::env_once!(std::env::var("LOFT_LOG").as_deref() == Ok("scope_debug"));
        let mut ls = Vec::new();
        // `@FR-H-FreeTwice` — each fn-ref release this sweep emits, with the closure records it
        // carries, for the stand-down below.
        let mut fnref_releases: Vec<(u16, Vec<u16>)> = Vec::new();
        // The conditional releases of loft#1464, kept apart so they can go FIRST.  Each reads a
        // closure-record local to decide whether that record's cascade already owes this store,
        // and the sweep's own `OpFreeRef` of that record would destroy the answer: the two
        // backends do not even agree on what a freed slot reads back as (the interpreter leaves
        // it standing, `--native` nulls `store_nr`), so a guard placed after it would decline on
        // one and double-free on the other.
        let mut guarded: Vec<Value> = Vec::new();
        // A keyed walk's snapshot (`_hash_scratch_N`, `@FR-I-Snapshot`) lives in the store of
        // the collection it walks when the two share one, and its release reads that store
        // (`@FR-H-Read`: only a live one), so it goes before every release of the sweep.  The
        // scope registers a walked `__lift_N` after its snapshot, so in registration order a
        // `return` out of the walk, or a format walk, freed the collection first.
        // `LOFT_NO_SCRATCH_FIRST=1` keeps the registration order.
        let mut scratches: Vec<Value> = Vec::new();
        let scratch_first = !crate::env_once!(std::env::var_os("LOFT_NO_SCRATCH_FIRST").is_some());
        // The owners whose drop a conditional release below already carries — one hook per
        // store, on the FIRST release of it (a view and its backing free one store).
        let mut guarded_hooks: std::collections::HashSet<u16> =
            std::collections::HashSet::default();
        // loft#2835 — the record slots a pass's guarded frees read, cleared after them: the
        // record is held by the fn-ref the build bound, and the next pass asks of its own.
        let mut pass_records: Vec<u16> = Vec::new();
        // `@FR-L-CapOwn` — the records left behind let go of a capture the frame releases itself
        // (`left_behind_records`), ahead of every release: a host freed first would take the
        // record's slot with it.
        let mut let_go: Vec<Value> = Vec::new();
        let vars = self.claimants_after_their_tuples(self.variables(to_scope));
        if scope_debug {
            eprintln!(
                "[get_free_vars] fn={} to_scope={to_scope} scope={} vars={vars:?} ret_var={ret_var} \
                 return_sources={return_sources:?}",
                data.def(self.d_nr).name,
                self.scope
            );
        }
        // The directly-owned heap BUFFER of EACH transferred
        // return arm (the union-of-arms SET, not just `returned_var`'s single
        // var) is freed by the caller, so suppress its scope-exit free here.
        // PATH-LOCAL: `return_sources` is this return's set, so a source dead on
        // a sibling path is absent and still freed by that path's sweep (no
        // global `skip_free` stamp — that would over-suppress and leak the
        // dead-path allocation).  The dep buffer of a BORROWING terminal
        // (`_vec_N["__vdb_N"]`) is handled in the `leaves_frame` computation below.
        //
        // The SET drives suppression ONLY for the heap-buffer block (Vector /
        // Reference / Enum / keyed).  TEXT and TUPLE returns keep their own,
        // mature free paths (`OpFreeText` + the B5-L3 `__ret_N` text hoist;
        // per-element tuple frees) — a `match`-returning-text whose owned
        // `__work_N` buffer is alive but unused on a sibling arm MUST still be
        // freed, and short-circuiting the whole iteration on `return_sources`
        // would leak it (the enum-vector param-return `show()` regression).
        //
        // `.base()`, because the block this set drives is *"Vector / Reference /
        // Enum / keyed"* and a `τ?` IS one: `@FR-L-Null` gives it the same layout and the same
        // store.  Asked bare, an `Optional(Hash)` arm buffer failed the suppression and took
        // an UNCONDITIONAL scope-exit free on top of the conditional one loft#1142 emits — so
        // the store being returned was freed and the caller read a dead record.  That is the
        // fifth site where this same list has drifted short by the wrapper (`is_dbref` here
        // and at D-own-13, `deps_mut`, `is_keyed`, `depend`); `is_dbref`'s own doc records
        // that it drifts when restated, and it drifts when asked BARE too.
        let suppress_source = |function: &Function, v: u16| {
            return_sources.contains(&v) && crate::data::is_dbref(function.tp(v).base())
        };
        // loft#1443's second half — the closure records this frame writes OUT through a
        // `&fn(…)` link.  A write through a link DELIVERS, exactly as a `return` does
        // (`@FR-B-Ref-Uniform`: a `&τ` variable is used exactly like a τ variable), so the
        // caller holds the record and this frame must not free it.  Computed once here
        // rather than per variable: the reading walks the body.
        let link_delivered = link_written_closure_records(data, function, self.d_nr);
        let exited: std::collections::HashSet<u16> = vars.iter().copied().collect();
        // `@FR-O-Complete`, loft#3054.
        // `LOFT_NO_PAR_EXIT_DROP=1` drops them past the loop's last row alone.
        let every_exit = !crate::env_once!(std::env::var_os("LOFT_NO_PAR_EXIT_DROP").is_some());
        for v in vars {
            // A closure record the frame decides by store identity (`closure_keep`) is released
            // even where the return value may hold it: the stand-down below lets go of it
            // first wherever the returned fn-ref does, so a run that re-bound the fn-ref to
            // another value releases the record it displaced (`@FR-L-CapOwn`).
            let gated_record = crate::keys::plain_rebind_keep()
                && self.closure_keep.plain_rebound
                && self.closure_keep.records.contains(&v);
            if v == ret_var
                || built.contains(&v)
                || (suppress_source(function, v) && !gated_record)
                || self.moved_join_vars.contains(&v)
                // `@FR-L-CapKeep` — its record moved to the fn-ref it was built for.
                || self.closure_keep.record_moved(v)
            {
                continue;
            }
            // `@FR-O-Complete` — a `par` loop's results end where its row count does: in the
            // turn of the sweep, so after everything the body made and before what stood around
            // the loop, and the innermost loop's first, for the buffers stand on a stack and the
            // loop around it reads the topmost.
            if let Some(&drop) = self.par_rows.get(&v)
                && (every_exit || self.var_scope.get(&v) == Some(&to_scope))
            {
                ls.extend(self.par_unreached_hooks(v, data));
                ls.push(Value::Call(drop, Vec::new()));
                continue;
            }
            // `@FR-H-Drop`, loft#3053 — a `par` loop's row ends with its round.  Its store is the
            // queue's, so the hook is all there is to run here.
            if function.is_par_row(v) {
                ls.extend(self.scope_end_hook(function, v, data, arm_dropped));
                continue;
            }
            // `@FR-L-CapKeep` — a closure record another live fn-ref still names is that
            // name's to release: the record local lets go of it before its own release.
            if self.closure_keep.gated && self.closure_keep.records.contains(&v) {
                let mut holders = self.closure_keep_live(&[]);
                let (link_pre, links, link_post) = self.closure_keep_links(function);
                holders.extend(links);
                if !holders.is_empty() {
                    let sentinel = Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new());
                    ls.extend(link_pre);
                    ls.push(Self::closure_keep_unless_shared(
                        &Value::Var(v),
                        &holders,
                        &[],
                        Value::Null,
                        &v_set(v, sentinel),
                        data,
                    ));
                    ls.extend(link_post);
                }
            }
            // `@FR-H-Drop`, the scope-end clause — a VECTOR local whose elements live in a
            // backing registered in an OUTER scope (its `__vdb_N`, or the `__ref_N` buffer a call
            // delivered it through, both minted at the function's head so the store is reused)
            // is released HERE, at its own scope's end, and emptied.  Left to the backing, a loop
            // body's vector released its elements during the NEXT pass, at the re-mint, and the
            // last pass's after the loop; a call-delivered one never, because the
            // backing's release looks for a binding that is out of scope by then.  Emptying it
            // is what keeps the re-mint and the backing's own release from running the hooks a
            // second time — `clear` runs none (`H-Drop-Not`).  The release is the backing's
            // (`scope_end_drop`), so a hand-off that stopped it still stops it.
            // A CAPTURED local's store is the closure record's to release (`@FR-L-CapOwn`,
            // `capture_adoption_owns_free`), at every scope's end as at the function's: released
            // here as well, its hooks ran twice.  Where the build sits on a path, the run that
            // skips it leaves the elements with the frame (loft#3055).
            if capture_adoption_owns_free(data, function, &self.capture_build_backing, v) {
                guarded.extend(self.unbuilt_capture_release(function, data, v, &exited));
            } else {
                // The paths bound it through different backings: the local names one of them here,
                // so each is emptied by its own name.
                let by_name = !self.bind_backing.contains_key(&v) && crate::keys::emptied_by_name();
                let mut released = false;
                for b in self.collection_backings_at_end(function, v, &exited) {
                    if let Some(hook) = self.scope_end_drop(function, b, data) {
                        ls.push(hook);
                        released = true;
                        if by_name {
                            ls.push(emptied_backing(function, v, b, data));
                        }
                    }
                }
                if released && !by_name {
                    ls.push(call("OpClearVector", v, data));
                }
            }
            // The same clause for a TUPLE local's members (loft#1588).  A vector member is
            // released and emptied as above.  A record member's backing is released, freed and
            // reset to the null sentinel, as a loop's call buffer is: the next pass then mints
            // afresh and the function's own sweep of the backing finds nothing.  Declined where a
            // variable of a scope that stays OPEN views the backing — freeing it would free a
            // record in use.  A temp of a block that already ended (the literal's own `_vec_N`)
            // is still in `var_scope`, and is not a viewer.
            for (idx, backing) in outer_tuple_backings(function, v, &exited) {
                let viewed = self.var_scope.iter().any(|(&x, s)| {
                    x != backing
                        && x != v
                        && !exited.contains(&x)
                        && (self.stack.contains(s) || *s == self.scope)
                        && function.tp(x).depend().contains(&backing)
                });
                if viewed {
                    continue;
                }
                let hook = self.scope_end_drop(function, backing, data);
                if matches!(function.tp(backing).base(), Type::Vector(_, _))
                    || function.label(backing).starts_with("__vdb_")
                {
                    // Emptied even where a hand-off stopped the hook: the copy that took the
                    // release holds the elements now, and a re-mint of this backing on the next
                    // pass must not release them again.
                    if hook.is_some() || self.drop_transferred.contains(&backing) {
                        ls.extend(hook);
                        ls.push(Value::Call(
                            data.def_nr("OpClearVector"),
                            vec![Value::TupleGet(v, idx)],
                        ));
                    }
                } else if matches!(function.tp(backing).base(), Type::Reference(_, _))
                    && let Some(hook) = hook
                {
                    ls.push(hook);
                    ls.push(call("OpFreeRef", backing, data));
                    ls.push(v_set(
                        backing,
                        Value::Call(data.def_nr("OpNullRefSentinel"), vec![]),
                    ));
                }
            }
            // loft#1336 / @FR-O-Witness — a witnessed local's store is released through its
            // witness, which names it only while the local still holds it; the local itself
            // is never-free.  A returned local is skipped above like any other: the store is
            // handed up, and the witness is not released for it.
            if let Some(&w) = self.owner_witness.get(&v) {
                // @FR-L-CapOwn, loft#1464 — the second route to the same missing release.  A
                // witnessed local that a closure record ADOPTED gives its store up at the
                // build (`built_here` resets the witness to the sentinel there), so on a run
                // that skips a CONDITIONAL build neither party holds it: the witness names
                // nothing and the cascade never ran.  Same conditional release as the
                // suppression site below, declining by store identity where the witness is
                // about to release the store itself.
                if adoption_build_is_conditional(function, &self.capture_build_backing, v)
                    && let records = owning_record_locals(
                        data,
                        function,
                        self.d_nr,
                        &self.capture_build_backing,
                        v,
                    )
                    && !records.is_empty()
                {
                    guarded.push(free_unless_record_built(v, &records, Some(w), None, data));
                }
                ls.push(release_witness(
                    w,
                    unless_moved(w, self.witness_hook(function, data, v, w)),
                    data,
                ));
                continue;
            }
            // on=4 iteration scratch (`hash_scratch`): a `return` out of an exposed loop
            // bypasses the loop epilogue's OpFreeScratch, so free the dedicated scratch
            // store here at scope exit too.  OpFreeScratch is conditional (frees only a
            // read-only source's dedicated store) and rec==0-guarded; the epilogue nulls
            // the var on the complete/break paths, so the two never double-free.
            // (expose-iteration-scratch.md Open question A.)
            if function.label(v).contains("hash_scratch") {
                if scratch_first {
                    scratches.push(call("OpFreeScratch", v, data));
                } else {
                    ls.push(call("OpFreeScratch", v, data));
                }
                continue;
            }
            // T1.3: tuple scope exit — free owned elements in reverse index order.  A tuple
            // whose absence ARRIVED in flight is `(τ…)?` (`@FR-T-Absent`, `marks_absence`) and
            // has the bare tuple's slots, so it owes the same frees: read through the `?`.
            if let Type::Tuple(elems) = function.tp(v).base() {
                let elems = elems.clone();
                let freed = ls.len();
                ls.extend(tuple_owned_elem_frees(
                    &elems,
                    v,
                    data,
                    function,
                    MemberFacts {
                        call_mints: self.tuple_call_mint.get(&v),
                        handed: Some(&self.drop_transferred),
                        moved: Some(&self.tuple_moved),
                        returned: Some(&self.tuple_returned),
                        claimants: Some(&self.tuple_claimants),
                    },
                    None,
                ));
                if crate::gen_facts::is_generator(data.def(self.d_nr)) {
                    let nulled = super::tuple_members::nulled_members(&ls[freed..], data);
                    ls.extend(nulled);
                }
                ls.extend(self.tuple_handle_frees(v, function, data));
                ls.extend(super::tuple_members::tuple_text_member_frees(
                    &elems, v, data, function,
                ));
                continue;
            }
            if matches!(function.tp(v).base(), Type::Text(_)) {
                // Peel `Optional`: a `text?` local owns the same heap text as `text` and
                // must be freed identically so its liveness interval is extended and its
                // slot is not aliased.  Honor `skip_free` for explicitly marked text temps
                // (such as the `__ncc_N` null-coalesce temp in
                // `parser::operators::build_null_coalesce_default`, whose present-path
                // `Str` outlives the block scope while native emit's
                // `needs_ncc_materialise` in `output_block` materialises an owned `String`
                // in the block tail); borrowed-from-parameter text (`dep` non-empty, not
                // `skip_free`) still emits `OpFreeText`.
                if !function.is_skip_free(v) {
                    ls.push(call("OpFreeText", v, data));
                }
            }
            // P193: include keyed collections (Sorted/Hash/Index/Radix)
            // — `gen_set_first_keyed_null` allocates a fresh store via
            // `OpDatabase` for each local-var keyed collection, so each
            // needs scope-exit `OpFreeRef`.  Without this they leak as
            // "Stores not freed at program exit".
            if let Type::Reference(_, dep)
            | Type::Vector(_, dep)
            | Type::Enum(_, true, dep)
            | Type::Sorted(_, _, dep)
            | Type::Hash(_, _, dep)
            | Type::Index(_, _, dep)
            // Peel `Optional` so an owned `vector?`/`reference?` local is
            // still freed at scope exit (same reasoning as the `text?` case above).
            | Type::Radix(_, _, dep) | Type::Trie(_, _, dep) = function.tp(v).base()
            {
                // The declared return type's dep list is in DEF-space: attribute
                // indices from `ref_return`, plus tagged callee-frame notes (such as
                // a returned fn-ref's closure work var via `Deps::callee_frame1`).
                // Decode each entry explicitly by variant.
                let def = data.def(self.d_nr);
                let ret_borrows_v = def.returned.deps_ref().is_some_and(|deps| {
                    deps.entries().any(|e| match e {
                        crate::data::DepEntry::Attr(a) => {
                            (a as usize) < def.attributes.len()
                                && function.var(def.attributes[a as usize].var_name()) == v
                        }
                        // The note names the LAST closure built, delivered or not: which record
                        // leaves is read off the returned values (`closure_record_leaves_frame`).
                        crate::data::DepEntry::CalleeFrame(w) => {
                            w == v
                                && !(crate::keys::delivered_record_by_value()
                                    && function.label(v).starts_with("___clos_"))
                        }
                    })
                });
                // `v` is the dep BUFFER of a borrowing
                // return-source terminal (`_vec_N["__vdb_N"]`, where `_vec_N` is
                // in `return_sources` and its dep names `v`): the buffer's store
                // is what the caller adopts, so suppress it here.  Path-local for
                // the same reason as the directly-owned case above.
                let backs_return_source = return_sources
                    .iter()
                    .any(|&src| src != v && function.tp(src).depend().contains(&v))
                    // A returned vector local bound to a `??` views the subject's temp, and holds
                    // the default's store on the path that took it (`Function::join_owners`).
                    || return_sources.iter().any(|&src| {
                        !function.is_argument(src)
                            && matches!(function.tp(src).base(), Type::Vector(_, _))
                            && function
                                .tp(src)
                                .depend()
                                .iter()
                                .any(|&t| function.join_owners(t).contains(&v))
                    });
                // `leaves_frame` is really *"does `v` leave this frame"*, and until loft#1443 the
                // return was the only way out — a `&fn(…)` parameter did not compile.  Now it
                // does, and a closure record written through one is delivered to the caller,
                // which frees it at ITS scope exit under the fn-ref that received it.  Without
                // this term the callee freed the record it had just handed over, and its
                // cascade took the capture with it: the caller then called a closure over
                // `0xDEADBEEF`.  Invisible without `LOFT_POISON=1`, because a freed arena slot
                // still reads back the bytes it held — every cell of the loft#1443 guard passed
                // on stale data.
                // A record whose link delivery the frame decides at run time
                // (`@FR-L-CapKeep`) stands down above where the caller holds it, and is
                // released here on the runs that did not deliver it.
                // A returned ARGUMENT — the local renamed onto the caller's return buffer —
                // collects the deps of every value the body ever binds to it, so at an exit
                // ahead of the bind that made it view `v` it names `v` without holding it.
                // There the store identity decides: `v` is freed unless it is what the buffer
                // holds now (loft#2684: `return w` copied `w` into the buffer the tail later
                // rebinds from `with_children(w, …)`, and `w`'s copy leaked on that exit).
                let promoted_holds_v = ret_var != u16::MAX
                    && function.tp(ret_var).depend().contains(&v)
                    && !owns_text_copy(function, ret_var);
                // The return sources that name `v` in their deps: when every one is such an
                // argument (and the returned variable is one too, or names nothing), the
                // returned store is told from `v`'s by identity at the exit.
                let backing_sources: Vec<u16> = return_sources
                    .iter()
                    .copied()
                    .filter(|&src| src != v && function.tp(src).depend().contains(&v))
                    .collect();
                let promoted_by_identity = crate::keys::promoted_return_identity_free()
                    && ret_var != u16::MAX
                    && function.is_argument(ret_var)
                    && (promoted_holds_v || backing_sources.contains(&ret_var))
                    && backing_sources.iter().all(|&src| src == ret_var);
                let leaves_frame = ret_borrows_v
                    || backs_return_source && !promoted_by_identity
                    || (link_delivered.contains(&v) && !self.closure_keep.decides_link(v))
                    || promoted_holds_v && !promoted_by_identity
                    // …and a CLOSURE RECORD this return delivers.  `ret_borrows_v` decodes the
                    // declared return's `CalleeFrame` note, and that note is published once per
                    // lambda and OVERWRITTEN — so where a function builds more than one it names
                    // the last one BUILT rather than the ones the return can hand out.  A `match`
                    // whose arms each build a closure has one record per arm; the note named one
                    // and the frame freed the rest, cascading into everything they captured, so
                    // the caller called a live lambda over a released capture (loft#1474).
                    //
                    // [`record_leaves_frame`] is the same question asked of the VALUES in return
                    // position, which already decides the fn-ref variable's own free; the record
                    // local's free was left reading the note.
                    // Gated on the local actually being a closure record so this stays a
                    // statement about `@FR-L-CapOwn` and not a new suppression for every
                    // reference local.  One predicate, asked by `check_ref_leaks` too.
                    || closure_record_leaves_frame(data, function, self.d_nr, v);
                // A record the frame decides by store identity (`closure_keep`, gated) stood
                // down above wherever the returned fn-ref holds it, as one a link delivers
                // does: it is released here on the runs that did not hand it out — a fn-ref
                // re-bound to a lambda that captures nothing displaced it (`@FR-L-CapOwn`).
                let leaves_frame = leaves_frame && !gated_record;
                // Return-based suppression relies solely on `leaves_frame` above (NOT on
                // the block-result type's `tp.depend()`, which carries source deps across
                // value copies into a caller retbuf such as `return fv_c.pts` where the
                // local source `v` must still be freed after the copy).
                // Work-refs (`__ref_N` / `__rref_N`) carry their own var in `dep`
                // (`parser/mod.rs`), so the `dep.is_empty()` gate skips them.  Work-refs
                // allocated to back ref-returning calls still own stores that need
                // function-exit release when:
                //   - `gen_set_first_ref_call_copy`'s `0x8000` flag does not fire (for
                //     example when the callee may return a `DbRef` aliasing an argument), or
                //   - a loop reuses the work-ref slot across iterations (`OpDatabase`'s
                //     `clear+claim`).
                // Free them at function exit unless the work-ref leaves the frame.
                // `@FR-B-View` — a work-ref whose deps name only OTHER bindings is a view of
                // them, not a store of its own: an update over a value branch
                // (`S { l: 7, ..(if c { p } else { q }) }`) binds its base work-ref to the arm's
                // `__lift_N`, which frees that store, and freeing the work-ref too would release
                // it twice (`@FR-H-FreeTwice`).  `LOFT_WORK_REF_VIEW_FREES=1` forces the free.
                // …except a KEYED work-ref, whose null init mints a store of its own
                // (`bind_lowering::keyed_null_mints`): its deps record what it was typed from,
                // not a borrow (`LOFT_NO_KEYED_WORK_REF_OWNS=1` treats it as a view).
                let keyed_owner = crate::parser::vectors::owns_keyed_store(function.tp(v))
                    && crate::bind_lowering::keyed_null_mints(function, v)
                    && !crate::env_once!(std::env::var_os("LOFT_NO_KEYED_WORK_REF_OWNS").is_some());
                let is_work_ref = {
                    let n = function.label(v);
                    (n.starts_with("__ref_") || n.starts_with("__rref_"))
                        && (dep.is_empty()
                            || dep.contains(&v)
                            || keyed_owner
                            || work_ref_view_frees())
                };
                // A keyed-collection local backed by its own store carries a self-dep
                // `[v]` (added by the `s = []` clear path so `s += …` re-initialises in
                // place).  That self-dep is an ownership marker, not a borrow — treat it
                // like `dep.is_empty()` so the store is freed at scope exit (`leaves_frame`
                // still suppresses returned keyed locals).
                // @FR-O-Proxy asks free — this is the scope-exit sweep's own licence, paired
                // with the @FR-O-Override veto consulted in `emit` below.
                //
                // ⚠ Distinct from `Scopes::owns_freeable_store`: that predicate licenses the
                // null-arm / keyed leg, whereas the scope-exit sweep uses `owns` directly.
                let viewer_now = !function.proxy_says_owned(v)
                    && !function.tp(v).depend().is_empty()
                    && crate::data::is_dbref(function.tp(v).base());
                if viewer_now {
                    self.skipped_viewers.insert(v);
                }
                // @FR-O-Proxy asks free — the sweep's free; the override is read below.
                let owns = (function.proxy_says_owned(v)
                    || self.late_owners.contains(&v)
                    || self.lift_join_witness.contains_key(&v)
                    || (dep.len() == 1
                        && dep[0] == v
                        && crate::parser::vectors::is_keyed(function.tp(v))))
                    // Under `LOFT_OWN_FREE=deny`, require the oracle (`@FR-O-Oracle`) to have
                    // derived a positive owner fact in addition to the proxy.
                    && (!crate::keys::own_free_deny()
                        || self.oracle_derived_owner(function, data, v));
                // Plan-57 Phase B (Mechanism B), widened by #323: a
                // Reference-typed capture — a boxed `__cell_<T>` AND, per
                // P260's storage rule, any plain struct capture — is OWNED
                // by the closure record, not the defining frame.  The
                // record stores the capture's 12-byte DbRef and
                // `free_named`'s cascade (allocation.rs) walks every DbRef
                // field when the record dies, so the defining-frame
                // `OpFreeRef` here is redundant — and actively harmful: for
                // an ESCAPED closure (factory return) it frees a slot the
                // live closure still references, the next allocation reuses
                // it, and the closure silently corrupts the new occupant
                // (#323; interp only *appeared* sound through slot-reuse
                // luck).  Suppress it; the cascade is the sole owner for
                // escaping AND in-frame captures (in-frame: the fn-ref's
                // own scope-exit free triggers the cascade).
                //
                // The handover is only sound where this free EXISTS to be
                // suppressed — `owns` — so the record's cascade must reach
                // no further.  #682 is what happens when it does: a captured
                // PARAMETER never enters this sweep (see `variables()`: "never
                // return function arguments") and a projection local is
                // `owns == false`, yet the cascade freed both, destroying the
                // caller's store.  `mark_borrowed_captures` recomputes this same
                // verdict once every function is scanned and marks those captures
                // borrowed on the record, which is what stops the cascade.
                //
                // `capture_adoption_owns_free` is where the rule itself lives — this is
                // its first consumer, `check_ref_leaks` its static mirror, and
                // `ownership_cfg`'s leak oracle the third.  It is the SIXTH site in the
                // drifted-list family the note above enumerates (`is_dbref` here
                // and at D-own-13, `deps_mut`, `is_keyed`, `depend`), which is why it is a
                // call and not a `matches!` written out again.
                let captured_ref =
                    capture_adoption_owns_free(data, function, &self.capture_build_backing, v)
                        && !super::capture_adoption::shared_slot_keeps_frame_release(
                            data,
                            function,
                            self.d_nr,
                            &self.capture_build_backing,
                            v,
                        );
                // @PLN94 TEST-ONLY over-free injection (never set in production): force the scope-exit
                // free of a NAMED borrowed var (owns=false) so the over-free check has a firing
                // true-positive. Subject to the same !leaves_frame/!skip_free/!captured guards as a real free.
                let inject_free = inject_free_borrowed() == Some(function.name(v));
                let emit = (owns || is_work_ref || inject_free)
                    && !leaves_frame
                    && !function.is_skip_free(v)
                    && !self.free_transferred.contains(&v)
                    && !captured_ref;
                // The identity-decided release of a local the returned argument may hold
                // (`promoted_by_identity` above): `OpFreeRefIfDistinct(v, ret)` frees it on the
                // exits where the buffer holds another store.  @FR-O-Buffer @FR-H-FreeAll
                // A work-ref the returned argument names keeps the suppression it had.
                let emit = if emit && promoted_by_identity {
                    if !is_work_ref {
                        ls.push(Value::Call(
                            data.def_nr("OpFreeRefIfDistinct"),
                            vec![Value::Var(v), Value::Var(ret_var)],
                        ));
                    }
                    false
                } else {
                    emit
                };
                // @FR-L-CapOwn, loft#1464 — the release the frame just gave up is taken over by
                // a cascade that runs only if the closure BUILD executes.  The suppression is a
                // static fact about the function; the cascade is a per-RUN one, and where the
                // build sits in a branch the two disagree on every run that skips it — the
                // store is then freed by nobody.  Keep the frame's release there and make it
                // conditional on the record existing, which is the same currency @FR-O-Witness
                // uses for a local whose assignments mix ownership: a fact only the run knows,
                // read off a slot at the moment the answer is needed.
                // loft#2281 — the records whose hold on this capture the run decides.
                // A per-run group needs one fn-ref bound to two records, which always gates the
                // frame's keep set (`closure_keep_set`): the cheap test goes first.
                // Both guarded releases below stand in for the frame's OWN release, so they
                // exist only where it does (`@FR-L-CapOwn`: the frame hands over the release it
                // has).  A captured view — a loop variable over its vector's element — names a
                // store another binding owns: freed here, the vector died at the end of the
                // first pass that skipped the build.
                let stands_in = !crate::keys::captured_view_borrows()
                    || (owns || is_work_ref) && !function.is_skip_free(v);
                let per_run = if !emit && captured_ref && stands_in && self.closure_keep.gated {
                    per_run_capture_owners(
                        data,
                        function,
                        self.d_nr,
                        &self.capture_build_backing,
                        v,
                    )
                } else {
                    Vec::new()
                };
                if !per_run.is_empty() {
                    let owners: Vec<(u16, i32)> = per_run
                        .iter()
                        .filter_map(|&(local, record, a)| {
                            let off = self.database.position(
                                data.def(record).known_type(),
                                &data.attr_name(record, a),
                            );
                            (off != u16::MAX).then_some((local, i32::from(off)))
                        })
                        .collect();
                    let mut rets: Vec<u16> = return_sources
                        .iter()
                        .copied()
                        .chain(std::iter::once(ret_var))
                        .filter(|&r| {
                            r != u16::MAX
                                && r < function.count()
                                && matches!(function.tp(r).base(), Type::Function(..))
                        })
                        .collect();
                    rets.sort_unstable();
                    rets.dedup();
                    let owner = match function.tp(v).depend().as_slice() {
                        [] => Some(v),
                        [b] => Some(*b),
                        _ => None,
                    };
                    let hook = owner
                        .filter(|o| !delivered_elsewhere(function, *o, &exited))
                        .filter(|o| guarded_hooks.insert(*o))
                        .and_then(|o| self.scope_end_drop(function, o, data));
                    let captors: Vec<_> = owners
                        .iter()
                        .map(|&(r, _)| leaver_slots(data, function, self.d_nr, r, &rets))
                        .collect();
                    guarded.push(free_unless_leaver_holds(
                        v, &owners, &rets, &captors, hook, data,
                    ));
                } else if !emit
                    && captured_ref
                    && stands_in
                    && adoption_build_is_conditional(function, &self.capture_build_backing, v)
                    && let records = owning_record_locals(
                        data,
                        function,
                        self.d_nr,
                        &self.capture_build_backing,
                        v,
                    )
                    && !records.is_empty()
                {
                    // The release this stands in for is the frame's whole one, hook included
                    // (`@FR-H-Drop`): on a run that skips the build nothing else releases the
                    // elements.  The hook is the OWNER's — a vector local viewing its backing
                    // (`w` over `__vdb_N`) frees the same store — and it runs once, ahead of
                    // whichever of the two is released first.
                    let owner = match function.tp(v).depend().as_slice() {
                        [] => Some(v),
                        [b] => Some(*b),
                        _ => None,
                    };
                    let hook = owner
                        .filter(|o| !delivered_elsewhere(function, *o, &exited))
                        .filter(|o| guarded_hooks.insert(*o))
                        .and_then(|o| self.scope_end_drop(function, o, data));
                    // loft#2835, `@FR-L-CapOwn` — a local the loop binds again holds a store of
                    // its own each pass, and a build takes the store of the pass it runs in.  The
                    // record slot ends with the pass (cleared after the guarded frees, below), so
                    // a record there is this pass's: the compiler places which pass's store it
                    // took, and the other passes free theirs.
                    if crate::keys::pass_capture_record()
                        && self.capture_build_backing.rebound_in_loop.contains(&v)
                    {
                        for r in &records {
                            if !pass_records.contains(r) {
                                pass_records.push(*r);
                            }
                        }
                    }
                    // `@FR-L-CapOwn` — a record left behind for `v` (built in a field of a
                    // struct whose release leads back to `v`'s) never releases it: it lets go
                    // of the capture ahead of every release, and the frame keeps its own.
                    let behind = left_behind_records(
                        data,
                        function,
                        self.d_nr,
                        &self.capture_build_backing,
                        v,
                        &records,
                    );
                    let mut waits: Vec<u16> = Vec::new();
                    for &r in &records {
                        match behind
                            .contains(&r)
                            .then(|| self.capture_release_slot(function, data, r, v))
                            .flatten()
                        {
                            Some(off) => let_go.push(record_lets_go(r, off, data)),
                            None => waits.push(r),
                        }
                    }
                    // A temporary `v` views on one path (`m = if a { f()! } else { g() }`) releases
                    // that store itself where no record took it.
                    let guard = self.lift_viewer_guard(v, data);
                    guarded.push(guard(if waits.is_empty() {
                        match hook {
                            Some(hook) => Value::Insert(vec![hook, call("OpFreeRef", v, data)]),
                            None => call("OpFreeRef", v, data),
                        }
                    } else {
                        free_unless_record_built(v, &waits, None, hook, data)
                    }));
                }
                if function.is_skip_free(v) && inject_free_skipfree() == Some(function.name(v)) {
                    ls.push(Value::Call(
                        data.def_nr("OpFreeRefIfDistinct"),
                        vec![Value::Var(v), Value::Var(v)],
                    ));
                }
                if scope_debug && !emit {
                    // Print every conjunct of `emit` so the trace shows directly which
                    // predicate declined the free.
                    eprintln!(
                        "[scope_debug] NOT freeing '{}' (var={v}, scope={}, to_scope={to_scope}): \
                         dep_empty={} owns={owns} is_work_ref={is_work_ref} leaves_frame={leaves_frame} \
                         skip_free={} free_transferred={} captured_ref={captured_ref}",
                        function.name(v),
                        self.var_scope.get(&v).copied().unwrap_or(u16::MAX),
                        dep.is_empty(),
                        function.is_skip_free(v),
                        self.free_transferred.contains(&v),
                    );
                }
                if emit {
                    for (w, pos) in rebound_capture_slots(
                        data,
                        self.database,
                        function,
                        &self.capture_build_backing,
                        v,
                    ) {
                        let held = Value::Call(
                            data.def_nr("OpGetDbRef"),
                            vec![Value::Var(w), Value::Int(i32::from(pos))],
                        );
                        let release = Value::Insert(vec![
                            Value::Call(
                                data.def_nr("OpFreeRefIfDistinct"),
                                vec![held, Value::Var(v)],
                            ),
                            Value::Call(
                                data.def_nr("OpSetDbRef"),
                                vec![
                                    Value::Var(w),
                                    Value::Int(i32::from(pos)),
                                    Value::Call(data.def_nr("OpNullRefSentinel"), vec![]),
                                ],
                            ),
                        ]);
                        let built = v_if(
                            Value::Call(data.def_nr("OpRefIsNull"), vec![Value::Var(w)]),
                            Value::Boolean(false),
                            Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(w)]),
                        );
                        ls.push(v_if(built, release, Value::Null));
                    }
                    if scope_debug {
                        eprintln!(
                            "[scope_debug] freeing '{}' (var={v}, scope={})",
                            function.name(v),
                            self.var_scope.get(&v).copied().unwrap_or(u16::MAX),
                        );
                    }
                    // when `v` is a `__ref_*` / `__rref_*` work-ref
                    // that was passed to a user-fn call whose Reference
                    // result lives on as `witness`, emit the runtime-
                    // conditional `OpFreeRefIfDistinct(v, witness)` — it
                    // is a no-op in the adoption case (v and witness
                    // share a store) and a real free in the fresh-store
                    // case (distinct stores, placeholder orphaned).
                    // Falls through to plain `OpFreeRef` when no pairing
                    // was recorded.
                    // The scope-end hook fires where the BINDING's life ends, which is
                    // not always where the STORE is released.  A value delivered through
                    // a caller-side return buffer has two variables naming one record:
                    // the buffer (`__ref_N`, function-scoped and reused) and the witness
                    // the author bound.  The author's binding ends per loop iteration at
                    // its own scope, so the witness runs the drop and the buffer does not.
                    //
                    // Only a witness that RELEASES runs the hook: one that views another
                    // temporary (`r = f() ?? S { .. }` in a block, `r` viewing the chain's
                    // `__ncc_N`) is never swept, so the buffer it was paired with keeps its
                    // own hook — skipped there, the literal's `OpDrop` ran nowhere (loft#2552).
                    // `LOFT_NO_VIEW_WITNESS_BUFFER_HOOK=1` skips it again.
                    let view_witness_keeps_hook = !crate::env_once!(
                        std::env::var_os("LOFT_NO_VIEW_WITNESS_BUFFER_HOOK").is_some()
                    );
                    let is_buffer = is_work_ref && self.paired_witness.contains_key(&v)
                        || self.witness_buffer.iter().any(|(w, bs)| {
                            bs.contains(&v)
                                && (!view_witness_keeps_hook
                                    // @FR-O-Proxy asks free — the witness's own sweep
                                    // release (`owns` above, where the override is read).
                                    || function.proxy_says_owned(*w)
                                    || self.late_owners.contains(w)
                                    || self.lift_join_witness.contains_key(w))
                        });
                    if let Some(hand) = super::capture_builds::exit_handover(
                        data,
                        self.database,
                        function,
                        &self.capture_build_backing,
                        v,
                    ) {
                        // loft#2889, `@FR-L-CapOwn` — the store goes to the record the field
                        // holds on the way out, which releases it once.
                        ls.push(hand);
                    } else if let Some(&jw) = self.lift_join_witness.get(&v)
                        && self.lift_frees_nothing(v, jw, function)
                    {
                        // @PLN239 P3 S5 — every leaf of the lift's value IS a store one of the
                        // guards below names, so each guard declines on every run: neither the
                        // hook nor the free can fire.  `LOFT_NO_LIFT_LEAF_GUARDS=1` emits them.
                    } else if let Some(&jw) = self.lift_join_witness.get(&v) {
                        // loft#1257 — free the lifted collection return only where it is NOT
                        // the caller's own store.  A `Join` is owned on one arm and a borrow
                        // on the other and they are the SAME call, so nothing static separates
                        // them; the store number does.
                        // `@FR-H-Lease` — the drop hook runs where the store is RELEASED, so it
                        // takes every condition the free below takes: on the arm where `v` is a
                        // witness's store, that witness releases it and runs its hook.  Run
                        // unguarded, a lifted `??` whose default answered ran the default's hook
                        // here and again at the default's own owner.
                        // `LOFT_NO_LIFT_WITNESS_HOOK_GUARD=1` runs it unguarded.
                        let hook_guarded =
                            !crate::env_once!(std::env::var_os("LOFT_NO_LIFT_WITNESS_HOOK_GUARD").is_some());
                        let distinct_nr = data.def_nr("OpDistinctStore");
                        let mut guards: Vec<u16> = vec![jw];
                        if crate::keys::view_temp_scope_end_guard() {
                            guards.extend(self.view_temps.get(&v).into_iter().flatten().copied().filter(
                                |&t| t != v && t != jw && !function.is_skip_free(t),
                            ));
                        }
                        guards.extend(self.lift_extra_witnesses.get(&v).into_iter().flatten().copied());
                        if let Some(hook) = unless_moved(v, self.scope_end_hook(function, v, data, arm_dropped)) {
                            let hook = if hook_guarded {
                                guards.iter().fold(hook, |inner, &w| {
                                    v_if(
                                        Value::Call(distinct_nr, vec![Value::Var(v), Value::Var(w)]),
                                        inner,
                                        Value::Null,
                                    )
                                })
                            } else {
                                hook
                            };
                            ls.push(hook);
                        }
                        let free = Value::Call(
                            data.def_nr("OpFreeRefIfDistinct"),
                            vec![Value::Var(v), Value::Var(jw)],
                        );
                        // `@FR-H-FreeTwice` — a store a frame temporary owns (the backing an
                        // earlier bind of `v` viewed) is that temporary's to release, here as at
                        // the rebind (`scan_set`'s transition guard): `x: vector<T> = [..]`
                        // never rebound from a forwarding fn-ref was freed by `x` and by
                        // `__vdb_N`.  `LOFT_NO_VIEW_TEMP_SCOPE_END_GUARD=1`.
                        let free = if crate::keys::view_temp_scope_end_guard() {
                            let distinct = data.def_nr("OpDistinctStore");
                            self.view_temps
                                .get(&v)
                                .into_iter()
                                .flatten()
                                .filter(|&&t| t != v && t != jw && !function.is_skip_free(t))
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
                        // loft#2648 — a value that may be any of several variables is freed
                        // only where it is none of them.
                        let free = self.lift_extra_witnesses.get(&v).into_iter().flatten().fold(
                            free,
                            |inner, &w| {
                                v_if(
                                    Value::Call(
                                        data.def_nr("OpDistinctStore"),
                                        vec![Value::Var(v), Value::Var(w)],
                                    ),
                                    inner,
                                    Value::Null,
                                )
                            },
                        );
                        ls.push(free);
                    } else if is_work_ref && let Some(&witness) = self.paired_witness.get(&v) {
                        // `OpFreeRefIfDistinct` declines where the two alias, so it is
                        // sound only where somebody ELSE releases the store then: the
                        // witness itself (a local that adopted the buffer and frees at its
                        // own exit), or the CALLER, when the witness — or a binding that
                        // borrows it — is what this return hands out.  A witness that never
                        // frees (a `??` hoist that binds the call for its block) and is not
                        // handed out leaves this free as the store's sole release, so it is
                        // plain: `r = mk(i) ?? d` in a loop held the buffer's last record for
                        // the frame's life once `r` stopped owning what it only borrowed.
                        let handed_out = witness == ret_var
                            || return_sources.iter().any(|&s| {
                                s == witness || function.tp(s).depend().contains(&witness)
                            });
                        if !function.is_skip_free(witness) || handed_out {
                            ls.push(Value::Call(
                                data.def_nr("OpFreeRefIfDistinct"),
                                vec![Value::Var(v), Value::Var(witness)],
                            ));
                        } else {
                            ls.push(call("OpFreeRef", v, data));
                        }
                    } else if is_work_ref
                        && escaping_record_holds_buffer(
                            data,
                            function,
                            self.d_nr,
                            &self.capture_build_backing,
                            v,
                        )
                    {
                        // loft#1446 — a closure record that LEAVES this frame adopted the store
                        // this buffer minted, so the record's cascade is that store's release
                        // and the frame owes nothing for it.
                        //
                        // There is nothing conditional to emit: which store the record took is
                        // settled statically, and `OpFreeRefIfDistinct(buffer, local)` below
                        // cannot express it.  That guard tests the buffer against the LOCAL, so
                        // a local reassigned after the build reads as "distinct" and the free
                        // fires on exactly the store the escaped closure is still reading.
                    } else if is_work_ref
                        && let Some(&witness) = self.literal_buffer.get(&v)
                        && (witness == ret_var
                            || return_sources.contains(&witness)
                            // loft#1439 — the record ADOPTED the capture (so the frame emits no
                            // free for the local) and that record LEAVES the frame (so its
                            // cascade will free what it holds).  Both halves are load-bearing:
                            // without the first, a capture the record only borrows loses its
                            // sole release; without the second, a record left behind dies with
                            // no free of its own — the fn-ref type carries `Deps::frame1` so the
                            // sweep skips it — and its cascade never runs.
                            || (capture_adoption_owns_free(
                                data,
                                function,
                                &self.capture_build_backing,
                                witness,
                            ) && escaping_record_holds(data, function, self.d_nr, witness)))
                    {
                        // loft#1317 — the buffer an inline record literal minted, whose store
                        // the local it was aliased into is now HANDING TO THE CALLER.  This
                        // free is forced (`is_work_ref`) and so ran even though `leaves_frame`
                        // suppressed the local's own: `fn f() -> S? { c: S? = S { x: 5 }; c }`
                        // returned a released store on both backends, right by luck on an
                        // ordinary build and `0xDEADBEEF` under `LOFT_POISON=1`.
                        //
                        // Conditional on the local being a RETURN source, and that condition is
                        // the whole of the rule.  Where the local is NOT returned, this plain
                        // free is the store's only release — the local may be captured (the
                        // record adopted it and the frame emits nothing), or carry no free of
                        // its own at all — and making it conditional strands the store.
                        // Measured both ways: `1181-a-captured-struct-…` leaks a `Circle` and
                        // `810-method-return-buffer` an `M` when this arm fires unconditionally.
                        //
                        // `OpFreeRefIfDistinct` then answers the two return shapes at run time:
                        // the local still names the buffer's store (alias -> decline, the caller
                        // owns it), or it was reassigned since (differ -> free, the literal
                        // store is dead).
                        ls.push(Value::Call(
                            data.def_nr("OpFreeRefIfDistinct"),
                            vec![Value::Var(v), Value::Var(witness)],
                        ));
                    } else if let Some(buffers) = self.witness_buffer.get(&v).cloned()
                        // loft#3198 — not a temp a captured local is read from: its buffer is
                        // never minted ahead (`reuse_record_buffers`), so what decides is
                        // whether the closure took the store, which the legs below ask.
                        && (!function.is_compiler_generated(v)
                            || crate::keys::joined_view_capture_off()
                            || super::capture_builds::lift_viewed_capture(
                                data,
                                function,
                                &self.capture_build_backing,
                                &self.lift_viewers,
                                v,
                            )
                            .is_none()
                                && join_capture_witness(
                                    data,
                                    function,
                                    &self.capture_build_backing,
                                    v,
                                )
                                .is_none())
                    {
                        // `v` is an inner-scoped witness whose store is the outer
                        // `__ref_N` buffer (adoption).  Skip the per-iteration free when
                        // they still alias so the buffer stays reserved across iterations;
                        // the buffer's own function-exit `OpFreeRef` releases it once.
                        //
                        // Only the free is skipped on adoption; the drop still runs, since
                        // the value held in that iteration's slot has ended.
                        // `@FR-H-FreeTwice` — where an arm left `v` naming a temporary that
                        // releases its own store (`Scopes::lift_viewers`: a hoisted lift, a
                        // `?? return` chain's `_ncr_N`), both the hook and the free stand down,
                        // as in the plain leg below (loft#2552: in a loop body this leg ran
                        // the hook the chain's temp ran again).
                        let lv_guard = self.lift_viewer_guard(v, data);
                        if let Some(hook) = unless_moved(v, self.scope_end_hook(function, v, data, arm_dropped)) {
                            ls.push(lv_guard(hook));
                        }
                        // Several buffers — one per arm of the value branch `v` was bound
                        // from — free only where `v` aliases NONE of them; the single-buffer
                        // case is the one op.
                        if let [buffer] = buffers[..] {
                            ls.push(lv_guard(Value::Call(
                                data.def_nr("OpFreeRefIfDistinct"),
                                vec![Value::Var(v), Value::Var(buffer)],
                            )));
                        } else {
                            let mut free = call("OpFreeRef", v, data);
                            for &buffer in buffers.iter().rev() {
                                free = v_if(
                                    Value::Call(
                                        data.def_nr("OpDistinctStore"),
                                        vec![Value::Var(v), Value::Var(buffer)],
                                    ),
                                    free,
                                    Value::Null,
                                );
                            }
                            ls.push(lv_guard(free));
                        }
                    } else if inject_drop_free() == Some(function.name(v)) {
                        // @PLN94 TEST-ONLY positive control (never set in production; one cached env
                        // read/process): drop the scope-exit free for the NAMED owned var, injecting
                        // a genuine leak. The store records must report it — the true-positive
                        // gate. Mirrors LOFT_NO_A1B / LOFT_STORE_GUARD_INJECT.
                    } else if let Some(c) = super::capture_builds::lift_viewed_capture(
                        data,
                        function,
                        &self.capture_build_backing,
                        &self.lift_viewers,
                        v,
                    ) {
                        // loft#2756 — a temp a captured local views on one path: the closure
                        // record adopting the local releases that store from its build on, so
                        // the temp is let go with a null right after the build
                        // (`insert_lift_let_go`) and every exit releases it plainly — the store
                        // before the build, nothing after it (`@FR-H-FreeTwice`).
                        self.lift_let_go.push((v, c));
                        if let Some(hook) = unless_moved(v, self.scope_end_hook(function, v, data, arm_dropped)) {
                            ls.push(hook);
                        }
                        ls.push(Value::Call(data.def_nr("OpFreeRef"), vec![Value::Var(v)]));
                    } else if let slots = super::capture_builds::join_capture_slots(
                        data,
                        self.database,
                        function,
                        self.d_nr,
                        &self.capture_build_backing,
                        v,
                        |c| {
                            self.var_scope
                                .get(&c)
                                .is_some_and(|s| *s != self.scope && !self.stack.contains(s))
                        },
                    )
                        && !slots.is_empty()
                    {
                        // loft#3118, `@FR-L-CapOwn` — one arm of a join whose captured local
                        // cannot say who releases it: bound again behind the build, or built on
                        // some runs only.  The records' slots say it, read ahead of their own
                        // releases.
                        let hook = unless_moved(v, self.scope_end_hook(function, v, data, arm_dropped));
                        guarded.push(super::capture_builds::free_unless_slot_holds(
                            v, &slots, hook, data,
                        ));
                    } else if let Some(c) =
                        join_capture_witness(data, function, &self.capture_build_backing, v)
                    {
                        // loft#1721 — one arm of a join a closure record adopted: released
                        // unless the capture holds this store (`join_capture_witness`).
                        if let Some(hook) = unless_moved(v, self.scope_end_hook(function, v, data, arm_dropped)) {
                            ls.push(hook);
                        }
                        ls.push(Value::Call(
                            data.def_nr("OpFreeRefIfDistinct"),
                            vec![Value::Var(v), capture_store(function, c, data)],
                        ));
                    } else if let Some((w, pos)) = reassigned_join_capture_slot(
                        data,
                        self.database,
                        function,
                        self.d_nr,
                        &self.capture_build_backing,
                        v,
                    ) {
                        // loft#1725 — the same release for a capture REASSIGNED after its
                        // build, witnessed by the record's slot rather than the local.  A
                        // record never built (the build sat on a path that did not run) holds
                        // nothing, and the arm is the frame's outright.
                        if let Some(hook) = unless_moved(v, self.scope_end_hook(function, v, data, arm_dropped)) {
                            ls.push(hook);
                        }
                        let held = Value::Call(
                            data.def_nr("OpGetDbRef"),
                            vec![Value::Var(w), Value::Int(i32::from(pos))],
                        );
                        let unless_held = Value::Call(
                            data.def_nr("OpFreeRefIfDistinct"),
                            vec![Value::Var(v), held],
                        );
                        let built = v_if(
                            Value::Call(data.def_nr("OpRefIsNull"), vec![Value::Var(w)]),
                            Value::Boolean(false),
                            Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(w)]),
                        );
                        ls.push(v_if(built, unless_held, call("OpFreeRef", v, data)));
                    } else {
                        // The type's scope-end hook, immediately BEFORE the free that ends
                        // the value's life — unless `v` is a buffer whose witness already
                        // ran it.
                        // `@FR-H-FreeTwice` — where a branch arm left `v` naming a hoisted
                        // lift's store (`Scopes::lift_viewers`), that lift releases it — its hook
                        // and its free: `v`'s own hook and free run only where `v` names none of
                        // them.  An extra guard can only REFUSE a release, and each store it
                        // refuses is one the lift releases.  The hook is guarded with the free:
                        // left bare it ran the type's drop on a record the lift had already
                        // freed (`r = if c { f() ?? return } else { … }`).
                        let guard = self.lift_viewer_guard(v, data);
                        // A collection buffer's hook runs over the binding it delivered to
                        // (`delivered_binding`).  A binding whose scope has ended ran that hook
                        // at its own end and emptied the vector (the scope-end clause above), so
                        // the buffer runs none here: the hook would name a local outside its
                        // block.  Nor where the walk has not reached the binding yet, an exit in
                        // front of the call that fills the buffer (`if c { return []; } return
                        // f() ?? [R {}];`): nothing was delivered.  `LOFT_NO_BUFFER_HOOK_SCOPE=1`.
                        let binding_ended = !crate::env_once!(
                            std::env::var_os("LOFT_NO_BUFFER_HOOK_SCOPE").is_some()
                        ) && matches!(function.tp(v).base(), Type::Vector(_, _))
                            && super::drops::delivered_binding(function, v).is_some_and(|b| {
                                self.var_scope.get(&b).map_or_else(
                                    || !function.is_argument(b),
                                    |s| *s != self.scope && !self.stack.contains(s),
                                )
                            });
                        if !is_buffer
                            && !binding_ended
                            && let Some(hook) = unless_moved(v, self.scope_end_hook(function, v, data, arm_dropped))
                        {
                            ls.push(guard(hook));
                        }
                        ls.push(guard(call("OpFreeRef", v, data)));
                    }
                }
            }
            // A generator HANDLE owns its coroutine frame, and through it every heap local
            // the generator body allocated.  `Type::Iterator` was absent from the heap block
            // above, so no scope carried a free for one: a generator whose consumer stopped
            // early never reached the tail where its own `OpFreeRef`s live, and the vector it
            // was walking stayed allocated for the rest of the program (loft#835).  Stopping
            // early is ordinary code — iterating until a match is found and breaking is the
            // main reason to reach for a generator at all.
            //
            // Ownership is unconditional here because a handle is never a view of somebody
            // else's store, so `Type::Iterator` carries no dep list to consult.  A handle
            // being RETURNED is already skipped by the `v == ret_var` test at the top of the
            // loop, and a parameter never enters this sweep, so the caller keeps its own.
            // Freeing an already-exhausted handle is safe: the frame carries a generation
            // stamp the free checks, so a stale handle cannot reach a recycled slot.
            //
            // A handle MOVED into a field or an element (loft#1585) is the container's to free.
            // One moved in a branch arm is freed on the paths that did not move it.
            if matches!(function.tp(v).base(), Type::Iterator(..))
                && !function.is_skip_free(v)
                && !self.drop_transferred.contains(&v)
            {
                let free = call("OpFreeRef", v, data);
                ls.push(match self.handed_off.get(&v) {
                    Some(&flag) => v_if(Value::Var(flag), Value::Null, free),
                    None => free,
                });
            }
            // free the closure DbRef embedded at offset+4 in a fn-ref slot.
            // The 16-byte fn-ref stack slot is reclaimed by FreeStack, but the closure
            // store record at offset+4 must be explicitly freed via OpFreeRef.
            if let Type::Function(..) = function.tp(v) {
                // fn-ref variables OWN their closure store. The dep list
                // tracks captured variables, not store borrowing. Always
                // emit OpFreeRef unless the fn-ref is the return value.
                // H2 step 5: the declared return's closure-work-var note is
                // a TAGGED callee-frame entry — decode it (a raw `contains`
                // never matches the tagged value, and an explicit
                // `return adder;` reaches here with an empty block-result
                // dep list, so the closure record would be freed under the
                // escaping fn-ref).
                let ret_carries = data.def(self.d_nr).returned.deps_ref().is_some_and(|d| {
                    d.entries()
                        .any(|e| matches!(e, crate::data::DepEntry::CalleeFrame(w) if w == v))
                });
                // …and the fn-ref this return actually DELIVERS, which the declared type's
                // note does not name: it is published once per lambda and OVERWRITTEN, so the
                // last lambda BUILT wins wherever a function makes more than one.  A closure
                // returned through a local, with another built after it, was therefore freed
                // under the escaping fn-ref — and freeing it cascades into everything it
                // captured, which is how the caller read a released record.
                // `return_sources` is the path-local fact this frame already has, and it names
                // the value rather than the build order.
                // …and the fn-ref that carries a record OUT through a `&fn(…)` link, the
                // route loft#1443 opened.  The free below is what TRIGGERS the capture
                // cascade, so emitting it for a fn-ref whose record the caller now holds
                // destroys the closure the caller was just handed — `h = fn() { d.a };
                // out = h;` kept the record (the heap sweep's own link term) and then had
                // it taken by this one.  Asked THROUGH `closure_records_of_source`, the one
                // home `link_written_closure_records` itself reads, so the two cannot
                // disagree about which record a fn-ref holds — restating it here as a dep
                // walk of its own is what let this side read the list in a space the other
                // side never does.
                let mut carried: Vec<u16> = Vec::new();
                closure_records_of_source(data, function, v, &mut carried);
                let link_carries = matches!(function.tp(v), Type::Function(..))
                    && carried
                        .iter()
                        .any(|w| link_delivered.contains(w) && !self.closure_keep.decides_link(*w));
                // A return's dep on the fn-ref says its value was computed FROM it; only a
                // returned fn-ref can carry the closure out.  Asked for a name whose release
                // is decided by store identity (`@FR-L-CapKeep`), where reading `"{g()}"`
                // as a delivery left the record `g` alone holds unreleased.
                let keep_holder = self.closure_keep.gated && self.closure_keep.holders.contains(&v);
                // De Morgan of `!(keep_holder && !is_fn)`, which clippy reads as non-minimal.
                // Written this way round on purpose: the dep test leads, and the exception
                // reads as "unless this is a kept holder that is not itself a function".
                //
                // `@FR-L-CapKeep` — and only a result that can HOLD a closure carries one out: a
                // `text` or scalar result computed from `g()` holds none, so its dep on `g` is
                // no delivery, and reading it as one left the record `g` holds unreleased
                // (`fn t() -> text { g = mkf(4); "{g()}" }`).
                let holds_closure = !matches!(
                    tp.base(),
                    Type::Text(_)
                        | Type::Integer(_)
                        | Type::Boolean
                        | Type::Float
                        | Type::Single
                        | Type::Character
                        | Type::Void
                        | Type::Never
                        | Type::Null
                        | Type::Enum(_, false, _)
                );
                let dep_delivers = tp.depend().contains(&v)
                    && holds_closure
                    && (!keep_holder || matches!(tp.base(), Type::Function(..)));
                let leaves_frame = dep_delivers
                    || ret_carries
                    || link_carries
                    || v == ret_var
                    || return_sources.contains(&v);
                // The free above is what TRIGGERS the capture cascade (see the
                // `captured_ref` note earlier in this function: the frame's own free of a
                // captured cell is suppressed, so the record's cascade is its sole
                // owner).  That makes this fn-ref's scope the lifetime of everything it
                // captured — which is only right while the fn-ref is not scoped TIGHTER
                // than the record it points at.
                //
                // A closure written in a nested block is exactly that: the binding lives
                // in the block, the `___clos_N` record and the `__bx_<n>` cell are frame
                // vars one scope out.  Freeing through the binding at the block's end
                // then cascaded into a cell the frame still reads —
                // `fn f(n) { { b = fn(k) { n = n + k }; b(1); } n + 4 }` read
                // 0xDEADBEEF under LOFT_POISON, and plausible-looking stale bytes
                // without it.  Both backends, every scalar type, and a captured LOCAL as
                // readily as a parameter.
                //
                // The record carries its own scope-exit free (it is a plain OWNS frame
                // var, not a capture, so nothing suppresses it), and that one runs at the
                // right time.  So when the record sits in a different scope, leave the
                // cascade to it.  A fn-ref with no local record — a parameter, a call
                // result — keeps its free: nothing else would ever release it.
                // Where the record moved to the fn-ref it was built for, the local holds none.
                let one_name = self.closure_keep.one_name;
                let record_outlives = !one_name
                    && function.tp(v).depend().iter().any(|&r| {
                        r != v
                            && (r as usize) < function.count() as usize
                            && self.var_scope.get(&r) != self.var_scope.get(&v)
                    });
                // loft#1869, `@FR-L-CapOwn` — a closure record that captured this fn-ref adopts
                // the record it holds, and its cascade is the release.
                let adopted =
                    capture_adoption_owns_free(data, function, &self.capture_build_backing, v);
                // `@FR-H-FreeTwice` — the return being swept releases this fn-ref's record inside
                // its arms (`free_record_in_omitting_arms`): a local record releases through
                // itself, so a release through the fn-ref as well freed it twice (attic 1444,
                // `if pick { return a; } return b;`).  `LOFT_NO_ARM_RELEASED_FNREF_STAND_DOWN=1`
                // releases both.
                // The type names the last closure the text gave it, and the frame may have given it
                // an earlier one (`s2 = fn…; if c { s2 = s1; }`).
                let earlier = super::capture_adoption::records_behind(
                    function,
                    data.body(self.d_nr).code(),
                    v,
                );
                let local_records: Vec<u16> = carried
                    .iter()
                    .copied()
                    .chain(earlier)
                    .filter(|&r| r < function.count() && function.label(r).starts_with("___clos_"))
                    .collect();
                // An arm that answers another name which may hold the record leaves it alone
                // (`r = pick(f); r`): then this name's release, which stands down for that one, is
                // the record's.  Where the text or the arm says which closure leaves
                // (`answer_settles_records`), the arm released the others.
                let left_alone = keep_holder
                    && ret_var != u16::MAX
                    && ret_var != v
                    && self.closure_keep.holders.contains(&ret_var)
                    && !crate::keys::hand_back_name_off()
                    && !super::capture_adoption::answer_settles_records(
                        function,
                        data.body(self.d_nr).code(),
                        ret_var,
                    )
                    && local_records.iter().any(|&r| {
                        super::capture_adoption::arm_value_delivers_record(
                            data,
                            &Value::Var(ret_var),
                            r,
                            function,
                            data.body(self.d_nr).code(),
                        )
                    });
                let arm_released = !left_alone
                    && !one_name
                    && !local_records.is_empty()
                    && local_records
                        .iter()
                        .all(|r| self.arm_released_records.contains(r))
                    && !local_records.iter().any(|&r| {
                        self.name_outlives_arm_release(function, data.body(self.d_nr).code(), v, r)
                    })
                    && !crate::env_once!(
                        std::env::var_os("LOFT_NO_ARM_RELEASED_FNREF_STAND_DOWN").is_some()
                    );
                let may_free =
                    !leaves_frame && !function.is_skip_free(v) && !record_outlives && !arm_released;
                let emit = may_free && !adopted;
                // `@FR-L-CapOwn` — where the build that adopted this closure sits on a path, a run
                // that skips it leaves the release with the frame, as for a captured struct.
                if may_free && adopted && self.frame_releases_closure(function, data, v) {
                    let records = owning_record_locals(
                        data,
                        function,
                        self.d_nr,
                        &self.capture_build_backing,
                        v,
                    );
                    if !records.is_empty()
                        && let Some(made_here) =
                            records_only_named_by(data.body(self.d_nr).code(), function, v)
                    {
                        let hook = data
                            .any_closure_drop()
                            .then(|| call("OpDropFnRef", v, data));
                        let release = free_unless_record_built(v, &records, None, hook, data);
                        guarded.push(if made_here.any_of {
                            release_each(release, &made_here.records, function, data)
                        } else {
                            also_forget(release, &made_here.records, data)
                        });
                    }
                }
                if emit {
                    if scope_debug {
                        eprintln!(
                            "[scope_debug] freeing closure of fn-ref '{}' (var={v}, scope={})",
                            function.name(v),
                            self.var_scope.get(&v).copied().unwrap_or(u16::MAX),
                        );
                    }
                    // `@FR-L-CapOwn` — a fn-ref no local record releases (a call result, a
                    // parameter) holds a record that LEFT its frame, and the release it took
                    // over runs the hooks as well as freeing the store.  Which lambda it holds
                    // is a run-time fact, so the cascade is dispatched on its `d_nr`
                    // (loft#1609).  A local record releases through itself and needs no op.
                    let local_record = carried.iter().any(|&r| {
                        r < function.count() && function.label(r).starts_with("___clos_")
                    });
                    // `@FR-L-CapKeep` — in a frame whose names are compared by store, the
                    // fn-ref stands down where a record or another live name holds the same
                    // store, and is otherwise the record's LAST name: its release is the whole
                    // of one, hooks included, whether or not a local record built it.
                    let keep = self.closure_keep.gated && self.closure_keep.holders.contains(&v);
                    if keep {
                        ls.extend(self.closure_keep_stand_down(v, function, data));
                    }
                    // A fn-ref with a local record of its own may hold ANOTHER record by now — a
                    // closure written into it through a `&fn` link (loft#1463) — so its release
                    // dispatches on what it holds.  The cascade runs only on a live store
                    // (`OpDropFnRef` asks, as `OpStoreLive` does at a record's own release), so
                    // where the local record already released this store nothing runs twice.
                    let _ = (keep, local_record);
                    if data.any_closure_drop() {
                        ls.push(call("OpDropFnRef", v, data));
                    }
                    ls.push(call("OpFreeRef", v, data));
                    // A frame the closure-keep pass gates decides these releases by store
                    // identity already, in an order its own stand-downs rely on.
                    if !keep {
                        let held = carried
                            .iter()
                            .copied()
                            .filter(|&r| !self.closure_keep.record_moved(r))
                            .collect();
                        fnref_releases.push((v, held));
                    }
                }
            }
        }
        // Const-parameter immutability is enforced statically at compile time (and via
        // `read_only` clones on `par` workers), so scope exit emits no const-param unlock.
        // `scope_debug`: report Reference vars in `var_order` whose scope is outside the
        // active scope chain ("orphaned" vars).
        if scope_debug {
            let chain: HashSet<u16> = {
                let mut s = HashSet::default();
                let mut sc = self.scope;
                let mut pos = self.stack.len();
                loop {
                    if sc == 0 {
                        break;
                    }
                    s.insert(sc);
                    if sc == to_scope {
                        break;
                    }
                    if pos == 0 {
                        break;
                    }
                    pos -= 1;
                    sc = self.stack[pos];
                }
                s
            };
            for &v in &self.var_order {
                if v == ret_var {
                    continue;
                }
                let v_scope = *self.var_scope.get(&v).unwrap_or(&0);
                if v_scope == 0 {
                    continue;
                }
                if !chain.contains(&v_scope)
                    && function.tp(v).is_heap_owned()
                    && !function.is_skip_free(v)
                {
                    eprintln!(
                        "[scope_debug] ORPHANED heap var '{}' (var={v}): \
                         its scope={v_scope} is not in the chain to to_scope={to_scope}",
                        function.name(v),
                    );
                }
            }
        }
        // @PLN87 P2.1 — function exit (`to_scope == 1` is the body scope; every
        // `return` and the tail both free up to it).  For each rebindable heap
        // param, free its CURRENT store iff it differs from the caller-supplied
        // original (witness) captured at entry: a wholesale-reassigned param
        // points at a callee-owned FRESH store (freed here), while an
        // un-reassigned or field-only-mutated param still equals its witness
        // (`OpFreeRefIfDistinct` no-ops, the caller owns + frees it).  The
        // runtime distinctness check makes this sound across conditional and
        // repeated rebinds.  Arguments are deliberately excluded from the normal
        // `variables()` sweep ("never return function arguments"), so this is the
        // sole site that frees a rebound param.  Loop scopes / nested blocks use
        // `to_scope >= 2`, so a `break`/`continue`/block-exit never fires this.
        if to_scope == 1 {
            let free_distinct = data.def_nr("OpFreeRefIfDistinct");
            for (param, orig) in function.rebind_params() {
                // A rebound buffer parameter this exit HANDS OUT is not released here: the
                // caller takes it (`@FR-O-Buffer`).  Its call site already decides per run — it
                // copies a fresh store with `COPY_FREE_SOURCE` and protects its own argument
                // — so a release here would free the store the return is about to read.
                if param == ret_var || return_sources.contains(&param) {
                    continue;
                }
                ls.push(Value::Call(
                    free_distinct,
                    vec![Value::Var(param), Value::Var(orig)],
                ));
            }
            // `(G-Hold)`, loft#1708 — a generator HOLDS every handle it was handed (its caller
            // took a hold for the frame, `retain_shared_handles`), and gives it back at its end.
            // An abandoned frame gives it back through `free_coroutine` instead.
            if matches!(data.def(self.d_nr).returned.base(), Type::Iterator(..)) {
                for param in 0..function.count() {
                    if function.is_argument(param)
                        && matches!(function.tp(param).base(), Type::Iterator(..))
                    {
                        ls.push(call("OpFreeRef", param, data));
                    }
                }
            }
        }
        fnref_stand_down(
            &mut ls,
            &fnref_releases,
            function,
            data,
            &self.closure_keep.classes,
        );
        let found = self
            .captured_fnref_sets
            .get_or_insert_with(|| captured_fnref_sets(data, function, self.d_nr));
        captured_record_stand_down(
            &mut ls,
            function,
            data,
            self.d_nr,
            found,
            &self.capture_build_backing.branch_shared,
        );
        captured_view_stand_down(&mut guarded, function, data);
        if !guarded.is_empty() {
            guarded.append(&mut ls);
            ls = guarded;
        }
        if !scratches.is_empty() {
            scratches.append(&mut ls);
            ls = scratches;
        }
        if !let_go.is_empty() {
            let_go.append(&mut ls);
            ls = let_go;
        }
        self.pair_literal_buffers(&mut ls, data, function, return_sources);
        readers_before_their_witnesses(&mut ls, data);
        fn_refs_let_go_before_records(&mut ls, data);
        ls.extend(pass_records.into_iter().map(|r| v_set(r, Value::Null)));
        ls
    }

    /// `@FR-O-Buffer` — a literal's buffer and the local that adopted it name ONE store, and
    /// where this sweep frees both, the local is its owner: the buffer's plain free becomes
    /// `OpFreeRefIfDistinct(buffer, local)`, a free only where the local was reassigned away
    /// from it.  It moves ahead of the local's first mention, because a free resets the local
    /// on C and `--native`, and a guard read after that compares against null.  A local this
    /// sweep does not free keeps the buffer's plain free: that is then the store's only release
    /// (a captured local, one with no free of its own — loft#1317's measurements).
    /// `LOFT_NO_LITERAL_BUFFER_PAIR=1` keeps every buffer's plain free.
    ///
    /// `returned` is this exit's return sources: a local among them is released by the return
    /// itself — handed to the caller, or freed by identity against the value returned after
    /// this sweep (`free_vars`' join leg) — so it holds no free in `ls` and still releases
    /// what it names on this path.
    #[expect(
        clippy::too_many_lines,
        reason = "one walk whose arms share its state; a split would pass that state through every part"
    )]
    fn pair_literal_buffers(
        &mut self,
        ls: &mut Vec<Value>,
        data: &Data,
        function: &Function,
        returned: &HashSet<u16>,
    ) {
        static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *OFF.get_or_init(|| std::env::var("LOFT_NO_LITERAL_BUFFER_PAIR").is_ok_and(|v| v != "0"))
            || self.literal_buffer.is_empty()
        {
            return;
        }
        let free = data.def_nr("OpFreeRef");
        let free_distinct = data.def_nr("OpFreeRefIfDistinct");
        // A free of `w`, plain or behind the lift-view guard (`if OpDistinctStore(w, lift) free`,
        // `Scopes::lift_viewers`): guarded, `w` still releases what it holds wherever it names no
        // lift's store, which is the only place it can hold the buffer's (loft#2475).
        fn frees_var(op: &Value, w: u16, free: u32, free_distinct: u32) -> bool {
            match op.unspan() {
                Value::Call(d, args) => {
                    (*d == free || *d == free_distinct)
                        && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == w)
                }
                Value::If(_, t, e) if matches!(e.unspan(), Value::Null) => {
                    frees_var(t, w, free, free_distinct)
                }
                _ => false,
            }
        }
        let frees = |op: &Value, w: u16| frees_var(op, w, free, free_distinct);
        // A rebound parameter (a local renamed onto the return buffer) releases at exit, through
        // its entry witness, what the caller did not hand it — a release added after this sweep.
        let mut rebound_params: Vec<u16> = function
            .rebind_params()
            .into_iter()
            .map(|(p, _)| p)
            .collect();
        // …and so does a local renamed onto the return buffer (`__rbw_<name>` is its witness).
        rebound_params.extend((0..function.count()).filter(|&p| {
            crate::bind_lowering::is_promoted_return_buffer(data, self.d_nr, function, p)
        }));
        // The buffers whose free this walk has placed.  A placed free is guarded by its adopter,
        // so it reads as a pair again where it went behind `i`: two of them, each moved past the
        // other, never end the walk.
        let mut placed: HashSet<u16> = HashSet::default();
        let mut i = 0;
        while i < ls.len() {
            // The buffer's free may already be guarded against its adopter — a renamed return
            // buffer guards every release against itself (`code = NdNull; … code = cl(…)`):
            // the same pair, and the disarm below applies to it alike.
            let guarded_by_adopter = |args: &[Value], b: u16| {
                !crate::env_once!(std::env::var_os("LOFT_NO_GUARDED_BUFFER_DISARM").is_some())
                    && matches!(args.get(1).map(Value::unspan),
                        Some(Value::Var(x)) if self.literal_buffer.get(&b) == Some(x))
            };
            let paired = match ls[i].unspan() {
                Value::Call(d, args) if *d == free || *d == free_distinct => {
                    match args.first().map(Value::unspan) {
                        Some(Value::Var(b)) if *d == free || guarded_by_adopter(args, *b) => self
                            .literal_buffer
                            .get(b)
                            .filter(|&&w| w != *b && !placed.contains(b))
                            .map(|&w| (*b, w)),
                        _ => None,
                    }
                }
                _ => None,
            };
            let Some((b, w)) = paired else {
                i += 1;
                continue;
            };
            // The adopter's own free declines on this buffer (`witness_buffer`): what it leaves is
            // the buffer's to release, so this free stays as it is.
            // `LOFT_NO_DECLINED_BUFFER_FREE=1` resets the buffer, and nothing releases its store.
            if !crate::keys::env_set("LOFT_NO_DECLINED_BUFFER_FREE")
                && self
                    .witness_buffer
                    .get(&w)
                    .is_some_and(|kept| kept.contains(&b))
            {
                i += 1;
                continue;
            }
            // loft#2766 — …and a CAPTURED adopter is released by the closure record that adopted
            // it (`@FR-L-CapOwn`): the record's cascade frees the store the adopter named at the
            // build, so the buffer releases only where it holds another
            // (`captured_adopter_released`).
            let released_here = ls.iter().any(|op| frees(op, w))
                || rebound_params.contains(&w)
                || super::capture_builds::captured_adopter_released(
                    data,
                    function,
                    &self.capture_build_backing,
                    w,
                );
            // `@FR-H-FreeTwice`, `@FR-O-Owner` — a RETURN SOURCE of this exit is released by
            // the return, not by this sweep, so it holds no free here; it still releases on
            // every path what it names, and only the disarm below applies to it.  Read as
            // unreleased, `x = id(P { … }); x = mk(…); alt(x) ?? x` kept the buffer's guarded
            // free keyed on `x`, and the rebind and the buffer both released the literal's store
            // (a double free on `--native`; the interpreter's early displaced free let the next
            // mint reuse the number, so its guard declined by luck).
            // `LOFT_NO_RETURNED_ADOPTER_DISARM=1` keeps that buffer's free.
            let returned_adopter = !released_here
                && returned.contains(&w)
                && !crate::keys::returned_adopter_disarm_off();
            if !released_here && !returned_adopter {
                i += 1;
                continue;
            }
            // `@FR-H-FreeTwice` — an OWNING local assigned more than once releases the
            // buffer's store on every path: its rebind's displaced free where it moved on, its
            // own free here where it did not.  Paired, the buffer freed it a second time once
            // the local had moved on (`class = Pt { … }; class = pick(class, c)` under strict
            // stores; with slot reuse the guard declined by luck).  So the buffer takes no free.
            // `LOFT_NO_REBOUND_ADOPTER_DISARM=1` keeps the pairing.
            let multi = self.multi_assigned.contains(&w)
                || self
                    .var_mapping
                    .iter()
                    .any(|(o, n)| *n == w && self.multi_assigned.contains(o));
            // A renamed return buffer is an argument by slot, never-free to the sweep, and still
            // releases at exit what the caller did not hand it.
            // @FR-O-Proxy asks free — whether the buffer's free is the store's release;
            // `proxy_says_owned` carries @FR-O-Override's veto.
            // …or one the sweep frees as a LATE owner (a later bind made it one, and the rescan
            // reads it so from the start): the same owner the sweep released above, so an early
            // `return` disarms the buffer as the tail does (the self-hosted elaborator's
            // `tuple_match`: `result = TyVoid; … return …; … result = b.tp`).
            // `LOFT_NO_LATE_OWNER_DISARM=1` reads the proxy alone.
            let owner = function.proxy_says_owned(w)
                || (function.is_argument(w) && rebound_params.contains(&w))
                || (self.late_owners.contains(&w) && !crate::keys::late_owner_disarm_off());
            if multi && owner && !rebound_adopter_disarm_off() {
                ls.remove(i);
                self.adopter_released.insert(b);
                continue;
            }
            if returned_adopter {
                // Not disarmed: the buffer's guard against the returned local stands as it was.
                i += 1;
                continue;
            }
            ls.remove(i);
            placed.insert(b);
            let mentions = |op: &Value| {
                let mut hit = false;
                op.walk(&mut |n| {
                    if matches!(n, Value::Var(x) | Value::Set(x, _) if *x == w) {
                        hit = true;
                    }
                });
                hit
            };
            let at = ls.iter().position(mentions).unwrap_or(ls.len());
            ls.insert(
                at,
                Value::Call(free_distinct, vec![Value::Var(b), Value::Var(w)]),
            );
            if at > i {
                // The slot `i` now holds the op after the one moved; read it next.
                continue;
            }
            i += 1;
        }
    }
}

impl Scopes<'_> {
    /// `@FR-L-CapOwn` — does the sweep of an exit with the locals `in_scope` release capture `c`
    /// by itself on the runs that built no record over it?
    pub(super) fn frame_releases_capture(
        &self,
        function: &Function,
        data: &Data,
        in_scope: &[u16],
        c: u16,
    ) -> bool {
        let builds = &self.capture_build_backing;
        if matches!(function.tp(c).base(), Type::Function(..)) {
            return in_scope.contains(&c) && self.frame_releases_closure(function, data, c);
        }
        (adoption_build_is_conditional(function, builds, c)
            || super::capture_builds::rebound_join_capture(builds, c))
            && super::capture_builds::capture_stores(builds, c)
                .iter()
                .any(|v| in_scope.contains(v))
    }

    /// The same of the closure in fn local `c`.  In a frame whose names are compared by store, its
    /// record local lets go of what `c` holds, so an exit ahead of the build that captures `c`
    /// leaves the release with `c` too.
    fn frame_releases_closure(&self, function: &Function, data: &Data, c: u16) -> bool {
        let builds = &self.capture_build_backing;
        crate::keys::captured_fn_conditional_release()
            && !function.is_skip_free(c)
            && (self.closure_keep.gated && self.closure_keep.holders.contains(&c)
                || adoption_build_is_conditional(function, builds, c))
            && !owning_record_locals(data, function, self.d_nr, builds, c).is_empty()
            && records_only_named_by(data.body(self.d_nr).code(), function, c).is_some()
    }
}

/// `@FR-H-FreeTwice` (owner: a re-free is a defect, not a tolerated case) — a fn-ref and the
/// local closure record it was built over are two names for one store, and each takes its own
/// release at the scope's end: the record's `OpFreeRef(___clos_N)`, then the fn-ref's
/// `OpDropFnRef(f); OpFreeRef(f)`, which frees the same store again.  Where this sweep releases
/// such a record unconditionally, the fn-ref's release runs only for a closure DISTINCT from it
/// — one written into the fn-ref through a `&fn` link since (loft#1463), which no record here
/// releases — and is asked before the record's free, while both still name their stores.
/// `LOFT_NO_FNREF_STAND_DOWN=1` restores the double release.
///
/// `@PLN239` P1c S2 — where every record the fn-ref carries is a Confined or OneHolder build,
/// no `&fn` link can have written another closure into it (a link write reads the fn-ref as a
/// value, which those classes exclude), so its closure IS the record: the guard's answer is
/// always "the same store", and the fn-ref's release is simply not written.
/// `LOFT_NO_CLASSED_STAND_DOWN=1` keeps the guard.
fn fnref_stand_down(
    ls: &mut Vec<Value>,
    releases: &[(u16, Vec<u16>)],
    function: &Function,
    data: &Data,
    classes: &[(u16, crate::scopes::ClosureClass)],
) {
    if crate::env_once!(std::env::var_os("LOFT_NO_FNREF_STAND_DOWN").is_some()) {
        return;
    }
    let free = data.def_nr("OpFreeRef");
    let drop = data.def_nr("OpDropFnRef");
    // A top-level `op(v)` statement's position: statements are inserted around a release after
    // it is emitted, so a release is found by what it is, not where it was put.
    let find = |ls: &[Value], op: u32, v: u16| {
        ls.iter().position(|st| {
            matches!(st.unspan(), Value::Call(d, args) if *d == op
                && matches!(args.as_slice(), [a] if matches!(a.unspan(), Value::Var(x) if *x == v)))
        })
    };
    for (v, carried) in releases.iter().rev() {
        let records: Vec<u16> = carried
            .iter()
            .copied()
            .filter(|&r| {
                r != *v
                    && r < function.count()
                    && function.label(r).starts_with("___clos_")
                    && find(ls, free, r).is_some()
            })
            .collect();
        let Some(end) = find(ls, free, *v) else {
            continue;
        };
        if records.is_empty() {
            continue;
        }
        let start = match end.checked_sub(1) {
            Some(p) if find(&ls[p..=p], drop, *v).is_some() => p,
            _ => end,
        };
        // Asked BEFORE the record's own free: a free resets the variable it names, so after it
        // the record does not name the store the fn-ref's closure is compared with.
        // A record's release is its hook (`if <live> <cascade>(r)`) and then its free: the
        // guard goes ahead of the pair, never between them.
        let hook_of = |st: &Value, r: u16| {
            matches!(st.unspan(), Value::If(_, t, _) if matches!(t.unspan(), Value::Call(_, a)
                if matches!(a.as_slice(), [x] if matches!(x.unspan(), Value::Var(y) if *y == r))))
        };
        let at = records
            .iter()
            .filter_map(|&r| {
                let p = find(ls, free, r)?;
                Some(if p > 0 && hook_of(&ls[p - 1], r) {
                    p - 1
                } else {
                    p
                })
            })
            .min()
            .map_or(start, |p| p.min(start));
        let release: Vec<Value> = ls.drain(start..=end).collect();
        let one_holder = |r: u16| {
            classes.iter().any(|&(c, k)| {
                c == r
                    && matches!(
                        k,
                        crate::scopes::ClosureClass::Confined
                            | crate::scopes::ClosureClass::OneHolder
                    )
            })
        };
        if records.iter().all(|&r| one_holder(r))
            && !crate::env_once!(std::env::var_os("LOFT_NO_CLASSED_STAND_DOWN").is_some())
        {
            continue;
        }
        let guarded = records
            .iter()
            .rev()
            .fold(Value::Insert(release), |inner, &r| {
                v_if(
                    Value::Call(
                        data.def_nr("OpDistinctStore"),
                        vec![call("OpFnRefClosure", *v, data), Value::Var(r)],
                    ),
                    inner,
                    Value::Null,
                )
            });
        ls.insert(at, guarded);
    }
}

/// `@FR-H-FreeTwice`, `@FR-L-CapOwn` (loft#1869) — a closure record that captured a fn-ref
/// (`OpSetDbRef(R, off, OpFnRefClosure(h))`) adopts the record `h` was built over: its cascade
/// frees the store in slot `off`.  That record's own variable `r` still takes a free at the
/// scope's end, of the same store.  Where this sweep releases both `R` (its cascade and free) and
/// `r` unconditionally, `r` hands the store to `R` first — set to the null sentinel ahead of
/// `R`'s release pair whenever `R` is live (the cascade's own test) and its slot names `r`'s
/// store — so `r`'s free does nothing.  `LOFT_NO_CAPTURED_RECORD_STAND_DOWN=1` restores the
/// double release.
/// The syntactic half of [`captured_record_stand_down`]'s search, a function of the body (and
/// of which locals are function-typed) alone, so one scan finds it once.
pub(super) struct CapturedFnRefs {
    /// Every `OpSetDbRef(R, off, OpFnRefClosure(h, …))`, in walk order, as `(R, off, h)`.
    sets: Vec<(u16, i32, u16)>,
    /// Per function-typed local, every record a fn-ref bound to it was built over — empty
    /// when there are no `sets` or the rebound clause is switched off.
    fn_records: super::HashMap<u16, Vec<u16>>,
}

fn captured_fnref_sets(data: &Data, function: &Function, d_nr: u32) -> CapturedFnRefs {
    let set_dbref = data.def_nr("OpSetDbRef");
    let fn_closure = data.def_nr("OpFnRefClosure");
    let mut sets = Vec::new();
    data.body(d_nr).code.walk(&mut |n| {
        if let Value::Call(d, args) = n
            && *d == set_dbref
            && let [Value::Var(big), Value::Int(off), held] = args.as_slice()
            && let Value::Call(c, cargs) = held.unspan()
            && *c == fn_closure
            && let Some(Value::Var(h)) = cargs.first().map(Value::unspan)
        {
            sets.push((*big, *off, *h));
        }
    });
    let rebound_fix = !crate::env_once!(crate::keys::env_set(
        "LOFT_NO_REBOUND_CAPTURED_FN_STAND_DOWN"
    ));
    let mut fn_records: super::HashMap<u16, Vec<u16>> = super::HashMap::default();
    if rebound_fix && !sets.is_empty() {
        data.body(d_nr).code.walk(&mut |n| {
            if let Value::Set(f, rhs) = n.unspan()
                && matches!(function.tp(*f).base(), Type::Function(..))
            {
                rhs.walk(&mut |m| {
                    if let Value::FnRef(_, r, _) = m.unspan()
                        && *r != u16::MAX
                    {
                        let list = fn_records.entry(*f).or_default();
                        if !list.contains(r) {
                            list.push(*r);
                        }
                    }
                });
            }
        });
    }
    CapturedFnRefs { sets, fn_records }
}

#[expect(
    clippy::too_many_lines,
    reason = "tracks captured closure-record and rebound fn-ref stand-downs in one pass"
)]
fn captured_record_stand_down(
    ls: &mut Vec<Value>,
    function: &Function,
    data: &Data,
    d_nr: u32,
    found: &CapturedFnRefs,
    borrowed: &super::HashSet<(u32, u16)>,
) {
    if crate::env_once!(std::env::var_os("LOFT_NO_CAPTURED_RECORD_STAND_DOWN").is_some()) {
        return;
    }
    let free = data.def_nr("OpFreeRef");
    let distinct = data.def_nr("OpDistinctStore");
    let all_fn_records = &found.fn_records;
    // A capture its record borrows is the frame's to release, so no name stands down for it
    // (`borrow_branch_shared`).
    let sets: Vec<(u16, i32, u16)> = found
        .sets
        .iter()
        .copied()
        .filter(|&(big, _, h)| {
            !matches!(function.tp(big).base(), Type::Reference(r, _) if borrowed.contains(&(*r, h)))
        })
        .collect();
    if sets.is_empty() {
        return;
    }
    let rebound_fix = !crate::env_once!(crate::keys::env_set(
        "LOFT_NO_REBOUND_CAPTURED_FN_STAND_DOWN"
    ));
    // (capturing record R, slot offset, the record r the captured fn-ref was built over).
    let mut adopted: Vec<(u16, i32, u16)> = Vec::new();
    for &(big, off, h) in &sets {
        if !function.label(big).starts_with("___clos_") {
            continue;
        }
        let extra = all_fn_records.get(&h).map_or(&[][..], Vec::as_slice);
        for r in function
            .tp(h)
            .depend()
            .into_iter()
            .chain(extra.iter().copied())
        {
            if r != big
                && r < function.count()
                && function.label(r).starts_with("___clos_")
                && !adopted.contains(&(big, off, r))
            {
                adopted.push((big, off, r));
            }
        }
    }
    let plain_free = |ls: &[Value], x: u16| {
        ls.iter().position(|st| {
            matches!(st.unspan(), Value::Call(d, a) if *d == free
                && matches!(a.as_slice(), [v] if matches!(v.unspan(), Value::Var(y) if *y == x)))
        })
    };
    let hook_of = |st: &Value, x: u16| {
        matches!(st.unspan(), Value::If(_, t, _) if matches!(t.unspan(), Value::Call(_, a)
            if matches!(a.as_slice(), [v] if matches!(v.unspan(), Value::Var(y) if *y == x))))
    };
    let keep_stand_down_of = |st: &Value, x: u16| {
        matches!(st.unspan(), Value::If(c, _, _) if matches!(c.unspan(), Value::Call(d, a)
            if *d == distinct
                && matches!(a.first().map(Value::unspan), Some(Value::Var(y)) if *y == x)))
    };
    let fklink_stmt = |st: &Value| {
        matches!(st.unspan(), Value::Set(v, _)
            if *v < function.count() && function.label(*v).starts_with("__fklink_"))
    };
    // A record confined to one loop pass BORROWS what it captured (`@FR-L-CapOwn`): its cascade
    // releases nothing, so nothing is handed to it.  Walked only when a candidate asks.
    let confined = std::cell::OnceCell::new();
    let big_cascades = |big: u16, ls: &[Value]| -> bool {
        let confined = confined.get_or_init(|| {
            super::closure_keep::pass_confined_records(data, function, &data.body(d_nr).code)
        });
        if matches!(function.tp(big).base(), Type::Reference(rec, _) if confined.contains(rec)) {
            return false;
        }
        if let Some(big_at) = plain_free(ls, big) {
            big_at > 0 && hook_of(&ls[big_at - 1], big)
        } else {
            rebound_fix
                && closure_record_leaves_frame(data, function, d_nr, big)
                && matches!(function.tp(big).base(), Type::Reference(rec, _)
                    if data.drop_cascade_nr(*rec) != u32::MAX)
        }
    };
    let mut valid: Vec<(u16, i32, u16)> = adopted
        .into_iter()
        .filter(|&(big, _, r)| plain_free(ls, r).is_some() && big_cascades(big, ls))
        .collect();
    let mut holder_handovers: Vec<(u16, i32, u16)> = Vec::new();
    if rebound_fix {
        for &(big, off, h) in &sets {
            if function.label(big).starts_with("___clos_")
                && h < function.count()
                && matches!(function.tp(h).base(), Type::Function(..))
                && plain_free(ls, h).is_some()
                && big_cascades(big, ls)
                && !holder_handovers.contains(&(big, off, h))
            {
                holder_handovers.push((big, off, h));
            }
        }
    }
    if valid.is_empty() && holder_handovers.is_empty() {
        return;
    }
    // `@FR-L-CapOwn`, `@FR-H-FreeTwice` — order innermost-first (read-before-null): an entry
    // `(big, _, r)` writes `r = null`, so any inner entry `(r, _, inner)` that still reads `r`
    // must run before `r` is nulled; and every stand-down must run ahead of the earliest
    // `closure_keep` stand-down, cascade, or free of any participating record.
    // `LOFT_NO_CAPTURED_STAND_DOWN_ORDER=1` keeps each stand-down at `big`'s own hook.
    if crate::env_once!(crate::keys::env_set("LOFT_NO_CAPTURED_STAND_DOWN_ORDER")) {
        for (big, off, r) in valid {
            if let Some(big_at) = plain_free(ls, big)
                && big_at > 0
                && hook_of(&ls[big_at - 1], big)
            {
                ls.insert(big_at - 1, record_stand_down_stmt(data, big, off, r));
            }
        }
        return;
    }
    let mut ordered: Vec<(u16, i32, u16)> = Vec::with_capacity(valid.len());
    while !valid.is_empty() {
        let pos = valid
            .iter()
            .position(|&(_, _, r)| !valid.iter().any(|&(b, _, _)| b == r))
            .unwrap_or(0);
        ordered.push(valid.remove(pos));
    }
    let drop_fn = data.def_nr("OpDropFnRef");
    let drop_fn_of = |st: &Value, x: u16| {
        matches!(st.unspan(), Value::Call(d, a) if *d == drop_fn
            && matches!(a.as_slice(), [v] if matches!(v.unspan(), Value::Var(y) if *y == x)))
    };
    let entry_at = |x: u16| -> Option<usize> {
        let base = plain_free(ls, x).or_else(|| {
            rebound_fix
                .then(|| ls.iter().position(|st| keep_stand_down_of(st, x)))
                .flatten()
        })?;
        let mut p = base;
        if p > 0 && (hook_of(&ls[p - 1], x) || (rebound_fix && drop_fn_of(&ls[p - 1], x))) {
            p -= 1;
        }
        if rebound_fix {
            while p > 0 && fklink_stmt(&ls[p - 1]) {
                p -= 1;
            }
            if p > 0 && keep_stand_down_of(&ls[p - 1], x) {
                p -= 1;
                while p > 0 && fklink_stmt(&ls[p - 1]) {
                    p -= 1;
                }
            }
        }
        Some(p)
    };
    let first_at = ordered
        .iter()
        .filter_map(|&(big, _, r)| entry_at(big).into_iter().chain(entry_at(r)).min())
        .chain(
            holder_handovers
                .iter()
                .filter_map(|&(big, _, h)| entry_at(big).into_iter().chain(entry_at(h)).min()),
        )
        .min()
        .unwrap_or(0);
    let mut idx = 0;
    for (big, off, h) in holder_handovers {
        ls.insert(
            first_at + idx,
            fnref_holder_stand_down_stmt(data, big, off, h),
        );
        idx += 1;
    }
    for (big, off, r) in ordered {
        ls.insert(first_at + idx, record_stand_down_stmt(data, big, off, r));
        idx += 1;
    }
}

fn fnref_holder_stand_down_stmt(data: &Data, big: u16, off: i32, h: u16) -> Value {
    let slot = Value::Call(
        data.def_nr("OpGetDbRef"),
        vec![Value::Var(big), Value::Int(off)],
    );
    let h_clos = Value::Call(data.def_nr("OpFnRefClosure"), vec![Value::Var(h)]);
    let hand_over = v_if(
        Value::Call(data.def_nr("OpDistinctStore"), vec![h_clos, slot]),
        Value::Null,
        v_set(h, Value::Null),
    );
    let live = Value::Call(data.def_nr("OpStoreLive"), vec![Value::Var(big)]);
    v_if(live, hand_over, Value::Null)
}

fn record_stand_down_stmt(data: &Data, big: u16, off: i32, r: u16) -> Value {
    let slot = Value::Call(
        data.def_nr("OpGetDbRef"),
        vec![Value::Var(big), Value::Int(off)],
    );
    let hand_over = v_if(
        Value::Call(data.def_nr("OpDistinctStore"), vec![Value::Var(r), slot]),
        Value::Null,
        v_set(r, Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new())),
    );
    let live = Value::Call(data.def_nr("OpStoreLive"), vec![Value::Var(big)]);
    v_if(live, hand_over, Value::Null)
}

/// `@FR-H-FreeTwice` — a captured vector local viewing its backing (`v` over a literal's
/// `__vdb_N`, or over the hidden result buffer `__ref_N` a call answered it in) and that backing
/// are two names for one store, and where a closure build is conditional each takes the same
/// guarded release (`free_unless_record_built`: freed unless a record was built), so a run that
/// skips the build frees the store twice.  Where the guarded releases hold both under one
/// condition, the view's keeps its hook (the elements' drop runs once, ahead of the free) and
/// gives up its free; the backing's is the store's one release.  Which local the backing is does
/// not matter: the view's one dependency names the store it lives in, and the backing's own
/// guarded release under the same condition is what makes the view's a second one.
/// `LOFT_NO_CAPTURED_VIEW_STAND_DOWN=1` restores the double release.
fn captured_view_stand_down(guarded: &mut Vec<Value>, function: &Function, data: &Data) {
    if crate::env_once!(std::env::var_os("LOFT_NO_CAPTURED_VIEW_STAND_DOWN").is_some()) {
        return;
    }
    let free = data.def_nr("OpFreeRef");
    // (condition, released variable, hook) of a `if <cond> null else { [hook;] OpFreeRef(x) }`.
    let shape = |st: &Value| -> Option<(Value, u16, Option<Value>)> {
        let Value::If(cond, then_arm, else_arm) = st.unspan() else {
            return None;
        };
        if !matches!(then_arm.unspan(), Value::Null) {
            return None;
        }
        let freed = |op: &Value| match op.unspan() {
            Value::Call(op_nr, op_args) if *op_nr == free => match op_args.as_slice() {
                [x] => match x.unspan() {
                    Value::Var(v) => Some(*v),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        };
        match else_arm.unspan() {
            Value::Insert(ops) if ops.len() == 2 => {
                freed(&ops[1]).map(|v| ((**cond).clone(), v, Some(ops[0].clone())))
            }
            other => freed(other).map(|v| ((**cond).clone(), v, None)),
        }
    };
    let shapes: Vec<Option<(Value, u16, Option<Value>)>> = guarded.iter().map(shape).collect();
    let mut drop_at: Vec<usize> = Vec::new();
    for (i, sh) in shapes.iter().enumerate() {
        let Some((cond, v, hook)) = sh else {
            continue;
        };
        let [b] = function.tp(*v).depend()[..] else {
            continue;
        };
        if b == *v || b >= function.count() {
            continue;
        }
        let backing_too = shapes
            .iter()
            .any(|o| matches!(o, Some((c, x, _)) if *x == b && c == cond));
        if !backing_too {
            continue;
        }
        match hook {
            Some(h) => guarded[i] = v_if(cond.clone(), Value::Null, h.clone()),
            None => drop_at.push(i),
        }
    }
    for i in drop_at.into_iter().rev() {
        guarded.remove(i);
    }
}

/// `LOFT_WORK_REF_VIEW_FREES=1` (STORE_RECORDS.md § The checks): a work-ref that only views
/// other bindings is freed at the scope's end as if it owned — the re-free the store records
/// must then report.
fn work_ref_view_frees() -> bool {
    crate::env_once!(std::env::var_os("LOFT_WORK_REF_VIEW_FREES").is_some())
}

/// `LOFT_NO_REBOUND_ADOPTER_DISARM=1` (STORE_RECORDS.md § The checks): a literal buffer adopted
/// by an owning local that is assigned again keeps its scope-exit free, paired with the local —
/// the re-free the store records must then report.
fn rebound_adopter_disarm_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_REBOUND_ADOPTER_DISARM").is_some())
}

impl Scopes<'_> {
    /// Is every leaf of lift `v`'s value a store its join free is guarded against — the join
    /// witness `jw`, a view temporary, an extra witness (each a variable nothing rebinds
    /// between the lift's bind and its end, `lift_set`'s `lift_store_leaves`)?  Then the
    /// guards decline on every run and the free emits nothing.  Fallback: an unknown leaf
    /// keeps the guards; so does a build whose hook runs unguarded.
    fn lift_frees_nothing(&self, v: u16, jw: u16, function: &Function) -> bool {
        if crate::env_once!(std::env::var_os("LOFT_NO_LIFT_LEAF_GUARDS").is_some())
            || crate::env_once!(std::env::var_os("LOFT_NO_LIFT_WITNESS_HOOK_GUARD").is_some())
        {
            return false;
        }
        let Some(Some(leaves)) = self.lift_store_leaves.get(&v) else {
            return false;
        };
        let mut guards: Vec<u16> = vec![jw];
        if crate::keys::view_temp_scope_end_guard() {
            guards.extend(
                self.view_temps
                    .get(&v)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|&t| t != v && t != jw && !function.is_skip_free(t)),
            );
        }
        guards.extend(
            self.lift_extra_witnesses
                .get(&v)
                .into_iter()
                .flatten()
                .copied(),
        );
        !leaves.is_empty() && leaves.iter().all(|l| guards.contains(l))
    }
}

/// `@FR-H-FreeTwice` — a release that READS another local of the sweep (the witness of an
/// `OpFreeRefIfDistinct`, or an operand of the `OpDistinctStore` guard around a free) runs
/// before that local's own release.  A released local reads back as null on `--native` and as
/// the store it held on the interpreter, so a distinct test read after it frees the store the
/// two share a second time, on one backend only.  The sweep lists its owners in the scope's
/// registration order (`@FR-H-Drop`), which a front end that types more on its first pass
/// changes, so the order is enforced here rather than assumed: a reader that comes after such
/// a release moves to just before it, across releases only, and a pair that reads each other
/// keeps its order.  `LOFT_NO_WITNESS_ORDER=1` keeps the registration order (the bisect step).
pub(super) fn readers_before_their_witnesses(ls: &mut Vec<Value>, data: &Data) {
    if crate::env_once!(std::env::var_os("LOFT_NO_WITNESS_ORDER").is_some()) {
        return;
    }
    let ops = (
        data.def_nr("OpFreeRef"),
        data.def_nr("OpFreeRefIfDistinct"),
        data.def_nr("OpDistinctStore"),
    );
    let conv = data.def_nr("OpConvBoolFromRef");
    // A release and the drop hook the sweep lists just before it (`@FR-H-Drop`) are one unit:
    // the pass that guards the hooks reads them as a pair, so a move goes before the hook too,
    // and takes the reader's own hook along.
    let unit_start = |ls: &[Value], at: usize| {
        if at > 0
            && hook_of(&ls[at - 1], conv).is_some_and(|x| release_frees(&ls[at], ops).contains(&x))
        {
            at - 1
        } else {
            at
        }
    };
    // Each move puts a reader before a release it read after; a reader never moves back past
    // one it reads, so the moves are bounded — the budget only makes that visible.
    let mut budget = ls.len() * ls.len();
    let mut i = 0;
    while i < ls.len() {
        let freed = release_frees(&ls[i], ops);
        let read = release_reads(&ls[i], ops);
        let mut reader = None;
        if !freed.is_empty() {
            for (j, later) in ls.iter().enumerate().skip(i + 1) {
                if hook_of(later, conv).is_some() {
                    continue;
                }
                let later_frees = release_frees(later, ops);
                if later_frees.is_empty() {
                    break;
                }
                if release_reads(later, ops).iter().any(|r| freed.contains(r))
                    && !later_frees.iter().any(|f| read.contains(f))
                {
                    reader = Some(j);
                    break;
                }
            }
        }
        match reader {
            Some(j) if budget > 0 => {
                budget -= 1;
                let from = unit_start(ls, j);
                let to = unit_start(ls, i);
                let unit: Vec<Value> = ls.drain(from..=j).collect();
                for (k, op) in unit.into_iter().enumerate() {
                    ls.insert(to + k, op);
                }
                i = to;
            }
            _ => i += 1,
        }
    }
}

/// `@FR-H-FreeTwice` — a fn-ref that stands down against a closure record
/// (`if OpDistinctStore(OpFnRefClosure(f), r) null else f = null`,
/// `Scopes::closure_keep_stand_down`) does so before the sweep releases `r`: a released record
/// may read back as null, so it compares as distinct, and `f`'s own release then ends the same
/// store again.  A stand-down listed after the release moves to just before it, ahead of the
/// record's hook.  A fn-ref that lets go of the closure another one holds
/// (`OpFnRefDetachShared(f, g)`, where `g = back(f)` may be the same one) does so before `g` is
/// released, for the same reason.
fn fn_refs_let_go_before_records(ls: &mut Vec<Value>, data: &Data) {
    let free = data.def_nr("OpFreeRef");
    let distinct = data.def_nr("OpDistinctStore");
    let conv = data.def_nr("OpConvBoolFromRef");
    let detach = data.def_nr("OpFnRefDetachShared");
    let drop_fn = data.def_nr("OpDropFnRef");
    let calls_on = |op: &Value, f: u32, r: u16| {
        matches!(op.unspan(), Value::Call(d, args)
            if *d == f && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == r))
    };
    let frees = |op: &Value, r: u16| calls_on(op, free, r);
    let stands_down_for = |op: &Value| -> Option<u16> {
        let (test, then, other) = match op.unspan() {
            Value::If(test, then, other) => (test, then, other),
            Value::Call(d, args) if *d == detach => return args.get(1).and_then(Value::base_var),
            _ => return None,
        };
        let (Value::Call(d, args), Value::Null, Value::Set(_, gone)) =
            (test.unspan(), then.unspan(), other.unspan())
        else {
            return None;
        };
        match (args.as_slice(), gone.unspan()) {
            ([closure, Value::Var(r)], Value::Null)
                if *d == distinct && matches!(closure.unspan(), Value::Call(..)) =>
            {
                Some(*r)
            }
            _ => None,
        }
    };
    for j in 1..ls.len() {
        let Some(r) = stands_down_for(&ls[j]) else {
            continue;
        };
        let released = ls[..j].iter().position(|op| {
            let mut found = frees(op, r);
            // The release of a captured closure stands under the test of the record that took it.
            if let Value::If(_, _, unless) = op.unspan()
                && let Value::Insert(ops) = unless.unspan()
            {
                found |= ops.iter().any(|op| frees(op, r));
            }
            found
        });
        if let Some(at) = released {
            // The hook, or the drop of a closure's captures, is one release with the free after it.
            let hooked = at > 0
                && (hook_of(&ls[at - 1], conv) == Some(r) || calls_on(&ls[at - 1], drop_fn, r));
            let stand_down = ls.remove(j);
            ls.insert(at - usize::from(hooked), stand_down);
        }
    }
}

/// The local a sweep op runs the drop hook of — `if OpConvBoolFromRef(x) <hook>(x) else null`,
/// listed just before `x`'s release — or `None`.
fn hook_of(op: &Value, conv: u32) -> Option<u16> {
    let Value::If(test, then, other) = op.unspan() else {
        return None;
    };
    let (Value::Call(cd, cargs), Value::Call(_, hargs), Value::Null) =
        (test.unspan(), then.unspan(), other.unspan())
    else {
        return None;
    };
    match (cargs.as_slice(), hargs.first().map(Value::unspan)) {
        ([Value::Var(x)], Some(Value::Var(y))) if *cd == conv && x == y => Some(*x),
        _ => None,
    }
}

/// The locals a sweep op releases: the first operand of an `OpFreeRef` or an
/// `OpFreeRefIfDistinct`, also behind an `if` guard.
fn release_frees(op: &Value, ops: (u32, u32, u32)) -> Vec<u16> {
    let (free, free_if, _) = ops;
    match op.unspan() {
        Value::Call(d, args) if *d == free || *d == free_if => {
            match args.first().map(Value::unspan) {
                Some(Value::Var(x)) => vec![*x],
                _ => Vec::new(),
            }
        }
        Value::If(_, t, e) => {
            let mut out = release_frees(t, ops);
            out.extend(release_frees(e, ops));
            out
        }
        // A release with its reset (`{ OpFreeRef(x); x = sentinel }`) is a release too.
        Value::Insert(items) => items.iter().flat_map(|i| release_frees(i, ops)).collect(),
        _ => Vec::new(),
    }
}

/// The OTHER locals a sweep op reads to decide its release: an `OpFreeRefIfDistinct`'s
/// witness and the operands of an `OpDistinctStore` guard, less the locals it releases.
fn release_reads(op: &Value, ops: (u32, u32, u32)) -> Vec<u16> {
    fn walk(op: &Value, ops: (u32, u32, u32), out: &mut Vec<u16>) {
        let (_, free_if, distinct) = ops;
        match op.unspan() {
            Value::Call(d, args) if *d == free_if => {
                if let Some(Value::Var(w)) = args.get(1).map(Value::unspan) {
                    out.push(*w);
                }
            }
            Value::If(c, t, e) => {
                if let Value::Call(d, args) = c.unspan()
                    && *d == distinct
                {
                    for a in args {
                        if let Value::Var(x) = a.unspan() {
                            out.push(*x);
                        }
                    }
                }
                walk(t, ops, out);
                walk(e, ops, out);
            }
            Value::Insert(items) => {
                for i in items {
                    walk(i, ops, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(op, ops, &mut out);
    let freed = release_frees(op, ops);
    out.retain(|x| !freed.contains(x));
    out
}

/// The closure record locals of a frame that made what a fn local holds.
struct MadeHere {
    records: Vec<u16>,
    /// The local is given several lambdas, and holds the last build of ONE of these records.
    any_of: bool,
}

/// What fn local `v` holds, read from its assignments: the closure record locals of this frame
/// that made it, none where every one is a call's answer.  `None` where the frame may release
/// its closure by another name as well, or cannot tell which name has it: `v` is given another
/// local (or given to one), or a lambda on one assignment and a call's answer on another.  The
/// release through `v` stands down there.
fn records_only_named_by(code: &Value, function: &Function, v: u16) -> Option<MadeHere> {
    let mut made_here = Vec::new();
    let mut answered = false;
    let mut known = true;
    code.walk(&mut |n| {
        let Value::Set(to, value) = n else {
            return;
        };
        let mut leaves = vec![&**value];
        while let Some(leaf) = leaves.pop() {
            match leaf.unspan() {
                Value::If(_, t, f) => leaves.extend([&**t, &**f]),
                Value::Block(b) => leaves.extend(b.operators.last()),
                Value::Insert(ops) => leaves.extend(ops.last()),
                // The compiler's own copy of a name bound again is no name of the program's.
                Value::Var(from) if *to != v => known &= *from != v || function.made(*to),
                _ if *to != v => {}
                // A function without captures holds no closure.
                Value::Null | Value::Int(_) => {}
                Value::FnRef(_, w, _) if super::capture_builds::is_record_local(function, *w) => {
                    if !made_here.contains(w) {
                        made_here.push(*w);
                    }
                }
                Value::Call(..) | Value::CallRef(..) => answered = true,
                _ => known = false,
            }
        }
    });
    // A name given a second lambda holds the last one: its type names that one alone.
    let held = |w: &u16| match function.tp(v).base() {
        Type::Function(_, _, deps, ..) => deps.frame_vars().contains(w),
        _ => false,
    };
    let any_of = !made_here.iter().all(held);
    (known && (!answered || made_here.is_empty())).then_some(MadeHere {
        records: made_here,
        any_of,
    })
}

/// `release`, the frame's of a closure under a test, that ends the `records` holding it too: the
/// closure is one store, and its record local releases nothing after it (`@FR-H-FreeTwice`).
/// They let go BEFORE the release, so the closure's own name is the last one and its drop is the
/// one that ends what the closure captured.
fn also_forget(release: Value, records: &[u16], data: &Data) -> Value {
    let Value::If(test, then, other) = release else {
        return release;
    };
    if records.is_empty() {
        return Value::If(test, then, other);
    }
    let mut ops = Vec::new();
    for &w in records {
        ops.push(lets_go(w, data));
    }
    ops.push(*other);
    Value::If(test, then, Box::new(Value::Insert(ops)))
}

/// `release`, the frame's of a closure under a test, for a local given SEVERAL lambdas: the
/// closure is the last build of one of `records`, so ending each of them ends it, and nothing
/// asks which one it is (`@FR-L-CapOwn`, `@FR-H-FreeTwice`).
fn release_each(release: Value, records: &[u16], function: &Function, data: &Data) -> Value {
    let Value::If(test, then, _) = release else {
        return release;
    };
    let mut ops = Vec::new();
    for &w in records {
        ops.extend(super::drops::drop_hook(function, w, data));
        ops.push(call("OpFreeRef", w, data));
        ops.push(lets_go(w, data));
    }
    Value::If(test, then, Box::new(Value::Insert(ops)))
}

/// Record local `w` naming nothing from here.
fn lets_go(w: u16, data: &Data) -> Value {
    v_set(w, Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new()))
}

#[cfg(test)]
mod witness_order_tests {
    //! `@FR-H-FreeTwice`: a release that reads a local runs before that local's release.
    use super::readers_before_their_witnesses;
    use crate::data::{Data, DefType, Value};
    use crate::lexer::{Position, no_file};

    struct Ops {
        data: Data,
        free: u32,
        free_if: u32,
        distinct: u32,
    }

    fn ops() -> Ops {
        let pos = Position {
            file: no_file(),
            line: 0,
            pos: 0,
        };
        let mut data = Data::new();
        let free = data.add_def("OpFreeRef", &pos, DefType::Function);
        let free_if = data.add_def("OpFreeRefIfDistinct", &pos, DefType::Function);
        let distinct = data.add_def("OpDistinctStore", &pos, DefType::Function);
        Ops {
            data,
            free,
            free_if,
            distinct,
        }
    }

    fn free_if(o: &Ops, v: u16, w: u16) -> Value {
        Value::Call(o.free_if, vec![Value::Var(v), Value::Var(w)])
    }

    fn ordered(o: &Ops, mut ls: Vec<Value>) -> Vec<Value> {
        readers_before_their_witnesses(&mut ls, &o.data);
        ls
    }

    #[test]
    fn a_distinct_free_runs_before_its_witness_is_released() {
        let o = ops();
        // `__ref_42` (1) released against the return buffer (9), then `__lift_17` (2), which
        // shares its store, released against `__ref_42`: read after the release, the witness
        // is null on `--native` and the shared store is freed twice.
        let got = ordered(
            &o,
            vec![free_if(&o, 1, 9), free_if(&o, 3, 9), free_if(&o, 2, 1)],
        );
        assert_eq!(
            got,
            vec![free_if(&o, 2, 1), free_if(&o, 1, 9), free_if(&o, 3, 9)]
        );
    }

    #[test]
    fn a_guarded_free_runs_before_the_local_its_guard_reads() {
        let o = ops();
        let guarded = Value::If(
            Box::new(Value::Call(o.distinct, vec![Value::Var(3), Value::Var(1)])),
            Box::new(Value::Call(o.free, vec![Value::Var(3)])),
            Box::new(Value::Null),
        );
        let plain = Value::Call(o.free, vec![Value::Var(1)]);
        let got = ordered(&o, vec![plain.clone(), guarded.clone()]);
        assert_eq!(got, vec![guarded, plain]);
    }

    #[test]
    fn an_ordered_sweep_and_a_pair_that_read_each_other_keep_their_turn() {
        let o = ops();
        let sweep = vec![free_if(&o, 2, 1), free_if(&o, 1, 9)];
        assert_eq!(ordered(&o, sweep.clone()), sweep);
        let pair = vec![free_if(&o, 1, 2), free_if(&o, 2, 1)];
        assert_eq!(ordered(&o, pair.clone()), pair);
    }

    #[test]
    fn a_reader_moves_across_a_release_with_its_reset() {
        let o = ops();
        let reset = Value::Insert(vec![
            Value::Call(o.free, vec![Value::Var(4)]),
            crate::data::v_set(4, Value::Null),
        ]);
        let got = ordered(
            &o,
            vec![free_if(&o, 1, 9), reset.clone(), free_if(&o, 2, 1)],
        );
        assert_eq!(got, vec![free_if(&o, 2, 1), free_if(&o, 1, 9), reset]);
    }

    #[test]
    fn a_reader_moves_before_the_drop_hook_of_the_release_it_reads() {
        let mut o = ops();
        let pos = Position {
            file: no_file(),
            line: 0,
            pos: 0,
        };
        let conv = o.data.add_def("OpConvBoolFromRef", &pos, DefType::Function);
        let drop = o.data.add_def("t_3Res_#drop", &pos, DefType::Function);
        let hook = |x: u16| {
            Value::If(
                Box::new(Value::Call(conv, vec![Value::Var(x)])),
                Box::new(Value::Call(drop, vec![Value::Var(x)])),
                Box::new(Value::Null),
            )
        };
        // `__ref_p2_1` (4) with its hook, then `_ncr_1` (3) released against it: the reader
        // goes before the hook, which stays right before the release it belongs to — between
        // them, the pass that guards the hooks took `4`'s hook for `3`'s and ran it unguarded.
        let free4 = Value::Call(o.free, vec![Value::Var(4)]);
        let sweep = vec![
            hook(4),
            free4.clone(),
            free_if(&o, 3, 4),
            hook(6),
            free_if(&o, 6, 2),
        ];
        let want = vec![
            free_if(&o, 3, 4),
            hook(4),
            free4,
            hook(6),
            free_if(&o, 6, 2),
        ];
        assert_eq!(ordered(&o, sweep), want);
    }

    #[test]
    fn a_reader_does_not_move_across_a_statement_that_is_no_release() {
        let o = ops();
        let sweep = vec![
            free_if(&o, 1, 9),
            crate::data::v_set(5, Value::Null),
            free_if(&o, 2, 1),
        ];
        assert_eq!(ordered(&o, sweep.clone()), sweep);
    }
}
