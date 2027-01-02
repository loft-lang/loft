// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! Call ARGUMENTS: `scan_args` gives an inline-built or call-minted argument an owner, binds a
//! borrowed argument to the store it reads, and writes a `&` argument back.

use super::Scopes;
use super::link_keep::moves_through_a_name;
use super::link_reaim::callee_appends_only;
use super::places::call_arg_at;
use crate::data::{Data, Deps, Type, Value, v_set};
use crate::parser::place_follow::FOLLOWED;
use crate::variables::Function;
use std::collections::HashMap;

/// The function each function value of a body holds, `u32::MAX` for more than one.
pub(super) type FnTargets = crate::fxhash::FxHashMap<u16, u32>;

/// What an argument LIFTED into a `__lift_N` temp borrows — the deps its type must carry.
///
/// A lift temp holds a value the caller reads out of something it does not own: an element
/// of a container, a field of a record, the surviving arm of a `??`.  Typed without deps it
/// reads as the OWNER of that store and `get_free_vars` emits a scope-exit `OpFreeRef` for
/// it — releasing a container the caller still names.  Where the container is a local of the
/// same frame the bogus free lands on a store that was dying anyway and nothing reports it;
/// where it OUTLIVES the frame (a parameter, a global) the next allocation recycles the
/// record and the container reads back as another type's bytes.
///
/// So the temp borrows what the value borrows.  The walk bottoms out at:
/// * a plain `Var` — the chain reads out of that local's store;
/// * a `TupleGet` — out of the tuple's;
/// * a BLOCK, whose `result` type already carries the deps the parser derived for it (a
///   `??` lowers to one, and its type names the container the surviving arm reads);
/// * an `If`, where either arm can be the value, so the deps are the union.
///
/// `None` where none of those is reached — a value whose source cannot be named must not be
/// bound at all.  The caller then leaves the argument as it was, which costs the leak that
/// is already there; a temp typed as an owner of somebody else's store costs a
/// use-after-free, and a leak is the better of those two.
fn lift_view_deps(arg: &Value, data: &Data) -> Option<Vec<u16>> {
    match arg.unspan() {
        Value::Var(v) => Some(vec![*v]),
        Value::TupleGet(base, _) => Some(vec![*base]),
        Value::Block(bl) => {
            let d = bl.result.depend();
            if d.is_empty() { None } else { Some(d) }
        }
        Value::If(_, then_v, else_v) => {
            let mut d = lift_view_deps(then_v, data)?;
            for x in lift_view_deps(else_v, data)? {
                if !d.contains(&x) {
                    d.push(x);
                }
            }
            Some(d)
        }
        Value::Call(d_nr, cargs) if crate::use_analysis::is_projection_op(data, *d_nr) => {
            lift_view_deps(cargs.first()?, data)
        }
        // A stored `reference<T>` read (`g.b`) borrows what its holder borrows, as the named
        // `bb = g.b` does (`ref(B)["g"]`).  Its value is the link itself, so the temp is the one
        // name holding the LINKED store — the witness a call that may answer this argument needs,
        // since that record's home is the linked store and never `g`'s (`@FR-H-RefHome`,
        // loft#2916).  Left unnamed, the oracle's projection arm named `g`, and the bind adopted
        // and freed the linked record.  `LOFT_NO_LINK_ARG_LIFT=1` leaves it unnamed.
        Value::Call(d_nr, cargs)
            if data.def(*d_nr).name() == "OpGetDbRef"
                && !crate::env_once!(std::env::var_os("LOFT_NO_LINK_ARG_LIFT").is_some()) =>
        {
            lift_view_deps(cargs.first()?, data)
        }
        // A call whose answer lies in the hidden return buffer its caller passes (`n_none(
        // __ref_1)`: every dep of its return names that buffer parameter): its value is in that
        // buffer's store, which the caller owns and frees, so the temp borrows the buffer.  Left
        // unnamed, the outer call's copy kept no source-free, and a fresh answer of the outer
        // callee leaked once per call (`fn first(v) -> R { v[0]? }` called as `first(f())`).
        // `LOFT_NO_RETBUF_ARG_LIFT=1` leaves such an argument unnamed again.
        Value::Call(d_nr, cargs)
            if !crate::env_once!(std::env::var_os("LOFT_NO_RETBUF_ARG_LIFT").is_some()) =>
        {
            let def = data.def(*d_nr);
            let buf = def.hidden_return_buffer_attr()?;
            let deps = def.returned().heap_dep()?;
            let only_buffer = !deps.is_empty()
                && deps.iter().all(|&d| {
                    matches!(crate::data::DepEntry::decode(d), crate::data::DepEntry::Attr(a)
                        if a as usize == buf)
                });
            match cargs.get(buf).map(Value::unspan) {
                Some(Value::Var(b)) if only_buffer => Some(vec![*b]),
                _ => None,
            }
        }
        // Any other value makes or reads a store this walk cannot name, and is not bound.
        _ => None,
    }
}

/// May evaluating `v` write variable `x`: an assignment of it, a call through a function value,
/// or `x` handed to a parameter that does not take a `text` by value — a `&` parameter, or an
/// operator's stack position (`OpAppendText(pos, …)`)?
pub(crate) fn writes_var(v: &Value, x: u16, data: &Data) -> bool {
    v.any_node(&mut |n| match n {
        Value::Set(y, _) => *y == x,
        Value::CallRef(..) => true,
        // The release of `x` on a way out is no write: nothing reads `x` after it.
        Value::Call(d, args)
            if (*d as usize) < data.definitions.len() && data.def(*d).name() != "OpFreeText" =>
        {
            let def = data.def(*d);
            args.iter().enumerate().any(|(k, a)| {
                matches!(a.unspan(), Value::Var(y) if *y == x)
                    && !def
                        .attributes
                        .get(k)
                        .is_some_and(|p| matches!(p.typedef.base(), Type::Text(_)))
            })
        }
        _ => false,
    })
}

/// Is `o` the place of text variable `x` as a `&` argument: its link (`OpCreateStack(x)`), or
/// `x` itself where `x` is a `&text` handed on?
fn names_place_of(operand: &Value, var: u16, data: &Data) -> bool {
    match operand.unspan() {
        Value::Var(named) => *named == var,
        Value::Call(op, args) => {
            data.def(*op).name() == "OpCreateStack"
                && matches!(args.first().map(Value::unspan), Some(Value::Var(named)) if *named == var)
        }
        _ => false,
    }
}

/// Can evaluating `v` change the CONTENTS of vector variable `x` (`@FR-E-Left`)?
/// A rebind of `x`; a closure call (it may hold `x`); an operator that mutates the vector in
/// its first argument, or a field / element write (`OpSet*`) whose target is reached from `x`;
/// and a call of a function handed `x` (or its `&`, `OpCreateStack(x)`) at a parameter that
/// is not `const` and that the function may write — a `&` parameter always, a native (no loft
/// body to read) always, and a loft body when IT writes that parameter by this same test
/// (`len(self: vector)` reads, so `v[len(v) - 1]` is no write; a plain vector parameter is the
/// caller's store, so a body that pushes onto one is).  An operator outside the list only
/// READS its vector (`OpLengthVector`, `OpGetVector`, the comparisons): that is the claim the
/// fallback makes.  A call chain deeper than [`WRITES_DEPTH`] answers yes: a copy is never
/// wrong, only slower.
pub(crate) fn writes_vector(v: &Value, x: u16, data: &Data) -> bool {
    writes_vector_at(v, x, data, 0)
}

const WRITES_DEPTH: u8 = 6;

/// The operators that write the vector their first argument names.
pub(super) const VECTOR_MUTATORS: &[&str] = &[
    "OpClearVector",
    "OpRemoveVector",
    "OpKeepVectorRange",
    "OpPrependVector",
    "OpInsertVector",
    "OpAppendVector",
    "OpSliceVector",
    "OpAdoptVector",
    "OpReplaceVector",
    "OpMoveVector",
    "OpPreAllocVector",
    "OpReserveVector",
];

fn writes_vector_at(v: &Value, x: u16, data: &Data, depth: u8) -> bool {
    // A write TARGET reached from `x`: `x` itself or a projection chain rooted in it.
    fn names(a: &Value, x: u16) -> bool {
        a.any_node(&mut |n| matches!(n, Value::Var(y) if *y == x))
    }
    // The vector itself handed to a call: `x`, or its `&` (`OpCreateStack(x)`).  An element
    // value (`f(v[0])`) is not the vector.
    fn hands(a: &Value, x: u16, data: &Data) -> bool {
        match a.unspan() {
            Value::Var(y) => *y == x,
            Value::Call(d, inner) => {
                data.def(*d).name() == "OpCreateStack"
                    && matches!(inner.first().map(Value::unspan), Some(Value::Var(y)) if *y == x)
            }
            _ => false,
        }
    }
    v.any_node(&mut |n| match n {
        Value::Set(y, _) => *y == x,
        Value::CallRef(..) => true,
        Value::Call(d, args) if (*d as usize) < data.definitions.len() => {
            let def = data.def(*d);
            let name = def.name();
            if name.starts_with("Op") {
                (VECTOR_MUTATORS.contains(&name) || name.starts_with("OpSet"))
                    && args.first().is_some_and(|a| names(a, x))
                    || (name == "OpMoveVector" && args.get(1).is_some_and(|a| names(a, x)))
            } else {
                args.iter().enumerate().any(|(k, a)| {
                    hands(a, x, data)
                        && def.attributes.get(k).is_none_or(|p| {
                            !p.constant
                                && (matches!(p.typedef.base(), Type::RefVar(_))
                                    || u16::try_from(k).map_or(true, |kv| {
                                        callee_writes_vector(data, *d, kv, depth + 1)
                                    }))
                        })
                })
            }
        }
        _ => false,
    })
}

/// Does callee `d` write the vector its parameter `k` holds, asked `depth` calls down from the
/// append?  Past [`WRITES_DEPTH`], and for a callee with no body, it may.  A callee placed from
/// its header answers as its body did where it was compiled (`FACT_VECTOR_WRITES`, @PLN249
/// B10), at the same depth: the walk below it stops at the same bound.
fn callee_writes_vector(data: &Data, d: u32, k: u16, depth: u8) -> bool {
    if scalar_param(data, d, k) {
        return false;
    }
    if depth > WRITES_DEPTH {
        return true;
    }
    if let Some(answer) = crate::scopes::placed_fact(data, d, crate::scopes::FACT_VECTOR_WRITES) {
        let want = format!("{k}:");
        return answer.is_some_and(|a| {
            a.split(' ').any(|t| {
                t.strip_prefix(want.as_str())
                    .is_some_and(|ds| ds.bytes().any(|b| b == b'0' + depth))
            })
        });
    }
    let code = data.body(d).code();
    matches!(code, Value::Null) || writes_vector_at(code, k, data, depth)
}

/// Is parameter `k` of `d` a scalar?  A scalar holds no vector, so no call writes one through
/// it, whatever the walk's bound would answer; asked first, the header's fact stays silent on
/// it and a body that starts handing it on leaves its file's `@api` alone.
fn scalar_param(data: &Data, d: u32, k: u16) -> bool {
    data.def(d)
        .attributes
        .get(usize::from(k))
        .is_some_and(|p| crate::data::is_scalar(&p.typedef))
}

/// The answer a header carries for `d` (`FACT_VECTOR_WRITES`): each parameter `k` the body
/// writes the vector of at some depth, as `k:<depths>`, each depth from 1 to [`WRITES_DEPTH`]
/// at which [`callee_writes_vector`] answers yes.
pub(crate) fn vector_writes_fact(data: &Data, d: u32) -> Option<String> {
    let code = data.body(d).code();
    if matches!(code, Value::Null) {
        return None;
    }
    let n = u16::try_from(data.def(d).attributes.len()).unwrap_or(0);
    let mut out = Vec::new();
    for k in (0..n).filter(|&k| !scalar_param(data, d, k)) {
        let depths: String = (1..=WRITES_DEPTH)
            .filter(|&t| writes_vector_at(code, k, data, t))
            .map(|t| char::from(b'0' + t))
            .collect();
        if !depths.is_empty() {
            out.push(format!("{k}:{depths}"));
        }
    }
    (!out.is_empty()).then(|| out.join(" "))
}

/// The element calls a write can take as its PLACE, and that pass the place on to their first
/// argument: an element of a vector (`OpGetVector`, `OpVectorRef` and their nullable forms) and
/// a field of a record (`OpGetField`).
const PLACE_PROJECTIONS: &[&str] = &[
    "OpGetVector",
    "OpGetVectorNullable",
    "OpVectorRef",
    "OpVectorRefNullable",
    "OpGetField",
];

/// The variable a place's projection chain starts at (`v` in `OpGetVector(OpGetField(v, …), …)`),
/// `None` for a place rooted anywhere else (a call's result, a block).
fn place_root(place: &Value, data: &Data) -> Option<u16> {
    match place.unspan() {
        Value::Var(v) => Some(*v),
        Value::Call(d, args)
            if (*d as usize) < data.definitions.len()
                && PLACE_PROJECTIONS.contains(&data.def(*d).name()) =>
        {
            place_root(args.first()?, data)
        }
        _ => None,
    }
}

/// Does the address of `place` lie in a list's record: a path with an element step in it, the
/// `!` or `?` of one, or the place a `-> &T` call answers?
pub(super) fn lies_in_a_list(place: &Value, data: &Data) -> bool {
    match place.unspan() {
        Value::Call(d, args) => {
            place_call_repeats(data, *d)
                || crate::use_analysis::names_a_place(data, *d)
                    && (!matches!(data.def(*d).name(), "OpGetField" | "OpRefFromChildRec")
                        || args.first().is_some_and(|b| lies_in_a_list(b, data)))
        }
        Value::Block(b) => held_element(b, data).is_some_and(|held| lies_in_a_list(held, data)),
        _ => false,
    }
}

/// Does the path `place` start at a pattern's capture that names a heap place?
fn starts_at_a_capture(place: &Value, function: &Function, data: &Data) -> bool {
    match place.unspan() {
        Value::Var(v) => super::capture_keep::views_a_place(function, *v),
        Value::Call(d, args) if crate::use_analysis::names_a_place(data, *d) => args
            .first()
            .is_some_and(|b| starts_at_a_capture(b, function, data)),
        Value::Block(b) => {
            held_element(b, data).is_some_and(|held| starts_at_a_capture(held, function, data))
        }
        _ => false,
    }
}

/// Is `d` a `-> &T` function whose call may stand where its place is used?  It answers the same
/// place then as where it was written, and running it has no other effect.  One with an effect of
/// its own (`e.n += 1; e.defs[e.n]!`) is run once, where it was written.
pub(crate) fn place_call_repeats(data: &Data, d: u32) -> bool {
    data.def(d).returned_ref && only_reads(data, d)
}

/// Has running `d` no effect but its answer ([`FACT_ONLY_READS`](super::placed_facts::FACT_ONLY_READS))?
pub(crate) fn only_reads(data: &Data, d: u32) -> bool {
    reads(
        data,
        d,
        &mut Vec::new(),
        &mut crate::fxhash::FxHashSet::default(),
    )
}

/// [`only_reads`] of `d`, which the functions `open` are being asked for; `clean` holds the ones
/// answered.  One that calls itself, straight or through others, may have an effect: that is the
/// same answer from every function of the circle, and from a header.
fn reads(
    data: &Data,
    d: u32,
    open: &mut Vec<u32>,
    clean: &mut crate::fxhash::FxHashSet<u32>,
) -> bool {
    if let Some(carried) =
        super::placed_facts::placed_fact(data, d, super::placed_facts::FACT_ONLY_READS)
    {
        return carried.is_some();
    }
    let code = data.body(d).code();
    if clean.contains(&d) {
        return true;
    }
    if open.contains(&d) || matches!(code, Value::Null) {
        return false;
    }
    open.push(d);
    let params = crate::pure_reuse::params(data, d);
    let vars = data.body(d).variables();
    // A write stays in the call when it goes to a value the call made: not to a parameter, nor to a
    // local that views another record (`p = &e.t; p.n += 1`).
    let given = |r: u16| params.contains(&r) || !vars.tp(r).depend().is_empty();
    let acts = code.any_node(&mut |n| match n {
        Value::CallRef(..) | Value::Yield(_) => true,
        Value::Set(v, value) if matches!(vars.tp(*v).base(), Type::RefVar(_)) => {
            params.contains(v) || !binds_a_link(value, data)
        }
        Value::TuplePut(v, ..) => given(*v) || matches!(vars.tp(*v).base(), Type::RefVar(_)),
        Value::Call(c, args) => {
            let name = data.def(*c).name();
            if name == "n_panic"
                || crate::pure_reuse::reads_only(name)
                || crate::use_analysis::names_a_place(data, *c)
                || crate::shared_call::pure_native(data, *c)
            {
                false
            } else if name.starts_with("Op") {
                crate::pure_reuse::text_write_target(name).is_none_or(|t| {
                    args.get(t)
                        .and_then(|a| crate::pure_reuse::root(a, data))
                        .is_none_or(given)
                })
            } else {
                !reads(data, *c, open, clean)
            }
        }
        _ => false,
    });
    open.pop();
    !acts && clean.insert(d)
}

/// Is `value` the place a local link is bound to?  Anything else set to it is written through it.
fn binds_a_link(value: &Value, data: &Data) -> bool {
    matches!(value.unspan(), Value::Call(c, _)
        if crate::use_analysis::names_a_place(data, *c) || data.def(*c).name() == "OpCreateStack")
}

/// Does the path `place` start at a `-> &T` call that has an effect of its own?
fn starts_at_an_acting_call(place: &Value, data: &Data) -> bool {
    let Value::Call(d, args) = place.unspan() else {
        return false;
    };
    if data.def(*d).returned_ref {
        return !place_call_repeats(data, *d);
    }
    crate::use_analysis::names_a_place(data, *d)
        && args
            .first()
            .is_some_and(|b| starts_at_an_acting_call(b, data))
}

/// `@FR-E-Asgn-Compound` — may the path `place` stand at every use of the name it was bound to?
/// Its indices are evaluated ahead ([`lift_indices`]); what is left runs again at each use, so each
/// call left must only answer a place (`pick(g, hits).list()` runs `pick` through a function value,
/// and a `-> &T` function may count its calls).
pub(super) fn path_repeats(place: &Value, function: &Function, data: &Data) -> bool {
    match place.unspan() {
        Value::Call(d, args)
            if crate::use_analysis::names_a_place(data, *d) || data.def(*d).returned_ref =>
        {
            (!data.def(*d).returned_ref || place_call_repeats(data, *d))
                && args.first().is_none_or(|b| path_repeats(b, function, data))
                && args.iter().skip(1).all(|a| {
                    !runs_a_call(a, data) || Scopes::operand_value_type(a, function, data).is_some()
                })
        }
        Value::Block(b) if held_element(b, data).is_some() => {
            held_element(b, data).is_some_and(|held| path_repeats(held, function, data))
        }
        other => !runs_a_call(other, data),
    }
}

/// The type of a heap value an operand builds where it stands: a call's answer, a literal or a block's
/// last value, or a choice of them.  `None` for a variable or a path, which name a value.
fn built_value_type(operand: &Value, data: &Data) -> Option<Type> {
    match operand.unspan() {
        Value::Block(b) => Some(b.result.clone()).filter(|t| {
            matches!(
                t.base(),
                Type::Vector(..) | Type::Reference(..) | Type::Enum(_, true, _)
            )
        }),
        Value::Insert(ops) => built_value_type(ops.last()?, data),
        Value::If(_, then, other) => {
            let of_then = built_value_type(then, data);
            let of_other = built_value_type(other, data);
            match (of_then, of_other) {
                (Some(t), Some(o)) => Some(o.depend().into_iter().fold(t, |t, v| t.depending(v))),
                (t, o) => t.or(o),
            }
        }
        _ => Scopes::heap_call_return(operand, data),
    }
}

/// The element type of the vector type at database row `row`.
fn element_of(row: i32, data: &Data) -> Option<Type> {
    data.definitions
        .iter()
        .filter(|d| {
            i32::from(d.known_type()) == row && d.def_type != crate::data::DefType::Function
        })
        .find_map(|d| match d.returned().base() {
            Type::Vector(elem, _) => Some(elem.as_ref().clone()),
            _ => None,
        })
}

/// What holds the element a `!` (`ncr`), a `?` (`ncc`) or the pick of a slot that may be absent
/// (`nullable_slot_read`) reads: the bind its block starts with.
/// A `?? d` whose default runs a call is no such read, as that call has a turn of its own.
pub(super) fn held_element<'a>(b: &'a crate::data::Block, data: &Data) -> Option<&'a Value> {
    let at = held_bind_at(b)?;
    let Value::Set(_, held) = b.operators[at].unspan() else {
        return None;
    };
    (matches!(b.name, "ncr" | "nullable_slot_read")
        || b.name == "ncc" && !b.operators[at + 1..].iter().any(|op| runs_a_call(op, data)))
    .then_some(held)
}

/// Where in `b` the bind of the element stands: behind the null starts of the names its path uses.
pub(super) fn held_bind_at(b: &crate::data::Block) -> Option<usize> {
    let at = b
        .operators
        .iter()
        .position(|op| !matches!(op.unspan(), Value::Set(_, v) if matches!(**v, Value::Null)))?;
    matches!(b.operators[at].unspan(), Value::Set(..)).then_some(at)
}

/// `@FR-E-Left` — the receiver a place's path starts at, when it runs a call or chooses a value
/// (`mk(c)[i]`, `[f(), 2][i]`, `(if a { v } else { w })[i]`): the type of the name that holds it, so
/// that it runs before the indices and before the value.  `None` for a variable, and for a value
/// whose address does not stand while a list is moved, as the place a `-> &T` call answers.
pub(super) fn receiver_type(v: &Value, function: &Function, data: &Data) -> Option<Type> {
    if !(runs_a_call(v, data) || matches!(v.unspan(), Value::If(..)))
        || !receiver_stands(v, function, data)
    {
        return None;
    }
    built_value_type(v, data)
}

/// Does the address `v` answers stand while the lists of the program are changed?  It does in a
/// buffer of this frame, and in a field of a record that lies in no list.
fn receiver_stands(v: &Value, function: &Function, data: &Data) -> bool {
    // Every variable it views is a buffer the compiler made in this frame.
    let in_buffers = |tp: &Type| {
        let mut own = Vec::new();
        for d in tp.depend() {
            owners(d, function, &mut own);
        }
        !own.is_empty()
            && own
                .iter()
                .all(|&o| function.is_compiler_generated(o) && !function.is_argument(o))
    };
    match v.unspan() {
        // @FR-O-Proxy asks copy: a name that views nothing keeps its address; no free is decided here.
        Value::Var(x) => function.tp(*x).depend().is_empty(),
        Value::Call(d, args) if crate::use_analysis::names_a_place(data, *d) => {
            !lies_in_a_list(v, data)
                && args
                    .first()
                    .is_some_and(|a| receiver_stands(a, function, data))
        }
        Value::Block(b) => {
            in_buffers(&b.result)
                || b.name != "inline_container"
                    && b.operators
                        .last()
                        .is_some_and(|l| receiver_stands(l, function, data))
        }
        Value::Insert(ops) => ops
            .last()
            .is_some_and(|l| receiver_stands(l, function, data)),
        Value::If(_, t, e) => {
            receiver_stands(t, function, data) && receiver_stands(e, function, data)
        }
        _ => false,
    }
}

pub(super) fn runs_a_call(v: &Value, data: &Data) -> bool {
    v.any_node(&mut |n| {
        matches!(n, Value::Call(c, _) if !data.def(*c).name().starts_with("Op"))
            || matches!(n, Value::CallRef(..))
    })
}

/// May evaluating `v` move the elements of a list: a call through a function value, a loft
/// function that disturbs what a parameter reaches (`disturbed_params_map`, any depth), a
/// native handed a heap value it may write, or an operator that reshapes a list?
pub(super) fn may_move_a_list(
    v: &Value,
    data: &Data,
    disturbed: Option<&super::DisturbedParams>,
) -> bool {
    v.any_node(&mut |n| may_move_here(n, data, disturbed))
}

/// [`may_move_a_list`] of node `n` alone, its operands left out.
pub(super) fn may_move_here(
    n: &Value,
    data: &Data,
    disturbed: Option<&super::DisturbedParams>,
) -> bool {
    // What a `Span` holds is a node of its own to the walks that ask.
    if matches!(n, Value::Span(..)) {
        return false;
    }
    match n {
        Value::CallRef(..) => true,
        Value::Call(d, _) => {
            let def = data.def(*d);
            let name = def.name();
            if name.starts_with("Op") {
                VECTOR_MUTATORS.contains(&name)
                    || super::disturbance::is_growth_op(name)
                    || name == "OpCopyRecord"
            } else if data.is_native_callee(*d) {
                !crate::shared_call::pure_native(data, *d)
                    && def.attributes().iter().any(|a| {
                        !a.constant
                            && !crate::data::is_scalar(&a.typedef)
                            && !matches!(a.typedef.base(), Type::Text(_))
                    })
            } else {
                disturbed.is_none_or(|m| m.contains_key(d))
            }
        }
        _ => false,
    }
}

/// What evaluating an operand does to the lists of the program, the least first: of two, the later one holds.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ListMove {
    None,
    /// It adds behind the elements: a list may have a new room, and each index names the element it named.
    Adds,
    /// It gives a list or an element of one a whole new value: what the old one held is gone, and an index
    /// names what stands in its place.
    Renews,
    /// An insert, a removal, another order; or a native or a function value nothing is known of.  An index
    /// may name another element afterwards.
    Other,
}

/// The lists the elements of some places stand in: the variable each path starts at, and the element reads
/// between it and the list.
pub(super) struct PlaceLists(Option<Vec<(u16, u8)>>);

impl PlaceLists {
    pub(super) fn of<'a>(places: impl Iterator<Item = &'a Value>, data: &Data) -> Self {
        PlaceLists(
            places
                .map(|p| {
                    let ((root, _), elements) =
                        crate::use_analysis::view_source_place_depth(data, p)?;
                    Some((root, elements.checked_sub(1)?))
                })
                .collect(),
        )
    }

    /// Do the addresses of the places stand while the list `depth` element reads below `root` is changed?
    /// They do where that list lies outside the ones they stand in, or belongs to another variable; with
    /// `frees`, where what the list held is released, in the second case only.
    fn stand(&self, changed: Option<(u16, u8)>, frees: bool, vars: &Function) -> bool {
        let (Some(lists), Some((root, depth))) = (&self.0, changed) else {
            return false;
        };
        lists.iter().all(|&(r, list)| {
            if r == root {
                !frees && depth < list
            } else {
                let mut from = Vec::new();
                owners(root, vars, &mut from);
                let mut own = Vec::new();
                owners(r, vars, &mut own);
                !own.iter().any(|o| from.contains(o))
            }
        })
    }
}

/// The variables that hold what `v` views, `v` itself where it views nothing.
fn owners(v: u16, vars: &Function, out: &mut Vec<u16>) {
    if out.contains(&v) {
        return;
    }
    out.push(v);
    for d in vars.tp(v).depend() {
        owners(d, vars, out);
    }
}

/// Is `v` the variable that keeps the index of a followed place (`parser::place_follow`)?
fn is_followed_index(v: &Value, vars: &Function) -> bool {
    matches!(v.unspan(), Value::Var(v)
        if vars.is_compiler_generated(*v) && vars.label(*v).starts_with(FOLLOWED))
}

/// Does `place` read a followed index?
pub(super) fn is_followed(place: &Value, vars: &Function) -> bool {
    place.any_node(&mut |n| is_followed_index(n, vars))
}

/// `@FR-E-Place` — is a place found after operands that do `moves` to the lists?  Yes where one adds to a list
/// or renews it and none moves elements.  Where one does, the place is found first if its address stands
/// ([`PlaceLists::stand`]); an address in a list that is changed would lead into the room the list left, so
/// such a place is found after an operand that `may_move` a list.
pub(super) fn place_goes_last(
    moves: impl Iterator<Item = (ListMove, bool)>,
    may_move: impl FnOnce() -> bool,
) -> bool {
    let (mut last, mut other, mut stands) = (false, false, true);
    for (m, s) in moves {
        last |= matches!(m, ListMove::Adds | ListMove::Renews);
        other |= m == ListMove::Other;
        stands &= s;
    }
    if other { !stands && may_move() } else { last }
}

/// What [`list_move`] asks of the body an operand stands in.
pub(super) struct MoveFacts<'a> {
    pub(super) data: &'a Data,
    pub(super) vars: &'a Function,
    pub(super) disturbed: Option<&'a super::DisturbedParams>,
    /// The functions the body's function values hold.
    pub(super) targets: &'a FnTargets,
}

/// What evaluating `v` does to a list, and whether the addresses in `places` stand meanwhile.  `held` is the
/// name the place stands in, if any, whose own writes do not count; `seen` is [`callee_appends_only`]'s.
pub(super) fn list_move(
    v: &Value,
    held: Option<u16>,
    places: &PlaceLists,
    facts: &MoveFacts,
    seen: &mut HashMap<u32, bool>,
) -> (ListMove, bool) {
    let data = facts.data;
    let Some(disturbed) = facts.disturbed else {
        return (ListMove::Other, false);
    };
    let (mut does, mut stands) = (ListMove::None, true);
    let list_at = |place: &Value| match place.unspan() {
        Value::Var(v) => Some((*v, 0)),
        place => {
            let ((root, _), depth) = crate::use_analysis::view_source_place_depth(data, place)?;
            Some((root, depth))
        }
    };
    // The names of the elements `v` makes: nothing found before leads into one.
    let mut made: Vec<u16> = Vec::new();
    v.walk(&mut |n| {
        if let Value::Set(t, value) = n
            && matches!(value.unspan(), Value::Call(d, _)
                if matches!(data.def(*d).name(), "OpInsertVector" | "OpNewRecord"))
        {
            made.push(*t);
        }
        if !may_move_here(n, data, Some(disturbed)) {
            // `reverse` moves elements between their places, and is no event of `disturbed`; nor is an
            // append through a name the callee gives the list (`v = &e.ds; v += [x]`).
            if let Value::Call(d, args) = n {
                if data.loft_defined(*d) && args.iter().any(|a| call_arg_at(a, data).is_some()) {
                    let appends = callee_appends_only(data, *d, seen);
                    let writes = appends && moves_an_argument(*d, args, data);
                    if !appends {
                        does = ListMove::Other;
                    } else if writes {
                        does = does.max(ListMove::Adds);
                    }
                    stands &= appends && !writes;
                } else if data.def(*d).name() == "OpReverseVector" {
                    does = ListMove::Other;
                    stands &= places.stand(args.first().and_then(list_at), false, facts.vars);
                }
            }
            return;
        }
        let (d, args) = match n {
            Value::Call(d, args) => (d, args),
            Value::CallRef(f, args) if facts.targets.get(f).is_some_and(|&d| d != u32::MAX) => {
                (&facts.targets[f], args)
            }
            _ => {
                (does, stands) = (ListMove::Other, false);
                return;
            }
        };
        let name = data.def(*d).name();
        if name.starts_with("Op")
            && held.is_some()
            && args
                .iter()
                .any(|a| crate::pure_reuse::root(a, data) == held)
        {
            // The write to the place itself.
        } else if name == "OpCopyRecord" {
            if args.get(1).is_none_or(|to| lies_in_a_list(to, data)) {
                does = does.max(ListMove::Renews);
                stands &= places.stand(args.get(1).and_then(list_at), true, facts.vars);
            }
        } else if name.starts_with("Op") {
            let clears = name == "OpClearVector";
            let moves = !super::disturbance::is_growth_op(name)
                && !matches!(name, "OpReserveVector" | "OpClearVector")
                || matches!(name, "OpInsertVector" | "OpSetKeyed");
            does = does.max(match (moves, clears) {
                (true, _) => ListMove::Other,
                (_, true) => ListMove::Renews,
                _ => ListMove::Adds,
            });
            let list = args.first().and_then(list_at);
            stands &= list.is_some_and(|(root, _)| made.contains(&root))
                || places.stand(list, clears, facts.vars);
        } else if let Some(changes) = disturbed.get(d) {
            let (callee, stood) = callee_move(*d, args, changes, places, facts, seen);
            does = does.max(callee);
            stands &= stood;
        } else if !matches!(n, Value::CallRef(..)) {
            // (A function value whose function disturbs nothing moves nothing.)
            (does, stands) = (ListMove::Other, false);
        }
    });
    (does, stands)
}

/// [`list_move`] of a call of `d`, of which `changes` tells what it does to the lists behind its parameters.
fn callee_move(
    d: u32,
    args: &[Value],
    changes: &crate::fxhash::FxHashMap<
        super::places::ParamPlace,
        super::disturbance::ParamDisturbance,
    >,
    places: &PlaceLists,
    facts: &MoveFacts,
    seen: &mut HashMap<u32, bool>,
) -> (ListMove, bool) {
    use super::disturbance::ViewCause;
    let data = facts.data;
    let (mut does, mut stands) = (ListMove::None, true);
    for (&(slot, _), p) in changes {
        let slot = usize::from(slot);
        if (data.def(d).attributes().get(slot)).is_some_and(|a| a.hidden) {
            continue;
        }
        // A text or a link written into an element leaves the element.
        let renewed = p.cleared
            || p.cause != ViewCause::Reshaped && p.at.deepest > 0 && p.span.is_some_and(|s| s > 4);
        let orders = p.cause == ViewCause::Overwritten && p.span.is_none();
        let orders_or_takes = !p.cleared && (p.cause == ViewCause::Reshaped || orders);
        if !(p.grows || renewed || orders_or_takes) {
            continue;
        }
        stands &= !p.opaque;
        does = does.max(if orders_or_takes {
            ListMove::Other
        } else if renewed {
            ListMove::Renews
        } else {
            ListMove::Adds
        });
        // Another order is an event of the elements, one read below their list.
        let below = p.at.deepest.saturating_sub(u8::from(orders));
        let list = (args.get(slot).and_then(|a| call_arg_at(a, data)))
            .map(|((root, _), at)| (root, at.depth.saturating_add(below)));
        stands &= places.stand(list, renewed, facts.vars);
    }
    // An insert is recorded as a growth, and a list moved through a name of the callee's own not
    // at all.
    if does != ListMove::Renews && !callee_appends_only(data, d, seen) {
        does = ListMove::Other;
    }
    stands &= !moves_an_argument(d, args, data);
    (does, stands)
}

/// Does a call of `d` move a list below one of `args` through a name of its own
/// ([`moves_through_a_name`])?  A callee that writes a scalar or a text of the record moves none.
pub(super) fn moves_an_argument(d: u32, args: &[Value], data: &Data) -> bool {
    args.iter().enumerate().any(|(i, a)| {
        u16::try_from(i).is_ok_and(|i| {
            call_arg_at(a, data).is_some()
                && moves_through_a_name(data, d, i, None, &mut crate::fxhash::FxHashSet::default())
        })
    })
}

/// Evaluate the indices of `place` into temps `temp` makes, their binds pushed on `before` in
/// source order: each one that runs a call and, with `every`, each one that is no literal, and
/// before them the receiver the path starts at ([`receiver_type`]).  The arguments of a `-> &T` call
/// address the place it answers (`@FR-B-RefType-Return`), so they count as indices.  With `tests`,
/// the test of each `!` in the path goes along, behind the indices it reads (`@FR-E-Asgn`).
pub(super) fn lift_indices(
    place: &mut Value,
    before: &mut Vec<Value>,
    function: &mut Function,
    data: &Data,
    (every, tests): (bool, bool),
    temp: &mut dyn FnMut(&mut Function, &Type) -> u16,
) {
    if let Some(tp) = receiver_type(place, function, data) {
        let held = temp(function, &tp);
        // The buffer the value stands in is released by its own owner.
        function.set_skip_free(held);
        before.push(v_set(held, std::mem::replace(place, Value::Var(held))));
        return;
    }
    let target = place.unspan_mut();
    if let Value::Block(b) = target {
        if held_element(b, data).is_some()
            && let Some(at) = held_bind_at(b)
        {
            let starts = before.len();
            if let Value::Set(_, held) = b.operators[at].unspan_mut() {
                lift_indices(held, before, function, data, (every, tests), temp);
            }
            let test = if tests {
                presence_test(b, at, data)
            } else {
                None
            };
            if before.len() > starts {
                // A name that starts at null inside starts before what now runs ahead.
                before.splice(starts..starts, b.operators.drain(..at));
            }
            before.extend(test);
        }
        return;
    }
    let Value::Call(d, args) = target else {
        return;
    };
    if !crate::use_analysis::names_a_place(data, *d) && !place_call_repeats(data, *d) {
        return;
    }
    if let Some(base) = args.first_mut() {
        lift_indices(base, before, function, data, (every, tests), temp);
    }
    for arg in args.iter_mut().skip(1) {
        if !(runs_a_call(arg, data) || every && !is_literal(arg)) {
            continue;
        }
        // The index of a followed place is read where the place is found.
        if is_followed_index(arg, function) {
            continue;
        }
        let Some(tp) = Scopes::operand_value_type(arg, function, data) else {
            continue;
        };
        let held = temp(function, &tp);
        let index = std::mem::replace(arg, Value::Var(held));
        before.push(v_set(held, index));
    }
}

/// The test of the `!` whose block `b` binds the element at `at`, reading the element itself in place
/// of the block's name for it.  `None` for a `?`, and where a call is left in the element's path.
fn presence_test(b: &crate::data::Block, at: usize, data: &Data) -> Option<Value> {
    let Value::Set(name, held) = b.operators[at].unspan() else {
        return None;
    };
    let found = unchecked(held, data);
    if b.name != "ncr" || runs_a_call(&found, data) {
        return None;
    }
    let mut test = b.operators.get(at + 1)?.clone();
    let mut read = false;
    replace_name(&mut test, *name, &found, &mut read);
    (read && matches!(test.unspan(), Value::If(..))).then_some(test)
}

/// What a nested operand put ahead of its value: the bind of a lift, or the test [`presence_test`]
/// makes.  Left inside its operand, it runs after the operands before it took their places
/// (`@FR-E-Left`).
pub(super) fn runs_ahead(op: &Value, function: &Function, data: &Data) -> bool {
    match op.unspan() {
        Value::Set(v, _) => function.label(*v).starts_with("__lift_"),
        Value::If(_, t, e) => {
            matches!(t.unspan(), Value::Call(d, _) if data.def(*d).name() == "n_panic")
                && matches!(e.unspan(), Value::Null)
        }
        _ => false,
    }
}

pub(super) fn replace_name(v: &mut Value, name: u16, by: &Value, read: &mut bool) {
    if matches!(v, Value::Var(x) if *x == name) {
        *v = by.clone();
        *read = true;
        return;
    }
    v.for_each_child_mut(&mut |c| replace_name(c, name, by, read));
}

/// `place` with the element itself for each `!` that was tested ahead of it.
pub(super) fn unchecked(place: &Value, data: &Data) -> Value {
    match place {
        Value::Span(s) => unchecked(&s.1, data),
        Value::Block(b) if b.name == "ncr" => {
            held_element(b, data).map_or_else(|| place.clone(), |held| unchecked(held, data))
        }
        Value::Call(d, args) if crate::use_analysis::names_a_place(data, *d) => {
            let mut args = args.clone();
            if let Some(base) = args.first_mut() {
                *base = unchecked(base, data);
            }
            Value::Call(*d, args)
        }
        _ => place.clone(),
    }
}

/// A literal operand: its value is the same wherever it is evaluated.
fn is_literal(v: &Value) -> bool {
    matches!(
        v.unspan(),
        Value::Null
            | Value::Int(_)
            | Value::Long(_)
            | Value::Float(_)
            | Value::Single(_)
            | Value::Boolean(_)
            | Value::Enum(..)
            | Value::Text(_)
    )
}

/// `@FR-E-Asgn` — is argument `arg_idx` of `outer_call` the PLACE of a write?  The
/// place reduces to a location in the live store, so an element copy taken for `@FR-E-Left`
/// (`copy_written_vector_operands`, which reads an operand's CONTENTS) must not stand in for
/// it: `vi[f(1)] = 3` wrote into the copy and the write was lost.  A place is the first
/// argument of a field or element write (`OpSet*`) or of a vector mutator, the first argument
/// of a projection that is itself a place (`h.ws[f(0)].v[1] = 3`), and an argument handed to a
/// record or `&` parameter that is not `const`, whose writes land in the caller's store.  Only
/// an element or field call is marked: a variable or a block is no projection, and the mark
/// reaches no call nested inside an index.  A view BOUND from an element (`r = ws[f(0)]`) is a
/// read: it takes the copy, as `@FR-E-Left` asks for an index that writes the vector.
fn place_operand(
    outer_call: u32,
    arg_idx: usize,
    outer_is_place: bool,
    a: &Value,
    data: &Data,
) -> bool {
    if outer_call == u32::MAX || (outer_call as usize) >= data.definitions.len() {
        return false;
    }
    let Value::Call(inner, _) = a.unspan() else {
        return false;
    };
    if (*inner as usize) >= data.definitions.len()
        || !PLACE_PROJECTIONS.contains(&data.def(*inner).name())
    {
        return false;
    }
    let def = data.def(outer_call);
    let name = def.name();
    if name.starts_with("Op") {
        arg_idx == 0
            && (name.starts_with("OpSet")
                || VECTOR_MUTATORS.contains(&name)
                || (outer_is_place && PLACE_PROJECTIONS.contains(&name)))
    } else {
        def.attributes.get(arg_idx).is_some_and(|p| {
            !p.constant && matches!(p.typedef.base(), Type::RefVar(_) | Type::Reference(..))
        })
    }
}

/// The argument whose store `outer_call` frees for itself (`OpSets::freed_source_arg`): a
/// source that is an inline call the scope pass lifts into a `__lift_N` is a store that temp
/// also owns, and its scope-exit `OpFreeRef` would be a second release — silent while the
/// slot stays free, and a stolen store the moment the allocator hands that slot to anything
/// minted before the scope ends: `m.vs += [vert(a, up)]` followed by a lazily minted return
/// buffer in the same pass freed that buffer at the pass's end (@FR-H-FreeAll: a store is
/// released exactly once).  `cur = leaf(k)` through a link to an out-of-line field is the
/// `OpSetChildRec` spelling of the same copy.
fn moved_source_arg(outer_call: u32, args: &[Value], data: &Data) -> Option<usize> {
    if outer_call == u32::MAX {
        return None;
    }
    // `LOFT_NO_CHILD_REC_TAKES=1` (BOTH_BACKEND_SWITCHES.md) leaves the field write's lift its
    // own free: the re-free the store records must then report.
    if outer_call == data.def_nr("OpSetChildRec") && child_rec_takes_off() {
        return None;
    }
    data.op_sets().freed_source_arg(outer_call, args)
}

fn child_rec_takes_off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var("LOFT_NO_CHILD_REC_TAKES").is_ok_and(|v| v != "0"))
}

/// A call of a function value read off a field or an element (`h.go(1)`, `fn_call_tmp`) as the
/// statements it is, `[hold the function, call it]`: the call is the tail then, where the lift that
/// owns what it answers finds it.  Inside the block it was seen by nobody, and every store such an
/// operand answered stayed to the program's end (`@FR-O-Owner`, loft#2984).  `None` for any other value.
pub(super) fn opened_value_call(v: &Value) -> Option<Value> {
    let Value::Block(bl) = v.unspan() else {
        return None;
    };
    let owned = matches!(
        bl.result.base(),
        Type::Reference(..) | Type::Vector(..) | Type::Enum(_, true, _)
    ) || crate::parser::vectors::is_keyed(bl.result.base());
    (owned && crate::keys::binds_in_arms() && v.value_call().is_some())
        .then(|| Value::Insert(bl.operators.clone()))
}

impl Scopes<'_> {
    /// Record what the `__lift_N` temp `tmp` — holding argument `arg_idx` of the call
    /// `scan_args` is lowering — no longer owns, because the call takes it over.
    ///
    /// Two different hand-offs, and they cost different things to get wrong:
    ///
    /// - the **drop** (@PLN139 stage C): a copy into a container field or a collection
    ///   element makes the container the releaser, so running the source's own scope-end
    ///   hook releases one resource twice.
    /// - the **store** (`@FR-H-FreeAll`): a `0x8000` move FREES the source store inside the op.
    ///   The lift still names it, so its scope-exit `OpFreeRef` is a second free — silent
    ///   while the slot stays free, and a stolen store the moment the allocator hands
    ///   that slot to somebody else.  `br = mk_hash(n); br[7, 0]` in a record-returning
    ///   function is exactly that: the return buffer is allocated between the two frees
    ///   and lands on the recycled slot, so the function returns freed bytes.
    fn mark_lift_handoff(
        &mut self,
        tmp: u16,
        arg_idx: usize,
        copied_arg: Option<usize>,
        moved_arg: Option<usize>,
    ) {
        if copied_arg == Some(arg_idx) || moved_arg == Some(arg_idx) {
            self.drop_transferred.insert(tmp);
        }
        if moved_arg == Some(arg_idx) {
            self.free_transferred.insert(tmp);
            self.consumed_lifts.push(tmp);
        }
    }

    /// loft#1512 — give every call-minted member of a tuple-literal ARGUMENT an owner, at
    /// any nesting depth: each member `inline_struct_return` can type is moved into a
    /// `__lift_N` (declared in `preamble`, so it lives at the statement's scope and its
    /// scope-end cascade releases the record once), and the member slot reads the temp.
    /// Returns whether anything was lifted, so an untouched tuple keeps its original
    /// (span-carrying) value.  Members the lift cannot type — a local, a projection, a
    /// scalar — are left as they were: those either own nothing or are owned elsewhere,
    /// and lifting them would move a view into an owner.
    #[allow(clippy::too_many_arguments)]
    fn lift_tuple_call_members(
        &mut self,
        members: &mut [Value],
        arg_idx: usize,
        copied_arg: Option<usize>,
        moved_arg: Option<usize>,
        preamble: &mut Vec<Value>,
        function: &mut Function,
        data: &Data,
        outer_call: u32,
    ) -> bool {
        let mut lifted = false;
        for m in members.iter_mut() {
            if let Some(tp) = self.inline_struct_return(m, data, outer_call, function) {
                let tmp = self.new_lift_var(function, &tp);
                self.mark_lift_handoff(tmp, arg_idx, copied_arg, moved_arg);
                let call = std::mem::replace(m, Value::Var(tmp));
                preamble.push(self.lift_set(tmp, call, function, data));
                lifted = true;
            } else if let Some(gen_tp) = Self::inline_generator_return(m, data, outer_call) {
                let tmp = self.new_lift_var(function, &gen_tp);
                let call = std::mem::replace(m, Value::Var(tmp));
                preamble.push(v_set(tmp, call));
                lifted = true;
            } else if let Some((w, absorb)) = self.inline_built_borrow_source(m, outer_call, data)
                && !crate::env_once!(std::env::var_os("LOFT_NO_TUPLE_ARG_NAME").is_some())
            {
                // A member BUILT INLINE (`first((r, 1))` copies `r` into a work-ref inside the
                // literal) at a call whose return may borrow it: hoisted, as the bare argument is
                // (loft#1029), so the copy's store compare can name the member's store
                // before the call — the callee handing the member back is then
                // the caller's, and one it minted is still freed (`protectable_ref_args`' tuple
                // arm).
                let block = std::mem::replace(m, Value::Var(w));
                self.hoist_built_block(block, absorb, preamble);
                lifted = true;
            } else if matches!(m.unspan(), Value::Tuple(_)) {
                let mut inner = match m.unspan() {
                    Value::Tuple(inner) => inner.clone(),
                    _ => unreachable!("matched Value::Tuple above"),
                };
                if self.lift_tuple_call_members(
                    &mut inner, arg_idx, copied_arg, moved_arg, preamble, function, data,
                    outer_call,
                ) {
                    *m = Value::Tuple(inner);
                    lifted = true;
                }
            }
        }
        lifted
    }

    /// Move an argument block [`Self::inline_built_borrow_source`] matched into `preamble`,
    /// leaving its tail work-ref to be passed by name.
    fn hoist_built_block(&mut self, block: Value, absorb: Option<u16>, preamble: &mut Vec<Value>) {
        let Value::Block(bl) = block else {
            unreachable!("inline_built_borrow_source matched a non-Block")
        };
        // The block's own scope disappears with the block, so every var it
        // declared is now declared in the statement list we hoisted into. Move
        // their `var_scope` entries with them: an entry left pointing at a scope
        // no emitted code opens would have slot assignment place it against a
        // sibling scope's zone. Only the VECTOR-literal shape reaches this — a
        // struct literal's tail is the function-scope work-ref itself.
        if let Some(block_scope) = absorb {
            for sc in self.var_scope.values_mut() {
                if *sc == block_scope {
                    *sc = self.scope;
                }
            }
        }
        let mut ops = bl.operators;
        ops.pop();
        preamble.extend(ops);
    }

    /// `@FR-H-RefHome` — a call result lifted as the VALUE of a stored reference
    /// (`OpSetDbRef(holder, pos, mk(…))`, `Linked { link: mk(9) }`) is the record's home, so it
    /// lasts as long as the holder: scoped where the holder's root is, not in the block the
    /// write stands in.  A literal built in a work-ref inside a call argument is such a block,
    /// and the home freed at its end left the callee reading a released store.
    /// `LOFT_NO_REF_HOME_LIFT=1` keeps the block's scope.
    fn home_lasts_as_its_holder(
        &mut self,
        tmp: u16,
        outer_call: u32,
        args: &[Value],
        arg_idx: usize,
        data: &Data,
    ) {
        if outer_call == u32::MAX
            || arg_idx != 2
            || data.def(outer_call).name() != "OpSetDbRef"
            || crate::env_once!(std::env::var_os("LOFT_NO_REF_HOME_LIFT").is_some())
        {
            return;
        }
        let Some(root) = args
            .first()
            .and_then(|a| super::par_writes::accessor_root_var(a, data))
        else {
            return;
        };
        let root = *self.var_mapping.get(&root).unwrap_or(&root);
        if let Some(&sc) = self.var_scope.get(&root)
            && self.scope_encloses(root)
        {
            self.var_scope.insert(tmp, sc);
        }
    }

    /// Scan a list of call arguments.
    ///
    /// If any scanned arg comes back as `Insert([Set(w, Null), body])` where `w` is an
    /// owned Reference (dep empty) — a hoisted closure-record allocation — the `Set(w,
    /// Null)` is lifted out into `preamble` and the arg is replaced with `body` alone.
    ///
    /// This prevents `ConvRefFromNull` (12 B) from landing on the eval stack *between*
    /// other call arguments, which would corrupt the `CallRef` argument layout and cause
    /// the lambda to receive garbage for `y` (A5.6 "Incorrect store" bug).
    ///
    /// Returns `(preamble, scanned_args)`.  The caller wraps the result as
    /// `Insert([preamble..., Call/CallRef(...)])` when the preamble is non-empty;
    /// `convert` flattens this so the preamble executes before any args are pushed.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(super) fn scan_args(
        &mut self,
        args: &[Value],
        function: &mut Function,
        data: &Data,
        outer_call: u32,
    ) -> (Vec<Value>, Vec<Value>, Vec<Value>) {
        let mut preamble: Vec<Value> = Vec::new();
        let mut ls: Vec<Value> = Vec::new();
        // loft#506 — POST-call store-backs for computed-lvalue `&`-write-back args.
        let mut postamble: Vec<Value> = Vec::new();
        // #248 (interpreter arg-layout) — when the call's first argument is a
        // borrowed receiver pushed via `OpCreateStack(Var(_))` (a `&self` / `&T`
        // method or free-function call), a LATER argument that is an inline
        // heap-returning call which grows the eval frame (e.g. `tick(s, mk(), …)`
        // where `mk()` returns a vector via a hidden `__ref_N` work buffer)
        // shifts the receiver's stack slot relative to where the callee reads
        // `self`.  The interpreter then derefs the receiver at the wrong offset
        // and lands on a CONST_STORE record → "Write to read-only store".  The
        // native backend passes args by the Rust ABI and is immune.  Force such a
        // trailing call argument into a `__lift_N` temp (preamble), so it is
        // evaluated and its store materialised BEFORE the receiver `OpCreateStack`
        // is pushed — exactly the shape `x = mk(); tick(s, x, …)` that already
        // works on both backends.  Gated on a CreateStack-receiver first arg so
        // ordinary calls keep their existing argument lowering untouched.
        let create_stack_nr = data.def_nr("OpCreateStack");
        // @PLN139 stage C — the lift-site half of [`collect_drop_transferred`].  A copy that
        // hands its source off — the `0x8000` move into a collection element, or a copy
        // whose destination is a container FIELD — must not leave the source dropping what
        // it no longer owns.  When that source is an inline call it is lifted into a
        // `__lift_N` temp right here, so this is the only point that knows which temp the
        // copy took: before the lift the IR still names the CALL, and after it nothing
        // records the pairing.  The copy's source is arg 0.
        let moved_arg = moved_source_arg(outer_call, args, data);
        let copy_record_nr = data.def_nr("OpCopyRecord");
        // A whole collection appended or replaced takes its source's elements over (`v += a(1)`,
        // `H { v: a(1) }`, loft#2984): the source is arg 1.
        let takes_elements = outer_call != u32::MAX
            && (outer_call == data.def_nr("OpAppendVector")
                || outer_call == data.def_nr("OpReplaceVector"));
        let copied = (outer_call != u32::MAX)
            .then(|| super::handoff::record_copy(outer_call, args, data))
            .flatten();
        let copied_arg = if let Some(copy) = copied
            && (super::handoff::copy_record_moves_source(copy, function, data)
                || super::arm_binds::owned_lists()
                    && super::handoff::is_list_element(copy[1], function, data))
        {
            Some(usize::from(outer_call != copy_record_nr))
        } else {
            takes_elements.then_some(1)
        };
        let has_create_stack_receiver = args.first().is_some_and(|a| {
            matches!(a.unspan(), Value::Call(d, cargs)
                if *d == create_stack_nr
                    && matches!(cargs.first().map(Value::unspan), Some(Value::Var(_))))
        });
        // Where each argument's hoisted operations start in `preamble` (`keep_operand_order`).
        // It stays unallocated while nothing is hoisted — every start is 0 then — because this
        // runs for every call the scope pass scans, the stdlib's included, on every compile.
        let mut hoisted_from: Vec<usize> = Vec::new();
        let consumed_from = self.consumed_lifts.len();
        let is_place = std::mem::take(&mut self.place_operand);
        for (arg_idx, a) in args.iter().enumerate() {
            if !preamble.is_empty() {
                hoisted_from.resize(arg_idx, 0);
                hoisted_from.push(preamble.len());
            }
            // loft#1320 — a branch VALUE consumed by this call (`total(if c { g(a) } else { g(n) })`)
            // never reaches `scan_set`, so its arms get their owners here, homed in this statement's
            // scope: the call reads the temp and the scope's exit frees it by identity.
            let rewritten_branch_arg;
            let a: &Value = if Self::is_value_branch(a)
                && self.arm_tails_need_binding(a, u16::MAX, data, function)
            {
                let mut rw = a.clone();
                let home = self.scope;
                let _ = self.lift_join_arm_tails(&mut rw, home, u16::MAX, function, data);
                rewritten_branch_arg = rw;
                &rewritten_branch_arg
            } else if matches!(a.unspan(), Value::Tuple(_)) {
                let mut rw = a.clone();
                self.lift_viewed_member_arms(&mut rw, None, self.scope, function, data);
                rewritten_branch_arg = rw;
                &rewritten_branch_arg
            } else {
                a
            };
            // `@FR-L-CapOwn` — a closure handed to a parameter that owns it stays inline: a
            // temporary would be a second name, released beside the callee's.
            let handed_over = super::displaced_closure::takes_closure(data, outer_call, arg_idx)
                || crate::variants::by_value::is_handed(a);
            self.place_operand = place_operand(outer_call, arg_idx, is_place, a, data);
            let opened = opened_value_call(a);
            let scanned = self.scan(opened.as_ref().unwrap_or(a), function, data);
            self.place_operand = false;
            // #248 — force-lift a trailing inline heap-returning call argument
            // (one NOT already lifted by the `inline_struct_return` arms below
            // because it returns via a hidden work-ref / non-empty dep) when the
            // receiver is a borrowed CreateStack ref.  Must run before the
            // Insert/`inline_struct_return` handling so it is not skipped for the
            // exact shape that triggers the bug.
            if has_create_stack_receiver
                && arg_idx > 0
                && self
                    .inline_struct_return(&scanned, data, outer_call, function)
                    .is_none()
                && let Some(tp) = Self::heap_call_return(&scanned, data)
            {
                let tmp = self.new_lift_var(function, &tp);
                // loft#735 — this lift is an ORDERING device, never an ownership
                // transfer.  It fires exactly where `inline_struct_return` said "do
                // NOT lift into an owned temp": the callee delivers through the
                // caller's hidden work-ref (`__ref_N`), which the caller already
                // frees at function exit.  `heap_call_return` hands back the type
                // with `Deps::none()` (a caller temp cannot carry the callee's
                // DEF-space dep), so without this mark `get_free_vars` reads
                // `owns == true` and frees a store the caller still owns — the slot
                // is recycled under the live value and the next write lands in it.
                // `new_lift_var` already sets the allocate-time half of the fact
                // (`inline_ref` — borrow, don't allocate); this is the free-time
                // half.  The hand-correct source shape proves the target: binding
                // the same call to a named local yields `flat:vector<integer>
                // ["__ref_1"]` and NO `OpFreeRef`.
                function.set_skip_free(tmp);
                self.mark_lift_handoff(tmp, arg_idx, copied_arg, moved_arg);
                preamble.push(v_set(tmp, scanned));
                ls.push(Value::Var(tmp));
                continue;
            }
            // A `Span` is source position, not structure. `parse_call` wraps a call
            // argument in one, so an argument this pass rewrote into a preamble-plus-value
            // sequence arrives as `Span(Insert(…))` and the bare-variant match below sees
            // nothing to split — which is how loft#1029's hoisted argument reached the
            // emitters still wrapped, with the lift that owns its result never firing.
            // Peel it for the Insert case only, so every other argument keeps its position.
            let scanned = match scanned {
                Value::Span(b) if matches!(b.1, Value::Insert(_)) => b.1,
                other => other,
            };
            if let Value::Insert(ops) = scanned {
                // Existing A5.6 hoisting: lift Set(w, Null) for owned Reference.
                let is_a56_hoisted = Self::is_null_init_preamble(&ops, function);
                // hoist Set(__lift_N, ...) preamble from nested scan_args.
                // These are produced when an inner call's arguments contained
                // inline struct-returning calls that were already lifted, or a path whose
                // indices run calls: those come with the test of each `!` they pass.
                let n = ops.len();
                let is_p135_hoisted =
                    n >= 2 && ops[..n - 1].iter().all(|v| runs_ahead(v, function, data));
                // hoist Set(__ref_N, expr) preamble produced by the
                // parser's `&T`-conversion path for non-Var sources.  The
                // final op is always OpCreateStack(Var(__ref_N)); after
                // hoisting it stays as the arg value, while the Set moves
                // into the enclosing statement list so the work-ref lives
                // at function scope (its slot must survive the call).
                //
                // loft#745 — a work-ref that ALREADY holds a value carries its
                // overwrite-free, so the parser's `Set` arrives wrapped as
                // `Insert([OpFreeRef(__ref_N), Set(__ref_N, …)])`.  Matching only the
                // bare `Set` left that shape unhoisted, so the materialisation stayed
                // INSIDE the argument: native then had no `OpCreateStack(Var(_))` to
                // recognise, hoisted the whole argument into a `let _pre_N = …`
                // binding whose value is the assignment's `()`, and rustc rejected the
                // call (expected `&mut DbRef`, found `()`).
                let is_p179_hoisted = n >= 2
                    && ops[..n - 1]
                        .iter()
                        .all(|v| Self::is_ref_materialisation(v, function, data))
                    && matches!(&ops[n - 1], Value::Call(d_nr, _)
                        if data.def(*d_nr).name == "OpCreateStack");
                // @C118 — the slot a null collection local is given before a `&` links to
                // it (`Parser::null_local_slot`): guarded mints of the variable the final
                // `OpCreateStack` names.  They hoist like the materialisations above, so the
                // argument stays the bare `OpCreateStack(Var)` native passes as `&mut`.
                let is_slot_hoisted = n >= 2
                    && matches!(&ops[n - 1], Value::Call(d_nr, a)
                        if data.def(*d_nr).name == "OpCreateStack"
                            && matches!(a.as_slice(), [Value::Var(v)]
                                if ops[..n - 1].iter().all(|op| Self::is_null_slot_mint(op, *v, data))));
                if is_a56_hoisted || is_p135_hoisted || is_p179_hoisted || is_slot_hoisted {
                    // loft#506 — a computed-lvalue `&`-WRITE-BACK arg.  Capture
                    // `items[i]` into a FRESH OWNED temp (so the callee's write-back frees the
                    // COPY, never the caller's element), pass the temp, then copy the result
                    // back into the element after the call.  The element's record is never
                    // freed — it is the stable backing.  A field-mutation callee is untouched.
                    if is_p179_hoisted
                        && let Some((pre, arg, post)) =
                            self.amp_writeback_owned_copy(&ops, arg_idx, outer_call, function, data)
                    {
                        preamble.extend(pre);
                        ls.push(arg);
                        postamble.push(post);
                        continue;
                    }
                    // loft#899 — hoisting the null-init out of the value block moves
                    // the temp's OWNER to the enclosing scope: its declaration now
                    // stands in that statement list, and an argument is only READ, so
                    // no binding adopts the store the way `v = <block>` does.  Nothing
                    // freed it, so every unbound `f#read(n) as vector<T>` leaked one
                    // store.  Re-register it at the current scope for `get_free_vars`,
                    // and run the same hand-off marking a lifted call-result gets so an
                    // argument the callee MOVES from does not drop twice.
                    let a56_owned: Vec<u16> = if is_a56_hoisted {
                        ops[..n - 1]
                            .iter()
                            .filter_map(|op| match op {
                                Value::Set(v, val)
                                    if matches!(val.as_ref(), Value::Null)
                                        && function.tp(*v).is_heap_owned() =>
                                {
                                    Some(*v)
                                }
                                _ => None,
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };
                    let mut it = ops.into_iter();
                    for _ in 0..n - 1 {
                        preamble.push(it.next().unwrap());
                    }
                    let final_val = it.next().unwrap();
                    let mut tail_vars = Vec::new();
                    super::scan::tail_vars_through_arms(&final_val, &mut tail_vars);
                    for v in a56_owned {
                        self.var_scope.insert(v, self.scope);
                        if tail_vars.contains(&v) {
                            self.mark_lift_handoff(v, arg_idx, copied_arg, moved_arg);
                        }
                    }
                    // the remaining Call may also be struct-returning or generator-returning
                    // (e.g. normalize3(__lift_1) inside add_dir, or __cursor_vector(held(c, h).v)
                    // inside step2).  Lift it too.
                    if let Some(tp) = self
                        .inline_struct_return(&final_val, data, outer_call, function)
                        .filter(|_| !handed_over)
                    {
                        let tmp = self.new_lift_var(function, &tp);
                        self.mark_lift_handoff(tmp, arg_idx, copied_arg, moved_arg);
                        preamble.push(self.lift_set(tmp, final_val, function, data));
                        ls.push(Value::Var(tmp));
                    } else if let Some(gen_tp) =
                        Self::inline_generator_return(&final_val, data, outer_call)
                    {
                        let tmp = self.new_lift_var(function, &gen_tp);
                        preamble.push(v_set(tmp, final_val));
                        ls.push(Value::Var(tmp));
                    } else {
                        ls.push(final_val);
                    }
                } else if let Some(tp) = ops
                    .last()
                    .and_then(|last| self.inline_struct_return(last, data, outer_call, function))
                    .filter(|_| !handed_over)
                {
                    // loft#1029 — an `Insert` whose TAIL is a heap-returning call, which is
                    // what the argument hoist below produces one level down: the ops that
                    // build the inner call's argument, then the call.  The lift that gives
                    // such a result an OWNER matches a `Call`, so the wrapper hid it and the
                    // callee's store was orphaned — `print("{pick(S { a: 7 }, false).a}")`
                    // leaked one record per evaluation on both backends while the same call
                    // BOUND to a local was clean.
                    //
                    // That is @P297's pitfall exactly one wrapper later ("the argument
                    // reaching here is `Span(Call(…))`; unspan before matching or the lift
                    // never fires"), so the cure is the same shape: read through to the
                    // value.  The preamble ops move into the enclosing statement list, where
                    // they already ran, and only the call is lifted — the three recognisers
                    // above split the same way for their own shapes.
                    let mut it = ops.into_iter();
                    let call = it.next_back().expect("checked non-empty by `last`");
                    preamble.extend(it);
                    let tmp = self.new_lift_var(function, &tp);
                    self.mark_lift_handoff(tmp, arg_idx, copied_arg, moved_arg);
                    preamble.push(self.lift_set(tmp, call, function, data));
                    ls.push(Value::Var(tmp));
                } else if let Some(gen_tp) = ops
                    .last()
                    .and_then(|last| Self::inline_generator_return(last, data, outer_call))
                {
                    let mut it = ops.into_iter();
                    let call = it.next_back().expect("checked non-empty by `last`");
                    preamble.extend(it);
                    let tmp = self.new_lift_var(function, &gen_tp);
                    preamble.push(v_set(tmp, call));
                    ls.push(Value::Var(tmp));
                } else {
                    ls.push(Value::Insert(ops));
                }
            } else if let Some(tp) = self
                .inline_struct_return(&scanned, data, outer_call, function)
                .filter(|_| !handed_over)
            {
                // inline struct-returning or vector-returning call as argument
                // — lift to a temporary variable so get_free_vars emits
                // OpFreeRef at scope exit.  Without this, the callee's store
                // leaks every call.
                //
                // The argument becomes Set(tmp, call(...)) which the codegen
                // handles via gen_set_first_at_tos on first encounter and
                // generate_set (reassignment) on subsequent loop iterations.
                // get_free_vars emits OpFreeRef(tmp) at scope exit because
                // the dep is empty (owned).
                let tmp = self.new_lift_var(function, &tp);
                self.mark_lift_handoff(tmp, arg_idx, copied_arg, moved_arg);
                self.home_lasts_as_its_holder(tmp, outer_call, args, arg_idx, data);
                preamble.push(self.lift_set(tmp, scanned, function, data));
                ls.push(Value::Var(tmp));
            } else if let Some(arm_lifted) = self.lift_owned_coalesce_arm(
                &scanned,
                data,
                function,
                (arg_idx, copied_arg, moved_arg),
            ) {
                // `@FR-O-Complete` — a collection coalesce read inline,
                // `(g ?? nr_h(i))[i]`, lowers to `if present(g) g else nr_h(i)`: the fallback's
                // owned result is held by nothing, the vector spelling's hidden buffer has no
                // keyed twin, and every taken fallback leaked its store.  The call is lifted in
                // its arm, so the temp owns it and the scope's free releases it (a free of null
                // where the arm did not run).  `LOFT_NO_COALESCE_ARM_LIFT=1` leaves it inline.
                ls.push(arm_lifted);
            } else if let Some(gen_tp) = Self::inline_generator_return(&scanned, data, outer_call) {
                // `@FR-G-Hold` — an inline generator handle is held by nothing but the
                // argument, so a `__lift_N` temp holds it and the scope's sweep releases its
                // hold, as the bound `g = gen(); first(g)` does; a callee that keeps it takes a
                // hold of its own.  Unlifted, an abandoned frame and every heap
                // local it allocated stayed to program exit, one per call.
                let tmp = self.new_lift_var(function, &gen_tp);
                preamble.push(v_set(tmp, scanned));
                ls.push(Value::Var(tmp));
            } else if matches!(scanned.unspan(), Value::Tuple(_)) {
                // loft#1512 — a tuple-literal ARGUMENT binds no variable, so a member record
                // minted by the member's own call has no element-free site: the bound
                // spelling's release machinery (`Scopes::tuple_call_mint`) is keyed on a
                // `Set` this shape never makes, and the record leaked whole, hook included.
                // Lift each such member into a `__lift_N` exactly as the bare call argument
                // above is lifted — the temp owns the store and its scope-end cascade
                // releases it once — reducing the tuple to the local-member spelling that
                // already releases once.  Recursive, because a nested literal
                // (`deep(((mk(1), 2), 3))`) carries the same unowned mint one level down.
                // A member no lift can type (a local, a projection, a literal) is passed
                // as it was.
                let mut new_members = match scanned.unspan() {
                    Value::Tuple(members) => members.clone(),
                    _ => unreachable!("matched Value::Tuple above"),
                };
                let lifted = self.lift_tuple_call_members(
                    &mut new_members,
                    arg_idx,
                    copied_arg,
                    moved_arg,
                    &mut preamble,
                    function,
                    data,
                    outer_call,
                );
                if lifted {
                    ls.push(Value::Tuple(new_members));
                } else {
                    ls.push(scanned);
                }
            } else if let Some((w, absorb)) =
                self.inline_built_borrow_source(&scanned, outer_call, data)
            {
                // loft#1029 — an argument BUILT INLINE (`pick(S { a: 7 }, …)`) that the
                // callee's return may BORROW.  The @P290 bracket that decides borrow-vs-
                // owned at runtime can only name a bare `Var` slot, so an argument still
                // wrapped in its construction block leaves the witness set incomplete
                // (`use_analysis::protectable_ref_args`) and the caller keeps the
                // conservative answer: it COPIES the returned store and orphans the one
                // the callee minted — one leaked record per call, both backends.
                //
                // The slot already exists and this frame already frees it: the parser
                // builds the literal into a function-scope work-ref and the block's tail
                // IS that work-ref.  So nothing needs a new owner — only the CALL SITE
                // needs to be able to say its name.  Hoisting the construction into the
                // preamble and passing `Var(w)` makes the argument nameable, which is
                // exactly the hand-written spelling that was always clean
                // (`q = S { a: 7 }; pick(q, …)`), and the emitted code becomes identical
                // to it.
                //
                // Deliberately NOT done by widening `protectable_ref_args` to see through
                // the block: a witness names a variable that holds its store before the
                // call, and a work-ref built inside the argument does not — the witness
                // set would read complete while comparing nothing, and the source-free it
                // then licenses would release a store the caller still reaches.  That
                // trades this leak for a use-after-free.
                self.hoist_built_block(scanned, absorb, &mut preamble);
                ls.push(Value::Var(w));
            } else if let Some(tp) =
                Self::unnameable_borrow_source(&scanned, outer_call, arg_idx, data)
            {
                // loft#1105 — an argument the @P290 bracket cannot NAME, at a call whose return
                // may borrow it.  The bracket protects a store through a variable holding a
                // `DbRef`, and `view_root_slots` walks a bare `Var`, a projection chain and a
                // JOIN to find one.  A `??` in argument position lowers to an `ncc` BLOCK whose
                // tail is a join with a CALL arm, and neither the multi-statement block nor the
                // call is nameable — so the witness set read incomplete and the caller copied
                // the returned store, orphaning the one the callee minted.
                //
                // Binding it to a temp is the same cure the cases above take, generalised to the
                // question itself: if the bracket cannot name the value, give it a name.  The
                // preamble runs BEFORE the bracket is emitted, so the temp holds the real
                // `DbRef` by then — which is why the hand-written `e = v[0] ?? mk(); pick(e, …)`
                // was always clean and this now emits the same thing.  And because the name is
                // taken at RUNTIME, the bracket protects whichever store the value turned out to
                // be, which is what makes one temp serve a join whose arms disagree about it.
                //
                // ⚠ LAST in the chain, and that is load-bearing rather than tidy.  The temp
                // takes the CALLEE'S PARAMETER type — the one type available for a value with no
                // variable behind it — and a parameter declaration carries NO DEPS, so the temp
                // reads as an OWNER of whatever it holds.  For every shape the arms above claim
                // that is wrong: a tuple element and a projection chain are VIEWS of a store the
                // caller owns, and an owner's scope-exit free would release a record the caller
                // still reaches.  Ordered after them, this arm only ever sees values no earlier
                // arm could type.
                //
                // …and the temp BORROWS what the value borrows, which is the type
                // `unnameable_borrow_source` answers: the callee's parameter SHAPE carrying
                // `lift_view_deps`'s answer for the argument.  A `skip_free` temp would also
                // stop the over-free, and it says less — "do not free me" rather than "whose
                // store is this", which is the question `Type::depend`'s other readers ask.
                // Where the walk can name no source the argument is NOT bound at all, so a
                // value with no provenance costs the leak it already had rather than a name
                // that cannot say why it is safe.
                let tmp = self.new_lift_var(function, &tp);
                preamble.push(v_set(tmp, scanned));
                ls.push(Value::Var(tmp));
            } else {
                ls.push(scanned);
            }
        }
        if !preamble.is_empty() && ls.len() == args.len() {
            hoisted_from.resize(args.len(), 0);
            hoisted_from.push(preamble.len());
        }
        let late_lifts = self.var_order.len();
        if outer_call == copy_record_nr
            && ls.len() == args.len()
            && self.turn_copied_place(
                &args[1],
                &hoisted_from,
                &mut preamble,
                &mut ls,
                function,
                data,
            )
        {
            // The place's code runs ahead of the value's, and nothing is left to order.
        } else if !preamble.is_empty() && ls.len() == args.len() {
            self.keep_operand_order(
                outer_call,
                &mut preamble,
                &hoisted_from,
                &mut ls,
                function,
                data,
            );
        }
        if outer_call != u32::MAX && ls.len() == args.len() {
            self.copy_written_text_operands(outer_call, &mut preamble, &mut ls, function, data);
            for j in 0..ls.len().saturating_sub(1) {
                let (head, later) = ls.split_at_mut(j + 1);
                self.copy_heap_operand(
                    outer_call,
                    j,
                    &mut head[j],
                    later,
                    &mut preamble,
                    function,
                    data,
                );
            }
            if !is_place {
                self.copy_written_vector_operands(
                    outer_call,
                    &mut preamble,
                    &mut ls,
                    function,
                    data,
                );
            }
            self.lift_rebound_place(outer_call, &mut preamble, &mut ls, function, data);
            self.read_compound_place_first(outer_call, &mut preamble, &mut ls, function, data);
        }
        if ls.len() == args.len() {
            self.lift_moved_places(&mut preamble, &mut ls, function, data);
        }
        self.release_lifts_on_exits(late_lifts, &mut preamble, &mut ls, function, data);
        // loft#2319 — a lift whose store this call consumes (the `0x8000` move frees it inside
        // the op) names a freed store once the call returns.  Read back as null after the call,
        // so its next bind — the next turn of a loop — starts from nothing instead of
        // rebinding into a store number the allocator may have handed to another local: the
        // native rebind re-minted that store in place over the other local's record.
        for tmp in self.consumed_lifts.drain(consumed_from..) {
            postamble.push(v_set(tmp, Value::Null));
        }
        (preamble, ls, postamble)
    }

    /// `@FR-E-Left`, `@FR-F-Args` — operands are evaluated left to right, and a hoisted
    /// operation runs before every argument that stays in the call.  So an argument whose evaluation was hoisted — a call
    /// result lifted into a temp, a `&` argument's materialisation — would run AHEAD of an
    /// earlier argument, which is wrong wherever the two do not commute: `set(j) +
    /// len(j.keys())` read the keys before `set` wrote them, and `c.n + made(c).v` read
    /// `c.n` after `made` changed it.  Each such earlier argument is evaluated
    /// into a temp of its own, placed before the hoisted operations, so the order of the
    /// source holds and every argument left in the call is a value that no longer depends
    /// on when it is read.
    ///
    /// `hoisted_from[i]..hoisted_from[i + 1]` is the part of `preamble` argument `i` put
    /// there.  An earlier argument that already is such a value stays as it is
    /// ([`Self::reads_no_state`]); one no temp can hold — a heap value, which is passed by
    /// reference and read by the callee — stays too.
    ///
    /// `@FR-E-Once`: this is the binding the rule asks for — an operand a lowering must
    /// move is evaluated into a temp ONCE and the temp is what the call reads; its
    /// expression is never written a second time.
    fn keep_operand_order(
        &mut self,
        callee: u32,
        preamble: &mut Vec<Value>,
        hoisted_from: &[usize],
        ls: &mut [Value],
        function: &mut Function,
        data: &Data,
    ) {
        let evaluates = |ops: &[Value]| {
            ops.iter()
                .any(|op| op.any_node(&mut |n| matches!(n, Value::Call(..) | Value::CallRef(..))))
        };
        if !evaluates(preamble) || ls.len() < 2 {
            return;
        }
        let hoisted = std::mem::take(preamble);
        let mut kept = vec![false; ls.len()];
        for i in 0..ls.len() {
            let ops = &hoisted[hoisted_from[i]..hoisted_from[i + 1]];
            if evaluates(ops) {
                for j in 0..i {
                    if kept[j] {
                        continue;
                    }
                    // A struct or vector operand a hoisted writer changes: `reads_no_state`
                    // answers yes for every heap operand, which no value temp can hold.
                    if self.copy_heap_operand(callee, j, &mut ls[j], ops, preamble, function, data)
                    {
                        kept[j] = true;
                        continue;
                    }
                    if Self::reads_no_state(&ls[j], ops, function, data) {
                        continue;
                    }
                    kept[j] = true;
                    let Some(tp) = Self::operand_value_type(&ls[j], function, data)
                        .or_else(|| Self::built_operand_view_type(&ls[j], function, data))
                    else {
                        // A PLACE (`vi[at(c, 2)]` as the write's target) is a reference no temp
                        // can hold, but its INDEX is a value: evaluated into a temp here, the
                        // place keeps its turn ahead of the hoisted operations
                        // (`vi[at(c, 2)] = box(c, h).n` ran the right side's lifted call first).
                        self.lift_place_indices(&mut ls[j], preamble, function, data, false);
                        continue;
                    };
                    let tmp = self.new_value_lift(function, &tp);
                    let operand = std::mem::replace(&mut ls[j], Value::Var(tmp));
                    preamble.push(v_set(tmp, operand));
                }
            }
            preamble.extend(ops.iter().cloned());
        }
    }

    /// `@FR-E-Left` for a struct or vector operand read by value (its parameter is no `&`): is
    /// operand `j` of `callee` taken into a copy of its own before `writers`, the operands
    /// evaluated after it, run?  For an OPERATOR — a content comparison (`OpEqContent`,
    /// `OpNeContent`) or a written `operator` — an operand is a value (C24-R1): it is copied
    /// where a writer changes it (`writes_vector`, or a re-mint of its store), so
    /// `v == step(v)` compares the vector as it was (@PLN236 P15 `alias/b05`, `b14`).  For a
    /// CALL the parameter shares the caller's store (`@FR-F-ParamHeap`), and a write through it
    /// is seen; only a REBIND of a struct is not a write to that store — a plain name rebinds
    /// (P4-R1) — and a struct rebind re-mints the variable's store in place, so the operand is
    /// copied where a writer rebinds it: `seep(p, { p = P { … }; 1 })` hands over the old
    /// record (@PLN236 P15-D6).  The copy is a fresh store freed at scope exit as every lift
    /// is; a vector the program never minted a `main_vector<T>` for stays in place.
    /// `LOFT_NO_OPERAND_HEAP_COPY=1` copies none.
    #[allow(clippy::too_many_arguments)]
    fn copy_heap_operand(
        &mut self,
        callee: u32,
        j: usize,
        operand: &mut Value,
        writers: &[Value],
        preamble: &mut Vec<Value>,
        function: &mut Function,
        data: &Data,
    ) -> bool {
        if callee == u32::MAX
            || (callee as usize) >= data.definitions.len()
            || writers.is_empty()
            || !crate::keys::operand_heap_copy_enabled()
        {
            return false;
        }
        let def = data.def(callee);
        let operator = matches!(def.name(), "OpEqContent" | "OpNeContent") || def.operator_form();
        if !operator && def.name().starts_with("Op") {
            return false;
        }
        if def
            .attributes
            .get(j)
            .is_none_or(|p| matches!(p.typedef.base(), Type::RefVar(_)))
        {
            return false;
        }
        let Some(root) = place_root(operand, data) else {
            return false;
        };
        let remints = |w: &Value| {
            w.any_node(&mut |n| {
                matches!(n, Value::Call(d, a) if data.def(*d).name() == "OpDatabase"
                    && matches!(a.first().map(Value::unspan), Some(Value::Var(y)) if *y == root))
            })
        };
        let rebinds = |w: &Value| {
            w.any_node(&mut |n| matches!(n, Value::Set(y, v) if *y == root && !matches!(v.unspan(), Value::Null)))
        };
        let Some(tp) = Self::operand_raw_type(operand, function, data) else {
            return false;
        };
        match tp.peel_link() {
            Type::Vector(elem, _) if operator => {
                if !writers
                    .iter()
                    .any(|w| writes_vector(w, root, data) || remints(w))
                {
                    return false;
                }
                let elem = elem.as_ref().clone();
                let elem_def = data.type_def_nr(&elem);
                if elem_def == u32::MAX {
                    return false;
                }
                let kt = Value::Int(i32::from(data.def(elem_def).known_type()));
                match self.copy_vector_into_lift(
                    operand.clone(),
                    &elem,
                    kt,
                    preamble,
                    function,
                    data,
                ) {
                    Some(field) => {
                        *operand = field;
                        true
                    }
                    None => false,
                }
            }
            Type::Reference(d, _) => {
                let written = |w: &Value| {
                    remints(w) || rebinds(w) || (operator && writes_vector(w, root, data))
                };
                if !writers.iter().any(written) {
                    return false;
                }
                let d = *d;
                let kt = Value::Int(i32::from(data.def(d).known_type()));
                let tmp = self.new_lift_var(function, &Type::Reference(d, Deps::none()));
                preamble.push(Value::Call(
                    data.def_nr("OpDatabase"),
                    vec![Value::Var(tmp), kt.clone()],
                ));
                preamble.push(Value::Call(
                    data.def_nr("OpCopyRecord"),
                    vec![operand.clone(), Value::Var(tmp), kt],
                ));
                *operand = Value::Var(tmp);
                true
            }
            _ => false,
        }
    }

    /// The variables whose write changes what text operand `x` reads: `x`, and for a `&text`
    /// link the place it reads — a local link's dependencies (`r = &s` reads `s`), and for a
    /// `&text` PARAMETER every `&` parameter of the function, the names through which the
    /// caller's place is reachable here (`f(s, s)` hands one place in as two).  A read through
    /// a link by value is a read of that place, so `see(r, wt(s))` copies `r` first
    /// (`@FR-E-Left`, @PLN236 P15-D4).  `LOFT_NO_OPERAND_LINK_WRITE=1` answers `x` alone.
    fn names_of_text(x: u16, function: &Function) -> Vec<u16> {
        let mut names = vec![x];
        if !crate::keys::operand_link_write_enabled()
            || !matches!(function.tp(x).base(), Type::RefVar(_))
        {
            return names;
        }
        names.extend(function.tp(x).depend());
        if function.is_argument(x) {
            names.extend((0..function.count()).filter(|&p| {
                p != x
                    && function.is_argument(p)
                    && matches!(function.tp(p).base(), Type::RefVar(_))
            }));
        }
        names
    }

    /// A temp that holds an operand's value where it was evaluated ahead of its call.  The temp
    /// is bound where the operand stood — inside an `&&`'s right side, an `if` arm — but
    /// released at its scope's end on every path, so its slot is initialised in the prologue as
    /// the other lifts' are: a text to "", a reference to null (loft#2600: a text lift in a
    /// short-circuited operand freed whatever an earlier frame left in its slot).
    fn new_value_lift(&mut self, function: &mut Function, tp: &Type) -> u16 {
        self.lift_counter += 1;
        let name = format!("__lift_{}", self.lift_counter);
        let tmp = function.add_temp_var(&name, tp);
        // `@FR-H-Free` — it lives in the block it is taken in, and an exit inside a later operand
        // releases it (`release_lifts_on_exits`).
        self.var_scope.insert(tmp, self.scope);
        self.var_order.push(tmp);
        match tp.base() {
            Type::Text(_) => self.lift_texts.push(tmp),
            Type::Reference(..) | Type::Vector(..) | Type::Enum(_, true, _) => {
                self.lift_decl_depth.insert(tmp, self.loops.len());
                self.lift_vars.push(tmp);
            }
            _ => {}
        }
        tmp
    }

    /// `@FR-E-Asgn` — a write reduces its place's ADDRESSING first (each index), then its right
    /// side, and stores into what the place's root names at the write.  The element call that
    /// is the write's place (`OpGetVector(v, size, i)`, through further projections to the root
    /// `v`) is a reference taken where it stands, so a right side that BINDS the root — a plain
    /// `v = [9, 9]` gives the vector a store of its own — left the write in the store `v` held
    /// before: `v[0] = { v = [9, 9]; 5 }` answered `[9,9]` (@PLN236 P15-D2).  Where a later
    /// operand binds the root, each index that is no literal and then each later operand are
    /// evaluated into temps, in source order, and the place is reduced at the write.  A root
    /// written in place instead (a struct, a `&` parameter, an append) pays only the temps.  A
    /// later operand no temp can hold (a record, passed by reference) stays where it is: it is
    /// copied in by its own op, which reads the place after it.
    /// `LOFT_NO_REBOUND_PLACE_LIFT=1` leaves the place where it stands.
    fn lift_rebound_place(
        &mut self,
        callee: u32,
        preamble: &mut Vec<Value>,
        ls: &mut [Value],
        function: &mut Function,
        data: &Data,
    ) {
        if ls.len() < 2
            || (callee as usize) >= data.definitions.len()
            || !data.def(callee).name().starts_with("OpSet")
            || !crate::keys::rebound_place_lift_enabled()
        {
            return;
        }
        let Some(root) = place_root(&ls[0], data) else {
            return;
        };
        let binds_root =
            |v: &Value| v.any_node(&mut |n| matches!(n, Value::Set(w, _) if *w == root));
        if !ls[1..].iter().any(binds_root) {
            return;
        }
        self.lift_place_indices(&mut ls[0], preamble, function, data, true);
        for operand in ls.iter_mut().skip(1) {
            if is_literal(operand) {
                continue;
            }
            let Some(tp) = Self::operand_value_type(operand, function, data) else {
                continue;
            };
            let tmp = self.new_value_lift(function, &tp);
            let value = std::mem::replace(operand, Value::Var(tmp));
            preamble.push(v_set(tmp, value));
        }
    }

    /// `@FR-E-Place` — the address of an operand that is a path through a list's element
    /// (`e.defs[1].list`, `def(e, 1).list`) is taken after every operand has run.  Taken where it
    /// stands, it is a reference into the list's record, and a later operand that grows, shrinks
    /// or replaces the list leaves it naming the old one: `e.defs[1].list[grow(e)]` read null, and
    /// the write through it was lost.  Up to the last operand that may move a list
    /// ([`may_move_a_list`]) each index of a path and each other value is evaluated into a
    /// temp, in source order, and the call takes the addresses.  A path whose later operands move
    /// nothing keeps its place, and so does one that starts at a pattern's capture: `c` in
    /// `if e.ds[0]!.s is Box { c } { c[0]!.l = grow(e, 9) }` names a list whose own place lies in the
    /// room `grow` empties, so `c[0]` is found before it.  `LOFT_NO_MOVED_PLACE_LIFT=1` leaves every
    /// path where it stands.
    fn lift_moved_places(
        &mut self,
        preamble: &mut Vec<Value>,
        ls: &mut [Value],
        function: &mut Function,
        data: &Data,
    ) {
        let moves =
            |o: &Value, f: &Function| lies_in_a_list(o, data) && !starts_at_a_capture(o, f, data);
        if ls.len() < 2 || !ls.iter().any(|o| moves(o, function)) {
            return;
        }
        let disturbed = self.disturbed;
        let facts = MoveFacts {
            data,
            vars: function,
            disturbed,
            targets: &self.fn_targets,
        };
        let none = PlaceLists(None);
        let seen = &mut self.appending;
        // The index of a followed place holds only behind every operand.
        let followed = ls
            .iter()
            .any(|o| moves(o, function) && is_followed(o, function));
        let Some(last) = (1..ls.len()).rev().find(|&k| {
            followed && runs_a_call(&ls[k], data) && !moves(&ls[k], function)
                || may_move_a_list(&ls[k], data, disturbed)
                || list_move(&ls[k], None, &none, &facts, seen).0 == ListMove::Adds
        }) else {
            return;
        };
        // A place behind a `-> &T` call is found again, or the write is refused (`acting_links`).
        let linked = |o: &Value| super::link_keep::link_under(o, data).is_some();
        let places = PlaceLists::of(ls[..last].iter().filter(|o| moves(o, function)), data);
        let operands = ls[1..=last]
            .iter()
            .map(|o| list_move(o, None, &places, &facts, seen));
        let may_move = || {
            ls[1..=last]
                .iter()
                .any(|o| may_move_a_list(o, data, disturbed))
        };
        if !followed
            && !place_goes_last(operands, may_move)
            && !ls[..last].iter().any(|o| moves(o, function) && linked(o))
        {
            return;
        }
        if !crate::keys::moved_place_lift_enabled()
            || !ls[..last].iter().any(|o| moves(o, function))
        {
            return;
        }
        for operand in &mut ls[..=last] {
            if moves(operand, function) {
                self.lift_place_indices(operand, preamble, function, data, true);
                continue;
            }
            if is_literal(operand) {
                continue;
            }
            let tmp = if let Some(tp) = Self::operand_value_type(operand, function, data) {
                self.new_value_lift(function, &tp)
            } else if let Some(tp) = built_value_type(operand, data) {
                // A value built in a buffer this frame owns, by a call or by a literal: the temp
                // names it, and the buffer's own release stays the only one.
                let tmp = self.new_lift_var(function, &tp);
                function.set_skip_free(tmp);
                tmp
            } else {
                continue;
            };
            let value = std::mem::replace(operand, Value::Var(tmp));
            preamble.push(v_set(tmp, value));
        }
    }

    /// `@FR-E-Left` for a text operand: a text variable passed by VALUE (its parameter a
    /// `text`) is read by reference by the interpreter and the Rust backend, so a LATER operand
    /// that writes the variable — assigns it, or hands it to a parameter that is not a `text`
    /// value (a `&text`, an operator's stack position) — would change what the earlier operand
    /// reads.  Such an operand takes its value into a temp first: `t[overwrite(t)]` reads the
    /// text `t` held before `overwrite` ran.  A later operand that only reads `t`
    /// (`t[len(t) - 1]`) leaves it in place.  `@FR-F-ParamText`: an operand that hands the
    /// same variable to a `&` parameter (`reset(s, s)`, `reset(x, x)` with `x` a `&text`) lets
    /// the CALLEE write it, wherever that operand stands, so the value is taken first too —
    /// read by reference, the parameter saw the rewritten bytes under the old length, or freed
    /// memory.  `LOFT_NO_COPY_WRITTEN_TEXT=1` leaves every one.
    fn copy_written_text_operands(
        &mut self,
        callee: u32,
        preamble: &mut Vec<Value>,
        ls: &mut [Value],
        function: &mut Function,
        data: &Data,
    ) {
        if ls.len() < 2
            || (callee as usize) >= data.definitions.len()
            || std::env::var("LOFT_NO_COPY_WRITTEN_TEXT").is_ok_and(|v| v != "0")
        {
            return;
        }
        let def = data.def(callee);
        let link_param = |k: usize| {
            def.attributes
                .get(k)
                .is_some_and(|a| matches!(a.typedef.base(), Type::RefVar(_)))
        };
        for j in 0..ls.len() {
            let Value::Var(x) = ls[j].unspan() else {
                continue;
            };
            let x = *x;
            let by_value = def
                .attributes
                .get(j)
                .is_some_and(|a| matches!(a.typedef.base(), Type::Text(_)));
            let text_var = match function.tp(x).base() {
                Type::Text(_) => true,
                Type::RefVar(inner) => matches!(inner.base(), Type::Text(_)),
                _ => false,
            };
            // An earlier operand that is `x`'s place handed to a `&`: it writes nothing as it
            // is evaluated, the callee does, after every operand.
            let linked_before = ls[..j]
                .iter()
                .enumerate()
                .any(|(k, o)| link_param(k) && names_place_of(o, x, data));
            // The names are asked for last: most operands are no text taken by value, and the
            // answer for one is a fresh vector.
            if !by_value
                || !text_var
                || !(linked_before || {
                    let names = Self::names_of_text(x, function);
                    ls[j + 1..]
                        .iter()
                        .any(|later| names.iter().any(|&n| writes_var(later, n, data)))
                })
            {
                continue;
            }
            let tmp = self.new_lift_var(function, &Type::Text(Deps::none()));
            preamble.push(v_set(tmp, Value::Var(x)));
            ls[j] = Value::Var(tmp);
        }
    }

    /// `@FR-E-Left` for a VECTOR operand: the vector an element
    /// read indexes is a reference to its store, so an index that writes the vector —
    /// replaces it through a `&` parameter, writes an element, pushes through a plain
    /// parameter — changed what the read saw: `v[set(v)]` read the NEW vector.  The operand
    /// takes its value first: a store minted for it (`OpDatabase` of the element type's
    /// `main_vector<T>` record, freed at scope exit as every lift is), the vector copied in
    /// (`OpAppendVector`, as `u = v` copies), and the read indexes the copy.  Only an index
    /// that WRITES it (`writes_vector`) pays the copy: `v[len(v) - 1]` reads in place.  An
    /// element type with no `main_vector<T>` in the program (no vector of it was ever minted)
    /// keeps the read in place.  `LOFT_NO_COPY_WRITTEN_VECTOR=1` leaves every one.
    fn copy_written_vector_operands(
        &mut self,
        callee: u32,
        preamble: &mut Vec<Value>,
        ls: &mut [Value],
        function: &mut Function,
        data: &Data,
    ) {
        if ls.len() < 3
            || (callee as usize) >= data.definitions.len()
            || !matches!(
                data.def(callee).name(),
                "OpGetVector" | "OpGetVectorNullable" | "OpVectorRef" | "OpVectorRefNullable"
            )
            || std::env::var("LOFT_NO_COPY_WRITTEN_VECTOR").is_ok_and(|v| v != "0")
        {
            return;
        }
        let Some(elem) = self.written_vector(ls, function, data) else {
            return;
        };
        let elem_def = data.type_def_nr(&elem);
        if elem_def == u32::MAX {
            return;
        }
        let tp = Value::Int(i32::from(data.def(elem_def).known_type()));
        if let Some(field) =
            self.copy_vector_into_lift(ls[0].clone(), &elem, tp, preamble, function, data)
        {
            ls[0] = field;
        }
    }

    /// The element type of the vector `ls` reads an element of, where a later operand may write it:
    /// a variable's, or one a `-> &T` call with an effect of its own reaches.  That call runs once,
    /// where it stands, so what it reached is read before the index moves it (`@FR-E-Place`).
    fn written_vector(&self, ls: &[Value], function: &Function, data: &Data) -> Option<Type> {
        match ls[0].unspan() {
            Value::Var(x) => {
                // A `&vector` parameter reads through its link to the caller's vector.
                let Type::Vector(elem, _) = function.tp(*x).peel_link() else {
                    return None;
                };
                ls[1..]
                    .iter()
                    .any(|later| writes_vector(later, *x, data))
                    .then(|| elem.as_ref().clone())
            }
            Value::Call(_, args)
                if crate::keys::moved_place_lift_enabled()
                    && starts_at_an_acting_call(&ls[0], data)
                    && ls[1..]
                        .iter()
                        .any(|later| may_move_a_list(later, data, self.disturbed)) =>
            {
                match args.as_slice() {
                    [_, _, Value::Int(row)] => element_of(*row, data),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// A vector's CONTENTS taken into a store of its own: a `__lift_N` minted as the element
    /// type's `main_vector<T>` record (freed at scope exit as every lift is) and `src` copied
    /// in (`OpAppendVector`, as `u = v` copies), pushed on `preamble`.  Answers the vector field
    /// of the copy, `None` when the program has no `main_vector<T>` for the element type (no
    /// vector of it was ever minted) — the caller then leaves its operand as it was.  `tp` is
    /// the element's record type as the append ops take it.
    fn copy_vector_into_lift(
        &mut self,
        src: Value,
        elem: &Type,
        tp: Value,
        preamble: &mut Vec<Value>,
        function: &mut Function,
        data: &Data,
    ) -> Option<Value> {
        let wrapper = data.def_nr(&data.vector_wrapper_name(elem));
        let vec_def = data.def_nr(&Type::Vector(Box::new(elem.clone()), Deps::none()).name(data));
        if [wrapper, vec_def].contains(&u32::MAX) {
            return None;
        }
        let known = |d: u32| Value::Int(i32::from(data.def(d).known_type()));
        let tmp = self.new_lift_var(function, &Type::Reference(wrapper, Deps::none()));
        let field = Value::Call(
            data.def_nr("OpGetField"),
            vec![Value::Var(tmp), Value::Int(0), known(vec_def)],
        );
        preamble.push(Value::Call(
            data.def_nr("OpDatabase"),
            vec![Value::Var(tmp), known(wrapper)],
        ));
        preamble.push(Value::Call(
            data.def_nr("OpSetInt4"),
            vec![Value::Var(tmp), Value::Int(0), Value::Int(0)],
        ));
        preamble.push(Value::Call(
            data.def_nr("OpAppendVector"),
            vec![field.clone(), src, tp],
        ));
        Some(field)
    }

    /// `@FR-E-Asgn-Compound` for a text append: `place += e` reads the place's value, then
    /// reduces `e`, then writes the place.  The append reads its place when it runs, after `e`,
    /// so a right side that WRITES the variable would have its write kept and the old value lost.
    /// A write a body shows is refused before this runs (`@C215`, `check_compound_writes`); what
    /// reaches here is a `&text` handed to a function VALUE (`s += f(s)`), which may be any
    /// function.  The variable's value is taken into a temp first, then the right
    /// side into another, and the variable is set back before the append.  A right side that only
    /// reads the place (`s += len(s)`) pays nothing.  A text field or element is a temp already
    /// (`assign_var_nr`).  `LOFT_NO_COMPOUND_OLD_VALUE=1` leaves every append as it is.
    ///
    /// A LIST append through a function value keeps what its right side appended to the same
    /// list, and the right side's value follows it.
    fn read_compound_place_first(
        &mut self,
        callee: u32,
        preamble: &mut Vec<Value>,
        ls: &mut [Value],
        function: &mut Function,
        data: &Data,
    ) {
        if ls.len() < 2
            || (callee as usize) >= data.definitions.len()
            || !crate::keys::compound_old_value_enabled()
        {
            return;
        }
        match data.def(callee).name() {
            "OpAppendText" | "OpAppendStackText" => {
                let Value::Var(x) = ls[0].unspan() else {
                    return;
                };
                let x = *x;
                let text_var = match function.tp(x).base() {
                    Type::Text(_) => true,
                    Type::RefVar(inner) => matches!(inner.base(), Type::Text(_)),
                    _ => false,
                };
                if !text_var || !writes_var(&ls[1], x, data) {
                    return;
                }
                let text = Type::Text(Deps::none());
                let old = self.new_value_lift(function, &text);
                preamble.push(v_set(old, Value::Var(x)));
                let rhs = self.new_value_lift(function, &text);
                let value = std::mem::replace(&mut ls[1], Value::Var(rhs));
                preamble.push(v_set(rhs, value));
                preamble.push(v_set(x, Value::Var(old)));
            }
            _ => {}
        }
    }

    /// Does `operand` answer the same whenever it is evaluated relative to `hoisted`: a
    /// constant, a variable `hoisted` does not write, a `&` reference to one, or an operator
    /// over such values that takes and answers values only (arithmetic, comparison,
    /// conversion)?  Anything that reads a record or calls a function may see, or cause, a
    /// difference, and answers no.
    fn reads_no_state(
        operand: &Value,
        hoisted: &[Value],
        function: &Function,
        data: &Data,
    ) -> bool {
        let writes = |v: u16| {
            hoisted.iter().any(|op| {
                op.any_node(&mut |n| match n {
                    Value::Set(w, _) => *w == v,
                    Value::Call(d, a) => {
                        data.def(*d).name == "OpCreateStack"
                            && matches!(a.first().map(Value::unspan), Some(Value::Var(w)) if *w == v)
                    }
                    _ => false,
                })
            })
        };
        match operand.unspan() {
            Value::Null
            | Value::Int(_)
            | Value::Long(_)
            | Value::Float(_)
            | Value::Single(_)
            | Value::Boolean(_)
            | Value::Enum(..)
            | Value::Text(_) => true,
            Value::Var(v) => {
                let value = crate::data::is_scalar(function.tp(*v))
                    || matches!(function.tp(*v).base(), Type::Text(_));
                !value || !writes(*v)
            }
            Value::Call(d, args) => {
                let def = data.def(*d);
                let def_body = data.body(*d);
                let name = def.name();
                if name == "OpCreateStack" {
                    return matches!(args.first().map(Value::unspan), Some(Value::Var(_)));
                }
                let value =
                    |tp: &Type| crate::data::is_scalar(tp) || matches!(tp.base(), Type::Text(_));
                let value_operator = name.starts_with("Op")
                    && matches!(def_body.code(), Value::Null)
                    && value(def.returned())
                    && def
                        .attributes()
                        .iter()
                        .all(|a| !a.constant && value(&a.typedef))
                    && (!def.attributes().is_empty() || name.ends_with("FromNull"));
                value_operator
                    && args
                        .iter()
                        .all(|a| Self::reads_no_state(a, hoisted, function, data))
            }
            _ => false,
        }
    }

    /// The type of the temp that holds `operand`'s VALUE: a scalar or a text.  `None` for
    /// anything else, which is passed by reference and so has no value to take early.
    /// `@FR-E-Left` for a PLACE operand: every index of a projection chain (`OpGetVector(v, size,
    /// i)`, through further projections to the root) that runs a call is evaluated into a temp
    /// pushed on `preamble`, in source order, and the place reads the temp.  The chain itself
    /// stays in the operand, so the place is still the one the write addresses.  With `every`,
    /// each index that is no literal is lifted, as a right side that binds the root needs
    /// ([`Self::lift_rebound_place`]).
    pub(super) fn lift_place_indices(
        &mut self,
        place: &mut Value,
        preamble: &mut Vec<Value>,
        function: &mut Function,
        data: &Data,
        every: bool,
    ) {
        lift_indices(
            place,
            preamble,
            function,
            data,
            (every, true),
            &mut |f, tp| self.new_lift_var(f, tp),
        );
    }

    /// `@FR-E-Left` for a record operand that is no place: a literal or an update built in its
    /// work-ref, an `if`, a `match`, a block or a `??` answering a record (@PLN236 P5-D5).
    /// Left in the call, it ran after a later operand's hoisted call; bound to a temp ahead of
    /// it, its side effects come first.  The temp is a VIEW, typed with the deps of what the
    /// operand answers ([`lift_view_deps`]): the work-ref the literal was built in, the locals
    /// an `if` chooses between.  So it is never freed, and the store's owner — the work-ref or
    /// the local — releases it as before.  A variable or a projection is a place, read by the
    /// callee where it stands (`None`), as is an operand whose source cannot be named.
    fn built_operand_view_type(operand: &Value, function: &Function, data: &Data) -> Option<Type> {
        let tp = match operand.unspan() {
            Value::Block(b) => b.result.clone(),
            Value::If(_, then, _) => Self::operand_raw_type(then, function, data)?,
            _ => return None,
        };
        if !crate::data::is_dbref(tp.base()) {
            return None;
        }
        let deps = lift_view_deps(operand, data)?;
        Some(tp.without_deps().with_deps(&Deps::frame(deps)))
    }

    /// The type an operand answers, as [`Self::operand_value_type`] reads it, before it asks
    /// whether a temp can hold it.
    fn operand_raw_type(operand: &Value, function: &Function, data: &Data) -> Option<Type> {
        match operand.unspan() {
            Value::Call(d, _) => Some(data.def(*d).returned().clone()),
            Value::Var(v) => Some(function.tp(*v).clone()),
            Value::Block(b) => Some(b.result.clone()),
            Value::If(_, then, _) => Self::operand_raw_type(then, function, data),
            Value::Insert(ops) => Self::operand_raw_type(ops.last()?, function, data),
            _ => None,
        }
    }

    pub(super) fn operand_value_type(
        operand: &Value,
        function: &Function,
        data: &Data,
    ) -> Option<Type> {
        let tp = match operand.unspan() {
            Value::Call(d, _) => data.def(*d).returned().clone(),
            Value::Var(v) => function.tp(*v).clone(),
            Value::Block(b) => b.result.clone(),
            Value::If(_, then, _) => return Self::operand_value_type(then, function, data),
            Value::Insert(ops) => return Self::operand_value_type(ops.last()?, function, data),
            Value::CallRef(f, _) => match function.tp(*f).base() {
                Type::Function(_, ret, ..) => ret.as_ref().clone(),
                _ => return None,
            },
            _ => return None,
        };
        if crate::data::is_scalar(&tp) {
            Some(tp.without_deps())
        } else if matches!(tp.base(), Type::Text(_)) {
            Some(Type::Text(Deps::none()))
        } else {
            None
        }
    }

    /// loft#1105 — the TYPE to bind an argument to when the @P290 bracket cannot NAME the store
    /// its value will lie in, at a call whose return may borrow it.
    ///
    /// `Some(tp)` is the callee's PARAMETER shape — the type the argument is converted to
    /// regardless — carrying the DEPS the value itself borrows ([`lift_view_deps`]).
    ///
    /// The deps are the load-bearing half.  The parameter's declared type has none, and a
    /// temp typed that way reads as the OWNER of a store it only VIEWS: `get_free_vars`
    /// emits a scope-exit free that releases the caller's container.  It is silent while the
    /// container is a local of the same frame — the store was dying at that scope exit
    /// anyway — and a use-after-free the moment the container OUTLIVES the call, which is
    /// why `pick(h[k], …)` corrupted a `hash` passed in as a parameter.
    ///
    /// So a value whose source cannot be named is NOT bound (`lift_view_deps` answers
    /// `None`), and the argument stays exactly as it was — the leak that is already there,
    /// which is the better of the two.
    ///
    /// Gated as its two siblings are, plus one exclusion of its own: a bare `Var` is already
    /// nameable and must not be re-bound, and an argument the bracket CAN name needs nothing.
    /// The inline-construction and tuple-element cases are tried first and handle their shapes
    /// more precisely — a construction is HOISTED rather than bound, because binding a work-ref
    /// that still holds null at bracket-emit time would read as covered while protecting
    /// nothing (loft#981).
    fn unnameable_borrow_source(
        arg: &Value,
        outer_call: u32,
        arg_idx: usize,
        data: &Data,
    ) -> Option<Type> {
        if outer_call == u32::MAX {
            return None;
        }
        let callee = data.def(outer_call);
        if !data.loft_defined(outer_call) {
            return None;
        }
        if matches!(callee.returned().base(), Type::Function(..)) {
            return None;
        }
        // Asked as the source-free asks it (`may_return_a_borrow`, `@FR-O-Proxy`): a callee whose
        // dep proxy names only its buffer while the oracle reads a borrow it cannot name
        // (`Join(base=?)`, a recursive join) still frees only when every argument is named, so an
        // argument left unbound here cost the caller that free — one record per call (loft#2918).
        // The oracle's reading counts only for an answer that holds a store: a scalar answer (a
        // generic instanced at `integer`) has nothing to free and nothing to witness.  It is asked
        // last, once an argument has passed every cheaper filter.
        // `LOFT_NO_ORACLE_BORROW_LIFT=1` asks the dep proxy alone.
        let proxy_borrows = callee.returns_borrowed_view();
        if !proxy_borrows
            && (crate::env_once!(std::env::var_os("LOFT_NO_ORACLE_BORROW_LIFT").is_some())
                || !crate::data::is_dbref(callee.returned().base()))
        {
            return None;
        }
        if matches!(arg.unspan(), Value::Var(_)) {
            return None;
        }
        // A value the bracket can name needs nothing — except a join one of whose arms BUILDS a
        // store in a buffer the caller frees (`v[0].n ?? mk()`, `?? TU`: a view of `v`, or the
        // default built in its buffer — a block of several statements ending in that buffer).  The bracket protects both roots, but the bind of the call's answer
        // copies or adopts against ONE witness, the base the oracle names, so on the default's
        // path it adopted the buffer's store, which the buffer's own free released again
        // (loft#2638).  Bound to a temp, the witness holds whichever arm ran.  A choice of two
        // named variables keeps its reading: both are protected and the answer is copied.
        // `LOFT_NO_JOIN_ARG_LIFT=1` leaves the join unbound.
        if crate::use_analysis::bracket_can_name(data, arg)
            && (crate::env_once!(std::env::var_os("LOFT_NO_JOIN_ARG_LIFT").is_some())
                || !arg.any_node(&mut |n| {
                    matches!(n, Value::Block(b) if b.operators.len() > 1
                        && matches!(b.operators.last().map(Value::unspan), Some(Value::Var(_))))
                }))
        {
            return None;
        }
        let tp = callee.attributes().get(arg_idx)?.typedef.clone();
        // Only an argument that CARRIES a store needs a witness at all — asked through
        // `base`, because a NULLABLE parameter (`s: S?`) is `Optional(Reference(S))` and
        // carries exactly the store its non-null twin does.  Asked on the raw type this
        // declined every nullable parameter, so a `??` argument at one was never lifted and
        // kept leaking the callee's minted store while the dense twin was cured.
        if !crate::data::is_dbref(tp.base()) {
            return None;
        }
        let deps = lift_view_deps(arg, data)?;
        if !proxy_borrows && !crate::use_analysis::may_return_a_borrow(data, outer_call) {
            return None;
        }
        Some(tp.with_deps(&Deps::frame(deps)))
    }

    /// loft#1029 — the work-ref an INLINE-built argument yields, when the callee's return
    /// may borrow it.
    ///
    /// `Some(w)` for a value block that fills a work-ref and ends in it — the shape the
    /// parser gives `S { … }` / a collection literal in argument position — at a call whose
    /// return names a visible parameter (`returns_borrowed_view`). `w` is a function-scope
    /// slot this frame already allocates and frees, so hoisting the block moves nothing's
    /// ownership; it only lets the call site NAME the borrow source.
    ///
    /// Gated on `returns_borrowed_view` on purpose. Every other call is already correct as
    /// it stands, and hoisting an argument reorders it relative to its left-hand siblings —
    /// a cost worth paying only where the alternative is a leak.
    fn inline_built_borrow_source(
        &self,
        arg: &Value,
        outer_call: u32,
        data: &Data,
    ) -> Option<(u16, Option<u16>)> {
        // `scan_args` runs for argument lists with no enclosing DEF as well (the
        // `u32::MAX` no-call sentinel), and `Data::def` asserts on it. Nothing to decide
        // there: with no callee there is no return that could borrow the argument.
        if outer_call == u32::MAX {
            return None;
        }
        let callee = data.def(outer_call);
        // Only a call into a LOFT-DEFINED body, which is what the @P290 copy-or-adopt
        // bracket serves. A native accessor answers a borrowed view too (`OpGetText` is
        // `text[v1]`), but it never goes through that machinery, so hoisting its argument
        // buys nothing — and it is reached in EXPRESSION position, where the preamble is
        // not a statement list: the hoisted ops were rendered into the argument parens and
        // `--native` rejected the call.
        if !data.loft_defined(outer_call) {
            return None;
        }
        // A callee returning a CLOSURE is not a heap return, and `returns_borrowed_view`
        // is documented as a heap-return ownership read: a `Type::Function` return carries
        // `CALLEE_FRAME`-tagged deps (a closure-internal frame var, never an attr index)
        // and its own debug assert says such a dep must not reach it.  This bracket serves
        // heap returns alone — the shape test below names them — so the ownership question
        // is asked only of a callee that has one.  Without the gate, `fn make_adder(b) ->
        // fn(integer) -> integer` tripped that assert before any of its own work ran.
        if matches!(callee.returned().base(), Type::Function(..)) {
            return None;
        }
        if !callee.returns_borrowed_view() {
            return None;
        }
        let Value::Block(bl) = arg else {
            return None;
        };
        // At least one construction op plus the trailing `Var` — a bare `{ v }` has
        // nothing to hoist and is already a nameable value.
        if bl.operators.len() < 2
            || !matches!(
                bl.result.base(),
                Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
            )
        {
            return None;
        }
        let Value::Var(w) = bl.operators.last()?.unspan() else {
            return None;
        };
        // The block must MINT ITS STORE INTO A SLOT THAT OUTLIVES THE HOIST. Its result dep
        // names that slot — the owner — and the dep the block already carries is the fact
        // itself, so nothing here keeps a second list of it. (Not `is_work_ref`: that set
        // is the return-delivery materialiser's own register and does not contain the
        // parser's object work-ref — measured, it answers false for the `__ref_1` this very
        // shape builds into.)
        let [owner] = bl.result.depend()[..] else {
            return None;
        };
        // The owner's declaration must ENCLOSE the statement list we are hoisting into, so
        // the moved ops land inside its lifetime and nothing changes about who frees the
        // store. `self.stack` is the chain of scopes currently open, so this asks the real
        // question — a numeric `<=` would not, because scope numbers are allocated in
        // encounter order and an earlier SIBLING also compares less while enclosing nothing.
        if !self.scope_encloses(owner) {
            return None;
        }
        // The tail names either that same owner — `S { … }`, whose block fills `__ref_N`
        // and yields it — or a VIEW the block opened at its own scope: a vector literal
        // fills `__vdb_N` one level up and yields `_vec_N`, a view of it. The second is
        // still ownership-neutral, because the store's owner is `__vdb_N` and that is not
        // moving; what moves is the view's DECLARATION, out of a block that ceases to
        // exist. So the block's scope has to be absorbed into the one we hoist into, or
        // `var_scope` would keep pointing those vars at a scope no emitted code opens and
        // slot assignment would place them against a sibling's zone.
        if self.scope_encloses(*w) {
            // The block disappears whatever its tail: a vector literal whose view is declared
            // outside still declares its element records (`_elm_N`) at its own scope, which no
            // emitted code opens once it is hoisted (`@FR-B-Scope`).  So does a struct literal
            // with a vector field: its element records sit at the struct block's scope, while its
            // tail, the owner, is declared outside and keeps its entry.
            // `LOFT_NO_STRUCT_LITERAL_ABSORB=1` keeps a struct literal's block scope as before.
            let absorb = (matches!(bl.result.base(), Type::Vector(_, _))
                || !crate::env_once!(std::env::var_os("LOFT_NO_STRUCT_LITERAL_ABSORB").is_some()))
            .then_some(bl.scope);
            Some((*w, absorb))
        } else if self.var_scope.get(w) == Some(&bl.scope) {
            Some((*w, Some(bl.scope)))
        } else {
            None
        }
    }

    /// Is `v` declared in a scope that is still OPEN — the one being scanned or one
    /// enclosing it?  That is the condition for moving code into the current statement
    /// list and still being inside `v`'s lifetime.
    fn scope_encloses(&self, v: u16) -> bool {
        self.var_scope
            .get(&v)
            .is_some_and(|sc| *sc == self.scope || self.stack.contains(sc))
    }

    /// The A5.6 hoistable preamble: `Insert([Set(v₁, …), …, Set(vₙ, …), value])` where
    /// every `Set` is a pre-init (`Null`, or `""` for a text local) and at least one `vᵢ`
    /// OWNS a heap store.  One `Set` is the shape the `Value::Block` arm returns
    /// for a value block that yields an owned temp — a `#reading file` read, a `??` join;
    /// several are the pre-inits `scan_if` emits for the locals an `if` arm defines (an
    /// owned keyed literal `m` alongside its borrowed element cursor `_elm_1`, or a
    /// value-struct `==` in an `&&` arm binding one `__veq` per operand).  [`Self::scan_args`]
    /// lifts every `Set` into the enclosing statement list so each slot's `first_def` lives
    /// OUTSIDE the argument expression; a `Set` left inside it puts `ConvRefFromNull` on the
    /// eval stack between two arguments (`leak_check::check_arg_ref_allocs`).
    ///
    /// One home for the question, because two places ask it: `scan_args`, which does
    /// the hoisting, and the `Value::Span` arm of [`Self::scan`], which must drop a
    /// span that would otherwise hide this Insert from `scan_args`' `if let
    /// Value::Insert`.  While only `scan_args` knew the shape, a span-wrapped one
    /// stayed inside the argument: `println("{len(f#read(8) as vector<single>)}")`
    /// left the temp's declaration in an expression slot, which native emitted
    /// literally as a `let` statement inside an argument list — rustc "expected
    /// expression, found `let` statement" — and which nothing then freed.
    pub(super) fn is_null_init_preamble(ops: &[Value], function: &Function) -> bool {
        let is_pre_init = |op: &Value| match op {
            Value::Set(_, val) => {
                matches!(val.as_ref(), Value::Null)
                    || matches!(val.as_ref(), Value::Text(s) if s.is_empty())
            }
            _ => false,
        };
        ops.len() >= 2
            && ops[..ops.len() - 1].iter().all(is_pre_init)
            && ops[..ops.len() - 1].iter().any(|op| {
                matches!(op, Value::Set(v, val)
                    if matches!(val.as_ref(), Value::Null) && function.tp(*v).is_heap_owned())
            })
    }

    /// True when `v` writes the work-ref that a `&`-argument's `OpCreateStack` then
    /// borrows — the `Set(__ref_N, …)` the parser emits for a non-`Var` `&`-source,
    /// either bare or wrapped with the overwrite-`OpFreeRef` a re-assigned work-ref
    /// carries (loft#745).  `scan_args` hoists these out of the argument so the
    /// work-ref lives at function scope and its slot survives the call.
    /// The guarded mint `Parser::null_local_slot` emits for `var`:
    /// `if OpRefIsNull(var) { … } else null`.
    fn is_null_slot_mint(op: &Value, var: u16, data: &Data) -> bool {
        matches!(op.unspan(), Value::If(test, _, _)
            if matches!(test.unspan(), Value::Call(d_nr, a)
                if data.def(*d_nr).name == "OpRefIsNull"
                    && matches!(a.as_slice(), [Value::Var(t)] if *t == var)))
    }

    fn is_ref_materialisation(v: &Value, function: &Function, data: &Data) -> bool {
        let writes_work_ref = |op: &Value| matches!(op, Value::Set(v_nr, _) if function.label(*v_nr).starts_with("__ref_"));
        match v {
            Value::Set(_, _) => writes_work_ref(v),
            // The free targets the work-ref's PREVIOUS value and belongs with the write,
            // so the pair hoists as one unit.  A wrapper holding anything else is not a
            // materialisation and stays inside the argument.
            Value::Insert(inner) => {
                inner.iter().any(writes_work_ref)
                    && inner.iter().all(|op| {
                        writes_work_ref(op)
                            || matches!(op, Value::Call(d_nr, _)
                                if data.def(*d_nr).name == "OpFreeRef")
                    })
            }
            _ => false,
        }
    }

    /// loft#506 — a computed-lvalue `&`-WRITE-BACK argument.  The arg is
    /// `Insert([Set(wv, orig), OpCreateStack(wv)])` where `orig` reads a heap lvalue
    /// (`OpGetVector`/`OpGetField`).  When the callee WHOLE-REASSIGNS this `&`-param (a
    /// `Set(param, non-Null)` through the ref — a write-back), the reassignment FREES the
    /// displaced record; if the arg aliased the caller's element that would free the
    /// element (corruption).  So capture `orig` into a FRESH OWNED temp: the callee frees
    /// the COPY, the element's record survives, and after the call the temp's new record is
    /// copied back into the element.  Returns `(preamble, arg, postamble)` — the owned-copy
    /// setup, the `OpCreateStack(tmp)` argument, and the copy-back — or `None` (field
    /// mutation / not a computed lvalue → keep the default aliasing lowering).
    fn amp_writeback_owned_copy(
        &mut self,
        ops: &[Value],
        arg_idx: usize,
        outer_call: u32,
        function: &mut Function,
        data: &Data,
    ) -> Option<(Vec<Value>, Value, Value)> {
        if outer_call == u32::MAX || ops.len() != 2 {
            return None;
        }
        let Value::Set(wv, orig) = &ops[0] else {
            return None;
        };
        let wv = *wv;
        let orig = orig.unspan().clone();
        let is_place_call = match &orig {
            Value::Call(g, _) => {
                matches!(
                    data.def(*g).name(),
                    "OpGetVector" | "OpVectorRef" | "OpGetField"
                ) || data.def(*g).returned_ref
            }
            Value::CallRef(fv, _) => function
                .tp(*fv)
                .function_consts()
                .is_some_and(crate::data::ConstParams::ret_ref),
            _ => false,
        };
        if !is_place_call {
            return None;
        }
        // Does the callee whole-reassign the `&`-param at this position? (`Set(param, non-Null)`
        // through the ref — NOT `rebind_orig`, which is non-`&` reassignment-locality.)
        let attrs = data.def(outer_call).attributes();
        if arg_idx >= attrs.len() {
            return None;
        }
        let callee_vars = &data.bodies[outer_call as usize].variables;
        let param_var = callee_vars.var(attrs[arg_idx].var_name());
        if param_var == u16::MAX || !matches!(callee_vars.tp(param_var), Type::RefVar(_)) {
            return None;
        }
        let mut writes_back = false;
        data.bodies[outer_call as usize].code.walk(&mut |node| {
            if let Value::Set(v, rhs) = node
                && *v == param_var
                && !matches!(rhs.unspan(), Value::Null)
            {
                writes_back = true;
            }
        });
        if !writes_back {
            return None;
        }
        // loft#2149 — a struct-ENUM place is a record in the holder's bytes exactly as a struct
        // field is, so it takes the same owned copy; read through `base()` so a nullable one
        // (`Shape?`, discriminant 0 when absent) does too.
        let shape = match function.tp(wv) {
            Type::RefVar(inner) => inner.base().clone(),
            other => other.base().clone(),
        };
        let (struct_d, is_enum) = match shape {
            Type::Reference(d, _) => (d, false),
            Type::Enum(d, true, _) => (d, true),
            _ => return None,
        };
        let type_val = Value::Int(i32::from(data.def(struct_d).known_type()));
        let inner_tp = if is_enum {
            Type::Enum(struct_d, true, Deps::none())
        } else {
            Type::Reference(struct_d, Deps::none())
        };
        // A fresh OWNED temp via `new_lift_var` — registers the slot + scope-exit `OpFreeRef`
        // (var_scope / var_order / lift_vars) and an inline-ref entry init (no alloc); the
        // `OpDatabase` below allocates its store, freed at scope exit.
        let tmp = self.new_lift_var(function, &inner_tp);
        let db = data.def_nr("OpDatabase");
        let cp = data.def_nr("OpCopyRecord");
        let cs = data.def_nr("OpCreateStack");
        let preamble = vec![
            Value::Call(db, vec![Value::Var(tmp), type_val.clone()]),
            Value::Call(cp, vec![orig.clone(), Value::Var(tmp), type_val.clone()]),
        ];
        let arg = Value::Call(cs, vec![Value::Var(tmp)]);
        let copy_back = Value::Call(cp, vec![Value::Var(tmp), orig.clone(), type_val]);
        // A struct-enum the callee set to null comes back as the null sentinel, and a record
        // copy FROM null writes nothing: the place takes its null as an assignment of `null`
        // writes it — discriminant word 0 (`@FR-L-Null`).
        let postamble = if is_enum {
            crate::data::v_if(
                Value::Call(data.def_nr("OpRefIsNull"), vec![Value::Var(tmp)]),
                Value::Call(
                    data.def_nr("OpSetInt4"),
                    vec![orig, Value::Int(0), Value::Int(0)],
                ),
                copy_back,
            )
        } else {
            copy_back
        };
        Some((preamble, arg, postamble))
    }

    /// #248 — does this scanned argument lower to an inline call (or an
    /// `Insert`/`Span` whose final op is one) that PRODUCES a heap value
    /// (vector / reference / struct-enum)?  Used by `scan_args` to force-lift a
    /// trailing heap-returning call argument when the call's receiver is a
    /// borrowed `OpCreateStack` ref — the interpreter arg-layout hazard #248.
    ///
    /// Unlike [`inline_struct_return`], this DOES match calls that return via a
    /// hidden caller work-ref (non-empty dep like `["??"]`): those are exactly
    /// the frame-growing inline calls that `inline_struct_return` skips but that
    /// still shift the receiver's stack slot.  Returns the owned element/struct
    /// type (empty dep) for the `__lift_N` temp, or `None`.
    fn heap_call_return(val: &Value, data: &Data) -> Option<Type> {
        // Peel `Span` / trailing-op-of-`Insert` to reach the producing call.
        let inner = match val.unspan() {
            Value::Insert(ops) => ops.last()?.unspan(),
            other => other,
        };
        let Value::Call(fn_nr, _) = inner else {
            return None;
        };
        let def = data.def(*fn_nr);
        // Only user/method bodies (n_* / t_*) — native helpers and the
        // OpCreateStack/OpVar* lowering ops never own a fresh return store here.
        if !data.loft_defined(*fn_nr) {
            return None;
        }
        match &def.returned {
            Type::Vector(elem, _) => Some(Type::Vector(elem.clone(), Deps::none())),
            Type::Reference(d_nr, _) => Some(Type::Reference(*d_nr, Deps::none())),
            Type::Enum(d_nr, true, _) => Some(Type::Enum(*d_nr, true, Deps::none())),
            _ => None,
        }
    }

    /// `@FR-G-Hold` — an inline generator call argument (`gen(…)`, `v as iterator<T>`, or one
    /// wrapped in `OpCursorKeep*`) whose enclosing call does not adopt the fresh handle itself
    /// (`inline_handle_needs_holder`).  Returns the whole `Type::Iterator` shape (`@FR-N-Shape`)
    /// so `scan_args` binds a `__lift_N` holder whether the call arrived bare, keep-wrapped,
    /// after hoisted inner lifts, or inside a tuple literal.  `LOFT_NO_INLINE_GEN_LIFT=1` leaves
    /// the handle unlifted.
    fn inline_generator_return(val: &Value, data: &Data, outer_call: u32) -> Option<Type> {
        fn is_fresh_gen(v: &Value, data: &Data) -> bool {
            let Value::Call(nr, cargs) = v.unspan() else {
                return false;
            };
            if (*nr as usize) >= data.definitions.len() {
                return false;
            }
            let d = data.def(*nr);
            if d.name().starts_with("OpCursorKeep") {
                cargs.first().is_some_and(|inner| is_fresh_gen(inner, data))
            } else {
                data.loft_defined(*nr) && matches!(d.returned.base(), Type::Iterator(..))
            }
        }
        if !crate::use_analysis::inline_handle_needs_holder(data, outer_call)
            || crate::env_once!(std::env::var_os("LOFT_NO_INLINE_GEN_LIFT").is_some())
            || !is_fresh_gen(val, data)
        {
            return None;
        }
        let Value::Call(g_nr, _) = val.unspan() else {
            return None;
        };
        Some(data.def(*g_nr).returned.clone())
    }
}

impl Scopes<'_> {
    /// `if c { v } else { call }` (either arm order) whose `call` answers an owned store
    /// ([`Scopes::inline_struct_return`]) and whose other arm is a variable: the same `If` with
    /// the call lifted into a `__lift_N` temp inside its arm, handed off where the outer call
    /// consumes that argument.  `None` for any other value.
    fn lift_owned_coalesce_arm(
        &mut self,
        val: &Value,
        data: &Data,
        function: &mut Function,
        (arg_idx, copied_arg, moved_arg): (usize, Option<usize>, Option<usize>),
    ) -> Option<Value> {
        if crate::env_once!(std::env::var_os("LOFT_NO_COALESCE_ARM_LIFT").is_some()) {
            return None;
        }
        let Value::If(cond, then, els) = val.unspan() else {
            return None;
        };
        let call_arm = |arm: &Value| matches!(arm.unspan(), Value::Call(..));
        let var_arm = |arm: &Value| matches!(arm.unspan(), Value::Var(_));
        let lift_then = call_arm(then) && var_arm(els);
        if !(lift_then || (var_arm(then) && call_arm(els))) {
            return None;
        }
        let call = if lift_then { then } else { els };
        let tp = self.inline_struct_return(call, data, u32::MAX, function)?;
        let tmp = self.new_lift_var(function, &tp);
        // A source the outer call consumes (`OpReplaceKeyed`) hands the temp's store over, as
        // the bare call argument's lift does.
        self.mark_lift_handoff(tmp, arg_idx, copied_arg, moved_arg);
        let set = self.lift_set(tmp, (**call).clone(), function, data);
        let lifted = Value::Insert(vec![set, Value::Var(tmp)]);
        let (t, e) = if lift_then {
            (lifted, (**els).clone())
        } else {
            ((**then).clone(), lifted)
        };
        Some(Value::If(cond.clone(), Box::new(t), Box::new(e)))
    }
}
