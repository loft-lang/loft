// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! loft#2357 — a closure built in a loop over a local the loop re-assigns: each name of a
//! captured store lets go of it by store identity (`@FR-L-CapKeep`).
//!
//! A loop that builds a closure over `c` and assigns `c` after the build, or builds it in a
//! branch of a pass that assigns `c` (`captures_rebound_in_a_loop`), leaves a store with two
//! kinds of name: the frame's BACKING locals of `c` (`__vdb_N`, or `c` itself) and the capture
//! SLOT of the record each pass built (`___clos_K` at the capture's offset).  Each of them lets
//! go somewhere — a re-mint of the backing, a rebuild of the record, the frame's end — and the
//! store is released by the last, which is a run-time fact decided by identity
//! (`OpDistinctStore`).  Only those shapes are touched; every other program is unchanged.

use crate::data::{Data, DefType, Value, v_if, v_set};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;
use std::collections::BTreeMap;

/// One capture of a rebound local: the record local that holds it and the slot's offset.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Slot {
    pub(super) record: u16,
    pub(super) off: i32,
}

/// The facts one function's rebound captures need.
struct Rebound {
    /// Per captured local: the capture slots that can hold its store.
    slots: BTreeMap<u16, Vec<Slot>>,
    /// Per captured local: the frame's backing locals — the variables whose `OpDatabase` mints
    /// the store the local names.
    backings: BTreeMap<u16, Vec<u16>>,
    /// A record capture's OWNER slot (`<capture>__own`, filled from the local's owner witness
    /// `__own_<capture>`): per `(record local, captured local)`, its offset.
    owners: HashMap<(u16, u16), i32>,
    /// The slots of PASS-CONFINED records kept here: such a record borrows what it captured, so
    /// a store detached from under it is released by the next rebuild or by the frame's end
    /// ([`release_confined_at_end`]), never by the record.
    confined: Vec<Slot>,
    /// The captured locals some assignment binds to a value no backing minted (a call's
    /// answer, another local): such a local may hold a store of its own.
    unbacked: HashSet<u16>,
}

fn rebound_facts(code: &Value, vars: &Function, data: &Data) -> Option<Rebound> {
    let set_dbref = data.def_nr("OpSetDbRef");
    let mut rebound: HashSet<u16> = HashSet::default();
    super::capture_builds::captures_rebound_in_a_loop(code, set_dbref, u32::MAX, &mut rebound);
    if rebound.is_empty() {
        return None;
    }
    let database = data.def_nr("OpDatabase");
    let mut slots: BTreeMap<u16, Vec<Slot>> = BTreeMap::new();
    let mut backings: BTreeMap<u16, Vec<u16>> = BTreeMap::new();
    let mut owners: HashMap<(u16, u16), i32> = HashMap::default();
    let mut unbacked: HashSet<u16> = HashSet::default();
    code.any_node(&mut |n| {
        match n.unspan() {
            Value::Call(d, args) if *d == set_dbref => {
                if let (Some(Value::Var(w)), Some(Value::Int(off)), Some(Value::Var(x))) = (
                    args.first().map(Value::unspan),
                    args.get(1).map(Value::unspan),
                    args.get(2).map(Value::unspan),
                ) && vars.label(*w).starts_with("___clos_")
                    && let Some(cap) = vars.label(*x).strip_prefix("__own_")
                    && let Some(c) = rebound.iter().find(|c| vars.name(**c) == cap)
                {
                    owners.insert((*w, *c), *off);
                }
                if let (Some(Value::Var(w)), Some(Value::Int(off)), Some(Value::Var(c))) = (
                    args.first().map(Value::unspan),
                    args.get(1).map(Value::unspan),
                    args.get(2).map(Value::unspan),
                ) && rebound.contains(c)
                    && vars.label(*w).starts_with("___clos_")
                {
                    let s = Slot {
                        record: *w,
                        off: *off,
                    };
                    let e = slots.entry(*c).or_default();
                    if !e.contains(&s) {
                        e.push(s);
                    }
                }
            }
            // `c = OpGetField(__vdb_N, 0, …)`: a collection local backed by a literal buffer;
            // `c = { OpDatabase(__ref_N, …); …; __ref_N }`: a record built in a work-ref.
            // A `&` link to a member of a group reads its list from a record held for it, whose own
            // bind names what the link is in.
            Value::Set(h, rhs) if vars.holds_record_of(*h).is_some() && !rebound.contains(h) => {
                let link = vars.holds_record_of(*h);
                if let Some(c) = rebound.iter().find(|c| link == Some(vars.name(**c)))
                    && let Some(b) = built_backing(rhs, database, data.def_nr("OpGetField"))
                {
                    let e = backings.entry(*c).or_default();
                    if !e.contains(&b) {
                        e.push(b);
                    }
                }
            }
            Value::Set(c, rhs) if rebound.contains(c) => {
                let (backing, backed) = assigned_backing(code, rhs, *c, vars, data);
                if let Some(b) = backing
                    && vars.holds_record_of(b).is_none()
                {
                    let e = backings.entry(*c).or_default();
                    if !e.contains(&b) {
                        e.push(b);
                    }
                }
                if !backed {
                    unbacked.insert(*c);
                }
            }
            // `OpDatabase(c, …)`: a record local mints its own store.
            Value::Call(d, args) if *d == database => {
                if let Some(Value::Var(c)) = args.first().map(Value::unspan)
                    && rebound.contains(c)
                {
                    let e = backings.entry(*c).or_default();
                    if !e.contains(c) {
                        e.push(*c);
                    }
                }
            }
            _ => {}
        }
        false
    });
    let confined = keep_owning_slots(&mut slots, code, vars, data);
    // A capture the frame ROTATES through its call buffers is the buffers' to release: its record
    // borrows it (`capture_adoption`), so no let-go point here may free or detach its store.
    if crate::keys::rotated_capture_left_to_buffers() {
        slots.retain(|c, _| !super::backings::rotated_through_buffers(code, data, *c));
    }
    slots.retain(|c, ss| !ss.is_empty() && backings.contains_key(c));
    if slots.is_empty() {
        return None;
    }
    Some(Rebound {
        slots,
        backings,
        owners,
        confined,
        unbacked,
    })
}

/// Leaves in `slots` the records a let-go point must ask, and answers the confined ones among them.
fn keep_owning_slots(
    slots: &mut BTreeMap<u16, Vec<Slot>>,
    code: &Value,
    vars: &Function,
    data: &Data,
) -> Vec<Slot> {
    // A record confined to its loop pass dies with the pass and BORROWS what it captured: the
    // frame's own release stands (`closure_keep::pass_confined_records`), so it is no name here.
    // loft#2459 — except over a local assigned OUTSIDE the loop, whose backings live for the
    // whole frame: a rebind in the pass re-mints or resets one of them while the pass's record
    // still reads it, so the record's store is detached first and released by identity later.
    // loft#2961 — a record in a struct that stays in the frame ends with the struct and borrows as
    // well: its slot lies in the struct's store, which may be gone where the let-go point asks.
    let mut confined_types = super::closure_keep::pass_confined_records(data, vars, code);
    if crate::keys::frame_host_borrows() {
        confined_types.extend(super::capture_adoption::handed_host_records(
            data, vars, code,
        ));
    }
    // loft#3079 — and one that ends with the call it is an argument of is gone before any rebind.
    let ended = super::closure_keep::records_ended_by_call(data, vars, code);
    let frame_locals = assigned_outside_loops(code);
    let mut confined: Vec<Slot> = Vec::new();
    for (c, ss) in slots {
        let keep = crate::keys::caprebind_mint() && frame_locals.contains(c);
        ss.retain(|s| {
            let of = |types: &HashSet<u32>| {
                matches!(vars.tp(s.record).base(),
                    crate::data::Type::Reference(rec, _) if types.contains(rec))
            };
            let is_confined = of(&confined_types);
            let keep = keep && !of(&ended);
            if is_confined && keep && !confined.contains(s) {
                confined.push(*s);
            }
            !is_confined || keep
        });
    }
    confined
}

/// The backing `c = rhs` binds `c` to, and whether a backing minted the value: a literal buffer
/// or a work-ref ([`built_backing`]) is one; a call delivering into its hidden buffer
/// (`c = f(…, __ref_N)`) names that buffer as a backing too — refilled in place on the next
/// pass, it is detached first wherever a record holds its store (`@FR-L-CapRebind`) — but its
/// value may be a store of the callee's own, so `c` also counts as unbacked.  A capture the
/// frame rotates through its buffers gets no buffer backing: the buffers release it.
fn assigned_backing(
    code: &Value,
    rhs: &Value,
    c: u16,
    vars: &Function,
    data: &Data,
) -> (Option<u16>, bool) {
    let (database, get_field) = (data.def_nr("OpDatabase"), data.def_nr("OpGetField"));
    if let Some(b) = built_backing(rhs, database, get_field) {
        return (Some(b), true);
    }
    let buffer = if crate::keys::call_buffer_rebind_detach()
        && !super::backings::rotated_through_buffers(code, data, c)
    {
        super::backings::call_buffer_of(rhs, vars)
    } else {
        None
    };
    (buffer, false)
}

/// The backing local an assignment's right-hand side mints into: a collection's literal buffer
/// (`OpGetField(__vdb_N, 0, …)`) or a record built in a work-ref
/// (`{ OpDatabase(__ref_N, …); …; __ref_N }`).
pub(super) fn built_backing(rhs: &Value, database: u32, get_field: u32) -> Option<u16> {
    match rhs.unspan() {
        Value::Call(d, args) if *d == get_field => match args.first().map(Value::unspan) {
            Some(Value::Var(b)) => Some(*b),
            _ => None,
        },
        Value::Block(bl) => match bl.operators.last().map(Value::unspan) {
            Some(Value::Var(b))
                if bl.operators.iter().any(|op| {
                    matches!(op.unspan(), Value::Call(d, a) if *d == database
                        && matches!(a.first().map(Value::unspan), Some(Value::Var(x)) if x == b))
                }) =>
            {
                Some(*b)
            }
            _ => None,
        },
        _ => None,
    }
}

/// The locals some `Set` assigns outside every loop — the function-scope bindings.
fn assigned_outside_loops(code: &Value) -> HashSet<u16> {
    fn walk(n: &Value, out: &mut HashSet<u16>) {
        match n.unspan() {
            Value::Loop(_) => {}
            Value::Set(v, rhs) => {
                out.insert(*v);
                walk(rhs, out);
            }
            other => other.for_each_child(&mut |c| walk(c, out)),
        }
    }
    let mut out = HashSet::default();
    walk(code, &mut out);
    out
}

/// The backing a statement RE-MINTS or resets in place, read before anything in the statement
/// reads it: `OpDatabase(b, …)`; a loop buffer's `if OpRefIsNull(b) { mint } else { reset }`;
/// or an insert or block that starts with `OpDatabase(b, …)` (a rebind's fresh store).
fn remint_of(op: &Value, database: u32, is_null: u32) -> Option<u16> {
    match op.unspan() {
        Value::Call(d, args) if *d == database => match args.first().map(Value::unspan) {
            Some(Value::Var(b)) => Some(*b),
            _ => None,
        },
        Value::If(cond, _, _) => match cond.unspan() {
            Value::Call(d, args) if *d == is_null => match args.first().map(Value::unspan) {
                Some(Value::Var(b)) => Some(*b),
                _ => None,
            },
            _ => None,
        },
        Value::Insert(ops) => ops.first().and_then(|f| remint_of(f, database, u32::MAX)),
        Value::Block(bl) => bl
            .operators
            .first()
            .and_then(|f| remint_of(f, database, u32::MAX)),
        _ => None,
    }
}

/// The local whose record `op` copies aside into `__disp_N`, for the hook of the value that the
/// next mint displaces: `if OpConvBoolFromRef(b) { OpDatabase(__disp_N, …); OpCopyRecord(b, …) }`.
fn set_aside(op: &Value, data: &Data) -> Option<u16> {
    let Value::If(test, then, _) = op.unspan() else {
        return None;
    };
    let (Value::Call(_, asked), Value::Insert(ops)) = (test.unspan(), then.unspan()) else {
        return None;
    };
    let Value::Call(copy, args) = ops.last()?.unspan() else {
        return None;
    };
    match (asked.first()?.unspan(), args.first()?.unspan()) {
        (Value::Var(a), Value::Var(b)) if a == b && data.def(*copy).name() == "OpCopyRecord" => {
            Some(*b)
        }
        _ => None,
    }
}

/// `record` is there and its store is live: a slot read through it is safe.
fn record_live(record: u16, data: &Data) -> Value {
    v_if(
        Value::Call(data.def_nr("OpRefIsNull"), vec![Value::Var(record)]),
        Value::Boolean(false),
        Value::Call(data.def_nr("OpStoreLive"), vec![Value::Var(record)]),
    )
}

fn slot_read(s: Slot, data: &Data) -> Value {
    Value::Call(
        data.def_nr("OpGetDbRef"),
        vec![Value::Var(s.record), Value::Int(s.off)],
    )
}

/// Let-go point 1 — the RE-MINT of a backing (`OpDatabase(b, …)` inside a loop): where a
/// record's capture slot holds `b`'s store, the record keeps it and `b` is detached first, so
/// the mint makes a FRESH store (`@FR-O-Latest`: the record keeps the store the capture named
/// at its build).  The model is `@FR-G-Arg-Rebind`'s `detach_if_frame_held`.
fn detach_held_backing(code: &mut Value, facts: &Rebound, data: &Data) {
    let database = data.def_nr("OpDatabase");
    // backing -> every slot that can hold its store, with the local it captures.
    let mut held_by: HashMap<u16, Vec<(Slot, u16)>> = HashMap::default();
    for (c, bs) in &facts.backings {
        if let Some(ss) = facts.slots.get(c) {
            for b in bs {
                let e = held_by.entry(*b).or_default();
                for s in ss {
                    if !e.contains(&(*s, *c)) {
                        e.push((*s, *c));
                    }
                }
            }
        }
    }
    let is_null = data.def_nr("OpRefIsNull");
    // A value with a `drop` is copied aside ahead of the mint, for the hook of what the mint
    // displaces.  A store that goes to a record is not displaced, so the let-go comes before
    // that copy (`@FR-H-Drop`).
    let mut let_go = None;
    insert_in_loops(code, false, &mut |op| {
        let aside = set_aside(op, data);
        let Some(b) = aside.or_else(|| remint_of(op, database, is_null)) else {
            return Vec::new();
        };
        if aside.is_none() && let_go.take() == Some(b) {
            return Vec::new();
        }
        let_go = aside;
        let Some(slots) = held_by.get(&b) else {
            return Vec::new();
        };
        slots
            .iter()
            .map(|&(s, c)| detach_if_held(b, s, c, facts, data))
            .collect()
    });
}

/// `b` lets go of its store where the live record's slot `s` holds it: the record keeps the
/// store, and `b` is reset to the sentinel.  A record capture with an OWNER slot takes the store
/// over there, so its cascade releases it and the frame's own name is cleared (`@FR-L-CapOwn`).
fn detach_if_held(b: u16, s: Slot, c: u16, facts: &Rebound, data: &Data) -> Value {
    let same = Value::Call(
        data.def_nr("OpDistinctStore"),
        vec![Value::Var(b), slot_read(s, data)],
    );
    let mut detach = v_set(b, Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new()));
    if let Some(&own) = facts.owners.get(&(s.record, c)) {
        let take = Value::Call(
            data.def_nr("OpSetDbRef"),
            vec![Value::Var(s.record), Value::Int(own), slot_read(s, data)],
        );
        detach = Value::Insert(vec![take, detach]);
    }
    v_if(
        record_live(s.record, data),
        v_if(same, Value::Null, detach),
        Value::Null,
    )
}

/// Let-go point 5 — the EXIT of the loop that rebuilds a record that STAYS in the frame (not
/// pass-confined, not leaving): the record owns what it captured and releases it at its death,
/// and a frame backing (`__vdb_N`) whose store its slot still holds lets go of it here, where
/// the record is certainly live.  Without it a loop that ran once leaves the declaration's
/// backing naming the store the record captured, and the frame end frees it twice — in either
/// order (`@FR-L-CapOwn`, `@FR-H-FreeTwice`).  A backing that is the captured local itself
/// stays: the local is read after the loop.
fn detach_backings_at_loop_exit(
    code: &mut Value,
    facts: &Rebound,
    leaving: &HashSet<u16>,
    vars: &Function,
    data: &Data,
) {
    let mut held: Vec<Held> = Vec::new();
    for (c, ss) in &facts.slots {
        for s in ss {
            if leaving.contains(&s.record)
                || facts.confined.contains(s)
                || !cascade_frees_slot(data, vars, *s)
            {
                continue;
            }
            for b in facts.backings.get(c).into_iter().flatten() {
                if *b != *c && !held.contains(&(*b, *s, *c)) {
                    held.push((*b, *s, *c));
                }
            }
        }
    }
    if held.is_empty() {
        return;
    }
    let hosts = if crate::env_once!(crate::keys::env_set("LOFT_NO_INNER_LOOP_LET_GO")) {
        HashMap::default()
    } else {
        host_scopes(code, &held, vars, data)
    };
    let set_dbref = data.def_nr("OpSetDbRef");
    after_loops(code, &held, &mut |lp, held| {
        // Only after a loop that builds the record: its slot is written inside.
        let builds = |s: Slot| {
            lp.any_node(&mut |n| {
                matches!(n.unspan(), Value::Call(d, a) if *d == set_dbref
                    && matches!(a.first().map(Value::unspan), Some(Value::Var(w)) if *w == s.record)
                    && matches!(a.get(1).map(Value::unspan), Some(Value::Int(o)) if *o == s.off))
            })
        };
        let built: Vec<Held> = held
            .iter()
            .filter(|&&(_, s, _)| builds(s))
            .copied()
            .collect();
        // A struct that a pass of this loop declares is gone after it: its record lets go inside.
        let within = scopes_of_blocks(lp);
        let (inner, built): (Vec<Held>, Vec<Held>) = built.into_iter().partition(|(_, s, _)| {
            hosts
                .get(&s.record)
                .is_some_and(|scope| within.contains(scope))
        });
        if !crate::env_once!(crate::keys::env_set("LOFT_NO_RETURN_IN_LOOP_LET_GO")) {
            let_go_at_returns(lp, &built, facts, data);
        }
        let after = built
            .iter()
            .map(|&(b, s, c)| detach_if_held(b, s, c, facts, data))
            .collect();
        (after, inner)
    });
    forget_records_of_a_new_host(code, &hosts, data);
}

/// A backing local, the capture slot that can hold its store, and the captured local.
type Held = (u16, Slot, u16);

/// The scope of the struct each record of `held` is built into (`W = OpChildRec(<place in h>, …)`),
/// where a loop's pass declares that struct.
fn host_scopes(code: &Value, held: &[Held], vars: &Function, data: &Data) -> HashMap<u16, u16> {
    let child_rec = data.def_nr("OpChildRec");
    let mut in_loops: HashSet<u16> = HashSet::default();
    let mut out: HashMap<u16, u16> = HashMap::default();
    code.walk(&mut |n| match n.unspan() {
        lp @ Value::Loop(_) => in_loops.extend(scopes_of_blocks(lp)),
        Value::Set(w, rhs) if held.iter().any(|(_, s, _)| s.record == *w) => {
            if let Value::Call(d, args) = rhs.unspan()
                && *d == child_rec
                && let Some(h) = args
                    .first()
                    .and_then(|a| crate::use_analysis::place_root(a, data))
            {
                out.insert(*w, vars.scope(h));
            }
        }
        _ => {}
    });
    out.retain(|_, scope| in_loops.contains(scope));
    out
}

/// Where a pass declares the struct afresh it holds no closure yet: the record local names the one
/// the last pass released with its struct, and a let-go point would ask that record.
fn forget_records_of_a_new_host(code: &mut Value, hosts: &HashMap<u16, u16>, data: &Data) {
    if hosts.is_empty() {
        return;
    }
    if let Value::Block(bl) | Value::Loop(bl) = code.unspan_mut() {
        let mut fresh: Vec<u16> = hosts
            .iter()
            .filter(|(_, scope)| **scope == bl.scope)
            .map(|(w, _)| *w)
            .collect();
        fresh.sort_unstable();
        for w in fresh {
            let none = Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new());
            bl.operators.insert(0, v_set(w, none));
        }
    }
    code.for_each_child_mut(&mut |ch| forget_records_of_a_new_host(ch, hosts, data));
}

/// A `return` inside the loop is the frame's end on that path: the releases it makes there find
/// each backing a staying record holds let go of, as they do after the loop.
/// `LOFT_NO_RETURN_IN_LOOP_LET_GO=1` leaves them as the scope pass placed them.
fn let_go_at_returns(n: &mut Value, held: &[Held], facts: &Rebound, data: &Data) {
    n.for_each_child_mut(&mut |ch| let_go_at_returns(ch, held, facts, data));
    let ops = match n.unspan_mut() {
        Value::Block(bl) => &mut bl.operators,
        Value::Insert(ops) => ops,
        _ => return,
    };
    if !ops.iter().any(|op| matches!(op.unspan(), Value::Return(_))) {
        return;
    }
    for op in std::mem::take(ops) {
        if let Some(gone) = released_local(&op, data) {
            for &(b, s, c) in held.iter().filter(|(b, _, _)| *b == gone) {
                ops.push(detach_if_held(b, s, c, facts, data));
            }
        }
        ops.push(op);
    }
}

/// Does the record `s.record` names release the store its slot holds, at its death?  Read off
/// its type's live drop cascade (`OpFreeRef(OpGetDbRef(self, off))`): a record that BORROWS the
/// capture (`mark_borrowed_captures`) has that walk stripped or its cascade retired, and handing
/// it a store would leave the store to nobody.
pub(super) fn cascade_frees_slot(data: &Data, vars: &Function, s: Slot) -> bool {
    let crate::data::Type::Reference(d, _) = vars.tp(s.record).base() else {
        return false;
    };
    let drop = data.drop_cascade_nr(*d);
    if drop == u32::MAX {
        return false;
    }
    let (free, get) = (data.def_nr("OpFreeRef"), data.def_nr("OpGetDbRef"));
    let mut frees = false;
    data.body(drop).code().walk(&mut |n| {
        if let Value::Call(op, a) = n.unspan()
            && *op == free
            && let [inner] = a.as_slice()
            && let Value::Call(g, b) = inner.unspan()
            && *g == get
            && let [_, off] = b.as_slice()
            && matches!(off.unspan(), Value::Int(o) if *o == s.off)
        {
            frees = true;
        }
    });
    frees
}

/// Let-go point 5 over every function: run after `mark_borrowed_captures`, which settles which
/// records own their captures (`cascade_frees_slot` reads its verdict off the cascades).
pub(super) fn detach_staying_record_backings(data: &mut Data, fresh: &[u32]) {
    if !crate::keys::staying_record_takes_backing()
        || crate::env_once!(std::env::var_os("LOFT_NO_REBOUND_CAPTURES").is_some())
    {
        return;
    }
    for &d_nr in fresh {
        if !matches!(data.def(d_nr).def_type, DefType::Function) {
            continue;
        }
        let Some(facts) = rebound_facts(data.body(d_nr).code(), data.body(d_nr).variables(), data)
        else {
            continue;
        };
        let mut code = data.body(d_nr).code.clone();
        let leaving = leaving_records(&code, data.body(d_nr).variables(), data);
        detach_backings_at_loop_exit(
            &mut code,
            &facts,
            &leaving,
            data.body(d_nr).variables(),
            data,
        );
        data.bodies[d_nr as usize].code = code;
    }
}

/// Insert, after every `Loop` statement no other `Loop` encloses, the statements `pick` answers for
/// `held`; `pick` may rewrite the loop.  What it answers beside them is asked again of the loops in
/// that one.
fn after_loops(
    code: &mut Value,
    held: &[Held],
    pick: &mut dyn FnMut(&mut Value, &[Held]) -> (Vec<Value>, Vec<Held>),
) {
    if matches!(code.unspan(), Value::Loop(_)) {
        return;
    }
    if let Value::Block(bl) = code.unspan_mut() {
        after_loops_of(&mut bl.operators, held, pick);
    }
    code.for_each_child_mut(&mut |ch| after_loops(ch, held, pick));
}

fn after_loops_of(
    ops: &mut Vec<Value>,
    held: &[Held],
    pick: &mut dyn FnMut(&mut Value, &[Held]) -> (Vec<Value>, Vec<Held>),
) {
    let mut out = Vec::with_capacity(ops.len());
    for mut op in std::mem::take(ops) {
        let mut extra = Vec::new();
        if matches!(op.unspan(), Value::Loop(_)) {
            let (after, inner) = pick(&mut op, held);
            extra = after;
            if !inner.is_empty()
                && let Value::Loop(bl) = op.unspan_mut()
            {
                after_loops_of(&mut bl.operators, &inner, pick);
                for o in &mut bl.operators {
                    after_loops(o, &inner, pick);
                }
            }
        }
        out.push(op);
        out.extend(extra);
    }
    *ops = out;
}

/// The capture slots a BUILD statement writes: a fn-ref local's build
/// (`g = { OpDatabase(W); OpSetDbRef(W, off, c); …; FnRef }`) or a fn field's
/// (`fn_ref_field_set`), each `(slot, captured local)`.
///
/// A slot of a field's record with an owner slot beside it is left out: the store goes with the
/// displaced record (`displaced_owner`), except for the pairs `named`.
fn slots_written_by(
    op: &Value,
    facts: &Rebound,
    named: &HashSet<(u16, u16)>,
    data: &Data,
) -> Vec<(Slot, u16)> {
    let mut out = Vec::new();
    match op.unspan() {
        Value::Set(_, rhs) if matches!(rhs.unspan(), Value::Block(b) if b.name == "fn_ref_with_closure") =>
        {
            written_by_build(rhs.unspan(), facts, data, &mut out);
        }
        build @ Value::Block(b) => {
            if matches!(b.name, "fn_ref_field_set" | crate::parser::FN_FIELD_REPLACE) {
                written_by_build(build, facts, data, &mut out);
                if !crate::keys::displaced_owner_release_off() {
                    // Read by the capture's own slot or by the owner slot the witness fills.
                    out.retain(|(s, c)| {
                        !facts.owners.iter().any(|(pair, own)| {
                            pair.0 == s.record
                                && (pair.1 == *c || *own == s.off)
                                && !named.contains(pair)
                        })
                    });
                }
            }
        }
        value => {
            if !crate::env_once!(crate::keys::env_set("LOFT_NO_ARGUMENT_REBUILD_RELEASE")) {
                builds_in_value(value, facts, data, &mut out);
            }
        }
    }
    out
}

/// `@FR-L-CapKeep` — the builds a statement's own value holds, `each(fn(…) { … })` among them.
/// A block or loop is not stepped into, its statements being asked themselves, nor an `if`'s
/// arm, where the build may not run.
fn builds_in_value(n: &Value, facts: &Rebound, data: &Data, out: &mut Vec<(Slot, u16)>) {
    match n.unspan() {
        build @ Value::Block(b) => {
            if b.name == "fn_ref_with_closure" {
                let mut written = Vec::new();
                written_by_build(build, facts, data, &mut written);
                // (A capture with an owner slot is released by the build itself.)
                out.extend(
                    written
                        .into_iter()
                        .filter(|(s, c)| !facts.owners.contains_key(&(s.record, *c))),
                );
            }
        }
        Value::Loop(_) => {}
        Value::If(cond, _, _) => builds_in_value(cond, facts, data, out),
        other => other.for_each_child(&mut |ch| builds_in_value(ch, facts, data, out)),
    }
}

/// The slots the build block `build` writes and does not release itself.
fn written_by_build(build: &Value, facts: &Rebound, data: &Data, out: &mut Vec<(Slot, u16)>) {
    let set_dbref = data.def_nr("OpSetDbRef");
    let get_dbref = data.def_nr("OpGetDbRef");
    let frees = [data.def_nr("OpFreeRef"), data.def_nr("OpFreeRefIfDistinct")];
    // The slots the build already releases itself (a record capture's rebuild,
    // `OpFreeRefIfDistinct(OpGetDbRef(old, off), c)`, or `OpFreeRef` of the slot where it takes a
    // copy of its own): those are not released twice.
    let mut released: Vec<i32> = Vec::new();
    build.any_node(&mut |n| {
        if let Value::Call(d, args) = n.unspan()
            && frees.contains(d)
            && let Some(Value::Call(g, gargs)) = args.first().map(Value::unspan)
            && *g == get_dbref
            && let Some(Value::Int(off)) = gargs.get(1).map(Value::unspan)
        {
            released.push(*off);
        }
        false
    });
    build.any_node(&mut |n| {
        if let Value::Call(d, args) = n.unspan()
            && *d == set_dbref
            && let (Some(Value::Var(w)), Some(Value::Int(off)), Some(Value::Var(c))) = (
                args.first().map(Value::unspan),
                args.get(1).map(Value::unspan),
                args.get(2).map(Value::unspan),
            )
        {
            let s = Slot {
                record: *w,
                off: *off,
            };
            if facts.slots.get(c).is_some_and(|ss| ss.contains(&s))
                && !released.contains(off)
                && !out.contains(&(s, *c))
            {
                out.push((s, *c));
            }
        }
        false
    });
}

/// Let-go point 2 — the REBUILD of a record (each run of the build is its own record,
/// `@FR-L-CapKeep`): the store the record captured on its previous run is released here unless
/// another name still holds it — the captured local itself, one of its backings, or another
/// record's slot for it.  Placed before the build statement, where the record local still
/// names the previous run's record.
fn release_on_rebuild(code: &mut Value, facts: &Rebound, vars: &Function, data: &Data) {
    let named = super::displaced_owner::owned_while_named(data, vars, code);
    insert_in_loops(code, false, &mut |op| {
        let written = slots_written_by(op, facts, &named, data);
        // Of two records that share a store and are both rebuilt here, the last one asked
        // releases it.
        (0..written.len())
            .map(|k| {
                let (s, c) = written[k];
                release_unless_named(s, c, facts, vars, data, &HashSet::default(), &written[..k])
            })
            .collect()
    });
}

/// Free the store slot `s` of a live record holds unless another name still holds it — the
/// captured local `c`, one of its backings, or another record's slot for it.  A local of a block
/// whose scope is in `ended` names nothing where the release stands.
fn release_unless_named(
    s: Slot,
    c: u16,
    facts: &Rebound,
    vars: &Function,
    data: &Data,
    ended: &HashSet<u16>,
    asked: &[(Slot, u16)],
) -> Value {
    let distinct = data.def_nr("OpDistinctStore");
    let held = data.def_nr("OpConvBoolFromRef");
    let live = data.def_nr("OpStoreLive");
    let free = data.def_nr("OpFreeRef");
    let old = slot_read(s, data);
    let mut others: Vec<Value> = vec![Value::Var(c)];
    others.extend(
        facts
            .backings
            .get(&c)
            .into_iter()
            .flatten()
            .filter(|b| **b != c)
            .map(|b| Value::Var(*b)),
    );
    // Distinct from every frame name, folded as `&&` lowers.
    let mut test = Value::Call(free, vec![old.clone()]);
    // `@FR-H-Drop` — a value with hooks runs them first, and the slot lets go of it: the build
    // then copies the record it displaces to run ITS hooks (`Scopes::displaced_drop`), and that
    // copy must find the slot empty.
    let hooks = data.release_cascade_nr(vars.tp(c));
    if hooks != u32::MAX {
        let clear = vec![
            Value::Var(s.record),
            Value::Int(s.off),
            Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new()),
        ];
        test = Value::Insert(vec![
            Value::Call(hooks, vec![old.clone()]),
            test,
            Value::Call(data.def_nr("OpSetDbRef"), clear),
        ]);
    }
    others.retain(|o| !matches!(o, Value::Var(x) if ended.contains(&vars.scope(*x))));
    for other in others.into_iter().rev() {
        test = v_if(
            Value::Call(distinct, vec![old.clone(), other]),
            test,
            Value::Null,
        );
    }
    // …and from every other record's slot for the same local.
    for o in facts.slots.get(&c).into_iter().flatten().rev() {
        if *o == s || asked.iter().any(|(a, _)| a == o) {
            continue;
        }
        let same = v_if(
            Value::Call(distinct, vec![old.clone(), slot_read(*o, data)]),
            Value::Boolean(false),
            Value::Boolean(true),
        );
        test = v_if(
            v_if(record_live(o.record, data), same, Value::Boolean(false)),
            Value::Null,
            test,
        );
    }
    let present = v_if(
        Value::Call(held, vec![old.clone()]),
        Value::Call(live, vec![old]),
        Value::Boolean(false),
    );
    v_if(
        record_live(s.record, data),
        v_if(present, test, Value::Null),
        Value::Null,
    )
}

/// Let-go point 4 (loft#2459) — the FRAME's end for a pass-confined record: it borrows what it
/// captured, so a store detached from under its last pass is released here, before the frame
/// frees the record, unless a frame name still holds it.
///
/// The record's own cascade stays the statement right before its free, and the releases follow
/// the cascade: `cascade_before_record_frees` places a cascade before every free of a record and
/// reuses the one it finds just before it, so a release put between the two would have it run
/// the cascade a second time, over an owner slot the first run already released
/// (`@FR-L-CapOwn`'s one release, `@FR-H-FreeTwice`).  A free with no cascade before it gets the
/// releases in front of it.
fn release_confined_at_end(code: &mut Value, facts: &Rebound, vars: &Function, data: &Data) {
    if facts.confined.is_empty() {
        return;
    }
    let free = data.def_nr("OpFreeRef");
    let releases = |op: &Value, ended: &HashSet<u16>| -> Option<(u16, Vec<Value>)> {
        let Value::Call(d, args) = op.unspan() else {
            return None;
        };
        let Some(Value::Var(w)) = args.first().map(Value::unspan) else {
            return None;
        };
        if *d != free {
            return None;
        }
        let mut out: Vec<Value> = Vec::new();
        for (c, ss) in &facts.slots {
            for s in ss {
                if s.record == *w && facts.confined.contains(s) {
                    out.push(release_unless_named(*s, *c, facts, vars, data, ended, &[]));
                }
            }
        }
        (!out.is_empty()).then_some((*w, out))
    };
    let blocks = scopes_of_blocks(code);
    lists_outside_loops(code, &blocks, &mut |list, ended| {
        for at in 0..list.len() {
            let Some((w, mut out)) = releases(&list[at], ended) else {
                continue;
            };
            if at > 0
                && !crate::keys::release_after_cascade_off()
                && super::drops::scope_hook_var(&list[at - 1], data) == Some(w)
            {
                out.insert(0, list[at - 1].clone());
                list[at - 1] = Value::Insert(out);
            } else {
                out.push(list[at].clone());
                list[at] = Value::Insert(out);
            }
        }
    });
}

/// The scopes of every block of `code`.  (0 is no block's: a local of the whole function has it.)
fn scopes_of_blocks(code: &Value) -> HashSet<u16> {
    let mut scopes = HashSet::default();
    code.walk(&mut |n| {
        if let Value::Block(bl) | Value::Loop(bl) = n.unspan() {
            scopes.insert(bl.scope);
        }
    });
    scopes.remove(&0);
    scopes.remove(&u16::MAX);
    scopes
}

/// Hand every block's statement list outside a `Loop` to `patch`, with the scopes of the blocks
/// that do not enclose it: a local of one of those names nothing there.
fn lists_outside_loops(
    code: &mut Value,
    others: &HashSet<u16>,
    patch: &mut dyn FnMut(&mut Vec<Value>, &HashSet<u16>),
) {
    if matches!(code.unspan(), Value::Loop(_)) {
        return;
    }
    if let Value::Block(bl) = code.unspan_mut() {
        let mut outside = others.clone();
        outside.remove(&bl.scope);
        patch(&mut bl.operators, &outside);
        for op in &mut bl.operators {
            lists_outside_loops(op, &outside, patch);
        }
        return;
    }
    code.for_each_child_mut(&mut |ch| lists_outside_loops(ch, others, patch));
}

/// Insert, before every statement `pick` answers for, the statements it answers — only for
/// statements inside a `Loop`.
fn insert_in_loops(code: &mut Value, in_loop: bool, pick: &mut dyn FnMut(&Value) -> Vec<Value>) {
    let inner = in_loop || matches!(code.unspan(), Value::Loop(_));
    if inner && let Value::Block(bl) | Value::Loop(bl) = code.unspan_mut() {
        let mut at = 0;
        while at < bl.operators.len() {
            let before = pick(&bl.operators[at]);
            let n = before.len();
            for (k, op) in before.into_iter().enumerate() {
                bl.operators.insert(at + k, op);
            }
            at += n + 1;
        }
    }
    code.for_each_child_mut(&mut |ch| insert_in_loops(ch, inner, pick));
}

/// The record locals whose record LEAVES the frame: a fn field's record whose host the
/// function returns (`W = OpChildRec(OpGetField(h, …), …)`, `return h`), or a fn-ref local's
/// record the function returns (`g = { …; FnRef(_, W) }`, `return g`).
fn leaving_records(code: &Value, vars: &Function, data: &Data) -> HashSet<u16> {
    let child_rec = data.def_nr("OpChildRec");
    let get_field = data.def_nr("OpGetField");
    let mut holder: HashMap<u16, u16> = HashMap::default();
    let mut returned: HashSet<u16> = HashSet::default();
    code.any_node(&mut |n| {
        match n.unspan() {
            Value::Set(w, rhs) if vars.label(*w).starts_with("___clos_") => {
                if let Value::Call(d, args) = rhs.unspan()
                    && *d == child_rec
                    && let Some(Value::Call(g, gargs)) = args.first().map(Value::unspan)
                    && *g == get_field
                    && let Some(Value::Var(h)) = gargs.first().map(Value::unspan)
                {
                    holder.insert(*w, *h);
                }
            }
            Value::Set(g, rhs) => {
                rhs.any_node(&mut |m| {
                    if let Value::FnRef(_, w, _) = m.unspan()
                        && *w != u16::MAX
                        && vars.label(*w).starts_with("___clos_")
                    {
                        holder.insert(*w, *g);
                    }
                    false
                });
            }
            Value::Return(v) => {
                if let Value::Var(x) = v.unspan() {
                    returned.insert(*x);
                }
            }
            _ => {}
        }
        false
    });
    holder
        .into_iter()
        .filter(|(_, h)| returned.contains(h))
        .map(|(w, _)| w)
        .collect()
}

/// The local a frame release frees: `OpFreeRef(x)`, `OpFreeRefIfDistinct(x, …)`, or the
/// conditional `if <a record is there> null else OpFreeRef(x)` a loop build's capture gets.
pub(super) fn released_local(op: &Value, data: &Data) -> Option<u16> {
    let free = data.def_nr("OpFreeRef");
    let free_distinct = data.def_nr("OpFreeRefIfDistinct");
    match op.unspan() {
        Value::Call(d, args) if *d == free || *d == free_distinct => {
            match args.first().map(Value::unspan) {
                Some(Value::Var(x)) => Some(*x),
                _ => None,
            }
        }
        Value::If(_, t, e) if matches!(t.unspan(), Value::Null) => released_local(e, data),
        _ => None,
    }
}

/// Let-go point 3 — the FRAME's end: a release of the captured local or one of its backings
/// stands down where a record that LEAVES the frame holds that store (its cascade is the
/// release, `@FR-L-CapOwn`), decided by identity rather than by the record's presence — the
/// loop's last pass may have re-assigned the local after its build, or built it after the
/// re-assignment.  Only releases outside the loop are frame-end ones.
fn keep_leaving_captures(code: &mut Value, facts: &Rebound, leaving: &HashSet<u16>, data: &Data) {
    let distinct = data.def_nr("OpDistinctStore");
    let free = data.def_nr("OpFreeRef");
    // released local -> the leaving slots that can hold its store.
    let mut kept_by: HashMap<u16, Vec<Slot>> = HashMap::default();
    for (c, ss) in &facts.slots {
        let leave: Vec<Slot> = ss
            .iter()
            .filter(|s| leaving.contains(&s.record))
            .copied()
            .collect();
        if leave.is_empty() {
            continue;
        }
        let mut names = vec![*c];
        names.extend(facts.backings.get(c).into_iter().flatten().copied());
        for x in names {
            let e = kept_by.entry(x).or_default();
            for s in &leave {
                if !e.contains(s) {
                    e.push(*s);
                }
            }
        }
    }
    if kept_by.is_empty() {
        return;
    }
    wrap_outside_loops(code, &mut |op| {
        let x = released_local(op, data)?;
        let slots = kept_by.get(&x)?;
        // `@FR-O-Complete`, `@FR-H-FreeTwice` — a captured local every assignment binds to a
        // store a BACKING minted (`c = OpGetField(__vdb_N, …)`) only ever names a backing's
        // store, and that backing's own release, decided here the same way, frees it.  Its
        // release would free the same store a second time where the leaving record holds an
        // earlier pass's store, not the last one.
        if facts.slots.contains_key(&x)
            && !facts.unbacked.contains(&x)
            && facts
                .backings
                .get(&x)
                .is_some_and(|b| !b.is_empty() && !b.contains(&x))
            && crate::keys::backed_capture_stand_down()
        {
            return Some(Value::Null);
        }
        // The presence-decided form: its release is the plain one, decided here by identity.
        let release = match op.unspan() {
            Value::If(..) => Value::Call(free, vec![Value::Var(x)]),
            _ => op.clone(),
        };
        Some(slots.iter().rev().fold(release, |rest, &s| {
            let same = v_if(
                Value::Call(distinct, vec![Value::Var(x), slot_read(s, data)]),
                Value::Boolean(false),
                Value::Boolean(true),
            );
            v_if(
                v_if(record_live(s.record, data), same, Value::Boolean(false)),
                Value::Null,
                rest,
            )
        }))
    });
}

/// Replace every statement outside a `Loop` that `wrap` answers for with its answer.
fn wrap_outside_loops(code: &mut Value, wrap: &mut dyn FnMut(&Value) -> Option<Value>) {
    if matches!(code.unspan(), Value::Loop(_)) {
        return;
    }
    if let Value::Block(bl) = code.unspan_mut() {
        for op in &mut bl.operators {
            if let Some(w) = wrap(op) {
                *op = w;
            }
        }
    }
    code.for_each_child_mut(&mut |ch| wrap_outside_loops(ch, wrap));
}

/// Does a closure record built in `code` capture `c`?
fn captured_in(code: &Value, c: u16, vars: &Function, data: &Data) -> bool {
    let set_dbref = data.def_nr("OpSetDbRef");
    code.any_node(&mut |n| {
        matches!(n, Value::Call(d, args) if *d == set_dbref
            && matches!(args.first().map(Value::unspan), Some(Value::Var(r))
                if vars.label(*r).starts_with("___clos_"))
            && matches!(args.get(2).map(Value::unspan), Some(Value::Var(x)) if *x == c))
    })
}

/// `@FR-E-Asgn`, `@FR-L-CapRebind` — `x = P { k: each(fn(..) { x.k + 1 }) }` builds the literal in a
/// work record.  Once `x` has the literal, the owner witness of `x` takes the store over and the
/// work record is empty again: one of them releases it, and a loop's next pass does not empty the
/// record the closure in the literal reads.
/// `LOFT_NO_READ_REBUILD_LET_GO=1` leaves the store with the work record.
fn hand_over_rebuilt(code: &mut Value, vars: &Function, data: &Data) {
    if let Value::Set(c, rhs) = code.unspan()
        && let Some(own) = vars.owner_witness(*c)
        && captured_in(rhs, *c, vars, data)
        && let Some(handed) = handed_over(*c, own, rhs, vars, data)
    {
        *code = handed;
        return;
    }
    code.for_each_child_mut(&mut |ch| hand_over_rebuilt(ch, vars, data));
}

/// `c = value` with the store of each literal in it handed to `own`; a choice is made first and
/// assigned in its arms.  `None` where no arm is a literal built in a work record.
fn handed_over(c: u16, own: u16, value: &Value, vars: &Function, data: &Data) -> Option<Value> {
    if let Value::If(cond, yes, no) = value.unspan() {
        let (y, n) = (
            handed_over(c, own, yes, vars, data),
            handed_over(c, own, no, vars, data),
        );
        if y.is_none() && n.is_none() {
            return None;
        }
        return Some(v_if(
            (**cond).clone(),
            y.unwrap_or_else(|| v_set(c, (**yes).clone())),
            n.unwrap_or_else(|| v_set(c, (**no).clone())),
        ));
    }
    let w = built_backing(value.unspan(), data.def_nr("OpDatabase"), u32::MAX)?;
    if w == c {
        return None;
    }
    let call = |op: &str, args: Vec<Value>| Value::Call(data.def_nr(op), args);
    let mut ops = vec![v_set(c, value.clone())];
    ops.extend(super::drops::drop_hook(vars, own, data));
    ops.extend([
        call("OpFreeRef", vec![Value::Var(own)]),
        v_set(own, call("OpRefAlias", vec![Value::Var(w)])),
        v_set(w, call("OpNullRefSentinel", Vec::new())),
    ]);
    Some(Value::Insert(ops))
}

/// loft#3079 — the store a keyed rebind mints where a closure record still shares the local's
/// (`Parser::keyed_rebind_mint`) asks each record built over the local in turn.  One that ended
/// with the call it was an argument of shares nothing: its question goes, and with no other left
/// the mint does, so the rebind clears and refills the local's store in place.
fn rebind_in_place_after_call(
    code: &mut Value,
    ended: &HashSet<u32>,
    vars: &Function,
    data: &Data,
) {
    let (init, is_null) = (data.def_nr("OpInitRefSentinel"), data.def_nr("OpRefIsNull"));
    let ended_record = |w: u16| matches!(vars.tp(w).base(), crate::data::Type::Reference(rec, _) if ended.contains(rec));
    let is_ended = |test: &Value| {
        matches!(test.unspan(), Value::If(c, _, _)
            if matches!(c.unspan(), Value::Call(d, a) if *d == is_null
                && matches!(a.first().map(Value::unspan), Some(Value::Var(w)) if ended_record(*w))))
    };
    if let Value::If(test, mint, _) = code.unspan_mut()
        && matches!(mint.unspan(), Value::Insert(ops)
            if matches!(ops.first().map(Value::unspan), Some(Value::Call(d, _)) if *d == init))
    {
        unless_ended(test, &is_ended);
        if matches!(test.unspan(), Value::Boolean(false)) {
            *code = Value::Null;
        }
        return;
    }
    code.for_each_child_mut(&mut |ch| rebind_in_place_after_call(ch, ended, vars, data));
}

/// `if <record w shares> true else <the other records>`, without the records `is_ended` names.
fn unless_ended(test: &mut Value, is_ended: &dyn Fn(&Value) -> bool) {
    let Value::If(this, _, rest) = test.unspan_mut() else {
        return;
    };
    unless_ended(rest, is_ended);
    if is_ended(this) {
        *test = std::mem::replace(&mut **rest, Value::Null);
    }
}

/// loft#2357's three let-go points, over every function whose closures capture a local the
/// loop re-assigns.  Runs after the scope pass, which placed every other release.
pub(super) fn release_rebound_captures(data: &mut Data, fresh: &[u32]) {
    // The A/B switch for a bisect: the scope pass's releases as they stood without this pass.
    if crate::env_once!(std::env::var_os("LOFT_NO_REBOUND_CAPTURES").is_some()) {
        return;
    }
    for &d_nr in fresh {
        if !matches!(data.def(d_nr).def_type, DefType::Function) {
            continue;
        }
        let ended = super::closure_keep::records_ended_by_call(
            data,
            data.body(d_nr).variables(),
            data.body(d_nr).code(),
        );
        if !ended.is_empty() {
            let mut code = data.body(d_nr).code.clone();
            rebind_in_place_after_call(&mut code, &ended, data.body(d_nr).variables(), data);
            data.bodies[d_nr as usize].code = code;
        }
        let vars = data.body(d_nr).variables();
        if (0..vars.count()).any(|v| vars.label(v).starts_with("___clos_"))
            && !crate::env_once!(crate::keys::env_set("LOFT_NO_READ_REBUILD_LET_GO"))
        {
            let mut code = data.body(d_nr).code.clone();
            hand_over_rebuilt(&mut code, data.body(d_nr).variables(), data);
            data.bodies[d_nr as usize].code = code;
        }
        let Some(facts) = rebound_facts(data.body(d_nr).code(), data.body(d_nr).variables(), data)
        else {
            continue;
        };
        let mut code = data.body(d_nr).code.clone();
        detach_held_backing(&mut code, &facts, data);
        release_on_rebuild(&mut code, &facts, data.body(d_nr).variables(), data);
        release_confined_at_end(&mut code, &facts, data.body(d_nr).variables(), data);
        let leaving = leaving_records(&code, data.body(d_nr).variables(), data);
        if !leaving.is_empty() {
            keep_leaving_captures(&mut code, &facts, &leaving, data);
        }
        data.bodies[d_nr as usize].code = code;
    }
}
