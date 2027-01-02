// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! Hidden RETURN BUFFERS minted once: a call's record buffer allocated once and refilled, and a
//! vector return buffer minted lazily in front of its first use.

use crate::data::{Block, Data, Type, Value, v_if, v_set};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

/// Allocate a call's hidden record buffer once so a callee that builds its return into the
/// supplied buffer reuses one record per call site instead of minting a store per call.
///
/// The buffer is `__ref_N`, declared `Set(av, Null)` in the body preamble and passed to the
/// call; `OpDatabase` right after that null-init is the same pair `parse_object`'s in-place
/// arm and `gen_set_first_vector_null`'s vector twin already emit, so both backends lower it
/// from the IR and neither generator needs to know why.
///
/// Enforces `@FR-R-Reuse`; the witness it reads is `@FR-O-Buffer`.
///
/// **The gate is `witness_buffer`, and it is the whole soundness argument.**  An allocated
/// buffer outlives the call, so a call site that frees the RESULT with a plain `OpFreeRef`
/// releases the buffer's store — and the next turn of the loop writes a record that is back
/// in the pool.  `witness_buffer` names exactly the sites where the result's free uses
/// `OpFreeRefIfDistinct(v, av)`, which declines precisely when the callee handed the buffer
/// back.  A buffer reached any other way (a `__lift_N` temp holding the result of
/// `keep += [mk(i)]` has a plain free) is left null and keeps its mint-per-call.
///
/// Also required: the buffer is USED ONCE, and its result local is ASSIGNED ONCE.  A
/// work-ref the parser reused at a second site would have one guarded use and one that is
/// not, and this reads the guarded one alone.  A result local assigned again (`v = mk(i);
/// v = other`) releases the store it displaces as an owned one — that free is emitted by
/// each backend's set lowering, not by this scan, and under reuse the displaced store is
/// the buffer's: the next call then writes a store that is back in the pool.  Guarding that
/// free against the buffer is the widening that lifts this condition; until then the buffer
/// stays null there.  The nulls in front of a local's one real bind on every pass
/// (`null_led_first_binds_in`) are not such a second assignment: they displace nothing.  The
/// count is per VARIABLE — a sibling scope's split copy counts its own binds
/// (`reassigned_locals`, loft#1954) — and a local whose rebind keeps what it displaces
/// (`Function::rebind_keeps_displaced`) is not objected to: the release is the whole
/// objection.
/// The calls at the value positions of a branch (`@FR-O-Buffer`): an `if`'s two arms, a
/// value block's last statement, recursively; a `Call` is its own tail.  Anything else — a
/// variable, a literal, a null — contributes no call.
pub(super) fn tail_calls(v: &Value) -> Vec<&Value> {
    match v.unspan() {
        Value::Call(_, _) => vec![v.unspan()],
        Value::If(_, a, b) => {
            let mut out = tail_calls(a);
            out.extend(tail_calls(b));
            out
        }
        Value::Block(bl) => bl.operators.last().map_or_else(Vec::new, tail_calls),
        _ => Vec::new(),
    }
}

/// loft#2219 — the call a block that may leave delivers: `{ t = call(…); if !t { return };
/// t }` (`x = f() ?? return`, also `break` / `continue`, and `x = f()!`) yields its temp `t`,
/// set from the call at the block's top level, so the binding adopts what the call answered, as
/// it does for a branch's tail call.  Read wherever such a block is the VALUE: the tail of a
/// value block (`x = { f()! }`, a comprehension's body, a `match`) and the arm of a branch, so
/// how the bind is spelled does not decide who releases the store.  Any other tail contributes
/// no call, and neither does a call that fills `t` itself (`{ t = call(…, t); t }`, an arm that
/// owns its buffer): there `t` is the buffer, not a temp that adopts it.
/// `LOFT_NO_NESTED_COALESCE_WITNESS=1` reads the whole value alone.
pub(super) fn coalesce_tail_calls(v: &Value) -> Vec<&Value> {
    let nested = !crate::env_once!(std::env::var_os("LOFT_NO_NESTED_COALESCE_WITNESS").is_some());
    let bl = match v.unspan() {
        Value::Block(bl) => bl,
        Value::If(_, a, b) if nested => {
            let mut out = coalesce_tail_calls(a);
            out.extend(coalesce_tail_calls(b));
            return out;
        }
        _ => return Vec::new(),
    };
    let t = match bl.operators.last().map(Value::unspan) {
        Some(Value::Var(t)) => t,
        Some(tail) if nested => return coalesce_tail_calls(tail),
        _ => return Vec::new(),
    };
    bl.operators
        .iter()
        .find_map(|op| match op.unspan() {
            Value::Set(s, rhs) if s == t => Some(tail_calls(rhs)),
            _ => None,
        })
        .unwrap_or_default()
        .into_iter()
        .filter(|call| {
            !matches!(call, Value::Call(_, args)
            if args.iter().any(|a| matches!(a.unspan(), Value::Var(x) if x == t)))
        })
        .collect()
}

/// The locals handed to a `&` heap parameter anywhere in `ops` — `OpCreateStack(Var(v))` as a
/// call argument whose parameter `Type::is_amp_rebindable_heap` — that the callee REASSIGNS as
/// a whole, at any depth of forwarding (`parser::callee_param_reassigns`): a whole-value
/// write-back no `Set` here shows.  A callee that only writes fields through the link displaces
/// nothing, so neither the buffer it fills nor the store a view names needs keeping from it.
/// So are the locals a `&` LINK names (`l = &a`) that is written whole (`l = null`) or handed to
/// such a parameter: the write lands in `a`, and no `Set` of `a` shows it.
/// `LOFT_NO_LINK_REBOUND_UNPOOLED=1` leaves those out.
pub(super) fn amp_rebound_locals(ops: &[Value], data: &Data) -> HashSet<u16> {
    struct Walk<'a> {
        data: &'a Data,
        create_stack: u32,
        cache: crate::parser::ParamWalk,
        out: HashSet<u16>,
        links: Links,
    }
    fn walk(v: &Value, w: &mut Walk) {
        if let Value::Set(l, rhs) = v.unspan() {
            w.links.bound(*l, rhs, w.create_stack);
        }
        if let Value::Call(d, args) = v.unspan() {
            for (i, a) in args.iter().enumerate() {
                let named = match a.unspan() {
                    Value::Var(l) => Some(*l),
                    linked => linked_local(linked, w.create_stack),
                };
                if let Some(x) = named
                    && w.data
                        .def(*d)
                        .attributes()
                        .get(i)
                        .is_some_and(|at| at.typedef.is_amp_rebindable_heap())
                    && crate::parser::callee_param_reassigns(*d, w.data, &mut w.cache)
                        .get(i)
                        .copied()
                        .unwrap_or(true)
                {
                    w.out.insert(x);
                }
            }
        }
        v.for_each_child(&mut |c| walk(c, w));
    }
    let mut w = Walk {
        data,
        create_stack: data.def_nr("OpCreateStack"),
        cache: crate::parser::ParamWalk::default(),
        out: HashSet::default(),
        links: Links::default(),
    };
    for op in ops {
        walk(op, &mut w);
    }
    if crate::env_once!(std::env::var_os("LOFT_NO_LINK_REBOUND_UNPOOLED").is_some()) {
        return w.out;
    }
    w.links.reach(w.out)
}

/// The local `v` links to, where it is `OpCreateStack(Var(x))`.
fn linked_local(v: &Value, create_stack: u32) -> Option<u16> {
    match v.unspan() {
        Value::Call(cs, args) if *cs == create_stack => match args.first().map(Value::unspan) {
            Some(Value::Var(x)) => Some(*x),
            _ => None,
        },
        _ => None,
    }
}

/// The binds of a body as [`amp_rebound_locals`] reads its links: the local each name is linked
/// to, and the names any other value is bound or written to.
#[derive(Default)]
struct Links {
    of: Vec<(u16, u16)>,
    written: Vec<u16>,
}

impl Links {
    fn bound(&mut self, l: u16, rhs: &Value, create_stack: u32) {
        if let Some(x) = linked_local(rhs, create_stack) {
            self.of.push((l, x));
        } else if !matches!(rhs.unspan(), Value::Null) {
            self.written.push(l);
        }
    }

    /// `out` with every local a written link names, through any number of links.
    fn reach(self, mut out: HashSet<u16>) -> HashSet<u16> {
        let mut todo: Vec<u16> = out.iter().copied().chain(self.written).collect();
        while let Some(l) = todo.pop() {
            for (m, x) in &self.of {
                if *m == l && out.insert(*x) {
                    todo.push(*x);
                }
            }
        }
        out
    }
}

/// What the scan found that [`reuse_record_buffers`] gates on.
#[derive(Clone, Copy)]
pub(super) struct PoolFacts<'a> {
    pub(super) witness_buffer: &'a HashMap<u16, Vec<u16>>,
    pub(super) minted_pairs: &'a HashSet<u16>,
    pub(super) handed_out: &'a HashSet<u16>,
    pub(super) reassigned: &'a HashSet<u16>,
}

#[expect(clippy::too_many_lines, reason = "inherited")]
pub(super) fn reuse_record_buffers(
    code: &mut Value,
    function: &mut Function,
    data: &Data,
    fn_nr: u32,
    pool: &PoolFacts,
) {
    let PoolFacts {
        witness_buffer,
        minted_pairs,
        handed_out,
        reassigned,
    } = *pool;
    if !crate::keys::retbuf_reuse_enabled() {
        return;
    }
    let Some(bl) = body_block_mut(code) else {
        return;
    };
    let ungated = crate::keys::retbuf_witness_gate_disabled();
    let mut guarded: Vec<u16> = if ungated {
        // The positive control: every hidden buffer, guarded or not.
        (0..function.count()).collect()
    } else {
        witness_buffer.values().flatten().copied().collect()
    };
    guarded.sort_unstable();
    guarded.dedup();
    // Every result local a buffer feeds — `witness_buffer` maps the other way round.
    let mut fed_locals: HashMap<u16, Vec<u16>> = HashMap::default();
    for (&v, bufs) in witness_buffer {
        for &av in bufs {
            fed_locals.entry(av).or_default().push(v);
        }
    }
    let amp_rebound = if guarded.is_empty() {
        HashSet::default()
    } else {
        amp_rebound_locals(&bl.operators, data)
    };
    let db_nr = data.def_nr("OpDatabase");
    let clear_nr = data.def_nr("OpClear");
    let uses = if guarded.is_empty() || ungated {
        BufferUses::default()
    } else {
        BufferUses::of(&bl.operators, data)
    };
    // Emitted in variable order so identical source compiles to identical IR.
    let mut eager: Vec<(u16, Value, Option<Value>)> = Vec::new();
    let mut lazy: Vec<(u16, Value, Option<Value>)> = Vec::new();
    // `LOFT_TRACE_POOL=1` names the gate that keeps each witnessed buffer out of the pool.
    let trace = crate::env_once!(std::env::var_os("LOFT_TRACE_POOL").is_some());
    if trace {
        crate::loft_eprintln!("[pool] {} candidates {:?}", data.def(fn_nr).name(), guarded);
    }
    let decline = |av: u16, why: &'static str| {
        crate::rewrite_census::declined_in(
            "R-Reuse",
            data.def(fn_nr).name(),
            function.name(av),
            why,
        );
        if trace {
            crate::loft_eprintln!(
                "[pool] {} {}: {why}",
                data.def(fn_nr).name(),
                function.name(av)
            );
        }
    };
    let captured = if guarded.is_empty() {
        HashSet::default()
    } else {
        captured_with_its_sources(&bl.operators, function)
    };
    for av in guarded {
        // @FR-O-Proxy asks alloc — decides whether to ALLOCATE the buffer's store here; a
        // buffer carrying a dep is a view of something else and gets no store of its own.
        // The release is not this site's: the scan already placed the buffer's scope-exit
        // free and the result's guarded one.
        if !function.is_caller_hidden_buf(av) || !function.tp(av).depend().is_empty() {
            decline(av, "not an owned caller buffer");
            continue;
        }
        // @PLN164 B1 — a buffer whose callee mints the store its result adopts is paired
        // for the guarded free only; pre-minting it hands the callee a store its own rebind
        // frees on the interpreter (`Scopes::minted_pairs`).
        if !ungated && !crate::keys::adopt_buffer_reuse_enabled() && minted_pairs.contains(&av) {
            decline(av, "the result adopts the callee's mint");
            continue;
        }
        let Some(td) = function.tp(av).base().heap_def_nr() else {
            decline(av, "not a record");
            continue;
        };
        let known = data.def(td).known_type();
        if known == u16::MAX {
            decline(av, "the record type has no layout");
            continue;
        }
        if !ungated && uses.call_uses(av) != 1 {
            // A work-ref the parser handed to a SECOND call has one guarded use and one
            // this has not looked at; `witness_buffer` names the guarded one either way.
            decline(av, "handed to more than one call");
            continue;
        }
        if !ungated
            && uses.optional_answer.contains(&av)
            && data.drop_cascade_nr(td) != u32::MAX
            && !crate::env_once!(std::env::var_os("LOFT_NO_OPTIONAL_ANSWER_UNPOOLED").is_some())
        {
            // `@FR-H-Drop` — a hook runs at a structure's death, and a placeholder never was
            // one.  A call answering an optional record may answer null and leave the buffer
            // untouched; its exit releases what the buffer holds wherever it answers something
            // else, which on that path is the pool's placeholder, so `OpDrop` ran on a record
            // nobody built.  Unpooled, the buffer stays null and the callee mints.
            // Only a record with a release has a hook to run: the placeholder's store is freed
            // once either way, so a record with none keeps its pooled buffer.
            // `LOFT_NO_OPTIONAL_ANSWER_UNPOOLED=1` pools it anyway.
            decline(av, "its call answers an optional record");
            continue;
        }
        if !ungated
            && function.ref_evacuations().iter().any(|&[_, _, owner, _]| {
                owner == av || fed_locals.get(&av).is_some_and(|vs| vs.contains(&owner))
            })
        {
            // `@FR-H-RefHome` — a record copied out to the holder that names it is copied once
            // in the life of its store: the next call's record in the same store would be taken
            // for the one already copied.
            decline(av, "its record is copied out to a holder");
            continue;
        }
        if !ungated
            && fed_locals.get(&av).is_some_and(|vs| {
                vs.iter()
                    .any(|&v| reassigned.contains(&v) && !function.rebind_keeps_displaced(v))
            })
        {
            // The result local is reassigned somewhere: its set lowering frees the store
            // it displaces, which would be this buffer's.  A local whose rebind keeps what
            // it displaces (the `@FR-O-Buffer` veto) releases nothing there.
            decline(av, "its result local is assigned more than once");
            continue;
        }
        if !ungated
            && fed_locals
                .get(&av)
                .is_some_and(|vs| vs.iter().any(|v| amp_rebound.contains(v)))
        {
            // A `&` heap argument is a second assignment the caller does not write: the
            // callee's whole-value write-back re-points the local and releases the store it
            // displaced (`@FR-B-Ref-Write`), which under reuse is this buffer's.
            decline(
                av,
                "its result local is handed to a `&` parameter that can rebind it",
            );
            continue;
        }
        if !ungated
            && fed_locals
                .get(&av)
                .is_some_and(|vs| vs.iter().any(|&v| function.owner_witness(v).is_some()))
        {
            // `@FR-O-Witness` — a witnessed result local hands the store it adopts to its
            // witness, which releases it at the next rebind that mints and at scope exit by
            // identity against the store it held, never against this buffer.  Pooled, the
            // store is released under the buffer, and the next pass's call refills a freed
            // record.  A split copy of a witnessed local (`pv` bound in two sibling loops)
            // is assigned once and passes the gate above, so this one is asked on its own.
            decline(av, "its result local is witnessed");
            continue;
        }
        if !ungated
            && !crate::env_once!(std::env::var_os("LOFT_NO_CAPTURED_UNPOOLED").is_some())
            && fed_locals
                .get(&av)
                .is_some_and(|vs| vs.iter().any(|v| captured.contains(v)))
        {
            // `@FR-L-CapOwn` — a closure that captures the result local adopts its store, and
            // the closure record's cascade releases it; that release names the record, never
            // this buffer, so no free of the local in the body can ask it.  Pooled, the frame
            // releases the buffer's store as well (`@FR-H-FreeTwice`: `{ v = mk(1); f = fn()
            // { v.n }; }`, both backends, loft#2953).  Unpooled, the callee mints the store the
            // closure takes.  A temp the captured local is read from (`c = mk() ?? d`) hands the
            // closure the same store.  `LOFT_NO_CAPTURED_UNPOOLED=1` pools anyway.
            decline(av, "its result local is captured by a closure");
            continue;
        }
        if !ungated
            && !crate::env_once!(std::env::var_os("LOFT_POOL_UNGUARDED_FREE_OK").is_some())
            && fed_locals
                .get(&av)
                .is_some_and(|vs| vs.iter().any(|&v| uses.frees_unguarded(v, av)))
        {
            // A free of the result local that does not ask this buffer — an early `return`
            // the scan placed before the bind that registered the guard (`tuple_match`'s
            // refusal on a later member: `OpFreeRefIfDistinct(mc, __ref_2)`) — releases the
            // buffer's store on any pass after the first, and the buffer releases it again
            // (`@FR-H-FreeTwice`; the self-hosted elaborator, both backends).
            // `LOFT_POOL_UNGUARDED_FREE_OK=1` pools anyway.
            decline(
                av,
                "its result local has a free that does not ask this buffer",
            );
            continue;
        }
        if !ungated
            && !crate::env_once!(std::env::var_os("LOFT_POOL_UNGUARDED_FREE_OK").is_some())
            && uses
                .result_locals(av)
                .iter()
                .any(|&v| uses.frees_unguarded(v, av))
        {
            // `@FR-H-FreeTwice` — the same question of the local the buffer's CALL is bound to,
            // which need not be the result local above: a join arm's call lifted into a
            // `__lift_N` (`atp = if c { … } else { __lift_1 = own(b, __ref_1); __lift_1 }`)
            // releases its temp plainly at the end of every pass, so when the callee handed the
            // buffer back the temp released the buffer's store, the next pass refilled a freed
            // record, and the exit released it again (both backends, a struct-enum join in a
            // loop).  The lift keeps the mint-per-call this module's header gives it.
            decline(
                av,
                "the local its call is bound to has a free that does not ask this buffer",
            );
            continue;
        }
        if !ungated
            && uses
                .result_locals(av)
                .iter()
                .any(|v| handed_out.contains(v))
        {
            // `@FR-H-FreeTwice` — the local's store leaves with the return value, so no release of
            // the local asks this buffer.  Pooled, the buffer names the store the caller now has
            // and its own release frees it.
            decline(av, "the local its call is bound to is handed to the return");
            continue;
        }
        if null_init_at(&bl.operators, av).is_none() {
            decline(av, "no top-level null-init");
            continue;
        }
        let mint = Value::Call(db_nr, vec![Value::Var(av), Value::Int(i32::from(known))]);
        // `@FR-H-ClearRelease`, the record clause — a reused buffer is REFILLED: the
        // callee's literal overwrites every handle it writes, so what the previous call left
        // in the record is released before each call after the first.
        // `@FR-R-Reuse`'s reset clause — the buffer's store is its own and holds nothing but
        // the previous result, so the release resets the store to a fresh root
        // (`POOL_RESET`) instead of walking the tree.
        let release_tp = if crate::keys::pool_reset_enabled() {
            i32::from(known | crate::keys::POOL_RESET)
        } else {
            i32::from(known)
        };
        let release = releases_what_it_held(data, function.tp(av))
            .then(|| Value::Call(clear_nr, vec![Value::Var(av), Value::Int(release_tp)]));
        if !ungated && crate::keys::lazy_buffer_enabled() {
            // `@FR-O-LazyBuffer` — once per activation still, but only on a path that
            // reaches the call: the null test lets a later pass through a loop reuse it,
            // and a reuse takes the release.
            lazy.push((av, mint, release));
        } else {
            eager.push((av, mint, release));
        }
    }
    let frees = free_ops(data);
    crate::rewrite_census::fired("R-Reuse", eager.len() + lazy.len());
    // A buffer minted at entry is live at every call, and the first release finds the
    // record the mint just prefilled: nothing to walk.  The releases go in before the mints
    // do, because a mint names the buffer and would itself take one.
    for (av, _, release) in &eager {
        if let Some(release) = release {
            insert_before_uses(&mut bl.operators, *av, release, &frees);
        }
    }
    for (av, mint, _) in eager {
        if let Some(at) = null_init_at(&bl.operators, av) {
            bl.operators.insert(at + 1, mint);
        }
    }
    let is_null = data.def_nr("OpRefIsNull");
    for (av, mint, release) in lazy {
        // The mark tells the native hoist gate that this `OpDatabase` only ever takes a
        // fresh store from the sentinel (`hoist::lazy_buffer_mint`); a record buffer's
        // null-init already writes the sentinel on both backends.
        function.mark_lazy_buffer(av);
        let guard = v_if(
            Value::Call(is_null, vec![Value::Var(av)]),
            Value::Insert(vec![mint]),
            release.unwrap_or(Value::Null),
        );
        insert_before_uses(&mut bl.operators, av, &guard, &frees);
    }
}

/// The locals whose store a closure may take over: the captured ones, each local such a one views,
/// and each temp its value is read from (`c = if p { made()! } else { … }`, held in `_ncr_N`).
fn captured_with_its_sources(body: &[Value], function: &Function) -> HashSet<u16> {
    let mut out: HashSet<u16> = HashSet::default();
    let mut work: Vec<u16> = (0..function.count())
        .filter(|&v| function.is_captured(v))
        .collect();
    if work.is_empty() {
        return out;
    }
    let mut read: HashMap<u16, Vec<u16>> = HashMap::default();
    for op in body {
        op.walk(&mut |n| {
            if let Value::Set(v, rhs) = n.unspan() {
                let mut tails: Vec<&Value> = Vec::new();
                super::witness::value_tails(rhs, &mut tails);
                let from = tails.iter().filter_map(|t| match t {
                    Value::Var(x) => Some(*x),
                    _ => None,
                });
                read.entry(*v).or_default().extend(from);
            }
        });
    }
    while let Some(v) = work.pop() {
        if v < function.count() && out.insert(v) {
            work.extend(function.tp(v).depend());
            work.extend(read.get(&v).into_iter().flatten());
        }
    }
    out
}

/// The function body's own statement block, which is where a statement that must run
/// first is prepended and where a top-level null-init stands.
///
/// A body whose result is a reference the scan HOISTED to the frame arrives as
/// `Insert([Set(w, null), Block])` (the `hoisted_ref` arm of `scan_inner`), so the block is
/// found inside that wrapper too, and a `Span` (position only) is peeled; any other shape is
/// not a body this pass rewrites.  Matching a bare `Block` alone skipped every such function
/// in silence — the pool, the lazy mints and the entry-time flag and witness initialisers
/// alike.
pub(crate) fn body_block_mut(code: &mut Value) -> Option<&mut Block> {
    match code {
        Value::Span(b) => body_block_mut(&mut b.1),
        Value::Block(bl) => Some(&mut **bl),
        Value::Insert(ops) => match ops.as_mut_slice() {
            [Value::Set(_, init), Value::Block(bl)] if matches!(**init, Value::Null) => {
                Some(&mut **bl)
            }
            _ => None,
        },
        _ => None,
    }
}

/// The top-level position of `av`'s null-init, where an eager mint goes right after it.
fn null_init_at(ops: &[Value], av: u16) -> Option<usize> {
    ops.iter()
        .position(|op| matches!(op.unspan(), Value::Set(s, v) if *s == av && **v == Value::Null))
}

/// Can a record of this buffer type own heap — so a refill of it owes a release of what it
/// held?  A struct with a field that is not a scalar can, and so can a struct-enum, whose
/// variants this does not read.
///
/// Conservative on purpose, and the fallback says why: a record this answers `true` for
/// that owns nothing pays one walk that returns at once, while a `false` for one that
/// owns heap strands the previous occupant's heap on every call.  The release walks the
/// buffer's own type — for a struct-enum the PARENT, whose walk follows the variant the
/// buffer holds rather than the one the next call writes.
fn releases_what_it_held(data: &Data, tp: &Type) -> bool {
    // `.base()`: a buffer's record shape is the same behind a nullability marker
    // (`@FR-N-Shape`).
    match tp.base() {
        Type::Reference(td, _) => !data
            .def(*td)
            .attributes()
            .iter()
            .all(|a| crate::data::is_scalar(&a.typedef)),
        Type::Enum(_, true, _) => true,
        _ => false,
    }
}

/// The ops that name a store only to release it or to compare its identity: a buffer
/// mentioned in nothing else is never read, so it needs no store.
pub(crate) fn free_ops(data: &Data) -> Vec<u32> {
    [
        "OpFreeRef",
        "OpFreeRefIfDistinct",
        "OpFreeRefTag",
        "OpStoreTag",
        "OpDistinctStore",
    ]
    .iter()
    .map(|n| data.def_nr(n))
    .filter(|&d| d != u32::MAX)
    .collect()
}

/// Is `val` a buffer's null-init or mint (`null`), or the sentinel it is set to where a closure
/// takes its store (`closure_keep`)?
fn names_no_store(val: &Value) -> bool {
    match val.unspan() {
        Value::Null => true,
        Value::Call(_, args) => args.is_empty(),
        _ => false,
    }
}

/// Does `v` name `av` anywhere but inside a free (`free_ops`)?  A `Set(av, Null)` — the
/// buffer's own null-init or an already inserted mint — is not a use either, nor is letting go.  Every other
/// shape is walked, so a buffer reached through an expression the walker does not name is
/// still found: the fallback over-reports, and an extra mint on a path that runs the call
/// anyway is only the eager behaviour.
fn names_outside_free(v: &Value, av: u16, frees: &[u32]) -> bool {
    match v.unspan() {
        Value::Var(x) => *x == av,
        Value::Call(d, _) if frees.contains(d) => false,
        Value::Set(x, val) if *x == av && names_no_store(val) => false,
        other => {
            let mut hit = false;
            other.for_each_child(&mut |c| {
                if !hit && names_outside_free(c, av, frees) {
                    hit = true;
                }
            });
            hit
        }
    }
}

/// Put `guard` in front of every statement of `ops` that uses `av` (`names_outside_free`),
/// descending into the statement lists of blocks, loops, inserts and `if` arms so the
/// guard lands on the innermost list that holds the use.  An `if` whose CONDITION uses
/// `av`, or whose arm is a bare expression that does, takes the guard in front of the
/// whole `if`.
fn insert_before_uses(ops: &mut Vec<Value>, av: u16, guard: &Value, frees: &[u32]) {
    let mut i = 0;
    while i < ops.len() {
        let before = match ops[i].unspan_mut() {
            Value::Block(bl) | Value::Loop(bl) => {
                insert_before_uses(&mut bl.operators, av, guard, frees);
                false
            }
            Value::Insert(ls) => {
                insert_before_uses(ls, av, guard, frees);
                false
            }
            Value::If(cond, a, b) => place_in_if(cond, a, b, av, guard, frees),
            // A value-position `if` — a `match` lowered as the value of a bind or a return
            // — descends the same way: the guard lands in the arm that makes the call, so a
            // buffer for one arm's callee is not minted on every path through the function
            // (measured: cbor's `encode` minted its map arm's four buffers on every call).
            Value::Set(x, inner) if *x != av => match inner.unspan_mut() {
                Value::If(cond, a, b) => place_in_if(cond, a, b, av, guard, frees),
                Value::Block(bl) => {
                    insert_before_uses(&mut bl.operators, av, guard, frees);
                    false
                }
                other => names_outside_free(other, av, frees),
            },
            Value::Return(inner) => match inner.unspan_mut() {
                Value::If(cond, a, b) => place_in_if(cond, a, b, av, guard, frees),
                Value::Block(bl) => {
                    insert_before_uses(&mut bl.operators, av, guard, frees);
                    false
                }
                other => names_outside_free(other, av, frees),
            },
            other => names_outside_free(other, av, frees),
        };
        if before {
            ops.insert(i, guard.clone());
            i += 1;
        }
        i += 1;
    }
}

/// The `if` half of [`insert_before_uses`]: a condition that uses `av` takes the guard in
/// front of the whole `if`; otherwise each arm that is a statement list takes it inside,
/// and a bare-expression arm that uses `av` reports the `if` as a use.
fn place_in_if(
    cond: &mut Value,
    then_arm: &mut Value,
    else_arm: &mut Value,
    av: u16,
    guard: &Value,
    frees: &[u32],
) -> bool {
    if names_outside_free(cond, av, frees) {
        return true;
    }
    let mut bare = false;
    for arm in [then_arm, else_arm] {
        match arm.unspan_mut() {
            Value::Block(bl) => insert_before_uses(&mut bl.operators, av, guard, frees),
            Value::Insert(ls) => insert_before_uses(ls, av, guard, frees),
            Value::If(inner_cond, inner_then, inner_else) => {
                bare |= place_in_if(inner_cond, inner_then, inner_else, av, guard, frees);
            }
            other => bare |= names_outside_free(other, av, frees),
        }
    }
    bare
}

/// Is `av` the buffer of a call a `for` loop ITERATES (`for f in make(…) { … }`)?  Such a
/// buffer is the emitter's to place (`@FR-R-ElemFirst`'s loop source, as
/// `parser::result_buffer` declines it): it starts as the sentinel and is claimed at the loop,
/// so a guarded mint in front of the loop would be a second owner of the same slot.
fn iterates_a_call_into(ops: &[Value], av: u16) -> bool {
    ops.iter().any(|op| {
        op.any_node(&mut |n| {
            let Value::Block(bl) = n else { return false };
            bl.name == "For block"
                && matches!(bl.operators.first().map(Value::unspan),
                    Some(Value::Set(_, call)) if matches!(call.unspan(),
                        Value::Call(_, args) if matches!(args.last().map(Value::unspan),
                            Some(Value::Var(b)) if *b == av)))
        })
    })
}

/// The variables named in the yielded values of `code`; `None` where it yields nothing.
fn yielded_names(code: &Value) -> Option<HashSet<u16>> {
    let mut found = None;
    code.walk(&mut |n| {
        if let Value::Yield(e) = n {
            let names = found.get_or_insert_with(HashSet::default);
            e.walk(&mut |v| {
                if let Value::Var(x) = v {
                    names.insert(*x);
                }
            });
        }
    });
    found
}

/// @PLN164 A0 (`@FR-O-LazyBuffer`) — a hidden VECTOR return buffer is minted in front of
/// the statements that hand it to a callee, behind `OpRefIsNull`, instead of at function
/// entry: its null-init writes the sentinel (`Function::mark_lazy_buffer` tells both
/// emitters), and the guarded `Set(av, Null)` is the mint.  A path that never makes the
/// call never mints the store, and every exit's free already tolerates the sentinel
/// (`@FR-H-FreeNull`).  Declined for a body that forks (`par`), and for a buffer with a second
/// assignment, which this cannot order.  In a generator it is done for the buffers in a yielded
/// value alone: the yield hands the store over (`@FR-G-Own`), so the next pass of a loop finds
/// the sentinel and needs a store again (loft#3705).  The type test is
/// on the bare `vector<T>` on purpose: a `vector<T>?` buffer's entry init already writes
/// the ABSENT sentinel and is minted by another route, so it is declined and keeps its
/// entry-time behaviour, as does every buffer this does not name.
pub(super) fn lazy_buffer_mints(code: &mut Value, function: &mut Function, data: &Data) {
    if !crate::keys::lazy_buffer_enabled() {
        return;
    }
    if code.any_node(&mut |v| matches!(v, Value::Parallel(..))) {
        return;
    }
    let yields = yielded_names(code);
    let Some(bl) = body_block_mut(code) else {
        return;
    };
    let frees = free_ops(data);
    let is_null = data.def_nr("OpRefIsNull");
    let mut order: Vec<u16> = (0..function.count()).collect();
    let mints = |&u: &u16| {
        function.is_caller_hidden_buf(u)
            && !function.is_argument(u)
            && function.label(u).starts_with("__ref_")
    };
    // (One guard, or none, has no order.)
    if crate::keys::renumber_vars_enabled() && (0..function.count()).filter(mints).nth(1).is_some()
    {
        // @PLN253 B7: the guards in front of one call stand in the order the body first names
        // their buffers — the call's argument order — not in the number pass 1 gave each.  A
        // mint allocates and releases nothing, so this order decides no release (`@FR-H-Drop`).
        let (mut seen, mut first) = (Vec::new(), Vec::new());
        for op in &bl.operators {
            op.frame_vars_by_use(&mut seen, &mut first, &frees);
        }
        let at: HashMap<u16, usize> = first.iter().enumerate().map(|(i, &u)| (u, i)).collect();
        order.sort_by_key(|&u| (at.get(&u).copied().unwrap_or(usize::MAX), u));
    }
    for av in order {
        if !function.is_caller_hidden_buf(av)
            || function.is_argument(av)
            || function.is_inline_ref(av)
            || function.is_skip_free(av)
            || !function.label(av).starts_with("__ref_")
            || yields.as_ref().is_some_and(|y| !y.contains(&av))
        {
            continue;
        }
        // A `vector<T>?` buffer is minted by another route (see the doc above).
        if matches!(function.tp(av), Type::Optional(_)) {
            continue;
        }
        let Type::Vector(_, dep) = function.tp(av).base() else {
            continue;
        };
        if !dep.is_empty() {
            continue;
        }
        let top_inits = bl
            .operators
            .iter()
            .filter(|op| matches!(op.unspan(), Value::Set(x, v) if *x == av && matches!(v.unspan(), Value::Null)))
            .count();
        let mut sets = 0;
        for op in &bl.operators {
            op.walk(&mut |v| {
                // (Where a closure takes the store the buffer lets go of it, and the guard mints
                // the next one.)
                if let Value::Set(x, val) = v
                    && *x == av
                    && (matches!(val.unspan(), Value::Null) || !names_no_store(val))
                {
                    sets += 1;
                }
            });
        }
        if top_inits != 1 || sets != 1 || iterates_a_call_into(&bl.operators, av) {
            continue;
        }
        function.mark_lazy_buffer(av);
        // `@FR-R-WorkBuffer`'s positive control: a work buffer left at the sentinel makes
        // the callee take its null road, on both backends.
        if crate::keys::work_buffer_null_control() && function.is_work_buffer_ref(av) {
            continue;
        }
        let guard = v_if(
            Value::Call(is_null, vec![Value::Var(av)]),
            Value::Insert(vec![v_set(av, Value::Null)]),
            Value::Null,
        );
        insert_before_uses(&mut bl.operators, av, &guard, &frees);
    }
}

/// What [`reuse_record_buffers`] asks of the body about each buffer, found in one walk of it
/// rather than one walk per buffer per question: a body holds a buffer per call answering a
/// record, so the walks per buffer made the pass quadratic in the size of a function.
#[derive(Default)]
struct BufferUses {
    /// How many USER calls are handed the buffer as an argument.  The buffer's other mentions
    /// are its null-init and the frees the scan just emitted (`OpFreeRefIfDistinct(v, av)` is
    /// itself one of them), so a raw occurrence count answers a different question.  Only a
    /// loft-defined callee takes a hidden buffer at all, which is what `is_loft_defined` is
    /// the one home for.
    calls: HashMap<u16, usize>,
    /// The buffers handed to a call that answers an OPTIONAL record (`-> R?`), which may
    /// answer null without writing it.
    optional_answer: HashSet<u16>,
    /// The locals a call handed the buffer is bound to — `Set(x, Call(f, [.., av, ..]))`.  Any
    /// other use of the buffer binds no local: a call in argument or tail position hands its
    /// answer to an expression, whose own binding is the result local the witness map
    /// already names.
    result_locals: HashMap<u16, Vec<u16>>,
    /// Per local, every free of it, with what would make it ask a buffer ([`gather_frees`]).
    frees: HashMap<u16, Vec<FreeSite>>,
}

/// One free of a local: `OpFreeRefIfDistinct(local, w)` names `witness`, a plain `OpFreeRef`
/// none; `guards` are the operands of each `if OpDistinctStore(…)` whose THEN arm holds the
/// free.  It releases the local without asking whether the local still names buffer `b`'s
/// store unless its witness is `b` or one of its guards names both.
struct FreeSite {
    witness: Option<u16>,
    guards: Vec<Vec<u16>>,
}

impl FreeSite {
    /// Does this free release `local` without asking whether it still names `buffer`'s store?
    fn unguarded(&self, local: u16, buffer: u16) -> bool {
        self.witness != Some(buffer)
            && !self
                .guards
                .iter()
                .any(|g| g.contains(&local) && g.contains(&buffer))
    }
}

/// Every free in `op`, by the local it frees, with the `OpDistinctStore` guard of each THEN arm
/// on the way.  A free buried in a statement is still a free of its local, so the walk goes
/// through every node: an arm of an `if`, a block that is a tuple's member, a condition.
fn gather_frees(
    op: &Value,
    data: &Data,
    guards: &mut Vec<Vec<u16>>,
    out: &mut HashMap<u16, Vec<FreeSite>>,
) {
    let var = |val: &Value| match val.unspan() {
        Value::Var(n) => Some(*n),
        _ => None,
    };
    match op.unspan() {
        Value::Call(def, args) => {
            let name = data.def(*def).name();
            if let Some(local) = args.first().and_then(var)
                && (name == "OpFreeRef" || name == "OpFreeRefIfDistinct")
            {
                let witness = if name == "OpFreeRefIfDistinct" {
                    // A witness that is no variable asks no buffer: `u16::MAX` names none.
                    Some(args.get(1).and_then(var).unwrap_or(u16::MAX))
                } else {
                    None
                };
                out.entry(local).or_default().push(FreeSite {
                    witness,
                    guards: guards.clone(),
                });
                return;
            }
            for arg in args {
                gather_frees(arg, data, guards, out);
            }
        }
        Value::If(cond, then, other) => {
            let asked = match cond.unspan() {
                Value::Call(def, args) if data.def(*def).name() == "OpDistinctStore" => {
                    Some(args.iter().filter_map(var).collect::<Vec<u16>>())
                }
                _ => None,
            };
            gather_frees(cond, data, guards, out);
            let pushed = asked.is_some();
            if let Some(g) = asked {
                guards.push(g);
            }
            gather_frees(then, data, guards, out);
            if pushed {
                guards.pop();
            }
            gather_frees(other, data, guards, out);
        }
        other => other.for_each_child(&mut |c| gather_frees(c, data, guards, out)),
    }
}

impl BufferUses {
    fn of(ops: &[Value], data: &Data) -> BufferUses {
        let mut u = BufferUses::default();
        let mut guards = Vec::new();
        for op in ops {
            gather_frees(op, data, &mut guards, &mut u.frees);
        }
        // Each argument variable once per call, as the per-buffer `any` counted it.
        let mut handed: Vec<u16> = Vec::new();
        for op in ops {
            op.walk(&mut |v| {
                if let Value::Set(x, rhs) = v
                    && let Value::Call(d_nr, args) = rhs.unspan()
                    && data.loft_defined(*d_nr)
                {
                    for a in args {
                        if let Value::Var(b) = a.unspan() {
                            let list = u.result_locals.entry(*b).or_default();
                            if !list.contains(x) {
                                list.push(*x);
                            }
                        }
                    }
                }
                let Value::Call(d_nr, args) = v else {
                    return;
                };
                if !data.loft_defined(*d_nr) {
                    return;
                }
                handed.clear();
                for a in args {
                    if let Value::Var(x) = a.unspan()
                        && !handed.contains(x)
                    {
                        handed.push(*x);
                    }
                }
                let optional = data.def(*d_nr).returned().peel_optional().1;
                for &x in &handed {
                    *u.calls.entry(x).or_default() += 1;
                    if optional {
                        u.optional_answer.insert(x);
                    }
                }
            });
        }
        u
    }

    fn call_uses(&self, av: u16) -> usize {
        self.calls.get(&av).copied().unwrap_or(0)
    }

    fn result_locals(&self, av: u16) -> &[u16] {
        self.result_locals.get(&av).map_or(&[], Vec::as_slice)
    }

    /// Does some free of `local` release it without asking whether it still names `buffer`'s
    /// store — a plain `OpFreeRef(local)`, or `OpFreeRefIfDistinct(local, w)` with `w` another
    /// witness, outside every `if OpDistinctStore(local, buffer)`?
    fn frees_unguarded(&self, local: u16, buffer: u16) -> bool {
        self.frees
            .get(&local)
            .is_some_and(|sites| sites.iter().any(|s| s.unguarded(local, buffer)))
    }
}
