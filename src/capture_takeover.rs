// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)
//! `@FR-L-CapOwn`, @C180 — a closure that outlives the owner of a parameter it captured takes
//! that store over.
//!
//! `fn mk(p: const P) -> fn() -> integer { fn() -> integer { p.x } }` shares the caller's
//! record (`@FR-L-CapHeap`): the closure record's slot for `p` only borrows it, so its cascade
//! never releases it.  Where the closure outlives the argument's owner — kept in a local of an
//! outer scope (`if i == 1 { f = g; }` in a loop), or returned — the owner's release freed the
//! store the closure still read, or (a loop record reused in place, `@FR-R-LoopRecord`) the next
//! pass wrote over it (loft#2747).
//!
//! So at each release of an owner `O` handed to such a factory, and at the end of each pass of
//! a loop that re-mints `O`, every fn-ref local `H` assigned before that point is asked, at
//! run time, whether it holds the factory's lambda (`FnRefDnr(H)`) whose `p` slot names
//! `O`'s store with its owner slot (`p__own`, `Parser::add_capture_owner_slots`) still empty.
//! Where it does, the store moves to the owner slot — the record's cascade releases it, once —
//! and `O`'s release is skipped where a holder's owner slot names its store.  A compiler temp a
//! loop re-mints in place each pass (`OpDatabase` reuses the store the slot names) is asked
//! the same before each mint, and reset to null where a closure took it — a null written into
//! a compiler temp releases nothing (`bind_lowering`'s `null_reset_of_temp`) — so the mint
//! makes a fresh store instead of writing over the one the closure owns.  Sharing is unchanged
//! up to that point: a write through `O` after `f = g` in the same pass is still seen inside
//! the closure.
//!
//! A VECTOR parameter is taken over the same way.  Its owner is the record local the argument's
//! type depends on (`w: vector<τ>["__vdb_2"]`, `store_owner`); a vector literal in a loop is a
//! loop BUFFER, minted once and cleared on later passes, so the take-over goes before its test
//! (`buffer_owner`); and where elements have a drop hook, before the displacement that copies
//! the last pass's elements out to run their hooks (`takeover_before`) — the closure that took
//! the store runs them at its own release (`scopes::capture_adoption::guard_on_owner`).
//!
//! A FN-REF parameter is taken over the same way (loft#2831).  Its capture is the function in
//! `g` and its closure record in `g__clos`; the owner slot `g__own` takes that record, and the
//! record's cascade releases it through the d_nr dispatch (`OpDropFnRef`).  The owner is the
//! fn-ref local handed over, read as its closure (`OpFnRefClosure`), and each compiler temp
//! copied from it: a store-back `f = wrapc(f)` releases the displaced value through such a temp,
//! after `f` already holds the closure over it.  Its hook is the `OpDropFnRef` before its free,
//! which the closure runs (`Hooks::Captured`).  It is left to the run-time take-over, never the
//! escape move.
//!
//! A FIELD or ELEMENT argument (`mk(o.inner)`, `mkv(o.items)`, `mk(vs[0])`) lives in the store
//! of the local it is read from, so that local is its owner (`owner_place`), and the owner slot
//! takes the capture's own reference — the member, where the slot's cascade walks the captured
//! type's hooks.  A taken owner's drop hook (`@FR-H-Drop`) goes inside the take-over, with the
//! free, where the closure runs those hooks itself (`Hooks::Captured`); it stays in front of it
//! where the captured value owns nothing droppable (`Hooks::Owner`).  An owner that also owns
//! another droppable beside the captured member, or declares an `OpDrop` of its own, runs its
//! type's `OpDropAllExcept(self, skip, depth, at)` where it was taken: every release but the
//! captured member's, which the closure runs (`Hooks::Except`).  An element has no byte path
//! from its owner, so an element whose siblings own a droppable is skipped by reference: the
//! holder that takes the store runs the except with `at`, the element it captured
//! (`Hooks::Element`).  ONE holder takes a store; a second closure over it stays a borrow.
//!
//! A loop body's vector over a store minted at the function's head is released and emptied at
//! its own pass's end (`OpClearVector`, `@FR-H-Drop`'s scope-end clause), before the next
//! pass's mint: that end is taken over like a release (`clear_owner`), and where a holder took
//! the store the owner is reset to null, so the next pass mints a fresh one.
//!
//! Decided on the settled IR, after the scope pass placed the frees.  A holder assigned only
//! inside a branch is not asked (it does not dominate the release); a fn field cannot hold a
//! factory's answer (only an inline lambda literal can be stored there).
//! `LOFT_NO_CAPTURE_TAKEOVER=1` leaves every release as the scope pass placed it.

use crate::data::{Data, DefType, DepEntry, Type, Value, v_block, v_if, v_set};

/// A factory's captured parameter: the lambda it answers, the parameter's index, and the
/// positions of the capture slot and its owner slot in the lambda's closure record.
#[derive(Clone, Copy)]
struct Capture {
    lambda: u32,
    param: usize,
    slot: u16,
    own: u16,
    /// A FN-REF parameter (loft#2831): `slot` is its closure record (`<p>__clos`), and an
    /// owner's store is the closure half of the fn-ref local handed over (`OpFnRefClosure`).
    fn_ref: bool,
}

struct Ops {
    free_ref: u32,
    free_ref_if_distinct: u32,
    fn_ref_closure: u32,
    eq_int: u32,
    conv_bool_ref: u32,
    ref_is_null: u32,
    store_live: u32,
    distinct: u32,
    get_dbref: u32,
    set_dbref: u32,
    null_ref: u32,
    database: u32,
    drop_fn_ref: u32,
}

/// Rewrite every release of an owner a factory call borrowed in `d_nr`.
pub fn rewrite(data: &mut Data, database: &crate::database::Stores, d_nr: u32) {
    if data.def_type(d_nr) != DefType::Function
        || crate::env_once!(std::env::var_os("LOFT_NO_CAPTURE_TAKEOVER").is_some())
    {
        return;
    }
    let mut owners = owners(data, database, d_nr);
    if owners.is_empty() {
        return;
    }
    // @PLN239 P5 S4 (loft#2747): the owners whose every escape is decided here take the move
    // at the escape and leave the run-time take-over below.
    // `LOFT_NO_ESCAPE_MOVE=1` leaves every owner to the take-over.
    if !crate::env_once!(std::env::var_os("LOFT_NO_ESCAPE_MOVE").is_some()) {
        let mut code = std::mem::replace(&mut data.bodies[d_nr as usize].code, Value::Null);
        // A fn-ref owner (loft#2831) is left to the run-time take-over: the escape move reads
        // a record owner's store as the local itself.
        let records: Vec<_> = owners
            .iter()
            .filter(|(o, _, _)| !is_fn_local(data, d_nr, *o))
            .cloned()
            .collect();
        let moved = escape_moves(data, database, d_nr, &records, &mut code);
        data.bodies[d_nr as usize].code = code;
        owners.retain(|(o, _, _)| !moved.contains(o));
        if owners.is_empty() {
            return;
        }
    }
    let ops = Ops {
        free_ref: data.def_nr("OpFreeRef"),
        free_ref_if_distinct: data.def_nr("OpFreeRefIfDistinct"),
        fn_ref_closure: data.def_nr("OpFnRefClosure"),
        eq_int: data.def_nr("OpEqInt"),
        conv_bool_ref: data.def_nr("OpConvBoolFromRef"),
        ref_is_null: data.def_nr("OpRefIsNull"),
        store_live: data.def_nr("OpStoreLive"),
        distinct: data.def_nr("OpDistinctStore"),
        get_dbref: data.def_nr("OpGetDbRef"),
        set_dbref: data.def_nr("OpSetDbRef"),
        null_ref: data.def_nr("OpNullRefSentinel"),
        database: data.def_nr("OpDatabase"),
        drop_fn_ref: data.def_nr("OpDropFnRef"),
    };
    let mut code = std::mem::replace(&mut data.bodies[d_nr as usize].code, Value::Null);
    let cx = Cx {
        data,
        d_nr,
        ops: &ops,
        owners: &owners,
    };
    let mut held = Vec::new();
    cx.visit(&mut code, &mut held);
    data.bodies[d_nr as usize].code = code;
}

/// The block the escape move places after an escape: the closure's owner slot takes the
/// store, then the owner lets it go.  The store records read it as the owner's store handed on.
pub(crate) const ESCAPE_MOVE: &str = "capture escape move";

/// The owners a factory call `v` hands a closure that the escape move may take: the argument
/// is the owner itself (a record named directly) or a field of it (`mk(o.inner)`, any depth).
/// A vector names the record local its store hangs from (`store_owner`: `w` of `__vdb_1`), and
/// that local is the owner.  Which hooks the owner's end still owes is the candidate filter's
/// test (`escape_moves`); for an element (`mk(vs[0])`) that admits only a vector whose
/// elements own nothing droppable, so no sibling's hook is skipped.
fn escape_holds(
    data: &Data,
    database: &crate::database::Stores,
    vars: &crate::variables::Function,
    candidates: &[u16],
    v: &Value,
) -> Vec<(u16, Capture)> {
    let Value::Call(f, args) = v.unspan() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for c in factory_captures(data, database, *f) {
        if let Some(place) = args
            .get(c.param)
            .and_then(|a| owner_place(data, database, vars, a))
            && candidates.contains(&store_owner(vars, place.var))
        {
            out.push((store_owner(vars, place.var), c));
        }
    }
    out
}

/// How a statement after an escape treats owner `o`: it ends the question (`o` minted again:
/// `if OpRefIsNull(o) { OpDatabase(o, …) }`, `OpDatabase(o, …)`, `o = <value not naming o>`), it
/// leaves `o` alone (names it not at all, frees it, or tests its presence before a hook — all a
/// no-op on null), or it reads `o`.
#[derive(PartialEq, Eq)]
enum After {
    Remint,
    Neutral,
    Read,
}

fn after_escape(
    st: &Value,
    o: u16,
    frees: (u32, u32),
    presence: (u32, u32),
    database: u32,
) -> After {
    let names = |n: &Value| n.any_node(&mut |m| matches!(m.unspan(), Value::Var(x) if *x == o));
    // A bind's target is no `Var` node: `o = O { … }` names `o` only as its target.
    let touches = |n: &Value| {
        n.any_node(&mut |m| match m.unspan() {
            Value::Var(x) | Value::Set(x, _) => *x == o,
            _ => false,
        })
    };
    if !touches(st) {
        return After::Neutral;
    }
    let is_o = |v: &Value| matches!(v.unspan(), Value::Var(x) if *x == o);
    let mints = |n: &Value| {
        n.any_node(&mut |m| {
            matches!(m.unspan(), Value::Call(d, a) if *d == database
            && a.first().is_some_and(is_o))
        })
    };
    match st.unspan() {
        // A block is its statements, in order: the first that is not neutral decides.
        Value::Block(b) => b
            .operators
            .iter()
            .map(|op| after_escape(op, o, frees, presence, database))
            .find(|a| *a != After::Neutral)
            .unwrap_or(After::Neutral),
        Value::Insert(ops) => ops
            .iter()
            .map(|op| after_escape(op, o, frees, presence, database))
            .find(|a| *a != After::Neutral)
            .unwrap_or(After::Neutral),
        Value::Call(d, a) if (*d == frees.0 || *d == frees.1) && a.first().is_some_and(is_o) => {
            if a.iter().skip(1).any(names) {
                After::Read
            } else {
                After::Neutral
            }
        }
        Value::Call(d, a) if *d == database && a.first().is_some_and(is_o) => After::Remint,
        Value::Set(x, v) if *x == o && !names(v) => After::Remint,
        Value::If(c, t, f)
            if matches!(c.unspan(), Value::Call(d, a) if (*d == presence.0 || *d == presence.1)
                && a.len() == 1 && is_o(&a[0])) =>
        {
            if mints(t) || mints(f) {
                After::Remint
            } else {
                After::Neutral
            }
        }
        _ => After::Read,
    }
}

/// Is `o` dead after every escape `f = <holder of o>` in `code`: from that statement on, through
/// the rest of each enclosing statement list (and, for an enclosing loop, its next pass from the
/// top), is `o` minted again before anything reads it?
#[expect(
    clippy::too_many_arguments,
    reason = "the liveness walk's tables, passed down unchanged"
)]
fn dead_after_every(
    code: &Value,
    f: u16,
    holders: &[u16],
    o: u16,
    frees: (u32, u32),
    presence: (u32, u32),
    database: u32,
    bind: &dyn Fn(&Value) -> bool,
) -> bool {
    // Each level: the statement list, the index of the statement holding the escape, and
    // whether the list is a loop body.
    #[expect(
        clippy::many_single_char_names,
        reason = "IR walk in the plan's notation: f holder, g closure, o owner, c capture, v value"
    )]
    fn find<'a>(
        n: &'a Value,
        f: u16,
        holders: &[u16],
        bind: &dyn Fn(&Value) -> bool,
        path: &mut Vec<(&'a [Value], usize, bool)>,
        out: &mut Vec<Vec<(&'a [Value], usize, bool)>>,
    ) {
        let (list, is_loop): (&[Value], bool) = match n.unspan() {
            Value::Block(b) => (&b.operators, false),
            Value::Loop(b) => (&b.operators, true),
            Value::Insert(ops) => (ops, false),
            Value::If(c, t, e) => {
                for k in [&**c, &**t, &**e] {
                    find(k, f, holders, bind, path, out);
                }
                return;
            }
            Value::Set(x, v) => {
                if *x == f
                    && (matches!(v.unspan(), Value::Var(g) if holders.contains(g)) || bind(v))
                {
                    out.push(path.clone());
                }
                return find(v, f, holders, bind, path, out);
            }
            Value::Call(_, a) => {
                for k in a {
                    find(k, f, holders, bind, path, out);
                }
                return;
            }
            Value::Return(v) => return find(v, f, holders, bind, path, out),
            _ => return,
        };
        for (i, st) in list.iter().enumerate() {
            path.push((list, i, is_loop));
            find(st, f, holders, bind, path, out);
            path.pop();
        }
    }
    let mut paths = Vec::new();
    find(code, f, holders, bind, &mut Vec::new(), &mut paths);
    paths.iter().all(|path| {
        for &(list, idx, is_loop) in path.iter().rev() {
            for st in &list[idx + 1..] {
                match after_escape(st, o, frees, presence, database) {
                    After::Remint => return true,
                    After::Read => return false,
                    After::Neutral => {}
                }
            }
            if is_loop {
                for st in &list[..=idx] {
                    match after_escape(st, o, frees, presence, database) {
                        After::Remint => break,
                        After::Read => return false,
                        After::Neutral => {}
                    }
                }
            }
        }
        true
    })
}

/// @PLN239 P5 S4, `@FR-L-CapOwn` (loft#2747) — the move at the escape, decided at compile time.
///
/// `g = mk(P { x: i, y: i }); if i == 1 { f = g; }`: the closure `g` holds captures the factory's
/// argument, a compiler temp `O` (a literal's work reference) that nothing reads after the call.
/// Where the closure escapes into another function-value local (`f = g`), the store moves to the
/// record's owner slot right there — `OpSetDbRef(closure(f), own, OpGetDbRef(closure(f), slot))`
/// — and `O` is reset to null, so its later release frees nothing and a loop's next mint makes a
/// fresh store.  On a path with no escape nothing moves: the closure borrows `O` and `O` is
/// released as before.  The record's cascade releases the moved store once.
///
/// Taken for an owner only where the whole function is decided: `O` is a compiler temp whose
/// plan is `Owner` or `Captured`, every holder of it (`g = factory(O)`) is used only by calls,
/// the keep's stash (`__fkeep_N = g`), the fn-ref ops (`OpFnRefClosure`, `OpDropFnRef`,
/// `OpFreeRef`, `OpFnRefDetachShared`) and escapes into function-value locals, and at every escape
/// the holder's `g = factory(O)` is known on that path, with `O` not minted again since.  Any
/// other use — a return, a field, an argument — leaves `O` to the run-time take-over.  Answers
/// the owners it moved.  `LOFT_NO_ESCAPE_MOVE=1` leaves every owner to the take-over.
#[expect(
    clippy::too_many_lines,
    reason = "one pass over the function: candidates, holders, facts, liveness and placement share their tables; @PLN239 P5 S9 removes most of it"
)]
fn escape_moves(
    data: &Data,
    database: &crate::database::Stores,
    d_nr: u32,
    owners: &[(u16, Vec<Capture>, Hooks)],
    code: &mut Value,
) -> Vec<u16> {
    let vars = &data.body(d_nr).variables;
    let candidates: Vec<u16> = owners
        .iter()
        .filter(|(o, _, h)| {
            !vars.is_argument(*o)
                && !vars.is_captured(*o)
                && matches!(vars.tp(*o).base(), Type::Reference(..))
                // A moved owner's end skips its drop (the null fails its presence test): sound
                // where the closure's release runs every hook the owner's would, or there are
                // none to run.
                && (*h == Hooks::Captured
                    || (*h == Hooks::Owner && !data.type_owns_droppable_anywhere(vars.tp(*o))))
        })
        .map(|(o, _, _)| *o)
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    let is_fn = |v: u16| v < vars.count() && matches!(vars.tp(v).base(), Type::Function(..));
    // The holder a `Set(g, factory(…))` establishes: (g, O, capture).
    let holds = |v: &Value| escape_holds(data, database, vars, &candidates, v);
    let mut holders: Vec<(u16, u16)> = Vec::new();
    let mut refused: Vec<u16> = Vec::new();
    code.any_node(&mut |n| {
        if let Value::Set(g, v) = n.unspan()
            && is_fn(*g)
        {
            for (o, _) in holds(v) {
                if !holders.contains(&(*g, o)) {
                    holders.push((*g, o));
                }
            }
        }
        false
    });
    if holders.is_empty() {
        return Vec::new();
    }
    // A holder may hold different owners on different paths (`f = mk(a)`, later `f = mk(o)`):
    // each escape takes the owner its path's fact names, and a use the move does not understand
    // refuses every owner the holder may hold.
    // A closure bound straight into a holder that outlives the owner (`f = mk(o)` in an inner
    // block, `f` declared outside it) escapes at that bind, a shape this move does not place:
    // each `g = factory(O)` must sit in a statement list that later drops `g` (`OpDropFnRef(g)`),
    // so the closure ends with that block.  A bind nested in an expression is refused too.
    // Holders the function returns: a return is their escape, placed at their bind.
    let mut returned: Vec<u16> = Vec::new();
    code.any_node(&mut |n| {
        if let Value::Return(r) = n.unspan()
            && let Value::Var(g) = r.unspan()
            && holders.iter().any(|&(h, _)| h == *g)
            && !returned.contains(g)
        {
            returned.push(*g);
        }
        false
    });
    // A bind is itself the escape when its holder outlives the statement list holding it
    // (`f = mk(o)` in an inner block, `f` declared outside) or leaves by a return: (g, O).
    let mut bind_escapes: Vec<(u16, u16)> = Vec::new();
    {
        let drop_fn = data.def_nr("OpDropFnRef");
        let mut bound_in_list: Vec<(u16, u16)> = Vec::new();
        fn lists<'a>(n: &'a Value, out: &mut Vec<&'a [Value]>) {
            match n.unspan() {
                Value::Block(b) | Value::Loop(b) => {
                    out.push(&b.operators);
                    for op in &b.operators {
                        lists(op, out);
                    }
                }
                Value::Insert(ops) => {
                    out.push(ops);
                    for op in ops {
                        lists(op, out);
                    }
                }
                Value::If(c, t, e) => {
                    for k in [&**c, &**t, &**e] {
                        lists(k, out);
                    }
                }
                Value::Set(_, v) | Value::Return(v) => lists(v, out),
                Value::Call(_, a) => {
                    for k in a {
                        lists(k, out);
                    }
                }
                _ => {}
            }
        }
        let mut all = Vec::new();
        lists(code, &mut all);
        for list in all {
            for (i, st) in list.iter().enumerate() {
                let Value::Set(g, v) = st.unspan() else {
                    continue;
                };
                for (o, _) in holds(v) {
                    let dropped = list[i + 1..].iter().any(|later| {
                        later.any_node(&mut |m| matches!(m.unspan(), Value::Call(d, a)
                            if *d == drop_fn
                                && matches!(a.first().map(Value::unspan), Some(Value::Var(x)) if x == g)))
                    });
                    if returned.contains(g) || !dropped {
                        bind_escapes.push((*g, o));
                    }
                    bound_in_list.push((*g, o));
                }
            }
        }
        for &(g, o) in &holders {
            if !bound_in_list.contains(&(g, o)) {
                refused.push(o);
            }
        }
    }
    let owners_of = |g: u16| -> Vec<u16> {
        holders
            .iter()
            .filter(|&&(h, _)| h == g)
            .map(|&(_, o)| o)
            .collect()
    };
    let holder_of = |g: u16| holders.iter().find(|&&(h, _)| h == g).map(|&(_, o)| o);
    let ops = (
        data.def_nr("OpFnRefClosure"),
        data.def_nr("OpDropFnRef"),
        data.def_nr("OpFreeRef"),
        data.def_nr("OpFnRefDetachShared"),
    );
    // Every use of a holder must be one the move understands.
    fn uses(
        n: &Value,
        holder_of: &dyn Fn(u16) -> Option<u16>,
        owners_of: &dyn Fn(u16) -> Vec<u16>,
        is_fn: &dyn Fn(u16) -> bool,
        ops: (u32, u32, u32, u32),
        refused: &mut Vec<u16>,
    ) {
        match n.unspan() {
            Value::Var(g) => {
                refused.extend(owners_of(*g));
            }
            Value::Return(r) if matches!(r.unspan(), Value::Var(g) if holder_of(*g).is_some()) => {}
            Value::Set(x, v) => match v.unspan() {
                Value::Var(g) if holder_of(*g).is_some() && is_fn(*x) => {}
                _ => uses(v, holder_of, owners_of, is_fn, ops, refused),
            },
            Value::Call(op, args) if [ops.0, ops.1, ops.2, ops.3].contains(op) => {
                for a in args {
                    if !matches!(a.unspan(), Value::Var(g) if holder_of(*g).is_some()) {
                        uses(a, holder_of, owners_of, is_fn, ops, refused);
                    }
                }
            }
            _ => {
                let mut kids: Vec<&Value> = Vec::new();
                match n.unspan() {
                    Value::Call(_, a)
                    | Value::CallRef(_, a)
                    | Value::Insert(a)
                    | Value::Tuple(a)
                    | Value::Parallel(a) => kids.extend(a.iter()),
                    Value::Block(b) | Value::Loop(b) => kids.extend(b.operators.iter()),
                    Value::If(c, t, f) => kids.extend([&**c, &**t, &**f]),
                    Value::Return(v) | Value::Drop(v) | Value::Yield(v) => kids.push(v),
                    Value::Iter(_, a, b, c) => kids.extend([&**a, &**b, &**c]),
                    Value::TuplePut(_, _, v) => kids.push(v),
                    _ => {}
                }
                for k in kids {
                    uses(k, holder_of, owners_of, is_fn, ops, refused);
                }
            }
        }
    }
    uses(code, &holder_of, &owners_of, &is_fn, ops, &mut refused);
    // Walk the statements in order: the holder's fact on each path, and every escape.
    struct Walk<'a> {
        data: &'a Data,
        database: &'a crate::database::Stores,
        vars: &'a crate::variables::Function,
        candidates: &'a [u16],
        holder_of: &'a dyn Fn(u16) -> Option<u16>,
        owners_of: &'a dyn Fn(u16) -> Vec<u16>,
        bind_escapes: &'a [(u16, u16)],
        escapes: Vec<(u16, u16, Capture)>,
        refused: Vec<u16>,
    }
    impl Walk<'_> {
        fn holds(&self, v: &Value) -> Option<(u16, Capture)> {
            escape_holds(self.data, self.database, self.vars, self.candidates, v)
                .into_iter()
                .next()
        }
        /// `facts`: holder → (owner, capture) known at this point on this path.
        fn list(&mut self, ops: &[Value], facts: &mut Vec<(u16, u16, Capture)>) {
            for op in ops {
                self.stmt(op, facts);
            }
        }
        fn mints(&self, n: &Value, o: u16) -> bool {
            n.any_node(&mut |m| match m.unspan() {
                Value::Set(x, _) => *x == o,
                Value::Call(_, a) => {
                    self.data.def_nr("OpDatabase") != u32::MAX
                        && matches!(m.unspan(), Value::Call(d, _) if self.data.def(*d).name() == "OpDatabase")
                        && matches!(a.first().map(Value::unspan), Some(Value::Var(x)) if *x == o)
                }
                _ => false,
            })
        }
        fn stmt(&mut self, op: &Value, facts: &mut Vec<(u16, u16, Capture)>) {
            match op.unspan() {
                Value::Set(g, v) => {
                    // A stash of the closure a rebind displaces (`__fkeep_N`, `__fdisp_N`) is
                    // the keep's own bookkeeping, not an escape.
                    let stash = {
                        let n = self.vars.label(*g);
                        n.starts_with("__fkeep_") || n.starts_with("__fdisp_")
                    };
                    if let Value::Var(h) = v.unspan()
                        && (self.holder_of)(*h).is_some()
                        && !stash
                    {
                        match facts.iter().find(|(x, _, _)| x == h) {
                            Some(&(_, fo, c)) => self.escapes.push((*g, fo, c)),
                            None => self.refused.extend((self.owners_of)(*h)),
                        }
                    }
                    // The value is evaluated first; a mint of an owner inside it ends its facts.
                    for (_, o, _) in facts.clone() {
                        if self.mints(v, o) && !matches!(self.holds(v), Some((p, _)) if p == o) {
                            facts.retain(|(_, p, _)| *p != o);
                        }
                    }
                    facts.retain(|(x, _, _)| x != g);
                    if let Some((o, c)) = self.holds(v) {
                        facts.push((*g, o, c));
                        if self.bind_escapes.contains(&(*g, o)) {
                            self.escapes.push((*g, o, c));
                        }
                    }
                    facts.retain(|(_, p, _)| p != g);
                }
                Value::If(c, t, f) => {
                    self.stmt(c, facts);
                    for arm in [&**t, &**f] {
                        let mut inner = facts.clone();
                        self.stmt(arm, &mut inner);
                    }
                    // A holder or owner written in an arm: its fact ends after the branch.
                    for (g, o, _) in facts.clone() {
                        if [&**t, &**f].iter().any(|a| {
                            a.any_node(&mut |m| matches!(m.unspan(), Value::Set(x, _) if *x == g))
                                || self.mints(a, o)
                        }) {
                            facts.retain(|(x, _, _)| *x != g);
                        }
                    }
                }
                Value::Block(b) => {
                    self.list(&b.operators, facts);
                }
                Value::Insert(ops) => self.list(ops, facts),
                Value::Loop(b) => {
                    // A fact from before the loop holds inside only where the loop neither
                    // reassigns the holder nor mints its owner.
                    let body = Value::Loop(b.clone());
                    facts.retain(|(g, o, _)| {
                        !body.any_node(&mut |m| matches!(m.unspan(), Value::Set(x, _) if *x == *g))
                            && !self.mints(&body, *o)
                    });
                    let mut inner = facts.clone();
                    self.list(&b.operators, &mut inner);
                }
                _ => {}
            }
        }
    }
    let mut walk = Walk {
        data,
        database,
        vars,
        candidates: &candidates,
        holder_of: &holder_of,
        owners_of: &owners_of,
        bind_escapes: &bind_escapes,
        escapes: Vec::new(),
        refused,
    };
    walk.stmt(code, &mut Vec::new());
    let mut refused = walk.refused;
    // A user's local is moved only where nothing reads it after the escape on that path
    // (`dead_after`); a compiler temp has no reader but its own mint and release.
    for &(f, o, _) in &walk.escapes {
        if refused.contains(&o) {
            continue;
        }
        // The owner and every user's local that views its store (`w` of `__vdb_1`): a moved
        // store is read through either only while the closure lives.
        let watched: Vec<u16> = (0..vars.count())
            .filter(|&v| !vars.is_compiler_generated(v) && (v == o || store_owner(vars, v) == o))
            .collect();
        if watched.is_empty() {
            continue;
        }
        let ops = (data.def_nr("OpFreeRef"), data.def_nr("OpFreeRefIfDistinct"));
        let presence = (data.def_nr("OpRefIsNull"), data.def_nr("OpConvBoolFromRef"));
        let database = data.def_nr("OpDatabase");
        let holders_of_o: Vec<u16> = holders
            .iter()
            .filter(|&&(_, p)| p == o)
            .map(|&(g, _)| g)
            .collect();
        let bind =
            |v: &Value| bind_escapes.contains(&(f, o)) && holds(v).iter().any(|&(p, _)| p == o);
        if watched
            .iter()
            .any(|&w| !dead_after_every(code, f, &holders_of_o, w, ops, presence, database, &bind))
        {
            refused.push(o);
        }
    }
    let escapes: Vec<(u16, u16, Capture)> = walk
        .escapes
        .into_iter()
        .filter(|(_, o, _)| !refused.contains(o))
        .collect();
    let mut moved: Vec<u16> = candidates
        .iter()
        .copied()
        // Only an owner the move is placed for leaves the take-over: one whose holders never
        // escape (`f = mk(o)` kept in scope to the end) still needs it at the owner's end.
        .filter(|o| {
            !refused.contains(o)
                && holders.iter().any(|&(_, p)| p == *o)
                && escapes.iter().any(|&(_, p, _)| p == *o)
        })
        .collect();
    moved.sort_unstable();
    moved.dedup();
    if moved.is_empty() {
        return moved;
    }
    let fn_closure = data.def_nr("OpFnRefClosure");
    let get = data.def_nr("OpGetDbRef");
    let set = data.def_nr("OpSetDbRef");
    let null = data.def_nr("OpNullRefSentinel");
    // The move goes right after each escape, in the statement list that holds it.
    let after = |op: &Value| -> Vec<Value> {
        let Value::Set(f, v) = op.unspan() else {
            return Vec::new();
        };
        let found = match v.unspan() {
            Value::Var(g) => escapes
                .iter()
                .find(|(x, p, _)| x == f && moved.contains(p) && owners_of(*g).contains(p))
                .copied(),
            // A bind that is itself the escape.
            _ => holds(v).into_iter().find_map(|(o, _)| {
                if !bind_escapes.contains(&(*f, o)) {
                    return None;
                }
                escapes
                    .iter()
                    .find(|(x, p, _)| x == f && *p == o && moved.contains(p))
                    .copied()
            }),
        };
        let Some((_, o, c)) = found else {
            return Vec::new();
        };
        let clos = || Value::Call(fn_closure, vec![Value::Var(*f)]);
        // One block, so the store records read the move as the owner's store handed on
        // (`store_records::eval`, "capture escape move"), not as a write and a null.
        vec![v_block(
            vec![
                Value::Call(
                    set,
                    vec![
                        clos(),
                        Value::Int(i32::from(c.own)),
                        Value::Call(get, vec![clos(), Value::Int(i32::from(c.slot))]),
                    ],
                ),
                // A compiler temp's null releases nothing (`null_reset_of_temp`); a user's local
                // lets go with a bare null, which no backend reads as a rebind
                // (`Function::owns_displaced_store`): either way the store stays the closure's.
                if vars.is_compiler_generated(o) {
                    v_set(o, Value::Call(null, Vec::new()))
                } else {
                    v_set(o, Value::Null)
                },
            ],
            Type::Void,
            ESCAPE_MOVE,
        )]
    };
    fn place(n: &mut Value, after: &dyn Fn(&Value) -> Vec<Value>) {
        let list = match n {
            Value::Span(b) => return place(&mut b.1, after),
            Value::Block(b) | Value::Loop(b) => &mut b.operators,
            Value::Insert(ops) => ops,
            Value::If(c, t, f) => {
                place(c, after);
                place(t, after);
                place(f, after);
                return;
            }
            Value::Set(_, v) | Value::Return(v) => return place(v, after),
            Value::Call(_, args) => {
                for a in args {
                    place(a, after);
                }
                return;
            }
            _ => return,
        };
        let mut out = Vec::with_capacity(list.len());
        for mut op in std::mem::take(list) {
            place(&mut op, after);
            let extra = after(&op);
            out.push(op);
            out.extend(extra);
        }
        *list = out;
    }
    place(code, &after);
    moved
}

/// What a taken owner's own drop hook does at its release (`@FR-H-Drop`).  The closure that
/// took the store runs the hooks of what it CAPTURED, at its own release (its owner slot's
/// cascade, or `capture_adoption::guard_on_owner` for a vector); the owner's end runs the
/// rest.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Hooks {
    /// The owner's drop is exactly the captured value's (the argument is the owner, or a member
    /// whose siblings and enclosing records own nothing droppable): a taken owner runs none.
    Captured,
    /// The captured value owns nothing droppable: the owner's whole drop still runs at its end,
    /// taken or not, and only the free is the closure's.
    Owner,
    /// The captured value is the member at byte offset `skip` from the owner's record, `depth`
    /// embedded records down, and the owner owns more than it: a taken owner runs its type's
    /// `OpDropAllExcept(self, skip, depth)`, every release but that member's.
    Except { skip: i32, depth: i32 },
    /// The captured value is an ELEMENT of a vector the owner's record holds directly, and its
    /// siblings own a droppable: the holder that takes the store runs the owner type's
    /// `OpDropAllExcept(o, -1, 0, at)` there, with `at` the element it captured — every release
    /// but that element's (no byte path names an element: it lives in its vector's record).
    Element,
}

/// The owners in `d_nr` handed to a factory's captured parameter, each with the captures that
/// may hold it and what its drop hook does once taken: a local of this frame (a parameter is
/// the caller's question), named directly, as the tail of the literal block that built it, or
/// as the base of a field or element projection (`mk(o.inner)`, `mk(vs[0])`).  An owner whose
/// drop is neither the captured value's nor free of it (`o.inner` where `o` also owns another
/// droppable) is taken through its except cascade (`Hooks::Except`) where the member is an
/// embedded field of a user's local, and through the element skip of that except
/// (`Hooks::Element`) where the member is an element of a vector the owner's except walks;
/// elsewhere (a compiler temp's member, an element deeper in) it is not taken, and stays a
/// borrow.
fn owners(
    data: &Data,
    database: &crate::database::Stores,
    d_nr: u32,
) -> Vec<(u16, Vec<Capture>, Hooks)> {
    let vars = &data.body(d_nr).variables;
    let mut out: Vec<(u16, Vec<Capture>, Hooks)> = Vec::new();
    let mut refused: Vec<u16> = Vec::new();
    data.body(d_nr).code.any_node(&mut |n| {
        let called = match n.unspan() {
            Value::Call(f, args) => Some((*f, args)),
            // `p = wrapc; p(f)` reaches `wrapc`.
            Value::CallRef(p, args) => {
                crate::closure_copy::known_target(data, d_nr, *p).map(|f| (f, args))
            }
            _ => None,
        };
        if let Some((f, args)) = called {
            for c in factory_captures(data, database, f) {
                // A fn-ref local handed to a fn-ref parameter (loft#2831): the local owns its
                // closure record, and so does each compiler temp copied from it (the displaced
                // value of a store-back, `f = wrapc(f)`).  The closure runs the record's hooks
                // (`OpDropFnRef`) at its own release, so the plan is `Hooks::Captured`.
                if c.fn_ref {
                    let Some(arg) = args.get(c.param) else {
                        continue;
                    };
                    let named = crate::closure_copy::names_answered(data, arg);
                    for o in named.into_iter().flat_map(|a| fn_owners(data, d_nr, a)) {
                        match out.iter().position(|(v, _, _)| *v == o) {
                            Some(i) if out[i].2 == Hooks::Captured => {
                                if !out[i]
                                    .1
                                    .iter()
                                    .any(|k| k.lambda == c.lambda && k.slot == c.slot)
                                {
                                    out[i].1.push(c);
                                }
                            }
                            Some(_) => {}
                            None => out.push((o, vec![c], Hooks::Captured)),
                        }
                    }
                    continue;
                }
                let Some(place) = args
                    .get(c.param)
                    .and_then(|a| owner_place(data, database, vars, a))
                else {
                    continue;
                };
                let o = store_owner(vars, place.var);
                if o >= vars.count()
                    || vars.is_argument(o)
                    || !matches!(vars.tp(o).base(), Type::Reference(..))
                    || refused.contains(&o)
                {
                    continue;
                }
                let hooks = if !data.type_owns_droppable_anywhere(&place.tp) {
                    Some(Hooks::Owner)
                } else if place.exact {
                    Some(Hooks::Captured)
                } else if place.except
                    && place.depth > 0
                    && o == place.var
                    && !vars.is_compiler_generated(o)
                {
                    Some(Hooks::Except {
                        skip: place.skip,
                        depth: place.depth,
                    })
                } else if let Some(vector) = place.element
                    && element_owner(data, vars, o, vector, place.depth)
                {
                    Some(Hooks::Element)
                } else {
                    None
                };
                let found = out.iter().position(|(v, _, _)| *v == o);
                match (hooks, found) {
                    (Some(h), Some(i)) if out[i].2 == h => {
                        let caps = &mut out[i].1;
                        if !caps
                            .iter()
                            .any(|k| k.lambda == c.lambda && k.slot == c.slot)
                        {
                            caps.push(c);
                        }
                    }
                    (Some(h), None) => out.push((o, vec![c], h)),
                    // Two calls that leave the owner's end different hooks to run, or one that
                    // leaves it all but the captured member's: no take-over of this owner.
                    (_, i) => {
                        if let Some(i) = i {
                            out.remove(i);
                        }
                        refused.push(o);
                    }
                }
            }
        }
        false
    });
    out
}

/// Is `v` a function-value local of `d_nr`?
fn is_fn_local(data: &Data, d_nr: u32, v: u16) -> bool {
    let vars = &data.body(d_nr).variables;
    v < vars.count() && matches!(vars.tp(v).base(), Type::Function(..))
}

/// The owners of the closure record fn-ref local `a` holds when it is handed to a factory: `a`
/// itself, and every compiler temp of the frame assigned `a` whole (`t = a`), which holds the
/// same record after `a` is rebound — the store-back's displaced value.  A parameter owns
/// nothing here (its caller does).  Every take-over is guarded at run time by the holder's
/// slot naming the owner's record, so an owner listed here that never holds it takes nothing.
fn fn_owners(data: &Data, d_nr: u32, a: u16) -> Vec<u16> {
    let vars = &data.body(d_nr).variables;
    if !is_fn_local(data, d_nr, a) || vars.is_argument(a) {
        return Vec::new();
    }
    let mut out = vec![a];
    // A name given the answer of a call that hands back a closure holds what one of the names the
    // call was given holds.
    let mut at = 0;
    while let Some(&held) = out.get(at) {
        at += 1;
        data.body(d_nr).code.any_node(&mut |n| {
            if let Value::Set(t, val) = n
                && *t == held
                && matches!(val.unspan(), Value::Call(..))
            {
                for v in crate::closure_copy::names_answered(data, val) {
                    if is_fn_local(data, d_nr, v) && !vars.is_argument(v) && !out.contains(&v) {
                        out.push(v);
                    }
                }
            }
            false
        });
    }
    data.body(d_nr).code.any_node(&mut |n| {
        if let Value::Set(t, val) = n
            && matches!(val.unspan(), Value::Var(x) if *x == a)
            && *t != a
            && is_fn_local(data, d_nr, *t)
            && vars.is_compiler_generated(*t)
            && !out.contains(t)
        {
            out.push(*t);
        }
        false
    });
    out
}

/// Where an argument reads from: the local `var`, the type `tp` of the value handed over,
/// whether `var`'s drop is `tp`'s alone (`exact`), and the path to it — `skip` bytes into
/// `var`'s record, `depth` embedded records down — with whether every record on that path has
/// an except cascade (`except`, `Hooks::Except`).
struct Place {
    var: u16,
    tp: Type,
    exact: bool,
    skip: i32,
    depth: i32,
    except: bool,
    /// An element of a vector (`mk(vs[0])`, `mk(o.items[0])`): the vector's element type def,
    /// where the vector is the local itself (`depth == 0`) or a member of the local's record
    /// (`depth == 1`, every record on the way with an except cascade) — the two places an
    /// owner's except walks it directly (`element_owner`).
    element: Option<u32>,
}

/// Can owner `o` be taken over through an ELEMENT of a vector of element type `elm` read
/// `depth` members below it (`Place::element`)?  Its record type has an except cascade, and —
/// for a vector local (`depth == 0`, `o` the record its store hangs from, `store_owner`) — a
/// member that is a vector of `elm`, so the except's own walk meets the element.  Any other
/// owner answers no: an except cascade walks only its own vector members (an embedded record's
/// elements are released by that record's full cascade), so the element's hooks would run
/// twice, and the take-over is not offered.
fn element_owner(
    data: &Data,
    vars: &crate::variables::Function,
    o: u16,
    elm: u32,
    depth: i32,
) -> bool {
    let Type::Reference(r, _) = vars.tp(o).base() else {
        return false;
    };
    if data.drop_cascade_except_nr(*r) == u32::MAX {
        return false;
    }
    depth == 1
        || data
            .def(*r)
            .attributes()
            .iter()
            .any(|a| matches!(a.typedef.base(), Type::Vector(e, _) if data.type_def_nr(e) == elm))
}

/// The local an argument names — a variable, the tail of the block that built it, or the base
/// of a field (`OpGetField`) or element (`OpGetVector`) projection of one — with the type it
/// hands over and whether the local's drop is exactly that value's: at every level of the
/// projection, the enclosing record declares no `OpDrop` and no other member (no other element)
/// owns a droppable.  Any other shape answers `None`: a call result, a tuple element or a
/// projection through another op names no local whose release this frame holds, so the
/// argument stays a borrow (the take-over is offered only where its owner is known).
fn owner_place(
    data: &Data,
    database: &crate::database::Stores,
    vars: &crate::variables::Function,
    arg: &Value,
) -> Option<Place> {
    match arg.unspan() {
        Value::Var(v) if *v < vars.count() => Some(Place {
            var: *v,
            tp: vars.tp(*v).clone(),
            exact: true,
            skip: 0,
            depth: 0,
            except: true,
            element: None,
        }),
        Value::Block(b) => b
            .operators
            .last()
            .and_then(|l| owner_place(data, database, vars, l)),
        Value::Call(d, args) if data.def(*d).name() == "OpGetField" => {
            let [base, Value::Int(off), ..] = args.as_slice() else {
                return None;
            };
            let up = owner_place(data, database, vars, base)?;
            let Type::Reference(r, _) = up.tp.base() else {
                return None;
            };
            let r = *r;
            let kt = data.def(r).known_type();
            let mut field = None;
            let mut others = false;
            for a in data.def(r).attributes() {
                if i32::from(database.position(kt, &a.name)) == *off && field.is_none() {
                    field = Some(a.typedef.clone());
                } else if data.type_owns_droppable_anywhere(&a.typedef) {
                    others = true;
                }
            }
            let tp = field?;
            // A pointer field names a record of its own: no embedded path runs through it.
            let embedded =
                !matches!(tp.base(), Type::Reference(_, deps) if deps.is_pointer_marker());
            Some(Place {
                var: up.var,
                exact: up.exact && !others && data.drop_hook_nr(r) == u32::MAX,
                skip: up.skip + off,
                depth: up.depth + 1,
                except: up.except && embedded && data.drop_cascade_except_nr(r) != u32::MAX,
                element: None,
                tp,
            })
        }
        Value::Call(d, args) if data.def(*d).name() == "OpGetVector" => {
            let up = owner_place(data, database, vars, args.first()?)?;
            let Type::Vector(elm, _) = up.tp.base() else {
                return None;
            };
            let tp = (**elm).clone();
            // Every other element is a sibling of the one handed over.
            let exact = up.exact && !data.type_owns_droppable_anywhere(&tp);
            // An element is no embedded member: no byte path skips it, but an except cascade's
            // walk of the vector skips it by reference, where the vector is one the owner's
            // except walks itself (`element_owner`).
            let element =
                (up.depth == 0 || (up.depth == 1 && up.except)).then(|| data.type_def_nr(&tp));
            Some(Place {
                var: up.var,
                tp,
                exact,
                skip: 0,
                depth: up.depth,
                except: false,
                element,
            })
        }
        _ => None,
    }
}

/// The local that owns the store `v` lives in: `v` itself for a record, and for a vector the
/// one record local its type depends on (`w: vector<τ>["__vdb_2"]`, the vector a field of the
/// store `__vdb_2` minted).  A vector with no single such owner answers itself, which
/// `owners` then refuses as no `Reference` — a vector named through a parameter, or one
/// depending on two stores, has no release here to take over.
fn store_owner(vars: &crate::variables::Function, v: u16) -> u16 {
    if v >= vars.count() || !matches!(vars.tp(v).base(), Type::Vector(..)) {
        return v;
    }
    match vars.tp(v).depend().as_slice() {
        [o] if *o < vars.count() => *o,
        _ => v,
    }
}

/// The closure records `f`'s answer holds a frame of (`Deps::callee_frame1`): the record type
/// of each local a callee-frame note of its returned function type names.  A factory placed
/// from its header (@PLN249) answers as its body did.
/// The note names one local at most: a function that answers a lambda at one exit and another at
/// the next is read exit by exit (`LOFT_NO_ANSWER_PER_EXIT=1` reads the note alone).
pub(crate) fn frame_records(data: &Data, f: u32) -> Vec<u32> {
    let every_exit = !crate::env_once!(crate::keys::env_set("LOFT_NO_ANSWER_PER_EXIT"));
    answer_records(data, f, every_exit)
}

/// [`frame_records`], off the note alone unless `every_exit`.
fn answer_records(data: &Data, f: u32, every_exit: bool) -> Vec<u32> {
    if let Some(fact) = crate::scopes::placed_fact(data, f, crate::scopes::FACT_FRAME_RECORDS) {
        return fact
            .map(|t| {
                t.split(' ')
                    .filter_map(|r| r.strip_prefix('#')?.parse().ok())
                    .collect()
            })
            .unwrap_or_default();
    }
    let def = data.def(f);
    let def_body = data.body(f);
    if !def.is_loft_defined(def_body) || matches!(def_body.code.unspan(), Value::Null) {
        return Vec::new();
    }
    let Type::Function(_, _, deps, _) = def.returned().base() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in deps.entries() {
        let DepEntry::CalleeFrame(w) = e else {
            continue;
        };
        if w >= def_body.variables.count() {
            continue;
        }
        if let Type::Reference(record, _) = def_body.variables.tp(w).base() {
            out.push(*record);
        }
    }
    if every_exit {
        for record in crate::closure_copy::answered_records(data, f) {
            if record != u32::MAX && !out.contains(&record) {
                out.push(record);
            }
        }
    }
    out
}

/// `@FR-L-CapOwn` — the parameters `f` hands to a function whose closure it answers as its own:
/// `fn nest(f) { wrap(f) }`.  Each as `(parameter of f, that function, its parameter)`; the
/// answer holds what that function's holds.  A parameter given another value first is none: the
/// caller's closure is not what is handed on.  `LOFT_NO_CAPTURE_HANDED_ON=1` reads none.
pub(crate) fn handed_on(data: &Data, f: u32) -> Vec<(usize, u32, usize)> {
    if crate::env_once!(crate::keys::env_set("LOFT_NO_CAPTURE_HANDED_ON")) {
        return Vec::new();
    }
    if let Some(fact) = crate::scopes::placed_fact(data, f, crate::scopes::FACT_HANDED_ON) {
        let one = |t: &str| {
            let mut parts = t.split(':');
            Some((
                parts.next()?.parse().ok()?,
                parts.next()?.strip_prefix('#')?.parse().ok()?,
                parts.next()?.parse().ok()?,
            ))
        };
        return fact
            .map(|t| t.split(' ').filter_map(one).collect())
            .unwrap_or_default();
    }
    let def = data.def(f);
    let def_body = data.body(f);
    if !def.is_loft_defined(def_body)
        || matches!(def_body.code.unspan(), Value::Null)
        || !matches!(def.returned().base(), Type::Function(..))
    {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (g, args) in crate::closure_copy::answering_calls(data, f) {
        for (q, arg) in args.iter().enumerate() {
            let Value::Var(v) = arg.unspan() else {
                continue;
            };
            if !def_body.variables.is_argument(*v) || crate::closure_copy::is_given(data, f, *v) {
                continue;
            }
            let name = def_body.variables.name(*v);
            let param = def.attributes().iter().position(|a| a.name == name);
            if let Some(p) = param
                && !def.attributes()[p].hidden
                && !out.contains(&(p, g, q))
            {
                out.push((p, g, q));
            }
        }
    }
    out
}

/// The parameters of `f` its answered closure captures with an owner slot (`p` beside
/// `p__own` in the closure record its callee-frame note names): what a call's answer holds of
/// its arguments, for the store records.  One it owns (a moved variant's) is not among them: the
/// answer owns that.  Every exit is read whatever the compiler read, so that a release emitted off
/// the note alone is seen for what it is.
pub(crate) fn captured_params(data: &Data, f: u32) -> Vec<usize> {
    captured_through(data, f, &mut Vec::new())
}

/// [`captured_params`], with the functions of `asked` being answered already: one met again on the
/// way adds nothing its other exits do not.
fn captured_through(data: &Data, f: u32, asked: &mut Vec<u32>) -> Vec<usize> {
    if f as usize >= data.definitions.len() {
        return Vec::new();
    }
    let def = data.def(f);
    let moved = def.moved_params();
    let mut out = Vec::new();
    for record in answer_records(data, f, true) {
        let record = &record;
        for (param, a) in def.attributes().iter().enumerate() {
            if !a.hidden
                && (param >= 64 || moved & (1 << param) == 0)
                && data.attr(*record, &a.name) != usize::MAX
                && data.attr(*record, &format!("{}__own", a.name)) != usize::MAX
                && !out.contains(&param)
            {
                out.push(param);
            }
        }
    }
    if asked.contains(&f) {
        return out;
    }
    asked.push(f);
    for (p, g, q) in handed_on(data, f) {
        if !out.contains(&p)
            && (p >= 64 || moved & (1 << p) == 0)
            && captured_through(data, g, asked).contains(&q)
        {
            out.push(p);
        }
    }
    asked.pop();
    out
}

/// The lambdas a call of `f` may answer that capture its parameter `param` with an owner slot: a
/// take-over of what was passed there asks after each (for the store records).
pub(crate) fn capturing_lambdas(data: &Data, f: u32, param: usize) -> Vec<u32> {
    let Some(a) = data.def(f).attributes().get(param) else {
        return Vec::new();
    };
    let own = format!("{}__own", a.name);
    answer_records(data, f, true)
        .into_iter()
        .filter(|r| data.attr(*r, &own) != usize::MAX)
        .filter_map(|r| (0..data.definitions()).find(|&l| data.def(l).closure_record() == r))
        .collect()
}

/// The parameters of `f` its answered closure captures with an owner slot: `f` answers the
/// lambda whose closure record its callee-frame note names (`Deps::callee_frame1`).
fn factory_captures(data: &Data, database: &crate::database::Stores, f: u32) -> Vec<Capture> {
    factory_through(data, database, f, &mut Vec::new())
}

/// [`factory_captures`], with the functions of `asked` being answered already.
fn factory_through(
    data: &Data,
    database: &crate::database::Stores,
    f: u32,
    asked: &mut Vec<u32>,
) -> Vec<Capture> {
    if f as usize >= data.definitions.len() {
        return Vec::new();
    }
    let def = data.def(f);
    let mut out = Vec::new();
    for record in frame_records(data, f) {
        let Some(lambda) =
            (0..data.definitions()).find(|&l| data.def(l).closure_record() == record)
        else {
            continue;
        };
        let kt = data.def(record).known_type();
        if kt == u16::MAX {
            continue;
        }
        for (param, a) in def.attributes().iter().enumerate() {
            if a.hidden || data.attr(record, &a.name) == usize::MAX {
                continue;
            }
            let own_name = format!("{}__own", a.name);
            if data.attr(record, &own_name) == usize::MAX {
                continue;
            }
            // A fn-ref parameter's capture compares by its closure record, `<p>__clos`.
            let clos_name = format!("{}__clos", a.name);
            let fn_ref = matches!(a.typedef.base(), Type::Function(..))
                && data.attr(record, &clos_name) != usize::MAX;
            let (slot, own) = (
                database.position(kt, if fn_ref { &clos_name } else { &a.name }),
                database.position(kt, &own_name),
            );
            if slot != u16::MAX && own != u16::MAX {
                out.push(Capture {
                    lambda,
                    param,
                    slot,
                    own,
                    fn_ref,
                });
            }
        }
    }
    if asked.contains(&f) {
        return out;
    }
    asked.push(f);
    for (param, g, q) in handed_on(data, f) {
        for c in factory_through(data, database, g, asked) {
            if c.param == q
                && !out
                    .iter()
                    .any(|o| o.param == param && o.lambda == c.lambda && o.slot == c.slot)
            {
                out.push(Capture { param, ..c });
            }
        }
    }
    asked.pop();
    out
}

struct Cx<'a> {
    data: &'a Data,
    d_nr: u32,
    ops: &'a Ops,
    owners: &'a [(u16, Vec<Capture>, Hooks)],
}

impl Cx<'_> {
    /// What owner `o`'s store is read as: a fn-ref owner's closure record (loft#2831), or the
    /// record local itself.
    fn store(&self, o: u16) -> Value {
        if self.is_fn_var(o) {
            Value::Call(self.ops.fn_ref_closure, vec![Value::Var(o)])
        } else {
            Value::Var(o)
        }
    }

    fn is_fn_var(&self, v: u16) -> bool {
        let vars = &self.data.body(self.d_nr).variables;
        v < vars.count() && matches!(vars.tp(v).base(), Type::Function(..))
    }

    /// Walk `node`; `held` is the fn-ref locals assigned at a point that dominates it.
    fn visit(&self, node: &mut Value, held: &mut Vec<u16>) {
        self.visit_in(node, held, false);
    }

    fn visit_in(&self, node: &mut Value, held: &mut Vec<u16>, in_loop: bool) {
        match node {
            Value::Span(b) => self.visit_in(&mut b.1, held, in_loop),
            Value::Block(b) => self.visit_list(&mut b.operators, held, in_loop),
            Value::Loop(b) => self.visit_list(&mut b.operators, held, true),
            Value::Insert(ops) => self.visit_list(ops, held, in_loop),
            // A loop BUFFER (a vector literal's store, `bind_lowering`'s loop buffer): minted on
            // the first pass and cleared in place on every later one, so the pass a closure
            // took is cleared under it.  The take-over goes before the test — the point every
            // pass goes through — and the reset to null sends the next pass to the mint arm.
            Value::If(c, t, _) if in_loop && let Some(o) = self.buffer_owner(c, t) => {
                self.mint_takeover(o, held, node);
            }
            Value::If(c, t, e) => {
                self.visit_in(c, held, in_loop);
                let mark = held.len();
                self.visit_in(t, held, in_loop);
                held.truncate(mark);
                self.visit_in(e, held, in_loop);
                held.truncate(mark);
            }
            // A compiler temp a loop re-mints in place (`OpDatabase` reuses the store the slot
            // names): before the mint — the point every path into the next pass, a `continue`
            // included, goes through — a closure that took the last pass's store keeps it, and
            // the temp is reset so the mint makes a fresh one.  A null written into a compiler
            // temp releases nothing (`bind_lowering`'s `null_reset_of_temp`).
            Value::Call(..) if in_loop && let Some(o) = self.mint_owner(node) => {
                self.mint_takeover(o, held, node);
            }
            Value::Call(..) if let Some(o) = self.release_owner(node) => {
                self.release_takeover(o, None, held, node, false);
            }
            Value::Call(_, args) => {
                for a in args {
                    self.visit_in(a, held, in_loop);
                }
            }
            Value::Set(_, v) | Value::Return(v) => self.visit_in(v, held, in_loop),
            _ => {}
        }
    }

    /// The compiler temp a loop buffer's test mints: `if OpRefIsNull(o) { … OpDatabase(o, …) … }`.
    /// Anything else answers `None` — a test of another shape, or a mint arm that does not
    /// mint `o`, is no buffer this pass resets, so the plain walk handles it.
    fn buffer_owner(&self, test: &Value, mint_arm: &Value) -> Option<u16> {
        let Value::Call(op, args) = test.unspan() else {
            return None;
        };
        let [Value::Var(owner)] = args.as_slice() else {
            return None;
        };
        if *op != self.ops.ref_is_null
            || !self
                .data
                .body(self.d_nr)
                .variables
                .is_compiler_generated(*owner)
        {
            return None;
        }
        let owner = *owner;
        let db = self.ops.database;
        mint_arm
            .any_node(&mut |n| {
                matches!(n, Value::Call(f, a) if *f == db
                    && matches!(a.first().map(Value::unspan), Some(Value::Var(x)) if *x == owner))
            })
            .then_some(owner)
    }

    /// The owner a statement mints in place: `OpDatabase(o, …)` of a compiler temp that a
    /// factory's capture may hold, or a loop buffer's test of one (`buffer_owner`).  Anything
    /// else answers `None`: no other statement re-mints a store a closure may have taken.
    fn mint_owner(&self, node: &Value) -> Option<u16> {
        let o = match node.unspan() {
            Value::Call(d, args) if *d == self.ops.database => {
                match args.first().map(Value::unspan) {
                    Some(Value::Var(o))
                        if self
                            .data
                            .body(self.d_nr)
                            .variables
                            .is_compiler_generated(*o) =>
                    {
                        *o
                    }
                    _ => return None,
                }
            }
            Value::If(c, t, _) => self.buffer_owner(c, t)?,
            _ => return None,
        };
        self.owners.iter().any(|(v, _, _)| *v == o).then_some(o)
    }

    /// The owner a statement releases: `OpFreeRef(o)`, or `OpFreeRefIfDistinct(o, w)` (a local
    /// bound from a literal's temp, freed unless the temp still names its store).  Anything
    /// else answers `None`: no other op ends an owner's store.
    fn release_owner(&self, node: &Value) -> Option<u16> {
        let Value::Call(d, args) = node.unspan() else {
            return None;
        };
        let o = match args.as_slice() {
            [a] if *d == self.ops.free_ref => a,
            [a, _] if *d == self.ops.free_ref_if_distinct => a,
            _ => return None,
        };
        let Value::Var(o) = o.unspan() else {
            return None;
        };
        self.owners.iter().any(|(v, _, _)| v == o).then_some(*o)
    }

    /// The owner whose store a statement empties at a loop pass's end: `OpClearVector(vs)` of a
    /// vector local whose store hangs from an owner a closure's capture may hold, where that
    /// owner's hooks are the closure's (`Hooks::Captured`, `Hooks::Element`).  Anything else
    /// answers `None`: a clear of a field or tuple member names no local whose store a pass
    /// re-mints, and an `Owner` plan's hooks run at the clear whoever holds the store.
    fn clear_owner(&self, node: &Value) -> Option<u16> {
        let Value::Call(d, args) = node.unspan() else {
            return None;
        };
        let [v] = args.as_slice() else {
            return None;
        };
        let Value::Var(v) = v.unspan() else {
            return None;
        };
        if self.data.def(*d).name() != "OpClearVector" {
            return None;
        }
        let o = store_owner(&self.data.body(self.d_nr).variables, *v);
        self.owners
            .iter()
            .any(|(x, _, h)| *x == o && matches!(h, Hooks::Captured | Hooks::Element))
            .then_some(o)
    }

    /// Is `node` the drop hook of `o`'s release, `if OpConvBoolFromRef(o) <hook>(o)`?  Any
    /// other statement answers no, and its hook (if it is one) stays where the scope pass put
    /// it — a release with no hook in front of it has nothing to move.
    fn hook_of(&self, node: &Value, owner: u16) -> bool {
        let names_owner = |args: &[Value]| matches!(args, [arg] if matches!(arg.unspan(), Value::Var(x) if *x == owner));
        // A fn-ref owner's hook is the dispatch over its record's cascade (loft#2831).
        if let Value::Call(op, args) = node.unspan()
            && *op == self.ops.drop_fn_ref
        {
            return names_owner(args);
        }
        let Value::If(test, then, _) = node.unspan() else {
            return false;
        };
        matches!(test.unspan(), Value::Call(op, args)
                if *op == self.ops.conv_bool_ref && names_owner(args))
            && matches!(then.unspan(), Value::Call(op, args)
                if self.data.is_drop_function(*op) && names_owner(args))
    }

    /// `@FR-L-CapOwn`, @C180 — wrap the release `node` of owner `o` in its take-over: a holder
    /// whose closure names `o`'s store with an empty owner slot keeps it, and the release is
    /// skipped where one did.  `hook` is `o`'s drop hook from in front of the release, when the
    /// closure's own release runs it, or the captured member's part of it, instead
    /// (`Hooks::Captured`, `Hooks::Except`, `@FR-H-Drop`): it runs with the free, on the run no
    /// holder took the store; where one did, an `Except` owner runs its except cascade.
    ///
    /// With `clear`, `node` is the end of a loop pass's vector over `o`'s store
    /// (`OpClearVector`, `clear_owner`): the store stays `o`'s for the next pass, so where a
    /// holder took it `o` is reset to null and the next pass's mint makes a fresh one.
    fn release_takeover(
        &self,
        o: u16,
        hook: Option<Value>,
        held: &[u16],
        node: &mut Value,
        clear: bool,
    ) {
        let Some((_, caps, plan)) = self.owners.iter().find(|(v, _, _)| *v == o) else {
            return;
        };
        let mut rest = match plan {
            Hooks::Except { skip, depth } if hook.is_some() => {
                self.except_release(o, *skip, *depth, Value::Call(self.ops.null_ref, Vec::new()))
            }
            _ => Value::Null,
        };
        if clear {
            rest = v_block(
                vec![rest, v_set(o, Value::Call(self.ops.null_ref, Vec::new()))],
                Type::Void,
                "taken pass store",
            );
        }
        let mut steps = self.takeovers(o, caps, held, hook.is_some());
        if steps.is_empty() {
            if let Some(hook) = hook {
                let free = std::mem::replace(node, Value::Null);
                *node = v_block(vec![hook, free], Type::Void, "owner release");
            }
            return;
        }
        let free = std::mem::replace(node, Value::Null);
        let release = match hook {
            Some(hook) => v_block(vec![hook, free], Type::Void, "owner release"),
            None => free,
        };
        steps.push(v_if(self.taken(o, caps, held), rest, release));
        let name = if clear {
            "capture takeover clear"
        } else {
            "capture takeover"
        };
        *node = v_block(steps, Type::Void, name);
    }

    /// What a taken `Hooks::Except` owner's end runs: `if o { <T>_OpDropAllExcept(o, skip,
    /// depth, at) }`, every release of its type but the captured member's (`at` the element a
    /// `Hooks::Element` holder captured, else null).  Null where the type has none —
    /// `owners` offers either plan only where it does.
    fn except_release(&self, o: u16, skip: i32, depth: i32, at: Value) -> Value {
        let vars = &self.data.body(self.d_nr).variables;
        let Type::Reference(r, _) = vars.tp(o).base() else {
            return Value::Null;
        };
        let except = self.data.drop_cascade_except_nr(*r);
        if except == u32::MAX {
            return Value::Null;
        }
        v_if(
            Value::Call(self.ops.conv_bool_ref, vec![Value::Var(o)]),
            Value::Call(
                except,
                vec![Value::Var(o), Value::Int(skip), Value::Int(depth), at],
            ),
            Value::Null,
        )
    }

    /// `@FR-L-CapOwn`, @C180 — wrap `node` in the take-over of `o`'s last-pass store: a holder
    /// whose closure names it with an empty owner slot keeps it, and `o` is reset to null so
    /// the mint makes a fresh store.  A null written into a compiler temp releases nothing
    /// (`bind_lowering`'s `null_reset_of_temp`).
    fn mint_takeover(&self, o: u16, held: &[u16], node: &mut Value) {
        let Some((_, caps, _)) = self.owners.iter().find(|(v, _, _)| *v == o) else {
            return;
        };
        let mut steps = self.takeovers(o, caps, held, true);
        if steps.is_empty() {
            return;
        }
        steps.push(v_if(
            self.taken(o, caps, held),
            v_set(o, Value::Call(self.ops.null_ref, Vec::new())),
            Value::Null,
        ));
        steps.push(std::mem::replace(node, Value::Null));
        *node = v_block(steps, Type::Void, "capture takeover mint");
    }

    /// Where a loop re-mints `o` (`mint_owner`), the take-over goes before the FIRST statement
    /// of the list that reads `o` — not at the mint itself.  A store whose elements have a
    /// drop hook is displaced first (`if o { __disp = copy of o }`, its hooks run on the copy
    /// after the rebuild), and a take-over placed after that would hand the closure a store
    /// whose hooks had already run.  `None` where the mint is that first reader (or is not a
    /// direct statement here): the mint arm then wraps the mint.
    fn takeover_before(&self, ops: &[Value]) -> Option<(usize, usize, u16)> {
        for (i, op) in ops.iter().enumerate() {
            let Some(o) = self.mint_owner(op) else {
                continue;
            };
            let j = ops[..i]
                .iter()
                .position(|s| s.any_node(&mut |n| matches!(n, Value::Var(x) if *x == o)))?;
            return Some((j, i, o));
        }
        None
    }

    fn visit_list(&self, ops: &mut [Value], held: &mut Vec<u16>, in_loop: bool) {
        let mark = held.len();
        let early = if in_loop {
            self.takeover_before(ops)
        } else {
            None
        };
        for k in 0..ops.len() {
            match early {
                // The take-over block spans the first reader THROUGH the mint: that whole run is
                // the re-mint of a store a closure may have taken, which the store records read
                // as one step (`store_records::eval`, "capture takeover mint").  The statements
                // it moves leave nulls behind.
                Some((j, i, o)) if k == j => {
                    let mut region = Vec::with_capacity(i - j + 1);
                    for op in &mut ops[j..i] {
                        self.visit_in(op, held, in_loop);
                        region.push(std::mem::replace(op, Value::Null));
                    }
                    region.push(std::mem::replace(&mut ops[i], Value::Null));
                    let mut node = v_block(region, Type::Void, "capture takeover region");
                    self.mint_takeover(o, held, &mut node);
                    ops[j] = node;
                }
                Some((j, i, _)) if k > j && k <= i => {}
                // The release of an owner whose taken store's hooks the closure runs: its drop
                // hook — the nearest statement before it that names the owner — goes inside the
                // take-over, with the free, so a taken store's hooks run once, at the closure's
                // release (`@FR-H-Drop`).
                _ if let Some(o) = self.release_owner(&ops[k])
                    && self
                        .owners
                        .iter()
                        .any(|(v, _, h)| *v == o && *h != Hooks::Owner) =>
                {
                    let names_o =
                        |s: &Value| s.any_node(&mut |n| matches!(n, Value::Var(x) if *x == o));
                    let hook = ops[..k]
                        .iter()
                        .rposition(names_o)
                        .filter(|&h| self.hook_of(&ops[h], o))
                        .map(|h| std::mem::replace(&mut ops[h], Value::Null));
                    // A name reset twice behind its release (`closure_keep::made_over_dead`) is
                    // reset with the free, and keeps naming a closure that a holder took over.
                    let reset =
                        |s: &Value| matches!(s, Value::Set(v, n) if *v == o && **n == Value::Null);
                    let mut resets = (k + 1..ops.len()).filter(|&i| reset(&ops[i]));
                    if let (Some(first), Some(_)) = (resets.next(), resets.next()) {
                        let first = std::mem::replace(&mut ops[first], Value::Null);
                        let free = std::mem::replace(&mut ops[k], Value::Null);
                        ops[k] = v_block(vec![free, first], Type::Void, "release and reset");
                    }
                    self.release_takeover(o, hook, held, &mut ops[k], false);
                }
                // The end of a loop pass's vector over `o`'s store (`OpClearVector(vs)` after
                // `o`'s drop hook, `@FR-H-Drop`'s scope-end clause): the pass's elements are
                // released and emptied, under a closure that captured the vector or one of its
                // elements.  Taken over here like a release, with the hook moved inside it.
                _ if let Some(o) = self.clear_owner(&ops[k]) => {
                    let names_o =
                        |s: &Value| s.any_node(&mut |n| matches!(n, Value::Var(x) if *x == o));
                    let hook = ops[..k]
                        .iter()
                        .rposition(names_o)
                        .filter(|&h| self.hook_of(&ops[h], o))
                        .map(|h| std::mem::replace(&mut ops[h], Value::Null));
                    self.release_takeover(o, hook, held, &mut ops[k], true);
                }
                _ => self.visit_in(&mut ops[k], held, in_loop),
            }
            let op = &ops[k];
            if let Value::Set(h, _) = op.unspan()
                && self.is_fn_var(*h)
                && !held.contains(h)
            {
                held.push(*h);
            }
        }
        held.truncate(mark);
    }

    /// Is the owner slot read by `own` empty?  A record's slots start zeroed (`rec == 0`), not
    /// as the null sentinel, so both count.
    fn empty(&self, own: Value) -> Value {
        v_if(
            Value::Call(self.ops.ref_is_null, vec![own.clone()]),
            Value::Boolean(true),
            v_if(
                Value::Call(self.ops.conv_bool_ref, vec![own]),
                Value::Boolean(false),
                Value::Boolean(true),
            ),
        )
    }

    /// Does a holder's record now own `o`'s store — its owner slot names it?  The release of
    /// `o` is skipped then.  A user's local is never reset here: an assignment to an owning
    /// local releases what it displaces.
    fn taken(&self, o: u16, caps: &[Capture], held: &[u16]) -> Value {
        let ops = self.ops;
        let mut out = Value::Boolean(false);
        for &h in held.iter().rev() {
            for c in caps.iter().rev() {
                let clos = || Value::Call(ops.fn_ref_closure, vec![Value::Var(h)]);
                let own = Value::Call(ops.get_dbref, vec![clos(), Value::Int(i32::from(c.own))]);
                let names = v_if(
                    self.empty(own.clone()),
                    Value::Boolean(false),
                    v_if(
                        Value::Call(ops.distinct, vec![own, self.store(o)]),
                        Value::Boolean(false),
                        Value::Boolean(true),
                    ),
                );
                let this = v_if(
                    Value::Call(
                        ops.eq_int,
                        vec![
                            Value::FnRefDnr(h),
                            Value::Int(i32::try_from(c.lambda).unwrap_or(i32::MAX)),
                        ],
                    ),
                    v_if(
                        Value::Call(ops.ref_is_null, vec![clos()]),
                        Value::Boolean(false),
                        v_if(
                            Value::Call(ops.store_live, vec![clos()]),
                            names,
                            Value::Boolean(false),
                        ),
                    ),
                    Value::Boolean(false),
                );
                out = v_if(this, Value::Boolean(true), out);
            }
        }
        out
    }

    /// For the first holder in `held` and capture that may hold `o` whose record names `o`'s
    /// store with an empty owner slot: move the store to that owner slot.  ONE holder takes it
    /// — the tests form one `if … else if …` chain — so two closures that share the store hand
    /// it one owner, and the rest stay borrows of it: two owner slots naming one store released
    /// it twice.  The owner slot takes the CAPTURE's reference, not `o`'s: the same store, at
    /// the record the closure holds — for a field argument (`mk(o.inner)`) that is the member,
    /// where the slot's cascade walks the captured type's hooks; freeing it frees the whole
    /// store.  For a `Hooks::Element` owner the taker then runs `o`'s except cascade with the
    /// element it captured (`except_release`) — where `hooks` says the owner's hooks run at
    /// this point.  Empty where no holder can hold `o`.
    fn takeovers(&self, o: u16, caps: &[Capture], held: &[u16], hooks: bool) -> Vec<Value> {
        let ops = self.ops;
        let element = hooks
            && self
                .owners
                .iter()
                .any(|(v, _, h)| *v == o && *h == Hooks::Element);
        let and = |a: Value, b: Value| v_if(a, b, Value::Boolean(false));
        let not = |a: Value| v_if(a, Value::Boolean(false), Value::Boolean(true));
        let mut chain = Value::Null;
        let mut any = false;
        for &h in held.iter().rev() {
            for c in caps.iter().rev() {
                let clos = || Value::Call(ops.fn_ref_closure, vec![Value::Var(h)]);
                let slot =
                    |pos: u16| Value::Call(ops.get_dbref, vec![clos(), Value::Int(i32::from(pos))]);
                let mut take = Value::Call(
                    ops.set_dbref,
                    vec![clos(), Value::Int(i32::from(c.own)), slot(c.slot)],
                );
                if element {
                    let except = self.except_release(o, -1, 0, slot(c.slot));
                    take = v_block(vec![take, except], Type::Void, "take element");
                }
                // Each test guards the reads after it: the lambda first (only its record has
                // these slots), the owner and the record live, then the slots.
                let lambda = Value::Call(
                    ops.eq_int,
                    vec![
                        Value::FnRefDnr(h),
                        Value::Int(i32::try_from(c.lambda).unwrap_or(i32::MAX)),
                    ],
                );
                let names_o = not(Value::Call(ops.distinct, vec![slot(c.slot), self.store(o)]));
                let test = and(
                    lambda,
                    and(
                        not(Value::Call(ops.ref_is_null, vec![self.store(o)])),
                        and(
                            not(Value::Call(ops.ref_is_null, vec![clos()])),
                            and(
                                Value::Call(ops.store_live, vec![clos()]),
                                and(names_o, self.empty(slot(c.own))),
                            ),
                        ),
                    ),
                );
                chain = v_if(test, take, chain);
                any = true;
            }
        }
        if any { vec![chain] } else { Vec::new() }
    }
}
