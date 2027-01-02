// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! What a body's closure BUILDS capture: the backing local each capture names at the build,
//! whether an adoption takes over a local's free, and the joins and loops a build sits in.

use super::backings::construction_work_refs;
use super::call;
use super::capture_adoption::{
    capture_attr_is_cascade_relevant, record_adopts_capture, record_leaves_frame,
    record_store_leaves_frame,
};
use super::closure_keep::pass_confined_records;
use super::insert_free::expr_ends_in_return;
use crate::data::{Block, Data, Type, Value, v_if};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
pub(crate) use crate::variables::CaptureBuilds;
use crate::variables::Function;

/// The `__ref_N` work-ref an inline record LITERAL built, when the literal's value is that
/// buffer itself — the shape `c: S? = S { x: 5 }` lowers to.
///
/// `None` for every other right-hand side, which is what keeps this narrow: a block whose
/// value is a work-ref it did not `OpDatabase` into is someone else's store, and a dense
/// local has no buffer at all.
fn inline_literal_work_ref(rhs: &Value, function: &Function, data: &Data) -> Option<u16> {
    let Value::Block(bl) = rhs.unspan() else {
        return None;
    };
    let last = bl
        .operators
        .iter()
        .rev()
        .find(|o| !matches!(o.unspan(), Value::Line(_)))?;
    let Value::Var(av) = last.unspan() else {
        return None;
    };
    let av = *av;
    if av >= function.count() {
        return None;
    }
    let name = function.label(av);
    if !name.starts_with("__ref_") && !name.starts_with("__rref_") {
        return None;
    }
    // The store has to be MINTED here, not merely named: `OpDatabase(av, …)` is the mint.
    let db = data.def_nr("OpDatabase");
    let built_here = bl.operators.iter().any(|o| {
        matches!(o.unspan(), Value::Call(d, args) if *d == db
            && matches!(args.first().map(Value::unspan), Some(Value::Var(t)) if *t == av))
    });
    built_here.then_some(av)
}

/// The operator that answers the value of `ops`: the last, before the releases of what the block
/// bound (`{ c = w[i]; d = c; d }` copies `d` out and releases it behind the copy).
fn answered_op<'a>(ops: &'a [Value], data: &Data) -> Option<&'a Value> {
    ops.iter().rev().find(|o| match o.unspan() {
        Value::Line(_) => false,
        Value::Call(d, _) => !data.op_sets().frees.contains(d),
        _ => true,
    })
}

/// Is every value `v` can answer the store of one of `buffers`, or absent?
pub(super) fn answers_only(v: &Value, buffers: &[u16], data: &Data) -> bool {
    match v.unspan() {
        Value::Var(x) => buffers.contains(x),
        Value::Null => true,
        Value::Call(d, args) => args.is_empty() && data.def(*d).name() == "OpNullRefSentinel",
        Value::If(_, t, f) => answers_only(t, buffers, data) && answers_only(f, buffers, data),
        Value::Block(b) => {
            answered_op(&b.operators, data).is_some_and(|last| answers_only(last, buffers, data))
        }
        Value::Insert(ops) => {
            answered_op(ops, data).is_some_and(|last| answers_only(last, buffers, data))
        }
        _ => false,
    }
}

/// Every construction work-ref a right-hand side DELIVERS to the binding it is assigned to:
/// [`inline_literal_work_ref`] at the value's tail, reached through each `if` arm (a `match`
/// lowers to `if`s) and each block's last operator.  `if c { S { … } } else { S { … } }`
/// delivers one of two, and the binding adopts whichever arm ran.
pub(super) fn adopted_work_refs(rhs: &Value, function: &Function, data: &Data, out: &mut Vec<u16>) {
    match rhs.unspan() {
        Value::If(_, t, f) => {
            adopted_work_refs(t, function, data, out);
            adopted_work_refs(f, function, data, out);
        }
        Value::Block(bl) => {
            if let Some(w) = inline_literal_work_ref(rhs, function, data) {
                out.push(w);
            } else if let Some(last) = answered_op(&bl.operators, data) {
                adopted_work_refs(last, function, data, out);
                // The subject of a `??` or a `!` is read once into a temp the block then
                // answers, and a temp that frees nothing hands on what it was bound to
                // (loft#3208).
                if let Some(subject) = handed_on_subject(bl, last, function) {
                    adopted_work_refs(subject, function, data, out);
                }
            }
        }
        Value::Insert(ops) => {
            if let Some(last) = answered_op(ops, data) {
                adopted_work_refs(last, function, data, out);
            }
        }
        // `st = id(P { … })` — a callee that hands its parameter back whole delivers the
        // construction's work-ref to the binding through the call (`delivered_work_ref`), so
        // the binding adopts that store as it adopts a literal's (`@FR-O-Buffer`).  Left out,
        // the binding and the work-ref each freed it (`@FR-H-FreeTwice`).  The pairing this
        // feeds frees by identity, so a callee that answers another store on some path keeps
        // both frees there.  `LOFT_NO_CALL_DELIVERED_PAIR=1` leaves the call out.
        Value::Call(..) if !call_delivered_pair_off() => {
            if let Some(w) = super::backings::delivered_work_ref(rhs, function, data) {
                out.push(w);
            }
        }
        _ => {}
    }
}

/// The subject of the `??` or `!` block `bl`, where its answer `last` may be the temp that holds
/// it and that temp releases nothing.
fn handed_on_subject<'a>(bl: &'a Block, last: &Value, function: &Function) -> Option<&'a Value> {
    fn answers(v: &Value, t: u16) -> bool {
        match v.unspan() {
            Value::Var(x) => *x == t,
            Value::If(_, a, b) => answers(a, t) || answers(b, t),
            _ => false,
        }
    }
    if bl.name != "ncc" && bl.name != "ncr" {
        return None;
    }
    bl.operators.iter().find_map(|o| match o.unspan() {
        Value::Set(t, subject) if function.is_skip_free(*t) && answers(last, *t) => {
            Some(&**subject)
        }
        _ => None,
    })
}

/// `LOFT_NO_CALL_DELIVERED_PAIR=1` (STORE_RECORDS.md § The checks): a work-ref a call hands back
/// is not paired with the binding that adopts it — the re-free the store records must report.
pub(super) fn call_delivered_pair_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_CALL_DELIVERED_PAIR").is_some())
}

/// Does a closure record's adoption take over the frame-exit free of local `v`?
///
/// One home for the question `get_free_vars` asks before emitting a free and
/// [`check_ref_leaks`] asks before calling an unfreed local a leak. They are the emitter and
/// its static mirror, so they have to answer identically: a suppression the mirror does not
/// know about reads as a leak, and a leak the mirror excuses reads as nothing at all.
///
/// Both spellings of "reaches the store" are needed. A struct capture names the local that
/// holds the store outright; a collection capture names a VIEW, and the store lives in the
/// backing local no closure captured by name — which is what
/// [`backs_an_adopted_capture`] asks about. `is_dbref(.base())` is the shape test both
/// halves share: a capture's store may be a `Vector` or a keyed collection, not only a
/// `Reference`.
///
/// ⚠ Restating this rule is how it drifts: the free emitter and a mirror that disagree on the
/// shape test call a capturing closure over a local vector a leak. Three consumers share it —
/// the free emitter, `check_ref_leaks` and `ownership_cfg`'s leak oracle.
pub(crate) fn capture_adoption_owns_free(
    data: &Data,
    function: &Function,
    built_with: &CaptureBuilds,
    v: u16,
) -> bool {
    // @FR-O-Latest — the record adopts the store the capture named AT THE BUILD, so the
    // handover is only sound while the local still names that store.  A local assigned again
    // after the build names a different one, which nothing else frees: the record's cascade
    // reaches the adopted store and the frame's free was suppressed on the strength of the
    // BINDING being captured.  Both halves ask it: the collection half, where the backing
    // local is found through `built_with`, and the direct half, which asking `is_captured`
    // alone kept suppressing whatever the local named LAST, so `s = S{…}; h = |i| { s.a + i };
    // s = build(h)` leaked the store `s` ends up holding, once per reassignment.
    // A struct-enum is shared as a struct is (`Parser::closure_attr_type`), so its record
    // adopts the local's store the same way; copied in (`LOFT_NO_ENUM_CAPTURE_SHARE`), no
    // record adopts it and the frame's release stands.
    let copied = crate::keys::enum_capture_share_off()
        && matches!(function.tp(v).base(), Type::Enum(_, true, _));
    let rebound_fn_in_loop = !crate::env_once!(crate::keys::env_set(
        "LOFT_NO_REBOUND_CAPTURED_FN_STAND_DOWN"
    )) && matches!(function.tp(v).base(), Type::Function(..))
        && built_with.rebound_in_loop.contains(&v);
    !built_with.reassigned_after_build.contains(&v)
        && !rebound_fn_in_loop
        && !copied
        && ((function.is_captured(v) && !captured_only_by_borrowers(data, function, built_with, v))
            || backs_an_adopted_capture(data, function, built_with, v))
        && (crate::data::is_dbref(function.tp(v).base()) || fn_ref_half_captured(data, function, v))
}

/// loft#1869 — is fn-ref local `v`'s closure record captured by a record this frame builds, as
/// the `<name>__clos` half of a captured fn-ref?  Then that record adopts it exactly as it adopts
/// a captured struct, and the frame's release of `v` is the one it takes over.
fn fn_ref_half_captured(data: &Data, function: &Function, v: u16) -> bool {
    if !matches!(function.tp(v).base(), Type::Function(..)) {
        return false;
    }
    (0..function.next_var()).any(|w| {
        is_record_local(function, w)
            && matches!(function.tp(w).base(), Type::Reference(rec, _)
                if local_slot(data, function, *rec, v, "__clos") != usize::MAX)
    })
}

/// loft#1610 — is every closure record that captures local `v` one that BORROWS its captures:
/// confined to one loop pass ([`pass_confined_records`]), or built in a fn field of a struct
/// the frame hands to a call (loft#2885, `CaptureBuilds::handed_host`)?  Then no record adopts
/// `v` and the frame's release stands.  A local captured by no record this frame can see keeps
/// the old answer (`false`).
fn captured_only_by_borrowers(
    data: &Data,
    function: &Function,
    built_with: &CaptureBuilds,
    v: u16,
) -> bool {
    let handed = crate::keys::handed_host_borrows() && !built_with.handed_host.is_empty();
    if built_with.pass_confined.is_empty() && !handed && built_with.branch_shared.is_empty() {
        return false;
    }
    // A boxed `__cell_` a closure mutates is minted FOR the record, which adopts it when the
    // record is confined to a pass (it is the cell's only owner there): the frame's release
    // would be a second one, and the next pass's displaced record released the store again
    // after the frame had handed its number to the new cell (LOFT_POISON: the pass read a
    // poisoned counter).  A record in a handed struct borrows the cell as it borrows any
    // capture: the callee may release that record while the frame still reads the cell.
    let cell = matches!(function.tp(v).base(), Type::Reference(r, _) if data.def(*r).label().starts_with("__cell_"));
    let mut any = false;
    for w in 0..function.next_var() {
        if !is_record_local(function, w) {
            continue;
        }
        let Type::Reference(record, _) = function.tp(w).base() else {
            continue;
        };
        if !data.def(*record).label().starts_with("__closure_")
            || local_slot(data, function, *record, v, "") == usize::MAX
            || holds_copy_of(function, built_with, w, v)
        {
            continue;
        }
        let borrows = (handed && built_with.handed_host.contains(record))
            || (!cell && built_with.pass_confined.contains(record))
            || built_with.branch_shared.contains(&(*record, v));
        if !borrows {
            return false;
        }
        any = true;
    }
    any
}

/// Did the build of record local `w` take a pass's own copy of `v` (`loop_captures::copy`), which
/// bears its name?  Then the slot of that name holds nothing of `v`.
fn holds_copy_of(function: &Function, built_with: &CaptureBuilds, w: u16, v: u16) -> bool {
    let name = function.name(v).to_string();
    built_with.adopted.get(&w).is_some_and(|caps| {
        caps.iter()
            .any(|&(c, _)| c != v && function.is_skip_free(c) && goes_by(function, c, &name))
            && caps.iter().all(|&(c, _)| c != v)
    })
}

/// Does a closure record that LEAVES this frame hold the store of local `witness`?
///
/// `@FR-L-CapOwn` — a captured heap store is freed once, by whichever of the record and the
/// frame outlives the other.
///
/// [`capture_adoption_owns_free`] says the record ADOPTED the capture, and that alone does not
/// decide who frees: a record built and left behind dies with the frame WITHOUT a free of its
/// own — the fn-ref type carries `Deps::frame1` precisely so the scope sweep skips it — so its
/// cascade never runs and the frame's release is the store's only one.  A record handed OUT is
/// the caller's, and its cascade frees what it adopted, so a frame release there is a second
/// free of one store.
///
/// The escaping records are the ones the declared return type names, `DepEntry::CalleeFrame`
/// being the fn-ref's own spelling of "this value carries that record".  Asking whether a
/// record holds THIS witness — its capture attributes are named after the locals they took —
/// is what keeps a function that returns one closure while keeping another from declining a
/// free the kept one still owes.
pub(super) fn escaping_record_holds(
    data: &Data,
    function: &Function,
    d_nr: u32,
    witness: u16,
) -> bool {
    if d_nr == u32::MAX || !function.is_captured(witness) {
        return false;
    }
    (0..function.count()).any(|w| {
        let Type::Reference(record, _) = function.tp(w) else {
            return false;
        };
        let record = *record;
        if !data.def(record).label().starts_with("__closure_") {
            return false;
        }
        let a = local_slot(data, function, record, witness, "");
        // …and the record's death has to REACH the store: the cascade follows an attribute
        // holding a 12-byte DbRef, which is what `capture_attr_is_cascade_relevant` asks.  A
        // capture it does not follow — a record `Enum`, whose attribute is not a `Reference` —
        // is adopted for the free-suppression's purposes and freed by nobody, so the frame's
        // release is still the only one.
        a != usize::MAX
            && capture_attr_is_cascade_relevant(data, record, a)
            && super::capture_adoption::record_store_leaves_frame(data, function, d_nr, w)
    })
}

/// Does a closure record that LEAVES this frame hold the store literal buffer `buffer` minted?
///
/// `@FR-L-CapOwn` — a captured heap store is freed once, by whichever of the record and the
/// frame outlives the other.  Where the answer is the record, the frame owes nothing for that
/// store and must emit no free for the buffer naming it.
///
/// Asked of the BUFFER, not of the capture's name, and that is the whole of it: a buffer names
/// one store for its entire life, while a capture local reassigned after the build names two.
/// A name-keyed question then answers about whichever store the local holds LAST, which is the
/// one nobody adopted — so the frame declines the free it owes and takes the one it does not
/// (loft#1446).  `@FR-O-Witness` is this same currency, store identity, for a mixed-ownership
/// local.
///
/// Both halves are kept, per record.  The record must ADOPT the capture — one
/// that merely borrows leaves the frame's free as the store's only release, and suppressing it
/// leaks — and its cascade must REACH the store, which is what
/// [`capture_attr_is_cascade_relevant`] asks; a capture the cascade does not follow is freed by
/// nobody else.
pub(super) fn escaping_record_holds_buffer(
    data: &Data,
    function: &Function,
    d_nr: u32,
    built_with: &CaptureBuilds,
    buffer: u16,
) -> bool {
    if d_nr == u32::MAX {
        return false;
    }
    let Some(pairs) = built_with.buffer_adopted.get(&buffer) else {
        return false;
    };
    pairs.iter().any(|&(record_var, capture)| {
        if !record_leaves_frame(data, function, d_nr, record_var) {
            return false;
        }
        let Type::Reference(record, _) = function.tp(record_var) else {
            return false;
        };
        let record = *record;
        if !data.def(record).label().starts_with("__closure_") {
            return false;
        }
        let a = local_slot(data, function, record, capture, "");
        a != usize::MAX
            && record_adopts_capture(data, function, built_with, record, a)
            && capture_attr_is_cascade_relevant(data, record, a)
    })
}

/// Add the arms a build saw `c` bound from: two closures over a local bound again in between hold
/// the arms of two choices, and the frame owes the release of all of them (loft#3120).
fn note_join_arms(builds: &mut CaptureBuilds, c: u16, arms: &[u16]) {
    let all = builds.join_arms_at_build.entry(c).or_default();
    for &a in arms {
        if !all.contains(&a) {
            all.push(a);
        }
    }
}

/// Can closure record `record` hold capture `c` in buffer `v`: its own build's, else the last
/// build's?  A build over a choice took no single buffer, whatever a later build of `c` took.
/// Where a loop holds the build and binds `c` again, the build a later pass runs finds the buffer
/// the loop bound, which is the last build's as well (loft#3079).
pub(super) fn may_take_backing(builds: &CaptureBuilds, record: u16, c: u16, v: u16) -> bool {
    if builds.join_bound_builds.contains(&(record, c)) {
        return false;
    }
    let own = builds.built_backing.get(&(record, c));
    let again =
        builds.records_built_in_loop.contains(&record) && builds.rebound_in_loop.contains(&c);
    own == Some(&v) || (own.is_none() || again) && builds.backing.get(&c) == Some(&v)
}

/// The backing local a capture named AT THE CLOSURE BUILD — the store the record actually
/// holds — or `None` when the code does not settle it.
///
/// A capture's store is decided by @FR-O-Latest: ownership belongs to the LATEST assignment
/// *at that point*, and a type-level `deps` list cannot express a point.  For a local assigned
/// once the two coincide and the type is enough; for one REASSIGNED after the build they name
/// different stores, and reading the type then aims the frame-exit suppression at the store the
/// closure does NOT hold.  Both directions are wrong at once: the store the record adopted is
/// freed by the frame as well (an escaping closure reads a released store), and the store the
/// local now names is suppressed although nobody adopted it (it leaks).
///
/// The build is `OpSetDbRef(___clos_N, <offset>, <capture>)`, so walking the body in order and
/// remembering each local's most recent backing root answers it directly.  [`Value::walk`] is
/// pre-order over the children in source order, which is the ordering this needs; a hand-rolled
/// descent here would be the fourth copy of one that has drifted before.
///
/// A capture that owns its store outright — a struct — has no backing root and is not in the
/// map, and neither is one whose build this body does not contain.  Both fall back to the type
/// dep, which is the only fact available for them and is right whenever the local is assigned
/// once.
/// Record the `__lift_N` buffer allocated for a materialised collection view `c` that a closure
/// build in this body adopted (`capture_build_backings` runs before `materialise_buffers` mints
/// those buffers).
pub(super) fn note_materialised_backing(builds: &mut CaptureBuilds, c: u16, bk: u16) {
    if builds
        .adopted
        .values()
        .any(|caps| caps.iter().any(|(x, _)| *x == c))
    {
        builds.backing.insert(c, bk);
        let all = builds.backings_at_builds.entry(c).or_default();
        if !all.contains(&bk) {
            all.push(bk);
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one walk over a build and its backings; to be split at the release file-split row"
)]
pub(crate) fn capture_build_backings(
    data: &Data,
    function: &Function,
    code: &Value,
) -> CaptureBuilds {
    let set_dbref = data.def_nr("OpSetDbRef");
    let mut latest: HashMap<u16, u16> = HashMap::default();
    // The literal buffers a local's LATEST assignment minted — the store a build reached
    // through that local therefore adopts.  A value branch mints one per arm and the local
    // adopts whichever ran, so all of them are carried.
    let mut minted: HashMap<u16, Vec<u16>> = HashMap::default();
    // The join arms of each local's LATEST assignment ([`join_arm_stores`]), for a build to
    // record against the capture it reaches.
    let mut join_arms: HashMap<u16, Vec<u16>> = HashMap::default();
    // How many times each local has been ASSIGNED so far in this walk.  Two records hold the
    // SAME store only if they adopted a local at the same generation: a local assigned between
    // two builds gives them different stores (@FR-O-Latest), which the capture NAME cannot say
    // and which decides whether one of them may be made to borrow (@FR-L-CapOwn).
    let mut generation: HashMap<u16, u32> = HashMap::default();
    // `@FR-L-CapOne` — the root whose store each local names through a view or a fn alias, at
    // the root's generation when the local was bound to it ([`CaptureBuilds::adopted_root`]).
    let mut root_of: HashMap<u16, (u16, u32)> = HashMap::default();
    // `@FR-L-CapOne` — a build over a NULL collection local first gives it a store
    // (`if OpRefIsNull(c) { c = <buffer field> }`, loft#1218).  Every build runs that step before
    // it captures, and only the first one finds `c` absent, so the step never changes which
    // store a build adopts: it starts no new generation, and two builds over one null local
    // group (loft#1715's `two_closures`).  A real assignment between them still does.
    let null_slot_sets = null_slot_sets(code, data);
    // `@FR-O-Complete` — a value branch written out per ARM (`line = if p { grow(src) } else
    // { src }` lowered to one assignment in each arm) is still a join: the record built after
    // it holds whichever arm ran.  Keyed by the else arm's last assignment, where the walk
    // knows both arms are done.
    let arm_joins = if crate::keys::arm_written_join() {
        arm_written_joins(code, function, data)
    } else {
        HashMap::default()
    };
    let mut out = CaptureBuilds {
        captured: Some(
            (0..function.next_var())
                .filter(|&c| function.is_captured(c))
                .collect(),
        ),
        ..CaptureBuilds::default()
    };
    // Only a body that builds a closure record asks which locals it assigns
    // (`record_adopts_capture`), so only such a body collects them: the set costs every other
    // function nothing (the front end's allocation pins).
    let fn_closure = if crate::env_once!(crate::keys::env_set(
        "LOFT_NO_REBOUND_CAPTURED_FN_STAND_DOWN"
    )) {
        u32::MAX
    } else {
        data.def_nr("OpFnRefClosure")
    };
    let builds_records = (0..function.next_var()).any(|w| is_record_local(function, w));
    captures_built_in_a_loop(code, set_dbref, fn_closure, false, &mut out);
    captures_rebound_in_a_loop(code, set_dbref, fn_closure, &mut out.rebound_in_loop);
    out.pass_confined = pass_confined_records(data, function, code);
    out.handed_host = super::capture_adoption::handed_host_records(data, function, code);
    if !out.handed_host.is_empty() {
        out.outlives_its_host = super::capture_adoption::outlives_its_host(data, function, code);
    }
    if builds_records {
        out.never_built = super::capture_adoption::never_built_records(data, function, code);
    }
    out.named_beside_a_call = super::mixed_names::frame_builds(data, function, code)
        .into_iter()
        .map(|(_, record)| record)
        .collect();
    captures_built_conditionally(
        code,
        set_dbref,
        fn_closure,
        false,
        &mut out.built_conditionally,
    );
    captures_of_displaced_records(
        function,
        code,
        set_dbref,
        fn_closure,
        &mut out.built_conditionally,
    );
    let mut built: HashSet<u16> = HashSet::default();
    // Capture vars already resolved at their enclosing statement, waiting for the walk to
    // reach the build node itself.  See the `Value::Set` arm.
    let mut resolved_in_rhs: HashSet<u16> = HashSet::default();
    code.walk(&mut |node: &Value| match node.unspan() {
        Value::Set(v, rhs) => {
            // A build inside this statement's OWN right-hand side captures the value the
            // local held BEFORE the assignment — `s = build(|i| { s.a + i })` hands the
            // closure the store `s` is about to stop naming.  `Value::walk` is pre-order, so
            // the build node is reached AFTER this one, by which time `latest` describes the
            // assignment rather than the capture.  Resolve those builds here, against
            // `latest` as it still stands, and let the walk skip them when it arrives.
            for (record, c, backing) in
                captures_built_in(data, function, *v, rhs, set_dbref, &latest)
            {
                built.insert(c);
                if let Some(b) = backing {
                    out.backing.insert(c, b);
                    out.built_backing.insert((record, c), b);
                    let all = out.backings_at_builds.entry(c).or_default();
                    if !all.contains(&b) {
                        all.push(b);
                    }
                    built.insert(b);
                }
                out.adopted
                    .entry(record)
                    .or_default()
                    .push((c, *generation.get(&c).unwrap_or(&0)));
                if let Some(&r) = root_of.get(&c) {
                    out.adopted_root.insert((record, c), r);
                }
                for &b in minted.get(&c).into_iter().flatten() {
                    out.buffer_adopted.entry(b).or_default().push((record, c));
                }
                if let Some(arms) = join_arms.get(&c) {
                    note_join_arms(&mut out, c, arms);
                    out.join_bound_builds.insert((record, c));
                }
                resolved_in_rhs.insert(c);
                // @FR-O-Latest — this very assignment is the one that moves the local off
                // the store the record just adopted.
                if c == *v || backing == Some(*v) {
                    out.reassigned_after_build.insert(*v);
                }
            }
            // @FR-O-Latest, the OTHER half.  The record holds the store the
            // capture named at the BUILD; a local assigned again after that names a different
            // one, and the frame is the only thing left to free it.
            if built.contains(v) {
                out.reassigned_after_build.insert(*v);
            }
            let held_before = latest.get(v).copied();
            let mut root_now: Option<(u16, u32)> = None;
            match crate::use_analysis::view_root_slots(data, rhs).as_deref() {
                Some([root]) if bind_views_root(function, *v, rhs, *root) => {
                    let holder = store_holder(&latest, *root);
                    // A root that is itself a view releases nothing: the store the build adopts is
                    // released by the local at the end of what it views (`m = many(7)[0]!; w =
                    // m.i.xs` reads the call's buffer, `@FR-H-FreeTwice`).
                    let releases = backing_chain(function, holder).last().copied();
                    latest.insert(*v, releases.unwrap_or(holder));
                    root_now = Some(
                        root_of
                            .get(root)
                            .or_else(|| root_of.get(&holder))
                            .copied()
                            .unwrap_or((holder, *generation.get(&holder).unwrap_or(&0))),
                    );
                }
                // A call that delivers into a hidden return buffer (`c = mk(5)` lowers to
                // `c = n_mk(5, __ref_1)`, and `c = mk(5) ?? return` to a block around that call)
                // is backed by that buffer: it is the store a build
                // over `c` holds.  Left unrecorded, the type dep answered instead — the buffer
                // of the LAST such call — so a rebind after the build had the frame keep the
                // build-time buffer's free and give up the new one's, which nobody adopted
                // (loft#1862, one vector store per rebind).
                _ if let Some(b) = super::backings::delivered_buffer_of(rhs, function)
                    .or_else(|| super::backings::materialised_buffer_of(rhs, function))
                    .or_else(|| super::backings::delivered_literal_of(rhs, function, data)) =>
                {
                    latest.insert(*v, b);
                }
                // A right-hand side that names no single root leaves no backing to remember,
                // and the stale one would be worse than none: drop it.  So does one whose
                // destination owns the store it ends up holding — see `bind_views_root`.
                _ => {
                    latest.remove(v);
                }
            }
            // A fn local bound to another fn local (`pick = fwd`) holds that local's closure
            // record (`@FR-L-CapHeap`): the same root.
            if root_now.is_none()
                && matches!(function.tp(*v).base(), Type::Function(..))
                && let Value::Var(w) = rhs.unspan()
                && *w != *v
                && matches!(function.tp(*w).base(), Type::Function(..))
            {
                root_now = Some(
                    root_of
                        .get(w)
                        .copied()
                        .unwrap_or((*w, *generation.get(w).unwrap_or(&0))),
                );
            }
            // A loop's step names a place in the walked store too (`__cur_e = {… _vector_1[i] };
            // e = __cur_e`): with the statement run, its last operator says which.  Only a root
            // assigned before this statement counts, and only for a destination typed as a view.
            if root_now.is_none()
                && crate::keys::one_capture_slot()
                && !function.tp(*v).depend().is_empty()
                && !function.materialised_views.contains(v)
                && let Some([root]) = crate::use_analysis::arg_root_slots(data, rhs).as_deref()
                && root != v
                && !function.is_argument(*root)
                && generation.contains_key(root)
            {
                let holder = store_holder(&latest, *root);
                root_now = root_of.get(root).or_else(|| root_of.get(&holder)).copied();
                if root_now.is_none() && !rhs_is_a_bare_local_read(rhs) {
                    root_now = Some((holder, *generation.get(&holder).unwrap_or(&0)));
                }
            }
            // …and the local now names a different store, so a build after this one adopts
            // something the builds before it never held.
            let slot_step = crate::keys::null_slot_generation()
                && null_slot_sets.contains(&std::ptr::from_ref(node));
            // A null local's slot step points it into the store it already names: no new root,
            // as it is no new generation.
            match root_now {
                _ if slot_step => {}
                Some(r) if crate::keys::capture_root_group() => {
                    root_of.insert(*v, r);
                }
                _ => {
                    root_of.remove(v);
                }
            }
            if builds_records {
                out.assigned.insert(*v);
            }
            if !slot_step {
                *generation.entry(*v).or_default() += 1;
            }
            // The buffer this assignment minted is the store any LATER build adopts through
            // `v`.  An assignment that mints none leaves the local naming something this walk
            // cannot pin to a buffer, and a stale entry would name the wrong store outright.
            // Only a CAPTURED local can reach a build, and asking every assignment of every
            // function allocated once per branch right-hand side in the stdlib alone.
            let arms = if function.is_captured(*v) {
                if super::witness::is_value_branch(rhs) {
                    out.branch_bound.insert(*v);
                }
                // A copy of a place read out of a choice (`c = b.t?.v`) is no arm of it.
                if function.materialised_views.contains(v)
                    && matches!(rhs.unspan(), Value::Call(..))
                {
                    Vec::new()
                } else {
                    join_arm_stores(rhs, function, data)
                }
            } else {
                Vec::new()
            };
            if arms.is_empty() {
                join_arms.remove(v);
            } else {
                join_arms.insert(*v, arms);
            }
            if let Some((jv, owners)) = arm_joins.get(&std::ptr::from_ref(node))
                && jv == v
            {
                // A one-armed branch (`if p { line = grow(line) }`) has the store the local held
                // BEFORE it as its other arm; `owners` then lists the taken arm's alone.
                let mut owners = owners.clone();
                if owners.len() == 1
                    && let Some(h) = held_before
                    && !owners.contains(&h)
                {
                    owners.push(h);
                }
                if owners.len() > 1 {
                    join_arms.insert(*v, owners);
                    latest.remove(v);
                }
            }
            let mut bufs = Vec::new();
            adopted_work_refs(rhs, function, data, &mut bufs);
            // A buffer reset behind a bind that took its store (`@FR-H-Move`) holds nothing: the
            // local is that store's one name (loft#3239).
            let moved = super::scan_set::moved_join_holders(rhs, function, data);
            bufs.retain(|b| !moved.contains(b));
            if bufs.is_empty() {
                minted.remove(v);
            } else {
                minted.insert(*v, bufs);
            }
        }
        Value::Call(d, args) if *d == set_dbref => {
            if let Some((c, fn_half)) = &filled_capture(data, args.get(2)) {
                if resolved_in_rhs.remove(c) {
                    return;
                }
                built.insert(*c);
                if !fn_half && let Some(&backing) = latest.get(c) {
                    out.backing.insert(*c, backing);
                    if let Some(Value::Var(record)) = args.first().map(Value::unspan) {
                        out.built_backing.insert((*record, *c), backing);
                    }
                    let all = out.backings_at_builds.entry(*c).or_default();
                    if !all.contains(&backing) {
                        all.push(backing);
                    }
                    built.insert(backing);
                }
                if let Some(Value::Var(record)) = args.first().map(Value::unspan) {
                    out.adopted
                        .entry(*record)
                        .or_default()
                        .push((*c, *generation.get(c).unwrap_or(&0)));
                    if let Some(&r) = root_of.get(c) {
                        out.adopted_root.insert((*record, *c), r);
                    }
                    for &b in minted.get(c).into_iter().flatten() {
                        out.buffer_adopted.entry(b).or_default().push((*record, *c));
                    }
                    if let Some(arms) = join_arms.get(c) {
                        note_join_arms(&mut out, *c, arms);
                        out.join_bound_builds.insert((*record, *c));
                    }
                }
            } else if let Some(Value::Var(record)) = args.first().map(Value::unspan)
                && let Some(Value::Int(pos)) = args.get(1).map(Value::unspan)
                && fills_from_own_closure(data, function, args.get(2))
            {
                out.relayed.push((*record, *pos));
            }
        }
        _ => {}
    });
    pick_exit_hands(data, function, code, &mut out);
    out.pass_hosts = super::capture_adoption::pass_hosts(data, function, code);
    if builds_records && crate::keys::branch_shared_borrow() {
        borrow_branch_shared(data, function, code, &mut out);
    }
    if builds_records {
        // The same verdict, for the closure of a struct that stays (`borrowed_beside_its_own`).
        out.branch_shared
            .extend(super::capture_adoption::borrowed_beside_its_own(
                data,
                function,
                code,
                &out.handed_host,
            ));
    }
    out
}

/// One fn-ref capture of a closure build: the record local, the captured local, and the
/// closures the capture may hold.
struct FnCapture {
    record_local: u16,
    capture: u16,
    held: FnValue,
}

/// The closures a fn-ref value may be, each named by the local that first held it and that
/// local's assignment count, and whether a branch chose among its arms' — an arm that captures
/// nothing names no closure, so one name alone does not say the value always holds it.
#[derive(Clone, Default)]
struct FnValue {
    roots: Vec<(u16, u32)>,
    branch: bool,
}

impl FnValue {
    fn add(&mut self, root: (u16, u32)) {
        if !self.roots.contains(&root) {
            self.roots.push(root);
        }
    }
}

/// What fn-ref value `v` may hold ([`FnValue`]), added to `out`.  A lambda that captures nothing
/// has no record to release and names none; a new record, or a call's answer, is held first by
/// the local being assigned (`fresh`).
fn fn_value(v: &Value, held: &HashMap<u16, FnValue>, fresh: (u16, u32), out: &mut FnValue) {
    match v.unspan() {
        Value::Var(w) => match held.get(w) {
            Some(value) => {
                value.roots.iter().for_each(|&r| out.add(r));
                out.branch |= value.branch;
            }
            None => out.add((*w, 0)),
        },
        Value::If(_, t, f) => {
            out.branch = true;
            fn_value(t, held, fresh, out);
            fn_value(f, held, fresh, out);
        }
        Value::Block(bl) => {
            if let Some(last) = bl.operators.last() {
                fn_value(last, held, fresh, out);
            }
        }
        Value::Insert(ops) => {
            if let Some(last) = ops.last() {
                fn_value(last, held, fresh, out);
            }
        }
        Value::Int(_) | Value::Null | Value::FnRef(_, u16::MAX, _) => {}
        _ => out.add(fresh),
    }
}

/// The walk that names what each fn-ref capture may hold, path by path: the arms of a branch
/// start from one state and meet in one, so `a = inner; if c { a = fwd }` is a branch's choice
/// as `a = if c { fwd } else { inner }` is.
struct FnCaptureWalk<'a> {
    data: &'a Data,
    function: &'a Function,
    set_dbref: u32,
    held: HashMap<u16, FnValue>,
    count: HashMap<u16, u32>,
    captures: Vec<FnCapture>,
}

impl FnCaptureWalk<'_> {
    fn visit(&mut self, n: &Value) {
        match n.unspan() {
            Value::If(test, t, f) => {
                self.visit(test);
                let before = self.held.clone();
                self.visit(t);
                let then = std::mem::replace(&mut self.held, before);
                self.visit(f);
                // An arm that returns reaches nothing after the branch.
                if expr_ends_in_return(f) {
                    self.held = then;
                } else if !expr_ends_in_return(t) {
                    self.meet(then);
                }
            }
            // A pass reads what the pass before it left, so the body is read twice.
            Value::Loop(bl) => {
                for _ in 0..2 {
                    let before = self.held.clone();
                    bl.operators.iter().for_each(|op| self.visit(op));
                    self.meet(before);
                }
            }
            Value::Set(v, rhs) => {
                self.visit(rhs);
                // A name set to null holds nothing to share: the scope pass empties each name
                // where it lets go, and this walk answers the same before that pass and after.
                if matches!(self.function.tp(*v).base(), Type::Function(..))
                    && !matches!(rhs.unspan(), Value::Null)
                {
                    let c = self.count.entry(*v).or_default();
                    *c += 1;
                    let mut value = FnValue::default();
                    fn_value(rhs, &self.held, (*v, *c), &mut value);
                    self.held.insert(*v, value);
                }
            }
            node => {
                if let Value::Call(d, args) = node
                    && *d == self.set_dbref
                    && let Some(Value::Var(record_local)) = args.first().map(Value::unspan)
                    && is_record_local(self.function, *record_local)
                    && let Some((capture, true)) = filled_capture(self.data, args.get(2))
                {
                    self.capture(*record_local, capture);
                }
                node.for_each_child(&mut |c| self.visit(c));
            }
        }
    }

    /// Two paths meet: a name that holds different closures on them was chosen by the branch.  A
    /// name one path alone sets, to a closure made there for it, is no choice, whichever arm it
    /// is: where the name holds none, that closure was not made.  A parameter the other path
    /// left alone still holds the caller's.
    fn meet(&mut self, mut other: HashMap<u16, FnValue>) {
        let mut names: Vec<u16> = self.held.keys().chain(other.keys()).copied().collect();
        names.sort_unstable();
        names.dedup();
        for v in names {
            let (mine, theirs) = (self.held.remove(&v), other.remove(&v));
            let met = match (mine, theirs) {
                (Some(mut mine), Some(theirs)) => {
                    let same = mine.roots.len() == theirs.roots.len()
                        && theirs.roots.iter().all(|r| mine.roots.contains(r));
                    mine.branch |= theirs.branch || !same;
                    theirs.roots.into_iter().for_each(|r| mine.add(r));
                    mine
                }
                (Some(mut one), None) | (None, Some(mut one)) => {
                    let argument = self.function.is_argument(v);
                    one.branch |= argument || one.roots.iter().any(|&(maker, _)| maker != v);
                    if argument {
                        one.add((v, 0));
                    }
                    one
                }
                (None, None) => continue,
            };
            self.held.insert(v, met);
        }
    }

    fn capture(&mut self, record_local: u16, capture: u16) {
        let now = self.held.get(&capture).cloned().unwrap_or_else(|| FnValue {
            roots: vec![(capture, 0)],
            branch: false,
        });
        match self
            .captures
            .iter_mut()
            .find(|c| c.record_local == record_local && c.capture == capture)
        {
            Some(seen) => {
                seen.held.branch |= now.branch;
                now.roots.into_iter().for_each(|r| seen.held.add(r));
            }
            None => self.captures.push(FnCapture {
                record_local,
                capture,
                held: now,
            }),
        }
    }
}

/// Every fn-ref capture in `code`, in program order, with the closures it may hold there.
fn fn_captures(data: &Data, function: &Function, code: &Value) -> Vec<FnCapture> {
    let mut walk = FnCaptureWalk {
        data,
        function,
        set_dbref: data.def_nr("OpSetDbRef"),
        held: HashMap::default(),
        count: HashMap::default(),
        captures: Vec::new(),
    };
    walk.visit(code);
    walk.captures
}

/// loft#2929, `@FR-L-CapOne` — `a = if c { fwd } else { inner }` hands a record that captures `a`
/// the closure `fwd` on some runs, so a record that captures `fwd` beside it may hold the same
/// store.  Which runs those are is not known here, but who OUTLIVES the frame is: a record that
/// is only called in the scope it was built in ([`ClosureClass::Confined`]) never needs to own
/// what it captured.  So each such record of the group borrows; the one record that is not
/// confined owns, and where there is none the frame keeps the release it has.  Two records that
/// may both leave have no owner the program text names, and keep their adoption.  One record
/// that leaves owns through the capture that names the closure itself, where it has one.
fn borrow_branch_shared(data: &Data, function: &Function, code: &Value, out: &mut CaptureBuilds) {
    let caps = fn_captures(data, function, code);
    if caps.len() < 2 || !caps.iter().any(|c| c.held.branch) {
        return;
    }
    let confined: HashSet<u16> = super::closure_classes(data, function, code)
        .into_iter()
        .filter(|&(_, k)| k == super::ClosureClass::Confined)
        .map(|(r, _)| r)
        .collect();
    let mut seen = vec![false; caps.len()];
    for start in 0..caps.len() {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        let mut group = vec![start];
        let mut at = 0;
        while at < group.len() {
            let of = group[at];
            for (i, other) in caps.iter().enumerate() {
                if !seen[i]
                    && other
                        .held
                        .roots
                        .iter()
                        .any(|r| caps[of].held.roots.contains(r))
                {
                    seen[i] = true;
                    group.push(i);
                }
            }
            at += 1;
        }
        let joined = group.iter().any(|&i| caps[i].held.branch);
        let roots = |i: usize| caps[i].held.roots.iter().map(|r| r.0).collect::<Vec<u16>>();
        let coexist = group.iter().enumerate().any(|(n, &i)| {
            group[n + 1..].iter().any(|&j| {
                let (a, b) = (caps[i].record_local, caps[j].record_local);
                a == b
                    || !super::capture_adoption::builds_are_mutually_exclusive(
                        data,
                        code,
                        a,
                        b,
                        &roots(i),
                    )
            })
        });
        if !joined || !coexist {
            continue;
        }
        let leavers: Vec<usize> = group
            .iter()
            .copied()
            .filter(|&i| !confined.contains(&caps[i].record_local))
            .collect();
        // One record may hold a closure both by its own name and through the branch
        // (`fn(q) { if d { a(q) } else { fwd(q) } }`): the capture that always holds it owns.
        // Asked record by record: a function may answer either of two such records, and the one
        // that stays is stood down in the arm that returns the other.
        let covered = leavers.iter().all(|&i| {
            caps[i].held.roots.iter().all(|r| {
                leavers.iter().any(|&j| {
                    caps[j].record_local == caps[i].record_local
                        && !caps[j].held.branch
                        && caps[j].held.roots.contains(r)
                })
            })
        });
        if leavers.len() > 1 && !covered {
            continue;
        }
        for &i in &group {
            let c = &caps[i];
            let borrows = confined.contains(&c.record_local) || (covered && c.held.branch);
            if borrows && let Type::Reference(record, _) = function.tp(c.record_local).base() {
                out.branch_shared.insert((*record, c.capture));
            }
        }
    }
}

/// loft#2889, `@FR-L-CapOwn` — the builds whose captures the frame keeps and hands, at their
/// release, to the record the field holds then ([`CaptureBuilds::exit_hands`]).
///
/// A record built in a fn field of a struct the frame hands to a call may be released by that
/// call, which writes the field again; when the struct LEAVES the frame, the record still in
/// the field on the way out may be this one or another.  Neither adopting nor borrowing at the
/// build is right on every run, so the frame keeps the store and the exit decides where it
/// goes, which is the same place on every run: the field's record.  Taken only where every
/// capture's release is the frame's plain one — a local of this frame, bound once and not by a
/// join, a literal's buffer or a loop pass — and each store is handed to one field; every other
/// build keeps the record's adoption.
///
/// The same holds, with no call, for two builds into one fn field over one store that can both
/// run (`h.f = fn() { len(z) }; h.f = fn() { len(z) + 1 }`): the field's records share one
/// type, so neither owns the store (`shared_owner_slot`), and where the host leaves the frame's
/// own release would free it under the record the caller reads.
fn pick_exit_hands(data: &Data, function: &Function, code: &Value, out: &mut CaptureBuilds) {
    if !crate::keys::exit_capture_handover() || out.adopted.is_empty() {
        return;
    }
    let builds = super::capture_adoption::field_host_builds(data, function, code);
    let mut picks = Vec::new();
    let mut handed: HashMap<u16, HashSet<(u16, u32)>> = HashMap::default();
    for b in &builds {
        let Type::Reference(record, _) = function.tp(b.record_local).base() else {
            continue;
        };
        let record = *record;
        let Some(caps) = out.adopted.get(&b.record_local) else {
            continue;
        };
        // A struct a loop rebuilds shares it with itself: each pass's record captures the store
        // the pass before captured.
        let again = !crate::keys::pass_handover_off()
            && b.repeated
            && builds.iter().any(|o| {
                o.rebuilt
                    && matches!(function.tp(o.record_local).base(),
                        Type::Reference(r, _) if *r == record)
            });
        if !b.handed && !again && !shares_a_store(data, function, code, out, &builds, b, record) {
            continue;
        }
        // Where every build of the type is in such a loop, a pass hands over what it captured
        // (`pass_handover`).
        let by_pass = again
            && builds.iter().all(|o| {
                o.repeated
                    || !matches!(function.tp(o.record_local).base(),
                        Type::Reference(r, _) if *r == record)
            });
        let mut heap = Vec::new();
        let plain = b.leaves
            && caps.iter().all(|&(c, _)| {
                match exit_hand_capture(data, function, out, b.record_local, record, c, by_pass) {
                    Some(true) => {
                        heap.push(c);
                        true
                    }
                    Some(false) => true,
                    None => false,
                }
            });
        if plain && !heap.is_empty() {
            for &c in &heap {
                handed.entry(c).or_default().insert((b.host, record));
            }
            picks.push((b, record, heap));
        }
    }
    for (b, record, heap) in picks {
        if heap
            .iter()
            .all(|c| handed.get(c).is_some_and(|f| f.len() == 1))
        {
            out.handed_host.insert(record);
            out.exit_hands
                .insert(b.record_local, (b.field.clone(), b.tp));
        }
    }
}

/// Does another build into a field of record type `record` capture a store `b`'s record
/// captures — the same local at the same assignment — on a run where `b` is built too?
fn shares_a_store(
    data: &Data,
    function: &Function,
    code: &Value,
    out: &CaptureBuilds,
    builds: &[super::capture_adoption::HandedBuild],
    b: &super::capture_adoption::HandedBuild,
    record: u32,
) -> bool {
    let Some(mine) = out.adopted.get(&b.record_local) else {
        return false;
    };
    builds.iter().any(|o| {
        o.record_local != b.record_local
            && matches!(function.tp(o.record_local).base(), Type::Reference(r, _) if *r == record)
            && out
                .adopted
                .get(&o.record_local)
                .is_some_and(|theirs| theirs.iter().any(|p| mine.contains(p)))
            && !super::capture_adoption::builds_are_mutually_exclusive(
                data,
                code,
                b.record_local,
                o.record_local,
                &mine.iter().map(|p| p.0).collect::<Vec<_>>(),
            )
    })
}

/// loft#2889 — may capture `c` of the build into record local `w` (type `record`) be handed at
/// its release?  `Some(true)` a heap store the frame releases plainly, with an exit slot;
/// `Some(false)` a value the record copies (a scalar, a text), nothing to hand; `None` any
/// other capture, which keeps the record's adoption.
fn exit_hand_capture(
    data: &Data,
    function: &Function,
    out: &CaptureBuilds,
    w: u16,
    record: u32,
    c: u16,
    by_pass: bool,
) -> Option<bool> {
    let heap = match function.tp(c).base() {
        Type::Vector(..) => true,
        Type::Reference(d, _) => {
            if data.def(*d).def_type != crate::data::DefType::Struct
                || data.def(*d).name.starts_with("__")
            {
                return None;
            }
            true
        }
        Type::Text(..)
        | Type::Integer(..)
        | Type::Float
        | Type::Single
        | Type::Boolean
        | Type::Character => false,
        _ => return None,
    };
    if !heap {
        return Some(false);
    }
    // (A store that owns a droppable keeps the frame's release: its scope-end hook runs there.)
    let plain = !function.is_argument(c)
        && !data.type_owns_droppable_anywhere(function.tp(c))
        && !out.reassigned_after_build.contains(&c)
        // (A capture assigned in the loop that builds it gives each pass's record another store;
        // one assigned outside it gives every pass the same one, which the exit can hand on.
        // Handed on pass by pass, either is given once.)
        && (by_pass || !out.rebound_in_loop.contains(&c))
        && !out.join_bound_builds.contains(&(w, c))
        && !out
            .buffer_adopted
            .values()
            .flatten()
            .any(|&(r, cc)| r == w && cc == c)
        && local_slot(data, function, record, c, crate::data::EXIT_SLOT) != usize::MAX;
    plain.then_some(true)
}

/// loft#2889, `@FR-L-CapOwn` — the release of `v` where a build in [`CaptureBuilds::exit_hands`]
/// captured the store it holds: the store goes to the `#exit` slot of the record the field
/// holds NOW, made where the field holds none (a callee wrote a lambda that captures nothing).
/// That record's cascade is the store's one release, on every run; the null test picks where
/// the record comes from, never who releases.
pub(super) fn exit_handover(
    data: &Data,
    database: &crate::database::Stores,
    function: &Function,
    builds: &CaptureBuilds,
    v: u16,
) -> Option<Value> {
    let mut hands: Vec<(&u16, &(Value, u16))> = builds.exit_hands.iter().collect();
    hands.sort_by_key(|(w, _)| **w);
    for (w, (field, tp)) in hands {
        let Type::Reference(record, _) = function.tp(*w).base() else {
            continue;
        };
        for &(c, _) in builds.adopted.get(w).into_iter().flatten() {
            if builds.backing.get(&c).copied().unwrap_or(c) != v {
                continue;
            }
            let a = local_slot(data, function, *record, c, crate::data::EXIT_SLOT);
            if a == usize::MAX {
                continue;
            }
            let pos =
                database.position(data.def(*record).known_type(), &data.attr_name(*record, a));
            let current = || Value::Call(data.def_nr("OpRefFromChildRec"), vec![field.clone()]);
            let made = v_if(
                Value::Call(data.def_nr("OpRefIsNull"), vec![current()]),
                Value::Boolean(false),
                Value::Call(data.def_nr("OpConvBoolFromRef"), vec![current()]),
            );
            let mint = Value::Drop(Box::new(Value::Call(
                data.def_nr("OpChildRec"),
                vec![field.clone(), Value::Int(i32::from(*tp))],
            )));
            return Some(Value::Insert(vec![
                v_if(made, Value::Null, mint),
                Value::Call(
                    data.def_nr("OpSetDbRef"),
                    vec![current(), Value::Int(i32::from(pos)), Value::Var(v)],
                ),
            ]));
        }
    }
    None
}

/// The local that HOLDS the store `root` reaches, as `latest` stands at this point.
///
/// A root that is itself a view holds no store: `y = vs[1]` names `vs`, and `vs` views
/// `__vdb_1`.  [`CaptureBuilds::backing`] names the holder, so the root's own backing is
/// followed (@FR-O-Latest).  Stopping at `vs` left the record adopting a local the frame never
/// frees, and the frame then freed `__vdb_1` under a returned closure that still read it
/// (loft#2154).  The bound guards a cycle; it is not a depth the language sets.
fn store_holder(latest: &HashMap<u16, u16>, root: u16) -> u16 {
    let mut holder = root;
    for _ in 0..8 {
        match latest.get(&holder) {
            Some(&next) if next != holder => holder = next,
            _ => break,
        }
    }
    holder
}

/// `@FR-O-Detach` — is `v` the snapshot a self-reading comprehension, `map` or `filter` takes of
/// the vector it replaces (`v = v.map(|x| { x + v[0] })`)?  The frame owns it and releases it: a
/// closure that reads `v` holds the snapshot in `v`'s slot, and only borrows it.
pub(super) fn is_build_snapshot(function: &Function, v: u16) -> bool {
    function.label(v).starts_with("_build_src_")
}

/// The captures a right-hand side BUILDS, each with the backing local it names.
///
/// Two spellings, the pair [`capture_build_backings`] itself carries: a struct capture names
/// the local outright (no backing), a collection capture names a VIEW whose root is the local.
/// A view minted inside this same right-hand side is resolved from the statements walked here;
/// anything older comes from `outer`, which describes the program up to — and not including —
/// the assignment this right-hand side belongs to.
///
/// A capture bound in here as well is left out (`k = if c { v = mk(); f = fn() { v }; 1 } else
/// { 0 }`): the walk of [`capture_build_backings`] meets its bind before its build, and answered
/// here first, that bind read as one after the build (`@FR-O-Latest`).  Not where it names the
/// store of `target`, the local being assigned: the walk has moved that one on by then.
fn captures_built_in(
    data: &Data,
    function: &Function,
    target: u16,
    rhs: &Value,
    set_dbref: u32,
    outer: &HashMap<u16, u16>,
) -> Vec<(u16, u16, Option<u16>)> {
    let mut latest = outer.clone();
    let mut found: Vec<(u16, u16, Option<u16>)> = Vec::new();
    let mut bound_here: HashSet<u16> = HashSet::default();
    rhs.walk(&mut |node: &Value| match node.unspan() {
        Value::Set(c, src) => {
            bound_here.insert(*c);
            match crate::use_analysis::view_root_slots(data, src).as_deref() {
                Some([root]) if bind_views_root(function, *c, src, *root) => {
                    latest.insert(*c, *root);
                }
                _ => {
                    latest.remove(c);
                }
            }
        }
        Value::Call(d, args) if *d == set_dbref => {
            // The RECORD is args[0] and the capture args[2].  Both are needed: which local a
            // record adopted decides ownership, and one local may be adopted by several
            // records (@FR-L-CapOwn).
            if let (Some(Value::Var(record)), Some((c, fn_half))) = (
                args.first().map(Value::unspan),
                filled_capture(data, args.get(2)),
            ) {
                let backing = if fn_half {
                    None
                } else {
                    latest.get(&c).copied()
                };
                if !bound_here.contains(&c) || backing == Some(target) {
                    found.push((*record, c, backing));
                }
            }
        }
        _ => {}
    });
    found
}

/// The capture whose value may be `v`'s store among OTHERS — a join — when its record adopts
/// it: `v`'s scope-exit free is then released by store identity against that capture.
///
/// loft#1721.  A capture bound from a join (`c = f() ?? []`, a value branch) holds whichever
/// arm's store ran, so neither "the record adopted `v`" nor "it did not" is true of every run.
/// Freed plainly, the arm that ran was released while an escaping closure still read it
/// (`[3,3]` for `[1,2,3]`); spared, the arm that did not run leaked.  `OpFreeRefIfDistinct(v,
/// capture)` answers per run: the store the capture holds is the record's to release, every
/// other arm's is the frame's.
///
/// Only for a capture assigned ONCE before its build and not rebuilt in a loop.  Identity
/// against the LOCAL is loft#1446's hazard otherwise: a local reassigned after the build reads
/// "distinct" for the very store the record holds.
pub(super) fn join_capture_witness(
    data: &Data,
    function: &Function,
    built_with: &CaptureBuilds,
    v: u16,
) -> Option<u16> {
    built_with
        .captured_locals(function)
        .iter()
        .copied()
        .find(|&c| {
            c != v
            && !built_with.rebuilt_in_loop.contains(&c)
            && !built_with.reassigned_after_build.contains(&c)
            // The arms read off the assignment at the build name a PROJECTION arm's root too
            // (`r = if p { mk(5) } else { base.inner }` holds `base`'s store on that path),
            // which no dep or join owner records (loft#2131).
            && (capture_join_candidates(function, c).contains(&v)
                || built_with
                    .join_arms_at_build
                    .get(&c)
                    .is_some_and(|arms| arms.contains(&v)))
            && capture_is_adopted(data, function, built_with, c)
        })
}

/// The store captured local `c` holds, as a store operand: a fn-ref's closure half
/// (`OpFnRefClosure(c)`), any other capture itself.  [`join_capture_witness`]'s release compares
/// `v` against it, and a fn-ref is no store reference: read as one, the comparison is a pun the
/// interpreter tolerates and the C backend refuses (`pick = if c { fwd } else { inner }`
/// captured by a lambda).  `LOFT_NO_CAPTURE_STORE_CLOSURE=1` passes the fn-ref itself.
pub(super) fn capture_store(function: &Function, c: u16, data: &Data) -> Value {
    if matches!(function.tp(c).base(), Type::Function(..))
        && !crate::env_once!(std::env::var_os("LOFT_NO_CAPTURE_STORE_CLOSURE").is_some())
    {
        call("OpFnRefClosure", c, data)
    } else {
        Value::Var(c)
    }
}

/// Is captured local `w` released by the closure record that adopts it, so a literal work-ref
/// whose store `w` adopted at its bind (`r = { …; S { … } }`, `r = id(S { … })` — the buffer
/// `pair_literal_buffers` pairs with `w`) releases only where it holds another store?
///
/// loft#2766, `@FR-H-FreeTwice` / `@FR-L-CapOwn`.  The record takes `w`'s release over and its
/// cascade frees the store `w` named at the build; the buffer's own plain free released that
/// store a second time.  A join's arms are [`join_capture_witness`]'s; this is the one-arm
/// adoption.  The same conditions: assigned once before the build, not rebuilt in a loop, and
/// adopted by its record — anything else keeps the buffer's plain free.
/// `LOFT_NO_CAPTURED_ADOPTER_PAIR=1` keeps it plain everywhere.
pub(super) fn captured_adopter_released(
    data: &Data,
    function: &Function,
    built_with: &CaptureBuilds,
    w: u16,
) -> bool {
    crate::keys::captured_adopter_pair()
        && w < function.next_var()
        && function.is_captured(w)
        && !built_with.rebuilt_in_loop.contains(&w)
        && !built_with.reassigned_after_build.contains(&w)
        && capture_is_adopted(data, function, built_with, w)
}

/// The captured local that VIEWS `v` on some path (`lift_viewers`, keyed by viewer) when its
/// closure record adopts the store it names: `v`'s scope-exit release then stands down by store
/// identity against that capture, hook and free alike.
///
/// loft#2756, `@FR-H-FreeTwice` / `@FR-L-CapOwn`.  `b = if c { f() ?? return } else { g() }`
/// leaves `b` naming the chain's `_ncr_N` temp on the first path, and the temp releases it at
/// the frame's end — `b` itself stands down there (`lift_viewer_guard`).  A closure capturing
/// `b` takes `b`'s release over, so its cascade frees that same store, and the temp freed it
/// again.  The record holds whichever store `b` named at the build, so on the path where that
/// is the temp's, the record is its one releaser; on the other path the temp holds nothing of
/// `b`'s and releases its own.  The same conditions as [`join_capture_witness`]: a capture
/// assigned once before its build and not rebuilt in a loop, whose record adopts it — any
/// other capture answers `None` and the temp keeps its plain release.
pub(super) fn lift_viewed_capture(
    data: &Data,
    function: &Function,
    built_with: &CaptureBuilds,
    lift_viewers: &HashMap<u16, Vec<u16>>,
    v: u16,
) -> Option<u16> {
    if !crate::keys::lift_view_capture() {
        return None;
    }
    let mut viewers: Vec<u16> = lift_viewers
        .iter()
        .filter(|(c, viewed)| **c != v && viewed.contains(&v))
        .map(|(c, _)| *c)
        .collect();
    viewers.sort_unstable();
    viewers.into_iter().find(|&c| {
        function.is_captured(c)
            && !built_with.rebuilt_in_loop.contains(&c)
            && !built_with.reassigned_after_build.contains(&c)
            && capture_is_adopted(data, function, built_with, c)
    })
}

/// [`join_capture_witness`] for a capture reassigned after its build: because the local
/// has been rebound away from the adopted store, use the closure record's own capture slot
/// `(record local, slot position)` as the witness holding that store while the record
/// lives (loft#1725).
///
/// Applies only when a single closure record in the frame captures `c` (two records may
/// hold different stores under one name), adopts it, and escapes the frame — an
/// in-frame record is released by the frame itself; the caller guards whether the build ran.
pub(super) fn reassigned_join_capture_slot(
    data: &Data,
    database: &crate::database::Stores,
    function: &Function,
    d_nr: u32,
    built_with: &CaptureBuilds,
    v: u16,
) -> Option<(u16, u16)> {
    let c = (0..function.next_var()).find(|&c| {
        c != v
            && function.is_captured(c)
            && rebound_join_capture(built_with, c)
            && built_with.join_arms_at_build[&c].contains(&v)
            && capture_is_adopted(data, function, built_with, c)
    })?;
    let mut slot = None;
    for w in 0..function.next_var() {
        if !is_record_local(function, w) || took_a_namesake(function, built_with, w, c) {
            continue;
        }
        let Type::Reference(record, _) = function.tp(w).base() else {
            continue;
        };
        if !data.def(*record).label().starts_with("__closure_") {
            continue;
        }
        let a = local_slot(data, function, *record, c, "");
        if a != usize::MAX {
            // Require a single escaping closure record (an in-frame record is freed by the frame).
            if slot.is_some() || !record_store_leaves_frame(data, function, d_nr, w) {
                return None;
            }
            let pos =
                database.position(data.def(*record).known_type(), &data.attr_name(*record, a));
            slot = Some((w, pos));
        }
    }
    slot
}

/// Is `c` a join-bound capture assigned again behind its build, or captured inside a loop?  The
/// frame releases each arm of the join itself, by asking the records' slots
/// ([`join_capture_slots`], [`reassigned_join_capture_slot`]), so a record released ahead of
/// those releases lets go of the capture first (`ArmLetsGo`, loft#3118).
pub(super) fn rebound_join_capture(builds: &CaptureBuilds, c: u16) -> bool {
    (builds.reassigned_after_build.contains(&c) || builds.rebuilt_in_loop.contains(&c))
        && builds
            .join_arms_at_build
            .get(&c)
            .is_some_and(|arms| !arms.is_empty())
}

/// The capture slots `(record local, slot position)` that say per run whether `v`, one arm of a
/// join a closure captured, is a record's to release — for [`free_unless_slot_holds`].  Two
/// captures ask it, and the captured local cannot answer for either: one assigned again behind
/// its build or built in a loop ([`rebound_join_capture`]), whose local names another store or
/// null by then, and one whose build may not run, whose
/// local names the arm that ran though no record holds it (loft#3118).  Nor can one whose block has
/// `ended`: `r = { c = …; f = fn() { c.x }; f() }` (loft#3198).  Every record that owns
/// the capture is listed: each holds the store the local named at its own build.  One that stays
/// in the frame only borrows a capture bound again behind it (`mark_borrowed_captures`), so there
/// the frame's plain release stands.
///
/// Empty where [`reassigned_join_capture_slot`] answers (one record that leaves the frame).
pub(super) fn join_capture_slots(
    data: &Data,
    database: &crate::database::Stores,
    function: &Function,
    d_nr: u32,
    built_with: &CaptureBuilds,
    v: u16,
    ended: impl Fn(u16) -> bool,
) -> Vec<(u16, u16)> {
    let rebound = (0..function.next_var()).find(|&c| {
        c != v
            && function.is_captured(c)
            && rebound_join_capture(built_with, c)
            && built_with.join_arms_at_build[&c].contains(&v)
            && capture_is_adopted(data, function, built_with, c)
    });
    if rebound.is_some()
        && reassigned_join_capture_slot(data, database, function, d_nr, built_with, v).is_some()
    {
        return Vec::new();
    }
    let Some(c) = rebound.or_else(|| {
        join_capture_witness(data, function, built_with, v)
            .filter(|&c| ended(c) || adoption_build_is_conditional(function, built_with, c))
            .or_else(|| {
                // The buffer of a literal the capture took: a local that is still there answers
                // for it (`pair_literal_buffers`), and one whose block has ended cannot
                // (loft#3239).
                built_with
                    .buffer_adopted
                    .get(&v)?
                    .iter()
                    .map(|&(_, c)| c)
                    .find(|&c| ended(c) && captured_adopter_released(data, function, built_with, c))
            })
    }) else {
        return Vec::new();
    };
    let mut slots = Vec::new();
    for w in (0..function.next_var())
        .filter(|&w| is_record_local(function, w) && !took_a_namesake(function, built_with, w, c))
    {
        let Type::Reference(record, _) = function.tp(w).base() else {
            continue;
        };
        let a = local_slot(data, function, *record, c, "");
        if rebound.is_some()
            && !super::capture_adoption::record_leaves_frame(data, function, d_nr, w)
        {
            continue;
        }
        if data.def(*record).label().starts_with("__closure_") && a != usize::MAX {
            slots.push((
                w,
                database.position(data.def(*record).known_type(), &data.attr_name(*record, a)),
            ));
        }
    }
    slots
}

/// `@FR-L-CapRebind` (loft#1862) — the capture slots of the PASS-CONFINED records built over
/// keyed local `v` when `v` is rebound after the build, as (record local, slot position).
///
/// The rebind gives `v` a fresh store while the record keeps the one it was built with
/// ([`crate::parser::Parser::keyed_rebind_mint`]).  The frame then frees what `v` names last
/// (`@FR-O-Latest`), a record that leaves the frame frees what it adopted, but a pass-confined
/// record adopts nothing (loft#1610) and is rebuilt in place on the next pass without
/// releasing a collection it displaces: the build-time store was released by nobody, once per
/// pass.  `v`'s scope exit releases it, by store identity — when no rebind ran the slot and
/// `v` name one store, which the frame's own free covers.  Empty for a build on a branch: a
/// pass that skips it leaves the slot naming an earlier pass's store, already released.
pub(super) fn rebound_capture_slots(
    data: &Data,
    database: &crate::database::Stores,
    function: &Function,
    built_with: &CaptureBuilds,
    v: u16,
) -> Vec<(u16, u16)> {
    if !built_with.reassigned_after_build.contains(&v)
        || !crate::parser::vectors::is_keyed(function.tp(v))
    {
        return Vec::new();
    }
    let mut slots = Vec::new();
    for w in 0..function.next_var() {
        if !is_record_local(function, w) {
            continue;
        }
        let Type::Reference(record, _) = function.tp(w).base() else {
            continue;
        };
        if data.def(*record).label().starts_with("__closure_")
            && built_with.pass_confined.contains(record)
            && !took_a_namesake(function, built_with, w, v)
            && local_slot(data, function, *record, v, "") != usize::MAX
        {
            let a = local_slot(data, function, *record, v, "");
            slots.push((
                w,
                database.position(data.def(*record).known_type(), &data.attr_name(*record, a)),
            ));
        }
    }
    slots
}

/// The stores a JOIN assigned by `rhs` may leave in its destination, or empty when `rhs` is no
/// join: a `??` temp's value chain with its default arm's owners (`Function::join_owners`,
/// loft#1721), else a value branch's per-arm constructions ([`construction_work_refs`]).
/// Read off the assignment, so it stays true of the build it reaches however often the
/// destination is assigned afterwards.  loft#1725.
///
/// A `??` whose value the bind took whole (`@FR-H-Move`) is no join: its temps were reset behind
/// the bind, and the destination owns whichever store ran (loft#3239).
fn join_arm_stores(rhs: &Value, function: &Function, data: &Data) -> Vec<u16> {
    let mut out: Vec<u16> = Vec::new();
    rhs.walk(&mut |node: &Value| {
        if let Value::Set(t, _) = node.unspan()
            && !function.join_owners(*t).is_empty()
        {
            let mut work: Vec<u16> = function.join_owners(*t).to_vec();
            work.extend(function.tp(*t).depend());
            while let Some(a) = work.pop() {
                if a == *t || a == u16::MAX || function.is_argument(a) || out.contains(&a) {
                    continue;
                }
                out.push(a);
                work.extend_from_slice(function.join_owners(a));
                work.extend(function.tp(a).depend());
            }
        }
    });
    // A branch arm beside a `??` is an arm too (`if … { f() ?? [] } else { [7] }`): the two
    // spellings of a join union, and one arm on its own is no join at all.
    let mut arms = construction_work_refs(rhs, function, data);
    branch_arm_stores(rhs, function, &mut arms);
    let branch = arms.len() > 1;
    for a in arms {
        if (branch || !out.is_empty()) && !out.contains(&a) {
            out.push(a);
        }
    }
    let moved = super::scan_set::moved_join_holders(rhs, function, data);
    if out.iter().all(|a| moved.contains(a)) {
        out.clear();
    }
    out
}

/// The stores the arms of a value branch name — each arm block's own result deps, through
/// nested branches — for the arms [`construction_work_refs`] does not list (a collection
/// literal is built into a `__vdb_N`, not a record work-ref) — and an arm that is a compiler
/// temp OWNING its store: a record `??`'s present arm is `__ncc_N`, which holds the call's
/// result itself (loft#2210).
fn branch_arm_stores(v: &Value, function: &Function, out: &mut Vec<u16>) {
    match v.unspan() {
        Value::If(_, t, e) => {
            branch_arm_stores(t, function, out);
            branch_arm_stores(e, function, out);
        }
        // @FR-O-Proxy asks free — an arm the frame owns is handed to the capturing closure,
        // which then releases it instead of the frame; @FR-O-Override's never-free veto
        // answers first.
        Value::Var(x)
            if function.label(*x).starts_with("__")
                && !function.is_argument(*x)
                && !function.is_skip_free(*x)
                && function.tp(*x).depend().is_empty()
                && function.tp(*x).base().heap_def_nr().is_some() =>
        {
            if !out.contains(x) {
                out.push(*x);
            }
        }
        // A literal default behind `??` whose `_vec_N` view does the releasing: the parser
        // silences the `__vdb_N` record it is read out of there (loft#1322), so the view is the
        // name the frame frees the store by (loft#3118).
        // @FR-O-Proxy asks free, with @FR-O-Override's veto (`is_skip_free`) beside it.
        Value::Var(x)
            if function.label(*x).starts_with("_vec_")
                && !function.is_argument(*x)
                && !function.is_skip_free(*x)
                && function.tp(*x).depend().is_empty()
                && matches!(function.tp(*x).base(), Type::Vector(..)) =>
        {
            if !out.contains(x) {
                out.push(*x);
            }
        }
        // An arm that is a call by itself (`3 => plain(3)`) delivers in the buffer it hands its
        // callee; the same arm in braces is a block whose deps name that buffer.
        Value::Call(..) => {
            if let Some(buffer) = super::backings::call_buffer_of(v, function)
                && !out.contains(&buffer)
            {
                out.push(buffer);
            }
        }
        // An arm's block whose tail is a block or a branch answers what that tail answers: a
        // `??` inside an arm (`if p { f() ?? g() } else { h() }`) is a block ending in a branch
        // whose default arm ends in its owner, and that owner is a store the local may hold
        // (loft#2877, `@FR-H-FreeTwice`).  `LOFT_NO_ARM_TAIL_STORES=1` stops at the arm's block.
        Value::Block(bl) => {
            match bl.operators.last().map(Value::unspan) {
                Some(tail @ Value::If(..)) => branch_arm_stores(tail, function, out),
                Some(tail @ (Value::Block(_) | Value::Var(_)))
                    if crate::keys::arm_tail_stores() =>
                {
                    branch_arm_stores(tail, function, out);
                }
                _ => {}
            }
            if !matches!(bl.operators.last().map(Value::unspan), Some(Value::If(..))) {
                for d in bl.result.depend() {
                    if !out.contains(&d) {
                        out.push(d);
                    }
                }
            }
        }
        _ => {}
    }
}

/// The stores capture `c` may hold when its value is a JOIN — every dep and the backing chain
/// behind it, and at each step a `??` temp's default-arm owners (`Function::join_owners`) —
/// or empty when it is not a join (one dep chain and no `??` temp on it), which
/// [`backs_an_adopted_capture`]'s single-store answer already covers.  loft#1721.
fn capture_join_candidates(function: &Function, c: u16) -> Vec<u16> {
    // loft#1726 — a sunk branch bind records its arms' stores on the capture itself.
    let mut join = function.tp(c).depend().len() > 1 || !function.join_owners(c).is_empty();
    let mut out = Vec::new();
    let mut work = function.tp(c).depend();
    work.extend_from_slice(function.join_owners(c));
    let mut seen = HashSet::default();
    while let Some(v) = work.pop() {
        if v == c || v == u16::MAX || function.is_argument(v) || !seen.insert(v) {
            continue;
        }
        out.push(v);
        let owners = function.join_owners(v);
        if !owners.is_empty() {
            join = true;
            work.extend_from_slice(owners);
        }
        work.extend(function.tp(v).depend());
    }
    if join { out } else { Vec::new() }
}

/// Is `v` the store behind a capture whose closure record ADOPTS it?
///
/// `get_free_vars` suppresses a captured local's scope-exit free by asking `is_captured` of
/// the local it is about to free — but a collection capture names a VIEW, and the local
/// holding the store is the backing one, which no closure captured by name. This asks the
/// question the other way round: does some captured local in this frame reach `v`?
///
/// ⚠ It gates on `frame_owns_capture_store`, the SAME predicate `record_adopts_capture`
/// uses, and that is the whole point. Suppressing the free and adopting the store have to be
/// one decision: suppress without adopting and the store is never freed at all, adopt without
/// suppressing and it is freed twice. An earlier cut answered them in two places — a parse-time
/// mark for the free and this pass for the verdict — and a capture the verdict called BORROWED
/// had already had its backing free suppressed, so it leaked
/// (`1248-a-capture-that-cannot-be-borrowed-from`). Asking one function keeps them from
/// disagreeing by construction.
pub(crate) fn backs_an_adopted_capture(
    data: &Data,
    function: &Function,
    built_with: &CaptureBuilds,
    v: u16,
) -> bool {
    built_with.captured_locals(function).iter().any(|&c| {
        c != v
            // loft#1869 — a captured FN-REF's store is its closure record, released through the
            // fn-ref itself; its type deps name what it viewed, never a store it backs.
            && !matches!(function.tp(c).base(), Type::Function(..))
            // @FR-O-Latest, the collection half of the same sentence — and only where the
            // record REBUILDS.  A build inside a loop rewrites its capture slot on every pass,
            // so the backing the FIRST pass adopted is not what the record holds at the end
            // and suppressing its free hands the store to an adoption two passes stale
            // (measured: `__vdb_1` never freed in a vector-capture loop).  A build that runs
            // ONCE is the opposite case and must keep its suppression however often the
            // capture is reassigned afterwards — that is #323's escaping factory, whose
            // record outlives the frame; declining there frees the store the escaped closure
            // still reads, which `1324-a-reassigned-capture-suppresses-the-store-the-record-\
            // holds` catches as `null(oob)`.
            // loft#2352 — and only where the capture is assigned inside that loop: a capture
            // assigned once before it hands every pass's record the same store, the last
            // record holds it, and the frame's release of it is made conditional on that
            // record (`adoption_build_is_conditional`, a loop build being conditional).
            // loft#3079 — a record built outside every loop is built once: it holds the backing of
            // that build whatever a loop does with the capture ([`built_once_over`]).
            && (!built_with.rebound_in_loop.contains(&c)
                || built_once_over(data, function, built_with, c, v))
            && capture_is_adopted(data, function, built_with, c)
            && !only_borrowed(data, function, built_with, c, v)
            && match built_with.backing.get(&c) {
                // @FR-O-Latest — the record holds the store this capture named AT THE BUILD, so
                // that is the one local whose free it takes over.  Reading the type dep instead
                // aims the suppression at whatever the local names LAST, which for a capture
                // reassigned after the build is a different store: the adopted one is then freed
                // by the frame as well and an escaping closure reads a released store, while the
                // one the local now names is suppressed although nobody adopted it and leaks.
                // A capture built more than once over different backings (`a` over `[9]`, the
                // local reassigned, `b` over a new slot) has a record holding EACH of them, so
                // each of those frees is the one a record takes over (loft#1715's
                // `reset_between`).
                Some(&backing) => {
                    backing == v
                        || (crate::keys::every_build_backing()
                            && built_with
                                .backings_at_builds
                                .get(&c)
                                .is_some_and(|all| all.contains(&v)))
                }
                // No build point in this body, or a right-hand side naming no single root: the
                // type dep is the only fact there is, and it is right whenever the local is
                // assigned once.
                // A JOIN capture's stores are released by identity instead
                // (`join_capture_witness`), so none of them is suppressed wholesale.
                // So is one whose value WAS a join at the build and was assigned since: its
                // type names the later store, which the record never held (loft#1725).
                None => {
                    backing_chain(function, c).contains(&v)
                        && capture_join_candidates(function, c).is_empty()
                        && !built_with.join_arms_at_build.contains_key(&c)
                }
            }
    })
}

/// The record locals whose build took capture `c` in backing `v`.
fn builds_over(builds: &CaptureBuilds, c: u16, v: u16) -> impl Iterator<Item = u16> {
    builds
        .built_backing
        .iter()
        .filter(move |&(&(_, x), &b)| x == c && b == v)
        .map(|(&(record, _), _)| record)
}

/// loft#3079, `@FR-O-Latest` — does a record built outside every loop adopt capture `c` in backing
/// `v`?  `LOFT_NO_BACKING_PER_RECORD=1` answers no.
fn built_once_over(
    data: &Data,
    function: &Function,
    builds: &CaptureBuilds,
    c: u16,
    v: u16,
) -> bool {
    crate::keys::backing_per_record()
        && builds_over(builds, c, v).any(|w| {
            !builds.records_built_in_loop.contains(&w)
                && record_takes_over(data, function, builds, w, c)
        })
}

/// loft#3079, `@FR-L-CapOwn` — does every record built over backing `v` of capture `c` borrow it?
/// Another record may adopt `c` in another backing; this one the frame releases.
fn only_borrowed(data: &Data, function: &Function, builds: &CaptureBuilds, c: u16, v: u16) -> bool {
    crate::keys::backing_per_record()
        && builds_over(builds, c, v).next().is_some()
        && !builds_over(builds, c, v).any(|w| record_takes_over(data, function, builds, w, c))
}

/// Would [`mark_borrowed_captures`] ADOPT the capture named by local `c`?
///
/// Asked through the record rather than off `c` alone, because that pass declines captures
/// this frame nonetheless owns: its attribute filter admits only a `Reference` attribute with
/// non-empty deps — the cascade-relevant share marker — and a capture outside that class keeps
/// its frame-exit free. `test_a_store_backed_capture_still_declines_and_still_answers` is one
/// on purpose (loft#1248's minting capture, which still declines the lift), and reading only
/// `frame_owns_capture_store` here suppressed its free while the record declined to adopt it,
/// so the store leaked at program exit.
///
/// Several records may capture `c`, some borrowing it (`CaptureBuilds::handed_host`) beside one
/// that takes it over: any that does is the store's owner, whichever was built first
/// (`@FR-L-CapOne`).
fn capture_is_adopted(data: &Data, function: &Function, builds: &CaptureBuilds, c: u16) -> bool {
    (0..function.next_var()).any(|w| record_takes_over(data, function, builds, w, c))
}

/// [`capture_is_adopted`] for the record local `w` alone.
fn record_takes_over(
    data: &Data,
    function: &Function,
    builds: &CaptureBuilds,
    w: u16,
    c: u16,
) -> bool {
    if !is_record_local(function, w) {
        return false;
    }
    let Type::Reference(record, _) = function.tp(w).base() else {
        return false;
    };
    let record = *record;
    data.def(record).label().starts_with("__closure_")
        && (0..data.attributes(record)).any(|a| {
            goes_by(function, c, &capture_name(data, function, record, a))
                && (function.is_skip_free(c)
                    || captured_local(data, function, builds, w, record, a) == c)
                // A fn-ref capture's d_nr half shares the name and holds no store (loft#1869).
                && !matches!(data.attr_type(record, a).base(), Type::Function(..))
                && capture_attr_is_cascade_relevant(data, record, a)
                && record_adopts_capture(data, function, builds, record, a)
        })
}

/// The locals that BACK `start`, nearest first — the chain `frame_owns_capture_store` walks
/// to reach the one that owns the store.
///
/// Empty when `start` owns its store directly, which is the struct case: there is nothing
/// behind it to mark.
/// Does the bind `v = rhs`, whose right-hand side is rooted at `root`, leave `v` VIEWING
/// the store `root` holds?
///
/// [`CaptureBuilds::backing`] names the local that HOLDS the store a capture reaches, and a
/// capture owning its store outright has none.  A right-hand side naming a single root
/// answers neither question on its own: `mb = cap` names `cap` and still mints `mb` a store
/// of its own, so recording `cap` as the backing suppressed a frame-exit free that the
/// closure's cascade never took over, and the copied-from record was freed by nobody
/// (loft#1487, one store per copy-bound capture, both backends).
///
/// `binding.md` is what separates the two, and it separates them by the SHAPE of the
/// right-hand side rather than by any fact about `v`: `@FR-B-View` makes a PROJECTION —
/// `q = __vdb_1[…]`, `x = b.s`, an element read — name an interior place, so the root keeps
/// holding the store; `@FR-B-Copy` makes a plain bind of a whole heap value COPY, so a bare
/// local read leaves `v` owning a store of its own.  `@FR-B-Ref-Alias` is the one bare-name
/// exception, and it says so in the destination's type.
///
/// ⚠ **Asked of `v`'s DEPS instead, this is the wrong currency and the reassignment cells
/// fail.** The map is built by a per-ASSIGNMENT walk because `@FR-O-Latest` needs the store
/// the capture named AT THE BUILD; a dep read describes what the local names LAST, so a
/// capture reassigned after its build loses the backing the record still holds and the
/// frame frees it under the escaped closure — `1324-a-reassigned-capture-suppresses-the-\
/// store-the-record-holds` reads `null(oob)` on exactly that.  The right-hand side is a
/// fact about this assignment and stays true however often the local is assigned again.
///
/// `@FR-L-CapOwn` — a captured heap store is freed once, by whichever of the record and the
/// frame outlives the other.  A store no capture reaches is not in that trade at all, so
/// naming it here takes away the frame's release without giving the cascade anything.
fn bind_views_root(function: &Function, v: u16, rhs: &Value, root: u16) -> bool {
    // `@FR-N-Shape` — through `base()`, because "is this destination a `&` LINK" is a shape
    // question and a `&τ?` links exactly as its dense twin does.
    let dest = function.tp(v).base();
    // A view the scope pass MATERIALISES owns its copy: a capture of it names that copy, not
    // the container it was bound from (loft#2245).
    root != v
        && !function.materialised_views.contains(&v)
        && !function.is_argument(root)
        && (!rhs_is_a_bare_local_read(rhs) || matches!(dest, Type::RefVar(_)))
}

/// Is this right-hand side a bare read of another local — the `@FR-B-Copy` shape, as opposed
/// to a projection naming a place inside one?
///
/// Peels the wrappers a right-hand side arrives in and nothing else: a `Span` is a source
/// position, and the parser wraps a one-expression arm in a `Block` with a single operator.
fn rhs_is_a_bare_local_read(rhs: &Value) -> bool {
    match rhs.unspan() {
        Value::Var(_) => true,
        Value::Block(bl) if bl.operators.len() == 1 => rhs_is_a_bare_local_read(&bl.operators[0]),
        Value::Insert(ops) if ops.len() == 1 => rhs_is_a_bare_local_read(&ops[0]),
        _ => false,
    }
}

fn backing_chain(function: &Function, start: u16) -> Vec<u16> {
    let mut chain = Vec::new();
    let mut v = start;
    for _ in 0..8 {
        let dep = function.tp(v).depend();
        if dep.len() != 1 || dep[0] == v || function.is_argument(dep[0]) {
            break;
        }
        v = dep[0];
        chain.push(v);
    }
    chain
}

/// The captures whose closure build sits inside a LOOP.
///
/// A build that runs once adopts one store and keeps it; a build in a loop rewrites its
/// record's capture slot on every pass, so only the LAST adoption is the one the record still
/// holds and every earlier backing is the frame's to free again.
/// The capture variables whose closure BUILD may not run — it sits under an `if`, a `match` or
/// a loop body rather than on the straight line from the function's entry to its exit.
///
/// `@FR-L-CapOwn` — the frame gives its release up to the record's cascade, and a cascade that
/// never happens is not a release.  Over-approximating costs a runtime test where a static
/// suppression would have done; under-approximating strands the store, so a construct this walk
/// does not recognise must read as CONDITIONAL rather than as straight-line.
fn capture_arg_var(arg: Option<&Value>, fn_closure: u32) -> Option<u16> {
    match arg?.unspan() {
        Value::Var(c) => Some(*c),
        Value::Call(fc, cargs) if *fc == fn_closure => match cargs.first()?.unspan() {
            Value::Var(c) => Some(*c),
            _ => None,
        },
        _ => None,
    }
}

fn captures_built_conditionally(
    node: &Value,
    set_dbref: u32,
    fn_closure: u32,
    branched: bool,
    out: &mut HashSet<u16>,
) {
    if branched
        && let Value::Call(d, args) = node.unspan()
        && *d == set_dbref
        && let Some(c) = capture_arg_var(args.get(2), fn_closure)
    {
        out.insert(c);
    }
    match node.unspan() {
        // An `if`'s CONDITION is on the straight line; only the two arms are conditional.
        // `match` lowers to nested `If`, so it needs no arm of its own here.
        Value::If(cond, then, alt) => {
            captures_built_conditionally(cond, set_dbref, fn_closure, branched, out);
            captures_built_conditionally(then, set_dbref, fn_closure, true, out);
            captures_built_conditionally(alt, set_dbref, fn_closure, true, out);
        }
        // A statement SEQUENCE is walked in order, because an early `return` earlier in it
        // takes everything after it off the straight line.  `if p { return … } return …;`
        // builds the second closure at the block's top level — inside no arm, so the walk read
        // it as unconditional — while the arm's return is exactly what skips it.  The frame had
        // then given its release away to a record that run never built, and the capture leaked
        // (one store per call).  This is the same bound `@FR-L-CapOne`'s terminating-arm clause
        // draws from the other side: an arm that returns is exclusive with what follows it.
        //
        // Keyed on a `Return` appearing ANYWHERE in a preceding operator, which over-
        // approximates — a `return` inside a nested lambda's body would count, and a run-time
        // test would be emitted where a static suppression would have done.  That is the
        // direction this walk's own contract asks for: over-approximating costs a test,
        // under-approximating strands the store.
        Value::Block(bl) => {
            let mut br = branched;
            for op in &bl.operators {
                captures_built_conditionally(op, set_dbref, fn_closure, br, out);
                br = br || subtree_has_return(op);
            }
        }
        Value::Insert(ops) => {
            let mut br = branched;
            for op in ops {
                captures_built_conditionally(op, set_dbref, fn_closure, br, out);
                br = br || subtree_has_return(op);
            }
        }
        other => other.for_each_child(&mut |ch| {
            captures_built_conditionally(
                ch,
                set_dbref,
                fn_closure,
                branched || matches!(other, Value::Loop(_)),
                out,
            );
        }),
    }
}

/// loft#2284, `@FR-L-CapOwn` — the captures of a closure record this frame builds into a fn
/// FIELD that the frame also overwrites.  The overwrite displaces the record
/// (`fn_ref_field_reset` binds it as `___oldrec_N`) while the frame may still use what it
/// captured, so whether the record is there at the frame's end is a fact of the run — the
/// same fact as a build in a branch.  The reset nulls the record local when the record it
/// displaces is that one (`capture_adoption::ReleaseOps::patch`), and the frame's release,
/// made conditional on the record local, is then the one.
///
/// Keyed on the record TYPE a displaced-record local holds, or that two of this frame's builds
/// share (a capturing overwrite rebuilds in the field's own slot, `parser::closures`): a build of
/// another type is never displaced by this frame.
fn captures_of_displaced_records(
    function: &Function,
    code: &Value,
    set_dbref: u32,
    fn_closure: u32,
    out: &mut HashSet<u16>,
) {
    let record_of = |t: u16| match function.tp(t).base() {
        Type::Reference(r, _) => Some(*r),
        _ => None,
    };
    let mut displaced: Vec<u32> = (0..function.count())
        .filter(|&t| {
            function
                .name(t)
                .trim_start_matches('_')
                .starts_with("oldrec")
        })
        .filter_map(record_of)
        .collect();
    // A CAPTURING overwrite builds the new record in the field's own slot, with no
    // displaced-record local: two builds of one record type (a fn field's union) are the sign.
    let builds: Vec<u32> = (0..function.count())
        .filter(|&w| is_record_local(function, w))
        .filter_map(record_of)
        .collect();
    for (i, r) in builds.iter().enumerate() {
        if builds[i + 1..].contains(r) && !displaced.contains(r) {
            displaced.push(*r);
        }
    }
    if displaced.is_empty() {
        return;
    }
    code.walk(&mut |n| {
        if let Value::Call(d, args) = n.unspan()
            && *d == set_dbref
            && let Some(Value::Var(rec)) = args.first().map(Value::unspan)
            && let Some(c) = capture_arg_var(args.get(2), fn_closure)
            && *rec < function.count()
            && is_record_local(function, *rec)
            && matches!(function.tp(*rec).base(), Type::Reference(r, _) if displaced.contains(r))
        {
            out.insert(c);
        }
    });
}

/// Does `node` contain a `return` anywhere within it?
///
/// The signal that everything AFTER `node` in a statement sequence is conditional: a run that
/// takes that return never reaches them.  Answers about the whole subtree rather than its tail,
/// because the return that matters here is the one inside a branch arm — a tail return would end
/// the sequence anyway.
fn subtree_has_return(node: &Value) -> bool {
    let mut found = false;
    node.walk(&mut |n| {
        if matches!(n.unspan(), Value::Return(_)) {
            found = true;
        }
    });
    found
}

fn captures_built_in_a_loop(
    node: &Value,
    set_dbref: u32,
    fn_closure: u32,
    in_loop: bool,
    out: &mut CaptureBuilds,
) {
    let inner = in_loop || matches!(node.unspan(), Value::Loop(_));
    if in_loop
        && let Value::Call(d, args) = node.unspan()
        && *d == set_dbref
        && let Some(c) = capture_arg_var(args.get(2), fn_closure)
    {
        out.rebuilt_in_loop.insert(c);
        if let Some(Value::Var(record)) = args.first().map(Value::unspan) {
            out.records_built_in_loop.insert(*record);
        }
    }
    node.unspan().for_each_child(&mut |ch| {
        captures_built_in_a_loop(ch, set_dbref, fn_closure, inner, out);
    });
}

/// loft#2352 — the captures built inside a loop whose local, at the loop's end, may name a
/// store no record holds: it is ASSIGNED in that loop after a build of it (in walk order, an
/// assignment whose right-hand side holds the build counting as after it), or
/// the build sits in a branch of the loop body while the loop assigns it.  A capture assigned
/// only outside the loop, or assigned before an unconditional build on every pass, names at
/// the end exactly the store the last record holds.  Collected per loop, so an assignment in
/// one loop and a build in another do not pair.
pub(super) fn captures_rebound_in_a_loop(
    node: &Value,
    set_dbref: u32,
    fn_closure: u32,
    out: &mut HashSet<u16>,
) {
    if let Value::Loop(_) = node.unspan() {
        // A loop that builds no closure record re-binds no capture, nor does any loop inside
        // it: answered before the walk collects the loop's assignments (one per function on
        // the stdlib's own loops, otherwise).
        let builds =
            node.any_node(&mut |n| matches!(n.unspan(), Value::Call(d, _) if *d == set_dbref));
        if !builds {
            return;
        }
        let mut first_build: HashMap<u16, usize> = HashMap::default();
        let mut sets: Vec<(u16, usize)> = Vec::new();
        let mut at = 0usize;
        node.walk(&mut |n| {
            at += 1;
            match n.unspan() {
                Value::Call(d, args) if *d == set_dbref => {
                    if let Some(c) = capture_arg_var(args.get(2), fn_closure) {
                        first_build.entry(c).or_insert(at);
                    }
                }
                // A build inside the assignment's OWN right-hand side captures the value the
                // local held before it: the assignment completes after that build.
                Value::Set(v, rhs) => {
                    let mut inside = false;
                    rhs.walk(&mut |m| {
                        if let Value::Call(d, args) = m.unspan()
                            && *d == set_dbref
                            && capture_arg_var(args.get(2), fn_closure) == Some(*v)
                        {
                            inside = true;
                        }
                    });
                    sets.push((*v, if inside { usize::MAX } else { at }));
                }
                _ => {}
            }
        });
        // Branched WITHIN the loop body: from the loop's children, since the walk counts
        // every build under a `Loop` node as conditional.
        let mut branched: HashSet<u16> = HashSet::default();
        node.unspan().for_each_child(&mut |ch| {
            captures_built_conditionally(ch, set_dbref, fn_closure, false, &mut branched);
        });
        for (v, i) in sets {
            if let Some(&b) = first_build.get(&v)
                && (i > b || branched.contains(&v))
            {
                out.insert(v);
            }
        }
    }
    node.unspan().for_each_child(&mut |ch| {
        captures_rebound_in_a_loop(ch, set_dbref, fn_closure, out);
    });
}

/// Does the build that adopted `v`'s store sit in a branch?
///
/// Both spellings of "the record took this local's store", the pair [`CaptureBuilds`] carries:
/// a STRUCT capture names the local outright, a COLLECTION capture names a view whose backing
/// local is this one and which no closure captured by name.  A backing of ANY of the capture's
/// builds: a record let go of in an arm asks by the capture's name (`ArmLetsGo`), so the frame
/// must answer for the store of each of them (loft#3120).
pub(super) fn adoption_build_is_conditional(
    function: &Function,
    builds: &CaptureBuilds,
    v: u16,
) -> bool {
    builds.built_conditionally.contains(&v)
        || (builds.built_conditionally.iter())
            .any(|&c| viewed_without_a_backing(function, builds, c, v))
        || builds
            .backing
            .iter()
            .any(|(c, b)| *b == v && builds.built_conditionally.contains(c))
        || builds
            .backings_at_builds
            .iter()
            .any(|(c, all)| all.contains(&v) && builds.built_conditionally.contains(c))
}

/// Is `v` what capture `c` views, by its type?  A bind that names no root (`m = many(7)[0]!`)
/// records no backing, and [`backs_an_adopted_capture`] reads the type for it.
pub(super) fn viewed_without_a_backing(
    function: &Function,
    builds: &CaptureBuilds,
    c: u16,
    v: u16,
) -> bool {
    c < function.count()
        && !builds.backing.contains_key(&c)
        && !builds.join_arms_at_build.contains_key(&c)
        && backing_chain(function, c).contains(&v)
}

/// The locals whose stores the capture `c` may have handed to a record: `c` itself, the backing
/// of each of its builds and each arm of a choice it was bound to.
pub(super) fn capture_stores(builds: &CaptureBuilds, c: u16) -> Vec<u16> {
    let mut out = vec![c];
    out.extend(builds.backing.get(&c).copied());
    out.extend(builds.backings_at_builds.get(&c).into_iter().flatten());
    out.extend(builds.join_arms_at_build.get(&c).into_iter().flatten());
    out
}

/// Release `v`'s store unless the closure record in `record` was built.
///
/// `@FR-L-CapOwn` — the store is freed ONCE, and where the build is conditional only the run
/// knows by whom.  The record local is the witness: `emit_lambda_code` inits it to the empty
/// slot and the build is the only thing that mints into it, so "a record is there" and "the
/// cascade that replaces this free will run" are the same fact.
///
/// "A record is there" refuses BOTH spellings of absent, the pair `build_into_return_buffer`
/// names for the same reason: the never-built slot (`rec == 0`, `OpConvBoolFromRef`) and the
/// freed one (`store_nr == u16::MAX`, `OpRefIsNull`).  `if is_null { false } else { has_rec }`
/// is how `&&` lowers.
///
/// Not for a local with an OWNER WITNESS (`@FR-O-Witness`): that one names the store where no
/// build took it, and the sweep releases it (loft#3801).
///
/// `hook` is the release's drop (`@FR-H-Drop`), run ahead of the free on the same path.
///
/// For a local the loop binds again, "a record is there" is asked of a record slot the pass
/// ends: the scope pass clears it where the pass's frees end (`pass_records`, loft#2835), so a
/// record there is this pass's, and holds this pass's store.
pub(super) fn free_unless_record_built(
    v: u16,
    records: &[u16],
    hook: Option<Value>,
    data: &Data,
) -> Value {
    let present = any_record_built(records, data);
    let release = call("OpFreeRef", v, data);
    let release = match hook {
        Some(hook) => Value::Insert(vec![hook, release]),
        None => release,
    };
    v_if(present, Value::Null, release)
}

/// "One of these closure records was built, and is there": the test [`free_unless_record_built`]
/// makes, both spellings of absent refused.
fn any_record_built(records: &[u16], data: &Data) -> Value {
    // ANY of them being there is the fact: where several records can hold this store they are
    // mutually exclusive builds, so on a given run at most one exists — and that one's cascade
    // is the release this free stands down for.  Folded right so the last record is the base
    // case and each earlier one short-circuits to `true`, which is how `||` lowers.
    records
        .iter()
        .rev()
        .map(|&record| {
            v_if(
                call("OpRefIsNull", record, data),
                Value::Boolean(false),
                call("OpConvBoolFromRef", record, data),
            )
        })
        .reduce(|acc, one| v_if(one, Value::Boolean(true), acc))
        .unwrap_or(Value::Boolean(false))
}

/// Release `v`, one arm of a join a closure record adopted, unless a record built over the join
/// holds its store — `(record local, slot position)` for each record that captures it
/// ([`join_capture_slots`]).  A record never built holds nothing, so on a run that skips its
/// build the arm is the frame's outright (`@FR-L-CapOwn`).  Placed ahead of the records' own
/// releases, whose cascade ends the slots it reads.
pub(super) fn free_unless_slot_holds(
    v: u16,
    slots: &[(u16, u16)],
    hook: Option<Value>,
    data: &Data,
) -> Value {
    let free = call("OpFreeRef", v, data);
    let free = match hook {
        Some(hook) => Value::Insert(vec![hook, free]),
        None => free,
    };
    let slots: Vec<(u16, i32)> = slots.iter().map(|&(w, pos)| (w, i32::from(pos))).collect();
    unless_slot_holds(v, &slots, free, data)
}

/// `release`, on the runs where none of the closure records in `slots` — `(record local, slot
/// position)` — was built holding `v`'s store (`@FR-L-CapOwn`).
pub(super) fn unless_slot_holds(
    v: u16,
    slots: &[(u16, i32)],
    release: Value,
    data: &Data,
) -> Value {
    slots.iter().rev().fold(release, |release, &(w, pos)| {
        let held = Value::Call(
            data.def_nr("OpGetDbRef"),
            vec![Value::Var(w), Value::Int(pos)],
        );
        let elsewhere = v_if(
            any_record_built(&[w], data),
            Value::Call(data.def_nr("OpDistinctStore"), vec![Value::Var(v), held]),
            Value::Boolean(true),
        );
        v_if(elsewhere, release, Value::Null)
    })
}

/// `@FR-L-CapOwn` — the closure record in `record`, where one was built, lets go of the
/// capture its slot at `off` holds: its cascade, run when its host is released, then frees
/// nothing of it (`scopes::capture_adoption::left_behind_records`).
pub(super) fn record_lets_go(record: u16, off: i32, data: &Data) -> Value {
    let present = v_if(
        call("OpRefIsNull", record, data),
        Value::Boolean(false),
        call("OpConvBoolFromRef", record, data),
    );
    let detach = Value::Call(
        data.def_nr("OpSetDbRef"),
        vec![
            Value::Var(record),
            Value::Int(off),
            Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new()),
        ],
    );
    v_if(present, detach, Value::Null)
}

/// loft#2281, `@FR-L-CapOne` — release `v`'s store unless the record that LEAVES on this run
/// holds it, where which record leaves is a fact of the run (`group_leaver_is_per_run`).
///
/// Every record in `owners` adopted the capture, at field offset `off`.  First, each record
/// that is there and is not one the return hands out (by store identity) lets go of the field,
/// so its cascade, run at its own release later in this sweep, frees nothing of it: a record
/// left behind never frees (`(L-CapOwn)`).  `rets` are the fn-refs this return may hand out, and
/// `captors` the closures it may hand out that hold the record in a slot of theirs, one list per
/// owner ([`super::capture_adoption::leaver_slots`]).
/// Then the frame frees the store unless a record still holds the field — the one that
/// leaves, which takes the release over.  With none returned every record lets go and the
/// frame's release is the one.
pub(super) fn free_unless_leaver_holds(
    v: u16,
    owners: &[(u16, i32)],
    rets: &[u16],
    captors: &[Vec<super::capture_adoption::LeaverSlot>],
    hook: Option<Value>,
    data: &Data,
) -> Value {
    let present = |r: u16| {
        v_if(
            call("OpRefIsNull", r, data),
            Value::Boolean(false),
            call("OpConvBoolFromRef", r, data),
        )
    };
    let field = |r: u16, off: i32| {
        Value::Call(
            data.def_nr("OpGetDbRef"),
            vec![Value::Var(r), Value::Int(off)],
        )
    };
    let mut out = Vec::new();
    for (i, &(r, off)) in owners.iter().enumerate() {
        let detach = Value::Call(
            data.def_nr("OpSetDbRef"),
            vec![
                Value::Var(r),
                Value::Int(off),
                Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new()),
            ],
        );
        // Distinct from every fn-ref the return may hand out, folded as `&&` lowers.
        let detach = rets.iter().rev().fold(detach, |inner, &h| {
            v_if(
                Value::Call(
                    data.def_nr("OpDistinctStore"),
                    vec![Value::Var(r), call("OpFnRefClosure", h, data)],
                ),
                inner,
                Value::Null,
            )
        });
        // Nor held by a closure the return hands out, down to the slot that names the record.
        let distinct = |r: u16, held: Value| {
            Value::Call(data.def_nr("OpDistinctStore"), vec![Value::Var(r), held])
        };
        let detach = captors
            .get(i)
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .rev()
            .fold(detach, |inner, slot| {
                let mut holds = Value::Boolean(true);
                if let (Some(h), Some(&(outer, _))) = (slot.ret, slot.path.last()) {
                    holds = v_if(
                        distinct(outer, call("OpFnRefClosure", h, data)),
                        Value::Boolean(false),
                        holds,
                    );
                }
                for (n, &(captor, at)) in slot.path.iter().enumerate() {
                    let inner_record = if n == 0 { r } else { slot.path[n - 1].0 };
                    holds = v_if(
                        present(captor),
                        v_if(
                            distinct(inner_record, field(captor, at)),
                            Value::Boolean(false),
                            holds,
                        ),
                        Value::Boolean(false),
                    );
                }
                v_if(holds, Value::Null, inner)
            });
        out.push(v_if(present(r), detach, Value::Null));
    }
    let kept = owners
        .iter()
        .rev()
        .map(|&(r, off)| {
            v_if(
                present(r),
                Value::Call(data.def_nr("OpConvBoolFromRef"), vec![field(r, off)]),
                Value::Boolean(false),
            )
        })
        .reduce(|acc, one| v_if(one, Value::Boolean(true), acc))
        .unwrap_or(Value::Boolean(false));
    let release = call("OpFreeRef", v, data);
    let release = match hook {
        Some(hook) => Value::Insert(vec![hook, release]),
        None => release,
    };
    out.push(v_if(kept, Value::Null, release));
    Value::Insert(out)
}

/// Is local `w` a closure record this frame BUILDS (`___clos_N`, `emit_lambda_code`)?  The
/// other locals of a closure-record type are not: the lambda's own `__closure` parameter, a
/// rebuild's snapshot (`__disp_N`, `Scopes::displaced_drop`), which copies a record to run
/// its cascade, and a displaced field record (`___oldrec_N`, loft#1877), bound to run its
/// cascade — none is a record a capture lives in, and read as one it decided the record type
/// never adopts its capture, which strips that release for every record of the type.
/// The name of the local closure record `record`'s capture attribute `a` holds: the attribute's
/// own name, or — for the `<name>__clos` half of a captured fn-ref (loft#1869) — the fn-ref
/// local `<name>`, through which the frame holds that closure's record.
///
/// loft#2886 — read in frame `function`: a fn field's union record gives each frame slots of
/// its own ([`capture_slot`]), so a slot of another frame names no local here.
pub(crate) fn capture_name(data: &Data, function: &Function, record: u32, a: usize) -> String {
    let name = frame_local_name(data, function, record, a);
    match name.strip_suffix("__clos") {
        Some(base) if capture_slot(data, function, record, base) != usize::MAX => base.to_string(),
        _ => name,
    }
}

/// loft#3140, `@FR-L-CapOwn` — the local whose value slot `a` of the closure record in
/// `record_local` holds.  Two blocks may each declare the name, and a name lookup answers one of
/// them, so the build says which; the name answers only where this body holds no build of it (a
/// relayed capture).  A pass's own copy (`loop_captures::copy`) stands for what it copies.
pub(super) fn captured_local(
    data: &Data,
    function: &Function,
    builds: &CaptureBuilds,
    record_local: u16,
    record: u32,
    a: usize,
) -> u16 {
    let name = capture_name(data, function, record, a);
    let named = |n: &str| function.var_by_own_name(n);
    if !crate::keys::capture_by_build() {
        return named(&name);
    }
    let taken = builds.adopted.get(&record_local).and_then(|caps| {
        // A `skip_free` local is a copy made for the slot, named as what it copies, unless a
        // witness releases its stores by identity: then it is the program's own.
        let own = || {
            caps.iter().map(|&(c, _)| c).filter(|&c| {
                !function.is_skip_free(c)
                    || function.owner_witness(c).is_some()
                    || function.holds_record_of(c).is_some()
            })
        };
        own()
            .find(|&c| function.name(c) == name)
            .or_else(|| own().find(|&c| goes_by(function, c, &name)))
            .or_else(|| {
                caps.iter()
                    .find(|&&(c, _)| goes_by(function, c, &name))
                    .map(|&(c, _)| named(function.name(c)))
                    .filter(|&c| c != u16::MAX)
            })
    });
    taken.unwrap_or_else(|| named(&name))
}

/// Is captured local `c` a copy that a closure build took for its record (`loop_captures`)?  Named
/// as what it copies, and the record's to release: the frame has no free of it.
pub(super) fn copied_for_a_build(function: &Function, c: u16) -> bool {
    !crate::keys::displaced_owner_release_off()
        && function.is_skip_free(c)
        && function.is_captured(c)
        && !function.label(c).is_empty()
        && !function.label(c).starts_with('_')
}

/// Did the build of `record_local` put such a copy in slot `a`?  [`captured_local`] answers the
/// program's own local of that name.
pub(super) fn captured_a_copy(
    data: &Data,
    function: &Function,
    builds: &CaptureBuilds,
    record_local: u16,
    record: u32,
    a: usize,
) -> bool {
    let name = capture_name(data, function, record, a);
    builds.adopted.get(&record_local).is_some_and(|caps| {
        (caps.iter()).any(|c| copied_for_a_build(function, c.0) && goes_by(function, c.0, &name))
    })
}

/// Does every build of a `record` in this frame that fills slot `a` put such a copy there?
pub(super) fn captures_only_copies(
    data: &Data,
    function: &Function,
    builds: &CaptureBuilds,
    record: u32,
    a: usize,
) -> bool {
    let name = capture_name(data, function, record, a);
    let mut any = false;
    for (&w, caps) in &builds.adopted {
        if !matches!(function.tp(w).base(), Type::Reference(r, _) if *r == record) {
            continue;
        }
        for (c, _) in caps.iter().filter(|c| goes_by(function, c.0, &name)) {
            if !copied_for_a_build(function, *c) {
                return false;
            }
            any = true;
        }
    }
    any
}

/// The slot of closure record `record` that captures local `c`, or the one beside it that
/// `suffix` names (`__own`, `__clos`, the exit slot).  A slot bears the captured variable's own
/// name (`q#300091`); one spelled as the program wrote it is `c`'s where [`goes_by`] says so.  No
/// owner slot where the record takes the store at the build ([`Function::taken_at_build`]).
pub(crate) fn local_slot(
    data: &Data,
    function: &Function,
    record: u32,
    c: u16,
    suffix: &str,
) -> usize {
    if suffix == "__own" && function.taken_at_build(record, c) {
        return usize::MAX;
    }
    let of = |name: &str| capture_slot(data, function, record, &format!("{name}{suffix}"));
    match of(function.name(c)) {
        usize::MAX if goes_by(function, c, function.written_name(c)) => {
            of(function.written_name(c))
        }
        a => a,
    }
}

/// loft#3140 — did the build of the record in `w` take another local of `c`'s name?  Then the slot
/// [`local_slot`] finds there is not `c`'s.
pub(super) fn took_a_namesake(function: &Function, builds: &CaptureBuilds, w: u16, c: u16) -> bool {
    builds.adopted.get(&w).is_some_and(|caps| {
        !function.is_skip_free(c)
            && caps.iter().all(|&(x, _)| x != c)
            && caps.iter().any(|&(x, _)| {
                !function.is_skip_free(x) && function.written_name(x) == function.written_name(c)
            })
    })
}

/// Is `name`, a capture's, the name of local `c`: its own, or the one the program wrote where no
/// other local has that name (`@FR-B-Scope`, loft#3017), or that of the link whose record it holds?
pub(super) fn goes_by(function: &Function, c: u16, name: &str) -> bool {
    function.name(c) == name
        || function.holds_record_of(c) == Some(name)
        || function.written_name(c) == name
            && !(0..function.next_var())
                .any(|v| v != c && !function.is_argument(v) && function.name(v) == name)
}

/// [`captured_local`] for a caller that knows the record's type alone.
pub(super) fn captured_local_of_type(
    data: &Data,
    function: &Function,
    builds: &CaptureBuilds,
    record: u32,
    a: usize,
) -> u16 {
    let holder = (0..function.next_var()).find(|w| {
        builds.adopted.contains_key(w)
            && matches!(function.tp(*w).base(), Type::Reference(r, _) if *r == record)
    });
    captured_local(
        data,
        function,
        builds,
        holder.unwrap_or(u16::MAX),
        record,
        a,
    )
}

/// loft#2886, `@FR-L-CapOwn` — the definitions frame `function` answers for: its own, and the
/// template it is an instance of (a template's lambdas were laid out under the template), or
/// the function an arm of a `parallel` block was taken from (`scopes::arm_bodies`).
fn frame_ids(data: &Data, function: &Function) -> Vec<u32> {
    let known = |d: u32| (d != u32::MAX).then_some(d);
    std::iter::successors(known(data.fn_def_nr(function)), |&d| {
        known(data.def(d).instance_of)
    })
    .collect()
}

/// loft#2886, `@FR-L-CapOwn` — the attribute of closure record `record` that holds capture
/// `name` of frame `function`.  A fn field's union record gives a frame whose capture name
/// another frame already used a slot of its own, `f<frame>__<name>`
/// (`Parser::merge_closure_attrs`), because a slot's owned-or-borrowed mark is one for every
/// frame that fills it; every other capture's slot is its name.
pub(crate) fn capture_slot(data: &Data, function: &Function, record: u32, name: &str) -> usize {
    for f in frame_ids(data, function) {
        let a = data.attr(record, &format!("f{f}__{name}"));
        if a != usize::MAX {
            return a;
        }
    }
    data.attr(record, name)
}

/// loft#2886 — the local name slot `a` of `record` holds a capture of in frame `function`, the
/// inverse of [`capture_slot`]: a framed slot of this frame is its local's name, a framed slot
/// of another frame and a name slot this frame has its own framed slot for name no local
/// (`<name>#other`).
fn frame_local_name(data: &Data, function: &Function, record: u32, a: usize) -> String {
    let name = data.attr_name(record, a);
    let ids = frame_ids(data, function);
    if let Some((digits, local)) = name.strip_prefix('f').and_then(|r| r.split_once("__"))
        && !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && data.def(record).is_union_record()
    {
        return if digits.parse::<u32>().is_ok_and(|f| ids.contains(&f)) {
            local.to_string()
        } else {
            format!("{name}#other")
        };
    }
    if capture_slot(data, function, record, &name) != a {
        return format!("{name}#other");
    }
    name
}

/// loft#2131 — the capture whose OWNER slot attribute `a` of `record` is
/// (`Parser::add_capture_owner_slots`): `<name>__own` beside a capture `<name>`.
pub(crate) fn owner_slot_capture(data: &Data, record: u32, a: usize) -> Option<String> {
    let name = data.attr_name(record, a);
    name.strip_suffix("__own")
        .filter(|base| data.attr(record, base) != usize::MAX)
        .map(str::to_string)
}

/// loft#2131 — does a closure record this frame BUILDS carry an owner slot for local `v`?
/// Then `v`'s ownership at the build is handed to that slot by STORE IDENTITY, through `v`'s
/// owner witness, and the capture slot beside it only borrows (`@FR-L-CapOwn`).
pub(crate) fn has_owner_slot(data: &Data, function: &Function, v: u16) -> bool {
    (0..function.next_var()).any(|w| {
        is_record_local(function, w)
            && matches!(function.tp(w).base(), Type::Reference(rec, _)
                if data.def(*rec).label().starts_with("__closure_")
                    && local_slot(data, function, *rec, v, "__own") != usize::MAX)
    })
}

/// The local a build's `OpSetDbRef(record, pos, fill)` captures: a bare `Var`, or the
/// closure half of a fn-ref local (`OpFnRefClosure(Var)`, loft#1869) — `true` for the latter,
/// whose store is the fn-ref's closure record and never a view of the local's backing.
fn filled_capture(data: &Data, fill: Option<&Value>) -> Option<(u16, bool)> {
    match fill.map(Value::unspan)? {
        Value::Var(c) => Some((*c, false)),
        Value::Call(d, args) if data.def(*d).name() == "OpFnRefClosure" => {
            match args.first()?.unspan() {
                Value::Var(c) => Some((*c, true)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Is a build's fill read out of the closure record of the lambda that builds it?
fn fills_from_own_closure(data: &Data, function: &Function, fill: Option<&Value>) -> bool {
    matches!(fill.map(Value::unspan), Some(Value::Call(d, args))
        if data.def(*d).name() == "OpGetDbRef"
            && matches!(args.first().map(Value::unspan), Some(Value::Var(c))
                if function.is_argument(*c) && function.label(*c) == "__closure"))
}

pub(super) fn is_record_local(function: &Function, w: u16) -> bool {
    !function.is_argument(w) && function.label(w).starts_with("___clos_")
}

/// The `Set(c, …)` nodes that give a NULL local its store under `if OpRefIsNull(c) { … }`
/// — the step a build over a null collection capture, and an append to an absent collection,
/// begin with.  Identified by node address, for [`capture_build_backings`]'s walk.
fn null_slot_sets(code: &Value, data: &Data) -> HashSet<*const Value> {
    let is_null = data.def_nr("OpRefIsNull");
    let mut out: HashSet<*const Value> = HashSet::default();
    code.walk(&mut |n: &Value| {
        if let Value::If(cond, then, _) = n.unspan()
            && let Value::Call(d, args) = cond.unspan()
            && *d == is_null
            && let Some(Value::Var(c)) = args.first().map(Value::unspan)
        {
            let c = *c;
            then.walk(&mut |m: &Value| {
                if matches!(m.unspan(), Value::Set(v, _) if *v == c) {
                    out.insert(std::ptr::from_ref(m));
                }
            });
        }
    });
    out
}

/// The branches whose two arms each assign one CAPTURED local — a value branch written out per
/// arm — with the store owner of each arm's assignment (its call buffer `__ref_N` or literal
/// backing `__vdb_N`), keyed by the else arm's last assignment of the local.
fn arm_written_joins(
    code: &Value,
    function: &Function,
    data: &Data,
) -> HashMap<*const Value, (u16, Vec<u16>)> {
    // The arm's LAST assignment of `v`: its address, and the owner of the store it binds.
    let last_set = |arm: &Value, v: u16| -> Option<(*const Value, Option<u16>)> {
        let mut last = None;
        arm.walk(&mut |n: &Value| {
            if let Value::Set(x, rhs) = n.unspan()
                && *x == v
            {
                let owner = super::backings::delivered_buffer_of(rhs, function)
                    .or_else(|| super::backings::materialised_buffer_of(rhs, function))
                    .or_else(|| super::backings::literal_backing_of(rhs, function, data));
                last = Some((std::ptr::from_ref(n), owner));
            }
        });
        last
    };
    let mut out: HashMap<*const Value, (u16, Vec<u16>)> = HashMap::default();
    code.walk(&mut |n: &Value| {
        let Value::If(_, t, e) = n.unspan() else {
            return;
        };
        for v in 0..function.next_var() {
            if !function.is_captured(v) {
                continue;
            }
            match (last_set(t, v), last_set(e, v)) {
                (Some((_, Some(ot))), Some((se, Some(oe)))) if ot != oe => {
                    out.insert(se, (v, vec![ot, oe]));
                }
                // No assignment in the else arm (or no else): the walk adds the store the local
                // held before the branch when it reaches the then arm's assignment.
                (Some((st, Some(ot))), None) => {
                    out.insert(st, (v, vec![ot]));
                }
                _ => {}
            }
        }
    });
    out
}

/// loft#2756, `@FR-H-FreeTwice` — for each `(temp, captured local)` the scope pass recorded,
/// let the temp go with a null (`OpNullRefSentinel`: a compiler temp's null releases nothing)
/// right after the build stores the local into the closure record adopting it: the record
/// releases that store from there on, and the temp's plain release at every exit frees it only
/// on the exits before the build.  The adopting record is the one `capture_is_adopted` reads.
pub(super) fn insert_lift_let_go(
    code: &mut Value,
    function: &Function,
    data: &Data,
    pairs: &[(u16, u16)],
) {
    let set_dbref = data.def_nr("OpSetDbRef");
    let null = data.def_nr("OpNullRefSentinel");
    for &(v, c) in pairs {
        // Two blocks may each capture a local of the name (loft#3140): the record is the one
        // whose build takes `c` itself.
        let holders = adopting_records(data, function, c);
        let builds = |n: &Value| {
            n.any_node(&mut |m| {
                matches!(m.unspan(), Value::Call(d, a) if *d == set_dbref
                    && matches!(a.first().map(Value::unspan), Some(Value::Var(x)) if holders.contains(x))
                    && matches!(a.get(2).map(Value::unspan), Some(Value::Var(x)) if *x == c))
            })
        };
        let let_go = Value::Set(v, Box::new(Value::Call(null, Vec::new())));
        place_after(code, &builds, &let_go);
    }
}

/// The closure-record locals whose type holds a capture of `c`'s name: the records
/// [`capture_is_adopted`] asks about.
fn adopting_records(data: &Data, function: &Function, c: u16) -> Vec<u16> {
    (0..function.next_var())
        .filter(|&w| {
            is_record_local(function, w)
                && matches!(function.tp(w).base(), Type::Reference(r, _)
                if data.def(*r).label().starts_with("__closure_")
                    && (0..data.attributes(*r)).any(|a| goes_by(function, c, &capture_name(data, function, *r, a))))
        })
        .collect()
}

/// Insert `stmt` after the first statement `hit` names, in the innermost statement list
/// holding it: inside a closure build, right after the capture field's store and ahead of the
/// build's `FnRef` and of any exit the scope pass lowered into the build (a returned closure).
fn place_after(n: &mut Value, hit: &dyn Fn(&Value) -> bool, stmt: &Value) -> bool {
    let list: Option<&mut Vec<Value>> = match n {
        Value::Block(b) => Some(&mut b.operators),
        Value::Loop(b) => Some(&mut b.operators),
        Value::Insert(ops) => Some(ops),
        _ => None,
    };
    if let Some(ops) = list {
        for i in 0..ops.len() {
            if !hit(&ops[i]) {
                continue;
            }
            if place_after(&mut ops[i], hit, stmt) {
                return true;
            }
            ops.insert(i + 1, stmt.clone());
            return true;
        }
        return false;
    }
    match n {
        Value::If(_, t, f) => place_after(t, hit, stmt) || place_after(f, hit, stmt),
        Value::Set(_, v) => place_after(v, hit, stmt),
        Value::Span(b) => place_after(&mut b.1, hit, stmt),
        _ => false,
    }
}
