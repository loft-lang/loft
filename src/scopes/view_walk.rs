// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! Which VIEW bindings must be materialised: the in-order walk that finds every view still live
//! across a disturbance of its container, so the scan copies it out instead of aliasing storage
//! that may move.

use super::disturbance::{
    CAPTURE_SLOT_BIT, ContainerAt, Disturbance, DisturbedParams, NULLED_SLOT_BIT, ParamDisturbance,
    RemovedParams, ViewCause, cleared_tagged_slots, grown_containers, named_place,
    overwritten_records, released_children, reshaped_containers, reshaped_containers_except_slot,
    value_write_clears,
};
use super::places::{
    ParamPlace, add_offset, call_arg_at, compose_param_at, get_record_literal_keys,
    keyed_payload_view, named_place_depth, peel_stack_ref, same_place, text_field,
    value_view_places_depth,
};
use crate::data::{Data, Type, Value};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::use_analysis::ANY_FIELD;
use crate::variables::Function;

mod captures;
mod copy_events;
mod write_back;
use copy_events::Names;
pub(super) use copy_events::frame_writes;
pub(crate) use copy_events::hands_to_code;
use write_back::PendingBack;

/// A link a growth leaves open, the statement its re-bind goes after, and what the walk knew
/// of it before the growth.
type Followed = (u16, *const Value, Option<Disturbance>, Option<Disturbance>);

/// `LOFT_NO_SKIPPED_PATH_JOIN=1` — the walk's state after a loop is the body's end alone, and
/// after an `if` a plain bind is the then-arm's alone: the falsifier of the path joins below.
fn skipped_path_join_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_SKIPPED_PATH_JOIN").is_some())
}

/// The part of [`ViewWalk`]'s state that differs per PATH, taken where a path that skips the
/// code between leaves it ([`ViewWalk::path_state`], [`ViewWalk::join_path`]).
struct PathState {
    open: Vec<Vec<(u16, u16, u32)>>,
    shaken: HashMap<u16, Disturbance>,
    view_keys: HashMap<u16, Vec<Value>>,
    view_depth: HashMap<u16, u8>,
    view_index: HashMap<u16, (u32, i32)>,
    maybe_own: HashSet<u16>,
    written: HashMap<u16, u32>,
    plain_binds: HashSet<u16>,
    read_from: HashMap<u16, Vec<u16>>,
    ended: HashMap<u16, super::capture_keep::Ended>,
}

/// Add the variables another path read each bind from.
fn join_read_from(into: &mut HashMap<u16, Vec<u16>>, other: HashMap<u16, Vec<u16>>) {
    for (v, from) in other {
        let here = into.entry(v).or_default();
        for c in from {
            if !here.contains(&c) {
                here.push(c);
            }
        }
    }
}

/// The place a value block's TAIL views, with the block's own `Set`s added to `env` so a tail
/// that names one of them resolves to the value it was bound to.
/// The place a `text` PAYLOAD binding views: its bind reads `OpGetText(base, offset)`, the
/// field of the subject `base` at `offset` (loft#1665).
///
/// Kept apart from [`crate::scopes::value_view_places_depth`] on purpose.  `OpGetText` answers an owned COPY of the
/// characters, so it is no projection for the deps proxy or the ownership readers, and adding
/// it to the shared projection list would change what every one of them answers.  Only a
/// binding whose writes the parser MIRRORS into that field is a view of it, and only the
/// disturbance walk asks.  The second answer counts the element reads on the way;
/// `temps`: a compiler's own container answers too.  A subject that is itself a projection names the place IT views; a
/// base that is neither answers nothing, which costs the materialise and keeps today's mirror.
fn text_payload_place(
    value: &Value,
    data: &Data,
    function: &Function,
    temps: bool,
) -> Option<(ParamPlace, u8)> {
    let Value::Call(d_nr, args) = value.unspan() else {
        return None;
    };
    if data.def(*d_nr).name() != "OpGetText" || args.len() != 2 {
        return None;
    }
    match (args[0].unspan(), args[1].unspan()) {
        (Value::Var(x), Value::Int(off)) if temps || !function.is_hidden_container(*x) => {
            Some(((*x, u32::try_from(*off).ok()?), 0))
        }
        (base, off) => {
            // `@FR-L-CapHeap` — in a closure the record may be a captured variable.
            let ((c, field), depth) = crate::use_analysis::view_source_place_depth(data, base)
                .or_else(|| {
                    let captured = crate::use_analysis::captured_place(data, base);
                    captured.filter(|_| temps).map(|place| (place, 0))
                })
                .filter(|((c, _), _)| temps || !function.is_hidden_container(*c))?;
            Some(((c, text_field(field, depth, off)), depth))
        }
    }
}

/// The literal key each keyed REMOVAL in `code` names, per container place.
///
/// Only for the record-per-element kinds: a `sorted` removal ends every place the container
/// holds whatever key it named, so recording its key would invite a caller to spare a view
/// the rule does not spare.  Absent from the map means "no literal key here", which every
/// reader must treat as *disturbs everything* — the conservative direction.
///
/// `h[k] = null` lowers to `OpHashRemove(coll, OpGetRecord(coll, tp, n, k…), tp)`, so the key
/// is read out of the removal's own argument through [`get_record_literal_keys`] — the same
/// reader the view side uses, so the two cannot disagree about what a key is.
fn keyed_removal_keys(
    code: &Value,
    data: &Data,
    function: &Function,
    database: Option<&crate::database::Stores>,
) -> HashMap<(u16, u32), Vec<Value>> {
    let mut out: HashMap<(u16, u32), Vec<Value>> = HashMap::default();
    let mut ambiguous: HashSet<(u16, u32)> = HashSet::default();
    code.walk(&mut |v| {
        let Value::Call(d, args) = v else { return };
        if data.def(*d).name() != "OpHashRemove" {
            return;
        }
        let Some(place) = args.first().and_then(|a| named_place(a, data)) else {
            return;
        };
        let is_sorted = if place.1 == ANY_FIELD {
            matches!(
                function.tp(place.0).peel_link().base(),
                Type::Sorted(_, _, _)
            )
        } else {
            args.get(2).map(Value::unspan).is_none_or(|a| match a {
                Value::Int(tp) => database.is_none_or(|db| {
                    let tp = (*tp as usize) & 0x7fff;
                    matches!(
                        db.types.get(tp).map(|t| &t.parts),
                        None | Some(
                            crate::database::Parts::Sorted(..)
                                | crate::database::Parts::Ordered(..)
                        )
                    )
                }),
                _ => true,
            })
        };
        if is_sorted || ambiguous.contains(&place) {
            return;
        }
        // TWO removals from one container in one statement, or one whose key is computed:
        // either way this statement does not name a single sparable key, so drop the entry
        // and leave the place conservative.
        match args.get(1).and_then(|a| get_record_literal_keys(a, data)) {
            Some(keys) if !out.contains_key(&place) => {
                out.insert(place, keys);
            }
            _ => {
                out.remove(&place);
                ambiguous.insert(place);
            }
        }
    });
    out
}

/// @PLN130 F8 — which `&` parameters of `d_nr` are REASSIGNED wholesale by its body.
///
/// A `&` param's slot is a double indirection into the caller's variable, and @PLN87 P2.2
/// lowers `p = T{…}` on one to *"build a fresh store, write it through, free the store the
/// caller was holding"*. So a callee doing that destroys a store the CALLER may have views
/// into — measured on `--native` as a read of `703`, a `Wide` field belonging to an unrelated
/// later allocation. Nothing at the call site says so, which is why the caller needs this
/// fact about the callee rather than a guess from the argument's shape.
///
/// Answered from the callee's IR: a `Set` targeting an argument slot whose declared type is
/// `RefVar`. Argument slots lead the variable numbering, so the slot number indexes the
/// attribute list. A shape this does not recognise yields no fact and keeps today's
/// behaviour — the same lower-bound stance as [`collect_reshaped_containers`].
pub(super) fn reassigned_ref_params(data: &Data, d_nr: u32) -> HashSet<u16> {
    // @PLN249 B10 — a callee placed from its header answers as its body did.
    if let Some(ps) = super::placed_params(data, d_nr, super::FACT_REASSIGNS_REF) {
        return ps.into_iter().collect();
    }
    if let Some(got) = crate::use_analysis::span_reassigned(data, d_nr) {
        return got;
    }
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    let mut out: HashSet<u16> = HashSet::default();
    def_body.code.walk(&mut |v| {
        let Value::Set(slot, rhs) = v else { return };
        if matches!(rhs.unspan(), Value::Null)
            || link_set_repoints(data, &def_body.variables, *slot, rhs)
        {
            return;
        }
        if let Some(a) = def.attributes.get(usize::from(*slot))
            && matches!(a.typedef, Type::RefVar(_))
        {
            out.insert(*slot);
        }
    });
    crate::use_analysis::span_put_reassigned(data, d_nr, &out);
    out
}

/// [`ViewWalk::reassigned`]: each callee's answer, kept for one walk.
type Reassigned = std::cell::RefCell<HashMap<u32, HashSet<u16>>>;

/// [`reassigned_ref_params`] of `d` through the walk's memo.
fn reassigned_of(data: &Data, memo: &Reassigned, d: u32) -> HashSet<u16> {
    if let Some(got) = memo.borrow().get(&d) {
        return got.clone();
    }
    let got = reassigned_ref_params(data, d);
    memo.borrow_mut().insert(d, got.clone());
    got
}

/// @PLN130 F9 — every container variable `stmt` reshapes THROUGH A CALL: passed as a `&`
/// argument to a callee that removes from that parameter.
///
/// Deliberately separate from [`reshaped_containers`] rather than folded into it, because the
/// two answers feed different decisions and folding them was measured to break a cell. F2's
/// materialise is conservative — *any* reshape copies the view — so counting a callee's removal
/// there would silently COPY a plain view whose element never moves and whose write
/// legitimately lands, which is the regression the earlier attempt at this fix measured
/// (probe 38 cell C1). The REFUSAL wants the wider answer, because a rejected program is not
/// silently anything; the materialise wants the narrower one.
fn reshaped_via_call(stmt: &Value, data: &Data, removed: &RemovedParams) -> HashMap<u16, u32> {
    let mut out: HashMap<u16, u32> = HashMap::default();
    stmt.walk(&mut |v| {
        let Value::Call(d, args) = v else { return };
        let Some(params) = removed.get(d) else { return };
        for k in params {
            if let Some(Value::Var(c)) = args.get(usize::from(*k)).map(|a| peel_stack_ref(a, data))
            {
                out.insert(*c, *d);
            }
        }
    });
    out
}

/// Record `d` for `view`: a confirmed copy-rule event outranks every disturbance, recorded
/// before it or after, and [`ViewCause::Reshaped`] is kept over the other disturbances.
fn record_cause(map: &mut HashMap<u16, Disturbance>, view: u16, d: Disturbance) {
    let slot = map.entry(view).or_insert(d);
    let copy_rule = |c: ViewCause| matches!(c, ViewCause::Written | ViewCause::WrittenThrough);
    match (slot.provisional, d.provisional) {
        // `@FR-B-Copy` — a confirmed copy-rule event is judged of the NAME and reaches every
        // split of it (`Scopes::split_variable`), where a disturbance reaches only the split
        // that reads its container; kept, the disturbance would leave a later split over
        // another container a view its own write goes through.
        (_, 0) if copy_rule(d.cause) && !copy_rule(slot.cause) => *slot = d,
        // …and it is kept: a disturbance recorded after it (a removal, below) would report a
        // copy the bind already means.
        (0, _) if copy_rule(slot.cause) => {}
        // A loop-head record confirmed by the statement that disturbs (`Disturbance::provisional`).
        (p, 0) if p > 0 => *slot = d,
        // A confirmed record is never demoted, and an outer loop's record outlives an inner one's.
        (0, _) if d.provisional > 0 => {}
        (p, q) if p != q && p > 0 && q > p => {}
        (p, q) if p != q && p > 0 => *slot = d,
        _ if d.cause == ViewCause::Reshaped => *slot = d,
        _ => {}
    }
}

/// `LOFT_TRACE_COPY_VERDICT=1` — one `[copy-verdict]` line per bind the copy rule copies, saying
/// whether the copy can change what the program computes: the triage of a corpus migrating to
/// `@FR-B-Copy`, where only an `observed` site needs reading.
fn trace_copy_verdicts(
    code: &Value,
    function: &Function,
    data: &Data,
    out: &HashMap<u16, Disturbance>,
) {
    let d_nr = data.fn_def_nr(function);
    let fname = if d_nr == u32::MAX {
        function.name.clone()
    } else {
        data.def(d_nr).original_name().clone()
    };
    let mut rows: Vec<String> = out
        .iter()
        .filter(|(v, d)| {
            matches!(d.cause, ViewCause::Written | ViewCause::WrittenThrough)
                && !function.label(**v).starts_with('_')
        })
        .map(|(v, d)| {
            format!(
                "[copy-verdict] {fname} `{}` out of `{}` ({:?}): {}",
                crate::variables::author_spelling(function.name(*v)),
                function.name(d.container),
                d.cause,
                copy_bind_verdict(code, function, *v, d.container, d.cause)
            )
        })
        .collect();
    rows.sort();
    for r in rows {
        eprintln!("{r}");
    }
}

/// `@FR-B-Copy` — can the copy bind `view` takes out of `container` be told from the view it
/// replaced?  `unobserved` only where nothing can: the container is a local of this frame that
/// borrows nothing, and no node after the bind (or anywhere in a loop around it) names it, so the
/// write that went into the copy would have gone into a place nobody reads.  Everything else is
/// `observed:<why>`: a `Written` event (the binding is read after its source changed), a
/// parameter or a borrowing container (a caller reads the place), a later mention.  Conservative
/// by construction — a mention that only writes the container back still reads `observed` — so
/// an `unobserved` verdict is the claim to trust and an `observed` one is a site to read.
fn copy_bind_verdict(
    code: &Value,
    function: &Function,
    view: u16,
    container: u16,
    cause: ViewCause,
) -> &'static str {
    if cause == ViewCause::Written {
        return "observed:source-written";
    }
    if function.is_argument(container) {
        return "observed:parameter";
    }
    // @FR-O-Proxy asks oracle — a trace's verdict that drives no emission.
    if !function.tp(container).depend().is_empty() {
        return "observed:borrowed-container";
    }
    let mut nodes: Vec<&Value> = Vec::new();
    code.walk(&mut |n| nodes.push(n));
    let size = |n: &Value| {
        let mut k = 0usize;
        n.walk(&mut |_| k += 1);
        k
    };
    let Some(bind) = nodes
        .iter()
        .position(|n| matches!(n, Value::Set(v, _) if *v == view))
    else {
        return "observed:no-bind-found";
    };
    let bind_end = bind + size(nodes[bind]);
    // The first node of the outermost loop around the bind: a mention before the bind inside
    // it is read on the next turn.
    let mut from = bind;
    for (i, n) in nodes.iter().enumerate().take(bind) {
        if matches!(n, Value::Loop(_)) && i + size(n) > bind {
            from = from.min(i);
        }
    }
    let after = nodes
        .iter()
        .enumerate()
        .any(|(i, n)| (i >= bind_end || (i >= from && i < bind)) && n.names_var_here(container));
    if after {
        if from < bind {
            "observed:in-loop"
        } else {
            "observed:read-after"
        }
    } else {
        "unobserved"
    }
}

/// @PLN130 F2 + F8 — every VIEW binding that is live across a disturbance of its container.
///
/// This is @FR-B-View's materialise clause: a struct-typed projection aliases without `&`, and
/// where the container is DISTURBED (@FR-B-Disturb) while the view is still LIVE the binding
/// gives up the alias, takes its own copy at the bind, and the author is told.  Answering it
/// is this walk's whole job; the two users of the verdict — `scan_set`'s dep strip and the
/// interpreter's materialising emitters — act on it.
///
/// Two disturbances, one question. A RESHAPE (`v.remove(i)`, `e#remove`) renumbers the
/// positions inside the container's store, and a view is a `DbRef` pinned to one — so a view
/// live across it silently starts naming a different element (probes 03-07, 29: a pure READ
/// answered `44/444` where its element held `33/333`, and a write tore a live record). A
/// REASSIGNMENT of the container variable is the other:
///
/// A dep names a VARIABLE, not a store instance, so a view bound from `bx.v[0]` keeps
/// reading "wherever `bx` points" — and `bx = <other value>` re-points it. The view then
/// answers the REPLACEMENT's value (measured 22 where its element held 11, on both
/// backends), and on `--native` the displaced store is freed, so the read is a genuine
/// use-after-free into whatever now occupies the space (measured 703, a `Wide` field).
///
/// A vector local is immune and that is what hid this: a vector literal allocates through a
/// hidden `__vdb_N` owner, so `a = [...]` twice mints TWO stores and the first keeps its
/// identity. A struct local has no such indirection — `bx` IS the owner.
///
/// The question this answers is deliberately about the VIEW, not the container. *"Is the
/// container re-established anywhere in this function"* is a per-FUNCTION proxy for a
/// per-BINDING fact, and it is wrong in the direction that costs correctness elsewhere: an
/// unrolled `for pf in fields(p)` re-establishes `pf` once per field, and the `is`-pattern
/// subject bound from it dies inside its own arm long before the next one — yet the proxy
/// stripped that subject's deps, which put an `OpFreeRef` in a scope where the declaration
/// was not visible and stopped the program compiling under `--native`.
///
/// So a view is at risk only where a disturbance of its container can be reached WHILE THE
/// VIEW IS STILL LIVE. A disturbance sitting in a block the view's own block has already
/// closed cannot reach it, which is exactly the unrolled-iteration case above.
///
/// Four forms establish a store, matching the four emitters measured to break:
///
/// - `OpDatabase(v, …)` — a struct literal built into `v`'s own store;
/// - `Set(v, Var(src))` — the @C86 whole-value bind, which codegen lowers to
///   `OpDatabase` + `OpCopyRecord` into a fresh store (the `bx = other` swap);
/// - `Set(v, Call(f, …))` — a bind from a user function's return (`bx = mk(22)`);
/// - passing `v` as a `&` argument to a callee that reassigns that parameter wholesale
///   ([`reassigned_ref_params`]) — the callee frees the caller's store, so from the view's
///   point of view this is a reassignment that happens to be spelled as a call.
///
/// A container's FIRST establishment is never a risk: it necessarily runs before any view of
/// it can exist, so no separate "is this the definition" test is needed.
///
/// A vector-typed container can never be REASSIGNED into danger — it reaches its store
/// through a hidden `__vdb_N` owner, so re-pointing the local leaves the old store's identity
/// intact — and [`established_stores`] never reports one. It very much can be RESHAPED, which
/// is the F2 half.
///
/// **A disturbance alone is not enough: the view must still be USED afterwards.** Keying on
/// order alone is what F2 shipped (a flat per-function `reshaped_containers` set), and it
/// costs both halves of this plan's closure bar — a write that mainline lands is LOST, and the
/// advice says *"`v` is modified while `c` is in use"* of a `c` that is not in use (probe 39
/// cells L1, L5, L8, L10). So a disturbance only SHAKES the open views of that container;
/// a later read or write of a shaken view is what condemns it. A view whose last use precedes
/// the disturbance keeps its alias and writes through, which is the rustc rule.
///
/// A block frame ends the views the block OWNS, which is not the same as the views bound in
/// it. Re-binding an outer local inside a nested block gives a view that outlives the block,
/// and dropping it at the close is what let loft#1184 through — `a = w.inner` in a loop body,
/// `w = Outer{inner: a}` on the next turn, every heap field of `a` empty from the second
/// iteration on. So a view goes into the frame that owns its VARIABLE (the block it was first
/// bound in), and a LOOP is walked twice: the first pass could only shake views that already
/// existed, and the second supplies the use that condemns one the body itself bound. Two
/// passes reach the fixpoint, because the second binds exactly the views the first did.
///
/// Known lower bound: only a `Var` names a container, so a disturbance reached through some
/// other expression is not recognised — [`reshaped_containers`] and [`established_stores`] are
/// both lower bounds, and a missed case keeps today's behaviour rather than inventing a new
/// one.
///
/// `@FR-H-ShortRef` — a short-term view holds still only while its container takes no growth,
/// removal or reordering; across one, this is where the view gets its own copy.
/// `@FR-B-Copy`, @C181 — the locals something writes THROUGH, which the copy rule's walk asks
/// about: a plain bind holds the value AT THE BIND, so the walk answers the binds something
/// writes through, and the ones whose place another route writes.  A closure built here that
/// writes one of its captures writes through that local when it is called
/// (`use_analysis::closure_written_captures`); `LOFT_NO_CLOSURE_WRITE_THROUGH=1` leaves the
/// closure's writes out.  And the locals told from their place with nothing written
/// (`use_analysis::told_locals`).  `None` when the copy rule is switched off (`LOFT_NO_COPY_RULE=1`).
/// The materialise and the droppable refusal (`reshape_refusals`) both ask it, so the two see
/// one set.
pub(super) fn copy_rule_locals(
    code: &Value,
    function: &Function,
    data: &Data,
) -> Option<HashSet<u16>> {
    crate::keys::copy_rule().then(|| {
        let mut w = crate::use_analysis::written_through_locals(code, data);
        if !crate::keys::env_set("LOFT_NO_CLOSURE_WRITE_THROUGH") {
            w.extend(crate::use_analysis::closure_written_captures(code, data));
        }
        // A write through a view — a loop variable (`@FR-I-Item`), a link the lowering made
        // (`_vector_1 = f.bs`) — writes the place it names: `for b in f.bs { b.n = 1 }`
        // writes through `f`, which takes its copy (`@FR-B-View`).
        crate::use_analysis::links_reach_their_places(function, &mut w);
        identity_compared_locals(code, data, &mut w);
        w.extend(crate::use_analysis::told_locals(code, function, data));
        w.extend(kept_plain_captures(code, function, data));
        // `@FR-H-RefSet` — a local whose record a stored reference names is that record's name:
        // what is written or compared through the reference, now or later, is the local's own.
        w.extend((0..function.count()).filter(|&v| function.is_ref_home(v)));
        w
    })
}

/// `@FR-L-CapOwn` (loft#3007) — the locals a closure that may outlive its binds captured, and the
/// ones a captured link is a place in.  `c = o.i` holds a copy; kept as a view of `o`, the
/// closure would release `o`'s store for `c`, and so would the next closure over a place in `o`.
/// Not a value that owns a droppable: it cannot be copied, and there the closure captures `o`
/// itself (`Function::viewed_values`).  A place in a parameter's value is copied as well: the
/// closure may outlive the caller's record (loft#3016).
fn kept_plain_captures(code: &Value, function: &Function, data: &Data) -> HashSet<u16> {
    if !crate::keys::viewed_value_capture() {
        return HashSet::default();
    }
    let mut kept = crate::use_analysis::kept_captures(code, function, data);
    if !crate::keys::joined_view_capture_off() {
        super::joined_captures::joined_view_captures(code, function, data, &mut kept);
    }
    crate::use_analysis::links_reach_their_places(function, &mut kept);
    kept.retain(|&v| v < function.count() && !data.type_owns_droppable_anywhere(function.tp(v)));
    kept
}

/// `@FR-B-Copy` — is `Set(v, rhs)` a plain bind the copy rule covers?  An author's `=` of a
/// projection or a place return, or a temporary that stands for one (`Function::author_binds`).
/// Not a `&` link, a loop variable (`@FR-I-Item`), a match capture (`@FR-P-Cap-View`) or
/// anything else the lowering bound for itself.
pub(crate) fn plain_bind(f: &Function, v: u16, rhs: &Value) -> bool {
    (f.author_binds.contains(&v) || !f.label(v).starts_with('_') && !f.is_compiler_generated(v))
        && !matches!(f.tp(v).base(), Type::RefVar(_))
        && !is_place_link(f, v)
        && !f.is_amp_link(v)
        && !f.is_amp_container_link(v)
        && !f.text_payload_views.contains(&v)
        && !f.group_write_views.contains_key(&v)
        && !keyed_payload_view(f, v)
        && !f.was_loop_var(v)
        && !f.pattern_captures.contains(&v)
        && !matches!(rhs.unspan(), Value::Var(src) if f.is_loop_step_view(*src))
}

/// `@FR-B-Copy` — the locals an identity comparison reads (`&a == &b`, `OpEqRef`/`OpNeRef`):
/// two plain binds are two copies, so the answer is whether they are the SAME copy, and a bind
/// kept as a view of its place would answer for the place instead.  The comparison observes the
/// copy as a write through it would, so the bind takes it.  A test against null
/// (`a != null`, the sentinel on the other side) asks presence, which a view answers as the
/// copy does: it does not count.
fn identity_compared_locals(code: &Value, data: &Data, out: &mut HashSet<u16>) {
    let (eq, ne) = (data.def_nr("OpEqRef"), data.def_nr("OpNeRef"));
    let sentinel = data.def_nr("OpNullRefSentinel");
    let is_null = |x: &Value| match x.unspan() {
        Value::Null => true,
        Value::Call(d, a) => *d == sentinel && a.is_empty(),
        _ => false,
    };
    code.walk(&mut |n| {
        if let Value::Call(d, args) = n.unspan()
            && (*d == eq || *d == ne)
            && let [l, r] = &args[..]
            && !is_null(l)
            && !is_null(r)
        {
            for side in [l, r] {
                if let Value::Var(v) = side.unspan() {
                    out.insert(*v);
                }
            }
        }
    });
}

pub(super) fn collect_views_to_materialise(
    code: &Value,
    function: &Function,
    data: &Data,
    database: &crate::database::Stores,
    disturbed: Option<&DisturbedParams>,
) -> (HashMap<u16, Disturbance>, Vec<WriteBack>) {
    let copy_rule = copy_rule_locals(code, function, data);
    let (mut out, _, write_backs, spared) = ViewWalk::run_seeded(
        code,
        function,
        data,
        None,
        disturbed,
        Some(database),
        0,
        &[],
        copy_rule,
        true,
    );
    // The materialise walk is the one whose answer is emitted, so the census counts here and
    // not in the refusal's walks over the same body.
    for v in &spared {
        crate::rewrite_census::admitted("R-WriteBack", function.name(*v));
    }
    crate::rewrite_census::fired("R-WriteBack", spared.len());
    out.retain(|v, _| {
        !function.label(*v).starts_with("_plink")
            && !function.label(*v).starts_with("__vplace")
            && !function.label(*v).starts_with("__ref_")
    });
    if crate::env_once!(std::env::var_os("LOFT_TRACE_COPY_VERDICT").is_some()) {
        trace_copy_verdicts(code, function, data, &out);
    }
    if !out.is_empty() && crate::env_once!(std::env::var_os("LOFT_DEBUG_F8").is_some()) {
        let mut names: Vec<String> = out
            .iter()
            .map(|(v, d)| format!("{}({:?})", function.name(*v), d.cause))
            .collect();
        names.sort();
        eprintln!(
            "[f8] views live across a container disturbance: {}",
            names.join(" ")
        );
    }
    // The whole `Disturbance` is kept, not just its cause: it already carries the CONTAINER
    // that was disturbed, and the two report sites used to re-derive one from the right-hand
    // side instead.  That was a restatement — and once a binding can view more than one
    // container it is also a wrong answer, because the RHS names both and only one of them was
    // disturbed.  One home for the fact, named where it was observed.
    (out, write_backs)
}

/// `view-written-back` — a view written back into the place it views, after that place was
/// written while the view was open.  A view re-reads its place (`(B-View)`), and a write into
/// the place is not one of the events that end it (`(B-Disturb)`: an overwritten place stays),
/// so the write-back copies the place onto itself: `keep = st.lib; st.lib = X; st.lib = keep`
/// leaves `X` there, silently, on every backend.
pub(crate) struct WriteBack {
    pub(crate) view: u16,
    pub(crate) container: u16,
    /// The line of the write that changed the place since the view was bound.
    pub(crate) written_at: u32,
    /// The line of the write-back.
    pub(crate) line: u32,
}

/// The state of [`collect_views_to_materialise`]'s in-order walk.
pub(super) struct ViewWalk<'a> {
    /// `@C193` — set while [`Self::disturb_via_calls`] shakes the places of a callee that hands
    /// them to a function value it cannot see into; it words the refusal ([`Disturbance::opaque`]).
    call_opaque: bool,
    function: &'a Function,
    data: &'a Data,
    /// The member puts that only fill an absent member ([`absent_member_fills`]), found once
    /// over the whole body: the walk hands an `if`'s arm over without its guard.
    absent_fills: HashSet<*const Value>,
    /// Each callee's [`reassigned_ref_params`], asked once per walk: the walk meets one
    /// callee at many calls, and no body changes while it runs.
    reassigned: Reassigned,
    /// One frame per open block: the views the block OWNS, and the container each one views.
    /// A view dies when the block that owns its VARIABLE closes — which is where the variable
    /// was first bound, not necessarily where this binding was written (see `bound_at`).
    open: Vec<Vec<(u16, u16, u32)>>,
    /// The frame depth each variable was first BOUND at, which is the block that owns it.
    ///
    /// A view goes into the frame that owns its VARIABLE, not the block the binding statement
    /// happens to sit in — the two differ whenever an outer local is re-bound inside a nested
    /// block, and the variable then outlives that block. A hoisted `Set(v, Null)` declaration
    /// is skipped: it is emitted at function scope for every ref- and text-typed local, so
    /// counting it would put EVERY view at function scope and undo the frame model.
    bound_at: HashMap<u16, usize>,
    /// The literal key a view was bound at, when it was bound at one — `c = &h[30]` records
    /// `[30]`.  Absent means the key was computed (or the bind was not a keyed point lookup),
    /// which every reader must treat as *could be any key*: loft#1460's filter may only ever
    /// SPARE a view it can prove names a different record.
    view_keys: HashMap<u16, Vec<Value>>,
    /// How many ELEMENT reads each open view sits below its root variable — `d = w.a[0]` is 1,
    /// `d = vv[0][0]` 2, `x = o.inner` 0 ([`value_view_places_depth`], composed through the
    /// views [`Self::resolve_view_root`] follows).
    ///
    /// `(B-Disturb)` ends the places INSIDE the container it disturbs, and the place alone
    /// cannot say whether a view is inside: `vv[0]` and `vv[0][0]` both name `(vv, ANY_FIELD)`.
    /// A disturbance of a container at depth `k` ends the views deeper than `k` — a growth of
    /// `vv[0]` (k = 1) moves `vv[0][0]` and leaves `a = vv[0]`, which names the element slot,
    /// re-reading the repointed handle (`@FR-B-View-Depth`).  A REBUILT field (`w.a = [..]`) is
    /// the same question at k = 0: it ends the views into its elements and spares the view of
    /// the field itself.  A view with no entry is treated as the deepest.
    view_depth: HashMap<u16, u8>,
    /// The literal index of the element read nearest each open view's root, where it has one
    /// ([`crate::use_analysis::root_element_index`], composed through the views it follows).
    /// The one proof a disturbance of `vv[0]` does not reach `e = vv[1][0]` — both literal and
    /// different — read on the same terms as [`Self::view_keys`]: absent means *any element*.
    view_index: HashMap<u16, (u32, i32)>,
    /// The tuple each second name of one stands for ([`Self::note_tuple_name`]).
    tuple_names: HashMap<u16, u16>,
    /// The variables a bind of a variable declared outside the block read its place from,
    /// unresolved ([`Self::end_inner_stores`]).
    read_from: HashMap<u16, Vec<u16>>,
    /// [`Self::end_inner_stores`] shook a view since the loop being walked was entered.
    store_ended: bool,
    /// `@FR-B-Ref-Repoint` — the view being rebound by the statement [`Self::record_target`]
    /// reads, with the place it named before (`(container, field)`), its depth and its index.
    /// A step `lk = &lk.left` names a place inside what `lk` named, never inside `lk` itself;
    /// the rebind clears `lk`'s entry before the new place is resolved, so the resolution reads
    /// the old one here.  Resolved through the cleared entry instead, the link was a view of
    /// ITSELF, and a field write through it (`lk.left = leaf(k)`) ended it.
    stepped: Option<(u16, Vec<(u16, u32)>, u8, Option<(u32, i32)>)>,
    /// The bindings that name a whole CONTAINER rather than a position inside one, each with
    /// the place it names DIRECTLY — the `d = &cv.data` half of `(B-Ref-Alias)`'s
    /// in-versus-to distinction, read off the same walk that answers the place
    /// ([`crate::use_analysis::view_source_place_indexed`]).
    ///
    /// Growing or reshaping that container does not end the place such a binding names: both
    /// move the ELEMENTS, and this one names the field SLOT that holds them, which the growth
    /// repoints and the link re-reads.  Only `(B-Disturb)`'s fourth event does — reassigning
    /// the base leaves the slot itself with nothing to point at — so `shake_places_keyed`
    /// spares these for the other causes and never for that one (loft#1543).
    ///
    /// The DIRECT place is what is stored, not [`Self::resolve_view_root`]'s answer, and the
    /// sparing matches on it.  A binding whose own container is itself a view resolves to the
    /// OUTER container, and growing that one moves the record holding this binding's slot —
    /// which does end its place.  Keyed on the resolved root, such a binding would be spared
    /// from the one disturbance that genuinely reaches it.
    whole_container: HashMap<u16, (u16, u32)>,
    /// The links that name a whole LOCAL VARIABLE (`bv = &buf`, `hr = &h`;
    /// [`Self::inherit_linked_view`]).  Such a link reads the variable's slot, so even a
    /// reassignment of the variable — which writes a new value INTO that slot — leaves it
    /// valid, where a link to a field (`d = &cv.data`) loses its slot when `cv` is reassigned.
    /// The element views below it still end; only the link itself is spared.
    variable_links: HashSet<u16>,
    /// The views of a place inside an enum VARIANT's payload (`inner` of `match e { Wrap {
    /// inner } => … }`, [`Self::reads_variant_payload`]): [`Self::end_variant_views`] ends
    /// them at an overwrite of the enum, which keeps the views of an ordinary in-line field.
    variant_views: HashSet<u16>,
    /// `@FR-F-ParamHeap` — for each heap parameter, the other parameters that may name the same
    /// store ([`crate::data::store_sharing_params`]): a removal or growth through one ends the
    /// element views of the others, whatever name the write went through (`@FR-I-Write`).
    param_aliases: HashMap<u16, Vec<u16>>,
    /// `@FR-B-Copy` — what each name of `code` stands for ([`copy_events`]), read the first time
    /// a plain bind is open where something is written.
    names: std::cell::OnceCell<Names>,
    code: &'a Value,
    /// Views whose container has been disturbed since the bind, and by what. Being shaken is
    /// not yet a verdict — it becomes one at the next use.
    shaken: HashMap<u16, Disturbance>,
    /// The answer: views USED after their container was disturbed.
    out: HashMap<u16, Disturbance>,
    /// `Some` also counts a CALLEE's removal from a `&` parameter as a reshape (F9's refusal);
    /// `None` stays inside this frame (F2's materialise). See [`reshaped_via_call`] for why the
    /// two questions do not share an answer.
    cross_frame: Option<&'a RemovedParams>,
    /// @PLN164 C3 — the places each callee disturbs through its PARAMETERS, so `(B-Disturb)`
    /// reaches across the frame boundary the way `(B-Ref-Reshape)` says it does.  `None` keeps
    /// this frame's own answer, which is what the REFUSAL still reads: extending it would reject
    /// programs that compile today, a separable change, and refusing less is its safe direction.
    disturbed: Option<&'a DisturbedParams>,
    /// The store, where the caller has one.  Only the field-NUMBER to byte-OFFSET conversion
    /// needs it (`grown_containers`): a growth names its container by field number and a view
    /// carries a byte offset, so a walk without the store cannot see a growth of a container
    /// held in a FIELD at all.
    ///
    /// Both callers pass one.  Without it `grown_containers` leaves every field-qualified
    /// growth UNCOLLECTED, so `(B-Ref-Reshape)`'s answer would depend on where the container is
    /// STORED — `c = &b.v[0]; b.v += [x]` unrefused while the same growth of a plain local is
    /// refused, and a removal from that same field is.  A missed disturbance is the safe
    /// direction for a refusal, but it is not a reason to leave one class of disturbance
    /// invisible.  (`binding.md` D-bind-47)
    database: Option<&'a crate::database::Stores>,
    /// The source line of the statement being walked, tracked from the `Value::Line` markers
    /// a block interleaves with its operators — the only line information the IR carries.
    line: u32,
    /// The collection variable the CURRENT statement gave a whole new value — read by the
    /// growth that fills it, which is a replacement to the author (`Disturbance::replaced`).
    /// Cleared at every `Line` marker and at a bind of another variable the author named —
    /// the parser marks a new source line and the end of a spliced statement, not a second
    /// statement on one line.  One slot, not a set: a statement replaces one
    /// collection local, and the front end's allocation pin counts every walk.
    rebound: Option<u16>,
    /// The lowest frame a rebind has ended an open view in since the innermost loop began
    /// (`usize::MAX`: none).  A body that ends a view owned OUTSIDE the loop starts its next
    /// turn from a different state than its first, so the loop walks it again.
    ended_below: usize,
    /// The variables that are an open view on one path and not on another — an `if` arm
    /// rebound one by copy, or bound one as a view, and the other arm did not.  A view taken
    /// THROUGH such a variable names its root and the variable's own place too: on the path
    /// where the variable holds its own store, reassigning it releases what the view reads.
    maybe_own: HashSet<u16>,
    /// The nesting level of the loop being walked (0: none).
    loop_level: u8,
    /// Whether a view handed to a callee whose parameter is dead at the callee's own growth or
    /// removal has that disturbance deferred past the statement ([`Self::dead_handed_views`]).
    /// Off in the walk that judges a callee's parameter dead, so a recursive callee does not
    /// ask the question of itself again; it then keeps the read, the safe direction.
    judge_dead: bool,
    /// The disturbances deferred to the end of the statement being walked: a later read of the
    /// view is still a use across them, the argument read that handed it to the callee is not.
    deferred: Vec<(u16, Disturbance)>,
    /// `view-written-back` — each open view whose PLACE was written since it was bound, with
    /// the line of the first such write.  The view survives a write into its place (`(B-View)`:
    /// it re-reads what the place holds now), so writing it back there later restores nothing.
    written: HashMap<u16, u32>,
    /// The answer to that question: views written back into their own written place.
    write_backs: Vec<WriteBack>,
    /// Each compiler temp last bound to a plain variable (`__ref_3 = keep`), which a nullable
    /// field's write-back copies from — read so that copy names the view it came from.
    temp_names: HashMap<u16, u16>,
    /// The tagged-slot clears that open a VALUE write ([`value_write_clears`]), named by
    /// address: [`Self::walk_block`] sees each one's siblings, the statement walk does not.
    value_clears: HashSet<*const Value>,
    /// While a loop's whole body is shaken ahead of its walk, that loop's level; 0 otherwise
    /// (`Disturbance::provisional`).
    loop_edge: u8,
    /// Resolved targets and closure-capture variable bindings for fn-ref locals (`CallRef`),
    /// populated only when the function has a `Type::Function` slot so ordinary functions
    /// allocate nothing.
    fnref_targets: HashMap<u16, u32>,
    fnref_captures: HashMap<u16, Vec<(i32, u16)>>,
    /// `@FR-B-Copy`, `@FR-L-CapWrite` — the locals the closures built here write when they are
    /// called ([`crate::use_analysis::closure_written_captures`]): what a call that reaches one
    /// of them may write ([`Self::call_reaches_a_closure`]).
    closure_written: HashSet<u16>,
    /// `@FR-B-Copy` — the locals something writes THROUGH
    /// ([`crate::use_analysis::written_through_locals`]), present only when the walk answers
    /// the materialise question.  A plain bind among them takes its copy at the bind.
    copy_rule: Option<HashSet<u16>>,
    /// The open views made by a plain `=` bind ([`Self::is_plain_bind`]): the bindings the copy
    /// rule covers.  A loop variable, a capture, a link and a compiler temp are not among them.
    plain_binds: HashSet<u16>,
    /// `(R-WriteBack)` — the plain binds written through whose copy waits for their write-back
    /// (`write_back`), the ones whose write-back has been taken (each with its container), and
    /// the write-backs the statement being walked makes.
    pending_backs: HashMap<u16, PendingBack>,
    written_back: HashMap<u16, u16>,
    backs_here: HashSet<u16>,
    /// Above zero while [`Self::walk_leading_values`] walks the values a statement evaluates
    /// first: the write-back judges a statement whole, which that statement's own `leaf` then
    /// gives it.
    leading: u32,
    /// The tail projections a `Set` binds to its target (`write_back::note_tail_binds`), by
    /// node identity: the tree is not changed while it is walked.
    tail_binds: HashSet<*const Value>,
    /// `@FR-B-Ref-Write` — the slot temps a link is bound through (`_slot_n = OpGetField(…)`)
    /// written since that link last re-read them.  A link's re-read of a slot NOT in here is
    /// the relink after a whole write through it ([`Self::link_relink`]).
    slots_set: HashSet<u16>,
    /// @C190 — the removals proved to lie after a walk's current element.
    proven: super::index_proof::ProvenRemovals,
    /// @C191 — the re-aim mode ([`Self::link_reaims`]); `None` in every other walk.
    reaim: Option<super::link_reaim::Reaim>,
    /// `@FR-P-Cap-View` — set while the walk looks for the statements that end a capture
    /// ([`Self::capture_keeps`]).
    keeps: Option<super::capture_keep::CaptureKeeps>,
    /// What the calls write through closures, asked in the same walk.
    closures: Option<(
        &'a super::closure_reach::ClosureReach<'a>,
        crate::parser::par_input::Frame<'a>,
    )>,
    /// The captures `scopes::capture_keep` moved to a copy: no event reaches their bind.
    kept: HashSet<u16>,
    /// What belongs to a write through a capture (`capture_writes`).
    through: super::capture_writes::Beside,
}

/// A view and what ended it so far: where it is still open, and where it is not.
type ViewState = (u16, Option<Disturbance>, Option<Disturbance>);

/// A place a call disturbs in this frame: the place, where it sits, the callee, what it does, and
/// the call.
type CallHit = (
    ParamPlace,
    ContainerAt,
    Option<u32>,
    ParamDisturbance,
    *const Value,
);

/// A place a callee writes a null into: the place, where it sits, the callee, and its bytes.
type NulledPlace = (ParamPlace, ContainerAt, u32, Option<u32>);

/// One write [`ViewWalk::place_writes`] found: the place, its depth, its literal root index,
/// the bytes it covers, and whether it is a whole record copied in.
type PlaceWrite = ((u16, u32), u8, Option<(u32, i32)>, u32, bool);

/// Do the byte ranges `[a, a + an)` and `[b, b + bn)` of one record meet?  [`ANY_FIELD`] on
/// either side is the whole record, which meets everything.
fn overlaps(a: u32, an: u32, b: u32, bn: u32) -> bool {
    a == ANY_FIELD || b == ANY_FIELD || (a < b.saturating_add(bn) && b < a.saturating_add(an))
}

/// Does this `if` arm end by leaving the function — its last statement a `return`?
///
/// Only `return`: a `break` or `continue` carries the arm's state on to the loop's exit or its
/// back edge, where the views it disturbed are still read.
/// The element a collection of type `tp` moves when it is grown, shrunk or re-keyed — a
/// vector's element type, a keyed collection's record — or `None` for anything else (a record,
/// a text), whose writes [`ViewWalk::shake_places_keyed`] does not narrow.
fn collection_element(tp: &Type) -> Option<Type> {
    match tp.peel_link().base() {
        Type::Vector(e, _) => Some((**e).clone()),
        Type::Sorted(d, _, _)
        | Type::Index(d, _, _)
        | Type::Hash(d, _, _)
        | Type::Radix(d, _, _)
        | Type::Trie(d, _, _) => Some(Type::Reference(*d, crate::data::Deps::none())),
        _ => None,
    }
}

fn arm_returns(branch: &Value) -> bool {
    let ops = match branch {
        Value::Block(b) => &b.operators,
        Value::Insert(ops) => ops,
        other => return matches!(other.unspan(), Value::Return(_)),
    };
    ops.iter()
        .rev()
        .find(|o| !matches!(o.unspan(), Value::Line(_)))
        .is_some_and(|o| matches!(o.unspan(), Value::Return(_)))
}

/// The bytes a collection or a child record takes in the record that holds it.
const COLLECTION_SLOT: u32 = 4;

impl ViewWalk<'_> {
    /// Walk `code` in source order and answer which views were used after their container was
    /// disturbed.
    ///
    /// `start_line` seeds the line tracking with the definition's own: a block emits a
    /// `Value::Line` marker only where the line CHANGES, so a body whose first statement is on
    /// the signature's line carries no marker at all and would otherwise report line 0.
    ///
    /// `seeds` are open from the start: each `(view, container, field)` a
    /// variable that already views a place inside `container` when the body begins — a
    /// callee's element PARAMETER whose caller handed it an element of another parameter
    /// (`@FR-B-Ref-Reshape`: a plain parameter aliases the caller's element as a `&` one
    /// does).  Answers the views used after a disturbance, the seeds a disturbance reached at
    /// all, used or not, and the write-backs the walk saw.
    #[expect(
        clippy::too_many_arguments,
        reason = "run's arguments plus the seeds and the copy rule"
    )]
    pub(super) fn run_seeded<'a>(
        code: &Value,
        function: &'a Function,
        data: &'a Data,
        cross_frame: Option<&'a RemovedParams>,
        disturbed: Option<&'a DisturbedParams>,
        database: Option<&'a crate::database::Stores>,
        start_line: u32,
        seeds: &[(u16, u16, u32)],
        copy_rule: Option<HashSet<u16>>,
        judge_dead: bool,
    ) -> (
        HashMap<u16, Disturbance>,
        HashSet<u16>,
        Vec<WriteBack>,
        Vec<u16>,
    ) {
        let mut walk = Self::start(
            code,
            function,
            data,
            cross_frame,
            disturbed,
            database,
            start_line,
            seeds,
            copy_rule,
            judge_dead,
        );
        walk.walk_block(std::slice::from_ref(code));
        walk.end_backs();
        let reached = seeds
            .iter()
            .map(|(v, _, _)| *v)
            .filter(|v| walk.shaken.contains_key(v) || walk.out.contains_key(v))
            .collect();
        // `@FR-R-WriteBack` — the binds written back whose copy nothing condemned: spared.
        let mut spared: Vec<u16> = walk
            .written_back
            .keys()
            .copied()
            .filter(|v| !walk.out.contains_key(v))
            .collect();
        spared.sort_unstable();
        (walk.out, reached, walk.write_backs, spared)
    }

    /// The walk's state before its first statement (see [`Self::run_seeded`]).
    #[expect(
        clippy::too_many_arguments,
        reason = "run's arguments plus the seeds and the copy rule"
    )]
    fn start<'a>(
        code: &'a Value,
        function: &'a Function,
        data: &'a Data,
        cross_frame: Option<&'a RemovedParams>,
        disturbed: Option<&'a DisturbedParams>,
        database: Option<&'a crate::database::Stores>,
        start_line: u32,
        seeds: &[(u16, u16, u32)],
        copy_rule: Option<HashSet<u16>>,
        judge_dead: bool,
    ) -> ViewWalk<'a> {
        // A closure built straight into a field or an argument has no variable of its own.
        let has_fnref = (0..function.count())
            .any(|v| matches!(function.tp(v).base(), Type::Function(..)))
            || code.any_node(&mut |n| matches!(n, Value::FnRef(..)));
        let closure_written = if has_fnref
            && !crate::env_once!(std::env::var_os("LOFT_NO_CLOSURE_CALL_WRITES").is_some())
        {
            crate::use_analysis::closure_written_captures(code, data)
        } else {
            HashSet::default()
        };
        let (fnref_targets, fnref_captures) = if has_fnref {
            (
                super::phase::collect_fnref_targets(code, function),
                super::phase::collect_fnref_captures(code, function, data),
            )
        } else {
            (HashMap::default(), HashMap::default())
        };
        let param_aliases = copy_events::param_aliases(function, data);
        ViewWalk {
            judge_dead,
            through: super::capture_writes::beside_writes(code, function, data),
            deferred: Vec::new(),
            call_opaque: false,
            function,
            data,
            absent_fills: absent_member_fills(code, data),
            reassigned: Reassigned::default(),
            open: vec![seeds.to_vec()],
            bound_at: seeds.iter().map(|(v, _, _)| (*v, 0)).collect(),
            view_keys: HashMap::default(),
            view_depth: seeds.iter().map(|(v, _, _)| (*v, 1)).collect(),
            tuple_names: HashMap::default(),
            read_from: HashMap::default(),
            store_ended: false,
            view_index: HashMap::default(),
            stepped: None,
            whole_container: HashMap::default(),
            variable_links: HashSet::default(),
            variant_views: HashSet::default(),
            param_aliases,
            names: std::cell::OnceCell::new(),
            code,
            shaken: HashMap::default(),
            out: HashMap::default(),
            cross_frame,
            disturbed,
            database,
            line: start_line,
            rebound: None,
            ended_below: usize::MAX,
            maybe_own: HashSet::default(),
            loop_level: 0,
            loop_edge: 0,
            written: HashMap::default(),
            write_backs: Vec::new(),
            temp_names: HashMap::default(),
            value_clears: HashSet::default(),
            fnref_targets,
            fnref_captures,
            closure_written,
            copy_rule,
            plain_binds: HashSet::default(),
            pending_backs: HashMap::default(),
            written_back: HashMap::default(),
            backs_here: HashSet::default(),
            leading: 0,
            tail_binds: HashSet::default(),
            slots_set: HashSet::default(),
            proven: super::index_proof::ProvenRemovals::of(code, data),
            reaim: None,
            keeps: None,
            closures: None,
            kept: super::capture_keep::kept(code, function),
        }
    }

    /// `@FR-P-Cap-View` — the statements that end a capture read after them, each with the
    /// capture (`scopes::capture_keep`).
    pub(super) fn capture_keeps(
        data: &Data,
        d: u32,
        (removed, disturbed, closures): (
            &RemovedParams,
            Option<&DisturbedParams>,
            Option<&super::closure_reach::ClosureReach>,
        ),
        database: &crate::database::Stores,
    ) -> super::capture_keep::CaptureKeeps {
        let def_body = data.body(d);
        let code = &def_body.code;
        let mut walk = Self::start(
            code,
            &def_body.variables,
            data,
            Some(removed),
            disturbed,
            Some(database),
            data.def(d).position.line,
            &[],
            None,
            true,
        );
        walk.keeps = Some(super::capture_keep::CaptureKeeps::default());
        walk.closures = closures.map(|c| (c, crate::parser::par_input::Frame::of(data, d)));
        walk.walk_block(std::slice::from_ref(code));
        walk.keeps.unwrap_or_default()
    }

    /// `@FR-P-Cap-View` — the new values `stmt` writes itself: a record copied in whole, a slot
    /// that may be null given a value or null, a collection built again, a text (but not by the
    /// write back of a `text` capture).
    fn end_replaced_captures(&mut self, stmt: &Value) {
        let (true, Some(db)) = (self.keeps.is_some(), self.database) else {
            return;
        };
        let data = self.data;
        let mut writes: Vec<(&Value, Option<u32>, u8)> = Vec::new();
        let texts = !self.function.text_payload_views.is_empty();
        let mut written_back: Vec<*const Value> = Vec::new();
        stmt.walk(&mut |v| {
            if let Value::Block(b) = v
                && b.name == "text_mirror"
            {
                written_back.extend(b.operators.iter().map(std::ptr::from_ref));
            }
            let Value::Call(d, args) = v else { return };
            let row = |a: &Value| match a.unspan() {
                Value::Int(raw) => u16::try_from(*raw).ok(),
                _ => None,
            };
            match (data.def(*d).name(), &args[..]) {
                ("OpCopyRecord", [_, dst, tp]) => {
                    if let Some(raw) = row(tp)
                        && raw & crate::keys::COPY_FRESH_DEST == 0
                    {
                        let size = db.size(raw & crate::keys::COPY_TP_MASK);
                        writes.push((dst, Some(u32::from(size)), 0));
                    }
                }
                ("OpClearKeyed", [slot, tp]) => {
                    if let Some(kt) = row(tp) {
                        let size =
                            u32::from(db.size(kt & crate::keys::COPY_TP_MASK)).max(COLLECTION_SLOT);
                        writes.push((slot, Some(size), 0));
                    }
                }
                ("OpClear", [slot, tp]) => {
                    if let Some(row) = row(tp) {
                        writes.push((slot, Some(u32::from(db.size(row))), 0));
                    }
                }
                ("OpSetText" | "OpSetTextReplace", [..])
                    if texts && !written_back.contains(&std::ptr::from_ref(v)) =>
                {
                    writes.push((v, Some(COLLECTION_SLOT), 0));
                }
                ("OpClearVector", [slot, ..]) => writes.push((slot, Some(COLLECTION_SLOT), 0)),
                ("OpChildRecInPlace" | "OpSetChildRec", [field, ..]) => {
                    writes.push((field, None, 1));
                }
                _ => {}
            }
        });
        for (dst, size, below) in writes {
            // A text's write names the record and the offset in it.
            let (holder, off) = match dst {
                Value::Call(d, args)
                    if matches!(data.def(*d).name(), "OpSetText" | "OpSetTextReplace") =>
                {
                    (&args[0], args.get(1))
                }
                _ => (dst, None),
            };
            if let Some(((var, field), depth)) = named_place_depth(holder, data) {
                let place = (var, off.map_or(field, |off| text_field(field, depth, off)));
                let index = crate::use_analysis::root_element_index(data, holder);
                let inner = if below == 0 {
                    self.inner_offset(dst)
                } else {
                    Some(0)
                };
                let at = ContainerAt::at(depth.saturating_add(below), index);
                self.end_covered_captures(place, size, at, inner, None);
            }
        }
    }

    /// Where the place `e` names lies in the record its last element read answers, in bytes:
    /// the offsets of the fields read after it.  `None` where the walk cannot say.
    fn inner_offset(&self, e: &Value) -> Option<u32> {
        match e.unspan() {
            Value::Var(v) => match self.keeps.as_ref()?.inner.get(v) {
                Some(at) => *at,
                None => Some(0),
            },
            Value::Call(d, args) => {
                if !matches!(
                    self.data.def(*d).name(),
                    "OpGetField" | "OpGetText" | "OpSetText" | "OpSetTextReplace"
                ) {
                    return Some(0);
                }
                let [base, off, ..] = &args[..] else {
                    return None;
                };
                let Value::Int(off) = off.unspan() else {
                    return None;
                };
                Some(self.inner_offset(base)? + u32::try_from(*off).ok()?)
            }
            Value::Block(b) => self.inner_offset(b.operators.last()?),
            Value::Insert(ops) => self.inner_offset(ops.last()?),
            // A slot that may be null: its payload, or null.
            Value::If(_, t, _) => self.inner_offset(t),
            _ => None,
        }
    }

    /// `@FR-P-Cap-View` — a new value written at `place` (`span` bytes) ends the captures OF the
    /// places it covers, where a view that is no capture reads the new value (`@FR-B-Disturb`).
    /// `inner` is [`Self::inner_offset`] of the place.  A capture the write was made through
    /// (`p += V { … }`) stays: such a write reaches the subject, and the capture answers it.
    fn end_covered_captures(
        &mut self,
        place: (u16, u32),
        span: Option<u32>,
        at: ContainerAt,
        inner: Option<u32>,
        via: Option<u32>,
    ) {
        if self.keeps.is_none() {
            return;
        }
        let through = self.written_through(place.0);
        self.end_captures_at(place, span, (at.depth, at.index), inner, via, &through);
        if let Some((root, depth)) = self.through_views(place, at.depth) {
            self.end_captures_at(root, span, (depth, None), inner, via, &through);
        }
        for linked in self.through_whole_links(&HashSet::from_iter([place])) {
            self.end_captures_at(linked, span, (at.depth, at.index), inner, via, &through);
        }
    }

    /// `v` and the open views it reads its place through, outermost last.
    fn written_through(&self, v: u16) -> Vec<u16> {
        let mut out = vec![v];
        let mut next = 0;
        while let Some(&at) = out.get(next) {
            for &(view, container, _) in self.open.iter().flatten() {
                if view == at && !out.contains(&container) {
                    out.push(container);
                }
            }
            next += 1;
        }
        out
    }

    fn end_captures_at(
        &mut self,
        (var, lo): (u16, u32),
        span: Option<u32>,
        (depth, index): (u8, Option<(u32, i32)>),
        inner: Option<u32>,
        via: Option<u32>,
        through: &[u16],
    ) {
        // One read into a collection the variable itself is, the place's field is the element's
        // own (`v[0].k`), which `inner` says; a collection in a record is told by that field.
        let held = self.function.tp(var).peel_link().base();
        let in_element = depth == 1
            && (matches!(held, Type::Vector(..)) || crate::parser::vectors::is_keyed(held));
        let within = |at: u32, size: u32, lo: u32| {
            span.is_none_or(|s| at >= lo && at.saturating_add(size) <= lo.saturating_add(s))
        };
        let hit: Vec<u16> = self
            .open
            .iter()
            .flatten()
            .filter(|&&(v, c, f)| {
                if c != var
                    || through.contains(&v)
                    || !super::capture_keep::ends_with_its_place(self.function, v)
                    || self.view_depth.get(&v).copied().unwrap_or(0) != depth
                    || matches!((self.view_index.get(&v), index), (Some(a), Some(b)) if a.0 == b.0 && a.1 != b.1)
                {
                    return false;
                }
                let size = self.capture_size(v);
                // A collection's slot holds no record in line.
                if span == Some(COLLECTION_SLOT) && self.function.tp(v).base().heap_def_nr().is_some()
                {
                    return false;
                }
                if lo == ANY_FIELD {
                    return true;
                }
                if depth == 0 {
                    return f != ANY_FIELD && within(f, size, lo);
                }
                // Past an element read the place is the collection's; what tells two fields of
                // one element apart is where each lies in it.
                let own = self
                    .keeps
                    .as_ref()
                    .and_then(|k| k.inner.get(&v).copied().flatten());
                match (own, inner) {
                    (Some(own), Some(inner)) => {
                        (f == lo || f == ANY_FIELD || in_element) && within(own, size, inner)
                    }
                    _ => (f == lo || f == ANY_FIELD) && span.is_none_or(|s| size <= s),
                }
            })
            .map(|&(v, _, _)| v)
            .collect();
        for v in hit {
            let mut d = self.copy_disturbance(ViewCause::Overwritten, var);
            d.via = via;
            d.covers = true;
            record_cause(&mut self.shaken, v, d);
        }
    }

    /// The bytes the place of capture `v` covers in the record that holds it.
    fn capture_size(&self, v: u16) -> u32 {
        if self.function.tp(v).base().heap_def_nr().is_some() {
            self.view_size(v)
        } else {
            COLLECTION_SLOT
        }
    }

    /// @C191 — the growths in `code`'s own frame a `&` element link can be bound again after:
    /// each statement, the link, and the projection that binds it (`scopes::link_reaim`).
    /// The walk runs as the refusal's does, with one difference: an inline growth in source
    /// order that would end a qualifying link leaves it open and is remembered; a later use of
    /// the link makes it a re-bind to write.
    pub(super) fn link_reaims(
        code: &Value,
        function: &Function,
        data: &Data,
        removed: &RemovedParams,
        disturbed: Option<&DisturbedParams>,
        database: &crate::database::Stores,
        start_line: u32,
    ) -> (
        Vec<super::link_reaim::Rebind>,
        Vec<super::link_reaim::RemovalFollow>,
    ) {
        let mut walk = Self::start(
            code,
            function,
            data,
            Some(removed),
            disturbed,
            Some(database),
            start_line,
            &[],
            None,
            true,
        );
        walk.reaim = Some(super::link_reaim::Reaim::of(code, data));
        walk.walk_block(std::slice::from_ref(code));
        walk.reaim
            .map(|r| (r.confirmed, r.removals))
            .unwrap_or_default()
    }

    fn walk_block(&mut self, stmts: &[Value]) {
        self.value_clears
            .extend(value_write_clears(stmts, self.data));
        for stmt in stmts {
            if let Value::Line(n) = stmt.unspan() {
                self.line = *n;
                self.rebound = None;
            }
            let outer = self.enter_statement(stmt);
            self.walk_stmt(stmt);
            self.leave_statement(outer);
        }
    }

    /// The statement a capture's copy is written in front of, while the walk is at `stmt`.
    fn enter_statement(&mut self, stmt: &Value) -> *const Value {
        self.keeps.as_mut().map_or(std::ptr::null(), |k| {
            std::mem::replace(&mut k.at, std::ptr::from_ref(stmt))
        })
    }

    fn leave_statement(&mut self, outer: *const Value) {
        if let Some(k) = self.keeps.as_mut() {
            k.at = outer;
        }
    }

    /// A `loop`: its body walked from the state at entry and again from the state its back
    /// edge carries, when the two can differ.
    fn walk_loop(&mut self, stmt: &Value, b: &crate::data::Block) {
        // A loop body runs again, so a disturbance ANYWHERE inside it precedes every
        // use inside it on the next iteration. Shaking before the body is walked is
        // what makes a view held from OUTSIDE the loop and used at the top of the
        // body come out live across a removal at the bottom of it.
        let floor = self.open.len();
        let entry = self.path_state();
        let outer_ended = std::mem::replace(&mut self.ended_below, usize::MAX);
        let outer_store = std::mem::take(&mut self.store_ended);
        self.loop_level = self.loop_level.saturating_add(1);
        let level = self.loop_level;
        let reaim_entry = self
            .reaim
            .as_mut()
            .map(|r| r.enter_loop(stmt, self.data, self.function));
        let left = self.disturb_loop_edge(stmt, level);
        if let (Some(r), Some(entry)) = (self.reaim.as_mut(), reaim_entry.as_ref()) {
            r.start_pass(entry);
        }
        self.scoped(&b.operators);
        // The BACK EDGE. The shake above could only reach views that already existed;
        // a view the body itself binds is disturbed by the same statements one turn
        // later, and nothing had seen it yet. So shake again and re-walk — the second
        // pass is what supplies the USE that condemns it (loft#1184).  The body walks
        // again, too, when its first turn ENDED a view owned outside the loop: `prog`
        // viewed `ps` on the way in and holds its own copy from the second turn on, so
        // `o = prog.ops[0]` names `ps` the first time and `prog` every time after —
        // and only the second naming is shaken when `prog` is reassigned.  One extra
        // pass reaches the fixpoint: it starts from the state the back edge carries,
        // and a third would start from the same one.
        let before: HashSet<u16> = self.shaken.keys().copied().collect();
        self.disturb_loop_edge(stmt, level);
        // A view whose store ended with a block of the body is confirmed by a use at the top of
        // the next turn, too ([`Self::end_inner_stores`]).
        // @C191 — a growth the first pass followed is confirmed by a use at the top of the
        // next turn, which only the second pass reaches.
        let followed = self.reaim.as_ref().is_some_and(|r| !r.pending.is_empty())
            || left.iter().any(|v| self.shaken.contains_key(v));
        if self.shaken.keys().any(|v| !before.contains(v))
            || self.ended_below < floor
            || followed
            || self.store_ended
            || self.keeps.as_ref().is_some_and(|k| !k.ended.is_empty())
        {
            if let (Some(r), Some(entry)) = (self.reaim.as_mut(), reaim_entry.as_ref()) {
                r.start_pass(entry);
            }
            self.scoped(&b.operators);
        }
        if let (Some(r), Some(entry)) = (self.reaim.as_mut(), reaim_entry) {
            r.leave_loop(entry);
        }
        // The EXIT leaves from the head without passing through the body, so what the head
        // shake stood for has not happened on it: a record no path confirmed ends here.  Read
        // after the loop, it copied a view bound AFTER the body's disturbance on one path and
        // never disturbed on the other (`t = x.tp` behind `x = …` in one `match` arm).
        self.shaken.retain(|_, d| d.provisional != level);
        self.loop_level -= 1;
        self.ended_below = outer_ended.min(self.ended_below);
        self.store_ended |= outer_store;
        // `@FR-B-View`, `@FR-B-Disturb` — the exit is also reached with the body run NO times,
        // so a view the body rebinds is still the entry's view on that path: the state after
        // the loop is the JOIN of the entry and the body's end, as an `if`'s is of its arms.
        // Left at the body's end, `c = h.v[0]; while k > 0 { c = f(c) } h.v[0] = x; c` read
        // `x` on the path that skipped the body (`LOFT_NO_SKIPPED_PATH_JOIN=1`).
        if !skipped_path_join_off() {
            self.join_path(entry);
        }
    }

    /// The per-path part of the walk's state, which a branch or a loop's skipped body leaves
    /// as another path joins it ([`Self::join_path`]).
    fn path_state(&self) -> PathState {
        PathState {
            open: self.open.clone(),
            shaken: self.shaken.clone(),
            view_keys: self.view_keys.clone(),
            view_depth: self.view_depth.clone(),
            view_index: self.view_index.clone(),
            maybe_own: self.maybe_own.clone(),
            written: self.written.clone(),
            plain_binds: self.plain_binds.clone(),
            read_from: self.read_from.clone(),
            ended: self.ended_captures(),
        }
    }

    /// The ends of the captures on this path ([`super::capture_keep::CaptureKeeps`]).
    fn ended_captures(&self) -> HashMap<u16, super::capture_keep::Ended> {
        self.keeps
            .as_ref()
            .map(|k| k.ended.clone())
            .unwrap_or_default()
    }

    /// Join `other`, the state another path reaches the same point with, into the walk's: a
    /// view open, shaken, written or a plain bind on EITHER path is so after the join, a view
    /// open on one path only may hold its own store ([`Self::maybe_own`]), a depth keeps the
    /// deeper reading, and a literal key or index survives only where both paths agree — the
    /// same merge [`Self::walk_if`] makes of its two arms.  Every rule here keeps more views
    /// open or shaken, never fewer: over-joining can only add a copy, never lose one.
    fn join_path(&mut self, other: PathState) {
        let here: HashSet<u16> = self.open.iter().flatten().map(|(v, _, _)| *v).collect();
        let there: HashSet<u16> = other.open.iter().flatten().map(|(v, _, _)| *v).collect();
        self.maybe_own.extend(here.symmetric_difference(&there));
        for (frame, extra) in self.open.iter_mut().zip(other.open) {
            for item in extra {
                if !frame.contains(&item) {
                    frame.push(item);
                }
            }
        }
        for (v, d) in other.shaken {
            let slot = self.shaken.entry(v).or_insert(d);
            if slot.provisional > 0 && d.provisional == 0 {
                *slot = d;
            }
        }
        for (v, d) in other.view_depth {
            let e = self.view_depth.entry(v).or_insert(d);
            *e = (*e).max(d);
        }
        self.view_index
            .retain(|v, i| other.view_index.get(v) == Some(i));
        self.view_keys
            .retain(|v, k| other.view_keys.get(v) == Some(k));
        self.maybe_own.extend(other.maybe_own);
        for (v, line) in other.written {
            self.written.entry(v).or_insert(line);
        }
        self.plain_binds.extend(other.plain_binds);
        join_read_from(&mut self.read_from, other.read_from);
        if let Some(k) = self.keeps.as_mut() {
            k.join(other.ended);
        }
    }

    /// A loop's whole body shaken at once, ahead of its walk: what it records is provisional,
    /// to be replaced by the disturbing statement's own record when the walk reaches it.
    /// The loop's whole-body shake.  @C191 — a `&` link whose container the body only grows,
    /// in its own statements, is left to the body's walk, and returned: the body shakes it at
    /// the growth, a re-bind after the growth opens it again, and the second pass — run
    /// whenever such a link is still shaken at the end of the first — carries a growth no
    /// re-bind follows to the next turn's uses, as the whole-body shake did.
    fn disturb_loop_edge(&mut self, stmt: &Value, level: u8) -> Vec<u16> {
        let outer = std::mem::replace(&mut self.loop_edge, level);
        let links: Vec<(u16, Option<Disturbance>, Option<Disturbance>)> = self
            .open
            .iter()
            .flatten()
            .map(|(v, _, _)| *v)
            .filter(|v| {
                super::link_reaim::enabled()
                    && super::link_reaim::followable_link(self.function, *v)
            })
            .map(|v| (v, self.shaken.get(&v).copied(), self.out.get(&v).copied()))
            .collect();
        self.disturb(stmt);
        let mut left = Vec::new();
        for (view, shaken, out) in links {
            let now = self.shaken.get(&view).copied();
            // A growth, or a removal or an insert by position (`Reshaped`), the body's walk
            // follows at its statement where it can, and shakes there where it cannot.
            if now == shaken
                || !now.is_some_and(|d| {
                    matches!(d.cause, ViewCause::Grown | ViewCause::Reshaped) && d.via.is_none()
                })
            {
                continue;
            }
            left.push(view);
            match shaken {
                Some(d) => self.shaken.insert(view, d),
                None => self.shaken.remove(&view),
            };
            match out {
                Some(d) => self.out.insert(view, d),
                None => self.out.remove(&view),
            };
        }
        self.loop_edge = outer;
        left
    }

    /// Descend in SOURCE ORDER, because the whole point is which came first.
    ///
    /// Only the block forms listed here are descended into; anything else — a `match`, say —
    /// is handled whole by [`Self::leaf`], which both shakes and reads uses over the entire
    /// statement. That is deliberately coarse in both directions for a form we cannot order
    /// internally, and it is the safety net that keeps an unrecognised construct from hiding
    /// a removal.
    fn walk_stmt(&mut self, stmt: &Value) {
        match stmt.unspan() {
            // `Insert` is spliced into the enclosing block rather than forming its own, so
            // its statements are siblings and a view bound there stays live here.
            Value::Insert(ops) => self.walk_block(ops),
            // The write back of a `text` capture reads the capture; what it writes is the
            // capture's own value, which ends nothing (`capture_keep`).
            Value::Block(b) if self.keeps.is_some() && b.name == "text_mirror" => {
                self.note_uses(stmt, &HashMap::default());
            }
            Value::Block(b) => self.scoped(&b.operators),
            Value::Loop(b) => self.walk_loop(stmt, b),
            Value::If(cond, t, e) => self.walk_if(cond, t, e),
            // A `Set` whose VALUE carries statements — a value `if` or `match`, a block —
            // runs them BEFORE the target is written, so they are walked in that order and
            // the target is recorded after.  Read whole by `leaf` instead, a view bound
            // inside one arm and the reassignment of its container in the SAME arm were
            // never separated in time: `got = match sh { Holder{inner} => { sh = Empty{…};
            // inner.a }, … }` was shaken and used in one indivisible step, so nothing
            // materialised and nothing was said, on both backends (loft#1394).  `leaf`'s own
            // doc calls that coarseness deliberate in both directions, and it is — for a
            // form whose internal order is unknown.  A `Set`'s is not: the value first, the
            // target after.
            Value::Set(target, rhs) if carries_statements(rhs) => {
                if let Some(r) = self.reaim.as_mut() {
                    r.at_statement(stmt);
                }
                self.note_binding_depth(stmt);
                // A `match` payload binding (`_mv_<field>_N`) bound in an arm of this value
                // belongs to the block that holds the statement, not to the arm: a value read
                // through it leaves the arm (`bl = match code { V { block } => block[0], … }`),
                // so its view must still be open when `bl` is recorded, or `bl` names no root
                // and a reassignment of `code` leaves it reading the freed store
                // (`LOFT_NO_PAYLOAD_VIEW_FRAME=1`).
                if !crate::env_once!(std::env::var_os("LOFT_NO_PAYLOAD_VIEW_FRAME").is_some()) {
                    let depth = self.open.len();
                    let mut payloads = Vec::new();
                    rhs.walk(&mut |n| {
                        if let Value::Set(p, _) = n
                            && self.function.label(*p).starts_with("_mv_")
                        {
                            payloads.push(*p);
                        }
                    });
                    for p in payloads {
                        self.bound_at.entry(p).or_insert(depth);
                    }
                }
                self.note_tail_binds(*target, rhs);
                self.walk_stmt(rhs);
                let before = self.captures_before();
                self.step_backs(&Value::Set(*target, Box::new(Value::Null)));
                // The TARGET's own establishment comes after its value, because that is when
                // the slot is written — and it is read off the whole statement, since a
                // struct-enum literal's mint names a work-ref and only the `Set` says which
                // variable took it (`established_stores`).  Skipping it here left an enum
                // subject reassigned inside a branch arm disturbing nothing at all.
                self.disturb(stmt);
                self.captures_shaken(before);
                self.record_target(stmt);
                self.reaim_after(stmt);
            }
            // Any other statement evaluates its operands first, in their order, and a value
            // among them that carries statements — a value `if` or `match`, a block — runs
            // them then.  Read whole by `leaf`, a projection bound inside one (`bl =
            // block[0]!` in an arm) was never opened, so a write through it (`bl.ops = …`)
            // took no copy and landed in the caller's record (`@FR-B-Copy`): a match handed
            // to a call (`keep(match n { … })`), copied into a function's return buffer
            // (`OpCopyRecord(match …, __retbuf, …)`), appended (`v += [match …]`) or returned
            // (`return match …`, where an arm handing a payload view to a callee that replaces
            // its holder passed it uncopied, and the callee's walk followed the replacement:
            // `@FR-B-Disturb`, `@FR-I-Replace`).  Such a value is walked first, for the binds
            // it makes, wherever nothing with an effect is evaluated before it
            // ([`Self::walk_leading_values`]); the statement is then one step as written, so
            // what it hands a callee and what it reads by another route are judged as before.
            // `LOFT_NO_LEADING_VALUE_WALK=1` reads it whole again.
            other
                if !crate::env_once!(std::env::var_os("LOFT_NO_LEADING_VALUE_WALK").is_some())
                    && other.any_node(&mut |n| carries_statements(n)) =>
            {
                self.walk_leading_values(other);
                self.leaf(other);
            }
            other => self.leaf(other),
        }
    }

    /// Walk the statement-carrying values `v` evaluates before anything with an effect, in
    /// evaluation order (a call's arguments left to right, then the call).  Answers whether
    /// evaluating `v` has no effect besides those values' own statements, so a value after it
    /// may still be walked first: a later value walked ahead of an effect would be read before
    /// a disturbance that precedes it.
    fn walk_leading_values(&mut self, v: &Value) -> bool {
        if carries_statements(v) {
            self.leading += 1;
            self.walk_stmt(v);
            self.leading -= 1;
            return true;
        }
        match v.unspan() {
            Value::Call(d, args) => {
                let d = *d;
                let mut quiet = true;
                for (i, a) in args.iter().enumerate() {
                    if self.walk_leading_values(a) {
                        continue;
                    }
                    // `@FR-P-Cap-View` — an operand with an effect in front of a match: what it
                    // ends is noted first, and the match is then walked in its order, so a
                    // capture its arm ends and reads is seen (`LOFT_NO_VALUE_AFTER_EFFECT=1`).
                    if self.keeps.is_none()
                        || crate::env_once!(
                            std::env::var_os("LOFT_NO_VALUE_AFTER_EFFECT").is_some()
                        )
                        || !args[i + 1..]
                            .iter()
                            .any(|later| later.any_node(&mut |n| carries_statements(n)))
                    {
                        return false;
                    }
                    self.leaf(a);
                    quiet = false;
                }
                quiet && crate::same_read::pure(self.data, &Value::Call(d, Vec::new()))
            }
            Value::Set(_, rhs) => {
                self.walk_leading_values(rhs);
                false
            }
            Value::Return(value) | Value::Drop(value) => self.walk_leading_values(value),
            Value::Text(_) | Value::Enum(_, _) => true,
            other => crate::same_read::pure(self.data, other),
        }
    }

    /// `@FR-P-Cap-View` — a pattern with a nested sub-pattern (`Neg { e: Neg { e: inner } }`)
    /// binds its captures inside the guard an `if`'s condition is, and the arm reads them: each
    /// is a view of the subject's place from there on, as a capture bound in the arm is.  Read
    /// only as part of the condition, `inner` named no place, and a whole write of the subject
    /// from it copied the record it had just released (`null`).  The temp an `is` reads its
    /// subject from is bound there too (`if v[0]!.s is B { k }`), and `k` views what it views.
    /// So is the capture of an `is` in a guard (`1 if b is Lst { l } => …`).
    fn open_guard_captures(&mut self, cond: &Value) {
        if crate::env_once!(std::env::var_os("LOFT_NO_NESTED_CAPTURE_VIEW").is_some()) {
            return;
        }
        let mut guard_binds = Vec::new();
        cond.walk(&mut |n| {
            if let Value::Set(p, rhs) = n
                && (self.function.is_capture(*p)
                    || super::places::is_subject_temp(self.function, *p))
                && !matches!(rhs.unspan(), Value::Null)
            {
                guard_binds.push(n.clone());
            }
        });
        for bind in &guard_binds {
            self.note_binding_depth(bind);
            self.record_target(bind);
        }
    }

    /// `@FR-B-Disturb`, `@FR-E-Is` — a condition that binds fields and then runs more (`a is V { l }
    /// and change(a)`) is walked in the order it is evaluated: the test, the binds, what stands
    /// behind them.  Read as one step, a change behind the bind was no change to `l`, and the body
    /// read the new value.  The binds are views of the frame the `if` stands in, which its body is
    /// walked under; every other condition is one step, as before.
    fn walk_condition(&mut self, cond: &Value) {
        match cond.unspan() {
            Value::If(test, held, other) if holds_bind_before_more(cond) => {
                self.walk_condition(test);
                match held.unspan() {
                    Value::Insert(ops) if binds_before_more(held) => {
                        let (last, binds) = ops.split_last().expect("a bind and the rest");
                        self.walk_block(binds);
                        // What a change in the rest asks for — a copy of a field read after it —
                        // is written in front of the rest, behind the binds.
                        self.walk_operand(last);
                    }
                    _ => self.walk_operand(held),
                }
                self.walk_operand(other);
            }
            Value::Call(d, args)
                if holds_bind_before_more(cond)
                    && crate::same_read::pure(self.data, &Value::Call(*d, Vec::new())) =>
            {
                for a in args {
                    self.walk_condition(a);
                }
            }
            _ => {
                self.leaf(cond);
                self.open_guard_captures(cond);
            }
        }
    }

    /// An operand of a condition, the statement a capture's copy is written in front of.
    fn walk_operand(&mut self, operand: &Value) {
        let outer = self.enter_statement(operand);
        self.walk_condition(operand);
        self.leave_statement(outer);
    }

    /// An `if`: the condition, then each arm from the state before the `if`, then the state
    /// either path leaves.
    #[expect(
        clippy::too_many_lines,
        reason = "each arm restores every piece of the walk's state in one loop; split, the restore would scatter"
    )]
    fn walk_if(&mut self, cond: &Value, t: &Value, e: &Value) {
        // The condition is evaluated before either branch and is not part of one.
        self.walk_condition(cond);
        // The arms are ALTERNATIVES (`(B-Disturb)` holds per path), so each starts from
        // the views open before the `if`, and a rebind in one arm does not end a view
        // the other arm binds.  What is open or shaken afterwards is what EITHER path
        // leaves; a literal key survives only where both paths agree, because a key may
        // only spare a view it proves names a different record (loft#1460).
        let open_before = self.open.clone();
        let shaken_before = self.shaken.clone();
        let keys_before = self.view_keys.clone();
        let depth_before = self.view_depth.clone();
        let index_before = self.view_index.clone();
        let own_before = self.maybe_own.clone();
        let written_before = self.written.clone();
        // A plain bind an arm REBINDS is still the plain bind on the other arm's path.
        let plain_before = self.plain_binds.clone();
        let mut plains: [HashSet<u16>; 2] = Default::default();
        let from_before = self.read_from.clone();
        let mut froms: [HashMap<u16, Vec<u16>>; 2] = Default::default();
        let ended_before = self.ended_captures();
        let mut endeds: [HashMap<u16, super::capture_keep::Ended>; 2] = Default::default();
        // @C191 — a link's bind holds after the `if` only where both arms agree on it.
        let (binds_before, mut bind_ends) =
            (self.reaim.as_ref().map(|r| r.binds.clone()), [None, None]);
        let mut writtens: [HashMap<u16, u32>; 2] = Default::default();
        let mut owns: [HashSet<u16>; 2] = Default::default();
        // Two arms, two slots: an `if` is walked in every function of every program,
        // the standard library's included, so its bookkeeping allocates nothing.
        let mut indices: [HashMap<u16, (u32, i32)>; 2] = Default::default();
        let mut depths: [HashMap<u16, u8>; 2] = Default::default();
        let mut ends = Vec::with_capacity(2);
        let mut returns = [false; 2];
        for (arm, branch) in [t.unspan(), e.unspan()].into_iter().enumerate() {
            returns[arm] = arm_returns(branch);
            self.open.clone_from(&open_before);
            self.shaken.clone_from(&shaken_before);
            self.view_keys.clone_from(&keys_before);
            self.view_depth.clone_from(&depth_before);
            self.view_index.clone_from(&index_before);
            self.maybe_own.clone_from(&own_before);
            self.written.clone_from(&written_before);
            self.plain_binds.clone_from(&plain_before);
            self.read_from.clone_from(&from_before);
            if let Some(k) = self.keeps.as_mut() {
                k.ended.clone_from(&ended_before);
            }
            let outer = self.enter_statement(branch);
            self.reaim_arm_start(binds_before.as_ref());
            match branch {
                Value::Block(b) => self.scoped(&b.operators),
                Value::Insert(ops) => self.scoped(ops),
                // An `else if` chain: the else side is itself an `if`, and a `match`
                // lowers to one, so every arm after the first sits here.  Read whole
                // by `leaf`, an arm's bind, its container's reassignment and a later
                // use were one indivisible step, and the view was never condemned —
                // `match at { Leaf {…} => …, Call { args } => { at = pick(args[0]);
                // len(args) } }` read the released store on both backends, while
                // the same arm written first was materialised.
                Value::If(_, _, _) => self.walk_stmt(branch),
                other => self.leaf(other),
            }
            ends.push((
                std::mem::take(&mut self.open),
                std::mem::take(&mut self.shaken),
                std::mem::take(&mut self.view_keys),
            ));
            depths[arm] = std::mem::take(&mut self.view_depth);
            indices[arm] = std::mem::take(&mut self.view_index);
            owns[arm] = std::mem::take(&mut self.maybe_own);
            writtens[arm] = std::mem::take(&mut self.written);
            plains[arm] = std::mem::take(&mut self.plain_binds);
            froms[arm] = std::mem::take(&mut self.read_from);
            self.leave_statement(outer);
            if let Some(k) = self.keeps.as_mut() {
                endeds[arm] = std::mem::take(&mut k.ended);
            }
            bind_ends[arm] = self.reaim.as_mut().map(|r| std::mem::take(&mut r.binds));
        }
        // An arm that ends in `return` leaves the function: nothing it disturbed or
        // left open reaches the statements after the `if`, so the state there is the
        // other arm's alone.  Merged in, a view the returning path disturbed read as
        // live afterwards, and was copied though no path uses it across the event —
        // a write through it then missed the container (`@FR-B-View`).
        let kept = match returns {
            [true, false] => Some(1),
            [false, true] => Some(0),
            _ => None,
        };
        if let (Some(r), [Some(t), Some(e)]) = (self.reaim.as_mut(), bind_ends) {
            r.merge_arms([t, e], kept);
        }
        if let Some(k) = kept {
            (self.open, self.shaken, self.view_keys) = ends.swap_remove(k);
            self.view_depth = std::mem::take(&mut depths[k]);
            self.view_index = std::mem::take(&mut indices[k]);
            self.maybe_own = std::mem::take(&mut owns[k]);
            self.written = std::mem::take(&mut writtens[k]);
            self.plain_binds = std::mem::take(&mut plains[k]);
            self.read_from = std::mem::take(&mut froms[k]);
            if let Some(keeps) = self.keeps.as_mut() {
                keeps.ended = std::mem::take(&mut endeds[k]);
            }
            return;
        }
        let [t_from, e_from] = froms;
        self.read_from = t_from;
        join_read_from(&mut self.read_from, e_from);
        if let Some(k) = self.keeps.as_mut() {
            let [t_ended, e_ended] = endeds;
            k.ended = t_ended;
            k.join(e_ended);
        }
        let [t_plain, e_plain] = plains;
        self.plain_binds = t_plain;
        if !skipped_path_join_off() {
            self.plain_binds.extend(e_plain);
        }
        // A place written on EITHER path may hold the new value where the paths join.
        let [t_written, e_written] = writtens;
        self.written = t_written;
        for (v, line) in e_written {
            self.written.entry(v).or_insert(line);
        }
        let (e_open, e_shaken, e_keys) = ends.pop().expect("an else arm");
        let (mut open, mut shaken, t_keys) = ends.pop().expect("a then arm");
        // A view open at the end of one arm and not the other is a view on one path only.
        let [t_own, e_own] = owns;
        self.maybe_own = t_own;
        self.maybe_own.extend(e_own);
        for (view, _, _) in open.iter().flatten().chain(e_open.iter().flatten()) {
            let in_t = open.iter().flatten().any(|(w, _, _)| w == view);
            let in_e = e_open.iter().flatten().any(|(w, _, _)| w == view);
            if in_t != in_e {
                self.maybe_own.insert(*view);
            }
        }
        for (frame, extra) in open.iter_mut().zip(e_open) {
            for item in extra {
                if !frame.contains(&item) {
                    frame.push(item);
                }
            }
        }
        // A record either arm CONFIRMED outranks a loop-head one the other arm left standing.
        for (v, d) in e_shaken {
            let slot = shaken.entry(v).or_insert(d);
            if slot.provisional > 0 && d.provisional == 0 {
                *slot = d;
            }
        }
        self.open = open;
        self.shaken = shaken;
        // A view either arm leaves open keeps the DEEPER reading: it is the one more
        // disturbances end, which is the safe direction for a view that may be either.
        let [t_depth, mut depth] = depths;
        for (v, d) in t_depth {
            let e = depth.entry(v).or_insert(d);
            *e = (*e).max(d);
        }
        self.view_depth = depth;
        // An index survives only where both paths agree, as a key does.
        let [t_index, e_index] = indices;
        self.view_index = t_index
            .into_iter()
            .filter(|(v, i)| e_index.get(v) == Some(i))
            .collect();
        self.view_keys = t_keys
            .into_iter()
            .filter(|(v, k)| e_keys.get(v) == Some(k))
            .collect();
    }

    /// Walk a nested block in its own frame: a view bound inside one dies with it.
    fn scoped(&mut self, stmts: &[Value]) {
        self.open.push(Vec::new());
        self.walk_block(stmts);
        self.close_backs();
        self.end_inner_stores();
        self.open.pop();
    }

    /// The variable each compiler temp of `stmt` names.  A nullable field's write-back copies
    /// through a temp bound to the view in the same statement
    /// (`__ref_3 = keep; … OpCopyRecord(__ref_3, n.lib.payload)`), so a source is read through
    /// such a binding to the variable it names.
    fn note_temp_names(&mut self, stmt: &Value) {
        let (function, temp_names) = (self.function, &mut self.temp_names);
        stmt.walk(&mut |n| {
            if let Value::Set(t, val) = n
                && function.is_compiler_generated(*t)
            {
                match val.unspan() {
                    Value::Var(k) => temp_names.insert(*t, *k),
                    _ => temp_names.remove(t),
                };
            }
        });
    }

    /// `view-written-back` (`@FR-B-View`, `@FR-B-Disturb`): first the views `stmt` copies back
    /// onto the very place they view where that place was written since the view was bound,
    /// then every open view whose place `stmt` itself writes into.
    ///
    /// The write-back copies a record onto itself, which is a no-op: harmless where nothing
    /// wrote the place in between, and a silent wrong restore where something did, which is
    /// what is reported.  A view a disturbance ended was materialised and is a real copy, so
    /// it is not.  Only this frame's own writes count — a callee writing through a parameter
    /// is not seen, which under-reports, the safe direction for a warning.  The loop head's
    /// whole-body pass marks writes (the next turn sees them) and judges no write-back; one
    /// inside the body is judged where the walk reaches it.
    fn track_write_backs(&mut self, stmt: &Value) {
        self.note_temp_names(stmt);
        let temps = &self.temp_names;
        let mut backs: Vec<(u16, (u16, u32), u8, Option<(u32, i32)>, *const Value)> = Vec::new();
        stmt.walk(&mut |n| {
            if let Value::Call(d, args) = n
                && let [src, dst, _] = &args[..]
                && self.data.def(*d).name() == "OpCopyRecord"
                && let Value::Var(k) = src.unspan()
                && let Some((place, depth)) = named_place_depth(dst, self.data)
            {
                let index = crate::use_analysis::root_element_index(self.data, dst);
                backs.push((
                    temps.get(k).copied().unwrap_or(*k),
                    place,
                    depth,
                    index,
                    std::ptr::from_ref(n),
                ));
            }
        });
        let mut self_copies: Vec<((u16, u32), u8)> = Vec::new();
        let mut own: Vec<*const Value> = Vec::new();
        for (k, place, depth, index, copy) in backs {
            let (place, depth) = self.through_views(place, depth).unwrap_or((place, depth));
            let names_it = self
                .open
                .iter()
                .flatten()
                .any(|&(v, c, f)| v == k && (c, f) == place);
            let view_depth = self.view_depth.get(&k).copied().unwrap_or(0);
            // Inside a collection the element must be PROVED the same one: both indices
            // literal and equal.  `v[i]` and `v[j]` may be different elements.
            let same_element = depth == 0
                || matches!((self.view_index.get(&k), index), (Some(a), Some(b)) if *a == b)
                || self.backs_here.contains(&k);
            if !(names_it && view_depth == depth && same_element) || self.shaken.contains_key(&k) {
                continue;
            }
            self_copies.push((place, depth));
            own.push(copy);
            if self.loop_edge != 0 {
                continue;
            }
            if let Some(&written_at) = self.written.get(&k)
                && !self
                    .write_backs
                    .iter()
                    .any(|w| w.view == k && w.line == self.line)
            {
                self.write_backs.push(WriteBack {
                    view: k,
                    container: place.0,
                    written_at,
                    line: self.line,
                });
            }
        }
        for (place, depth, index, span, record) in self.place_writes(stmt) {
            let (root, depth) = self.through_views(place, depth).unwrap_or((place, depth));
            // The write-back is itself a record copy into the place, and changes nothing: one
            // record write per self-copy is left out, and only that one — over a whole loop
            // body (the loop head's pass) the place's other writes still count.
            if record && let Some(i) = self_copies.iter().position(|c| *c == (root, depth)) {
                self_copies.swap_remove(i);
                continue;
            }
            let hit: Vec<u16> = self
                .open
                .iter()
                .flatten()
                .filter(|&&(v, c, f)| {
                    // A write THROUGH the view itself (`e.n = 41; v[0] = e`) is what the view
                    // was taken for: the write-back then puts back what it wrote, which is
                    // already there.  Only a write by another route loses it.
                    c == root.0 && place.0 != v && {
                        let dv = self.view_depth.get(&v).copied().unwrap_or(0);
                        let distinct = matches!((self.view_index.get(&v), index), (Some(a), Some(b)) if *a != b);
                        // Same record level: the two byte ranges.  A write deeper than the
                        // view lands inside one of its slots; one shallower covers the view's.
                        let (view_span, write_span) = match depth.cmp(&dv) {
                            std::cmp::Ordering::Equal => (self.view_size(v), span),
                            std::cmp::Ordering::Greater => (self.view_size(v), 1),
                            std::cmp::Ordering::Less => (1, span),
                        };
                        !distinct && overlaps(f, view_span, root.1, write_span)
                    }
                })
                .map(|&(v, _, _)| v)
                .collect();
            for v in hit {
                self.written.entry(v).or_insert(self.line);
                if self.plain_binds.contains(&v) {
                    let d = self.copy_disturbance(ViewCause::Written, root.0);
                    record_cause(&mut self.shaken, v, d);
                }
            }
        }
        self.shake_written_by_name(stmt, &own);
    }

    /// Every place `stmt` writes into, at any depth inside it: a whole record copied in
    /// ([`overwritten_records`]), a field set (`OpSet*` with its byte offset), and a container
    /// grown or removed from.  Each with its depth, its literal root index and the bytes it
    /// covers (`u32::MAX`: unknown, read as everything).
    /// The last field says whether the write is a whole RECORD copied in.
    fn place_writes(&self, stmt: &Value) -> Vec<PlaceWrite> {
        let mut out: Vec<PlaceWrite> = Vec::new();
        for w in overwritten_records(stmt, self.data, self.database) {
            out.push((
                w.place,
                w.at.depth,
                w.at.index,
                w.size.unwrap_or(u32::MAX),
                true,
            ));
        }
        stmt.walk(&mut |n| {
            if let Value::Call(d, args) = n
                && self.data.def(*d).name().starts_with("OpSet")
                && let [base, off, _, ..] = &args[..]
                && let Value::Int(off) = off.unspan()
                && let Some(((var, field), depth)) = named_place_depth(base, self.data)
            {
                // At the root's own record the field offset adds to the place; past an element
                // read it is inside another record, and the root's place stands.
                let slot = if depth == 0 {
                    add_offset(field, *off as u32)
                } else {
                    field
                };
                let index = crate::use_analysis::root_element_index(self.data, base);
                out.push(((var, slot), depth, index, 1, false));
            }
        });
        let grown = grown_containers(stmt, self.data, self.function, self.database);
        let reshaped = reshaped_containers(stmt, self.data, self.function);
        // By reference, as `disturb_parts` walks the same map.
        for (&place, &at) in grown.iter().chain(reshaped.iter()) {
            out.push((place, at.depth, at.index, 1, false));
        }
        out
    }

    /// The bytes a view's record covers, `u32::MAX` where the walk cannot size it.
    fn view_size(&self, v: u16) -> u32 {
        self.function
            .tp(v)
            .base()
            .heap_def_nr()
            .zip(self.database)
            .map_or(u32::MAX, |(d, db)| {
                u32::from(db.size(self.data.def(d).known_type()))
            })
    }

    /// Shake for everything `stmt` disturbs, at any depth inside it.
    fn disturb(&mut self, stmt: &Value) {
        self.disturb_parts(stmt, true);
    }

    /// [`Self::disturb`], with every shake a CALLEE makes through its parameters
    /// ([`Self::disturb_callees`]) left out when `via_calls` is false — [`Self::leaf`] then
    /// makes it itself, after the uses its arguments read (loft#2349).
    fn disturb_parts(&mut self, stmt: &Value, via_calls: bool) {
        let written = self.states_of(&self.through.written_in(stmt));
        self.track_write_backs(stmt);
        if let Value::Set(v, _) = stmt.unspan()
            && !self.function.is_compiler_generated(*v)
            && matches!(
                self.function.tp(*v).peel_link(),
                Type::Vector(..)
                    | Type::Hash(..)
                    | Type::Index(..)
                    | Type::Sorted(..)
                    | Type::Radix(..)
                    | Type::Trie(..)
            )
        {
            self.rebound = Some(*v);
        } else if let Value::Set(v, _) = stmt.unspan()
            && !self.function.is_compiler_generated(*v)
        {
            // A bind of another variable the author named starts another statement: the
            // parser leaves no `Line` marker between two statements on one source line.
            self.rebound = None;
        }
        self.disturb_reshaped(stmt);
        // A REBUILD (`w.a = [..]`, `w.a = f()`: an `OpClearVector` on the field, then the
        // appends or the callee filling it) gives the container a new value.  The view OF the
        // field survives it — `(B-Disturb)`: an overwritten place stays — and
        // the views INTO its elements do not, because every element they named is gone.  Read
        // as an overwrite whole before, so `d = w.a[0]; w.a = [S{901}]` read the new vector's
        // element and a write through `d` landed in it, and `w.a = f()` read the freed block.
        let mut rebuilt: Vec<((u16, u32), u8, Option<(u32, i32)>)> = Vec::new();
        stmt.walk(&mut |v| {
            let Value::Call(d, args) = v else { return };
            if self.data.def(*d).name() != "OpClearVector" {
                return;
            }
            let Some(arg) = args.first() else { return };
            if let Some((place, depth)) = named_place_depth(arg, self.data) {
                let index = crate::use_analysis::root_element_index(self.data, arg);
                rebuilt.push((place, depth, index));
            }
        });
        for (place, depth, index) in rebuilt {
            self.shake_deeper_through_views(place, depth, index, ViewCause::Reassigned, None);
        }
        // A whole record written into a place releases what the old value owned
        // (`@FR-B-Disturb`'s fifth event): the views deeper than the place and inside the record
        // end, the view OF the place survives.  A view's slot is the offset of its
        // own vector or child, anywhere in the written record, so each such slot is shaken.
        for w in overwritten_records(stmt, self.data, self.database) {
            for place in self.overwritten_slots(w.place, w.size) {
                self.shake_deeper_through_views(
                    place,
                    w.at.depth,
                    w.at.index,
                    ViewCause::Overwritten,
                    None,
                );
            }
            self.end_variant_views(w.place, w.size, w.at, None);
        }
        self.end_replaced_captures(stmt);
        // A null written into a tagged slot ends every view inside it, and the view OF the
        // slot's payload too (`cleared_tagged_slots`), so the shake starts AT the slot's depth.
        // A clear that opens a VALUE write overwrites the slot: the view of it stays, as the
        // view of an overwritten record does, and only the views inside the old payload end.
        for (w, value_write) in
            cleared_tagged_slots(stmt, self.data, self.database, &self.value_clears)
        {
            for place in self.overwritten_slots(w.place, w.size) {
                if value_write {
                    self.shake_deeper_through_views(
                        place,
                        w.at.depth,
                        w.at.index,
                        ViewCause::Overwritten,
                        None,
                    );
                    continue;
                }
                self.shake_payload_views(place, w.at.depth, w.at.index, w.slot);
                if let Some((root, at)) = self.through_views(place, w.at.depth) {
                    self.shake_payload_views(root, at, None, w.slot);
                }
            }
        }
        // A growth ends the views deeper than the container it grows (`shake_places_keyed`).
        self.disturb_grown(stmt);
        let mut established = established_stores(
            stmt,
            self.function,
            self.data,
            Establish::Inline,
            &self.absent_fills,
            &self.reassigned,
        );
        if let Some(t) = self
            .null_released(stmt)
            .or_else(|| self.released_by_place(stmt))
        {
            established.insert(t);
        }
        self.keep_written(stmt, written);
        if via_calls {
            self.disturb_callees(stmt);
        }
        self.shake(&established, ViewCause::Reassigned, None);
    }

    /// `@FR-B-Disturb`, P3-D16 — `t = null` on a nullable record local that OWNS its record
    /// (`t: Tree? = mk()`): the record is released as by a new value, so a link into it ends.
    /// A local that is itself an open view (`cur = cur.next`'s absent arm) owns nothing and
    /// releases nothing.
    fn null_released(&self, stmt: &Value) -> Option<u16> {
        let Value::Set(t, rhs) = stmt.unspan() else {
            return None;
        };
        let Value::Call(f, _) = rhs.unspan() else {
            return None;
        };
        (self.data.def(*f).name() == "OpNullRefSentinel"
            && !self.function.is_compiler_generated(*t)
            && !self.function.is_argument(*t)
            && matches!(
                self.function.tp(*t).peel_link(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
            && !self.open.iter().flatten().any(|(v, _, _)| v == t)
            && !crate::env_once!(std::env::var_os("LOFT_NO_NULL_REASSIGN").is_some()))
        .then_some(*t)
    }

    /// `@FR-B-Disturb` — `t = o.sub[i]` where `t` has a record of its own: the record is released
    /// whether `t` then copies the place or views it, so a view into it ends as it does at a new
    /// value.  `t` has none while it is an open view on every path and no bind of it copies: a
    /// cursor (`cur = cur.items[0]`) releases nothing.
    fn released_by_place(&self, stmt: &Value) -> Option<u16> {
        let Value::Set(t, rhs) = stmt.unspan() else {
            return None;
        };
        let place = matches!(rhs.unspan(), Value::Call(f, _)
            if crate::use_analysis::names_a_place(self.data, *f));
        if !place
            || !self.open.iter().flatten().any(|(_, c, _)| c == t)
            || crate::keys::place_rebind_ends_nothing()
        {
            return None;
        }
        (self.may_hold_its_own(*t) || !self.open.iter().flatten().any(|(v, _, _)| v == t))
            .then_some(*t)
    }

    /// Does the open view `v` hold a record of its own on some path: it is no view on one
    /// ([`Self::maybe_own`]), or its bind copies (`@FR-B-Copy`)?
    fn may_hold_its_own(&self, v: u16) -> bool {
        self.maybe_own.contains(&v)
            || !crate::keys::place_rebind_ends_nothing()
                && (self.out.contains_key(&v)
                    || self.plain_binds.contains(&v)
                        && self.copy_rule.as_ref().is_some_and(|c| c.contains(&v)))
    }

    /// What the walk knows of each of `views` now, for [`Self::restore_states`].
    fn states_of(&self, views: &[u16]) -> Vec<ViewState> {
        let state = |v: &u16| (*v, self.shaken.get(v).copied(), self.out.get(v).copied());
        views.iter().map(state).collect()
    }

    fn restore_states(&mut self, states: impl Iterator<Item = ViewState>) {
        for (view, shaken, out) in states {
            match shaken {
                Some(d) => self.shaken.insert(view, d),
                None => self.shaken.remove(&view),
            };
            match out {
                Some(d) => self.out.insert(view, d),
                None => self.out.remove(&view),
            };
        }
    }

    /// Shake for removals and out-of-line child releases inside `stmt`.
    fn disturb_reshaped(&mut self, stmt: &Value) {
        // @C190 — a removal proved to lie after a walk's current element moves nothing of it:
        // its loop variable keeps the state it had (`(I-Item)`, `(B-Disturb)`).
        let spared = self.states_of(self.proven.spared_by(stmt, self.data).unwrap_or_default());
        let followed = self.followable_removal_links(stmt);
        let before: Vec<ViewState> = followed
            .iter()
            .map(|(e, _)| e)
            .chain(&kept_by_own_removal(stmt, self.data))
            .map(|v| (*v, self.shaken.get(v).copied(), self.out.get(v).copied()))
            .collect();
        self.disturb_reshaped_all(stmt);
        if let Some(r) = self.reaim.as_mut() {
            for (e, keep) in &followed {
                r.follow_removal(std::ptr::from_ref(stmt), *e, false, *keep);
            }
        }
        self.restore_states(spared.into_iter().chain(before));
    }

    /// [`Self::disturb_reshaped`] for every view, the proved ones included.
    fn disturb_reshaped_all(&mut self, stmt: &Value) {
        // A removal ends the views deeper than its container, as a growth does; at the root's
        // own depth through the keyed-literal filter, a container inside an element through the
        // literal-index one.
        let mut whole: HashSet<(u16, u32)> = HashSet::default();
        let slot_self = slot_self_var(stmt, self.data, self.function)
            .filter(|&lv| {
                reshaped_containers_except_slot(stmt, self.data, self.function, Some(lv)).is_empty()
            })
            .map(|lv| (lv, self.shaken.get(&lv).copied()));
        let released = released_children(stmt, self.data, self.function);
        // Walked by reference: the map's by-value iterator, dropped half-built for an empty map,
        // is a branch memcheck cannot follow through optimised code (the release Valgrind sweep).
        let reshaped = reshaped_containers(stmt, self.data, self.function);
        for (&place, &at) in &reshaped {
            if released.contains_key(&place) {
                self.shake_deeper_through_views(place, at.depth, None, ViewCause::Released, None);
                continue;
            }
            if at.depth == 0 {
                whole.insert(place);
                if let Some((root, depth)) = self.through_views(place, 0) {
                    self.shake_places_deeper(root, depth, None, ViewCause::Reshaped, None, None);
                }
            } else {
                self.shake_deeper_through_views(
                    place,
                    at.depth,
                    at.index,
                    ViewCause::Reshaped,
                    None,
                );
            }
        }
        if let Some((lv, prior)) = slot_self {
            match prior {
                Some(d) => {
                    self.shaken.insert(lv, d);
                }
                None => {
                    self.shaken.remove(&lv);
                }
            }
        }
        self.shake_places_keyed(
            &whole,
            ViewCause::Reshaped,
            None,
            &keyed_removal_keys(stmt, self.data, self.function, self.database),
            0,
            None,
        );
    }

    /// The place a disturbance names, read through the open views it was made through
    /// (`@FR-B-Disturb`): a write at `w.left` where `w = t.left` is a write at `t.left.left`, and
    /// ends the views of `t` that reach below it — `n = t.left.left` names the record it
    /// releases.  The views are composed as a binding's are ([`Self::resolve_view_root`]), and
    /// the place's own depth below the view adds to the view's.  `None` when `place` is not
    /// inside an open view.
    fn through_views(&self, place: (u16, u32), depth: u8) -> Option<((u16, u32), u8)> {
        let mut hops = Vec::new();
        let (root, view_depth, _) = self.resolve_view_root(place.0, place.1, &mut hops);
        (root.0 != place.0).then(|| (root, view_depth.saturating_add(depth)))
    }

    /// [`Self::shake_places_deeper`] at `place` and, where it lies inside an open view, at the
    /// place that view names ([`Self::through_views`]).
    /// `deepest` as [`Self::shake_places_deeper`] takes it, counted from `place`'s own root.
    fn shake_deeper_through_views(
        &mut self,
        place: (u16, u32),
        depth: u8,
        index: Option<(u32, i32)>,
        cause: ViewCause,
        deepest: Option<u8>,
    ) {
        self.shake_places_deeper(place, depth, index, cause, None, deepest);
        if let Some((root, at)) = self.through_views(place, depth) {
            let deepest = deepest.map(|d| at.saturating_sub(depth).saturating_add(d));
            self.shake_places_deeper(root, at, None, cause, None, deepest);
        }
    }

    /// The disturbances `stmt` makes ONE FRAME DOWN, in one place so a call's order can be
    /// honoured as a whole ([`Self::leaf`]): a removal through a `&` argument
    /// ([`reshaped_via_call`]), a growth or removal through any argument
    /// ([`Self::disturb_via_calls`]), and a `&` argument the callee REASSIGNS
    /// ([`reassigned_ref_params`] — the caller's store is released, `@FR-C-Ref`).
    fn disturb_callees(&mut self, stmt: &Value) {
        let dead: Vec<(u16, Option<Disturbance>)> = self
            .dead_handed_views(stmt)
            .into_iter()
            .map(|v| (v, self.shaken.get(&v).copied()))
            .collect();
        if let Some(removed) = self.cross_frame {
            for (container, callee) in reshaped_via_call(stmt, self.data, removed) {
                self.shake(
                    &HashSet::from_iter([container]),
                    ViewCause::Reshaped,
                    Some(callee),
                );
            }
        }
        self.disturb_via_calls(stmt);
        for (v, old) in dead {
            if let Some(d) = self.shaken.get(&v).copied()
                && Some(d) != old
            {
                match old {
                    Some(o) => self.shaken.insert(v, o),
                    None => self.shaken.remove(&v),
                };
                self.deferred.push((v, d));
            }
        }
        // A callee's write is a callee's shake: on loft#2349's path it lands after the reads
        // an argument completes before the call, as a growth one frame down does.
        self.shake_written_by_calls(stmt);
        self.yield_hands_arguments_over(stmt);
        let established = established_stores(
            stmt,
            self.function,
            self.data,
            Establish::Callees,
            &self.absent_fills,
            &self.reassigned,
        );
        self.shake(&established, ViewCause::Reassigned, None);
    }

    /// `@FR-B-Ref-Reshape` — *"LIVENESS is the condition, not existence"*, and the disturbance
    /// may be in a callee: the views `stmt` hands to the ONE call in it that grows or removes,
    /// each as an argument whose parameter the callee no longer reads where it disturbs.  The
    /// argument read is complete before the callee runs and the callee is done with the
    /// parameter before its disturbance, so that read is no use across the disturbance; a read
    /// of the view after the statement still is ([`Self::leaf`] defers the shake to it).
    ///
    /// The same question the call-site refusal asks of the argument
    /// (`reshape_refusals::param_dead_at_disturbance`), so the two consumers of the walk and
    /// that refusal answer one call alike, however the argument is spelled: a projection the
    /// compiler binds to a temporary, or a link the author bound.
    ///
    /// Only a parameter that can name an element is asked ([`param_names_an_element`](super::reshape_refusals::param_names_an_element)), the
    /// parameters that refusal judges: whether a callee is done with a COLLECTION parameter is
    /// not what `param_dead_at_disturbance` answers — a loop over it reads its next element
    /// after a body that disturbs, which the callee's walk does not count as a use.
    ///
    /// Empty — every read stays a use — for a statement with a loop (a read on the next turn
    /// follows this turn's call), more than one such call or a call through a function value
    /// (a read in one call's arguments may follow the other call), a view read anywhere else
    /// in the statement, a callee that disturbs a place this argument's parameter is not shown
    /// dead at, and in the walk that judges a callee's parameter ([`Self::judge_dead`]).
    fn dead_handed_views(&self, stmt: &Value) -> Vec<u16> {
        let (true, Some(database), Some(disturbed)) =
            (self.judge_dead, self.database, self.disturbed)
        else {
            return Vec::new();
        };
        let empty = super::disturbance::RemovedParams::default();
        let removed = self.cross_frame.unwrap_or(&empty);
        let mut calls: Vec<(u32, &[Value])> = Vec::new();
        let mut other = false;
        stmt.walk(&mut |v| match v {
            Value::Loop(_) | Value::CallRef(..) => other = true,
            Value::Call(d, args) if disturbed.contains_key(d) || removed.contains_key(d) => {
                calls.push((*d, args.as_slice()));
            }
            _ => {}
        });
        let [(d, args)] = calls[..] else {
            return Vec::new();
        };
        if other {
            return Vec::new();
        }
        let places: Vec<(u16, u32)> = disturbed
            .get(&d)
            .into_iter()
            .flat_map(|m| m.keys().copied())
            .chain(
                removed
                    .get(&d)
                    .into_iter()
                    .flat_map(|ks| ks.iter().map(|k| (*k, ANY_FIELD))),
            )
            .collect();
        if places
            .iter()
            .any(|(slot, _)| slot & CAPTURE_SLOT_BIT == 0 && slot & NULLED_SLOT_BIT != 0)
        {
            return Vec::new();
        }
        let reads = |within: &Value, x: u16| {
            let mut n = 0usize;
            within.walk(&mut |a| {
                if let Value::Var(y) = a
                    && *y == x
                {
                    n += 1;
                }
            });
            n
        };
        let mut out = Vec::new();
        for (i, arg) in args.iter().enumerate() {
            let Value::Var(x) = super::reshape_refusals::arg_target(arg, self.data) else {
                continue;
            };
            let Ok(param) = u16::try_from(i) else {
                continue;
            };
            if !self.data.def(d).attributes.get(i).is_some_and(|a| {
                super::reshape_refusals::param_names_an_element(self.data, &a.typedef, arg)
            }) || !self.open.iter().flatten().any(|(v, _, _)| v == x)
                || reads(stmt, *x) != reads(arg, *x)
            {
                continue;
            }
            let judged: Vec<&(u16, u32)> =
                places.iter().filter(|(slot, _)| *slot != param).collect();
            // A place that cannot hold the element `x` names ends no reference to it
            // (`reshape_refusals::place_holds`), whatever the callee does after it.
            let attrs = &self.data.def(d).attributes;
            if !judged.is_empty()
                && judged
                    .iter()
                    .filter(|&&&(slot, inner)| {
                        slot & CAPTURE_SLOT_BIT != 0
                            || attrs.get(usize::from(slot)).is_none_or(|h| {
                                super::reshape_refusals::place_holds(
                                    self.data,
                                    database,
                                    &h.typedef,
                                    inner,
                                    &attrs[i].typedef,
                                )
                            })
                    })
                    .all(|&&place| {
                        super::reshape_refusals::param_dead_at_disturbance(
                            self.data,
                            d,
                            place,
                            param,
                            removed,
                            Some(disturbed),
                            database,
                        )
                    })
            {
                out.push(*x);
            }
        }
        out
    }

    /// @PLN164 C3 (@FR-B-Disturb) — shake for every container place a CALLEE `stmt` invokes
    /// disturbs through the arguments it was handed.
    ///
    /// `(B-Disturb)`'s events end a place wherever they happen, and the producers above see
    /// only this frame's ops, so a view survived a growth one frame down and kept reading the
    /// address its elements had left: measured, `e = sc.els[0]?; grow(sc); e.a + e.b` answered
    /// `4294967401` on BOTH backends where the same append written inline answers `3` and says
    /// so, and a removal one frame down read the element that shifted in. One shape, two
    /// meanings, decided by which side of a call the append sits on.
    ///
    /// The callee's fact is [`DisturbedParams`]; [`compose_param_at`] maps it onto the
    /// argument this frame passed, DEPTH included: `grow(vv)` growing `p[0]` and `grow(vv[0])`
    /// growing `p` are both a container one element read below `vv`, which ends `vv[0][0]` and
    /// leaves `a = vv[1]` aliasing, as `vv[0] += …` written here does.  The cause
    /// travels with it so the advice names the growth or the removal, and `via` names the
    /// callee so the report points at the call rather than at the container's own line.
    fn disturb_via_calls(&mut self, stmt: &Value) {
        let Some(disturbed) = self.disturbed else {
            return;
        };
        // `(I-Item)` — a call its walk follows leaves the loop variable naming its element.
        let views = self.proven.spared_by_calls(stmt, &|n| match n {
            Value::Call(d, _) => disturbed.contains_key(d),
            n => matches!(n, Value::CallRef(..)),
        });
        let spared = self.states_of(&views);
        let (mut hits, nulled) = self.call_disturbances(disturbed, stmt);
        self.add_written_by_closures(stmt, &mut hits);
        // @C193, @PLN236 C13 step 2 — a callee that only appends keeps every position: the links
        // an append written here would leave open are followed across the call too.
        let follow = self.reaim.is_some()
            && !hits.is_empty()
            && hits
                .iter()
                .all(|h| h.3.cause == ViewCause::Grown && h.2.is_some())
            && {
                let mut seen = std::collections::HashMap::new();
                hits.iter().all(|h| {
                    h.2.is_some_and(|d| {
                        super::link_reaim::callee_appends_only(self.data, d, &mut seen)
                    })
                })
            };
        let kept = if follow {
            self.hold_followed(stmt)
        } else {
            Vec::new()
        };
        for (place, at, callee, pd, call) in hits {
            let places = match pd.span {
                Some(_) => self.overwritten_slots(place, pd.span),
                None => vec![place],
            };
            self.call_opaque = pd.opaque;
            for place in places {
                self.shake_plain_places(place, at, pd.cause, callee, call);
            }
            if pd.cause == ViewCause::Overwritten {
                self.end_variant_views(place, pd.span, at, callee);
            }
            if pd.span.is_some() || pd.cause == ViewCause::Overwritten {
                self.end_covered_captures(place, pd.span, at, None, callee);
            }
            if pd.replaced {
                self.end_covered_captures(place, Some(COLLECTION_SLOT), at, None, callee);
            }
            self.call_opaque = false;
        }
        for (place, at, callee, span) in nulled {
            self.end_covered_captures(place, span, at, None, Some(callee));
        }
        self.restore_states(spared.into_iter());
        self.release_followed(kept);
    }

    /// The places of this frame the calls in `stmt` write through a closure.
    fn add_written_by_closures(&self, stmt: &Value, hits: &mut Vec<CallHit>) {
        let Some((closures, frame)) = &self.closures else {
            return;
        };
        if self.open.iter().all(Vec::is_empty) {
            return;
        }
        stmt.walk(&mut |n| {
            if matches!(n, Value::Call(..) | Value::CallRef(..)) {
                let found = closures.written_by(frame, n);
                hits.extend(
                    found
                        .into_iter()
                        .map(|(place, at, d, pd)| (place, at, Some(d), pd, std::ptr::from_ref(n))),
                );
            }
        });
    }

    /// The places of this frame the calls in `stmt` disturb, and those they write a null into.
    fn call_disturbances(
        &self,
        disturbed: &DisturbedParams,
        stmt: &Value,
    ) -> (Vec<CallHit>, Vec<NulledPlace>) {
        let mut hits: Vec<CallHit> = Vec::new();
        let mut nulled: Vec<NulledPlace> = Vec::new();
        let data = self.data;
        stmt.walk(&mut |v| match v {
            Value::Call(d, args) => {
                let Some(places) = disturbed.get(d) else {
                    return;
                };
                for (&(slot, inner), pd) in places {
                    let Some(arg) = args.get(usize::from(slot & !NULLED_SLOT_BIT)) else {
                        continue;
                    };
                    let Some((base, base_at)) = call_arg_at(arg, data) else {
                        continue;
                    };
                    let (place, at) = compose_param_at(base, base_at, inner, pd.at);
                    if slot & NULLED_SLOT_BIT != 0 {
                        nulled.push((place, at, *d, pd.span));
                        continue;
                    }
                    hits.push((place, at, Some(*d), *pd, std::ptr::from_ref(v)));
                }
            }
            Value::CallRef(fv, args) => {
                if let Some(&d) = self.fnref_targets.get(fv).filter(|&&d| d != u32::MAX) {
                    let Some(places) = disturbed.get(&d) else {
                        return;
                    };
                    let caps = self.fnref_captures.get(fv);
                    for (&(slot, inner), pd) in places {
                        let resolved = if slot & CAPTURE_SLOT_BIT != 0 {
                            let off = i32::from(slot & !CAPTURE_SLOT_BIT) * 4;
                            caps.and_then(|cs| cs.iter().find(|&&(o, _)| o == off))
                                .map(|&(_, cvar)| ((cvar, ANY_FIELD), ContainerAt::at(0, None)))
                        } else {
                            args.get(usize::from(slot & !NULLED_SLOT_BIT))
                                .and_then(|a| call_arg_at(a, data))
                        };
                        let Some((base, base_at)) = resolved else {
                            continue;
                        };
                        let (place, at) = compose_param_at(base, base_at, inner, pd.at);
                        if slot & CAPTURE_SLOT_BIT == 0 && slot & NULLED_SLOT_BIT != 0 {
                            nulled.push((place, at, d, pd.span));
                            continue;
                        }
                        hits.push((place, at, Some(d), *pd, std::ptr::from_ref(v)));
                    }
                } else if let Type::Function(params, ..) = self.function.tp(*fv).peel_link().base()
                {
                    for (i, pt) in params.iter().enumerate() {
                        if (crate::data::holds_dbref(pt) || matches!(pt.base(), Type::RefVar(_)))
                            && let Some(arg) = args.get(i)
                            && let Some((place, at)) = call_arg_at(arg, data)
                        {
                            hits.push((
                                place,
                                at,
                                None,
                                ParamDisturbance::event(ViewCause::Reshaped, at, None),
                                std::ptr::from_ref(v),
                            ));
                        }
                    }
                }
            }
            _ => {}
        });
        (hits, nulled)
    }

    /// The places a whole record written at `place` ends views in, `span` bytes long
    /// (`(B-Disturb)`'s fifth event): the place itself, and every slot inside the record that
    /// an open view of the same variable reads through — a view carries the offset of its own
    /// vector or child, which lies inside the written record but not at its start.  Without a
    /// span (the type could not be sized) the whole variable, the safe direction.
    fn overwritten_slots(&self, place: (u16, u32), span: Option<u32>) -> Vec<(u16, u32)> {
        let (var, lo) = place;
        let Some(size) = span.filter(|_| lo != ANY_FIELD) else {
            return vec![(var, ANY_FIELD)];
        };
        let mut slots: HashSet<u32> = HashSet::from_iter([lo]);
        slots.extend(
            self.open
                .iter()
                .flatten()
                .filter(|(_, c, f)| *c == var && *f != ANY_FIELD && *f >= lo && *f < lo + size)
                .map(|(_, _, f)| *f),
        );
        slots.into_iter().map(|f| (var, f)).collect()
    }

    /// [`Self::shake_places_deeper`], with the prior state restored afterwards for every binding in
    /// [`Self::whole_container`].  The callee path's shake — [`Self::disturb_via_calls`] is the
    /// only caller.
    ///
    /// What it spares is `(B-Ref-Alias)`'s in-versus-to distinction, NOT a `&`-versus-plain one.
    /// Entry into that map needs BOTH `is_amp_container_link` and a chain that read no element,
    /// so it holds exactly the `&` links naming a container WHOLE (`d = &cv.data`).  A `&` link
    /// INTO a container (`e = &v[0]`) is shaken here like any other view, deliberately: a growth
    /// moves the element that link names, where it only repoints the field SLOT the
    /// whole-container link re-reads.
    ///
    /// The restore is keyed by VIEW, where [`Self::names_container_itself`] matches the place
    /// EXACTLY — so a whole-container link is spared from every place one call disturbs,
    /// including a disturbance of the whole variable, which [`compose_param_at`] answers as
    /// `ANY_FIELD` and [`same_place`] matches by wildcard.  Only a view no deeper than the
    /// container is spared: one below an element the callee moves (`c` in
    /// `match e.ds[0]!.s { B { c } => … }` beside `grow(e)`) names a slot that moves with it.  A
    /// capture the statement of the `call` writes through is spared too (`capture_writes`).
    ///
    /// What the sparing is for: `d = &cv.data; grow(cv, 7); grow(cv, 8); d[2]` is
    /// `157-view-header`'s `grown_between`, which must read `11`.  Shaking the link gives `0`.
    ///
    /// TWO consumers read this one answer and want opposite things from the `&` links it does
    /// shake.  @FR-B-View materialises a plain bind, because a plain bind already meant value
    /// semantics and losing the alias is consistent with what it meant.  @FR-B-Ref-Reshape
    /// REFUSES a `&` reference into a disturbed container — *"loft will not quietly downgrade
    /// the reference to a copy"* — and `reshape_refusals` reads this walk's answer for the
    /// callee's half too (`binding.md` D-bind-48), which is why this function may not start
    /// sparing `&` links INTO a container.
    fn shake_plain_places(
        &mut self,
        place: (u16, u32),
        at: ContainerAt,
        cause: ViewCause,
        via: Option<u32>,
        call: *const Value,
    ) {
        // `Reassigned` is raised on the inline path alone: a callee cannot re-establish its
        // caller's binding.
        debug_assert!(
            cause != ViewCause::Reassigned,
            "a callee hit carried Reassigned — `disturbed_param_places` grew a cause, and \
             `names_container_itself` is now load-bearing on the callee path too"
        );
        let links: Vec<(u16, u16, u32)> = self
            .open
            .iter()
            .flatten()
            .filter(|(view, _, _)| {
                self.whole_container.contains_key(view)
                    && self.view_depth.get(view).is_none_or(|&d| d <= at.depth)
                    || self.through.holds(call, *view)
            })
            .copied()
            .collect();
        let before: HashMap<u16, Option<Disturbance>> = links
            .iter()
            .map(|(v, _, _)| (*v, self.shaken.get(v).copied()))
            .collect();
        let deepest = (cause == ViewCause::Grown).then_some(at.deepest);
        self.shake_places_deeper(place, at.depth, at.index, cause, via, deepest);
        // A callee's write through an argument that is itself an open view (`bi = &h.items;
        // shrink(bi)`) is a write at the place that view names, as the inline path reads it
        // ([`Self::shake_deeper_through_views`]): the route never matters (`@FR-I-Write`).
        if let Some((root, depth)) = self.through_views(place, at.depth) {
            let deepest = deepest.map(|d| depth.saturating_sub(at.depth).saturating_add(d));
            self.shake_places_deeper(root, depth, None, cause, via, deepest);
        }
        for (view, prior) in before {
            let ends = self.shaken.contains_key(&view)
                && (self.through).moves(call, view, cause == ViewCause::Grown, self.keeps.as_ref());
            match prior {
                Some(d) => {
                    self.shaken.insert(view, d);
                }
                None if ends => {}
                None => {
                    self.shaken.remove(&view);
                }
            }
        }
    }

    /// One statement, in the order its parts take effect: what it disturbs, then what it
    /// uses, then what it (re)binds.
    ///
    /// The order inside a statement is not known in general, so the disturbance is taken
    /// FIRST — a use anywhere in the statement then counts as after it, the safe direction.
    /// A call's order is known: its arguments are evaluated before the callee runs.  So
    /// where ONE call disturbs through its parameters ([`Self::callee_argument_uses`]), a
    /// use inside an argument that cannot carry the view into the callee is read before
    /// that call's shake, and only the statement's other uses count against it — the view
    /// is not live ACROSS the event (`@FR-B-View`, OWNERSHIP_MODEL.md § "A view lasts as
    /// long as the thing it names"; loft#2349).
    fn leaf(&mut self, stmt: &Value) {
        if let Some(r) = self.reaim.as_mut() {
            r.at_statement(stmt);
        }
        self.step_backs(stmt);
        self.note_binding_depth(stmt);
        match self
            .keeps
            .as_ref()
            .and_then(|_| written_value(stmt, self.data))
        {
            // The value is complete before the place it is written to changes, so a read in it
            // (`at = inner`) is none after the write: what the value itself does is ordered on
            // its own, and the write comes last.
            Some((value, place)) => {
                self.disturb_then_uses(value);
                if let Some(place) = place {
                    self.note_uses(place, &HashMap::default());
                    if let Some(k) = self.keeps.as_mut() {
                        k.written(&crate::use_analysis::arg_roots(self.data, place));
                    }
                }
                let before = self.captures_before();
                self.disturb(stmt);
                self.captures_shaken(before);
                // A closure that holds an ended capture reads it at any time.
                self.note_uses(&Value::Null, &HashMap::default());
            }
            None => self.disturb_then_uses(stmt),
        }
        for (v, d) in std::mem::take(&mut self.deferred) {
            if let Some(k) = self.keeps.as_mut()
                && super::capture_keep::ends_with_its_place(self.function, v)
            {
                k.end(v);
            }
            self.shaken.entry(v).or_insert(d);
        }
        self.note_captures_built(stmt);
        self.note_group_appends(stmt);
        self.record_target(stmt);
        self.backs_here.clear();
        self.reaim_after(stmt);
    }

    /// What `stmt` disturbs, then what it reads.
    fn disturb_then_uses(&mut self, stmt: &Value) {
        let before = self.captures_before();
        if let Some(early) = self.callee_argument_uses(stmt) {
            // This frame's own disturbances keep the coarse order, and every use counts
            // after them; the callee's comes after the uses its arguments read.
            self.disturb_parts(stmt, false);
            self.captures_shaken(before);
            self.note_uses(stmt, &HashMap::default());
            let before = self.captures_before();
            self.disturb_callees(stmt);
            self.captures_shaken(before);
            self.note_uses(stmt, &early);
        } else {
            self.disturb(stmt);
            self.captures_shaken(before);
            // Reading or writing a shaken view is what makes the disturbance matter.
            self.note_uses(stmt, &HashMap::default());
        }
    }

    /// The growths in `stmt` shake the views deeper than their containers.  @C191 — in the
    /// re-aim mode a link the statement can be followed past stays open, and the statement is
    /// remembered as one it may be bound again after.
    fn disturb_grown(&mut self, stmt: &Value) {
        // @C190 — an insert whose walk's loop variable is re-aimed beside it (`(I-Item)`):
        // the loop variable keeps the state it had, as for a proved removal.
        let spared = self.states_of(self.proven.spared_by(stmt, self.data).unwrap_or_default());
        // @PLN236 C13 step 1 — a link an insert in its block is followed past keeps its state.
        let followed = self.followable_insert_links(stmt);
        let before: Vec<ViewState> = followed
            .iter()
            .map(|(v, _)| (*v, self.shaken.get(v).copied(), self.out.get(v).copied()))
            .collect();
        self.disturb_grown_all(stmt);
        if let Some(r) = self.reaim.as_mut()
            && let Some(at) = r.inserts.get(&std::ptr::from_ref(stmt)).map(|i| i.block)
        {
            for (e, keep) in &followed {
                r.follow_removal(at, *e, true, *keep);
            }
        }
        self.restore_states(spared.into_iter().chain(before));
    }

    /// [`Self::disturb_grown`] for every view, the spared ones included.
    fn disturb_grown_all(&mut self, stmt: &Value) {
        let kept = self.hold_followed(stmt);
        for (place, at) in grown_containers(stmt, self.data, self.function, self.database) {
            self.shake_deeper_through_views(
                place,
                at.depth,
                at.index,
                ViewCause::Grown,
                Some(at.deepest),
            );
        }
        self.release_followed(kept);
    }

    /// The links a growth in `stmt` leaves open ([`Self::followable_links`]), each with what
    /// the walk knew of it before the growth.
    fn hold_followed(&self, stmt: &Value) -> Vec<Followed> {
        self.followable_links(stmt)
            .iter()
            .map(|(v, after)| {
                (
                    *v,
                    *after,
                    self.shaken.get(v).copied(),
                    self.out.get(v).copied(),
                )
            })
            .collect()
    }

    /// After the growth: each link [`Self::hold_followed`] kept is open again as it was, and
    /// waits for a use to confirm its re-bind after the growth.
    fn release_followed(&mut self, before: Vec<Followed>) {
        for (view, after, shaken, out) in before {
            if self.shaken.get(&view).copied() == shaken {
                continue;
            }
            match shaken {
                Some(d) => self.shaken.insert(view, d),
                None => self.shaken.remove(&view),
            };
            match out {
                Some(d) => self.out.insert(view, d),
                None => self.out.remove(&view),
            };
            if let Some(r) = self.reaim.as_mut() {
                r.pending.entry(view).or_default().push(after);
            }
        }
    }

    /// @C191 — the links a growth in `stmt` may leave open in the re-aim mode: bound by a pure
    /// projection, not ended by any event yet, not named by `stmt`, which a block holds, whose
    /// every growth is an append, and not the loop's edge, whose growth comes before uses of
    /// the next turn.
    ///
    /// Each with the statement its re-bind goes after: `stmt` itself, or for a link bound by
    /// key the filing of the keyed add `stmt` claims for ([`super::link_reaim::keyed_follow`]).
    fn followable_links(&self, stmt: &Value) -> Vec<(u16, *const Value)> {
        let Some(r) = self.reaim.as_ref() else {
            return Vec::new();
        };
        if self.loop_edge != 0 || !r.placeable.contains(&std::ptr::from_ref(stmt)) {
            return Vec::new();
        }
        let appends = super::link_reaim::appends_only(stmt, self.data);
        let mut named = HashSet::default();
        stmt.walk(&mut |n| {
            if let Value::Var(x) = n {
                named.insert(*x);
            }
        });
        r.binds
            .iter()
            .filter(|(e, _)| !named.contains(*e) && !self.shaken.contains_key(*e))
            .filter_map(|(e, bind)| {
                if super::link_reaim::literal_key_read(&bind.rhs, self.data).is_some() {
                    let db = self.database?;
                    super::link_reaim::keyed_follow(r, stmt, *e, bind, self.data, db)
                        .map(|after| (*e, after))
                } else {
                    appends.then_some((*e, std::ptr::from_ref(stmt)))
                }
            })
            .collect()
    }

    /// @PLN236 C13 step 5 — the links a removal in `stmt` is followed past in the re-aim mode:
    /// `stmt` is one removal by position from the vector a link names an element (or a field of one) of, by
    /// a bind in the same block with no copied local, not ended by any event yet and not named
    /// by `stmt`, of a kind [`super::link_reaim::follows_move`] lets follow a removal.  The
    /// rewrite then moves the link's position beside the removal, or keeps its element
    /// (`link_reaim::rewrite_program`).
    fn followable_removal_links(&self, stmt: &Value) -> Vec<(u16, super::link_reaim::Keep)> {
        let Some((container, j)) = super::link_reaim::removal_container(stmt, self.data) else {
            return Vec::new();
        };
        let mut named = HashSet::default();
        stmt.walk(&mut |n| {
            if let Value::Var(x) = n {
                named.insert(*x);
            }
        });
        self.followable_move_links(std::ptr::from_ref(stmt), &named, container, Some(j))
    }

    /// @PLN236 C13 step 1 — the links an insert in `stmt` is followed past in the re-aim mode:
    /// `stmt` is one insert by position into the vector a link names an element (or a field of one) of, by the
    /// same conditions as a removal's ([`Self::followable_move_links`]).  An insert takes no
    /// element, so an element that owns a droppable follows it too.
    /// The walk meets the claim, one statement of the `#insert` block; the block is the
    /// statement in the bind's block or one under it, and the locals it reads are its whole
    /// body's.
    fn followable_insert_links(&self, stmt: &Value) -> Vec<(u16, super::link_reaim::Keep)> {
        let Some(container) = super::link_reaim::insert_claim_container(stmt, self.data) else {
            return Vec::new();
        };
        let Some(at) = self
            .reaim
            .as_ref()
            .and_then(|r| r.inserts.get(&std::ptr::from_ref(stmt)))
        else {
            return Vec::new();
        };
        let named: HashSet<u16> = at.reads.iter().copied().collect();
        self.followable_move_links(at.block, &named, container, None)
    }

    /// The links a move of the elements of `container` by the statement at `stmt` is followed
    /// past: bound in the same block or one under it with no copied local, not ended by any
    /// event yet and not among `named` (the locals the statement reads), to an element of
    /// `container`, a record field of one or its own vector or text field, each with what it
    /// keeps where the move takes its element ([`super::link_reaim::follows_move`]).  `takes`:
    /// the position a removal takes, `None` for an insert.
    fn followable_move_links(
        &self,
        stmt: *const Value,
        named: &HashSet<u16>,
        container: &Value,
        takes: Option<&Value>,
    ) -> Vec<(u16, super::link_reaim::Keep)> {
        let Some(r) = self.reaim.as_ref() else {
            return Vec::new();
        };
        if self.loop_edge != 0 || !r.placeable.contains(&stmt) {
            return Vec::new();
        }
        let container_tp = match container.unspan() {
            Value::Var(c) => Some(self.function.tp(*c)),
            _ => None,
        };
        let links: HashSet<u16> = r.binds.keys().chain(r.moved.keys()).copied().collect();
        let mut out: Vec<(u16, super::link_reaim::Keep)> = links
            .into_iter()
            .filter_map(|e| r.followable_bind(e).map(|(bind, moved)| (e, bind, moved)))
            .filter(|(e, bind, _)| {
                !named.contains(e)
                    && !self.shaken.contains_key(e)
                    && bind.saved.is_empty()
                    && r.under_bind(bind, stmt)
                    && super::link_reaim::element_container(&bind.rhs, self.data)
                        .is_some_and(|c| c.unspan() == container.unspan())
            })
            .filter_map(|(e, bind, moved)| {
                let first = !moved && r.same_block_at(bind, stmt);
                super::link_reaim::follows_move(
                    self.function,
                    e,
                    &bind.rhs,
                    container_tp,
                    self.data,
                    takes,
                    first,
                )
                .map(|k| (e, k))
            })
            .collect();
        out.sort_unstable_by_key(|(e, _)| *e);
        out
    }

    /// @C191 — an arm of an `if` starts from the binds before it.
    fn reaim_arm_start(
        &mut self,
        before: Option<&std::collections::HashMap<u16, super::link_reaim::Bind>>,
    ) {
        if let (Some(r), Some(b)) = (self.reaim.as_mut(), before) {
            r.binds.clone_from(b);
        }
    }

    /// @C191 — after a statement: the binds it ends or records (`Reaim::after_statement`).
    fn reaim_after(&mut self, stmt: &Value) {
        let Some(mut r) = self.reaim.take() else {
            return;
        };
        let open: HashSet<u16> = self.open.iter().flatten().map(|(v, _, _)| *v).collect();
        r.after_statement(stmt, self.function, self.data, &|v| open.contains(&v));
        self.reaim = Some(r);
    }

    /// loft#2349 — the variable reads that sit inside the arguments of the ONE call in
    /// `stmt` that disturbs through its parameters, counted per variable, for the arguments
    /// whose value cannot carry a view into the callee: a scalar parameter (a value in a
    /// register, never a place — a `&` parameter is excluded), or a record literal, which
    /// builds a fresh record of its own and copies every field into it.  Those reads are
    /// complete before the callee runs.
    ///
    /// `None` — the statement keeps [`Self::leaf`]'s coarse order — when no call or more than
    /// one disturbs (a read in the second call's arguments follows the first call), or when
    /// the statement holds a loop (an argument read on the next turn follows this turn's
    /// call).  Every other argument shape answers nothing: the view itself, a projection of
    /// it, a text built from it, a call that may hand back a view of it — each may reach the
    /// callee still naming the container's storage, so a read there stays a use across the
    /// callee's disturbance.  Answering too little only keeps a copy; answering too much
    /// would let a view the callee holds read moved storage.
    ///
    /// "Disturbs" is every event [`Self::disturb_callees`] shakes — the one predicate
    /// [`Self::call_disturbs_below`] — so a second disturbing call can never go uncounted while
    /// its shake still lands after the reads this discounts.
    fn callee_argument_uses(&self, stmt: &Value) -> Option<HashMap<u16, usize>> {
        let data = self.data;
        let mut calls = 0usize;
        let mut has_loop = false;
        let mut early: HashMap<u16, usize> = HashMap::default();
        stmt.walk(&mut |v| match v {
            Value::Loop(_) => has_loop = true,
            Value::Call(d, args)
                if self.call_disturbs_below(*d, args) || self.call_writes_below(v) =>
            {
                calls += 1;
                for (i, arg) in args.iter().enumerate() {
                    if argument_cannot_carry_a_view(data, *d, i, arg) {
                        arg.walk(&mut |a| {
                            if let Value::Var(x) = a {
                                *early.entry(*x).or_default() += 1;
                            }
                        });
                    }
                }
            }
            Value::CallRef(fv, args) => {
                if let Some(&d) = self.fnref_targets.get(fv).filter(|&&d| d != u32::MAX) {
                    if self.call_disturbs_below(d, args) || self.call_writes_below(v) {
                        calls += 1;
                        for (i, arg) in args.iter().enumerate() {
                            if argument_cannot_carry_a_view(data, d, i, arg) {
                                arg.walk(&mut |a| {
                                    if let Value::Var(x) = a {
                                        *early.entry(*x).or_default() += 1;
                                    }
                                });
                            }
                        }
                    }
                } else {
                    calls += 2;
                }
            }
            _ => {}
        });
        (calls == 1 && !has_loop && !early.is_empty()).then_some(early)
    }

    /// Does a call to `d` with `args` disturb anything one frame down — the events
    /// [`Self::disturb_callees`] shakes for: a growth or removal through a parameter
    /// ([`DisturbedParams`]), a removal through a `&` argument (the cross-frame set), or a `&`
    /// argument the callee reassigns ([`reassigned_ref_params`]).  Over-answering only keeps a
    /// statement in [`Self::leaf`]'s coarse order; under-answering would let a disturbance go
    /// uncounted, so every source is asked.  A write through an argument, the copy rule's
    /// event, is the other half ([`Self::call_writes_below`]): every caller asks both.
    fn call_disturbs_below(&self, d: u32, args: &[Value]) -> bool {
        self.disturbed.is_some_and(|m| m.contains_key(&d))
            || self.cross_frame.is_some_and(|m| m.contains_key(&d))
            || (self.data.loft_defined(d)
                && reassigned_of(self.data, &self.reassigned, d)
                    .iter()
                    .any(|i| {
                        args.get(usize::from(*i))
                            .is_some_and(|a| matches!(peel_stack_ref(a, self.data), Value::Var(_)))
                    }))
    }

    /// `@FR-B-Copy` — does the call `n` write through one of its own arguments, the event
    /// [`Self::shake_written_by_calls`] shakes the plain binds for?  The second half of the
    /// predicate [`Self::call_disturbs_below`] states: a write through is a callee's shake too,
    /// so its call takes loft#2349's order, the scalar reads its arguments complete before
    /// the callee runs counted ahead of its write.  Left out, a plain bind read only in the
    /// call's own arguments (`edge_set_mat(marks, e.qa, …)`) counted as read AFTER the write,
    /// and was copied for nothing.  Off with the copy rule, which is the only reader of the
    /// event; `LOFT_NO_WRITE_CALL_ORDER=1` leaves the call in the coarse order.
    fn call_writes_below(&self, n: &Value) -> bool {
        self.copy_rule.is_some()
            && !crate::env_once!(std::env::var_os("LOFT_NO_WRITE_CALL_ORDER").is_some())
            && (!self.closure_written.is_empty() && self.call_reaches_a_closure(n)
                || self.runs_foreign_code_here(n)
                || !crate::use_analysis::call_written_roots(n, self.data, &mut HashMap::default())
                    .is_empty())
    }

    /// What a `Set` does to the walk's state once its VALUE has been accounted for — the last
    /// of [`Self::leaf`]'s three steps, and the only one a value-branch `Set` still owes after
    /// its arms have been walked in their own order.
    ///
    /// A `Set` REPLACES whatever the slot held, so the old binding's troubles end here and a
    /// view bound by this statement is live from here on.  Recorded LAST, so a statement that
    /// re-establishes a container and binds a view of the NEW value does not mark the fresh
    /// view against its own establishment.
    /// `@FR-B-Ref-Write`, `@FR-B-OutOfLine` — `stmt` is the relink after a whole write
    /// through a link to an out-of-line field (`Parser::slot_link_whole_write`: the write into
    /// the slot temp, then `n = OpRefFromChildRec(slot)`): the link re-reads the slot it was
    /// bound through, and nothing set that slot since.  A bind and a re-point set the slot
    /// first.  The link `n`, which this statement uses and does not re-bind.
    fn link_relink(&self, stmt: &Value) -> Option<u16> {
        if crate::env_once!(std::env::var_os("LOFT_NO_LINK_RELINK_USE").is_some()) {
            return None;
        }
        let Value::Set(n, rhs) = stmt.unspan() else {
            return None;
        };
        let Value::Call(d, args) = rhs.unspan() else {
            return None;
        };
        let [Value::Var(s)] = args.as_slice() else {
            return None;
        };
        (self.data.def(*d).name() == "OpRefFromChildRec"
            && !self.function.is_compiler_generated(*n)
            && self.function.is_compiler_generated(*s)
            && !self.slots_set.contains(s)
            && self.open.iter().flatten().any(|(view, _, _)| view == n))
        .then_some(*n)
    }

    fn record_target(&mut self, stmt: &Value) {
        self.record_target_at(stmt);
        self.stepped = None;
    }

    /// Keep the place `v` names before its rebind clears it ([`Self::stepped`]).
    fn note_stepped(&mut self, v: u16) {
        let before: Vec<(u16, u32)> = self
            .open
            .iter()
            .flatten()
            .filter(|(view, c, _)| *view == v && *c != v)
            .map(|(_, c, f)| (*c, *f))
            .collect();
        self.stepped = (!before.is_empty()).then(|| {
            (
                v,
                before,
                self.view_depth.get(&v).copied().unwrap_or(0),
                self.view_index.get(&v).copied(),
            )
        });
    }

    /// A new bind of `v`: nothing the walk knows of the value before it holds after it.
    fn forget_view(&mut self, v: u16) {
        self.shaken.remove(&v);
        self.maybe_own.remove(&v);
        self.written.remove(&v);
        self.note_stepped(v);
        for (i, frame) in self.open.iter_mut().enumerate() {
            let held = frame.len();
            frame.retain(|(view, _, _)| *view != v);
            if frame.len() != held {
                self.ended_below = self.ended_below.min(i);
            }
        }
        // Re-read per bind, exactly as `view_keys` is: a slot rebound from an element
        // read must not keep an earlier bind's whole-container answer (loft#1543).
        self.whole_container.remove(&v);
        self.variable_links.remove(&v);
        self.view_depth.remove(&v);
        self.view_index.remove(&v);
        self.read_from.remove(&v);
    }

    /// A bind of `v` starts it anew for the captures the walk keeps, at the place `rhs` names.
    fn begin_capture(&mut self, v: u16, rhs: &Value) {
        if self.keeps.is_some() {
            let at = self.inner_offset(rhs);
            if let Some(k) = self.keeps.as_mut() {
                k.ended.remove(&v);
                k.inner.insert(v, at);
            }
        }
    }

    /// A bind of `v` starts it anew: what the walk knew of its old value goes.
    fn begin_name(&mut self, v: u16, rhs: &Value) {
        self.forget_view(v);
        self.begin_capture(v, rhs);
        self.note_tuple_name(v, rhs);
    }

    /// The places that `v` views once it is bound to `rhs`.
    fn bound_places(&self, v: u16, rhs: &Value) -> Vec<(ParamPlace, u8)> {
        let mut places = value_view_places_depth(rhs, self.data, self.function);
        let keeps = self.keeps.is_some();
        if places.is_empty() && self.function.text_payload_views.contains(&v) {
            places.extend(text_payload_place(rhs, self.data, self.function, keeps));
        }
        // `@FR-P-Cap-View`, `@FR-L-CapHeap` — in a closure a `match` reads a captured variable
        // into its subject's temp, and a `&` parameter is handed one: that temp is the variable,
        // so what it reads and what is written through it lie there.
        if places.is_empty() && keeps && self.function.is_hidden_container(v) {
            let place = crate::use_analysis::captured_place(self.data, rhs);
            places.extend(place.map(|place| (place, 0)));
        }
        places
    }

    fn record_target_at(&mut self, stmt: &Value) {
        let relink = self.link_relink(stmt);
        if let Value::Set(v, rhs) = stmt.unspan() {
            if self.function.is_compiler_generated(*v) {
                self.slots_set.insert(*v);
            } else if let Value::Call(_, args) = rhs.unspan()
                && let [Value::Var(s)] = args.as_slice()
            {
                self.slots_set.remove(s);
            }
            // A relink binds nothing: the link still names the place it named.
            if relink.is_some() {
                return;
            }
            // A write through a place link (local or `&` parameter) binds nothing: the link still
            // names the place it named, so its open view and any shake of it stand (`note_uses`
            // saw the write).
            if matches!(self.function.tp(*v).base(), Type::RefVar(_))
                && !link_set_repoints(self.data, self.function, *v, rhs)
            {
                return;
            }
            self.begin_name(*v, rhs);
            // Through `base()`: a nullable `S?` view is the same storage behind a
            // nullability marker (@FR-L-Null), so it is at risk exactly as its dense twin is.
            //
            // A COLLECTION-typed view is here too, because `@FR-B-View-Depth` makes an index
            // read a view "whatever the element type" and the materialise arm now has a
            // collection case (loft#1377): the record path strips the container dep and lets
            // the BIND copy, which for a collection is decided at PARSE time and cannot hear
            // a scope-pass strip, so the copy is emitted here instead.
            //
            // A bare `&` link to a whole VARIABLE is not recorded either, and that is
            // `base_container_var`'s doing rather than this list's: it answers `None` unless
            // the right-hand side is a PROJECTION, so `pe = &e` names no container while
            // `pw = &w[0]` names `w`.  That is the in-versus-to distinction `(B-Ref-Alias)`
            // needs, and it lives in one place.
            //
            // ⚠ That answer does not reach a link to a whole container held in a FIELD:
            // `pd = &w.data` IS a projection, so it names `(w, off_data)` — the same place
            // `w.data[0]` names — and the distinction has to be drawn one level finer.  It is
            // drawn below, on `Self::whole_container`, and spent at the shake rather than here:
            // such a link must still be shaken by a REASSIGNMENT of `w`, which is the one
            // disturbance that leaves its slot with nothing to point at (loft#1543).
            // ⚠ THESE TWO TESTS ANSWER DIFFERENT QUESTIONS, AND BOTH ARE LOAD-BEARING.  The
            // type list says WHICH BINDINGS CAN BE VIEWS AT ALL; `value_view_place` says
            // WHICH PLACE a value views.  They were widened for different defects, on
            // different branches, and met here at a cherry-pick — so the pairing reads as an
            // accident of adjacency in the history and is not one.  Narrowing either silently
            // un-fixes a shipped defect, and none of them fails loudly:
            //
            //   * drop `Type::Vector` (or the `.base()` that reaches it through a `τ?`) and a
            //     COLLECTION view is never named, which is loft#1377 and loft#1399 — the
            //     latter answers correctly on `--native` either way, so the interpreter goes
            //     quietly wrong on one backend only;
            //   * drop `value_view_place` back to `base_container_place` and a BRANCH-valued
            //     binding names no container — which costs loft#1396 AND loft#1399, since the
            //     latter's binding is branch-valued too, and a `??`-DISCHARGED projection names
            //     none either, which is loft#1401.
            //
            // Both narrowings were MEASURED rather than reasoned, by making each one and
            // running the guards: dropping `Type::Vector` fails
            // `1377-a-collection-typed-element-view-materialises-too` and
            // `a-collection-projection-arm-of-a-branch-materialises` while loft#1396's guard
            // stays green; dropping the namer fails loft#1396's guard AND loft#1399's, because
            // a branch-valued binding is not named at all without it.
            //
            // Naming and copy have to land together — a named binding whose deps are stripped
            // with no emitter copy owns a store it only views (loft#778's class), which is why
            // widening the type list ALONE was measured unsound.  The guards for those three
            // issues are this line's regression net; nothing names the pairing itself, so it
            // is named here.  `binding-history.md` D-bind-23 carries the history.
            // A binding the loop ITERATES is not materialised: the iteration depends on its
            // identity, so a store of its own makes the loop walk a COPY while the body's
            // `#remove` empties the original — which does not terminate.  Measured: once a
            // removal reached through a FIELD became a disturbance (`D-bind-26`),
            // `for e in d.items { e#remove; }` shook the loop's own source temp — a view of
            // `(d, off_items)` by every test this walk applies — and `903-loop-remove` went
            // from 0.06s to a 300s corpus timeout.
            //
            // ⚠ The obvious wider rule is WRONG here, and was measured wrong: *"a view the
            // author cannot name"* excludes a `match` PAYLOAD binding too, which the parser
            // renames to `_mv_<field>_N` and which the author very much wrote — so
            // `a-payload-binding-warns-when-its-subject-is-given-another-variant` read its
            // subject's new variant.  The fact belongs on the variable the lowering created,
            // not on the shape of its name.
            // A `&` link to a SCALAR or TEXT place (`c = &v[1]`, `c = &o.v[0].n`, `t = &o.s`) is
            // a view by the same relation a record `&` link is: it holds the place's `DbRef`,
            // and a growth or removal moves the element under it.  `(B-Ref-Reshape)` keys on
            // that aliasing relation, not on the element type, so it opens here too.  A link to
            // a LOCAL (`c = &x`) names no container — `value_view_places_depth` answers nothing for
            // `OpCreateStack` — so it opens nothing.  The materialise side never meets one:
            // an `&` link is refused at the disturbance rather than copied.
            // A `text` PAYLOAD binding whose writes are mirrored into its subject's field
            // (#673) is a view of that field on the same terms: the mirror is its write-through,
            // and `(B-View)` ends it where the subject is disturbed (loft#1665).
            if !self.function.is_iteration_source(*v)
                && (matches!(
                    self.function.tp(*v).base(),
                    Type::Reference(_, _) | Type::Enum(_, true, _) | Type::Vector(_, _)
                ) || is_place_link(self.function, *v)
                    || self.function.text_payload_views.contains(v)
                    || self.function.group_write_views.contains_key(v)
                    || keyed_payload_view(self.function, *v)
                    // A keyed `&` link (`a = &o.h`) is a view on the same terms as the vector
                    // one, and was never opened here, so reassigning `o` left it following the
                    // NEW value where `@FR-B-Ref-Reshape` refuses the program.  The
                    // refusal reads `is_amp_container_link` too; the materialise does not copy
                    // it — it is not a `keyed_views` binding.
                    || (crate::parser::vectors::is_keyed(self.function.tp(*v))
                        && self.function.is_amp_container_link(*v))
                    || (self.keeps.is_some()
                        && super::capture_keep::views_a_place(self.function, *v)))
            {
                // The view belongs to the frame that owns its VARIABLE. Re-binding an outer
                // local inside a nested block gives a view that outlives the block, and
                // dropping it at the block's close is what let loft#1184 through: `a =
                // w.inner` in a loop body, `w = Outer{inner: a}` on the next turn.
                let depth = self.bound_at.get(v).copied().unwrap_or(self.open.len());
                let idx = depth.min(self.open.len()).saturating_sub(1);
                // `(B-Disturb)` ends the place a view names when its CONTAINER is disturbed,
                // and a chain of views names one place however many statements it is spelled
                // over.  `base_container_place` resolves a chain inside ONE expression
                // (`dv.tiles.proto` names `dv`); split through a local it does not —
                // `t = dv.tiles; prev = t.proto` recorded `prev` as a view of `t`, so
                // reassigning `dv` shook `t` and left `prev` reading the new value, on both
                // backends and with nothing said, where the one-expression spelling
                // materialises and says so (loft#1393).  Resolve through the views already
                // open, which is the same walk one level out.
                // One entry per PLACE the value can name.  The frame already holds a
                // `(view, container, field)` triple per pair, so a binding that views two
                // containers is two entries and `shake_places` matches either — no new shape,
                // and `record_target`'s own `retain` clears them all when the slot is rebound.
                // loft#1460 — the key this view names, when it names a literal one.  Read
                // from the SAME `OpGetRecord` reader the removal side uses, and re-read on
                // every rebind (the `retain` above already dropped the old entry), so a slot
                // rebound from a computed key cannot keep an earlier bind's literal.
                match get_record_literal_keys(rhs, self.data) {
                    Some(keys) => {
                        self.view_keys.insert(*v, keys);
                    }
                    None => {
                        self.view_keys.remove(v);
                    }
                }
                // `(B-Ref-Alias)`'s in-versus-to distinction, one level finer than the
                // `pe = &e` case the comment above describes: `d = &cv.data` is a reference
                // TO the container, where `e = &cv.data[0]` is one INTO it.  Both name the
                // place `(cv, off_data)` — a place is one variable and one field offset — and
                // `(B-Disturb)`'s growth tells them apart: it moves every ELEMENT, ending the
                // second, while it only repoints the field SLOT the first re-reads.
                //
                // Only a `&` link and a payload binding are entered here.  The REASSIGNMENT this
                // map stands out for is the one event a view at its container's own depth
                // meets; a growth, removal or rebuild ends only the views deeper than the
                // container ([`Self::view_depth`]), so a PLAIN whole-collection view off a loop
                // variable (`for b in bv { c = b.vecf; b.vecf += [9] }`) keeps its alias and
                // sees the growth, as `c = o.inner.v` and `a = vv[0]` do.
                // A `match` PAYLOAD binding (`_mv_<field>`) is the other reference TO a
                // container: the parser routes a write through it to the payload's own field
                // (`items += [x]` appends to `e.items`), so it re-reads that slot exactly as a
                // `&` link does, and the growth its own append causes must not end it.  Ended
                // there, it was materialised, the append landed in the payload and every read
                // of `items` saw the copy — `len(items)` answered 1 after `items += [121]` for a
                // fused push into a variant's vector (the unfused append happened to be spared
                // because its field NUMBER could not be placed on the enum's type).
                self.note_variant_view(*v, rhs);
                let payload_view = self.function.label(*v).starts_with("_mv_");
                if (self.function.is_amp_container_link(*v) || payload_view)
                    && let Some((place, false)) =
                        crate::use_analysis::view_source_place_indexed(self.data, rhs)
                {
                    self.whole_container.insert(*v, place);
                }
                let places = self.bound_places(*v, rhs);
                if places.is_empty() {
                    self.inherit_linked_view(*v, idx, rhs);
                    self.open_const_view(*v, idx);
                }
                if self.bound_at.get(v).is_some_and(|d| *d < self.open.len()) {
                    self.read_from
                        .insert(*v, places.iter().map(|((c, _), _)| *c).collect());
                }
                self.note_walk_copy(*v, rhs, &places);
                let mut deepest: Option<u8> = None;
                let mut index = crate::use_analysis::root_element_index(self.data, rhs);
                for ((container, field), elems) in places {
                    let (container, field) = match self.tuple_names.get(&container) {
                        Some(&named) => (named, ANY_FIELD),
                        None => (container, field),
                    };
                    let mut owned_hops = Vec::new();
                    let ((container, field), outer, outer_index) =
                        self.resolve_view_root(container, field, &mut owned_hops);
                    for (hop, hop_field) in owned_hops {
                        if !self.open[idx].contains(&(*v, hop, hop_field)) {
                            self.open[idx].push((*v, hop, hop_field));
                        }
                    }
                    let d = elems.saturating_add(outer);
                    deepest = Some(deepest.map_or(d, |m| m.max(d)));
                    if let Some(i) = outer_index {
                        index = i;
                    }
                    if !self.open[idx].contains(&(*v, container, field)) {
                        self.open[idx].push((*v, container, field));
                    }
                }
                if let Some(d) = deepest {
                    self.view_depth.insert(*v, d);
                }
                if let Some(i) = index {
                    self.view_index.insert(*v, i);
                }
                self.note_plain_bind(*v, rhs);
            }
        }
    }

    /// `@FR-B-Copy`, `@FR-P-Cap-View` — a destructure and a tuple pattern read the members off a
    /// second name for the tuple (`__ref_N = t; a = __ref_N.0`): a member read there is a place
    /// inside `t`, so a write of `t` or of a member of it ends the binding's view.
    fn note_tuple_name(&mut self, v: u16, rhs: &Value) {
        self.tuple_names.remove(&v);
        if !self.function.is_compiler_generated(v)
            || !matches!(self.function.tp(v).base(), Type::Tuple(_))
            || crate::keys::tuple_name_unread()
        {
            return;
        }
        if let Value::Var(t) | Value::TupleGet(t, _) = rhs.unspan() {
            let named = self.tuple_names.get(t).copied().unwrap_or(*t);
            self.tuple_names.insert(v, named);
        }
    }

    /// `@FR-B-Copy`, `@FR-H-ShortRef` — the innermost block closes: a plain bind of a variable
    /// declared outside it, read out of a store that ends with it (`x = k.sub[0]` for the item
    /// `k` of a list a call built), names nothing afterwards.  Its next use takes the copy at
    /// the bind.  A `&` link into a walk's own copy (`@FR-I-Replace`) ends the same way, and has
    /// no copy to take: its next use is refused (`@FR-B-Ref-Reshape`, `reshape_refusals`).
    fn end_inner_stores(&mut self) {
        if crate::keys::inner_store_view_kept() {
            return;
        }
        let closing = self.open.len();
        let mut ended: Vec<(u16, u16)> = Vec::new();
        for (v, _, _) in self.open[..closing - 1].iter().flatten() {
            let link = self.function.is_amp_link(*v)
                || is_place_link(self.function, *v)
                || self.function.is_amp_container_link(*v);
            if self.shaken.contains_key(v) {
                continue;
            }
            let from = if link {
                self.walk_copy_ending(*v, closing)
            } else if self.plain_binds.contains(v) {
                self.inner_store_of(*v, closing, 0)
            } else {
                None
            };
            if let Some(from) = from {
                ended.push((*v, from));
            }
        }
        for (v, from) in ended {
            // A link's place is gone, as under a new value of its container; a plain bind copies.
            let cause = if is_walk_copy_var(self.function, from) {
                ViewCause::Reassigned
            } else {
                ViewCause::Written
            };
            let d = self.copy_disturbance(cause, from);
            self.shaken.insert(v, d);
            self.store_ended = true;
        }
    }

    /// Variable `v` is bound to a place in, or to the variable of, each of `places` or `rhs`:
    /// note the walk's own copy its value lies in, as what it was read from.
    fn note_walk_copy(&mut self, v: u16, rhs: &Value, places: &[((u16, u32), u8)]) {
        let named = match rhs.unspan() {
            Value::Var(r) => Some(*r),
            _ => None,
        };
        let mut copies: Vec<u16> = Vec::new();
        for r in places.iter().map(|((c, _), _)| *c).chain(named) {
            if r >= self.function.count() {
                continue;
            }
            let known = self.read_from.get(&r).into_iter().flatten().copied();
            for c in std::iter::once(r)
                .chain(self.function.tp(r).depend())
                .chain(known)
            {
                if c != v && is_walk_copy_var(self.function, c) && !copies.contains(&c) {
                    copies.push(c);
                }
            }
        }
        if !copies.is_empty() {
            self.read_from.entry(v).or_default().extend(copies);
        }
    }

    /// The walk's own copy that `v` was read from and that ends with the block being closed.
    fn walk_copy_ending(&self, v: u16, closing: usize) -> Option<u16> {
        self.read_from.get(&v)?.iter().copied().find(|c| {
            is_walk_copy_var(self.function, *c)
                && self.bound_at.get(c).is_some_and(|d| *d >= closing)
        })
    }

    /// The variable of the block at depth `closing` that `v` reads out of, where its store ends
    /// with the block.
    fn inner_store_of(&self, v: u16, closing: usize, hops: u8) -> Option<u16> {
        self.read_from.get(&v)?.iter().copied().find_map(|c| {
            if self.bound_at.get(&c).is_some_and(|d| *d >= closing) {
                self.ends_with_block(c, closing, &mut Vec::new())
                    .then_some(c)
            } else if c != v && hops < 16 {
                self.inner_store_of(c, closing, hops + 1)
            } else {
                None
            }
        })
    }

    /// Does the store `c` names end with the block at depth `closing`: is it neither an
    /// argument's, a constant's, nor that of a variable the author declared outside?
    fn ends_with_block(&self, c: u16, closing: usize, seen: &mut Vec<u16>) -> bool {
        if seen.contains(&c) {
            return false;
        }
        seen.push(c);
        let f = self.function;
        if f.is_argument(c) || f.const_views.contains(&c) {
            return false;
        }
        if !f.is_compiler_generated(c) && self.bound_at.get(&c).is_none_or(|d| *d < closing) {
            return false;
        }
        let deps = f.tp(c).depend();
        deps.iter().all(|d| *d == c)
            || deps
                .iter()
                .any(|d| *d != c && self.ends_with_block(*d, closing, seen))
    }

    /// `@FR-B-View-Base` — a value read out of a top-level constant (`p = PTS[0]`) is a
    /// projection off a borrowed base, the constant store, and binds as any projection does.
    /// Its IR root is the `OpConstRef` call, which names no variable, so no place reaches it;
    /// the anchor its deps name (`Function::const_views`) stands for the base.  Nothing can
    /// disturb a constant, so the copy rule's own events (a write through the bind, an identity
    /// comparison) are the ones that reach such a view.
    fn open_const_view(&mut self, v: u16, idx: usize) {
        for anchor in self.function.tp(v).depend() {
            if self.function.const_views.contains(&anchor)
                && !self.open[idx].contains(&(v, anchor, ANY_FIELD))
            {
                self.open[idx].push((v, anchor, ANY_FIELD));
            }
        }
    }

    /// `@FR-B-Copy` — [`plain_bind`] for this walk's function.
    fn is_plain_bind(&self, v: u16, rhs: &Value) -> bool {
        plain_bind(self.function, v, rhs)
    }

    /// Record a plain bind that was just opened as a view; one the function writes through takes
    /// its copy at once (`ViewCause::WrittenThrough`).
    fn note_plain_bind(&mut self, v: u16, rhs: &Value) {
        self.plain_binds.remove(&v);
        self.rebind_back(v);
        let Some(written_through) = &self.copy_rule else {
            return;
        };
        if !self.is_plain_bind(v, rhs) {
            return;
        }
        let Some(container) = self
            .open
            .iter()
            .flatten()
            .find(|(view, _, _)| *view == v)
            .map(|(_, c, _)| *c)
        else {
            return;
        };
        self.plain_binds.insert(v);
        if written_through.contains(&v)
            && crate::env_once!(std::env::var_os("LOFT_TRACE_DISTURB").is_some())
        {
            let d_nr = self.data.def_nr(&self.function.name);
            let (fname, file) = if d_nr == u32::MAX {
                (self.function.name.clone(), String::new())
            } else {
                let def = self.data.def(d_nr);
                (def.original_name().clone(), def.position.file.to_string())
            };
            eprintln!(
                "[copy-bind] {fname} `{}` written through, bound at {file}:{}",
                self.function.name(v),
                self.line
            );
        }
        if written_through.contains(&v) && !self.start_write_back(v, container, rhs) {
            let d = self.copy_disturbance(ViewCause::WrittenThrough, container);
            record_cause(&mut self.out, v, d);
        }
    }

    /// The record of a copy-rule event at the statement being walked.
    fn copy_disturbance(&self, cause: ViewCause, container: u16) -> Disturbance {
        Disturbance {
            cause,
            line: self.line,
            via: None,
            container,
            replaced: false,
            rebuilt_part: false,
            opaque: false,
            covers: false,
            provisional: self.loop_edge,
        }
    }

    /// May the call `n` run a closure built here: a call through a function value, or one handed
    /// a function value or a record that can hold one?  Errs toward yes, which costs a copy.
    fn call_reaches_a_closure(&self, n: &Value) -> bool {
        match n.unspan() {
            Value::CallRef(..) => true,
            Value::Call(d, args) if !self.data.def(*d).name().starts_with("Op") => {
                args.iter().any(|a| {
                    a.any_node(&mut |x| match x {
                        Value::FnRef(..) => true,
                        Value::Var(v) => {
                            let tp = self.function.tp(*v).peel_link().base();
                            matches!(tp, Type::Function(..)) || crate::data::holds_dbref(tp)
                        }
                        _ => false,
                    })
                })
            }
            _ => false,
        }
    }

    /// `@FR-B-Ref-Intro`, `@FR-B-Ref-Repoint`, `@FR-B-RefType-Return` — a link bound or re-pointed
    /// from another open link (`Set(p, OpVarRef/OpCreateStack(Var(src)))`, including
    /// `p = &r.cell_mut(0)` via `_plink_N` and `p = &b`) inherits every container place `src`
    /// currently holds open.
    ///
    /// A link has two spellings, and both are read here: `OpVarRef` / `OpCreateStack(Var(src))`
    /// (`hr = &h` on a record), and a bare `Var(src)` whose type says it views `src`
    /// (`bv = &buf` on a vector lowers to `bv = buf` with `bv: vector<T>["buf"]`, sharing the
    /// store).  A link to a heap local that has no open place of its own names that local's
    /// WHOLE place, at depth 0 — a reference TO the container, as `d = &cv.data` is — so a
    /// removal or growth written through either name ends the element views below it
    /// (`@FR-I-Write`: the route never matters).  Missing, `for s in bv { shrink(buf) }` kept
    /// `s` on the slot the removal shifted into (loft#2725's class, through a link).
    fn inherit_linked_view(&mut self, v: u16, idx: usize, rhs: &Value) {
        let src = match rhs.unspan() {
            Value::Call(d, args)
                if matches!(self.data.def(*d).name(), "OpVarRef" | "OpCreateStack") =>
            {
                let Some(Value::Var(src)) = args.first().map(Value::unspan) else {
                    return;
                };
                *src
            }
            // `@FR-B-Ref-Write` — a link to an out-of-line field kept through its slot temp
            // (`_slot_n = OpGetField(…)`, `n = OpRefFromChildRec(_slot_n)`): the link names
            // what the slot names, so a disturbance that ends the slot ends the link.
            Value::Call(d, args)
                if self.data.def(*d).name() == "OpRefFromChildRec"
                    && !crate::env_once!(std::env::var_os("LOFT_NO_LINK_RELINK_USE").is_some()) =>
            {
                let Some(Value::Var(src)) = args.first().map(Value::unspan) else {
                    return;
                };
                if !self.function.is_compiler_generated(*src) {
                    return;
                }
                *src
            }
            Value::Var(src)
                if self
                    .function
                    .tp(v)
                    .heap_dep()
                    .is_some_and(|deps| deps.contains(src)) =>
            {
                *src
            }
            _ => return,
        };
        let src = &src;
        if *src == v {
            return;
        }
        // `@FR-B-Ref-Repoint` — a link names no place inside ITSELF: a step through a slot cell
        // (`_slot_lk = OpSlotTag(lk.left)`, `lk = OpCreateStack(_slot_lk)`) reads the cell's
        // place off `lk`, and where `lk` viewed nothing the walk can follow (a link to a `&`
        // parameter), that place is `lk` itself.
        let mut copied: Vec<(u16, u32)> = self
            .open
            .iter()
            .flatten()
            .filter(|(w, c, _)| *w == *src && *c != v)
            .map(|(_, c, f)| (*c, *f))
            .collect();
        if copied.is_empty() {
            // A link to a `&` parameter (`lk = &t`, `t: &T`) names the record the parameter
            // reaches, as a link to a by-value one does: a later step through a slot cell is a
            // place inside it, not inside the link.
            let src_tp = match self.function.tp(*src).base() {
                Type::RefVar(inner) if self.function.is_argument(*src) => inner.as_ref(),
                tp => tp,
            };
            if !crate::data::holds_dbref(src_tp) || self.function.is_compiler_generated(*src) {
                return;
            }
            copied.push((*src, ANY_FIELD));
            self.whole_container.insert(v, (*src, ANY_FIELD));
            self.variable_links.insert(v);
            // `@FR-B-Disturb` — a link to the whole VARIABLE names the variable, at its own
            // depth: a write into one of its fields (`lk.left = leaf(k)`) ends what is below the
            // field, never the link.  Without a depth it read as the deepest view, and the first
            // field write through a link to a parameter ended the link.
            self.view_depth.insert(v, 0);
        }
        for (container, field) in copied {
            if !self.open[idx].contains(&(v, container, field)) {
                self.open[idx].push((v, container, field));
            }
        }
        if let Some(&d) = self.view_depth.get(src) {
            self.view_depth.insert(v, d);
        }
        if let Some(&i) = self.view_index.get(src) {
            self.view_index.insert(v, i);
        }
        if let Some(keys) = self.view_keys.get(src).cloned() {
            self.view_keys.insert(v, keys);
        }
        if let Some(&wc) = self.whole_container.get(src) {
            self.whole_container.insert(v, wc);
        }
        if self.maybe_own.contains(src) {
            self.maybe_own.insert(v);
        }
    }

    /// The container a view ultimately names, following views this walk has already opened.
    ///
    /// A view whose container is itself a view names a place inside the OUTER container, so a
    /// disturbance of that outer one ends it: `t = dv.tiles; prev = t.proto` makes `prev` a
    /// place inside `dv`, exactly as the single-expression `prev = dv.tiles.proto` does.  The
    /// FIELD is the one `base_container_place` gives that single expression: field runs on
    /// either side of a view that read no element ADD, and through an element view the outer
    /// place stands.  The second half of the answer is the element reads the followed views
    /// add, so the binding's [`Self::view_depth`] counts the whole chain.
    ///
    /// Bounded, and it stops at the first container that is not an open view: a view rebound
    /// to name a chain that leads back to itself would otherwise walk forever, and a lower
    /// bound is what this walk answers everywhere else.
    fn resolve_view_root(
        &self,
        mut container: u16,
        mut field: u32,
        owned_hops: &mut Vec<(u16, u32)>,
    ) -> ((u16, u32), u8, Option<Option<(u32, i32)>>) {
        let mut depth: u8 = 0;
        // The root index belongs to the FIRST element view followed, whose own entry is
        // already composed to the root; `None` here keeps the binding's own.
        let mut index: Option<Option<(u32, i32)>> = None;
        for _ in 0..16 {
            let stepped = self.stepped.as_ref().filter(|(s, _, _, _)| *s == container);
            let Some((outer, outer_field)) = self
                .open
                .iter()
                .flatten()
                .find(|(view, _, _)| *view == container)
                .map(|(_, c, f)| (*c, *f))
                .or_else(|| stepped.and_then(|(_, b, _, _)| b.first().copied()))
            else {
                return ((container, field), depth, index);
            };
            // Stop at a COMPILER-GENERATED container.  A vector local is bound to its own
            // backing store — `v = OpGetField(__vdb_1, 0, …)` — so it is an open "view" of a
            // local nothing in the program can disturb, and following it moved `c = &v[0]`
            // off `v` and onto `__vdb_1`: the `(B-Ref-Reshape)` refusal for `v.remove(2)`
            // under a live link then had no container to match and stopped firing.  A place
            // is only inside a container the author can reassign.
            // A match capture is the author's name for a view of the subject's place
            // (`@FR-P-Cap-View`), so a chain through one goes on to that place.
            let through_capture = self.function.is_capture(outer)
                && !crate::env_once!(std::env::var_os("LOFT_NO_NESTED_CAPTURE_VIEW").is_some());
            if outer == container || (self.function.is_hidden_container(outer) && !through_capture)
            {
                return ((container, field), depth, index);
            }
            // A container that is a view on some paths only also names its OWN place: on the
            // other paths it holds its store, and reassigning it ends what was read through it.
            // So does one whose bind copies.
            if self.may_hold_its_own(container) {
                owned_hops.push((container, field));
            }
            // Through a view that read no element (`t = o.inner`) the field runs ADD, as they
            // do inside one expression — `t.a` is the slot `off_inner + off_a` of `o` — so the
            // two spellings name one place.  Through an element view (`x = v[0]`) the inner
            // field is in the element's record, and the outer place stands.
            let outer_depth = match stepped {
                Some((_, _, d, _)) => *d,
                None => self.view_depth.get(&container).copied().unwrap_or(0),
            };
            field = if outer_depth == 0 {
                add_offset(outer_field, field)
            } else {
                outer_field
            };
            if outer_depth > 0 && index.is_none() {
                index = Some(match stepped {
                    Some((_, _, _, i)) => *i,
                    None => self.view_index.get(&container).copied(),
                });
            }
            depth = depth.saturating_add(outer_depth);
            container = outer;
        }
        ((container, field), depth, index)
    }

    /// Note where each variable is first BOUND, which is [`Self::leaf`]'s frame for a view of it.
    ///
    /// A `Set(v, Null)` is the hoisted declaration every ref- and text-typed local gets at
    /// function scope, not a binding, so it is not what owns the variable.
    fn note_binding_depth(&mut self, stmt: &Value) {
        if let Value::Set(v, rhs) = stmt.unspan()
            && !matches!(rhs.unspan(), Value::Null)
        {
            self.bound_at.entry(*v).or_insert(self.open.len());
        }
    }

    /// Mark every open view of one of `containers` as disturbed. Not a verdict yet — only a
    /// use after this point makes the view wrong, which is what separates one that is live
    /// across the disturbance from one that is already dead.
    fn shake(&mut self, containers: &HashSet<u16>, cause: ViewCause, via: Option<u32>) {
        if containers.is_empty() {
            return;
        }
        let places: HashSet<(u16, u32)> = containers.iter().map(|&c| (c, ANY_FIELD)).collect();
        self.shake_places(&places, cause, via);
    }

    /// [`Self::shake`] where the disturbance names a PLACE rather than a whole variable — a
    /// growth of one FIELD does not end the places inside its siblings.  A view and a
    /// disturbance match when [`same_place`] says they name the same storage.
    fn shake_places(&mut self, places: &HashSet<(u16, u32)>, cause: ViewCause, via: Option<u32>) {
        self.shake_places_keyed(places, cause, via, &HashMap::default(), 0, None);
    }

    /// [`Self::shake_places`] for a container `depth` element reads below its root: only the
    /// views DEEPER than it are inside it ([`Self::view_depth`]), so only they are shaken.
    /// `index` is the literal index of the container's element read nearest the root, with the
    /// field run it reads out of; a view whose own reads the SAME run at a different literal
    /// index names another element of one container and is spared.
    ///
    /// `deepest`, for a growth: the deepest depth the place was grown at, so the views more
    /// than one element read below it are spared (`@FR-B-Disturb`, @C189).  `None` for every
    /// other event, which ends every view deeper than the place.
    fn shake_places_deeper(
        &mut self,
        place: (u16, u32),
        depth: u8,
        index: Option<(u32, i32)>,
        cause: ViewCause,
        via: Option<u32>,
        deepest: Option<u8>,
    ) {
        let reach = deepest
            .filter(|_| super::disturbance::growth_reach())
            .map(|d| d.saturating_add(1));
        self.shake_places_at(place, depth.saturating_add(1), index, cause, via, reach);
    }

    /// A tagged slot's null write at `place`, `depth` element reads below its root: every
    /// view deeper than the slot ends, and so does one AT its depth that holds the payload's
    /// address (`c = r.g`, typed `S?`), which cannot re-read the absence.  A handle typed as
    /// the slot itself (`__nullable<S>`, the lowering's own temp) reads the discriminant on
    /// every use and is spared, as the view of an overwritten place is (`@FR-B-Disturb`).  So is
    /// a view of the record the slot lies IN (`k` in `for k in x.m { k.o = null }`, `@FR-I-Item`):
    /// an inline field adds no element read, so that view has the slot's depth, and it holds the
    /// place written, not what the old value owned.
    fn shake_payload_views(
        &mut self,
        place: (u16, u32),
        depth: u8,
        index: Option<(u32, i32)>,
        slot: Option<u16>,
    ) {
        let slot_handles: Vec<(u16, Option<Disturbance>)> = self
            .open
            .iter()
            .flatten()
            .filter(|(view, c, _)| {
                *c == place.0
                    && self.view_depth.get(view) == Some(&depth)
                    && (self.data.is_nullable_wrapper(self.function.tp(*view))
                        || self.view_holds_slot(*view, slot))
            })
            .map(|(view, _, _)| (*view, self.shaken.get(view).copied()))
            .collect();
        self.shake_places_at(place, depth, index, ViewCause::Released, None, None);
        for (view, prior) in slot_handles {
            match prior {
                Some(d) => {
                    self.shaken.insert(view, d);
                }
                None => {
                    self.shaken.remove(&view);
                }
            }
        }
    }

    /// Whether the record `view` names holds the tagged slot of row `slot` in its own bytes.
    fn view_holds_slot(&self, view: u16, slot: Option<u16>) -> bool {
        let (Some(db), Some(slot)) = (self.database, slot) else {
            return false;
        };
        let tp = self.function.tp(view).peel_link();
        tp.base().heap_def_nr().is_some_and(|d| {
            super::disturbance::holds_slot_inline(db, self.data.def(d).known_type(), slot)
        })
    }

    /// [`Self::shake_places_deeper`] counting the views AT `min_depth` and below, so a
    /// disturbance that ends the view of its own place can say so.
    fn shake_places_at(
        &mut self,
        place: (u16, u32),
        min_depth: u8,
        index: Option<(u32, i32)>,
        cause: ViewCause,
        via: Option<u32>,
        reach: Option<u8>,
    ) {
        let spared: Vec<u16> = match index {
            Some((run, i)) => self
                .open
                .iter()
                .flatten()
                .filter(|(view, c, _)| {
                    *c == place.0
                        && self
                            .view_index
                            .get(view)
                            .is_some_and(|&(r, j)| r == run && j != i)
                })
                .map(|(view, _, _)| *view)
                .collect(),
            None => Vec::new(),
        };
        let before: Vec<(u16, Option<Disturbance>)> = spared
            .iter()
            .map(|v| (*v, self.shaken.get(v).copied()))
            .collect();
        self.shake_places_keyed(
            &HashSet::from_iter([place]),
            cause,
            via,
            &HashMap::default(),
            min_depth,
            reach,
        );
        for (view, prior) in before {
            match prior {
                Some(d) => {
                    self.shaken.insert(view, d);
                }
                None => {
                    self.shaken.remove(&view);
                }
            }
        }
    }

    /// `@FR-B-Disturb` — *"an event made THROUGH a view or a link is the event on the place that
    /// view names"*: the places `places` reaches through a `&` link to a whole local variable
    /// (`l = &e`; a link to that link names `e` too, its open entry copied from `l`'s).
    /// `l = Empty` gives `e` a new value and `wipe(l)` overwrites it, so a view of `e` meets
    /// the event as it does under `e`'s own name.  A reassignment is followed as well: it is
    /// the link's TARGET that takes the value (`@FR-B-Ref-Write`).  Only a link naming a whole
    /// variable is followed, at the place's own field; a link into a field or an element
    /// is not read here.
    fn through_whole_links(&self, places: &HashSet<(u16, u32)>) -> Vec<(u16, u32)> {
        let mut out: Vec<(u16, u32)> = Vec::new();
        if crate::env_once!(std::env::var_os("LOFT_NO_WHOLE_LINK_EVENT").is_some()) {
            return out;
        }
        for &(link, field) in places {
            if !matches!(self.function.tp(link).base(), Type::RefVar(_))
                || self.function.is_argument(link)
                || self.view_depth.get(&link).is_some_and(|&d| d != 0)
            {
                continue;
            }
            for &(w, c, cf) in self.open.iter().flatten() {
                if w == link
                    && c != link
                    && cf == ANY_FIELD
                    && !places.contains(&(c, field))
                    && !out.contains(&(c, field))
                {
                    out.push((c, field));
                }
            }
        }
        out
    }

    /// `@FR-G-Arg-Share` — a generator's heap argument is shared with its consumer, which may
    /// write it between two steps: an element or a field given a whole record there is
    /// `(B-Disturb)`'s overwrite, made while the body waits at a `yield`.  So every `yield`
    /// ends the payload views rooted at an argument, as [`Self::end_variant_views`] ends them
    /// at an overwrite in the body: a capture read after the `yield` reads what it bound.
    /// Shaken after the `yield`'s own operand is read, as a callee's write is.
    fn yield_hands_arguments_over(&mut self, stmt: &Value) {
        let variants = !self.variant_views.is_empty()
            && !crate::env_once!(std::env::var_os("LOFT_NO_VARIANT_VIEW_END").is_some());
        if !variants && self.plain_binds.is_empty() {
            return;
        }
        let mut yields = false;
        stmt.walk(&mut |v| {
            if matches!(v, Value::Yield(_)) {
                yields = true;
            }
        });
        if !yields {
            return;
        }
        self.shake_at_yield();
        if !variants {
            return;
        }
        let hit: Vec<((u16, u32), u8)> = self
            .open
            .iter()
            .flatten()
            .filter(|(v, c, _)| self.variant_views.contains(v) && self.function.is_argument(*c))
            .filter_map(|(v, c, f)| self.view_depth.get(v).map(|&d| ((*c, *f), d)))
            .collect();
        for (place, depth) in hit {
            self.shake_places_keyed_here(
                &HashSet::from_iter([place]),
                ViewCause::Reassigned,
                None,
                &HashMap::default(),
                depth,
                None,
            );
        }
    }

    /// `v` is (re)bound to `rhs`: it is a view [`Self::end_variant_views`] ends when `rhs` reads
    /// a variant's payload, and stops being one at any other bind.
    fn note_variant_view(&mut self, v: u16, rhs: &Value) {
        if self.reads_variant_payload(rhs) {
            self.variant_views.insert(v);
        } else {
            self.variant_views.remove(&v);
        }
    }

    /// Does `rhs` read a field of an enum VARIANT's payload — `OpGetField` on a struct-enum
    /// local, or on a struct-enum field of a record?  What a pattern capture of a variant
    /// field binds (`inner` of `Wrap { inner }`), and the views [`Self::end_variant_views`] ends.
    fn reads_variant_payload(&self, rhs: &Value) -> bool {
        let Value::Call(d, args) = rhs.unspan() else {
            return false;
        };
        if self.data.def(*d).name() != "OpGetField" {
            return false;
        }
        match args.first().map(Value::unspan) {
            Some(Value::Var(b)) => {
                matches!(self.function.tp(*b).peel_link(), Type::Enum(_, true, _))
            }
            Some(Value::Call(g, gargs)) if self.data.def(*g).name() == "OpGetField" => {
                match (gargs.get(2).map(Value::unspan), self.database) {
                    (Some(Value::Int(tp)), Some(db)) => {
                        u16::try_from(*tp).is_ok_and(|t| db.is_struct_enum(t))
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// `@FR-B-Disturb` — a place inside an enum VARIANT's payload lies in the record's own bytes
    /// only while the record holds that variant.  A whole record written over the enum at
    /// `place` (`span` bytes; the whole variable for `ANY_FIELD`) may hold another variant, and
    /// which one is a run-time fact, so the overwrite ends the payload's views at the record's
    /// own depth too, as a reassignment does — where the view of an ordinary in-line field
    /// stays and reads the new value (@C185).  `match e { Wrap { inner } => { wipe(e); inner.n
    /// } }` then reads what `inner` bound, as it does after `e = Empty`.  A view whose field the
    /// walk could not place is read as inside; one of another literal index (`at`) is not.
    fn end_variant_views(
        &mut self,
        place: (u16, u32),
        span: Option<u32>,
        at: ContainerAt,
        via: Option<u32>,
    ) {
        let (depth, index) = (at.depth, at.index);
        if self.variant_views.is_empty()
            || crate::env_once!(std::env::var_os("LOFT_NO_VARIANT_VIEW_END").is_some())
        {
            return;
        }
        let mut targets = vec![place];
        targets.extend(self.through_whole_links(&HashSet::from_iter([place])));
        let inside: HashSet<(u16, u32)> = self
            .open
            .iter()
            .flatten()
            .filter(|(v, c, f)| {
                self.variant_views.contains(v)
                    && self.view_depth.get(v) == Some(&depth)
                    && !index.is_some_and(|(run, i)| {
                        self.view_index
                            .get(v)
                            .is_some_and(|&(r, j)| r == run && j != i)
                    })
                    && targets.iter().any(|&(tc, tf)| {
                        *c == tc
                            && (tf == ANY_FIELD
                                || *f == ANY_FIELD
                                || (*f > tf && span.is_none_or(|s| *f < tf.saturating_add(s))))
                    })
            })
            .map(|(_, c, f)| (*c, *f))
            .collect();
        if !inside.is_empty() {
            self.shake_places_keyed_here(
                &inside,
                ViewCause::Reassigned,
                via,
                &HashMap::default(),
                depth,
                None,
            );
        }
    }

    /// Does `view` name the CONTAINER at `place` itself, so that `cause` does not end it?
    ///
    /// Three of `(B-Disturb)`'s four events — a removal, a growth, a re-key — move the
    /// ELEMENTS of a container.  A reference INTO it names one of those positions, so they end
    /// it; a reference TO it names the field SLOT the container lives in, which a growth
    /// repoints and the link re-reads, so they do not.  The fourth event does end it:
    /// reassigning the base gives that slot a new value and leaves nothing to re-read, which
    /// is why `Reassigned` is excluded here rather than handled by the caller (loft#1543).
    ///
    /// Matched EXACTLY against the place the binding names directly — not through
    /// [`same_place`], whose wildcard would let a disturbance of the whole variable spare a
    /// binding that names one field of it.  Sparing less is the safe direction: it costs a
    /// materialise, where the other costs a program its meaning.
    fn names_container_itself(&self, view: u16, place: (u16, u32), cause: ViewCause) -> bool {
        // A link to a whole local variable reads that variable's slot: no event inside the
        // variable — its reassignment, a growth or removal of one of its fields — moves the
        // slot, so the link is spared whatever the cause and whichever field is named.
        if self.variable_links.contains(&view) {
            return self
                .whole_container
                .get(&view)
                .is_some_and(|w| w.0 == place.0);
        }
        cause != ViewCause::Reassigned && self.whole_container.get(&view) == Some(&place)
    }

    /// [`Self::shake_places`] with the keys a keyed REMOVAL named, so a view of a DIFFERENT
    /// record is spared (loft#1460).
    ///
    /// ⚠ The filter may only ever SPARE, and only on proof.  Both sides must be literal and
    /// they must differ; an absent key on either side means *could be the same record* and
    /// shakes, which is what keeps `sorted`, every computed key, and every spelling this
    /// cannot read exactly where they were.  Getting that direction backwards turns a
    /// conservative rule into a silent one, which is the defect this closes.
    fn shake_places_keyed(
        &mut self,
        places: &HashSet<(u16, u32)>,
        cause: ViewCause,
        via: Option<u32>,
        removal_keys: &HashMap<(u16, u32), Vec<Value>>,
        min_depth: u8,
        reach: Option<u8>,
    ) {
        let linked = self.through_whole_links(places);
        let widened: HashSet<(u16, u32)>;
        let places = if linked.is_empty() {
            places
        } else {
            widened = places.iter().copied().chain(linked).collect();
            &widened
        };
        self.shake_places_keyed_here(places, cause, via, removal_keys, min_depth, reach);
        // A removal, growth or re-key through a heap parameter is one through every parameter
        // that may name the same store (`@FR-F-ParamHeap`, `g(buf, buf)`; `@FR-I-Write`: the
        // route never matters), so it ends their element views too — every path that ends
        // views comes through here.  Where in the other parameter the shared store sits is not
        // known, so its whole place below the parameter itself is taken, the safe direction.
        // A reassignment rebinds a NAME and writes nothing the sibling reaches.  Expanded once:
        // the aliases' own aliases are the places already shaken.
        //
        // Narrowed by what moved: a write to a WHOLE collection moves its elements only, so a
        // sibling that cannot hold such an element has no view among them — `out += [Hit {…}]`
        // moves `Hit` records, never the `Node` records their references name, and ending
        // `n`'s views there would copy them and break identity (`&a == &t`, loft#2500's cell).
        // A write to a field place leaves the element type unread here and expands as before.
        if cause == ViewCause::Reassigned {
            return;
        }
        let mut aliased: HashSet<(u16, u32)> = HashSet::default();
        for p in places {
            let Some(others) = self.param_aliases.get(&p.0) else {
                continue;
            };
            let moved = if p.1 == ANY_FIELD {
                collection_element(self.function.tp(p.0))
            } else {
                None
            };
            for &q in others {
                let reaches = moved.as_ref().is_none_or(|e| {
                    crate::data::type_may_hold(
                        self.data,
                        self.function.tp(q),
                        std::slice::from_ref(e),
                    )
                });
                if reaches && !places.contains(&(q, ANY_FIELD)) {
                    aliased.insert((q, ANY_FIELD));
                }
            }
        }
        if !aliased.is_empty() {
            // Where the shared store sits in the sibling is not known, so neither is how far
            // below it the growth reaches: no `reach`.
            self.shake_places_keyed_here(
                &aliased,
                cause,
                via,
                &HashMap::default(),
                min_depth.max(1),
                None,
            );
        }
    }

    /// [`Self::shake_places_keyed`] for `places` alone, without the parameters that may share
    /// their store.
    fn shake_places_keyed_here(
        &mut self,
        places: &HashSet<(u16, u32)>,
        cause: ViewCause,
        via: Option<u32>,
        removal_keys: &HashMap<(u16, u32), Vec<Value>>,
        min_depth: u8,
        reach: Option<u8>,
    ) {
        if places.is_empty() {
            return;
        }
        // `(B-Disturb)` ends the places INSIDE the container.  A removal, a growth and a
        // rebuild move ELEMENTS, so they end the views deeper than the container and never one
        // at its own depth: that view names the container's slot (`c = o.inner.v`, `a =
        // vv[0]`) or a struct around it (`x = o.inner`, which shares an address with its first
        // member), and re-reads the repointed slot.  Only re-establishing the root itself
        // (`Reassigned` at depth 0) leaves the slot with nothing to point at.  Before, a view
        // at the container's own depth was shaken by the root-level events and spared by the
        // ones nobody collected, so `c = b.vecf; b.vecf += [9]` copied `c` while `c =
        // o.inner.v; o.inner.v += [9]` kept it.
        // A tagged slot's null write (`Released`, asked at the slot's own depth) ends its view
        // too: the view holds the payload's address, which cannot re-read the absence.
        let min_depth = if matches!(cause, ViewCause::Reassigned | ViewCause::Released) {
            min_depth
        } else {
            min_depth.max(1)
        };
        // A growth moves its container's element bytes and nothing a further element read
        // reaches (`@FR-B-Disturb`, @C189): a view deeper than `reach` lies in a collection an
        // element holds, which keeps its record.  Spared only on a recorded depth — a view
        // the walk could not place is read as inside.
        let deep_enough = |view: u16| {
            let depth = self.view_depth.get(&view).copied();
            depth.unwrap_or(u8::MAX) >= min_depth
                && reach.is_none_or(|r| depth.is_none_or(|d| d <= r))
        };
        let spared = |view: u16, place: (u16, u32)| -> bool {
            let (Some(removed), Some(held)) = (removal_keys.get(&place), self.view_keys.get(&view))
            else {
                return false;
            };
            removed.len() == held.len() && removed != held
        };
        let hit: Vec<(u16, u16, u32)> = self
            .open
            .iter()
            .flatten()
            .filter(|(view, container, field)| {
                deep_enough(*view)
                    && places.iter().any(|&p| {
                        same_place((*container, *field), p)
                            && !spared(*view, p)
                            && !self.names_container_itself(*view, p, cause)
                    })
            })
            .copied()
            .collect();
        for (view, container, _) in hit {
            let d = Disturbance {
                cause,
                line: self.line,
                via,
                container,
                replaced: cause == ViewCause::Grown
                    && via.is_none()
                    && self.rebound == Some(container),
                rebuilt_part: cause == ViewCause::Reassigned && min_depth > 0,
                opaque: self.call_opaque && via.is_some(),
                covers: false,
                provisional: self.loop_edge,
            };
            record_cause(&mut self.shaken, view, d);
            // A view already condemned on the provisional record takes the line too.
            if let Some(used) = self.out.get_mut(&view)
                && used.provisional > 0
                && d.provisional == 0
                && used.cause == d.cause
            {
                *used = d;
            }
        }
    }

    /// Condemn every shaken view this statement reads or writes.
    ///
    /// A `Set`'s target is a `u16` slot rather than a `Value::Var`, so a walk for `Var` nodes
    /// already counts only genuine reads — a rebind does not read the binding it replaces.
    ///
    /// `before` counts, per variable, reads that precede the disturbance just shaken and so
    /// are not uses across it ([`Self::callee_argument_uses`]); they are discounted, and a
    /// variable is a use only where the statement reads it more often than that.
    fn note_uses(&mut self, stmt: &Value, before: &HashMap<u16, usize>) {
        if self.shaken.is_empty() {
            return;
        }
        // A view a closure CAPTURED is used wherever that closure runs — after this statement,
        // after the function returns — and none of those reads is a statement of this walk.
        // So a shaken captured view is condemned at once: the binding is materialised at the
        // bind and the closure holds its own copy, which is what `y = vs[1]` means (@C86):
        // waiting for a visible use leaves the closure reading the old block once a growth
        // has moved it.
        let captured: Vec<(u16, Disturbance)> = self
            .shaken
            .iter()
            .filter(|(v, _)| self.function.is_captured(**v))
            .map(|(v, d)| (*v, *d))
            .collect();
        for (v, d) in captured {
            if let Some(k) = self.keeps.as_mut()
                && k.read_by_closure(v)
                && !k.is_noted(v)
            {
                let written = crate::use_analysis::closure_written_captures(self.code, self.data);
                k.note(v, d, written.contains(&v));
            }
            if self.kept.contains(&v) {
                continue;
            }
            record_cause(&mut self.out, v, d);
        }
        let mut used: Vec<u16> = Vec::new();
        let mut discount = before.clone();
        stmt.walk(&mut |v| {
            if let Value::Var(x) = v {
                match discount.get_mut(x) {
                    Some(n) if *n > 0 => *n -= 1,
                    _ => used.push(*x),
                }
            }
        });
        // A `Set` that writes THROUGH a place link (local or `&` parameter) uses it as surely as
        // a read does: the write lands on the place the link names (`c = &v[1]; v += [x]; c = 99`).
        // Only a `Set` that re-points it is a new binding, which `record_target` handles.
        if let Value::Set(x, rhs) = stmt.unspan()
            && matches!(self.function.tp(*x).base(), Type::RefVar(_))
            && !link_set_repoints(self.data, self.function, *x, rhs)
        {
            used.push(*x);
        }
        // The same for a link to an out-of-line field written whole (`n = T { … }`, `n = null`):
        // the write goes through its slot temp, and the link then re-reads that slot.
        if let Some(x) = self.link_relink(stmt) {
            used.push(x);
        }
        // A write through a group-member binding is spelled against its origin FIELD and names
        // the binding only through the element it builds, whose type records the binding as
        // what it lives in — so that element is a use of the binding (loft#1664).
        let via_elements: Vec<u16> = used
            .iter()
            .flat_map(|x| self.function.tp(*x).depend())
            .filter(|d| self.function.group_write_views.contains_key(d))
            .collect();
        used.extend(via_elements);
        used.extend(self.plain_parents(&used));
        for v in used {
            if let Some(cause) = self.shaken.get(&v).copied() {
                let within = self.keeps.is_some() && self.capture_bound_within(stmt, v);
                if let Some(k) = self.keeps.as_mut().filter(|_| !within) {
                    if self.function.text_payload_views.contains(&v) {
                        if k.read_text(v) {
                            k.note(v, cause, false);
                        }
                    } else if k.read(v) {
                        let written = crate::use_analysis::written_through_locals(stmt, self.data);
                        k.note(v, cause, written.contains(&v));
                    }
                }
                if self.kept.contains(&v) {
                    continue;
                }
                record_cause(&mut self.out, v, cause);
            }
        }
    }
}

/// The value a statement writes over a whole place, and the place where it is an expression:
/// `v = e`, and the copy of a record or a collection into its slot.
fn written_value<'v>(stmt: &'v Value, data: &Data) -> Option<(&'v Value, Option<&'v Value>)> {
    match stmt.unspan() {
        Value::Set(_, rhs) => Some((rhs, None)),
        Value::Call(d, args) => match (data.def(*d).name(), &args[..]) {
            ("OpCopyRecord" | "OpReplaceKeyed", [from, to, _])
            | ("OpReplaceVector", [to, from, _]) => Some((from, Some(to))),
            _ => None,
        },
        _ => None,
    }
}

/// Is `held` the side of a condition that binds fields and then asks more of them: an insert
/// whose last entry is the rest of the condition?  One that ends in a plain `true` only binds.
fn binds_before_more(held: &Value) -> bool {
    matches!(held.unspan(), Value::Insert(ops) if ops.len() > 1
        && ops.last().is_some_and(|l| !matches!(l.unspan(), Value::Boolean(_)))
        && ops[..ops.len() - 1].iter().any(|s| matches!(s.unspan(), Value::Set(_, _))))
}

fn holds_bind_before_more(n: &Value) -> bool {
    match n.unspan() {
        Value::If(c, t, f) => {
            binds_before_more(t) || [c, t, f].iter().any(|k| holds_bind_before_more(k))
        }
        Value::Call(_, args) => args.iter().any(holds_bind_before_more),
        _ => false,
    }
}

/// Does evaluating `value` run statements of its own — a value `if` or `match`, a block, a
/// spliced insert?  [`ViewWalk::walk_stmt`] walks such a value in its order rather than as one
/// step, wherever it is the first thing a statement evaluates.
fn carries_statements(value: &Value) -> bool {
    matches!(
        value.unspan(),
        Value::If(_, _, _) | Value::Block(_) | Value::Insert(_)
    )
}

/// loft#2349 — can argument `i` of a call to `d` hand the callee anything that names a
/// container's storage?  No when the parameter is a scalar (a value, never a place: a `&`
/// parameter is a place and answers yes), or when the argument is a record literal building
/// into its own fresh record (`Object` block ending in its work-ref), whose fields are copies.
/// Every other shape answers yes — the safe direction, since a `yes` only keeps a view's copy.
fn argument_cannot_carry_a_view(data: &Data, d: u32, i: usize, arg: &Value) -> bool {
    if let Some(attr) = data.def(d).attributes.get(i)
        && !matches!(attr.typedef.base(), Type::RefVar(_))
        && crate::data::is_scalar(&attr.typedef)
    {
        return true;
    }
    matches!(arg.unspan(), Value::Block(bl) if bl.name == "Object"
        && matches!(bl.operators.last().map(Value::unspan),
            Some(Value::Var(w)) if bl.result.depend() == [*w]))
}

/// @FR-B-Ref-Repoint — whether `Set(var, value)` on a link RE-POINTS it rather than writing
/// through it.  `p = &q` re-points; `p = 99` writes the place.  For a link to a SCALAR the
/// right-hand side's TYPE separates the two: a place (`c = &v[0]`, `f = &o.y`) arrives as the
/// place op itself, declared to return a reference, where a value read out of a place is typed
/// as the scalar.  For a record or collection link an element's VALUE is a reference too, so
/// only the install ops (`OpCreateStack`, `OpVarRef` — a re-point to the link another link
/// holds) count.  Every write through a store-kind text link is parsed as the field's setter,
/// so a `Set` of one is always its bind (@PLN167 decision 2).  Asked by the interpreter's
/// `set_var` and by the view walk, so the two cannot disagree about which statement binds.
pub(crate) fn link_set_repoints(data: &Data, function: &Function, var: u16, value: &Value) -> bool {
    let Type::RefVar(tp) = function.tp(var).base() else {
        return false;
    };
    let scalar_link = matches!(
        tp.base(),
        Type::Integer(_)
            | Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Enum(_, false, _)
    );
    if let Value::Call(d, _) = value.unspan() {
        let def = data.def(*d);
        matches!(def.name(), "OpCreateStack" | "OpVarRef")
            // @FR-B-RefType-Return — binding a link slot to a `-> &scalar` / `-> &text` call
            // installs the returned place reference.
            || (def.returned_ref && matches!(def.returned.base(), Type::RefVar(_)))
            || (scalar_link && matches!(def.returned.base(), Type::Reference(_, _)))
            || function.is_store_text_link(var)
    } else if let Value::CallRef(fv, _) = value.unspan() {
        function
            .tp(*fv)
            .function_consts()
            .is_some_and(crate::data::ConstParams::ret_ref)
            && matches!(
                function.tp(*fv).base(),
                Type::Function(_, ret, ..) if matches!(ret.base(), Type::RefVar(_))
            )
    } else {
        false
    }
}

/// Whether `v` is a `&` link the author wrote, in either of its two spellings: a struct
/// projection the parser leaves unlowered and marks (`Function::is_amp_link`), or a scalar or
/// text place it LOWERS to a `RefVar` local (`c = &v[1]`, `t = &o.s`).  A local is typed
/// `RefVar` only by a `&` bind; a `&` PARAMETER is `RefVar` too but is an argument, bound by
/// its caller and never by a `Set` the walk sees.  @FR-B-Ref-Reshape keys on the aliasing
/// relation, so both spellings reach it.
/// Is `v` a walk's own copy of what it walks (`@FR-I-Replace`)?  Its store is released where the
/// walk's block ends.
pub(super) fn is_walk_copy_var(function: &Function, v: u16) -> bool {
    v < function.count() && function.label(v).starts_with("__walk_cp_")
}

pub(super) fn is_place_link(function: &Function, v: u16) -> bool {
    !function.is_argument(v) && matches!(function.tp(v).base(), Type::RefVar(_))
}

/// `@FR-B-OutOfLine`, `@FR-B-RefType-Return` — the single local `&S?` slot link `stmt` mutates
/// through (`lk = null`, `take_min(lk)`), whose write can release only the child strictly below
/// `lk`'s own 4-byte field slot and never the parent record holding that slot.
///
/// Fallback (`None`, or when two distinct slot links appear): nothing is spared, keeping the
/// conservative [`ViewCause::Released`] shake on every open link.
fn slot_self_var(stmt: &Value, data: &Data, function: &Function) -> Option<u16> {
    if let Value::Set(lv, rhs) = stmt.unspan()
        && data.slot_link_def(function.tp(*lv)).is_some()
        && !link_set_repoints(data, function, *lv, rhs)
    {
        return Some(*lv);
    }
    let mut found: Option<u16> = None;
    let mut ambiguous = false;
    stmt.walk(&mut |v| {
        if let Value::Call(cd, cargs) = v
            && (*cd as usize) < data.definitions.len()
        {
            for (i, arg) in cargs.iter().enumerate() {
                if data
                    .def(*cd)
                    .attributes
                    .get(i)
                    .is_some_and(|a| data.slot_link_def(&a.typedef).is_some())
                    && let Value::Var(lv) = arg.unspan()
                    && !function.is_argument(*lv)
                    && data.slot_link_def(function.tp(*lv)).is_some()
                {
                    match found {
                        None => found = Some(*lv),
                        Some(prev) if prev == *lv => {}
                        Some(_) => ambiguous = true,
                    }
                }
            }
        }
    });
    if ambiguous { None } else { found }
}

/// `@FR-B-Copy`, `@FR-B-Disturb` — the member puts in `code` that only FILL an ABSENT member:
/// `if OpVectorIsNull(t.i) { t.i = v }`, the write-back of a literal built through a local
/// tuple's member (`t.1 += [x]` builds into an accumulator seeded with `t.1`).  The guard says
/// the member held no store, so the put releases nothing and no view rooted at the tuple ends —
/// the accumulator itself is such a view, and ending it at its own write-back copied it and lost
/// the append.  `LOFT_NO_ABSENT_FILL=1` reads these puts as reassignments again.
///
/// Every other put is left out, which keeps it a reassignment: an omission can only end a view
/// more, never keep one alive across a release.
fn absent_member_fills<'a>(code: &'a Value, data: &Data) -> HashSet<*const Value> {
    let mut out: HashSet<*const Value> = HashSet::default();
    if crate::env_once!(std::env::var_os("LOFT_NO_ABSENT_FILL").is_some()) {
        return out;
    }
    code.walk(&mut |n: &'a Value| {
        if let Value::If(cond, then, _) = n
            && let Value::Call(d, args) = cond.unspan()
            && data.def(*d).name() == "OpVectorIsNull"
            && let [arg] = &args[..]
            && let Value::TupleGet(t, i) = arg.unspan()
            && let put @ Value::TuplePut(pt, pi, _) = then.unspan()
            && pt == t
            && pi == i
        {
            out.insert(std::ptr::from_ref(put));
        }
    });
    out
}

/// Which half of [`established_stores`] to answer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Establish {
    /// Establishments in this frame: a literal built into the variable, a bind, a whole fill.
    Inline,
    /// A `&` argument a callee reassigns wholesale.
    Callees,
}

/// Every variable whose store `stmt` establishes, at any depth.
///
/// Nested blocks are included deliberately: `if flag { bx = T{…} }` establishes `bx` as far
/// as a view bound outside the `if` is concerned.
///
/// `which` splits the answer by WHERE the store is established: in this frame
/// ([`Establish::Inline`]) or by a callee that reassigns a `&` argument
/// ([`Establish::Callees`]), which [`ViewWalk::disturb_callees`] shakes after the uses a
/// call's arguments read.  The two together are every establishment.
fn established_stores(
    stmt: &Value,
    function: &Function,
    data: &Data,
    which: Establish,
    absent_fills: &HashSet<*const Value>,
    reassigned: &Reassigned,
) -> HashSet<u16> {
    let mut out: HashSet<u16> = HashSet::default();
    // @FR-L-Null — `.base()` at each of the three record tests below: a `?` is a compile-time
    // bit over the SAME storage, so `S?` establishes a store exactly as `S` does.  Asked bare,
    // a nullable local's reassignment established nothing, so a view into it was neither
    // materialised nor reported: `o: Q? = Q { … }; v = o.p; o = Q { … }; v.a` read a released
    // record on both backends while its dense twin copied `v` out and said so.
    // @FR-B-Disturb — a COLLECTION local is a container its views point into as much as a
    // record is.  Rebound from a call it is handed to the callee as its return buffer, which
    // clears and refills that store in place; asked records-only, the rebind ended no view:
    // a keyed view read the new collection, and a droppable element was used after its
    // release (loft#2037).
    // @FR-C-Ref — and through a `&`: a `&S` PARAMETER is a container too, and reassigning it,
    // inline or in a callee it is passed on to, installs a new store in the caller's slot and
    // releases the one its views name.  Asked of `.base()`, which keeps the `&`, a view of a
    // `&` parameter's field survived `s = fresh()` and read the released record.
    // @FR-B-Copy — a TUPLE local holding a heap member is a container as well: its members
    // are places a view reads (`use_analysis::projection_place_of`), and a rebind releases them.
    let note = |v: u16, out: &mut HashSet<u16>| {
        if (matches!(
            function.tp(v).peel_link(),
            Type::Reference(_, _) | Type::Enum(_, true, _)
        ) || crate::data::is_collection(function.tp(v).peel_link())
            || matches!(function.tp(v).peel_link().base(), Type::Tuple(elems)
                if elems.iter().any(|m| crate::data::is_dbref(m.base()))))
            && !function.is_compiler_generated(v)
        {
            out.insert(v);
        }
    };
    let inline = which == Establish::Inline;
    stmt.walk(&mut |v| match v {
        // A call that reassigns one of its `&` parameters displaces the caller's store.
        Value::Call(d, args) if data.loft_defined(*d) && !inline => {
            let reassigned = reassigned_of(data, reassigned, *d);
            for (i, arg) in args.iter().enumerate() {
                if !u16::try_from(i).is_ok_and(|i| reassigned.contains(&i)) {
                    continue;
                }
                if let Value::Var(t) = peel_stack_ref(arg, data) {
                    note(*t, &mut out);
                }
            }
        }
        _ if !inline => {}
        Value::Call(d, args) if data.def(*d).name() == "OpDatabase" => {
            if let Some(Value::Var(t)) = args.first().map(Value::unspan) {
                note(*t, &mut out);
            }
        }
        // A whole-container fill replaces the destination's contents in its own store: a keyed
        // local rebound from a call is `h = null; __lift = f(); OpReplaceKeyed(__lift, h)`, so
        // the `Set` names nothing and this op is the reassignment (loft#2037).  The written
        // argument is the one `use_analysis`'s `copy_fills` names for the same two ops.
        Value::Call(d, args)
            if matches!(data.def(*d).name(), "OpReplaceKeyed" | "OpReplaceVector") =>
        {
            let dest = usize::from(data.def(*d).name() == "OpReplaceKeyed");
            if let Some(Value::Var(t)) = args.get(dest).map(|a| peel_stack_ref(a, data)) {
                note(*t, &mut out);
            }
        }
        // A heap member put (`t.0 = H { … }`) releases the member it replaces: every view
        // rooted at the tuple ends, as at a rebind of the whole (the member index is not part
        // of a tuple place, `use_analysis::projection_place_of`).  A put that only FILLS an
        // absent member replaces nothing ([`absent_member_fills`]).
        Value::TuplePut(t, i, _)
            if matches!(function.tp(*t).peel_link().base(), Type::Tuple(elems)
                if elems.get(usize::from(*i)).is_some_and(|m| crate::data::is_dbref(m.base())))
                && !absent_fills.contains(&std::ptr::from_ref(v)) =>
        {
            note(*t, &mut out);
        }
        Value::Set(t, rhs) => {
            // `Set(v, Null)` is the in-place re-init prelude that PRECEDES an `OpDatabase`
            // for the same var, not an establishment of its own.
            if hands_over_a_store(rhs, function, data) {
                note(*t, &mut out);
            }
        }
        _ => {}
    });
    out
}

/// Does the value `rhs` give the local it is bound to a store, on some path?
fn hands_over_a_store(rhs: &Value, function: &Function, data: &Data) -> bool {
    match rhs.unspan() {
        Value::Var(src) => matches!(
            function.tp(*src).base(),
            Type::Reference(_, _) | Type::Enum(_, true, _) | Type::Tuple(_)
        ),
        // A tuple literal gives a tuple local new members (`note` keeps the tuples
        // holding a heap one).
        Value::Tuple(_) => true,
        Value::Call(f, _) => {
            // A native's result is established as a loft body's is; a method's too.
            let def = data.def(*f);
            def.name.starts_with("n_") || data.loft_defined(*f)
        }
        // A block hands over what its tail does: an arm's call, or the work-ref a struct-ENUM literal
        // is built in (`sh = { OpDatabase(__ref_p2_2, …); …; __ref_p2_2 }`), whose own `OpDatabase`
        // names that work-ref and is filtered out.
        Value::Block(_) | Value::Insert(_) => match rhs.tail().unspan() {
            Value::Block(_) | Value::Insert(_) => false,
            tail => hands_over_a_store(tail, function, data),
        },
        // `@FR-B-Disturb` — a `??` or a branch value gives the local a new value on the path of
        // each arm (`m = mq(8) ?? mb(1)`), and a view into the old one ends whichever ran.
        Value::If(_, t, e) => {
            hands_over_a_store(t, function, data) || hands_over_a_store(e, function, data)
        }
        _ => false,
    }
}

/// `@FR-I-Item` (C14) — the loop variables a `walk follow keep` block binds to the keep after a
/// walk's removal of its own keyed record (`Parser::own_keyed_removal_keep`): they view the
/// record up to the removal and the keep after it, so the removal ends neither.  Empty unless
/// every move in `stmt` is inside such a block: a move outside one is unfollowed, and the
/// disturbance it makes stands.
fn kept_by_own_removal(stmt: &Value, data: &Data) -> Vec<u16> {
    let is_move = |n: &Value| {
        matches!(n, Value::Call(d, _) if matches!(data.def(*d).name(),
            "OpRemove" | "OpRemoveVector" | "OpInsertVector" | "OpKeepVectorRange"
                | "OpPrependVector" | "OpHashRemove" | "OpClearVector"))
    };
    let mut moves = 0usize;
    let mut kept_moves = 0usize;
    let mut kept = Vec::new();
    stmt.walk(&mut |n| {
        if is_move(n) {
            moves += 1;
        }
        if let Value::Block(b) = n
            && b.name == "walk follow keep"
        {
            for op in &b.operators {
                if is_move(op) {
                    kept_moves += 1;
                }
                if let Value::Block(r) = op
                    && r.name == "walk follow reaim"
                {
                    for set in &r.operators {
                        if let Value::Set(v, _) = set
                            && !kept.contains(v)
                        {
                            kept.push(*v);
                        }
                    }
                }
            }
        }
    });
    if moves == 0 || moves != kept_moves {
        return Vec::new();
    }
    kept
}
