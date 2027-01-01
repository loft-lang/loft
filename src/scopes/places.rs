// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! The PLACE a value reads: the container variable and the field offset a view or an argument
//! names, and whether two places name the same storage.  The view walk, the disturbance analysis
//! and the reshape refusals all ask their questions in these terms.

use super::disturbance::ContainerAt;
use crate::data::{Data, Value};
use crate::variables::Function;

/// The PLACE an element/field read ultimately reads out of — the one home is
/// [`crate::use_analysis::projection_container_place`], which carries both the variant-check
/// peel a struct-enum payload projection needs and the field OFFSET that tells `w.a` from
/// `w.b`.  This wrapper exists so the view walk reads it by the name the walk talks about.
pub(super) fn base_container_place(value: &Value, data: &Data) -> Option<(u16, u32)> {
    crate::use_analysis::projection_container_place(data, value)
}

/// The offset of a place that is a whole VARIABLE rather than one of its fields — and the
/// wildcard on both sides of a match, since disturbing a variable ends every place in it.
use crate::use_analysis::ANY_FIELD;

/// The LITERAL key arguments of an `OpGetRecord`, or `None` when any of them is computed.
///
/// `OpGetRecord(coll, type, nkeys, k1, …)` is the one lowering a keyed POINT lookup takes, on
/// every keyed kind, so both sides of the question below read their key through this: the VIEW
/// (`c = &h[30]` binds one) and the REMOVAL (`h[10] = null` carries one inside the
/// `OpHashRemove`'s own argument).  One reader, so the two cannot disagree about what a key is.
///
/// `None` is the CONSERVATIVE answer and is returned for anything that is not a bare literal —
/// a variable, an expression, a call.  Nothing downstream may read `None` as "different keys".
pub(super) fn get_record_literal_keys(value: &Value, data: &Data) -> Option<Vec<Value>> {
    let Value::Call(d, args) = value.unspan() else {
        return None;
    };
    if data.def(*d).name() != "OpGetRecord" {
        return None;
    }
    let n = match args.get(2).map(Value::unspan) {
        Some(Value::Int(n)) if *n >= 0 => *n as usize,
        _ => return None,
    };
    let mut keys = Vec::with_capacity(n);
    for k in args.iter().skip(3).take(n) {
        match k.unspan() {
            v @ (Value::Int(_) | Value::Text(_)) => keys.push(v.clone()),
            _ => return None,
        }
    }
    (keys.len() == n && n > 0).then_some(keys)
}

/// Do a view's place and a disturbance's place name the same storage?  Equal offsets, or
/// either side naming the whole variable.
pub fn same_place(view: (u16, u32), disturbed: (u16, u32)) -> bool {
    view.0 == disturbed.0
        && (view.1 == disturbed.1 || view.1 == ANY_FIELD || disturbed.1 == ANY_FIELD)
}

/// The PLACE the value of a `Set` VIEWS — the container variable and the field offset inside
/// it — for a plain projection ([`base_container_place`]), through a BRANCH to the place its
/// arms project from, and through a value BLOCK to the place its tail names.
///
/// `x = if k > 0 { h.inner } else { mk(0) }` is a view of `h` on the arm that projects and a
/// fresh value on the other, and asked only of the whole `If` it named no container at all — so
/// a later `h = …` disturbed nothing, and the binding kept reading the container it no longer
/// belongs to (measured on both backends, on a struct tail and a collection one).
///
/// Arms that MINT are ignored rather than disqualifying: one arm viewing is enough for the
/// binding to be a view on some run, and this is a per-binding fact.  Two arms viewing
/// DIFFERENT containers name none — there is no single place to be disturbed.  Two arms viewing
/// different FIELDS of one container name the whole variable, since either place can be the
/// one a disturbance ends.
///
/// **A block's tail may NAME a temp the block itself bound**, and that name views nothing on
/// its own.  A `??` discharge is the shape that matters: it hoists a non-trivial subject into a
/// temp and its tail `if` hands that temp back on the present path, so `c = v[1] ?? Box{n:0}`
/// reached this as an `if` whose arms are a bare `Var` and a fresh mint — two names, neither a
/// projection, so no container at all.  The binding stayed a live alias of position 1 across a
/// `remove` that renumbered it, reading another element's value and writing back into the
/// container, where the plain spelling materialises and says so (both backends).
/// Resolving a tail name through the block's OWN bindings covers `??`, `?? return` and a
/// `match` subject in one step, because it matches the notion — a name standing for a value
/// computed here — rather than any one lowering's spelling of it.
///
/// Only a binding the block MAKES is resolved, never a bare variable the block merely mentions:
/// a discharge whose subject is already a variable lowers to a plain `if` with a `Var` arm and
/// no hoist, and reading that as a projection base is the misreading
/// [`crate::use_analysis::variant_check_subject`] documents at length.
///
/// ⚠ Read ONLY by the walk that NAMES the views to materialise, never by the deps strip.  The
/// strip makes a binding an owner, and for a branch- or block-valued right-hand side the
/// emitters have no copy to pair with that — `container_element_base` answers `None` for an
/// `If` — so a binding stripped here would own a store it only views and free the CONTAINER's
/// at scope exit (measured, and measured again for the discharge block, where
/// the advice then asserts a guarantee the emitters do not deliver).  What supplies the copy
/// instead is per ARM: [`Scopes::arm_bind`] gives a projecting arm — and a discharge hoist the
/// arm hands back — its own temp once this has named the binding, which is `@FR-O-Complete`'s
/// per-path fact rather than one verdict for the whole `Set`.
///
/// Deliberately NOT folded into [`crate::use_analysis::projection_container_place`], which the
/// ownership oracle and both emitters read: peeling an arbitrary `if` there would claim `a?` on
/// a nullable parameter, whose lowering is an `if` with a `Var` arm, and answer `Borrowed` for
/// a value the callee minted.
///
/// With each place's DEPTH — the element reads between the viewed value
/// and its root ([`crate::use_analysis::view_source_place_depth`]).  A place two arms reach at
/// different depths keeps the DEEPER one: a disturbance ends a view deeper than its container,
/// so the deeper reading is the one that is ended by more.
pub(crate) fn value_view_places_depth(
    value: &Value,
    data: &Data,
    function: &Function,
) -> Vec<((u16, u32), u8)> {
    let mut out = Vec::new();
    view_place_in(value, data, function, &[], 0, &mut out);
    out
}

/// [`value_view_place`] with the bindings a surrounding value block made in scope, and a depth
/// bound so a self-referential binding (`Set(x, Var(x))`) cannot walk forever.
///
/// The fallback is [`crate::use_analysis::view_source_place`] — [`base_container_place`]
/// counting a NULLABLE element read as the projection it is, which is what a discharged `v[i]`
/// arrives as.  Its own `None` means *"this value is not read out of a place a disturbance can
/// name"* — a literal, a mint, a call.  That is the safe answer here in both directions: an
/// unnamed value is not materialised, so a shape this cannot read keeps the aliasing it has
/// today rather than gaining a copy nothing asked for.
#[expect(clippy::too_many_lines, reason = "walks every place-bearing IR arm")]
fn view_place_in<'a>(
    value: &'a Value,
    data: &Data,
    function: &Function,
    env: &[(u16, &'a Value)],
    depth: u32,
    out: &mut Vec<((u16, u32), u8)>,
) {
    // Bounded on both axes: the depth stops a self-referential binding (`Set(x, Var(x))`) from
    // walking forever, and the width stops a deeply nested branch from making the open-view
    // frame grow with the number of arms rather than with the number of bindings.
    if depth > 16 || out.len() >= 8 {
        return;
    }
    match value.unspan() {
        // BOTH arms, not their intersection.  A binding whose arms project from DIFFERENT
        // containers is a view of each on the path that takes it, and either being disturbed
        // ends it — asked for one answer this arm said `None`, so `c = if k { w[0] } else
        // { v[1] } ; v.remove(0)` kept reading the container it no longer belongs to, on both
        // backends and in silence.  A view is recorded once per place it
        // can name, which the open-view frame already holds as one entry per pair, so nothing
        // downstream had to learn a new shape.
        //
        // Two arms naming the same container at DIFFERENT fields stay two places rather than
        // collapsing to `ANY_FIELD`: `@FR-B-Disturb` ends a place, and a disturbance of a third
        // field of that container ends neither of them.
        Value::If(_, t, e) => {
            view_place_in(t, data, function, env, depth + 1, out);
            view_place_in(e, data, function, env, depth + 1, out);
        }
        Value::Block(_) if Value::place_ref_call_inner(value).is_some() => {
            view_place_in(
                Value::place_ref_call_inner(value).unwrap(),
                data,
                function,
                env,
                depth + 1,
                out,
            );
        }
        Value::Block(b) => block_tail_place(&b.operators, data, function, env, depth, out),
        Value::Insert(ops) => block_tail_place(ops, data, function, env, depth, out),
        Value::Var(x) => {
            if let Some(places) = function.loop_step_view_places(*x) {
                for &(place, elems) in places {
                    match out.iter_mut().find(|(p, _)| *p == place) {
                        Some((_, d)) => *d = (*d).max(elems),
                        None => out.push((place, elems)),
                    }
                }
            } else if let Some((_, bound)) = env.iter().rev().find(|(v, _)| v == x) {
                view_place_in(bound, data, function, env, depth + 1, out);
            }
        }
        Value::Call(d, args)
            if (*d as usize) < data.definitions.len()
                && data.def(*d).name() == "OpVarRef"
                && matches!(args.as_slice(), [Value::Var(_)]) =>
        {
            view_place_in(&args[0], data, function, env, depth + 1, out);
        }
        // @FR-B-RefType-Return — a call through a `fn(...) -> &T` value views whichever candidate
        // argument(s) the function type's return deps name.
        Value::CallRef(_, args) if answers_a_place(data, function, value) => {
            for arg in args {
                if let Some((place, at)) = call_arg_at(arg, data)
                    && !function.is_hidden_container(place.0)
                {
                    let elems = at.depth.max(1);
                    match out.iter_mut().find(|(p, _)| *p == place) {
                        Some((_, d)) => *d = (*d).max(elems),
                        None => out.push((place, elems)),
                    }
                }
            }
        }
        // @FR-B-RefType-Return — a `-> &T` call whose body branches across multiple fields of its
        // parameter (`if pick_a { t.a[0] } else { t.b[0] }`) records EACH field place separately,
        // rather than collapsing to `ANY_FIELD` or dropping to none.
        Value::Call(d_nr, args)
            if (*d_nr as usize) < data.definitions.len() && data.def(*d_nr).returned_ref =>
        {
            let p = crate::use_analysis::returned_param(data.def(*d_nr));
            if let Some(arg) = args.get(p as usize)
                && let Some((base_place, base_at)) = call_arg_at(arg, data)
                && !function.is_hidden_container(base_place.0)
            {
                let callee_places = crate::use_analysis::callee_return_places(data, *d_nr, true, 0);
                if callee_places.is_empty() {
                    let d_el = base_at.depth.max(1);
                    match out.iter_mut().find(|(pl, _)| *pl == base_place) {
                        Some((_, d)) => *d = (*d).max(d_el),
                        None => out.push((base_place, d_el)),
                    }
                } else {
                    let slot_place = data.is_slot_place_return(*d_nr);
                    for (cf, cel, cidx, _) in callee_places {
                        let eff_depth = if slot_place && cf == ANY_FIELD {
                            cel.max(1)
                        } else {
                            cel
                        };
                        let (composed, cat) = compose_param_at(
                            base_place,
                            base_at,
                            cf,
                            ContainerAt::at(eff_depth, cidx),
                        );
                        match out.iter_mut().find(|(pl, _)| *pl == composed) {
                            Some((_, d)) => *d = (*d).max(cat.depth),
                            None => out.push((composed, cat.depth)),
                        }
                    }
                }
            }
        }
        // A place inside a COMPILER-GENERATED container is not a place any disturbance can
        // name, so it is a MINT for this question rather than a view.  A vector literal is
        // the shape that matters: it lowers to a hidden `__vdb_N` backing local and reads its
        // own store back out of it (`vv = OpGetField(__vdb_2, 0, …)`), which is a projection
        // by every structural test.  Counted as a view it made the `[]` arm of
        // `b = if … { d.tiles.proto } else { [] }` name a SECOND container, and two arms
        // naming different containers name none — so the whole binding stopped being a view.
        // `@FR-B-Disturb` is about places the author can disturb, and
        // nothing in the program can reassign a `__vdb_N`; `Self::resolve_view_root` stops at
        // one for the same reason and says so.  A compiler temp holding a BORROWED vector —
        // its deps name a place, as a `match` subject's `_match_subj_N = o.items` does — is a
        // view itself, and a capture read out of it is a view of that place
        // (`@FR-P-Cap-View`).  Only a vector: a record temp of the `&`-walk lowering borrows
        // too, and naming its places would refuse writes no program made through a view.
        other => {
            // A read rooted at a temp the surrounding block bound (the tag read of a nullable
            // slot, `Parser::emit_nullable_slot_read`; a `match` payload binding,
            // `_mv_<field>_N`) views what that binding views, the
            // read's own element hops added below it.  `LOFT_NO_TEMP_VIEW_PLACE=1` leaves such
            // a read naming no place.
            if let Some(((c, _), elems)) = crate::use_analysis::view_source_place_depth(data, other)
                && function.is_compiler_generated(c)
                && !crate::env_once!(std::env::var_os("LOFT_NO_TEMP_VIEW_PLACE").is_some())
                && let Some((_, bound)) = env.iter().rev().find(|(v, _)| *v == c)
            {
                let mut inner = Vec::new();
                view_place_in(bound, data, function, env, depth + 1, &mut inner);
                for (place, d) in inner {
                    let d = d.saturating_add(elems);
                    match out.iter_mut().find(|(p, _)| *p == place) {
                        Some((_, e)) => *e = (*e).max(d),
                        None => out.push((place, d)),
                    }
                }
                return;
            }
            if let Some((place, elems)) = crate::use_analysis::view_source_place_depth(data, other)
                .filter(|((c, _), _)| {
                    // `@FR-P-Cap-View` — a match capture is a view the author named: a read
                    // rooted at one (`inner` out of a capture `e`) views a place inside it, and
                    // the walk resolves the capture on to the subject's place.  Dropped, a whole
                    // write of the subject from `inner` copied a released record (`null`).
                    !function.is_hidden_container(*c)
                        // The temp a pattern reads its subject from, where the subject is a
                        // place itself (`match v[0]! { B { k } => … }`, `if v[0]!.s is B { k }`):
                        // the walk resolves it on to that place.
                        || (is_subject_temp(function, *c)
                            && !function.tp(*c).depend().is_empty()
                            && super::capture_keep::enabled())
                        || (function.is_capture(*c)
                            && !crate::env_once!(
                                std::env::var_os("LOFT_NO_NESTED_CAPTURE_VIEW").is_some()
                            ))
                        || (matches!(function.tp(*c).base(), crate::data::Type::Vector(..))
                            && !function.tp(*c).depend().is_empty())
                        // `@FR-B-Copy` — a TUPLE the lowering made for the author's own: a
                        // destructure's copy of the tuple (`(d, x) = t`) or a parameter's
                        // shadow.  A member read off it is the author's projection, so a write
                        // through the binding takes the copy (loft#2880).
                        || (matches!(function.tp(*c).base(), crate::data::Type::Tuple(_))
                            && !crate::env_once!(
                                std::env::var_os("LOFT_NO_TUPLE_MEMBER_PLACE").is_some()
                            ))
                })
            {
                match out.iter_mut().find(|(p, _)| *p == place) {
                    Some((_, d)) => *d = (*d).max(elems),
                    None => out.push((place, elems)),
                }
            } else if crate::use_analysis::view_source_place_depth(data, other).is_none()
                && crate::use_analysis::choice_projection(data, other, true)
            {
                choice_places(other, data, function, env, depth, out);
            }
        }
    }
}

/// `@FR-B-View`, `@FR-B-Disturb` — the places a part of a CHOICE views (`(v[0] ?? d).inner`,
/// `(if c { a } else { b }).inner`): those the choice names, one per arm, with the projections
/// applied below each.  Unnamed, a removal from `v` or a write of `a` never reached the binding
/// and it read the record that moved into its place.
fn choice_places<'a>(
    value: &'a Value,
    data: &Data,
    function: &Function,
    env: &[(u16, &'a Value)],
    depth: u32,
    out: &mut Vec<((u16, u32), u8)>,
) {
    if depth > 16 {
        return;
    }
    if let Some(read) = crate::use_analysis::borrowing_unwrap(value) {
        choice_places(read, data, function, env, depth + 1, out);
        return;
    }
    let (d, args) = match value.unspan() {
        Value::Call(d, args) if crate::use_analysis::choice_projection(data, value, true) => {
            (d, args)
        }
        _ => {
            choice_arm_places(value, data, function, env, depth, out);
            return;
        }
    };
    let mut inner = Vec::new();
    choice_places(&args[0], data, function, env, depth + 1, &mut inner);
    let is_field = data.def(*d).name() == "OpGetField";
    let off = match args.get(1).map(Value::unspan) {
        Some(Value::Int(off)) if is_field => Some(*off as u32),
        _ => None,
    };
    for ((c, field), elems) in inner {
        let place = match off {
            Some(off) if elems == 0 => (c, add_offset(field, off)),
            _ => (c, field),
        };
        let elems = if is_field {
            elems
        } else {
            elems.saturating_add(1)
        };
        note_place(out, place, elems);
    }
}

/// The places the arms of a choice answer, for a projection below it.  [`view_place_in`] with a
/// whole LOCAL counted: `a` itself is no view of `a`, and a part read out of it is.
fn choice_arm_places<'a>(
    value: &'a Value,
    data: &Data,
    function: &Function,
    env: &[(u16, &'a Value)],
    depth: u32,
    out: &mut Vec<((u16, u32), u8)>,
) {
    if depth > 16 {
        return;
    }
    match value.unspan() {
        Value::If(_, t, e) if crate::use_analysis::variant_check_subject(data, t, e).is_none() => {
            choice_arm_places(t, data, function, env, depth + 1, out);
            choice_arm_places(e, data, function, env, depth + 1, out);
        }
        Value::Block(bl)
            if crate::use_analysis::borrowing_unwrap(value).is_none()
                && Value::place_ref_call_inner(value).is_none() =>
        {
            let mut inner: Vec<(u16, &'a Value)> = env.to_vec();
            for op in &bl.operators {
                if let Value::Set(v, val) = op.unspan() {
                    inner.push((*v, val.as_ref()));
                }
            }
            if let Some(tail) = bl.operators.last() {
                choice_arm_places(tail, data, function, &inner, depth + 1, out);
            }
        }
        Value::Var(x) if function.loop_step_view_places(*x).is_none() => {
            if let Some((_, bound)) = env.iter().rev().find(|(v, _)| v == x) {
                choice_arm_places(bound, data, function, env, depth + 1, out);
            } else if !function.is_hidden_container(*x) {
                note_place(out, (*x, ANY_FIELD), 0);
            }
        }
        _ => view_place_in(value, data, function, env, depth + 1, out),
    }
}

/// Is `v` the temp a `match` or an `is` reads its subject from?
pub(super) fn is_subject_temp(function: &Function, v: u16) -> bool {
    let label = function.label(v);
    label.starts_with("_match_subj") || label.starts_with("_is_subj")
}

/// Add a viewed place; one already there keeps the deeper of the two depths.
fn note_place(out: &mut Vec<((u16, u32), u8)>, place: (u16, u32), elems: u8) {
    match out.iter_mut().find(|(p, _)| *p == place) {
        Some((_, d)) => *d = (*d).max(elems),
        None => out.push((place, elems)),
    }
}

/// Is `v` a VIEW of a keyed collection that the materialise can copy with `OpReplaceKeyed`?
/// Two kinds: a `match`/`is` payload binding of a keyed field (`@FR-B-View`, the parser marks
/// it never-free as one), and a plain bind of a keyed projection the parser recorded as a
/// view (`Function::keyed_views`, `@FR-B-View-Depth`).  A one-level projection off an
/// owned base copies at the bind (`@FR-B-Copy`) and is neither.  Widening the view walk's type
/// list alone was measured unsound — the naming and the copy have to land together — which
/// is why both kinds are admitted through this one test, read by the walk and the copy alike.
pub(super) fn keyed_payload_view(function: &Function, v: u16) -> bool {
    crate::parser::vectors::is_keyed(function.tp(v))
        && (function.is_overwritten_view(v) || function.keyed_views.contains(&v))
}

fn block_tail_place<'a>(
    ops: &'a [Value],
    data: &Data,
    function: &Function,
    env: &[(u16, &'a Value)],
    depth: u32,
    out: &mut Vec<((u16, u32), u8)>,
) {
    let Some(tail) = ops
        .iter()
        .rev()
        .find(|o| !matches!(o.unspan(), Value::Line(_)))
    else {
        return;
    };
    let mut inner: Vec<(u16, &'a Value)> = env.to_vec();
    for op in ops {
        if let Value::Set(v, val) = op.unspan() {
            inner.push((*v, val.as_ref()));
        }
    }
    view_place_in(tail, data, function, &inner, depth + 1, out);
}

/// `@FR-B-RefType-Return` — is `value` a call that answers a place, of a function by its name or
/// of a function value?
pub(super) fn answers_a_place(data: &Data, function: &Function, value: &Value) -> bool {
    match value.unspan() {
        Value::Call(d, _) => data.def(*d).returned_ref,
        Value::CallRef(fv, _) => function
            .tp(*fv)
            .function_consts()
            .is_some_and(crate::data::ConstParams::ret_ref),
        _ => false,
    }
}

/// See through the `OpCreateStack` wrapper an argument passed to a `&` parameter carries.
///
/// A bare `Var` is returned unchanged, so a lowering change that stops wrapping cannot
/// silently lose the fact this is asked for.
pub(super) fn peel_stack_ref<'a>(arg: &'a Value, data: &Data) -> &'a Value {
    let inner = arg.unspan();
    if let Value::Call(cs, cargs) = inner
        && data.def(*cs).name() == "OpCreateStack"
        && let Some(first) = cargs.first()
    {
        return first.unspan();
    }
    inner
}

/// A container place a definition disturbs through one of its PARAMETERS: the parameter's
/// SLOT, and the field offset inside it (`ANY_FIELD` for the parameter itself).
///
/// The same `(var, field)` shape every other place in this file carries, read in the callee's
/// own numbering — argument slots lead the variable numbering, so the slot indexes both the
/// attribute list and the argument list at a call site.
pub type ParamPlace = (u16, u32);

/// Compose a place the CALLER handed down with a place the CALLEE disturbed inside it.
///
/// `base` is where the argument came from in the caller (`f(sc)` gives `(sc, ANY_FIELD)`,
/// `f(sc.els)` gives `(sc, off_els)`); `inner` is the field offset the callee disturbed
/// inside its parameter (`p.els += […]` gives `off_els`, `p += […]` on a `&vector` gives
/// `ANY_FIELD`).  When both name a field the offsets ADD — `f(o.inner)` with `p.els` is the
/// slot `off_inner + off_els` of `o`'s record — which is the answer
/// [`crate::use_analysis::projection_container_place`] gives the one-expression spelling
/// `o.inner.els`, so the caller's views and the callee's disturbance meet on one number.
/// Widening to `(o, off_inner)` instead would shake every view rooted at `o.inner`, siblings of
/// `els` included (loft#2161).
pub fn compose_param_place(base: (u16, u32), inner: u32) -> Option<ParamPlace> {
    Some((base.0, add_offset(base.1, inner)))
}

/// [`compose_param_place`] with where each container sits: the argument the caller passed
/// (`base`, `base_at`) and the container the callee disturbed inside its parameter (`inner`,
/// `inner_at`).  The answer is the place, depth and index the INLINED chain would resolve to
/// ([`crate::use_analysis::projection_place_depth`]), so a disturbance one frame down ends the
/// views the same statement written in the caller ends, and no others:
///
/// - the depth is the sum — `f(vv[0])` growing its `p` is a container one element read deep;
/// - the field is the root's run: the sum when `base` read no element (`base_at.depth == 0`, so
///   the callee's parameter sits inline in the caller's record), or `base.1` once `base` has
///   already crossed into a container element (`base_at.depth > 0`, where `inner` is an offset
///   inside the element's record rather than the root's);
/// - the index is the caller's when its argument read an element, else the callee's, read out
///   of the composed run.
pub fn compose_param_at(
    base: ParamPlace,
    base_at: ContainerAt,
    inner: u32,
    inner_at: ContainerAt,
) -> (ParamPlace, ContainerAt) {
    // @FR-B-Disturb, @FR-B-Ref-Reshape — match `use_analysis::place_return_walk` and
    // `ViewWalk::resolve_view_root`: once `base` crossed an element read, `inner` offsets the
    // element record, not the root container's record.
    let field = if base_at.depth == 0 {
        add_offset(base.1, inner)
    } else {
        base.1
    };
    let index = if base_at.depth > 0 {
        base_at.index
    } else {
        inner_at.index.map(|(run, i)| (add_offset(base.1, run), i))
    };
    (
        (base.0, field),
        ContainerAt {
            depth: base_at.depth.saturating_add(inner_at.depth),
            index,
            deepest: base_at.depth.saturating_add(inner_at.deepest),
        },
    )
}

/// The offset of a field `inner` read inside a place at offset `base` of the same record —
/// their sum, with [`ANY_FIELD`] on either side meaning *no field read there*.
///
/// One home for the arithmetic every composition of two places does: a struct member is laid
/// out inside its owner, so a field of a field is one slot of the root's record.
#[must_use]
pub fn add_offset(base: u32, inner: u32) -> u32 {
    match (base, inner) {
        (ANY_FIELD, off) | (off, ANY_FIELD) => off,
        (b, i) => b + i,
    }
}

/// The field of a text at `off` in the record at `field`: past an element read the field is the
/// collection's.
pub(super) fn text_field(field: u32, depth: u8, off: &Value) -> u32 {
    match off.unspan() {
        Value::Int(off) if depth == 0 => {
            u32::try_from(*off).map_or(field, |off| add_offset(field, off))
        }
        _ => field,
    }
}

/// Peel any `OpWalkVec(inner, _)` holder-tracking wrapper so container-place queries see the
/// underlying variable or field projection (`@FR-I-Position`, `@FR-I-Remove`).
pub(super) fn peel_walk_vec<'a>(mut arg: &'a Value, data: &Data) -> &'a Value {
    while let Value::Call(d, args) = arg.unspan()
        && (*d as usize) < data.definitions.len()
        && data.def(*d).name() == "OpWalkVec"
        && let Some(inner) = args.first()
    {
        arg = inner;
    }
    arg
}

/// The CONTAINER an op argument names, with the number of element reads between it and its
/// root variable — [`named_place`] with the depth `@FR-B-Disturb` needs to tell a container
/// INSIDE an element (`vv[0] += …`, depth 1) from the root one (`vv += …`, depth 0).
///
/// A bare variable is the whole of itself at depth 0; anything else is the one resolver's
/// answer, so a growth and the views it ends cannot disagree about what a place is.
pub fn named_place_depth(arg: &Value, data: &Data) -> Option<((u16, u32), u8)> {
    let arg = peel_walk_vec(arg, data);
    match arg.unspan() {
        Value::Var(c) => Some(((*c, ANY_FIELD), 0)),
        // `@FR-L-CapHeap` — so is a captured variable, named through the closure record.
        other => crate::use_analysis::captured_place(data, other)
            .map(|place| (place, 0))
            .or_else(|| crate::use_analysis::projection_place_depth(data, other)),
    }
}

/// The place a call ARGUMENT names in the frame that writes the call.
///
/// A bare variable names the whole of itself; a projection (`f(sc.els)`) names the field it
/// reads, through the same [`base_container_place`] the VIEW side uses — so the two cannot
/// disagree about what a place is. Anything else answers `None` and disturbs nothing, which is
/// the lower bound every other producer in this file keeps.
///
/// A projection passed to a `&` parameter arrives WRAPPED: the argument is an `Insert` holding
/// the temp's own `Set` and then `OpCreateStack(temp)`, so the place is one indirection away
/// and the block carries the binding that resolves it. Read here rather than from walk state
/// because the binding travels with the argument — there is no ordering to get wrong.
pub fn call_arg_place(arg: &Value, data: &Data) -> Option<ParamPlace> {
    call_arg_at(arg, data).map(|(place, _)| place)
}

/// [`call_arg_place`] with where the argument sits ([`ContainerAt`]): `f(vv[0])` hands the
/// callee a container one element read below `vv`, and a disturbance the callee makes at its
/// own depth 0 is a disturbance at depth 1 here — the same answer `vv[0] += …` written inline
/// gives, so a call cannot end the views `a = vv[1]` or `a = vv[0]` the inline spelling spares.
pub fn call_arg_at(arg: &Value, data: &Data) -> Option<(ParamPlace, ContainerAt)> {
    let at = |v: &Value, depth: u8| {
        ContainerAt::at(depth, crate::use_analysis::root_element_index(data, v))
    };
    if let Value::Insert(ops) = arg.unspan() {
        let found = call_arg_at(ops.last()?, data)?;
        if found.0.1 != ANY_FIELD {
            return Some(found);
        }
        // The temp names a place only where this block is what bound it; otherwise the temp
        // itself is the place, which is what a caller-local container passed down is.
        for op in ops {
            if let Value::Set(t, rhs) = op.unspan()
                && *t == found.0.0
            {
                // `@FR-L-CapHeap` — or a captured variable, whole.
                let (place, depth) = crate::use_analysis::captured_place(data, rhs)
                    .map(|place| (place, 0))
                    .or_else(|| crate::use_analysis::projection_place_depth(data, rhs))?;
                return Some((place, at(rhs, depth)));
            }
        }
        return Some(found);
    }
    let v = peel_stack_ref(arg, data);
    // @FR-B-Disturb, @FR-B-Ref-Reshape — a `!`-unwrapped element argument (`f(g.rows[0]!)`)
    // lowers to `{#ncr _ncr = OpGetVectorNullable(...); if !_ncr panic; _ncr }`, which hands the
    // callee the same element place `f(g.rows[0])` does on the surviving path.
    if let Value::Block(bl) = v
        && bl.name == "ncr"
        && let [Value::Set(tmp, rhs), test, tail] = bl.operators.as_slice()
        && matches!(test.unspan(), Value::If(_, _, e) if matches!(e.unspan(), Value::Null))
        && matches!(tail.unspan(), Value::Var(tv) if tv == tmp)
        && let Some((place, depth)) = crate::use_analysis::view_source_place_depth(data, rhs)
    {
        return Some((place, at(rhs, depth)));
    }
    let (place, depth) = named_place_depth(v, data)?;
    Some((place, at(v, depth)))
}
