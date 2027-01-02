// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! The program shapes the compiler REFUSES because a callee reshapes a container an argument
//! names an element of — found per definition and reported with the line they were written on.

use super::disturbance::{
    CAPTURE_SLOT_BIT, ContainerAt, Disturbance, DisturbedParams, RemovedParams, ViewCause,
    disturbed_params_map, removed_params_map,
};
use super::places::{
    ParamPlace, call_arg_at, compose_param_at, same_place, value_view_places_depth,
};
use super::view_walk::{ViewWalk, is_place_link};
use crate::data::{Data, DefType, Type, Value};
use crate::fxhash::FxHashMap as HashMap;
use crate::fxhash::FxHashSet as HashSet;
use crate::use_analysis::ANY_FIELD;
use crate::variables::Function;

/// Visit every node of `code`, telling `f` which source LINE is in effect for it.
///
/// A statement's line is not on the statement: a block interleaves `Value::Line(n)` markers
/// with its operators, so the line has to be carried down the walk. `Block`, `Loop` and
/// `Insert` therefore re-read it per operator; every other form inherits its parent's.
pub(super) fn walk_lined(code: &Value, line: u32, f: &mut impl FnMut(&Value, u32)) {
    let node = code.unspan();
    let stmts: Option<&[Value]> = match node {
        Value::Block(b) | Value::Loop(b) => Some(&b.operators),
        Value::Insert(ops) => Some(ops),
        _ => None,
    };
    f(node, line);
    if let Some(stmts) = stmts {
        let mut cur = line;
        for s in stmts {
            if let Value::Line(n) = s.unspan() {
                cur = *n;
            }
            walk_lined(s, cur, f);
        }
    } else {
        node.for_each_child(&mut |c| walk_lined(c, line, f));
    }
}

/// @PLN130 F9 (@FR-B-Ref-Reshape) — does argument `arg` name an ELEMENT inside `place`, the
/// container the callee disturbs?
///
/// Every way an author can write it, because they reach the check in different shapes:
///
/// - **bound earlier** (`t = v[2]; f(t, v)`) — `t` arrives as a plain `Var` and carries `v` in
///   its type deps, which is the borrow relation itself.  For a whole container that is the
///   answer.  For a container in a FIELD the deps name only the variable, so the local's own
///   bindings say which field: one that resolves to another field names nothing the callee
///   moves, and one that does not resolve is taken to name it — refusing is the direction that
///   costs a program a rewrite, where admitting costs it its meaning;
/// - **written into the call** (`f(v[2], v)`) — the parser does not leave that inline. It lifts
///   the projection into a temp first, so the argument is
///   `Insert([Set(t, OpGetVector(v, …)), OpCreateStack(t)])` and the alias is a `Set` INSIDE the
///   argument expression. Reading only the argument's value misses it, which is how
///   `shift(v[2], v)` went unreported while `t = v[2]; shift(t, v)` did not;
/// - **not a variable at all** — a `?`-discharged element is a block whose tail names the temp
///   the block bound, and the NULLABLE element read a format string passes
///   (`OpGetVectorNullable`) is a second spelling of the same projection.  Both are answered by
///   [`names_element_in`] over the WHOLE argument, not its tail.
///
/// The lifted `Set` is looked up by the temp the argument actually passes rather than by
/// searching the expression for any projection of the container: `f(w[v[0].n], v)` mentions
/// `v[0]` but passes an element of `w`, and a search would refuse it.
fn arg_references_element_in(
    arg: &Value,
    place: ParamPlace,
    body: &Value,
    function: &Function,
    data: &Data,
) -> bool {
    arg_references_element_in_at(arg, place, body, function, data, 0)
}

/// How many callees deep [`callee_answers_element_in`] asks before it answers "unknown".
const CALLEE_DEPTH: u8 = 4;

/// [`arg_references_element_in`], `depth` callees below the call the refusal reads.
fn arg_references_element_in_at(
    arg: &Value,
    place: ParamPlace,
    body: &Value,
    function: &Function,
    data: &Data,
    depth: u8,
) -> bool {
    let Value::Var(t) = arg_target(arg, data) else {
        let whole = match arg.unspan() {
            Value::Call(cs, cargs)
                if matches!(data.def(*cs).name(), "OpCreateStack" | "OpVarRef") =>
            {
                cargs.first().unwrap_or(arg)
            }
            _ => arg,
        };
        return names_element_in(whole, place, function, data);
    };
    if *t == place.0 {
        return false;
    }
    // A lifting preamble inside the argument binds the temp it passes.
    let mut lifted = false;
    arg.walk(&mut |n| {
        if let Value::Set(s, rhs) = n
            && *s == *t
            && names_element_in(rhs, place, function, data)
        {
            lifted = true;
        }
    });
    if lifted {
        return true;
    }
    // @FR-B-Ref-Reshape, @FR-B-RefType-Return — a scalar or store-text `RefVar` local (`_plink_N`
    // or `c = &r.cells[0]`) carries empty `depend()`, so trace its `Set` binding(s) in `body`.
    let place_link_temp =
        !function.is_argument(*t) && matches!(function.tp(*t).base(), Type::RefVar(_));
    if !place_link_temp && !function.tp(*t).depend().contains(&place.0) {
        return false;
    }
    if place.1 == ANY_FIELD && !place_link_temp {
        return true;
    }
    let mut sets: Vec<(u16, &Value)> = Vec::new();
    body.walk(&mut |n| {
        if let Value::Set(s, rhs) = n
            && !matches!(rhs.unspan(), Value::Null)
        {
            sets.push((*s, rhs));
        }
    });
    let mut resolved = !place_link_temp;
    let mut names = false;
    let mut queue = vec![*t];
    let mut seen: HashSet<u16> = HashSet::from_iter([*t]);
    while let Some(cur) = queue.pop() {
        for &(s, rhs) in &sets {
            if s != cur {
                continue;
            }
            resolved = true;
            if trace_set_rhs_borrow(
                rhs,
                place,
                function,
                data,
                &mut queue,
                &mut seen,
                &mut names,
                &mut resolved,
                depth,
            ) {
                continue;
            }
            if names_element_in(rhs, place, function, data) {
                names = true;
            } else if !place_link_temp && value_view_places_depth(rhs, data, function).is_empty() {
                resolved = false;
            }
        }
    }
    names || !resolved
}

/// `@FR-P-Cap-View` — does `arg` reach the value of `root` through pattern captures that have a
/// copy (`kept`), and no other way?  A new value for the capture's place, given by this call or
/// before it, comes after that copy, so the argument names nothing the call releases.  A growth
/// or a removal is no new value: the capture still views its place there.
fn names_kept_captures(arg: &Value, root: u16, kept: &HashSet<u16>, function: &Function) -> bool {
    if kept.is_empty() {
        return false;
    }
    let mut bound = HashSet::default();
    let mut read = HashSet::default();
    arg.walk(&mut |n| match n {
        Value::Set(v, _) => {
            bound.insert(*v);
        }
        Value::Var(v) => {
            read.insert(*v);
        }
        _ => {}
    });
    let mut through = false;
    for v in read.difference(&bound) {
        if kept.contains(v) {
            through = true;
        } else if *v == root || function.tp(*v).depend().contains(&root) {
            return false;
        }
    }
    through
}

/// `@FR-B-Ref-Reshape` — handle forwarded variables, plain borrowing calls, and compiler work-ref
/// blocks on a `Set` right-hand side; returns `true` when the binding is fully accounted for.
#[expect(
    clippy::too_many_arguments,
    reason = "threads the worklist and verdicts of arg_references_element_in"
)]
fn trace_set_rhs_borrow(
    rhs: &Value,
    place: ParamPlace,
    function: &Function,
    data: &Data,
    queue: &mut Vec<u16>,
    seen: &mut HashSet<u16>,
    names: &mut bool,
    resolved: &mut bool,
    depth: u8,
) -> bool {
    let forwarded = match rhs.unspan() {
        Value::Var(next) => Some(*next),
        Value::Call(d, cargs) if matches!(data.def(*d).name(), "OpVarRef" | "OpCreateStack") => {
            match cargs.first().map(Value::unspan) {
                Some(Value::Var(next)) => Some(*next),
                _ => None,
            }
        }
        _ => None,
    };
    if let Some(next) = forwarded {
        enqueue_borrowed_var(next, place, function, queue, seen, resolved);
        return true;
    }
    if let Value::Call(d_nr, cargs) = rhs.unspan()
        && (*d_nr as usize) < data.definitions.len()
        && !data.def(*d_nr).returned_ref
        && !data.def(*d_nr).name().starts_with("Op")
    {
        trace_plain_call_borrow(
            *d_nr, cargs, place, function, data, queue, seen, names, resolved, depth,
        );
        return true;
    }
    if let Value::Var(w) = rhs.tail().unspan()
        && function.is_compiler_generated(*w)
        && !function.tp(*w).depend().contains(&place.0)
        && !matches!(function.tp(*w).base(), Type::RefVar(_))
    {
        return true;
    }
    false
}

/// `@FR-B-Ref-Reshape` — queue `next` for `Set`-tracing when its static type can reach `place.0`
/// (either a `RefVar` link or a local carrying `place.0` in `depend()`).  Passing `place.0` itself
/// or exceeding the cycle/depth cap sets `resolved = false` so refusing remains the fallback.
fn enqueue_borrowed_var(
    next: u16,
    place: ParamPlace,
    function: &Function,
    queue: &mut Vec<u16>,
    seen: &mut HashSet<u16>,
    resolved: &mut bool,
) {
    if next == place.0 {
        *resolved = false;
        return;
    }
    if !matches!(function.tp(next).base(), Type::RefVar(_))
        && !function.tp(next).depend().contains(&place.0)
    {
        return;
    }
    if seen.contains(&next) {
        return;
    }
    if seen.len() < 16 {
        seen.insert(next);
        queue.push(next);
    } else {
        *resolved = false;
    }
}

/// `@FR-B-Ref-Reshape` — trace a plain (non-`-> &T`, non-`Op*`) call's borrowed arguments via
/// `Definition::returned().depend()`: a call whose return borrows only parameter `0` (`d.code[0]!`)
/// cannot alias a sibling vector passed at parameter `3` (`d.variables`), while any unresolvable or
/// depth-0 root-record argument sets `resolved = false` so refusing stays conservative.
#[expect(
    clippy::too_many_arguments,
    reason = "threads the worklist and verdicts of arg_references_element_in"
)]
fn trace_plain_call_borrow(
    d_nr: u32,
    cargs: &[Value],
    place: ParamPlace,
    function: &Function,
    data: &Data,
    queue: &mut Vec<u16>,
    seen: &mut HashSet<u16>,
    names: &mut bool,
    resolved: &mut bool,
    depth: u8,
) {
    let cdef = data.def(d_nr);
    let attrs = cdef.attributes();
    for raw in cdef.returned().depend() {
        let crate::data::DepEntry::Attr(dep) = crate::data::DepEntry::decode(raw) else {
            continue;
        };
        if dep == u16::MAX {
            continue;
        }
        let idx = usize::from(dep);
        if attrs.get(idx).is_some_and(|a| a.hidden) {
            continue;
        }
        let Some(carg) = cargs.get(idx) else {
            *resolved = false;
            continue;
        };
        if let Value::Var(next) = arg_target(carg, data) {
            let mut lifted_sets = false;
            carg.walk(&mut |n| {
                if let Value::Set(ls, lrhs) = n
                    && *ls == *next
                {
                    lifted_sets = true;
                    if names_element_in(lrhs, place, function, data) {
                        *names = true;
                    } else {
                        let places = value_view_places_depth(lrhs, data, function);
                        if places.is_empty()
                            || places
                                .iter()
                                .any(|(p, elems)| p.0 == place.0 && *elems == 0)
                        {
                            *resolved = false;
                        }
                    }
                }
            });
            if !lifted_sets && *next == place.0 {
                // The container itself is handed over: what the call answers is a place in
                // it, which the callee's own returns name (`@FR-B-Disturb`: a growth of one
                // field leaves an element of another where it was).
                match callee_answers_element_in(d_nr, dep, place.1, data, depth) {
                    Some(true) => *names = true,
                    Some(false) => {}
                    None => *resolved = false,
                }
            } else if !lifted_sets {
                enqueue_borrowed_var(*next, place, function, queue, seen, resolved);
            }
        } else if names_element_in(carg, place, function, data) {
            *names = true;
        } else {
            let places = value_view_places_depth(carg, data, function);
            if places.is_empty()
                || places
                    .iter()
                    .any(|(p, elems)| p.0 == place.0 && *elems == 0)
            {
                *resolved = false;
            }
        }
    }
}

/// Does callee `d_nr`, handed a container whole at parameter `param`, answer an element of the
/// container's field `field` on some return — `Some(true)`; on none — `Some(false)`; or can its
/// returns not be read — `None`?  Each value it returns is asked as an argument is
/// ([`arg_references_element_in_at`]) against the parameter's own place in the callee, so an
/// answer the callee cannot place stays "names", and a call in it is asked one callee deeper.
pub(super) fn callee_answers_element_in(
    d_nr: u32,
    param: u16,
    field: u32,
    data: &Data,
    depth: u8,
) -> Option<bool> {
    if depth >= CALLEE_DEPTH || field == ANY_FIELD {
        return None;
    }
    let cdef = data.def(d_nr);
    let cdef_body = data.body(d_nr);
    let function = &cdef_body.variables;
    if cdef.def_type != DefType::Function
        || matches!(cdef_body.code, Value::Null)
        || !function.is_argument(param)
        || cdef
            .attributes()
            .get(usize::from(param))
            .map(|a| a.name.as_str())
            != Some(function.name(param))
    {
        return None;
    }
    let mut answers: Vec<&Value> = Vec::new();
    let mut tail = cdef_body.code.unspan();
    loop {
        match tail {
            Value::Block(bl) => match bl.operators.last() {
                Some(last) => tail = last.unspan(),
                None => break,
            },
            Value::Insert(ops) => match ops.last() {
                Some(last) => tail = last.unspan(),
                None => break,
            },
            _ => break,
        }
    }
    match tail {
        Value::Return(v) => answers.push(v),
        _ => answers.push(tail),
    }
    cdef_body.code.walk(&mut |n| {
        if let Value::Return(v) = n {
            answers.push(v);
        }
    });
    let place = (param, field);
    for a in answers {
        if matches!(a.unspan(), Value::Null) {
            continue;
        }
        // A call answered as it is: what it answers is traced as a bound call's is, one
        // callee deeper; one it cannot follow names.
        if let Value::Call(cd, cargs) = arg_target(a, data).unspan() {
            let followed = (*cd as usize) < data.definitions.len()
                && !data.def(*cd).returned_ref
                && !data.def(*cd).name().starts_with("Op");
            let mut queue: Vec<u16> = Vec::new();
            let mut seen: HashSet<u16> = HashSet::default();
            let (mut names, mut resolved) = (false, true);
            if followed {
                trace_plain_call_borrow(
                    *cd,
                    cargs,
                    place,
                    function,
                    data,
                    &mut queue,
                    &mut seen,
                    &mut names,
                    &mut resolved,
                    depth + 1,
                );
            }
            if !followed || names || !resolved || !queue.is_empty() {
                return Some(true);
            }
        } else if arg_references_element_in_at(a, place, &cdef_body.code, function, data, depth + 1)
        {
            return Some(true);
        }
    }
    Some(false)
}

/// Does `value` name an ELEMENT inside `place` — a read that crossed an element of the
/// container there, rather than the container's own slot (`&cv.data`, which a growth repoints
/// and the reader re-reads, `(B-Ref-Alias)`'s in-versus-to)?
///
/// Through [`value_view_places_depth`], the one home for "which places does this value view", so a
/// `?`-discharged or a nullable element read is the projection it is.  A value that names no
/// place answers no: a scalar, a fresh record and a call's result alias nothing the callee
/// can move.
/// Does argument `arg` name exactly the record a whole write into `place` lands in — every
/// place it views is `place` itself, at the depth the record sits (`at`), and none is inside
/// it?  `(B-Disturb)`: the overwritten place does not end, the places inside it do.
fn names_only_the_record(
    arg: &Value,
    place: ParamPlace,
    at: ContainerAt,
    function: &Function,
    data: &Data,
) -> bool {
    let views = value_view_places_depth(arg_target(arg, data), data, function);
    place.1 != ANY_FIELD
        && !views.is_empty()
        && views.iter().all(|(p, d)| *p == place && *d == at.depth)
}

fn names_element_in(value: &Value, place: ParamPlace, function: &Function, data: &Data) -> bool {
    if matches!(
        crate::use_analysis::view_source_place_indexed(data, value),
        Some((_, false))
    ) {
        return false;
    }
    value_view_places_depth(value, data, function)
        .iter()
        .any(|(p, _)| same_place(*p, place))
}

/// The value an argument ultimately passes: the tail of any lifting preamble, with the
/// `OpCreateStack` or `OpVarRef` wrapper a `&` parameter adds peeled off.
///
/// Deliberately NOT folded into [`peel_stack_ref`]: that one answers which variable a `&`
/// CONTAINER argument names, where no lift is involved, and widening it would quietly change
/// what @PLN130 F8's `established_stores` treats as a reassignment.
/// @C189 (`@FR-B-Disturb`) — the root and the number of element reads of the place an
/// argument names, where the argument reads that place itself: `f(c.teams[1].parts[1], c)` is
/// `c`, two.  The temp a lifting preamble binds is read through its `Set`; a variable bound
/// earlier is `None`, so nothing is spared on it.
/// Does `arg` name an element of a keyed collection (a `hash`, an `index`, a `sorted`) — its
/// element read, below any field steps, a lookup by key (`OpGetRecord`)?  The cure a refusal
/// offers for such an element is its key.  Any other shape answers no, which keeps the
/// position cure: the answer chooses words, never whether the call is refused.
fn names_a_keyed_element(arg: &Value, data: &Data) -> bool {
    let read = |v: &Value| {
        let mut n = v.tail().unspan();
        loop {
            match n {
                Value::Call(d, a) if data.def(*d).name() == "OpGetField" && !a.is_empty() => {
                    n = a[0].tail().unspan();
                }
                Value::Call(d, _) => return data.def(*d).name() == "OpGetRecord",
                _ => return false,
            }
        }
    };
    let Value::Var(t) = arg_target(arg, data) else {
        return read(arg);
    };
    let mut found = false;
    arg.walk(&mut |n| {
        if let Value::Set(s, rhs) = n
            && *s == *t
        {
            found = read(rhs);
        }
    });
    found
}

fn arg_element_depth(arg: &Value, data: &Data) -> Option<(u16, u8)> {
    let read = |v: &Value| {
        crate::use_analysis::projection_place_depth(data, v).map(|((root, _), d)| (root, d))
    };
    let Value::Var(t) = arg_target(arg, data) else {
        return read(arg.tail());
    };
    let mut found = None;
    arg.walk(&mut |n| {
        if let Value::Set(s, rhs) = n
            && *s == *t
        {
            found = read(rhs);
        }
    });
    found
}

pub(super) fn arg_target<'a>(arg: &'a Value, data: &Data) -> &'a Value {
    let mut inner = arg.tail().unspan();
    if let Value::Call(gf, gargs) = inner
        && data.def(*gf).name() == "OpGetField"
        && matches!(gargs.get(1).map(Value::unspan), Some(Value::Int(0)))
        && let Some(first) = gargs.first()
    {
        let cand = first.tail().unspan();
        if matches!(cand, Value::Call(cs, _) if matches!(data.def(*cs).name(), "OpCreateStack" | "OpVarRef"))
        {
            inner = cand;
        }
    }
    if let Value::Call(cs, cargs) = inner
        && matches!(data.def(*cs).name(), "OpCreateStack" | "OpVarRef")
        && let Some(first) = cargs.first()
    {
        return first.tail().unspan();
    }
    inner
}

/// @PLN130 F9 — one program shape the compiler REFUSES, ready to be reported.
///
/// Carries a position rather than being emitted here, because the analysis runs over `Data`
/// (where every callee's body is available) while the diagnostics collector lives on the
/// parser's lexer.
pub struct ReshapeRefusal {
    pub file: String,
    pub line: u32,
    pub message: String,
}

/// @PLN130 F9 — the shapes where a
/// container is reshaped while a reference into it is still live, which loft REFUSES.
///
/// **B-Ref-Alias is unconditional** — a `&` binding is a live link to the source, so every
/// write through it reaches the source. There is exactly one program shape where it cannot:
/// `remove` renumbers the positions inside a container's store, and a reference is pinned to
/// one, so a write through it lands on the wrong element or on a vacated slot and is lost.
/// Rather than carry runtime machinery to re-point the link, that shape is rejected before it
/// runs (maker, 2026-08-05). It is the rustc bargain in loft's spelling: where rustc refuses
/// the mutation while a borrow is live, loft refuses the removal.
///
/// Two producers, because a reference into a container reaches a removal two ways:
///
/// 1. a **`&` LINK in this frame** (`c = &v[0]`) that is live across a removal from `v` — the
///    removal being either this frame's own or one a callee does through a `&` parameter;
/// 2. a **CALL that is handed both a container and a reference into it** (`shift(v[2], v)`),
///    where the callee removes from the container parameter. Checked at the CALL SITE, which is
///    the only place the two arguments are known to name the same store: inside the callee they
///    are two unrelated parameters, and refusing there would reject sound programs.
///
/// **Liveness is the condition, not existence** — the rustc rule, and the same walk F2 uses.
/// `c = &v[0]; c.n = 1; v.remove(0);` keeps compiling: the link is dead before the removal, so
/// there is no conflict and the write lands.
///
/// Producer 2 does **not** ask whether the argument was spelled `&`, and that is measured, not
/// an oversight: a plain struct parameter aliases the caller's element exactly as a `&` one
/// does (`fn w(t: Box) { t.n = 99 }` called as `w(v[2])` writes 99 into `v` — and loft's own
/// `warn_redundant_amp` advice tells authors so). Refusing only the `&` spelling would mean an
/// author who takes that advice and drops the `&` trades a compile error for a silent lost
/// write. Producer 1 is `&`-only for the opposite and equally measured reason: a PLAIN local
/// bind does not alias across a reshape, because @PLN130 F2 materialises it and says so.
///
/// Known lower bound, in the safe direction (the refusal simply does not fire): a callee
/// reached only through a runtime fn-ref has no static call edge, so [`removed_params_map`]'s
/// closure cannot follow it. Declaration order does NOT matter — the check runs once the whole
/// world is parsed, so a callee written below its caller is answered the same way.
///
/// Every definition is checked, the stdlib's included. Filtering by `source` was tried and is
/// wrong: `Parser::parse_str` — the whole Rust test harness — never leaves `STD_SOURCE`, so the
/// filter silently made the check a no-op there while it still fired on a file. A pass over
/// definitions that cannot possibly trip it is the cheaper mistake.
///
/// @C79 — ownership stays internal: a reshape under a live `&` is refused, never silently copied.
#[must_use]
pub fn reshape_refusals(data: &Data, database: &crate::database::Stores) -> Vec<ReshapeRefusal> {
    let _param_writes = crate::parser::param_writes_summary_lazy(data);
    let _written_params = crate::use_analysis::written_params_summary_lazy(data);
    // `data` is shared for the whole pass, so no body changes in it: the callee facts every
    // definition's walks ask are kept across them.
    let _span = crate::use_analysis::ownership_memo_scope(data);
    let removed = removed_params_map(data);
    // @FR-B-Ref-Reshape — *"The disturbance may be in this frame or in anything the frame
    // CALLS"*, and `(B-Disturb)` states the same for all four events: *"an event disturbs
    // WHEREVER IT HAPPENS — in this frame, or in anything the frame CALLS, at any depth."*
    //
    // `removed` carries only a REMOVAL, and only one spelled against the `&` parameter itself
    // (`removed_ref_params` keys on `OpRemoveVector`/`OpRemove` over a bare `Var` typed
    // `RefVar`).  `disturbed` carries the rest of that reach — a callee's GROWTH, and a removal
    // from a FIELD of a parameter — so the refusal answers the question the MATERIALISE walk
    // answers.  The case the rule states in as many words has every part spelled `&`, with the
    // callee disturbing the very parameter it was handed: `fn vgrow(v: &vector<H>, n) { v +=
    // [mk(n)] }` under a live `e = &v[0]`, which without both halves compiles and releases one
    // resource TWICE on both backends.
    //
    // Built here rather than per definition because the question is asked once per CALL and a
    // callee body would otherwise be re-walked once per call to it — the same reason
    // `removed_params_map` is built here, and the same construction the scope pass uses.
    //
    // Gated on the SAME `callee_disturb_enabled` switch as the scope pass, deliberately: the
    // switch names the callee half of `(B-Disturb)`, and that half is ONE rule's reach with two
    // consumers, not two behaviours that happen to share a cause.  The consequence is worth
    // stating, because it costs something: `LOFT_NO_CALLEE_DISTURB=1` withholds the callee half
    // from BOTH consumers at once, so it is not an A/B for the materialise alone.  That is the
    // honest meaning of the flag rather than a limitation of it — and the two halves stay
    // distinguishable at the symptom, since a refusal is loud where a materialise is quiet.
    let disturbed =
        crate::keys::callee_disturb_enabled().then(|| disturbed_params_map(data, Some(database)));
    let disturbed = disturbed.as_ref();
    let mut out: Vec<ReshapeRefusal> = Vec::new();
    // `@C184` — two `&` arguments, one place inside the other, to a callee that writes the
    // outer whole.
    let written = super::nested_ref_args::whole_written_ref_params(data);
    for d_nr in 0..data.definitions() {
        crate::data::checkpoint_def("parse/reshape-refusals", data, d_nr);
        out.extend(def_reshape_refusals(
            data, d_nr, &removed, disturbed, database,
        ));
        out.extend(super::nested_ref_args::nested_ref_arg_refusals(
            data, d_nr, &written,
        ));
        // A closure kept from a loop is often a second one for its name as well: one refusal, and
        // the first says what to write.
        let kept = super::kept_closure::kept_closure_refusals(data, d_nr);
        if kept.is_empty() {
            out.extend(super::kept_closure::rebound_closure_refusals(data, d_nr));
        }
        out.extend(kept);
        out.extend(super::kept_closure::chain_refusals(data, d_nr));
        out.extend(super::outlived_closures::refusals(data, d_nr));
        out.extend(super::loop_captures::refusals(
            data, d_nr, database, disturbed,
        ));
        out.extend(super::capture_home::refusals(data, d_nr));
        out.extend(super::acting_links::refusals(data, d_nr, disturbed));
    }
    out
}

/// `@FR-B-Ref-Reshape` — *"LIVENESS is the condition, not existence"*, and the disturbance may
/// be in anything the frame calls: is the callee's element parameter `param` already dead where
/// the callee disturbs `place`, the container the caller's argument for it lives in?
///
/// The callee's body is walked as its own frame with `param` open as a view into `place`, the
/// walk the in-frame link is judged by.  Dead only when that walk saw the disturbance reach
/// `param`, never used it after, and condemned no view the plain walk does not — a view the
/// body takes THROUGH `param` (`f = e`) carries the alias on.  Anything the walk cannot see
/// keeps the refusal.
pub(super) fn param_dead_at_disturbance(
    data: &Data,
    callee: u32,
    place: ParamPlace,
    param: u16,
    removed: &RemovedParams,
    disturbed: Option<&DisturbedParams>,
    database: &crate::database::Stores,
) -> bool {
    // A disturbance of a place that cannot hold the element `param` names ends no reference to
    // it (`place_holds`), whatever the callee does with `param` after it.  Asked first, so a
    // callee placed from its header (whose `dead_at` fact names the places that can hold the
    // element only) and a callee walked here answer alike.
    let attrs = &data.def(callee).attributes;
    if place.0 & CAPTURE_SLOT_BIT == 0
        && let (Some(holder), Some(elem)) = (
            attrs.get(usize::from(place.0)),
            attrs.get(usize::from(param)),
        )
        && !place_holds(data, database, &holder.typedef, place.1, &elem.typedef)
    {
        return true;
    }
    // @PLN249 B10 — a callee placed from its header answers as its header carries it.
    if let Some(fact) = super::placed_fact(data, callee, super::FACT_DEAD_AT) {
        let want = format!("{},{}:{param}", place.0, place.1);
        return fact.is_some_and(|f| f.split(' ').any(|t| t == want));
    }
    // Asked at every call a walk meets, and a walk runs nested in another: inside a span the
    // answer is kept (`use_analysis::SpanMemo`), as no body changes there.
    let key: crate::use_analysis::DeadKey = (
        callee,
        place,
        param,
        std::ptr::from_ref(removed) as usize,
        disturbed.map_or(0, |d| std::ptr::from_ref(d) as usize),
        std::ptr::from_ref(database) as usize,
    );
    if let Some(dead) = crate::use_analysis::span_dead(data, &key) {
        return dead;
    }
    let dead = dead_params(
        data,
        callee,
        place,
        &[param],
        removed,
        disturbed,
        database,
        &mut PlainWalks::default(),
    )
    .contains(&param);
    crate::use_analysis::span_put_dead(data, key, dead);
    dead
}

/// The unseeded walks [`dead_params`] compares a seeded one against: one of the body and one
/// of its closure's capture view, each the same for every place of one callee.
type PlainWalks = [Option<HashMap<u16, Disturbance>>; 2];

/// Can a parameter of type `ptype` name an element of a container?  What the call check
/// asks of a parameter before it asks [`param_dead_at_disturbance`]: a record or
/// struct-enum (`τ?` peeled), or a `&` to a scalar or a text, which links the element itself.
fn may_name_element(ptype: &Type) -> bool {
    match ptype.base() {
        Type::RefVar(inner) => {
            matches!(inner.base(), Type::Text(_))
                || crate::data::is_scalar(inner)
                || inner.heap_def_nr().is_some()
        }
        tp => tp.heap_def_nr().is_some(),
    }
}

/// Of `params`, those [`param_dead_at_disturbance`] answers yes for at `place` in `callee`:
/// the walk without seeds is taken once for all of them, and kept in `plains` for the
/// callee's other places.
#[expect(clippy::too_many_arguments, reason = "the walk's inputs, and its memo")]
fn dead_params(
    data: &Data,
    callee: u32,
    place: ParamPlace,
    params: &[u16],
    removed: &RemovedParams,
    disturbed: Option<&DisturbedParams>,
    database: &crate::database::Stores,
    plains: &mut PlainWalks,
) -> Vec<u16> {
    let cdef = data.def(callee);
    let cdef_body = data.body(callee);
    if matches!(cdef_body.code, Value::Null) || params.is_empty() {
        return Vec::new();
    }
    // @C187 — a place a closure CAPTURED is a variable of the rewritten body
    // (`capture_view`), so the walk is seeded on that body as it is on a parameter's.
    let captured = if place.0 & CAPTURE_SLOT_BIT == 0 {
        None
    } else {
        let Some(view) = super::disturbance::capture_view(data, callee) else {
            return Vec::new();
        };
        let Some(cv) = view
            .slot_of_var
            .iter()
            .find(|(_, s)| **s == place.0)
            .map(|(v, _)| *v)
        else {
            return Vec::new();
        };
        Some((view, cv))
    };
    let (code, vars, place) = match &captured {
        Some((view, cv)) => (&view.code, &view.vars, (*cv, place.1)),
        None => (&cdef_body.code, &cdef_body.variables, place),
    };
    let walk = |seeds: &[(u16, u16, u32)]| {
        ViewWalk::run_seeded(
            code,
            vars,
            data,
            Some(removed),
            disturbed,
            Some(database),
            cdef.position.line,
            seeds,
            None,
            false,
        )
    };
    let plain = plains[usize::from(captured.is_some())].get_or_insert_with(|| walk(&[]).0);
    params
        .iter()
        .copied()
        .filter(|&param| {
            let (seeded, reached, _, _) = walk(&[(param, place.0, place.1)]);
            reached.contains(&param)
                && !seeded.contains_key(&param)
                && seeded.keys().all(|v| plain.contains_key(v))
        })
        .collect()
}

/// `@FR-B-Ref-Reshape` — disturbing a container ends the `&` references INTO it: can the
/// place `(slot, inner)` of a parameter typed `holder` hold an element a parameter typed
/// `param` names?  The place is the field at byte offset `inner` inside the holder's record,
/// or the whole holder at `ANY_FIELD`; the holder's field with the largest position at or
/// below the offset holds every field nested at it (`use_analysis::projection_container_place`
/// sums their offsets), so its type bounds what the place holds.  A disturbance of a place
/// that cannot hold the element ends no reference to it, so the question is never asked of
/// one.  Anything this cannot read — a parameter naming no record, a struct-enum holder whose
/// variants share offsets, an unplaced field — answers yes.
pub(super) fn place_holds(
    data: &Data,
    database: &crate::database::Stores,
    holder: &Type,
    inner: u32,
    param: &Type,
) -> bool {
    let rec = param.base().heap_def_nr().or_else(|| match param.base() {
        Type::RefVar(inner) => inner.heap_def_nr(),
        _ => None,
    });
    let Some(rec) = rec else {
        return true;
    };
    let mut seen = std::collections::HashSet::default();
    let record = match holder.base() {
        Type::Reference(d, _) => Some(*d),
        Type::RefVar(t) => match t.base() {
            Type::Reference(d, _) => Some(*d),
            _ => None,
        },
        _ => None,
    };
    let key = record
        .filter(|_| inner != ANY_FIELD)
        .map(|d| (d, inner, rec));
    if let Some(held) = key.and_then(|k| crate::use_analysis::span_holds(data, k)) {
        return held;
    }
    let field = record
        .filter(|_| inner != ANY_FIELD)
        .filter(|&d| {
            matches!(data.def(d).def_type, DefType::Struct)
                && usize::from(data.def(d).known_type) < database.types.len()
        })
        .and_then(|d| {
            let def = data.def(d);
            def.attributes
                .iter()
                .filter_map(|a| {
                    let pos = database.position(def.known_type, &a.name);
                    (pos != u16::MAX && u32::from(pos) <= inner).then_some((pos, &a.typedef))
                })
                .max_by_key(|(pos, _)| *pos)
                .map(|(_, t)| t)
        });
    let held = crate::typedef::type_reaches(data, field.unwrap_or(holder), rec, &mut seen);
    if let Some(k) = key {
        crate::use_analysis::span_put_holds(data, k, held);
    }
    held
}

/// @PLN249 B10 — [`param_dead_at_disturbance`]'s answers for every loft function, which a
/// caller asks of a callee placed from its header: each place the function disturbs or
/// removes from (`slot,inner`) with each parameter already dead there, as `slot,inner:param`.
pub(super) fn dead_at_facts(
    data: &Data,
    database: &crate::database::Stores,
) -> std::collections::HashMap<u32, String> {
    // `data` is shared for the whole computation, so no body changes in it: the facts each
    // walk asks of a callee, and of a place's type, are kept across the walks.
    let _span = crate::use_analysis::ownership_memo_scope(data);
    let removed = removed_params_map(data);
    let disturbed =
        crate::keys::callee_disturb_enabled().then(|| disturbed_params_map(data, Some(database)));
    let mut out = std::collections::HashMap::new();
    // `LOFT_TRACE_SCOPE_SLOW=<ms>` (PERFORMANCE.md § What makes a slow compile a bug): each
    // function whose answers took that long, with the walks they took.
    let slow: Option<u128> = std::env::var("LOFT_TRACE_SCOPE_SLOW")
        .ok()
        .map(|v| v.parse().unwrap_or(1000));
    for d in 0..data.definitions() {
        if !data.has_loft_body(d) {
            continue;
        }
        let began = std::time::Instant::now();
        let mut walks = 0;
        let mut places: Vec<ParamPlace> = disturbed
            .as_ref()
            .and_then(|m| m.get(&d))
            .map(|m| m.keys().copied().collect())
            .unwrap_or_default();
        if let Some(params) = removed.get(&d) {
            places.extend(params.iter().map(|k| (*k, ANY_FIELD)));
        }
        places.sort_unstable();
        places.dedup();
        // Only the parameters the call check asks about: one that can name an element, and
        // not the place's own.
        let asked: Vec<u16> = data
            .def(d)
            .attributes
            .iter()
            .enumerate()
            .filter(|(_, a)| may_name_element(&a.typedef))
            .filter_map(|(j, _)| u16::try_from(j).ok())
            .collect();
        let mut dead = Vec::new();
        let mut plains = PlainWalks::default();
        let attrs = &data.def(d).attributes;
        for &place in &places {
            // An argument naming an element inside the place has a type the place can hold: a
            // parameter whose record the place's field holds no value of is never asked
            // (`place_holds`).
            let holder = (place.0 & CAPTURE_SLOT_BIT == 0)
                .then(|| attrs.get(usize::from(place.0)).map(|a| &a.typedef))
                .flatten();
            let params: Vec<u16> = asked
                .iter()
                .copied()
                .filter(|&j| j != place.0)
                .filter(|&j| {
                    holder.is_none_or(|h| {
                        place_holds(data, database, h, place.1, &attrs[usize::from(j)].typedef)
                    })
                })
                .collect();
            walks += params.len();
            let found = dead_params(
                data,
                d,
                place,
                &params,
                &removed,
                disturbed.as_ref(),
                database,
                &mut plains,
            );
            dead.extend(found.iter().map(|j| format!("{},{}:{j}", place.0, place.1)));
        }
        if let Some(at_least) = slow {
            let ms = began.elapsed().as_millis();
            if ms >= at_least {
                eprintln!(
                    "dead_at: {ms} ms {} places={} walks={walks} dead={}",
                    data.def(d).name(),
                    places.len(),
                    dead.len()
                );
            }
        }
        if !dead.is_empty() {
            out.insert(d, dead.join(" "));
        }
    }
    out
}

/// Can a parameter of type `ptype`, handed `arg`, NAME an element — the only kind of parameter
/// a callee's growth or removal pins to a position?  A plain scalar or a text copies, so there
/// is nothing pinned.  A scalar `&` parameter links to the element itself (@FR-B-Ref-Lvalue),
/// and a `&text` parameter handed a text field or element links that place too (@PLN167 C3):
/// the argument is then the place op itself, never the `OpCreateStack` of a text variable,
/// which names no element.  A collection parameter names its container, not an element: the
/// call-site refusal does not judge it, and nothing asks whether the callee is done with it.
pub(super) fn param_names_an_element(data: &Data, ptype: &Type, arg: &Value) -> bool {
    let text_place_link = matches!(ptype.base(),
            Type::RefVar(inner) if matches!(inner.base(), Type::Text(_)))
        && data.is_store_text_arg(arg);
    let scalar_link = text_place_link
        || matches!(ptype.base(), Type::RefVar(inner) if crate::data::is_scalar(inner));
    let ptp = match ptype.base() {
        Type::RefVar(inner) => inner.as_ref(),
        _ => ptype,
    };
    // `@FR-N-Shape` — `heap_def_nr`, which peels `τ?`: a nullable record or struct-enum
    // parameter aliases its element exactly as the dense one does.
    ptp.heap_def_nr().is_some() || scalar_link
}

/// @C187 — can a callee end a place inside a value of this type?  Only by growing or removing
/// from a collection, or by releasing or overwriting a record or struct-enum held in a field
/// (`(B-Disturb)`'s events): a value that reaches neither — a scalar, a text, a record of
/// those — has no place inside it a callee could end, whatever the callee does.
pub(super) fn may_be_disturbed(data: &Data, tp: &Type, seen: &mut HashSet<u32>) -> bool {
    let fields_may = |d: u32, seen: &mut HashSet<u32>| -> bool {
        if !seen.insert(d) {
            return false;
        }
        let owned = |t: &Type| {
            crate::data::is_collection(t)
                || matches!(
                    Type::peel_link(t).base(),
                    Type::Reference(..) | Type::Enum(_, true, _)
                )
        };
        data.def(d).attributes.iter().any(|a| owned(&a.typedef))
            || data
                .children_of(d)
                .filter(|&c| data.def_type(c) == DefType::EnumValue)
                .any(|c| data.def(c).attributes.iter().any(|a| owned(&a.typedef)))
    };
    if crate::data::is_collection(tp) {
        return true;
    }
    match Type::peel_link(tp).base() {
        Type::Reference(d, _) | Type::Enum(d, true, _) => fields_may(*d, seen),
        _ => false,
    }
}

/// @C193, @PLN236 C13 step 2 — a call refused because a callee GROWS the container one argument
/// names while another argument names an element of it: the call node, the element
/// argument's position and the container's.  `by_index` hands such a call the callee's
/// by-index form where the callee grows or removes from the container (`grown`, `reshaped`).
pub(super) struct GrowthHazard {
    pub call: *const Value,
    /// The definition the call reaches: its own callee, or the one function a function
    /// value it calls through is known to hold (@C187).
    pub callee: u32,
    pub elem: usize,
    pub container: usize,
    pub grown: bool,
    /// @PLN236 C13 step 5 — the callee removes from the container (`ViewCause::Reshaped`).
    pub reshaped: bool,
}

pub(super) fn def_reshape_refusals(
    data: &Data,
    d_nr: u32,
    removed: &RemovedParams,
    disturbed: Option<&DisturbedParams>,
    database: &crate::database::Stores,
) -> Vec<ReshapeRefusal> {
    def_reshape_hazards(data, d_nr, removed, disturbed, database, None)
}

/// Does `n` read `v` anywhere but as the record an `OpHashRemove` (`remove`) takes out?
fn read_beside_removal(n: &Value, v: u16, remove: u32) -> bool {
    match n {
        Value::Var(x) | Value::CallRef(x, _) | Value::TupleGet(x, _) | Value::FnRef(_, x, _)
            if *x == v =>
        {
            return true;
        }
        Value::Call(d, args)
            if *d == remove
                && matches!(args.get(1).map(Value::unspan), Some(Value::Var(x)) if *x == v) =>
        {
            return args
                .iter()
                .enumerate()
                .any(|(i, a)| i != 1 && read_beside_removal(a, v, remove));
        }
        _ => {}
    }
    let mut found = false;
    n.for_each_child(&mut |c| found = found || read_beside_removal(c, v, remove));
    found
}

/// [`def_reshape_refusals`], and each call it refuses for an argument inside another one the
/// callee disturbs, into `hazards`.
#[expect(clippy::too_many_lines, reason = "inherited")]
pub(super) fn def_reshape_hazards(
    data: &Data,
    d_nr: u32,
    removed: &RemovedParams,
    disturbed: Option<&DisturbedParams>,
    database: &crate::database::Stores,
    mut hazards: Option<&mut Vec<GrowthHazard>>,
) -> Vec<ReshapeRefusal> {
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    if !matches!(def.def_type, DefType::Function) || matches!(def_body.code, Value::Null) {
        return Vec::new();
    }
    let function = &def_body.variables;
    let file = def.position.file;
    let mut out: Vec<ReshapeRefusal> = Vec::new();
    // Part (1)'s reports of a compiler temporary handed to a callee, by their place in `out`,
    // with the line and the callee: part (2) refuses the same call for the argument the author
    // wrote, which a reader can find, so the temporary's report is dropped where it does.
    let mut temp_reports: Vec<(usize, u32, u32)> = Vec::new();
    let mut calls_refused: HashSet<(u32, u32)> = HashSet::default();
    // (1) — a `&` link this frame holds, still live where its container is disturbed. Every
    // cause the walk reports is refused: each one ends the place the reference names, and a
    // reference that cannot reach its source is not what `&` asked for.  That includes the
    // GROWTH (`@FR-B-Disturb`) — `c = &v[0]; v += [x]; c.n` names an element the
    // growth may have moved, which is the same reason the other three are refused.
    //
    // @FR-B-Ref-Reshape — the walk is handed the STORE, because a growth names its container
    // by field NUMBER (`OpNewRecord(b, tp, 1)`) while a view carries a byte OFFSET, and
    // `Stores::field_position` is the only thing that converts between them.  Without it
    // `grown_containers` leaves every field-qualified growth UNCOLLECTED, so
    // `c = &b.v[0]; b.v += [x]` goes unrefused while the same growth of a plain LOCAL is
    // refused, and a removal from the same field is: the rule's answer would depend on where
    // the container is stored.  The materialise walk has the store on every path, which is why
    // that side copies the link (and tells the author) wherever this side would say nothing.
    // The callee's half (`disturbed`) is handed to the REFUSAL as well as the materialise.  It
    // needs no `&` case of its own: `shake_places_keyed` spares a view only when the keyed
    // filter proves a different record or when `names_container_itself` says the binding names
    // the CONTAINER rather than a place inside it — never because it is spelled `&`.  So a link
    // INTO a disturbed container is shaken here whatever it is spelled, and this walk's answer
    // is what the refusal consumes.  A link TO one (`d = &cv.data`) stays spared, which keeps
    // `157-view-header`'s `grown_between` reading 11 — `(B-Ref-Alias)`'s in-versus-to
    // distinction, closed as D-bind-46.
    let walk = |copy_rule| {
        ViewWalk::run_seeded(
            &def_body.code,
            function,
            data,
            Some(removed),
            disturbed,
            Some(database),
            def.position.line,
            &[],
            copy_rule,
            true,
        )
        .0
    };
    let mut views: Vec<(u16, Disturbance)> = walk(None).into_iter().collect();
    // `@FR-H-View-Drop`, `@FR-B-Copy` — a plain bind of a droppable that is written through, or
    // whose place is written while it is used, would be COPIED there as the materialise copies
    // any other type, and that copy is the one this refusal exists to stop.  So the walk runs a
    // second time with the copy rule's set, in a function that holds a droppable at all, for
    // the views the disturbances above did not already end: a view both reach keeps the
    // disturbance's message, which names the act on the container.
    if (0..function.count()).any(|v| data.type_owns_droppable_anywhere(function.tp(v)))
        && let Some(set) = super::view_walk::copy_rule_locals(&def_body.code, function, data)
    {
        let seen: HashSet<u16> = views.iter().map(|(v, _)| *v).collect();
        views.extend(walk(Some(set)).into_iter().filter(|(v, d)| {
            !seen.contains(v) && matches!(d.cause, ViewCause::Written | ViewCause::WrittenThrough)
        }));
    }
    views.sort_by_key(|(v, d)| (d.line, *v));
    for (view, d) in views {
        // @FR-H-View-Drop — two populations, one walk.  An `&` link asked for a reference and
        // must get one or the program is refused.  A PLAIN view of a member that owns a
        // droppable is refused for a different reason, and one the author cannot escape by
        // dropping the `&`: `(B-View)` would hand it a COPY, and a copy of a droppable is a
        // second structure holding one resource, which `@FR-H-Lease` does not allow.  Every other
        // type keeps the materialise-and-tell answer `(B-View)` gives it.
        //
        // No further type test belongs here, because the walk's own answer is the rest of the
        // gate: `record_target` admits a binding only when it is a view at all (`Reference |
        // Enum | Vector`, and not an iteration source) and only when its right-hand side names
        // a container.  So a TUPLE-element view — which the emitter never copies, and which
        // releases once today — is not in this set to begin with, and refusing it would reject
        // a sound program.  Measured over the cell matrix: the walk's answer and the copy-out
        // advice agree on every cell.
        // Three spellings of one question — *"did the author write `&` here?"* — and until
        // 2026-09-24 the refusal knew two of them.  `is_amp_link` is the struct projection the
        // parser leaves unlowered; `is_place_link` is the scalar or text place, lowered to a
        // `RefVar` local (D-bind-56, which merged that third reader in a day earlier).  The
        // COLLECTION link (`p = &o.v`, `a = &s.h`) is the fourth, marked
        // `is_amp_container_link` for the walk two thousand lines up — and it reached neither
        // test, so `p = &o.v; o = S { … }; p += [7]` was MATERIALISED with an advice where the
        // record and scalar spellings of the same program are refused.  `(B-Ref-Reshape)` is
        // explicit that this is the one thing a `&` may not get: *"loft will not quietly
        // downgrade the reference to a copy"*, and the parser's own note beside
        // `amp_container_link` had already written the question down as open and named the
        // rules' answer.  A PLAIN collection bind off a borrowed base aliases identically and
        // is NOT in this set: `(B-View)` says that one materialises, which is why the marker
        // exists at all.
        let amp = !function.label(view).starts_with("_plink")
            && !function.label(view).starts_with("__vplace")
            && (function.is_amp_link(view)
                || is_place_link(function, view)
                || function.is_amp_container_link(view));
        let drops = data.type_owns_droppable_anywhere(function.tp(view));
        // The copy rule's two events are a PLAIN bind's: a `&` link written through is what it
        // asked for, so it is refused only for the disturbances that end its place.
        let copy_event = matches!(d.cause, ViewCause::Written | ViewCause::WrittenThrough);
        // The record a write to a linked group holds is refused in the write's own words
        // (`scopes::acting_links`).
        let held_for_a_group = function.label(view).starts_with(super::acting_links::HELD);
        // The value a write into a `T?` slot holds aside is read by the arm that stores it, and the
        // null is written by the other arm: no path writes the null and then reads the value.  Whether
        // the value may be copied at all is the lease check's question (`@FR-H-Copy-Refuse`).
        let stash = matches!(d.cause, ViewCause::Released)
            && crate::keys::child_write_moves()
            && function.label(view).starts_with("__ref_");
        // `@FR-Col-Group` — a removal from a linked group looks its record up once and hands it to
        // each member's removal, the last of which ends it: no statement reads it after that.
        let removed_record = function.label(view).starts_with("__ref_")
            && !read_beside_removal(&def_body.code, view, data.def_nr("OpHashRemove"));
        if (!amp && !drops) || (amp && copy_event) || held_for_a_group || stash || removed_record {
            continue;
        }
        // The names the author wrote: a second binding of one name carries a `#N` suffix.
        let view_name = function.shown_name(view);
        let container = function.shown_name(d.container);
        // A removal destroys the place for a DIFFERENT reason depending on the kind, and
        // this split only became necessary WITH loft#1460 — before it, only a `sorted`
        // reached this refusal and "renumbers" was right for the one kind that could see
        // it.  Now the record-per-element kinds reach it too, and for them nothing
        // renumbers: `(Col-RemoveKeyed)` says so, and a reader handed the vector reason
        // could check it and find it false.  What ends their place is that the removal
        // FREES a record, which a later insert may reuse.
        //
        // ⚠ Which way the wording is wrong depends on which kinds reach the site, so the two
        // must move together.
        //
        // `peel_link`, because the container may be a `&` one or a `τ?` one: the question is
        // what it IS, not how it is spelled or reached.
        let record_per_element = matches!(
            function.tp(d.container).peel_link(),
            Type::Hash(_, _, _) | Type::Index(_, _, _) | Type::Radix(_, _, _) | Type::Trie(_, _, _)
        );
        // The two causes destroy the place differently, so they read differently and have
        // different ways out — but the verdict is the same.  A RECORD that holds no
        // collection anywhere has no elements to renumber: a call that reshapes one (`f = fn()
        // { t.left = null; }`) can only write a field of it, which reads as the overwrite it is.
        let record_container =
            record_without_collection(data, crate::data::Type::peel_link(function.tp(d.container)));
        let cause =
            if d.rebuilt_part || (record_container && matches!(d.cause, ViewCause::Reshaped)) {
                ViewCause::Overwritten
            } else {
                d.cause
            };
        let (what, why) = match cause {
            ViewCause::Reshaped if d.opaque => (
                format!("hand `{container}` to a function value it cannot see into"),
                format!(
                    "such a function may grow or remove from it, so a write through \
                     `{view_name}` would no longer reach the element it names"
                ),
            ),
            ViewCause::Reshaped if record_per_element => (
                format!("remove from `{container}`"),
                format!(
                    "a removal frees the record its key names, and a later insert can reuse \
                     it, so a write through `{view_name}` may land on a different element \
                     than the one it names"
                ),
            ),
            ViewCause::Reshaped => (
                format!("remove from `{container}`"),
                format!(
                    "a removal renumbers the remaining elements, so a write through \
                     `{view_name}` would no longer reach the element it names"
                ),
            ),
            ViewCause::Grown if d.replaced => (
                format!("give `{container}` a new value"),
                format!(
                    "`{view_name}` names an element of the value `{container}` held before, \
                     so a write through `{view_name}` would no longer reach `{container}`"
                ),
            ),
            ViewCause::Grown => (
                format!("grow `{container}`"),
                format!(
                    "a container that outgrows its allocation moves every element, so a \
                     write through `{view_name}` would no longer reach the element it names"
                ),
            ),
            ViewCause::Reassigned => (
                format!("give `{container}` a new value"),
                format!(
                    "`{view_name}` names a place inside `{container}`, and replacing \
                     `{container}` leaves that place with nothing to point at"
                ),
            ),
            ViewCause::Overwritten | ViewCause::Written | ViewCause::WrittenThrough => (
                format!("overwrite the part of `{container}` that holds `{view_name}`"),
                format!(
                    "the write releases what the old value owned, so a write through \
                     `{view_name}` would no longer reach `{container}`"
                ),
            ),
            ViewCause::Released => (
                format!("write a value that may be null into a field of `{container}`"),
                format!(
                    "writing null releases the record `{view_name}` names, so a write through \
                     `{view_name}` would no longer reach `{container}`"
                ),
            ),
        };
        // The REASON differs with the population, not only the way out.  The clause above
        // explains a LOST WRITE through a `&` link — true for a reference, and beside the point
        // for a plain view, which never wrote through to its container in the first place
        // `(B-View)`.  What is wrong for this population is the COPY itself: `(H-View-Drop)`
        // keeps a view of a droppable a view, because the copy `(B-View)` would otherwise hand
        // it is a second structure holding one resource.  A reader given the other population's
        // reason could check it and find it false, which is the `(Col-RemoveKeyed)` mistake
        // above.
        let why = if amp {
            why
        } else {
            format!(
                "`{view_name}` would be given its own copy of `{tp}`, and a copy of a value that \
                 owns a resource is a second structure releasing that resource a second time",
                tp = data.display_type_name(function.tp(view))
            )
        };
        // The way out differs too, and the `&` one is WRONG here: "bind without `&` to work on a
        // copy" names exactly the copy `@FR-H-Copy-Refuse` rejects, so offering it would send the
        // author from a refused program to one that releases a resource twice.
        let cure = if amp {
            "or bind without `&` to work on a copy".to_string()
        } else {
            format!(
                "or read `{tp}` where it lives",
                tp = data.display_type_name(function.tp(view))
            )
        };
        // The CALLEE form names the callee's act before the reason, and the JOINER between them
        // differs with the population because the two clauses stand in different relations.  For
        // a `&` link they are parallel facts about the container — *"would grow `v`, AND a
        // container that outgrows its allocation moves every element"*.  For a plain droppable
        // view the growth CAUSES the copy — *"would grow `b`, SO `e` would be given its own copy
        // of `H`"*.  With one joiner for both, that population read *"would grow `b`, and `e`
        // would be given its own copy of `H`, and a copy of a value…"*: two `and`s in one
        // sentence, because this `why` opens with a clause of its own where the `&` one opens
        // with a continuation.  The inline form needs no joiner — it reaches `why` straight off
        // the dash — which is why the run-on appears only once the disturbance is a call.
        let joiner = if amp { "and" } else { "so" };
        // `@FR-B-Copy` × `@FR-H-View-Drop` — a plain bind that is written through, or whose
        // place is written while it is used, holds a copy of its own; for a droppable that copy
        // cannot exist, so the program is refused at the write, and the `&` spelling that keeps
        // the value in its place is the way out.
        if copy_event {
            let tp = data.display_type_name(function.tp(view));
            let event = if d.cause == ViewCause::WrittenThrough {
                "is written through here".to_string()
            } else {
                format!("is read after `{container}` is written here")
            };
            out.push(ReshapeRefusal {
                file: file.to_string(),
                line: d.line,
                message: format!(
                    "`{view_name}` {event}, so its plain bind gives it its own copy of `{tp}`, \
                     and a copy of a value that owns a resource is a second structure releasing \
                     that resource a second time. Bind it with `&` to work on the value in \
                     `{container}`"
                ),
            });
            continue;
        }
        // `@FR-I-Replace` — the walk's own copy has no name the author wrote.
        if amp && super::view_walk::is_walk_copy_var(function, d.container) {
            out.push(ReshapeRefusal {
                file: file.to_string(),
                line: d.line,
                message: format!(
                    "cannot use `{view_name}` after the loop — the loop's body replaces what the \
                     loop walks, so it walks a copy of its own that ends with it, and \
                     `{view_name}` names a place inside that copy. Move the last use of \
                     `{view_name}` into the loop, or bind without `&` to keep a copy"
                ),
            });
            continue;
        }
        let message = match d.via {
            Some(callee) => format!(
                "cannot call `{callee_name}` while `{view_name}` references a place inside \
                 `{container}` — `{callee_name}` would {what}, {joiner} {why}. Move the call \
                 after the last use of `{view_name}`, {cure}",
                callee_name = data.def(callee).original_name()
            ),
            None => format!(
                "cannot {what} while `{view_name}` references a place inside it — {why}. Move \
                 it after the last use of `{view_name}`, {cure}"
            ),
        };
        if let Some(callee) = d.via
            && function.is_compiler_generated(view)
        {
            temp_reports.push((out.len(), d.line, callee));
        }
        out.push(ReshapeRefusal {
            file: file.to_string(),
            line: d.line,
            message,
        });
    }
    // (2) — a call handed both a container and a reference into it.
    //
    // The callee's half is `disturbed` (@PLN164 C3's fact): every place it grows or removes
    // from through a parameter — a plain or a `&` one, a field inside one, at any depth.  This
    // half once read `removed` alone, which carries one spelling of one event (a
    // removal through a bare `&vector` parameter), so a plain vector, a struct field and every
    // GROWTH compiled and read the element that moved.  `removed` is still unioned in: it is
    // what `LOFT_NO_CALLEE_DISTURB=1` leaves, and a removal both facts carry is one place.
    // The places are visited in a fixed order so the report does not depend on hashing, and a
    // removal is reported where one place is both, because a renumbering is the one the author
    // can act on at the container.
    //
    // @C187, `@FR-B-Ref-Reshape` — a call through a FUNCTION VALUE is the same call: the
    // container and the reference are handed to whatever the value holds.  Where one
    // definition is all it can hold (`g = spawn`, a lambda bound once) that definition's facts
    // answer, captures included — a closure that removes from a vector it captured disturbs
    // that vector, and an element of it handed in is the reference.  Where the value is a
    // parameter, or a local given two functions, nothing is known of the callee, and what the
    // walk cannot see into is taken to grow or remove from every heap value it is handed, as
    // `(B-View)` takes it to write: the frame half (`ViewWalk`'s `CallRef` arm) reads it so.
    let (fn_targets, fn_captures) =
        if (0..function.count()).any(|v| matches!(function.tp(v).base(), Type::Function(..))) {
            (
                super::phase::collect_fnref_targets(&def_body.code, function),
                super::phase::collect_fnref_captures(&def_body.code, function, data),
            )
        } else {
            (HashMap::default(), HashMap::default())
        };
    let no_fn_value = crate::keys::env_set("LOFT_NO_FN_VALUE_RESHAPE");
    // @C187, `@FR-B-Copy` — the plain binds that hold their own copy: every bind of the local
    // is a plain bind (`view_walk::plain_bind`) and something writes through it, so the copy
    // rule copies it at the bind.  Handed beside its container it names no element of it.
    let own_copies: HashSet<u16> =
        super::view_walk::copy_rule_locals(&def_body.code, function, data)
            .map(|written| {
                let mut binds: HashMap<u16, bool> = HashMap::default();
                def_body.code.walk(&mut |n| {
                    if let Value::Set(v, rhs) = n
                        && written.contains(v)
                    {
                        let plain = super::view_walk::plain_bind(function, *v, rhs);
                        *binds.entry(*v).or_insert(true) &= plain;
                    }
                });
                binds
                    .into_iter()
                    .filter(|(_, p)| *p)
                    .map(|(v, _)| v)
                    .collect()
            })
            .unwrap_or_default();
    let kept_captures = super::capture_keep::kept(&def_body.code, function);
    walk_lined(&def_body.code, def.position.line, &mut |node, line| {
        let (callee, args, via) = match node.unspan() {
            Value::Call(callee, args) => (Some(*callee), args, None),
            Value::CallRef(fv, args) if !no_fn_value => (
                fn_targets.get(fv).copied().filter(|&d| d != u32::MAX),
                args,
                Some(*fv),
            ),
            _ => return,
        };
        let cdef = callee.map(|c| data.def(c));
        // The parameter types the call hands its arguments to: the definition's, or the
        // function value's own type where the definition is not known.
        let unknown_params: &[Type] = match via.map(|fv| function.tp(fv).peel_link().base()) {
            Some(Type::Function(params, ..)) if cdef.is_none() => params,
            _ => &[],
        };
        let param_type = |j: usize| -> Option<&Type> {
            match cdef {
                Some(c) => c.attributes.get(j).map(|a| &a.typedef),
                None => unknown_params.get(j),
            }
        };
        let caps = via.and_then(|fv| fn_captures.get(&fv));
        // A place the callee disturbs, as the caller names it: an argument, or a local a
        // closure captured.
        let base_of = |slot: u16| -> Option<(ParamPlace, ContainerAt)> {
            if slot & CAPTURE_SLOT_BIT == 0 {
                return args
                    .get(usize::from(slot))
                    .and_then(|a| call_arg_at(a, data));
            }
            let off = i32::from(slot & !CAPTURE_SLOT_BIT) * 4;
            caps.and_then(|cs| cs.iter().find(|&&(o, _)| o == off))
                .map(|&(_, cvar)| ((cvar, ANY_FIELD), ContainerAt::at(0, None)))
        };
        // A container INSIDE an element of the parameter (`p[0] += …`) is a hazard only for an
        // argument naming an element of THAT container, and the test below asks for any element
        // of the place — so a growth there is left to the materialise, which reads the depth,
        // and only a removal keeps the reach it had when the map named it the whole parameter.
        // An element of a called link's list is the exception: `link_keep` copies the one a callee
        // only reads, so one that is left is written, and that write is lost at any depth.
        let link_handed = args
            .iter()
            .any(|a| super::link_keep::hands_a_held_link(a, data));
        let mut places: Vec<(ParamPlace, ViewCause, ContainerAt)> = disturbed
            .zip(callee)
            .and_then(|(d, c)| d.get(&c))
            .map(|m| {
                m.iter()
                    .filter(|(_, d)| {
                        d.at.depth == 0
                            || link_handed
                            || matches!(d.cause, ViewCause::Reshaped | ViewCause::Released)
                    })
                    .map(|(p, d)| (*p, d.cause, d.at))
                    .collect()
            })
            .unwrap_or_default();
        if cdef.is_none() && via.is_some() {
            // The callee is not known: every heap value it is handed may be grown or removed
            // from, the removal being the one the author can act on.
            for (i, pt) in unknown_params.iter().enumerate() {
                if may_be_disturbed(data, pt, &mut HashSet::default())
                    && let Ok(i) = u16::try_from(i)
                {
                    places.push((
                        (i, ANY_FIELD),
                        ViewCause::Reshaped,
                        ContainerAt::at(0, None),
                    ));
                }
            }
        }
        // @C193 — the places the callee hands to a function value it cannot see into: the
        // reason names that hand-over, since the callee itself neither grows nor removes.
        let opaque_at: HashSet<ParamPlace> = disturbed
            .zip(callee)
            .and_then(|(d, c)| d.get(&c))
            .map(|m| {
                m.iter()
                    .filter(|(_, d)| d.opaque)
                    .map(|(p, _)| *p)
                    .collect()
            })
            .unwrap_or_default();
        // The places the callee CLEARS: no element survives, so the index is no cure.
        let cleared_at: HashSet<ParamPlace> = disturbed
            .zip(callee)
            .and_then(|(d, c)| d.get(&c))
            .map(|m| {
                m.iter()
                    .filter(|(_, d)| d.cleared)
                    .map(|(p, _)| *p)
                    .collect()
            })
            .unwrap_or_default();
        if let Some(params) = callee.and_then(|c| removed.get(&c)) {
            places.extend(params.iter().map(|k| {
                (
                    (*k, ANY_FIELD),
                    ViewCause::Reshaped,
                    ContainerAt::at(0, None),
                )
            }));
        }
        if places.is_empty() {
            return;
        }
        places.sort_by_key(|((slot, inner), cause, _)| {
            (*slot, *inner, !matches!(cause, ViewCause::Reshaped))
        });
        let mut reported: HashSet<(usize, usize)> = HashSet::default();
        for ((slot, inner), cause, inner_at) in places {
            let k = usize::from(slot);
            let Some((place, place_at)) = base_of(slot).map(|(base, base_at)| {
                // The place as before (the callee's own depth left out, which keeps the
                // field the views are matched on); the depth the disturbed record sits at
                // with it.
                let top = ContainerAt::at(0, None);
                let place = compose_param_at(base, base_at, inner, top).0;
                (place, compose_param_at(base, base_at, inner, inner_at).1)
            }) else {
                continue;
            };
            for (j, arg) in args.iter().enumerate() {
                if j == k || reported.contains(&(k, j)) {
                    continue;
                }
                if inner_at.depth > 0
                    && !matches!(cause, ViewCause::Reshaped | ViewCause::Released)
                    && !super::link_keep::hands_a_held_link(arg, data)
                {
                    continue;
                }
                let Some(ptype) = param_type(j) else {
                    continue;
                };
                if !param_names_an_element(data, ptype, arg) {
                    continue;
                }
                // `@FR-B-Disturb` — "the overwritten place itself does not end": an argument
                // that names exactly the record a whole write lands in (the record a slot
                // link holds, handed by value beside the link, @C185) reads the new value.
                if cause == ViewCause::Overwritten
                    && names_only_the_record(arg, place, place_at, function, data)
                {
                    continue;
                }
                // @C187 — an unknown callee is answered for the reference the CALL names: a
                // projection argument, or a `&` link.  A plain variable is a copy wherever a
                // write can reach it (`(B-View)`: a call through a function value counts as
                // one), and its binding history — `acc = f(acc, x)` in a loop — is no alias.
                if cdef.is_none()
                    && let Value::Var(v) = arg_target(arg, data)
                    && !(function.is_amp_link(*v)
                        || is_place_link(function, *v)
                        || function.is_amp_container_link(*v))
                {
                    continue;
                }
                if let Value::Var(v) = arg_target(arg, data)
                    && own_copies.contains(v)
                {
                    continue;
                }
                if matches!(cause, ViewCause::Overwritten | ViewCause::Released)
                    && names_kept_captures(arg, place.0, &kept_captures, function)
                {
                    continue;
                }
                if !arg_references_element_in(arg, place, &def_body.code, function, data) {
                    continue;
                }
                // @C189 — a growth moves the bytes of its container's elements only: an
                // element read further below lies in a collection one of them holds, which
                // keeps its record (`c.teams += …` beside `c.teams[1].parts[1]`).
                if cause == ViewCause::Grown
                    && super::disturbance::growth_reach()
                    && arg_element_depth(arg, data).is_some_and(|(root, d)| {
                        root == place.0 && d > place_at.deepest.saturating_add(1)
                    })
                {
                    continue;
                }
                let Ok(j16) = u16::try_from(j) else { continue };
                if let Some(c) = callee
                    && param_dead_at_disturbance(
                        data,
                        c,
                        (slot, inner),
                        j16,
                        removed,
                        disturbed,
                        database,
                    )
                {
                    continue;
                }
                reported.insert((k, j));
                let cname = function.name(place.0);
                let captured = slot & CAPTURE_SLOT_BIT != 0;
                if let Some(h) = hazards.as_deref_mut()
                    && !captured
                    && let Some(c) = callee
                {
                    h.push(GrowthHazard {
                        call: std::ptr::from_ref(node),
                        callee: c,
                        elem: j,
                        container: k,
                        grown: cause == ViewCause::Grown,
                        reshaped: cause == ViewCause::Reshaped,
                    });
                }
                // The callee as the call names it, and its parameters as the reason names them.
                let (to, fname) = match (via, cdef) {
                    (None, Some(c)) => {
                        let n = c.original_name();
                        (format!("`{n}`"), format!("`{n}`"))
                    }
                    (Some(fv), c) => {
                        let g = function.written_name(fv);
                        let held = match c {
                            Some(c) if c.label().starts_with("n___lambda_") => {
                                format!("the lambda `{g}` holds")
                            }
                            Some(c) => format!("`{}`, which `{g}` holds,", c.original_name()),
                            None => format!("`{g}`"),
                        };
                        (format!("`{g}`"), held)
                    }
                    (None, None) => continue,
                };
                let cparam = match cdef.and_then(|c| c.attributes.get(k)) {
                    Some(a) if !captured => format!("`{}`", a.name),
                    _ => format!("`{cname}`"),
                };
                let vparam = cdef
                    .and_then(|c| c.attributes.get(j))
                    .map_or_else(|| "the reference".to_string(), |a| format!("`{}`", a.name));
                let head = if captured {
                    format!("cannot pass a reference into `{cname}`, which {to} captures, to {to}")
                } else {
                    format!("cannot pass both `{cname}` and a reference into it to {to}")
                };
                // An overwrite moves no element: it releases the old value's records, so the
                // cure is a value that does not live inside the container.
                let reason = if cdef.is_none() {
                    format!(
                        "{fname} holds a function this call cannot see into, which may grow or remove \
                         from `{cname}` while the reference names an element of it, so a write \
                         through the reference would be lost. Pass the INDEX instead and read \
                         the element again after the call"
                    )
                } else if opaque_at.contains(&(slot, inner)) {
                    let cparam = if inner == ANY_FIELD {
                        cparam
                    } else {
                        format!("a part of {cparam}")
                    };
                    format!(
                        "{fname} hands {cparam} to a function value it cannot see into, which \
                         may grow or remove from it while {vparam} still references an element \
                         of it, so a write through {vparam} would be lost. Pass the INDEX \
                         instead and read the element again after the call"
                    )
                } else if cleared_at.contains(&(slot, inner)) {
                    // `@FR-B-Disturb` — a clear releases every element: a position kept
                    // across the call names the new contents, not the caller's element.
                    let cparam = if inner == ANY_FIELD {
                        cparam
                    } else {
                        format!("a part of {cparam}")
                    };
                    format!(
                        "{fname} clears {cparam} or gives it a new value, which releases every \
                         element while {vparam} still references one, so a write through \
                         {vparam} would be lost. Pass a value that does not live inside \
                         `{cname}` instead"
                    )
                } else if cause == ViewCause::Released {
                    format!(
                        "{fname} writes null into a slot of {cparam}, which frees the \
                         record that slot held while {vparam} still references it, so \
                         {vparam} would read a freed record. Pass a value that does not \
                         live inside `{cname}` instead"
                    )
                } else if cause == ViewCause::Overwritten {
                    format!(
                        "{fname} gives a part of {cparam} a whole new value, which releases \
                         what the old value owned while {vparam} still references part of \
                         it, so {vparam} would name a released record. Pass a value that \
                         does not live inside `{cname}` instead"
                    )
                } else {
                    // A keyed element is named again by its key, not a position.
                    let keyed = names_a_keyed_element(arg, data);
                    let (does, why, after) = match (cause == ViewCause::Grown, keyed) {
                        (true, _) => (
                            "grows",
                            "and a container that outgrows its allocation moves every element",
                            "growth",
                        ),
                        (false, true) => (
                            "removes from",
                            "which frees the record its key names",
                            "removal",
                        ),
                        (false, false) => (
                            "removes from",
                            "which renumbers the remaining elements",
                            "removal",
                        ),
                    };
                    let (by, again) = if keyed {
                        ("KEY", "look the element up again")
                    } else {
                        ("INDEX", "read the element again")
                    };
                    format!(
                        "{fname} {does} {cparam}, {why} while {vparam} still \
                         references one, so a write through {vparam} would be lost. Pass \
                         the {by} instead and {again} after the {after}"
                    )
                };
                if let Some(c) = callee {
                    calls_refused.insert((line, c));
                }
                out.push(ReshapeRefusal {
                    file: file.to_string(),
                    line,
                    message: format!("{head} — {reason}"),
                });
            }
        }
    });
    for (at, line, callee) in temp_reports.into_iter().rev() {
        if calls_refused.contains(&(line, callee)) {
            out.remove(at);
        }
    }
    out.sort_by(|a, b| a.line.cmp(&b.line).then_with(|| a.message.cmp(&b.message)));
    out.dedup_by(|a, b| a.line == b.line && a.message == b.message);
    out
}

/// Is `tp` a record — a struct, or a struct-enum through each of its variants — that holds no
/// collection in any field, followed through the records its fields hold?  Such a record has
/// no elements a removal could renumber.
fn record_without_collection(data: &crate::data::Data, tp: &Type) -> bool {
    fn walk(data: &crate::data::Data, tp: &Type, seen: &mut Vec<u32>) -> bool {
        match tp.peel_optional().0.base() {
            Type::Vector(..)
            | Type::Sorted(..)
            | Type::Index(..)
            | Type::Radix(..)
            | Type::Trie(..)
            | Type::Hash(..)
            | Type::Iterator(..)
            | Type::Unknown(_) => false,
            Type::Reference(d, _) | Type::Enum(d, true, _) => {
                if seen.contains(d) {
                    return true;
                }
                seen.push(*d);
                let mut defs = vec![*d];
                if data.def_type(*d) == crate::data::DefType::Enum {
                    defs.extend(
                        data.children_of(*d)
                            .filter(|&c| data.def_type(c) == crate::data::DefType::EnumValue),
                    );
                }
                defs.iter().all(|&def| {
                    data.def(def)
                        .attributes
                        .iter()
                        .all(|a| walk(data, &a.typedef, seen))
                })
            }
            _ => true,
        }
    }
    matches!(tp.base(), Type::Reference(..) | Type::Enum(_, true, _))
        && walk(data, tp, &mut Vec::new())
}
