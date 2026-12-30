// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! Where a collection's elements LIVE: the hidden backing (`__vdb_N` literal store or `__ref_N`
//! call buffer) a vector or tuple member is bound to, and the work-ref a construction delivers to
//! its target.

use super::arm_lift::is_discharge_hoist;
use crate::data::{Data, DefType, Type, Value};
use crate::fxhash::FxHashMap as HashMap;
use crate::variables::Function;

/// The locals a value branch hands back as its arm tails — the sources the statement form
/// `if c { x = a } else { x = b }` copies from.
///
/// Walks exactly the shapes `Scopes::sink_set_into_arms` writes out: an `if`'s two arms, a
/// block's and an `Insert`'s last operator.  It is asked only about a value that function
/// accepted, so every block on a tail path is already known to be a value block and is not
/// tested again here.  Any other node is a tail that is not a variable (a call, `null`), so it
/// names no source whose release could move.
/// The literal backings (`__vdb_N`) each vector local is bound to, anywhere in `code`: the
/// `Set(v, OpGetField(__vdb_N, …))` a vector literal lowers to.  A rebind of `v` displaces
/// whichever of them it held.
pub(super) fn vector_literal_backings(
    code: &Value,
    function: &Function,
    data: &Data,
) -> HashMap<u16, Vec<u16>> {
    let mut out: HashMap<u16, Vec<u16>> = HashMap::default();
    code.walk(&mut |n| {
        if let Value::Set(v, rhs) = n.unspan()
            && let Some(b) = literal_backing_of(rhs, function, data)
        {
            let list = out.entry(*v).or_default();
            if !list.contains(&b) {
                list.push(b);
            }
        }
    });
    out
}

/// The backing of the snapshot each literal backing was built from (`@FR-H-Drop`, loft#2993): a
/// literal that reads the vector it replaces copies the old elements into `_build_src_N` first
/// (`@FR-I-Comp`), and the rebind's end releases them there.  The next literal bound to the local
/// a snapshot was filled from is the one built from it.
pub(super) fn snapshot_backings(
    code: &Value,
    function: &Function,
    data: &Data,
) -> HashMap<u16, Vec<u16>> {
    let mut out: HashMap<u16, Vec<u16>> = HashMap::default();
    if !crate::keys::snapshot_release() {
        return out;
    }
    let append = data.def_nr("OpAppendVector");
    let mut sources: HashMap<u16, u16> = HashMap::default();
    let mut waiting: HashMap<u16, Vec<u16>> = HashMap::default();
    code.walk(&mut |n| match n.unspan() {
        Value::Set(v, rhs) => {
            let Some(b) = literal_backing_of(rhs, function, data) else {
                return;
            };
            if function.label(*v).starts_with("_build_src_") {
                sources.insert(*v, b);
            } else if let Some(taken) = waiting.remove(v) {
                out.entry(b).or_default().extend(taken);
            }
        }
        Value::Call(d, args) if *d == append => {
            if let (Some(Value::Var(src)), Some(Value::Var(from))) = (
                args.first().map(Value::unspan),
                args.get(1).map(Value::unspan),
            ) && let Some(&b) = sources.get(src)
            {
                waiting.entry(*from).or_default().push(b);
            }
        }
        _ => {}
    });
    out
}

/// The call buffers (`__ref_N`) each vector local is bound through, anywhere in `code`: the hidden
/// return buffer a `Set(v, f(…, __ref_N))` hands the callee.  A rebind of `v` displaces the
/// value the call delivered into whichever of them it held.
pub(super) fn vector_call_buffers(code: &Value, function: &Function) -> HashMap<u16, Vec<u16>> {
    let mut out: HashMap<u16, Vec<u16>> = HashMap::default();
    code.walk(&mut |n| {
        if let Value::Set(v, rhs) = n.unspan()
            && let Some(b) = producer_of(rhs, function)
        {
            let list = out.entry(*v).or_default();
            if !list.contains(&b) {
                list.push(b);
            }
        }
    });
    out
}

/// `@FR-O-Owner` for a vector local whose elements have a drop cascade: the locals whose every
/// value comes from a PRODUCER of their own — a call buffer its binds hand their callee, or a
/// literal backing — so that exactly one producer names the value at a time and every other
/// holds the sentinel.  A rebind then releases the producers by name
/// (`Scopes::producer_owned_rebind`), and nothing asks at run time which one held it.
///
/// Answers each such local with its call buffers.  A local qualifies when it is a plain local
/// (no argument, capture or compiler temporary), every bind is a call handed one of its buffers,
/// a literal backing or the null pre-init, its deps name only its producers, and no other
/// statement hands its buffers to a call: a buffer shared with another bind could hold that
/// bind's value, which a release by name would take.  Any other local keeps the run-time
/// release (`Scopes::vector_call_rebind`), which asks store identity and so is right for these
/// shapes too, only slower and opaque.
pub(super) fn producer_owned_vectors(
    code: &Value,
    function: &Function,
    data: &Data,
    call_buffers: &HashMap<u16, Vec<u16>>,
    backings: &HashMap<u16, Vec<u16>>,
) -> HashMap<u16, Vec<u16>> {
    let mut out: HashMap<u16, Vec<u16>> = HashMap::default();
    if std::env::var_os("LOFT_NO_PRODUCER_OWNED").is_some() {
        return out;
    }
    let null_test = [data.def_nr("OpRefIsNull"), data.def_nr("OpConvBoolFromRef")];
    for (&v, bufs) in call_buffers {
        let Type::Vector(elem, _) = function.tp(v).base() else {
            continue;
        };
        if data.drop_cascade_nr(data.collection_def_nr(elem)) == u32::MAX
            || function.is_argument(v)
            || function.is_captured(v)
            || function.is_compiler_generated(v)
        {
            continue;
        }
        let lit = backings.get(&v).map_or(&[][..], Vec::as_slice);
        if !function
            .tp(v)
            .depend()
            .iter()
            .all(|d| bufs.contains(d) || lit.contains(d))
        {
            continue;
        }
        // A local that names no producer owns what it holds itself: `fn h() -> vector<H> { g(mk) }`
        // hands up the list a generic made, and leaves the buffer it was given alone (loft#3554).
        if function.tp(v).depend().is_empty() && super::drops::owned_list_hook() {
            continue;
        }
        // Every bind is one the producers account for, and every call handed a buffer of
        // `v`'s is the value of a bind of `v`.
        let mut ok = true;
        let mut own_calls = 0usize;
        let mut buffer_calls = 0usize;
        code.walk(&mut |n| match n.unspan() {
            Value::Set(x, rhs) if *x == v => match rhs.unspan() {
                Value::Null => {}
                _ if literal_backing_of(rhs, function, data).is_some() => {}
                _ if value_call_owner(rhs).is_some_and(|b| bufs.contains(&b)) => {}
                _ => match call_buffer_of(rhs, function)
                    .or_else(|| checked_buffer_of(rhs, function))
                {
                    Some(b) if bufs.contains(&b) => own_calls += 1,
                    _ => ok = false,
                },
            },
            Value::Call(d, args)
                if !null_test.contains(d)
                    && args
                        .iter()
                        .any(|a| matches!(a.unspan(), Value::Var(b) if bufs.contains(b))) =>
            {
                buffer_calls += 1;
            }
            _ => {}
        });
        if ok && own_calls == buffer_calls {
            out.insert(v, bufs.clone());
        }
    }
    // A buffer two locals share is no producer of either.
    let shared: Vec<u16> = call_buffers
        .iter()
        .flat_map(|(v, bufs)| bufs.iter().map(move |b| (*v, *b)))
        .filter(|(v, b)| {
            call_buffers
                .iter()
                .any(|(w, other)| w != v && other.contains(b) && !is_discharge_hoist(function, *w))
        })
        .map(|(v, _)| v)
        .collect();
    for v in shared {
        out.remove(&v);
    }
    out
}

/// The vector return buffer (`__ref_N`) a call right-hand side hands its callee, or `None`.
pub(super) fn call_buffer_of(rhs: &Value, function: &Function) -> Option<u16> {
    let Value::Call(_, args) = rhs.unspan() else {
        return None;
    };
    args.iter().find_map(|a| match a.unspan() {
        Value::Var(b)
            if (*b as usize) < function.count() as usize
                && function.label(*b).starts_with("__ref_")
                && matches!(function.tp(*b).base(), Type::Vector(_, _)) =>
        {
            Some(*b)
        }
        _ => None,
    })
}

/// The vector return buffer behind the value `rhs` DELIVERS: [`call_buffer_of`] read through the
/// value block that answers it — `{#ncr _ncr_N = f(…, __ref_M); <check>; _ncr_N }`, what
/// `f(…) ?? return` and `f(…)!` bind — from its last operator, or from the bind of the local that
/// operator names.  `None` for a join, whose arms deliver a buffer each.
pub(super) fn delivered_buffer_of(rhs: &Value, function: &Function) -> Option<u16> {
    let operators = match rhs.unspan() {
        Value::Block(bl) => &bl.operators,
        Value::Insert(ops) => ops,
        _ => return call_buffer_of(rhs, function),
    };
    let (last, before) = operators.split_last()?;
    if let Value::Var(t) = last.unspan() {
        let value = before.iter().rev().find_map(|op| match op.unspan() {
            Value::Set(w, value) if w == t => Some(value),
            _ => None,
        })?;
        return delivered_buffer_of(value, function);
    }
    delivered_buffer_of(last, function)
}

/// The literal backing behind a vector literal built in a block of its own
/// (`{#Vector _vec_N = OpGetField(__vdb_N, …); …; _vec_N }`), as `for x in [ … ]` names its source.
pub(super) fn delivered_literal_of(rhs: &Value, function: &Function, data: &Data) -> Option<u16> {
    let Value::Block(bl) = rhs.unspan() else {
        return None;
    };
    let (last, before) = bl.operators.split_last()?;
    let Value::Var(t) = last.unspan() else {
        return None;
    };
    before.iter().rev().find_map(|op| match op.unspan() {
        Value::Set(w, value) if w == t => literal_backing_of(value, function, data),
        _ => None,
    })
}

/// The `__lift_N` buffer a materialised collection view refills (`Insert([OpReplace*(..), Var(tmp)])`).
pub(super) fn materialised_buffer_of(rhs: &Value, function: &Function) -> Option<u16> {
    if let Value::Insert(ops) = rhs.unspan()
        && ops.len() == 2
        && matches!(ops[0].unspan(), Value::Call(..))
        && let Value::Var(tmp) = ops[1].unspan()
        && (*tmp as usize) < function.count() as usize
        && function.is_lift_temp(*tmp)
    {
        return Some(*tmp);
    }
    None
}

/// The owner of a call through a function value (`{ __ref_p2_N = f(…); __ref_p2_N }`): such a call
/// is handed no buffer, so the store it answers is given to one (`@FR-O-Owner`).
pub(super) fn value_call_owner(rhs: &Value) -> Option<u16> {
    if let Value::Block(bl) = rhs.unspan()
        && bl.name == "owned_fresh_bind"
        && let [first, last] = &bl.operators[..]
        && let (Value::Set(w, _), Value::Var(tail)) = (first.unspan(), last.unspan())
        && w == tail
    {
        return Some(*w);
    }
    None
}

/// The producer a bind's right-hand side fills: the buffer it hands its callee, or the owner of
/// what a function value answered.
pub(super) fn producer_of(rhs: &Value, function: &Function) -> Option<u16> {
    call_buffer_of(rhs, function)
        .or_else(|| {
            value_call_owner(rhs).filter(|&w| matches!(function.tp(w).base(), Type::Vector(_, _)))
        })
        .or_else(|| checked_buffer_of(rhs, function))
}

/// The buffer behind a call's answer under a `!` or a `?? return` (`{#ncr _ncr_N = f(…, __ref_M);
/// <check>; _ncr_N }`): the bound local names the whole answer, as where the call stands bare
/// (`@FR-H-Drop`).  `None` where the subject is a choice, whose arms fill a buffer each.
fn checked_buffer_of(rhs: &Value, function: &Function) -> Option<u16> {
    match rhs.unspan() {
        Value::Block(bl) if bl.name == "ncr" && !crate::keys::no_checked_producer() => {
            delivered_buffer_of(rhs, function)
        }
        _ => None,
    }
}

/// Does the frame ROTATE `c` through its call buffers (`OpPutRef(__ref_N, c)`, the swap that
/// hands the value back as the next call's buffer)?  Such a capture's store is held by a buffer
/// the rebound-capture facts do not name, so its record keeps borrowing it (`capture_adoption`)
/// and its buffer is no detachable backing (`rebound_captures`).
pub(super) fn rotated_through_buffers(code: &Value, data: &Data, c: u16) -> bool {
    let put = data.def_nr("OpPutRef");
    let mut hit = false;
    code.walk(&mut |n: &Value| {
        if let Value::Call(d, args) = n.unspan()
            && *d == put
            && matches!(args.get(1).map(Value::unspan), Some(Value::Var(x)) if *x == c)
        {
            hit = true;
        }
    });
    hit
}

/// The literal backing a vector local's right-hand side binds it to — `OpGetField(__vdb_N, …)` —
/// or `None` for any other value.
pub(super) fn literal_backing_of(rhs: &Value, function: &Function, data: &Data) -> Option<u16> {
    let Value::Call(d, args) = rhs.unspan() else {
        return None;
    };
    if *d != data.def_nr("OpGetField") {
        return None;
    }
    let Some(Value::Var(b)) = args.first().map(Value::unspan) else {
        return None;
    };
    ((*b as usize) < function.count() as usize && function.label(*b).starts_with("__vdb_"))
        .then_some(*b)
}

/// The work-ref a CONSTRUCTION block hands to its target, if that is what `rhs` is.
///
/// Deliberately not a bare `Var` at the top: `x = y` between two locals deep-copies, so both
/// keep their own store and both must release. Only a block/insert whose tail is a work-ref
/// delivers the record itself.
///
/// And the TAIL must be that work-ref by name, not merely resolve to one — which is why this
/// peels with [`block_tail_var`] rather than with [`drop_bearing_source`]. The two answer
/// different questions: `drop_bearing_source` says *which slot does this copy SOURCE name*, and
/// a tuple member read names the work-ref backing that member without the block having built
/// anything. Read through it, a PROJECTION block (`u = t.0.0`, materialised through a temp)
/// looked like a construction and the member's backing was marked handed-off — while the
/// binding it was handed to is a VIEW, which drops nothing, so the resource was released by
/// nobody.
pub(super) fn construction_work_ref(rhs: &Value, function: &Function) -> Option<u16> {
    match rhs.unspan() {
        Value::Block(_) | Value::Insert(_) => {
            let v = block_tail_var(rhs)?;
            let n = function.label(v);
            (n.starts_with("__ref_") || n.starts_with("__rref_")).then_some(v)
        }
        _ => None,
    }
}

/// The backing of vector local `v` when it lives in a scope OTHER than the ones being left:
/// `v`'s one dep, a literal's `__vdb_N` or the `__ref_N` buffer a call delivered it through.
/// A keyed collection is not asked — its records are the author's to release (`H-Drop-Not`),
/// and neither is a backing that is an ARGUMENT: that is the caller's buffer, a literal backing
/// renamed onto the return buffer included, and what it holds is being handed back.  Only a local
/// the program DECLARED is asked: a compiler temp with the same dep is a vector built INSIDE that
/// store — an inner vector of a nested literal — which the outer vector owns.  The source of a
/// loop whose element a closure captured is one the closure names (loft#3125), so it is asked.
pub(super) fn outer_collection_backing(
    function: &Function,
    v: u16,
    exited: &std::collections::HashSet<u16>,
    on_this_path: Option<u16>,
) -> Option<u16> {
    if !matches!(function.tp(v).base(), Type::Vector(_, _))
        || function.is_compiler_generated(v) && !function.is_captured(v)
    {
        return None;
    }
    // The backing the latest bind on THIS path filled, where the scan recorded one (loft#1607);
    // else the one the type names.
    let b = if let Some(b) = on_this_path {
        b
    } else {
        let [b] = function.tp(v).depend()[..] else {
            return None;
        };
        b
    };
    // A `__ref_N` that holds a RECORD is no backing: `v` views a field of it (`made().l`), and the
    // record's own release, which runs the hook of everything in it, is the one it has
    // (`@FR-H-Drop`).  Run here as well it ran twice.
    let holds_only_v = function.label(b).starts_with("__vdb_")
        || matches!(function.tp(b).base(), Type::Vector(_, _));
    (holds_only_v
        && is_backing_name(function, b)
        && !exited.contains(&b)
        && !function.is_argument(b))
    .then_some(b)
}

/// Is `b` a hidden backing a vector local's elements live in — its `__vdb_N`, or the `__ref_N`
/// buffer a call delivered it through?  Both are minted at the function's head.
pub(super) fn is_backing_name(function: &Function, b: u16) -> bool {
    let n = function.label(b);
    n.starts_with("__vdb_") || n.starts_with("__ref_")
}

/// The backing a vector bind fills: `OpGetField(<backing>, …)`, the shape the parser lowers a
/// vector copy into, or the call buffer (`__ref_N`) a call is handed.  A name bound in two
/// scopes has one type, whose dep names the LAST bind's backing (loft#2977).  `None` for any
/// other bind.
pub(super) fn bind_backing_of(value: &Value, function: &Function, data: &Data) -> Option<u16> {
    if let Value::Call(d, args) = value.unspan()
        && data.def(*d).name() == "OpGetField"
        && let Some(Value::Var(b)) = args.first().map(Value::unspan)
        && is_backing_name(function, *b)
    {
        return Some(*b);
    }
    if crate::keys::call_bind_backing() {
        return producer_of(value, function);
    }
    None
}

/// The backing a tuple member's value lives in, where that is one `__vdb_N` or `__ref_N`: named in
/// the member's type directly, or through the compiler temp a whole-tuple bind copied a vector
/// member into (`_tupcopy_N`, loft#1361), whose own one dep is the copy's backing.
pub(super) fn member_backing(function: &Function, member: &Type) -> Option<u16> {
    let [b] = member.depend()[..] else {
        return None;
    };
    // A dependency the member carries from a call (`??`, the callee's own buffer: `(mkf(), 1)`)
    // names no variable of this function, so nothing here backs it.
    if b >= function.count() {
        return None;
    }
    let n = function.label(b);
    if n.starts_with("__vdb_") || n.starts_with("__ref_") {
        return Some(b);
    }
    if function.is_compiler_generated(b) && matches!(function.tp(b).base(), Type::Vector(_, _)) {
        let [inner] = function.tp(b).depend()[..] else {
            return None;
        };
        let n = function.label(inner);
        return (n.starts_with("__vdb_") || n.starts_with("__ref_")).then_some(inner);
    }
    None
}

/// The work-ref whose record `rhs` delivers to its target: a construction bound directly
/// ([`construction_work_ref`]), or one handed to a function whose body hands that parameter
/// back WHOLE — `s = me(Bx { … })` with `fn me(self: Bx) -> Bx { self }`, where the call returns
/// the construction's own store and the binding adopts it.
///
/// Both deliver one record that the binding and the work-ref then both name, so every reader
/// that asks *"who owns what this value hands over?"* — the drop hand-off, the disarm, the view
/// test — asks it here.  Answered for the direct shape alone, the work-ref kept claiming the
/// store the binding adopted through the call: in a loop its reuse re-initialised that store
/// before a literal that read the binding had read it (loft#1575), and a droppable's hook ran
/// through both claimants.
pub(super) fn delivered_work_ref(rhs: &Value, function: &Function, data: &Data) -> Option<u16> {
    construction_work_ref(rhs, function).or_else(|| {
        let arg = handed_back_arg(rhs, data)?;
        // The argument is the construction itself while the scan reads it — its block, whose
        // tail is the work-ref — or, once lifted, that work-ref by name.
        if let Value::Var(w) = arg.unspan() {
            let n = function.label(*w);
            return (n.starts_with("__ref_") || n.starts_with("__rref_")).then_some(*w);
        }
        construction_work_ref(arg, function)
    })
}

/// `@FR-O-Move` — the lifted call result `rhs` hands to `v` whole, where `v` is passed to that
/// call as its HIDDEN return buffer (`x = id(__lift_1, x)`, `x = id(mk(n))` with `x` renamed onto
/// the return buffer): the callee answers the lift's store on every path, so `v` names it after
/// the bind as the lift does.  `None` for any other shape — a callee that may answer another
/// store, a buffer that is not `v` (that bind copies or joins), an argument that is not a lift.
pub(super) fn delivered_lift(rhs: &Value, function: &Function, data: &Data, v: u16) -> Option<u16> {
    let Value::Call(d, args) = call_tail(rhs)? else {
        return None;
    };
    if *d >= data.definitions() {
        return None;
    }
    let buffer_is_v = args.iter().enumerate().any(|(i, a)| {
        matches!(a.unspan(), Value::Var(x) if *x == v)
            && data.def(*d).attributes().get(i).is_some_and(|at| at.hidden)
    });
    if !buffer_is_v {
        return None;
    }
    let Value::Var(l) = handed_back_arg(rhs, data)?.unspan() else {
        return None;
    };
    (*l != v && function.label(*l).starts_with("__lift_")).then_some(*l)
}

/// The tail call of a value — through the blocks and the preamble `Insert`s a lift leaves.
fn call_tail(rhs: &Value) -> Option<&Value> {
    let mut tail = rhs.unspan();
    loop {
        match tail {
            Value::Block(bl) => tail = bl.operators.last()?.unspan(),
            Value::Insert(ops) => tail = ops.last()?.unspan(),
            _ => break,
        }
    }
    matches!(tail, Value::Call(..)).then_some(tail)
}

/// The argument of `rhs`'s tail call that the callee hands back WHOLE on every path — `a` of
/// `fn id(a: P) -> P { a }` — or `None`.  The one reading of "the call answers its argument's
/// store", shared by [`delivered_work_ref`] (a construction's work-ref) and [`delivered_lift`]
/// (a lifted call's result).
fn handed_back_arg<'v>(rhs: &'v Value, data: &Data) -> Option<&'v Value> {
    let Value::Call(d, args) = call_tail(rhs)? else {
        return None;
    };
    if *d >= data.definitions() {
        return None;
    }
    let def = data.def(*d);
    // Only a function whose body hands a PARAMETER back WHOLE delivers that argument's
    // record.  A projection op (`OpGetField`) also names its argument in its return deps,
    // and so does a function whose promoted local IS the hidden return buffer — and read
    // as delivered, the first made a view of a member look like the construction and the
    // second disarmed the caller's own buffer, which then leaked.
    if def.def_type != DefType::Function || def.name().starts_with("Op") {
        return None;
    }
    let mut body = def.code.unspan();
    loop {
        match body {
            Value::Block(bl) => body = bl.operators.last()?.unspan(),
            Value::Insert(ops) => body = ops.last()?.unspan(),
            Value::Return(v) => body = v.unspan(),
            _ => break,
        }
    }
    let Value::Var(returned) = body else {
        return None;
    };
    // loft#2674 — and EVERY return hands that parameter back.  A callee whose tail does but
    // which leaves earlier with a record of its own (`if p.v > 3 { return P { … }; } p`)
    // answers the construction on some runs only, so the binding cannot adopt the
    // construction's store: read as delivered, the bind stayed the plain adopt, the run
    // that answered the fresh record left the construction's store to nobody, and the
    // interpreter read the other run's answer out of a released store (`0`).
    // `LOFT_NO_DELIVERED_EVERY_RETURN=1` reads the tail alone again.
    if crate::keys::delivered_every_return() {
        let mut other_return = false;
        def.code.walk(&mut |n| {
            if let Value::Return(r) = n
                && !matches!(r.unspan(), Value::Var(x) if x == returned)
            {
                other_return = true;
            }
        });
        if other_return {
            return None;
        }
    }
    def.returned.depend().iter().find_map(|&k| {
        if k != *returned
            || def
                .attributes()
                .get(usize::from(k))
                .is_none_or(|a| a.hidden)
        {
            return None;
        }
        args.get(usize::from(k))
    })
}

/// Is `value` a join, or a spliced list that ends in one?
fn ends_in_join(value: &Value) -> bool {
    match value.unspan() {
        Value::If(..) => true,
        Value::Insert(ops) => {
            !crate::env_once!(std::env::var_os("LOFT_NO_HELD_ARM_BACKING").is_some())
                && ops.last().is_some_and(ends_in_join)
        }
        _ => false,
    }
}

/// The work-refs whose records a value's CONSTRUCTIONS hand to its target: every arm's when
/// `rhs` is a branch join, and [`construction_work_ref`]'s single answer otherwise.
///
/// A join delivers the value of the ONE arm that ran.  On that path the binding adopts that
/// arm's store; on every other path that arm's construction never ran, so its work-ref holds
/// nothing — null, or the sentinel an earlier pass's disarm left.  So every work-ref listed may
/// be handed off, and disarmed after the join, whichever arm ran (`@FR-O-Complete`).  An arm
/// whose tail is not a construction — a call adopted through its own buffer, a lifted local —
/// contributes nothing: its release is decided where that spelling is.
///
/// An arm that copies the answer of a call which may hand back its argument holds that answer
/// first (`Parser::lift_borrowing_call_value`), so its copy stands behind a statement of a spliced
/// list.  `LOFT_NO_HELD_ARM_BACKING=1` leaves the buffer of such a copy out.
pub(super) fn construction_work_refs(rhs: &Value, function: &Function, data: &Data) -> Vec<u16> {
    match rhs.unspan() {
        Value::If(_, t, e) => {
            let mut out = construction_work_refs(t, function, data);
            for w in construction_work_refs(e, function, data) {
                if !out.contains(&w) {
                    out.push(w);
                }
            }
            out
        }
        // A value block whose TAIL is a join — an arm wrapper, or a `match` lowered behind its
        // subject binding — is the same join one wrapper down.
        Value::Block(bl) if bl.operators.last().is_some_and(ends_in_join) => {
            bl.operators.last().map_or_else(Vec::new, |tail| {
                construction_work_refs(tail, function, data)
            })
        }
        Value::Insert(ops) if ends_in_join(rhs) => ops.last().map_or_else(Vec::new, |tail| {
            construction_work_refs(tail, function, data)
        }),
        _ => delivered_work_ref(rhs, function, data)
            .into_iter()
            .collect(),
    }
}

/// The tuple MEMBER a value reads — `(base variable, member index)` — looking through the
/// block wrappers a lowering may have put around it.
///
/// A projection reaches a site either as a bare `TupleGet` or as a lowered block whose TAIL is
/// one: `t.0.0.0` materialises each level into a temp, so the second level's source is a block
/// ending in the first level's read.  Both spellings name the same member, and a site that
/// matched only the bare one saw a nested projection as naming nothing (a nested member
/// RETURNED released twice).
///
/// Lives here rather than beside `Value` in `data.rs` so the `unspan` audit can see it — that
/// audit skips `data.rs`, and a shape-discriminating helper hidden from the instrument that
/// asks *who reads a `Value` shape without peeling `Span`* is the one place it should not sit.
/// `pub(crate)` because the PARSER records the projection and the scope pass reads it back, so
/// the two must agree about which shapes count as one.
pub(crate) fn tuple_projection_of(v: &Value) -> Option<(u16, u16)> {
    match v.unspan() {
        Value::TupleGet(base, i) => Some((*base, *i)),
        Value::Block(bl) => bl.operators.last().and_then(tuple_projection_of),
        Value::Insert(ops) => ops.last().and_then(tuple_projection_of),
        _ => None,
    }
}

/// The variable a block or insert ENDS in, looking through nesting — its tail read as a bare
/// `Var`, and `None` for a tail that is anything else.
pub(super) fn block_tail_var(v: &Value) -> Option<u16> {
    match v.unspan() {
        Value::Var(var) => Some(*var),
        Value::Block(bl) => bl.operators.last().and_then(block_tail_var),
        Value::Insert(ops) => ops.last().and_then(block_tail_var),
        _ => None,
    }
}
