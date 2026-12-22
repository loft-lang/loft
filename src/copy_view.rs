// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)
//! `@FR-R-CopyView` — a read-only copy of a record nothing can disturb is a view of it.
//!
//! `t = a` of a record, and `t = if c { a } else { b }`, COPY (`@FR-B-Copy`): each binding
//! mints a store, copies the record into it and frees it at scope exit.  Where `t` is only
//! read, its sources view records the caller owns, and nothing in `t`'s live range can change
//! those records' bytes, move them or free them, no program can tell the copy from a view —
//! and a view is a DbRef copy.  Measured on graphics' `polygon_crossings`, which picks an
//! edge's top and bottom vertex that way per crossing per scanline: `fill_polygon` 6.62 →
//! 2.86 ms per op (hand-priced, hash unchanged).
//!
//! Decided after the scope pass on the settled IR, beside `@FR-R-Const`, and spelled IN the
//! IR so both backends read it without a flag: a plain bind becomes the projection
//! `t = OpGetField(a, 0)` — the node `s = o.inner` already is — and a join's arms lose their
//! `__lift_N` copies and answer the source itself; `t`'s deps name its sources, and the frees
//! of the elided stores are dropped.
//!
//! The disturbance question is asked of TYPES: an operation reaches only the records its
//! operands' types can hold, so a push into a `vector<integer>` cannot move a `Coord`
//! whatever store it lives in.  An operand whose type is unknown (a projection's result) is
//! taken to reach.  Every fallback here is a DECLINE, which keeps the copy the program
//! already pays for.
//!
//! `LOFT_NO_COPY_VIEW=1` keeps every copy; `LOFT_TRACE_COPY_VIEW=1` names each local made a
//! view and each candidate declined with the reason.

use std::collections::HashSet;

use crate::data::{Data, DefType, Deps, Type, Value};
use crate::variables::Function;

/// Rewrite every admitted copy in `d_nr`; a no-op under the switch.
pub fn rewrite(data: &mut Data, d_nr: u32) {
    if !crate::keys::copy_view_enabled() || data.def_type(d_nr) != DefType::Function {
        return;
    }
    if !matches!(data.def(d_nr).code().unspan(), Value::Block(_)) {
        returned_walk(data, d_nr);
        return;
    }
    // The call clause's candidates are asked of the oracle, which reads the body in place.
    let calls = call_candidates(data, d_nr);
    let mut code = std::mem::replace(&mut data.definitions[d_nr as usize].code, Value::Null);
    // Only a record local is a candidate, and the test is made in the walk: a compile pays
    // this pass for every function, and most have no record copy at all.
    let mut candidates: Vec<(u16, Shape)> = Vec::new();
    {
        let vars = data.def(d_nr).variables();
        code.walk(&mut |n| {
            if let Value::Set(t, rhs) = n
                && record_of(vars.tp(*t)).is_some()
                && let Some(shape) = shape_of(rhs)
            {
                candidates.push((*t, shape));
            }
        });
    }
    if candidates.is_empty() {
        let frees = crate::const_fn::free_ops(data);
        call_clause(
            &mut code,
            data,
            d_nr,
            &frees,
            &calls,
            crate::keys::trace_copy_view(),
        );
        walk_clause(
            &mut code,
            data,
            d_nr,
            &frees,
            crate::keys::trace_copy_view(),
        );
        data.definitions[d_nr as usize].code = code;
        return;
    }
    // A join arm's `L = a` is the join's to judge, never a candidate of its own.
    let lifts: HashSet<u16> = candidates
        .iter()
        .filter_map(|(_, s)| match s {
            Shape::Join(arms) => Some(arms.iter().map(|(l, _)| *l)),
            Shape::Plain(_) => None,
        })
        .flatten()
        .collect();
    candidates.retain(|(t, _)| !lifts.contains(t));
    let frees = crate::const_fn::free_ops(data);
    let trace = crate::keys::trace_copy_view();
    for (t, shape) in candidates {
        let vars = data.def(d_nr).variables();
        match admit(&code, vars, data, &frees, t, &shape) {
            Ok(rd) => {
                apply(&mut code, data, d_nr, &frees, t, &shape, rd);
                crate::rewrite_census::fired("R-CopyView", 1);
                if trace {
                    eprintln!(
                        "[copy-view] fn={} local={} VIEWS its source instead of copying it",
                        data.def(d_nr).name(),
                        data.def(d_nr).variables().name(t)
                    );
                }
            }
            Err(why) => {
                crate::rewrite_census::declined_in(
                    "R-CopyView",
                    data.def(d_nr).name(),
                    vars.name(t),
                    why,
                );
                if trace {
                    eprintln!(
                        "[copy-view] fn={} local={} keeps its copy: {why}",
                        data.def(d_nr).name(),
                        vars.name(t)
                    );
                }
            }
        }
    }
    call_clause(&mut code, data, d_nr, &frees, &calls, trace);
    walk_clause(&mut code, data, d_nr, &frees, trace);
    data.definitions[d_nr as usize].code = code;
}

/// `@FR-R-CopyView`'s CALL CLAUSE candidates of `d_nr`: each record local, a struct or a
/// struct-enum with no deps, bound by a call to a loft function whose answer the oracle classes
/// as the borrow of a base rooted at this frame's parameters (`@FR-O-Move`, `@FR-F-Ret`), with
/// that base.  The bind copies that answer (`@FR-B-Copy`); [`call_clause`] decides where the copy
/// can be told apart.
fn call_candidates(data: &Data, d_nr: u32) -> Vec<(u16, u16)> {
    let def = data.def(d_nr);
    let vars = def.variables();
    let mut binds: Vec<(u16, Value)> = Vec::new();
    def.code().walk(&mut |n| {
        if let Value::Set(t, rhs) = n
            && let Value::Call(f, _) = rhs.unspan()
            && data.def(*f).is_loft_defined()
            && !data.def(*f).name().starts_with("Op")
            && bindable_record(vars.tp(*t)).is_some()
            && !binds.iter().any(|(x, _)| x == t)
        {
            binds.push((*t, (**rhs).clone()));
        }
    });
    binds
        .into_iter()
        .filter_map(
            |(t, rhs)| match crate::use_analysis::ownership_of(data, d_nr, &rhs) {
                crate::use_analysis::Own::Borrowed { base }
                    if base != u16::MAX
                        && base < vars.count()
                        && (vars.is_argument(base) || roots_are_parameters(vars, base)) =>
                {
                    Some((t, base))
                }
                _ => None,
            },
        )
        .collect()
}

/// A record a bind copies whole and a view can stand for: a struct or a struct-enum, not
/// nullable, with no deps (it owns its copy).
fn bindable_record(tp: &Type) -> Option<u32> {
    match tp {
        Type::Reference(d, deps) | Type::Enum(d, true, deps) if deps.is_empty() => Some(*d),
        _ => None,
    }
}

/// `@FR-R-CopyView`'s call clause — a record local bound ONCE from a call that answers a
/// borrow of a parameter-rooted base (`call_candidates`) is a VIEW of that answer where no
/// program can tell the copy from it: the local and the child views a pattern binds of it are
/// only read — a getter, a test, a projection, a hand-off to a parameter the callee never
/// writes — none is returned, every view's mentions lie in the local's live range, and nothing
/// in that range can write a record of its type.  The call stays; the local's free goes and its
/// deps name the base.
fn call_clause(
    code: &mut Value,
    data: &mut Data,
    d_nr: u32,
    frees: &[u32],
    calls: &[(u16, u16)],
    trace: bool,
) {
    for &(t, base) in calls {
        let vars = data.def(d_nr).variables();
        let verdict = (|| -> Result<(), &'static str> {
            if vars.is_argument(t) || vars.is_captured(t) {
                return Err("a parameter or a captured local");
            }
            let rd = bindable_record(vars.tp(t)).ok_or("not a plain record with no deps")?;
            if set_counts(code).get(&t).copied().unwrap_or(0) != 1 {
                return Err("assigned more than once");
            }
            let views = child_views(code, t, vars, data);
            let mut all = views.clone();
            all.push(t);
            if !view_reads(code, &all, data, frees, false) {
                return Err("written, returned, stored or handed to a writing parameter");
            }
            let range =
                live_range(code, t, frees).ok_or("mentioned outside the block that binds it")?;
            if !steps_inside(code, &range, &views, frees) {
                return Err("a child view is mentioned outside the local's live range");
            }
            let reach = Reach::new(data, rd);
            if let Some(why) = range
                .iter()
                .find_map(|s| call_disturbs(s, vars, data, &reach))
            {
                return Err(why);
            }
            Ok(())
        })();
        let name = vars.name(t).to_string();
        match verdict {
            Ok(()) => {
                let dead: HashSet<u16> = std::iter::once(t).collect();
                strip(code, &dead, frees);
                let vars = &mut data.definitions[d_nr as usize].variables;
                let tp = vars.tp(t).with_deps(&Deps::frame(vec![base]));
                vars.set_type(t, tp);
                vars.set_skip_free(t);
                crate::rewrite_census::fired("R-CopyView/call", 1);
                if trace {
                    eprintln!(
                        "[copy-view] fn={} local={name} VIEWS the borrowed answer of its call",
                        data.def(d_nr).name()
                    );
                }
            }
            Err(why) => {
                crate::rewrite_census::declined_in(
                    "R-CopyView/call",
                    data.def(d_nr).name(),
                    &name,
                    why,
                );
                if trace {
                    eprintln!(
                        "[copy-view] fn={} call {name} keeps its copy: {why}",
                        data.def(d_nr).name()
                    );
                }
            }
        }
    }
}

/// The child views of `t`: locals other than `t` whose every non-null set is a projection
/// rooted at `t` (`OpRefFromChildRec(OpGetField(t, …))`, a pattern's binding) and whose deps
/// already name `t` — views that own nothing.
fn child_views(code: &Value, t: u16, vars: &Function, data: &Data) -> Vec<u16> {
    let projection_of_t =
        |rhs: &Value| !matches!(rhs.unspan(), Value::Var(_)) && operand_root(rhs, data) == Some(t);
    let mut found: Vec<u16> = Vec::new();
    code.walk(&mut |n| {
        if let Value::Set(c, rhs) = n
            && *c != t
            && projection_of_t(rhs)
            && vars.tp(*c).depend().contains(&t)
            && !found.contains(c)
        {
            found.push(*c);
        }
    });
    found.retain(|&c| {
        let mut other = false;
        code.walk(&mut |n| {
            if let Value::Set(x, rhs) = n
                && *x == c
                && !matches!(rhs.unspan(), Value::Null)
                && !projection_of_t(rhs)
            {
                other = true;
            }
        });
        !other && !vars.is_argument(c) && !vars.is_captured(c)
    });
    found
}

/// Is every mention of the views `vs` a read: the operand of a getter, a test or a projection,
/// a hand-off to a parameter its callee never writes, or a free?  A projection may be bound to
/// one of `vs` (a child view).  A `return` naming one is not a read.
fn view_reads(node: &Value, vs: &[u16], data: &Data, frees: &[u32], under: bool) -> bool {
    match node.unspan() {
        Value::Var(x) if vs.contains(x) => under,
        Value::Return(r) => vs.iter().all(|&v| non_free_mentions(r, v, frees) == 0),
        Value::Set(x, rhs) if vs.contains(x) => {
            matches!(rhs.unspan(), Value::Null) || view_reads(rhs, vs, data, frees, false)
        }
        Value::Call(op, args) => {
            if frees.contains(op) {
                return true;
            }
            let def = data.def(*op);
            let name = def.name();
            let getter =
                crate::parser::work_buffer::is_scalar_accessor(name) && name.starts_with("OpGet");
            let test = matches!(name, "OpRefIsNull" | "OpConvBoolFromRef" | "OpGetEnum");
            let projection = matches!(name, "OpGetField" | "OpRefFromChildRec");
            // `loft_named`, not `is_loft_defined`: the function being rewritten has its body out,
            // and a self call is a call to a loft function all the same.
            let user = def.loft_named() && !name.starts_with("Op");
            args.iter().enumerate().all(|(i, a)| {
                let read = (i == 0 && (getter || test || projection))
                    || (user
                        && matches!(a.unspan(), Value::Var(x) if vs.contains(x))
                        && (def.attributes().get(i).is_some_and(|at| at.value_const)
                            || !crate::parser::callee_writes_param(*op, data, i)));
                view_reads(a, vs, data, frees, read)
            })
        }
        _ => {
            let mut ok = true;
            node.for_each_child(&mut |c| {
                if ok {
                    ok = view_reads(c, vs, data, frees, false);
                }
            });
            ok
        }
    }
}

/// [`disturbs`] for the call clause: a loft function handed an operand that reaches the record
/// type disturbs nothing where that parameter is `const` or one the callee never writes
/// (`@FR-R-Callee`'s fact, as `@FR-R-Const` reads it).
fn call_disturbs(s: &Value, vars: &Function, data: &Data, reach: &Reach) -> Option<&'static str> {
    let mut why = None;
    s.walk(&mut |n| {
        if why.is_some() {
            return;
        }
        if let Value::Call(op, args) = n {
            let def = data.def(*op);
            // A child read names a record and writes none (the walk clause's exemption).
            if def.name() == "OpRefFromChildRec" {
                return;
            }
            if def.loft_named() && !def.name().starts_with("Op") {
                for (i, a) in args.iter().enumerate() {
                    if operand_reaches(a, vars, data, reach)
                        && !def.attributes().get(i).is_some_and(|at| at.value_const)
                        && crate::parser::callee_writes_param(*op, data, i)
                    {
                        why = Some("a call in its live range can write a record of its type");
                    }
                }
                return;
            }
            why = disturbs_one(n, vars, data, reach);
        } else if let Value::CallRef(..) = n {
            why = Some("a function value is called in its live range");
        } else if let Value::Yield(_) | Value::Parallel(_) = n {
            why = Some("its live range suspends or forks");
        }
    });
    why
}

/// The walk clause over a body the scope pass gave a prelude, `{ x = null; … }` then the body
/// block: it declares a local the body answers at its tail ahead of the block, which is where a
/// walk returned as a borrow of a parameter lives (`@FR-O-Move`).  The plain clause admits no
/// returned local, so only the walk clause is asked, of the block; a null init of a local that
/// becomes a view is a view's init too.
fn returned_walk(data: &mut Data, d_nr: u32) {
    let Value::Insert(ops) = data.def(d_nr).code().unspan() else {
        return;
    };
    let Some((last, prelude)) = ops.split_last() else {
        return;
    };
    if !matches!(last.unspan(), Value::Block(_))
        || !prelude.iter().all(
            |p| matches!(p.unspan(), Value::Set(_, rhs) if matches!(rhs.unspan(), Value::Null)),
        )
    {
        return;
    }
    let n = ops.len() - 1;
    let mut code = std::mem::replace(&mut data.definitions[d_nr as usize].code, Value::Null);
    if let Value::Insert(ops) = &mut code {
        let mut body = std::mem::replace(&mut ops[n], Value::Null);
        let frees = crate::const_fn::free_ops(data);
        walk_clause(
            &mut body,
            data,
            d_nr,
            &frees,
            crate::keys::trace_copy_view(),
        );
        ops[n] = body;
    }
    data.definitions[d_nr as usize].code = code;
}

/// What a candidate bind copies from: one source, or a join's arms as (lift, source).
enum Shape {
    Plain(u16),
    Join(Vec<(u16, u16)>),
}

impl Shape {
    fn sources(&self) -> Vec<u16> {
        match self {
            Shape::Plain(a) => vec![*a],
            Shape::Join(arms) => arms.iter().map(|(_, a)| *a).collect(),
        }
    }
}

fn shape_of(rhs: &Value) -> Option<Shape> {
    match rhs.unspan() {
        Value::Var(a) => Some(Shape::Plain(*a)),
        Value::If(_, t, e) => {
            let mut arms = Vec::new();
            (join_arms(t, &mut arms) && join_arms(e, &mut arms)).then_some(Shape::Join(arms))
        }
        _ => None,
    }
}

/// An arm `{ L = a; L }`, or a nested `if` of such arms (an `else if` chain).
fn join_arms(arm: &Value, out: &mut Vec<(u16, u16)>) -> bool {
    match arm.unspan() {
        Value::Block(bl) => match bl.operators.as_slice() {
            [set, tail] => match (set.unspan(), tail.unspan()) {
                (Value::Set(l, src), Value::Var(l2)) if l == l2 => match src.unspan() {
                    Value::Var(a) => {
                        out.push((*l, *a));
                        true
                    }
                    _ => false,
                },
                _ => false,
            },
            _ => false,
        },
        Value::If(_, t, e) => join_arms(t, out) && join_arms(e, out),
        _ => false,
    }
}

/// The plain record `tp` holds and its deps — `None` for a nullable one: the nullability
/// question is asked on its own (`@FR-N-Shape`), and a `τ?` keeps its copy, since a view of
/// an absent record would have to answer absence the copy's store answered for it.
fn record_of(tp: &Type) -> Option<(u32, &[u16])> {
    let (base, nullable) = tp.peel_optional();
    if nullable {
        return None;
    }
    match base {
        Type::Reference(d, deps) => Some((*d, deps.as_slice())),
        _ => None,
    }
}

/// The record a bindable local holds: a plain record with no deps (it owns its copy).
fn owned_record(vars: &Function, v: u16) -> Option<u32> {
    record_of(vars.tp(v)).and_then(|(d, deps)| deps.is_empty().then_some(d))
}

/// The whole admission of `t`; answers the record type it holds.
fn admit(
    code: &Value,
    vars: &Function,
    data: &Data,
    frees: &[u32],
    t: u16,
    shape: &Shape,
) -> Result<u32, &'static str> {
    if vars.is_argument(t) || vars.is_captured(t) {
        return Err("a parameter or a captured local");
    }
    // A plain bind's local owns the copy; a join's local already views its arms, and the
    // arms' lifts own the copies — the same record type throughout, never nullable.
    let rd = match shape {
        Shape::Plain(a) if vars.is_loop_step_view(*a) => None,
        Shape::Plain(_) => owned_record(vars, t),
        Shape::Join(arms) => record_of(vars.tp(t)).and_then(|(d, deps)| {
            let own: HashSet<u16> = arms.iter().flat_map(|(l, a)| [*l, *a]).collect();
            deps.iter().all(|x| own.contains(x)).then_some(d)
        }),
    };
    let Some(rd) = rd else {
        return Err("not a plain, non-nullable record");
    };
    let sets = set_counts(code);
    if sets.get(&t).copied().unwrap_or(0) != 1 {
        return Err("assigned more than once");
    }
    if let Shape::Join(arms) = shape {
        for (l, _) in arms {
            if owned_record(vars, *l) != Some(rd) || sets.get(l).copied().unwrap_or(0) != 1 {
                return Err("a join arm that is not one plain copy");
            }
            if non_free_mentions(code, *l, frees) != 2 {
                return Err("a join arm's temporary is used elsewhere");
            }
        }
    }
    for a in shape.sources() {
        if record_of(vars.tp(a)).map(|(d, _)| d) != Some(rd) {
            return Err("a source that is not the same plain record (nullable, a link)");
        }
        // A PARAMETER itself is `@FR-R-ValueRecord`'s: a small record parameter crosses the
        // call as a tuple of its fields, and a copy of it is already free there — a view
        // would need the store the tuple removed (measured: server's `_discard_1 = self` took
        // eight methods' tuple parameters away).  A view INTO a parameter stays admitted.
        if vars.is_argument(a) {
            return Err("a parameter itself (R-ValueRecord may carry it as a tuple)");
        }
        if !roots_are_parameters(vars, a) {
            return Err("a source that is not a view of the caller's records");
        }
    }
    if !only_read(code, t, data, frees, false) {
        return Err("written, returned, stored or handed on");
    }
    let Some(range) = live_range(code, t, frees) else {
        return Err("mentioned outside the block that binds it");
    };
    let reach = Reach::new(data, rd);
    if let Some(why) = range.iter().find_map(|s| disturbs(s, vars, data, &reach)) {
        return Err(why);
    }
    Ok(rd)
}

/// Does every dep chain of `a` end in a parameter (or `a` is one)?  Then the record it views
/// lives in a store the caller owns for the whole call.
fn roots_are_parameters(vars: &Function, a: u16) -> bool {
    let mut seen = HashSet::new();
    let mut stack = vec![a];
    while let Some(v) = stack.pop() {
        if !seen.insert(v) {
            continue;
        }
        let deps = vars.tp(v).depend();
        if deps.is_empty() {
            if !vars.is_argument(v) {
                return false;
            }
        } else {
            stack.extend(deps.into_iter().filter(|d| *d < vars.count()));
        }
    }
    true
}

/// Per variable, its `Set`s other than a preamble null-init (the sentinel, not a value).
fn set_counts(code: &Value) -> std::collections::HashMap<u16, usize> {
    let mut out = std::collections::HashMap::new();
    code.walk(&mut |n| {
        if let Value::Set(v, rhs) = n
            && !matches!(rhs.unspan(), Value::Null)
        {
            *out.entry(*v).or_insert(0) += 1;
        }
    });
    out
}

fn is_free(v: &Value, frees: &[u32]) -> bool {
    matches!(v.unspan(), Value::Call(op, _) if frees.contains(op))
}

/// Mentions of `x` — its reads and its non-null `Set`s — other than as an operand of a free.
fn non_free_mentions(code: &Value, x: u16, frees: &[u32]) -> usize {
    fn go(n: &Value, x: u16, frees: &[u32], k: &mut usize) {
        if is_free(n, frees) {
            return;
        }
        if let Value::Var(y) = n.unspan()
            && *y == x
        {
            *k += 1;
        }
        if let Value::Set(y, rhs) = n.unspan()
            && *y == x
            && !matches!(rhs.unspan(), Value::Null)
        {
            *k += 1;
        }
        n.for_each_child(&mut |c| go(c, x, frees, k));
    }
    let mut k = 0;
    go(code, x, frees, &mut k);
    k
}

/// Is every mention of `t` a READ — the first operand of a scalar getter, possibly through
/// field projections — or an operand of a free (which the rewrite removes)?
fn only_read(node: &Value, t: u16, data: &Data, frees: &[u32], under_getter: bool) -> bool {
    match node.unspan() {
        Value::Var(x) if *x == t => under_getter,
        Value::Call(op, args) => {
            if frees.contains(op) {
                return true;
            }
            let name = data.def(*op).name();
            let getter =
                crate::parser::work_buffer::is_scalar_accessor(name) && name.starts_with("OpGet");
            let projection = name == "OpGetField";
            args.iter().enumerate().all(|(i, a)| {
                let read = i == 0 && (getter || (projection && under_getter));
                only_read(a, t, data, frees, read)
            })
        }
        Value::Set(_, rhs) => only_read(rhs, t, data, frees, false),
        _ => {
            let mut ok = true;
            node.for_each_child(&mut |c| {
                if ok {
                    ok = only_read(c, t, data, frees, false);
                }
            });
            ok
        }
    }
}

/// The statements from `t`'s bind to its last mention, in the block that binds it; `None`
/// when `t` is mentioned outside them (its frees aside).
fn live_range<'a>(code: &'a Value, t: u16, frees: &[u32]) -> Option<Vec<&'a Value>> {
    fn find(n: &Value, t: u16) -> Option<(&[Value], usize)> {
        if let Value::Block(bl) | Value::Loop(bl) = n.unspan()
            && let Some(i) = bl
                .operators
                .iter()
                .position(|op| matches!(op.unspan(), Value::Set(x, _) if *x == t))
        {
            return Some((&bl.operators, i));
        }
        let mut hit = None;
        n.for_each_child(&mut |c| {
            if hit.is_none() {
                hit = find(c, t);
            }
        });
        hit
    }
    let (ops, i) = find(code, t)?;
    let mentions = |s: &Value| non_free_mentions(s, t, frees);
    let j = (i..ops.len()).rev().find(|&k| mentions(&ops[k]) > 0)?;
    let inside: usize = ops[i..=j].iter().map(mentions).sum();
    (inside == non_free_mentions(code, t, frees)).then(|| ops[i + 1..=j].iter().collect())
}

/// Which types can hold a record of type `rd`, through fields and elements.
struct Reach<'a> {
    data: &'a Data,
    rd: u32,
}

impl<'a> Reach<'a> {
    fn new(data: &'a Data, rd: u32) -> Self {
        Reach { data, rd }
    }

    fn reaches(&self, tp: &Type) -> bool {
        self.reaches_in(tp, &mut HashSet::new())
    }

    fn reaches_in(&self, tp: &Type, seen: &mut HashSet<u32>) -> bool {
        match tp {
            Type::Optional(inner) | Type::RefVar(inner) => self.reaches_in(inner, seen),
            Type::Vector(elem, _) => self.reaches_in(elem, seen),
            // A text holds characters, never a record.
            Type::Text(_) => false,
            _ => {
                let Some(d) = tp.heap_def_nr() else {
                    // A keyed collection or any other heap shape this does not name: reaches.
                    return tp.heap_dep().is_some();
                };
                if d == self.rd {
                    return true;
                }
                if !seen.insert(d) {
                    return false;
                }
                self.data
                    .def(d)
                    .attributes()
                    .iter()
                    .any(|a| self.reaches_in(&a.typedef, seen))
            }
        }
    }
}

/// Why statement `s` may disturb a record of the source type, or `None`.
fn disturbs(s: &Value, vars: &Function, data: &Data, reach: &Reach) -> Option<&'static str> {
    let mut why = None;
    s.walk(&mut |n| {
        if why.is_some() {
            return;
        }
        match n {
            Value::Call(op, args) => {
                let def = data.def(*op);
                let name = def.name();
                let reader = name.starts_with("OpGet")
                    || name.starts_with("OpLength")
                    || name.starts_with("OpSize")
                    || matches!(
                        name,
                        "OpVectorRef"
                            | "OpVectorRefNullable"
                            | "OpVectorIsNull"
                            | "OpRefIsNull"
                            | "OpConvBoolFromRef"
                            | "OpEqRef"
                            | "OpNeRef"
                    );
                if reader {
                    return;
                }
                let loft_fn = def.is_loft_defined() && !name.starts_with("Op");
                for (i, a) in args.iter().enumerate() {
                    if !operand_reaches(a, vars, data, reach) {
                        continue;
                    }
                    let to_const =
                        loft_fn && def.attributes().get(i).is_some_and(|at| at.value_const);
                    if !to_const {
                        why = Some(if loft_fn {
                            "a call in its live range can write a record of its type"
                        } else {
                            "an operation in its live range can write a record of its type"
                        });
                        return;
                    }
                }
            }
            Value::CallRef(..) => why = Some("a function value is called in its live range"),
            Value::Yield(_) | Value::Parallel(_) => {
                why = Some("its live range suspends or forks");
            }
            _ => {}
        }
    });
    why
}

/// Rewrite the admitted bind of `t` into a view and drop the elided store frees.
fn apply(
    code: &mut Value,
    data: &mut Data,
    d_nr: u32,
    frees: &[u32],
    t: u16,
    shape: &Shape,
    rd: u32,
) {
    let get_field = data.def_nr("OpGetField");
    let tp_nr = i32::from(data.def(rd).known_type());
    let lifts: HashSet<u16> = match shape {
        Shape::Plain(_) => HashSet::new(),
        Shape::Join(arms) => arms.iter().map(|(l, _)| *l).collect(),
    };
    fn rewrite_arm(arm: &mut Value, lifts: &HashSet<u16>) {
        match arm.unspan_mut() {
            Value::If(_, t, e) => {
                rewrite_arm(t, lifts);
                rewrite_arm(e, lifts);
            }
            Value::Block(bl) => {
                if let [set, _] = bl.operators.as_slice()
                    && let Value::Set(l, src) = set.unspan()
                    && lifts.contains(l)
                {
                    *arm = src.unspan().clone();
                }
            }
            _ => {}
        }
    }
    fn go(
        n: &mut Value,
        t: u16,
        shape: &Shape,
        lifts: &HashSet<u16>,
        get_field: u32,
        tp_nr: i32,
    ) -> bool {
        // The BIND is rewritten, never `t`'s null-init: walked first, the init became the
        // projection and the bind stayed a copy — a view of a loop variable declared at
        // function scope, ahead of the loop that binds it (loft#2265).
        if let Value::Set(x, rhs) = n.unspan_mut()
            && *x == t
            && !matches!(rhs.unspan(), Value::Null)
        {
            match shape {
                Shape::Plain(a) => {
                    **rhs = Value::Call(
                        get_field,
                        vec![Value::Var(*a), Value::Int(0), Value::Int(tp_nr)],
                    );
                }
                Shape::Join(_) => {
                    if let Value::If(_, a, b) = rhs.unspan_mut() {
                        rewrite_arm(a, lifts);
                        rewrite_arm(b, lifts);
                    }
                }
            }
            return true;
        }
        let mut done = false;
        n.for_each_child_mut(&mut |c| {
            if !done {
                done = go(c, t, shape, lifts, get_field, tp_nr);
            }
        });
        done
    }
    go(code, t, shape, &lifts, get_field, tp_nr);
    // The frees of `t` (a plain bind's) and of the lifts, and the lifts' null-inits: nothing
    // is minted into them any more.
    let dead: HashSet<u16> = lifts.iter().copied().chain(std::iter::once(t)).collect();
    strip(code, &dead, frees);
    let sources: Vec<u16> = shape.sources();
    let vars = &mut data.definitions[d_nr as usize].variables;
    let tp = vars.tp(t).with_deps(&Deps::frame(sources));
    vars.set_type(t, tp);
    for l in lifts {
        vars.set_skip_free(l);
    }
}

/// Remove every statement that frees one of `dead` or null-inits one of them.
fn strip(n: &mut Value, dead: &HashSet<u16>, frees: &[u32]) {
    let is_dead = |op: &Value| match op.unspan() {
        Value::Call(f, args) if frees.contains(f) => {
            matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if dead.contains(x))
        }
        Value::Set(x, rhs) => dead.contains(x) && matches!(rhs.unspan(), Value::Null),
        _ => false,
    };
    if let Value::Block(bl) | Value::Loop(bl) = n.unspan_mut() {
        bl.operators.retain(|op| !is_dead(op));
    }
    if let Value::Insert(ls) = n.unspan_mut() {
        ls.retain(|op| !is_dead(op));
    }
    n.for_each_child_mut(&mut |c| strip(c, dead, frees));
}

// ---- the WALK clause ------------------------------------------------------------------------
//
// `cur: Tree? = t; while cur != null { … cur = cur.left; }` — a cursor bound by B-Copy's copy
// and afterwards rebound only to a CHILD of itself is a view of what it walks: a child read of a
// view of the source is a view into the source, so no step ever needs the copy, and the first
// bind needs it only if something in the walk could change the source — the clause's
// conditions, the plain clause's read for each of them.  The cursor may be nullable (a step
// reaches the end of the list) and may be bound afresh from another source (`cur = r` for a
// second walk); each bind is admitted on its own source.  Its owner witness and frees go: it
// owns nothing.

/// Is `rhs` a step of `t` to one of its out-of-line children: `OpRefFromChildRec(OpGetField(t, …))`,
/// or the payload of a linked tagged child (`@C182`):
/// `OpGetField(OpRefFromChildRec(OpGetField(t, …)), payload, τ)`, its absent arm the sentinel.
fn is_self_step(rhs: &Value, t: u16, data: &Data) -> bool {
    let Value::Call(rf, a) = rhs.unspan() else {
        return false;
    };
    if data.def(*rf).name() == "OpGetField"
        && let Some(inner) = a.first()
        && matches!(inner.unspan(), Value::Call(c, _) if data.def(*c).name() == "OpRefFromChildRec")
    {
        return is_self_step(inner, t, data);
    }
    if data.def(*rf).name() != "OpRefFromChildRec" {
        return false;
    }
    let Some(Value::Call(gf, ga)) = a.first().map(Value::unspan) else {
        return false;
    };
    data.def(*gf).name() == "OpGetField"
        && matches!(ga.first().map(Value::unspan), Some(Value::Var(x)) if *x == t)
}

/// `null`, or the sentinel a linked tagged child's absent arm sets (`@C182`).
fn is_null_value(v: &Value, data: &Data) -> bool {
    match v.unspan() {
        Value::Null => true,
        Value::Call(d, a) => a.is_empty() && data.def(*d).name() == "OpNullRefSentinel",
        _ => false,
    }
}

/// The record a walk cursor holds, nullable or not, and its deps.
fn walk_record(tp: &Type) -> Option<(u32, &[u16])> {
    match tp {
        Type::Optional(inner) => walk_record(inner),
        Type::Reference(d, deps) | Type::Enum(d, true, deps) => Some((*d, deps.as_slice())),
        _ => None,
    }
}

/// The STEP locals of walk cursor `t`: a local other than `t` whose every non-null set is a step
/// of `t` (`OpRefFromChildRec(OpGetField(t, …))`) — the payload a `match cur { Cons { v, next }
/// => cur = next }` binds.  A view of `t`'s child is a view of what `t` walks, so `t = p` is a
/// step of `t` and `p` a view with it.  `None` when such a local is a parameter, captured, of
/// another record, or not only read (`t = p` counts as a read).
fn step_locals(
    code: &Value,
    t: u16,
    rd: u32,
    vars: &Function,
    data: &Data,
    frees: &[u32],
) -> Option<Vec<u16>> {
    let mut found: Vec<u16> = Vec::new();
    let mut other = false;
    code.walk(&mut |n| {
        if let Value::Set(p, rhs) = n
            && *p != t
            && is_self_step(rhs, t, data)
            && !found.contains(p)
        {
            found.push(*p);
        }
    });
    for &p in &found {
        if vars.is_argument(p)
            || vars.is_captured(p)
            || walk_record(vars.tp(p)).map(|(d, _)| d) != Some(rd)
        {
            return None;
        }
        code.walk(&mut |n| {
            if let Value::Set(x, rhs) = n
                && *x == p
                && !matches!(rhs.unspan(), Value::Null)
                && !is_self_step(rhs, t, data)
            {
                other = true;
            }
        });
        let w = vars.owner_witness(p);
        if other || !walk_only_read(code, p, w, Some(t), data, frees, false) {
            return None;
        }
    }
    Some(found)
}

/// A step local views what its cursor views, so it lives inside the cursor's live range: is
/// every mention of each one there?
fn steps_inside(code: &Value, range: &[&Value], steps: &[u16], frees: &[u32]) -> bool {
    steps.iter().all(|&p| {
        let inside: usize = range.iter().map(|s| non_free_mentions(s, p, frees)).sum();
        inside == non_free_mentions(code, p, frees)
    })
}

/// The variable a walk bind `t = …` binds: `a` for `t = a`, and for the spelling this pass
/// rewrites it to, `t = OpGetField(a, 0, tp)` with `tp` `a`'s own record — the view of `a`
/// itself, which a projection of `a`'s first field is not (its type is the field's).  `None`
/// for any other right-hand side.
fn bind_source(rhs: &Value, vars: &Function, data: &Data) -> Option<u16> {
    match rhs.unspan() {
        Value::Var(a) => Some(*a),
        Value::Call(f, args) if data.def(*f).name() == "OpGetField" => match args.as_slice() {
            [Value::Var(a), Value::Int(0), Value::Int(tp)] => walk_record(vars.tp(*a))
                .filter(|(d, _)| i32::from(data.def(*d).known_type()) == *tp)
                .map(|_| *a),
            _ => None,
        },
        _ => None,
    }
}

/// The fresh sources of walk cursor `t` — every non-null `Set(t, Var(a))` but one from a step
/// local — or `None` when some set of `t` is neither such a bind nor a step.
fn walk_sources(
    code: &Value,
    t: u16,
    vars: &Function,
    data: &Data,
    step_locals: &[u16],
) -> Option<Vec<u16>> {
    let mut sources = Vec::new();
    let mut steps = 0;
    let mut ok = true;
    code.walk(&mut |n| {
        if let Value::Set(x, rhs) = n
            && *x == t
            && !is_null_value(rhs, data)
        {
            match bind_source(rhs, vars, data) {
                Some(a) if step_locals.contains(&a) => steps += 1,
                Some(a) => sources.push(a),
                None if is_self_step(rhs, t, data) => steps += 1,
                None => ok = false,
            }
        }
    });
    (ok && steps > 0 && !sources.is_empty()).then_some(sources)
}

/// Every mention of `t` reads it: a getter's or a projection's operand, a null test, its own
/// step's operand, or one of its owner witness's tests (which the rewrite removes).  For a step
/// local, `into` is its cursor, and `into = t` is a read of `t` too.
fn walk_only_read(
    node: &Value,
    t: u16,
    w: Option<u16>,
    into: Option<u16>,
    data: &Data,
    frees: &[u32],
    under: bool,
) -> bool {
    match node.unspan() {
        Value::Var(x) if *x == t => under,
        Value::Set(x, rhs)
            if Some(*x) == into && matches!(rhs.unspan(), Value::Var(y) if *y == t) =>
        {
            true
        }
        Value::Set(x, rhs) if *x == t => {
            matches!(rhs.unspan(), Value::Var(_) | Value::Null)
                || walk_only_read(rhs, t, w, into, data, frees, false)
        }
        Value::Set(x, _) if Some(*x) == w => true,
        Value::Call(op, args) => {
            if frees.contains(op) {
                return true;
            }
            let name = data.def(*op).name();
            if matches!(name, "OpDistinctStore" | "OpRefAlias")
                && args
                    .iter()
                    .any(|a| matches!(a.unspan(), Value::Var(x) if Some(*x) == w))
            {
                return true;
            }
            let getter =
                crate::parser::work_buffer::is_scalar_accessor(name) && name.starts_with("OpGet");
            let test = matches!(name, "OpRefIsNull" | "OpConvBoolFromRef" | "OpGetEnum");
            let projection = matches!(name, "OpGetField" | "OpRefFromChildRec");
            args.iter().enumerate().all(|(i, a)| {
                let read = i == 0 && (getter || test || projection);
                walk_only_read(a, t, w, into, data, frees, read)
            })
        }
        _ => {
            let mut ok = true;
            node.for_each_child(&mut |c| {
                if ok {
                    ok = walk_only_read(c, t, w, into, data, frees, false);
                }
            });
            ok
        }
    }
}

/// A source the walk may view: a view of the caller's records, a parameter whose record cannot
/// travel as a value tuple (it holds out-of-line children, which only a store can), or an
/// owner local of this frame that the walk's live range neither rebinds nor frees.
fn walk_source_ok(
    vars: &Function,
    data: &Data,
    rd: u32,
    a: u16,
    range: &[&Value],
    frees: &[u32],
) -> bool {
    if walk_record(vars.tp(a)).map(|(d, _)| d) != Some(rd) {
        return false;
    }
    if vars.is_argument(a) {
        return data.held_out_of_line(rd);
    }
    if roots_are_parameters(vars, a) {
        return true;
    }
    let owner = walk_record(vars.tp(a)).is_some_and(|(_, deps)| deps.is_empty());
    owner
        && !range.iter().any(|s| {
            let mut hit = false;
            s.walk(&mut |n| match n {
                Value::Set(x, _) if *x == a => hit = true,
                Value::Call(op, args) if frees.contains(op) => {
                    if matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == a) {
                        hit = true;
                    }
                }
                _ => {}
            });
            hit
        })
}

/// `disturbs`, with one exemption: an operation whose record operands are all OWNER locals of
/// this frame other than the sources writes stores the sources do not live in — two owners an
/// activation holds never share a store.
/// What one walk cursor's admission reads: the frame, the record reach, the cursor, its witness.
struct WalkCx<'a> {
    vars: &'a Function,
    data: &'a Data,
    reach: &'a Reach<'a>,
    t: u16,
    w: Option<u16>,
    /// The step locals (`step_locals`): views with `t`, their frees removed with its own.
    steps: &'a [u16],
    frees: &'a [u32],
}

fn walk_disturbs(s: &Value, cx: &WalkCx, sources: &[u16]) -> Option<&'static str> {
    let WalkCx {
        vars,
        data,
        reach,
        t,
        w,
        steps,
        frees,
    } = *cx;
    let mut why = None;
    s.walk(&mut |n| {
        if why.is_some() {
            return;
        }
        if let Value::Call(op, args) = n {
            let name = data.def(*op).name();
            // A step's child read, and the cursor's own witness and frees, which the rewrite
            // removes: none writes a record.
            let mine = |a: &Value| {
                matches!(a.unspan(), Value::Var(x) if *x == t || Some(*x) == w || steps.contains(x))
            };
            if matches!(name, "OpRefFromChildRec" | "OpDistinctStore" | "OpRefAlias")
                || (frees.contains(op) && args.first().is_some_and(mine))
            {
                return;
            }
            let owners_only = !data.loft_defined(*op) || name.starts_with("Op");
            let other = |x: u16| {
                x != t && !steps.contains(&x) && !sources.contains(&x) && !vars.is_argument(x)
            };
            let owner = |x: u16| {
                other(x) && walk_record(vars.tp(x)).is_some_and(|(_, deps)| deps.is_empty())
            };
            // An operand rooted at such an owner, or at a view whose every dep is one (a
            // temporary of a rewrite over that owner — R-Demote's placed record and the child
            // it claims): the write lands in that owner's store.
            let foreign_owner = |a: &Value| match operand_root(a, data) {
                Some(x) if owner(x) => true,
                Some(x) => {
                    other(x)
                        && walk_record(vars.tp(x))
                            .is_some_and(|(_, deps)| !deps.is_empty() && deps.iter().all(|&d| owner(d)))
                }
                None => false,
            };
            let reaching: Vec<&Value> = args
                .iter()
                .filter(|a| operand_reaches(a, vars, data, reach))
                .collect();
            if owners_only && !reaching.is_empty() && reaching.iter().all(|a| foreign_owner(a)) {
                return;
            }
            let one = Value::Call(
                *op,
                args.iter()
                    .map(|a| match a.unspan() {
                        Value::Call(..) | Value::Var(_) | Value::If(..) => a.clone(),
                        _ => Value::Null,
                    })
                    .collect(),
            );
            if let Some(w) = disturbs_one(&one, vars, data, reach) {
                if crate::keys::trace_copy_view() {
                    eprintln!("[copy-view]   disturbed by {name}");
                }
                why = Some(w);
            }
        } else if let Value::CallRef(..) = n {
            why = Some("a function value is called in its live range");
        } else if let Value::Yield(_) | Value::Parallel(_) = n {
            why = Some("its live range suspends or forks");
        }
    });
    why
}

/// The local an operand names a record through: itself, or the root of a field read, a child
/// read or a linked tagged child's payload read (`@C182`) rooted at it.  `None` for anything
/// else.
fn operand_root(a: &Value, data: &Data) -> Option<u16> {
    let mut cur = a;
    loop {
        match cur.unspan() {
            Value::Var(x) => return Some(*x),
            Value::Call(f, args)
                if matches!(data.def(*f).name(), "OpGetField" | "OpRefFromChildRec") =>
            {
                cur = args.first()?;
            }
            Value::If(c, t, e) => cur = crate::use_analysis::tag_read_payload(data, c, t, e)?,
            _ => return None,
        }
    }
}

/// `disturbs` asked of one call node only, its operands not descended into (the walk above
/// visits them on its own).
/// Can operand `a` name a record of the reach?  A computed heap operand's precise type is not
/// known here, so a call answering one counts; a choice (`if tag { payload } else { sentinel }`,
/// the read of a linked tagged child, `@C182`) reaches what either arm reaches.
fn operand_reaches(a: &Value, vars: &Function, data: &Data, reach: &Reach) -> bool {
    match a.unspan() {
        Value::Var(x) => reach.reaches(vars.tp(*x)),
        Value::Call(f, _) => data.def(*f).returned().heap_dep().is_some(),
        Value::If(_, t, f) => {
            operand_reaches(t, vars, data, reach) || operand_reaches(f, vars, data, reach)
        }
        _ => false,
    }
}

fn disturbs_one(call: &Value, vars: &Function, data: &Data, reach: &Reach) -> Option<&'static str> {
    let Value::Call(op, args) = call else {
        return None;
    };
    let shallow = Value::Call(*op, args.iter().map(shallow_operand).collect());
    disturbs(&shallow, vars, data, reach)
}

/// An operand with its own operands dropped, for [`disturbs_one`]: what the operand is, not
/// what it reads.  A choice keeps both arms so [`operand_reaches`] sees them.
fn shallow_operand(a: &Value) -> Value {
    match a.unspan() {
        Value::Var(_) => a.clone(),
        Value::Call(f, _) => Value::Call(*f, Vec::new()),
        Value::If(_, t, f) => Value::If(
            Box::new(Value::Null),
            Box::new(shallow_operand(t)),
            Box::new(shallow_operand(f)),
        ),
        _ => Value::Null,
    }
}

/// The walk clause refused local `t` of `function` at clause `why`: counted, and traced.
fn walk_declined(function: &str, t: &str, why: &'static str, trace: bool) {
    crate::rewrite_census::declined_in("R-CopyView/walk", function, t, why);
    if trace {
        eprintln!("[copy-view] fn={function} walk {t} keeps its copy: {why}");
    }
}

fn walk_clause(code: &mut Value, data: &mut Data, d_nr: u32, frees: &[u32], trace: bool) {
    if !crate::keys::copy_view_walk_enabled() {
        return;
    }
    let mut cands: Vec<u16> = Vec::new();
    {
        let vars = data.def(d_nr).variables();
        code.walk(&mut |n| {
            if let Value::Set(t, rhs) = n
                && matches!(rhs.unspan(), Value::Var(a) if !vars.is_loop_step_view(*a))
                && walk_record(vars.tp(*t)).is_some()
                && !cands.contains(t)
            {
                cands.push(*t);
            }
        });
    }
    for t in cands {
        let vars = data.def(d_nr).variables();
        // `@FR-O-Move` — a walk answered at the function's tail is admitted where the return
        // already borrows every parameter it walks: the parser answered that borrow on this
        // same verdict (`walk_view_of_argument`), so the walk must be the view it promised.
        let def = data.def(d_nr);
        let borrowed: Vec<u16> = def
            .returned()
            .depend()
            .iter()
            .filter_map(|&a| {
                let name = &def.attributes().get(a as usize)?.name;
                vars.arguments().into_iter().find(|&v| vars.name(v) == name)
            })
            .collect();
        let tail = if borrowed.is_empty() {
            None
        } else {
            without_tail_exit(code, t)
        };
        let verdict = match &tail {
            Some(stripped) => walk_verdict(stripped, vars, data, t, frees).and_then(|ok| {
                if ok.1.iter().all(|s| borrowed.contains(s)) {
                    Ok(ok)
                } else {
                    Err("returned, and a source is not a parameter the return borrows")
                }
            }),
            None => walk_verdict(code, vars, data, t, frees),
        };
        match verdict {
            Ok((rd, sources, steps)) => {
                apply_walk(code, data, d_nr, frees, t, rd, &sources, &steps);
                crate::rewrite_census::fired("R-CopyView/walk", 1);
                if trace {
                    eprintln!(
                        "[copy-view] fn={} local={} WALKS its source as a view",
                        data.def(d_nr).name(),
                        data.def(d_nr).variables().name(t)
                    );
                }
            }
            Err(why) => walk_declined(data.def(d_nr).name(), vars.name(t), why, trace),
        }
    }
}

/// The walk clause's admission of cursor `t` over `code`: the cursor's record, its fresh
/// sources and its step locals, or the clause that declines it.  `code` is the function body,
/// or that body with its tail exit removed (`without_tail_exit`) where the tail answers `t`.
fn walk_verdict(
    code: &Value,
    vars: &Function,
    data: &Data,
    t: u16,
    frees: &[u32],
) -> Result<(u32, Vec<u16>, Vec<u16>), &'static str> {
    if vars.is_argument(t) || vars.is_captured(t) {
        return Err("a parameter or a captured local");
    }
    let (rd, _) = walk_record(vars.tp(t)).ok_or("not a record")?;
    let steps = step_locals(code, t, rd, vars, data, frees)
        .ok_or("a local bound to its child is not only read")?;
    let sources = walk_sources(code, t, vars, data, &steps)
        .ok_or("not a walk: a set that is not a bind or a self step")?;
    let w = vars.owner_witness(t);
    if !walk_only_read(code, t, w, None, data, frees, false) {
        return Err("written, returned, stored or handed on");
    }
    let range = live_range(code, t, frees).ok_or("mentioned outside the block that binds it")?;
    if !steps_inside(code, &range, &steps, frees) {
        return Err("a local bound to its child is mentioned outside the walk");
    }
    // Each bind is judged on its own segment — from it to the next bind of `t` — against
    // its own source: a second walk's source may be written while the first walk runs.
    let reach = Reach::new(data, rd);
    let mut at = 0;
    let mut current = sources[0];
    let mut segment: Vec<&Value> = Vec::new();
    let mut segments: Vec<(u16, Vec<&Value>)> = Vec::new();
    for st in &range {
        if let Value::Set(x, rhs) = st.unspan()
            && *x == t
            && let Some(a) = bind_source(rhs, vars, data)
        {
            segments.push((current, std::mem::take(&mut segment)));
            at += 1;
            current = a;
            continue;
        }
        segment.push(st);
    }
    segments.push((current, segment));
    if at + 1 != sources.len() {
        return Err("a bind nested below the block that binds it");
    }
    for (src, seg) in &segments {
        if !walk_source_ok(vars, data, rd, *src, seg, frees) {
            return Err("a source that is neither the caller's nor an undisturbed owner");
        }
        let cx = WalkCx {
            vars,
            data,
            reach: &reach,
            t,
            w,
            steps: &steps,
            frees,
        };
        if let Some(why) = seg.iter().find_map(|s| walk_disturbs(s, &cx, &[*src])) {
            return Err(why);
        }
    }
    Ok((rd, sources, steps))
}

/// `code` with its tail exit removed where that exit answers `t` (`… ; t` or `return t`), the
/// one read a returned walk adds; `None` for any other tail.
fn without_tail_exit(code: &Value, t: u16) -> Option<Value> {
    let Value::Block(bl) = code.unspan() else {
        return None;
    };
    let last = bl.operators.last()?;
    let answers_t = |v: &Value| matches!(v.unspan(), Value::Var(x) if *x == t);
    let tail = match last.unspan() {
        Value::Return(r) => answers_t(r),
        other => answers_t(other),
    };
    if !tail {
        return None;
    }
    let mut stripped = (**bl).clone();
    if let Some(l) = stripped.operators.last_mut() {
        *l = Value::Null;
    }
    Some(Value::Block(Box::new(stripped)))
}

/// `@FR-O-Move` — the parameter function `d_nr` answers the borrow of through a walking tail
/// local, where its return names that parameter: the oracle's reading of what the parser
/// decided with [`walk_view_of_argument`], asked of the body as the parser left it.  `None` for
/// every other function, which the oracle classes from its body as before.
pub fn walks_into_return(data: &Data, d_nr: u32) -> Option<u16> {
    let def = data.def(d_nr);
    // After the scope pass the body may sit under its prelude (`returned_walk`).
    let bl = match def.code().unspan() {
        Value::Block(bl) => bl,
        Value::Insert(ops) => match ops.split_last() {
            Some((last, prelude))
                if prelude.iter().all(
                    |p| matches!(p.unspan(), Value::Set(_, r) if matches!(r.unspan(), Value::Null)),
                ) =>
            {
                match last.unspan() {
                    Value::Block(bl) => bl,
                    _ => return None,
                }
            }
            _ => return None,
        },
        _ => return None,
    };
    let t = match bl.operators.last()?.unspan() {
        Value::Var(t) => *t,
        Value::Return(r) => match r.unspan() {
            Value::Var(t) => *t,
            _ => return None,
        },
        _ => return None,
    };
    let vars = def.variables();
    if vars.is_argument(t) || def.returned().depend().is_empty() {
        return None;
    }
    let p = walk_view_of_argument(&bl.operators, vars, data, t)?;
    let name = vars.name(p);
    def.returned()
        .depend()
        .iter()
        .any(|&a| {
            def.attributes()
                .get(a as usize)
                .is_some_and(|at| at.name == name)
        })
        .then_some(p)
}

/// `@FR-O-Move` with `@FR-R-CopyView`'s walk clause — the parameter a function's tail local
/// `t` is a walking view of, where the walk clause admits `t` once its tail exit is set aside
/// and every source of the walk is that one parameter.  The return then borrows the parameter
/// and the callee copies nothing; `None` keeps the copy into the return buffer.  `body` is the
/// function's statements as the parser holds them.
pub fn walk_view_of_argument(body: &[Value], vars: &Function, data: &Data, t: u16) -> Option<u16> {
    if !crate::keys::copy_view_enabled()
        || !crate::keys::copy_view_walk_enabled()
        || vars.is_argument(t)
        || walk_record(vars.tp(t)).is_none()
    {
        return None;
    }
    // A cheap screen before the body is cloned: some set of `t` binds a parameter.
    let mut binds_argument = false;
    for s in body {
        s.walk(&mut |n| {
            if let Value::Set(x, rhs) = n
                && *x == t
                && bind_source(rhs, vars, data).is_some_and(|a| vars.is_argument(a))
            {
                binds_argument = true;
            }
        });
    }
    if !binds_argument {
        return None;
    }
    let mut exits = false;
    for s in &body[..body.len().saturating_sub(1)] {
        s.walk(&mut |n| exits |= matches!(n, Value::Return(_)));
    }
    if exits {
        return None;
    }
    let code = Value::Block(Box::new(crate::data::Block {
        name: "walk view",
        operators: body.to_vec(),
        result: Type::Void,
        scope: 0,
        var_size: 0,
    }));
    let stripped = without_tail_exit(&code, t)?;
    let frees = crate::const_fn::free_ops(data);
    let (_, sources, _) = walk_verdict(&stripped, vars, data, t, &frees).ok()?;
    let p = sources[0];
    (sources.iter().all(|&s| s == p)
        && vars.is_argument(p)
        && !matches!(vars.tp(p), Type::RefVar(_)))
    .then_some(p)
}

#[expect(
    clippy::too_many_arguments,
    reason = "the walk's admission, handed over whole"
)]
fn apply_walk(
    code: &mut Value,
    data: &mut Data,
    d_nr: u32,
    frees: &[u32],
    t: u16,
    rd: u32,
    sources: &[u16],
    steps: &[u16],
) {
    let get_field = data.def_nr("OpGetField");
    let tp_nr = i32::from(data.def(rd).known_type());
    fn binds(n: &mut Value, t: u16, get_field: u32, tp_nr: i32) {
        if let Value::Set(x, rhs) = n.unspan_mut()
            && *x == t
            && let Value::Var(a) = rhs.unspan()
        {
            let a = *a;
            **rhs = Value::Call(
                get_field,
                vec![Value::Var(a), Value::Int(0), Value::Int(tp_nr)],
            );
            return;
        }
        n.for_each_child_mut(&mut |c| binds(c, t, get_field, tp_nr));
    }
    binds(code, t, get_field, tp_nr);
    let views: Vec<u16> = std::iter::once(t).chain(steps.iter().copied()).collect();
    for &v in &views {
        if let Some(w) = data.def(d_nr).variables().owner_witness(v) {
            strip_mentions(code, w);
        }
    }
    let dead: HashSet<u16> = views.iter().copied().collect();
    strip(code, &dead, frees);
    let vars = &mut data.definitions[d_nr as usize].variables;
    let deps = Deps::frame(sources.to_vec());
    for &v in &views {
        let tp = match vars.tp(v) {
            Type::Optional(inner) => Type::Optional(Box::new(inner.with_deps(&deps))),
            other => other.with_deps(&deps),
        };
        vars.set_type(v, tp);
        vars.set_skip_free(v);
        vars.clear_owner_witness(v);
    }
}

/// Remove every statement that is ABOUT the witness `w`: a set of it, a free of it, an `if`
/// whose condition tests it, and an insert made of nothing else.  A statement that only
/// contains such a statement deeper keeps everything else.
fn strip_mentions(n: &mut Value, w: u16) {
    fn names_w(v: &Value, w: u16) -> bool {
        let mut hit = false;
        v.walk(&mut |x| {
            if matches!(x, Value::Var(y) if *y == w) {
                hit = true;
            }
        });
        hit
    }
    fn about(op: &Value, w: u16) -> bool {
        match op.unspan() {
            Value::Set(y, _) => *y == w,
            Value::Call(_, args) => args
                .first()
                .is_some_and(|a| matches!(a.unspan(), Value::Var(y) if *y == w)),
            Value::If(cond, _, _) => names_w(cond, w),
            Value::Insert(ls) => !ls.is_empty() && ls.iter().all(|o| about(o, w)),
            _ => false,
        }
    }
    if let Value::Block(bl) | Value::Loop(bl) = n.unspan_mut() {
        bl.operators.retain(|op| !about(op, w));
    }
    if let Value::Insert(ls) = n.unspan_mut() {
        ls.retain(|op| !about(op, w));
    }
    n.for_each_child_mut(&mut |c| strip_mentions(c, w));
}
