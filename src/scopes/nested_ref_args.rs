// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@C184`, `@FR-F-ParamRef` — a call handed two `&` arguments, one place inside the other
//! (`zap(t.left, t.left.left)`), is refused when the callee writes the OUTER whole: anywhere in
//! its body or in what it calls, and a callee the call cannot see (a function value) is taken
//! to do so.  The whole write ends every place inside the outer one, so a write through the
//! inner parameter after it would be dropped, land on the node that moved up, or read a freed
//! record — and inside the callee the two are unrelated parameters, so only the call site can
//! see the pair.  The same place twice is one place (`@FR-B-Ref-Alias`) and is not refused.
//!
//! Decided at compile time from the shape of the two arguments and one fact per parameter;
//! nothing is tested at run time.  `LOFT_NO_NESTED_REF_ARGS=1` withholds the refusal.

use super::reshape_refusals::{ReshapeRefusal, walk_lined};
use crate::data::{Data, DefType, Type, Value};
use crate::fxhash::FxHashMap as HashMap;
use crate::fxhash::FxHashSet as HashSet;
use crate::variables::Function;

/// One step of a place path: a field at a byte offset, an element of a collection (any
/// element, so two element steps may be the same element), or the record an out-of-line field
/// links (a child of a recursive type).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Field(i32),
    Elem,
    Child,
}

/// How a callee writes a `&` parameter whole.  `Into`: the new value is copied into the record
/// the link names (C18 step 4), which keeps every in-line place inside it and ends only what
/// hangs below an out-of-line step — a child record, an element.  `Swap`: the link is pointed
/// at another record or written null — a `&R?` (`r = null`, `r = r.left`, a template's type
/// variable at a nullable record, a function value: [`value_whole`]) — which ends every place
/// inside.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Whole {
    Into,
    Swap,
}

/// Is `tp` a `&` parameter whose whole write ends the places inside it: a link to a record or
/// a struct-enum, nullable or not.  A `&vector` is the container half of the element refusal
/// (`reshape_refusals`), and a scalar or text `&` holds nothing inside it.
fn record_link_param(tp: &Type) -> bool {
    match tp.base() {
        Type::RefVar(inner) => inner.heap_def_nr().is_some(),
        _ => false,
    }
}

/// How a call through a function value may write a `&` record parameter of type `tp` whole:
/// whatever function it holds writes a record INTO the place (@C185), and only a `&R?` can be
/// written null, which ends the record — a swap.
fn value_whole(tp: &Type) -> Whole {
    if tp.is_optional() || matches!(tp.base(), Type::RefVar(inner) if inner.is_optional()) {
        Whole::Swap
    } else {
        Whole::Into
    }
}

fn op_name(data: &Data, d: u32) -> &str {
    if (d as usize) < data.definitions.len() {
        data.def(d).name()
    } else {
        ""
    }
}

/// The parameter a call argument hands on unchanged — `p` or `OpCreateStack(p)` /
/// `OpVarRef(p)` — or `None`.
fn passed_param(arg: &Value, data: &Data, function: &Function) -> Option<u16> {
    match arg.unspan() {
        Value::Var(v) if function.is_argument(*v) => Some(*v),
        Value::Call(d, a)
            if matches!(op_name(data, *d), "OpCreateStack" | "OpVarRef") && a.len() == 1 =>
        {
            passed_param(&a[0], data, function)
        }
        _ => None,
    }
}

/// Is `rhs`, written into a `&` parameter, a RE-POINT (`slot = &slot.left`, which lowers to
/// the cell of the new place) rather than a whole write through it?
pub(super) fn is_repoint(rhs: &Value, data: &Data) -> bool {
    matches!(rhs.unspan(), Value::Call(d, _) if matches!(op_name(data, *d), "OpCreateStack" | "OpVarRef"))
        // a fresh record installed into an empty `&R?` place before a write into it (@C185)
        || matches!(rhs.unspan(), Value::Block(bl) if bl.name == crate::parser::Parser::PARAM_INSTALL)
}

/// Record that `d` writes its parameter `p` whole as `w`; `true` when that is more than known.
fn note(out: &mut HashMap<u32, HashMap<u16, Whole>>, d: u32, p: u16, w: Whole) -> bool {
    let m = out.entry(d).or_default();
    if m.get(&p).is_some_and(|old| *old >= w) {
        return false;
    }
    m.insert(p, w);
    true
}

/// [`whole_written_ref_params`] as a header carries it, per function: `p:i` for a write into
/// the place, `p:s` for a swap.
pub(super) fn whole_ref_facts(data: &Data) -> std::collections::HashMap<u32, String> {
    whole_written_ref_params(data)
        .into_iter()
        .filter(|(_, m)| !m.is_empty())
        .map(|(d, m)| {
            let mut ps: Vec<(u16, Whole)> = m.into_iter().collect();
            ps.sort_unstable();
            let text: Vec<String> = ps
                .iter()
                .map(|(p, w)| format!("{p}:{}", if *w == Whole::Swap { 's' } else { 'i' }))
                .collect();
            (d, text.join(" "))
        })
        .collect()
}

fn decode_whole_ref(text: &str) -> Vec<(u16, Whole)> {
    text.split(' ')
        .filter_map(|e| {
            let (p, w) = e.split_once(':')?;
            Some((
                p.parse().ok()?,
                if w == "s" { Whole::Swap } else { Whole::Into },
            ))
        })
        .collect()
}

/// Does a call of `callee` SWAP the record its `&` parameter `param` links — point the link at
/// another record, so the one it named is displaced — in its body or in what it hands the
/// parameter on to?  A function value it is handed to may.  One callee's call graph, walked
/// with a visited set; the answer of [`whole_written_ref_params`] for one parameter, without
/// the whole program.
pub(super) fn swaps_ref_param(data: &Data, callee: u32, param: u16) -> bool {
    let mut seen: HashSet<(u32, u16)> = HashSet::default();
    let mut steps: HashMap<u32, SwapStep> = HashMap::default();
    let mut todo = vec![(callee, param)];
    while let Some((d, p)) = todo.pop() {
        if !seen.insert((d, p)) {
            continue;
        }
        let step = steps.entry(d).or_insert_with(|| swap_step(data, d));
        if step.direct.contains(&p) {
            return true;
        }
        todo.extend(
            step.hands_on
                .iter()
                .filter(|(q, _, _)| *q == p)
                .map(|&(_, c, i)| (c, i)),
        );
    }
    false
}

/// What one body does with its parameters, for [`swaps_ref_param`]: the ones it swaps itself,
/// and each `(param, callee, callee_param)` it hands one on to.
#[derive(Default)]
struct SwapStep {
    direct: HashSet<u16>,
    hands_on: Vec<(u16, u32, u16)>,
}

fn swap_step(data: &Data, d: u32) -> SwapStep {
    let mut step = SwapStep::default();
    if (d as usize) >= data.definitions.len() {
        return step;
    }
    // @PLN249 B10 — a callee placed from its header answers as its body did, which
    // already followed what it hands the parameter on to.
    if let Some(swapped) = super::placed_params(data, d, super::FACT_SWAPS) {
        step.direct.extend(swapped);
        return step;
    }
    let def = data.def(d);
    if !matches!(def.def_type, DefType::Function) || matches!(def.code, Value::Null) {
        return step;
    }
    let function = &def.variables;
    def.code.walk(&mut |v| match v {
        Value::Set(x, rhs) if !is_repoint(rhs, data) => {
            step.direct.insert(*x);
        }
        Value::CallRef(_, args) => {
            for a in args {
                if let Some(q) = passed_param(a, data, function)
                    && value_whole(function.tp(q)) == Whole::Swap
                {
                    step.direct.insert(q);
                }
            }
        }
        Value::Call(c, args) if (*c as usize) < data.definitions.len() => {
            for (i, a) in args.iter().enumerate() {
                if let Some(q) = passed_param(a, data, function)
                    && let Ok(i) = u16::try_from(i)
                {
                    step.hands_on.push((q, *c, i));
                }
            }
        }
        _ => {}
    });
    step
}

/// @PLN249 B10 — [`swaps_ref_param`] for every parameter of every function, as a header
/// carries it: each body walked once, the swaps carried back along what hands a parameter on.
pub(super) fn swap_facts(data: &Data) -> std::collections::HashMap<u32, String> {
    let n = data.definitions();
    let steps: Vec<SwapStep> = (0..n).map(|d| swap_step(data, d)).collect();
    let mut callers: HashMap<(u32, u16), Vec<(u32, u16)>> = HashMap::default();
    let mut swaps: HashSet<(u32, u16)> = HashSet::default();
    let mut todo: Vec<(u32, u16)> = Vec::new();
    for (d, step) in (0..n).zip(&steps) {
        for &(q, c, i) in &step.hands_on {
            callers.entry((c, i)).or_default().push((d, q));
        }
        for &p in &step.direct {
            if swaps.insert((d, p)) {
                todo.push((d, p));
            }
        }
    }
    while let Some(node) = todo.pop() {
        for &caller in callers.get(&node).map_or(&[][..], Vec::as_slice) {
            if swaps.insert(caller) {
                todo.push(caller);
            }
        }
    }
    let mut out = std::collections::HashMap::new();
    for d in 0..n {
        let params = u16::try_from(data.def(d).attributes().len()).unwrap_or(0);
        let mut ps = (0..params).filter(|&p| swaps.contains(&(d, p))).peekable();
        if ps.peek().is_some() {
            out.insert(d, ps.map(|p| p.to_string()).collect::<Vec<_>>().join(" "));
        }
    }
    out
}

/// Every definition's `&` record parameters it writes WHOLE, and how, closed over the call
/// graph: a whole write of the parameter itself, the parameter handed on to a `&` parameter a
/// callee writes whole, or handed to a function value, which may (a swap).
pub(super) fn whole_written_ref_params(data: &Data) -> HashMap<u32, HashMap<u16, Whole>> {
    let mut out: HashMap<u32, HashMap<u16, Whole>> = HashMap::default();
    let mut edges: Vec<(u32, u16, u32, u16)> = Vec::new();
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        if !matches!(def.def_type, DefType::Function) || matches!(def.code, Value::Null) {
            continue;
        }
        let function = &def.variables;
        let is_ref_param = |v: u16| function.is_argument(v) && record_link_param(function.tp(v));
        def.code.walk(&mut |v| match v {
            Value::Set(p, rhs) if is_ref_param(*p) && !is_repoint(rhs, data) => {
                note(&mut out, d_nr, *p, Whole::Swap);
            }
            Value::Call(c, args)
                if op_name(data, *c) == "OpCopyRecord"
                    && let Some(Value::Var(p)) = args.get(1).map(Value::unspan)
                    && is_ref_param(*p) =>
            {
                note(&mut out, d_nr, *p, Whole::Into);
            }
            Value::CallRef(_, args) => {
                for a in args {
                    if let Some(p) = passed_param(a, data, function)
                        && is_ref_param(p)
                    {
                        note(&mut out, d_nr, p, value_whole(function.tp(p)));
                    }
                }
            }
            Value::Call(c, args) if (*c as usize) < data.definitions.len() => {
                for (i, a) in args.iter().enumerate() {
                    if let Some(p) = passed_param(a, data, function)
                        && is_ref_param(p)
                        && let Ok(i) = u16::try_from(i)
                    {
                        edges.push((d_nr, p, *c, i));
                    }
                }
            }
            _ => {}
        });
    }
    // @PLN249 B10 — a function placed from its header writes what its header says.
    for &d in &data.bodied_elsewhere {
        if let Some(Some(text)) = super::placed_fact(data, d, super::FACT_WHOLE_REF) {
            for (p, w) in decode_whole_ref(text) {
                note(&mut out, d, p, w);
            }
        }
    }
    loop {
        let mut changed = false;
        for &(caller, p, callee, i) in &edges {
            if let Some(w) = out.get(&callee).and_then(|s| s.get(&i)).copied()
                && note(&mut out, caller, p, w)
            {
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    out
}

/// The place an argument names: its root variable and the steps below it, read through the
/// cell a `&` argument is handed in (`OpCreateStack(cell)`, `cell = OpSlotTag(field)`), a
/// child link (`OpRefFromChildRec`), the tag read of a linked `τ?` (an `if` whose other arm is
/// the null sentinel) and a compiler temp bound once.  `None` for anything else: a call's
/// answer, a literal, a temp bound more than once — no place, so no pair.
fn place_path(
    value: &Value,
    data: &Data,
    function: &Function,
    env: &HashMap<u16, &Value>,
    depth: u32,
) -> Option<(u16, Vec<Step>)> {
    if depth > 32 {
        return None;
    }
    let rec = |inner: &Value| place_path(inner, data, function, env, depth + 1);
    let step = |inner: &Value, s: Step| {
        let (root, mut steps) = rec(inner)?;
        steps.push(s);
        Some((root, steps))
    };
    match value.unspan() {
        // A compiler temp names what its one binding names; so does a `&` link local bound
        // once (`a = &t.left`), the place it links.  Any other variable is a root.
        Value::Var(var) => {
            if function.is_compiler_generated(*var) {
                rec(env.get(var)?)
            } else if is_link_local(function, *var)
                && let Some(bound) = env.get(var)
            {
                rec(bound)
            } else {
                Some((*var, Vec::new()))
            }
        }
        Value::Insert(ops) => rec(ops.last()?),
        // A value block (the tag read of a child slot below another,
        // `Parser::emit_nullable_slot_read`): its tail, read through the temps it binds.
        Value::Block(bl) => {
            let mut local = env.clone();
            for op in &bl.operators {
                if let Value::Set(var, rhs) = op.unspan()
                    && function.is_compiler_generated(*var)
                {
                    local.insert(*var, rhs);
                }
            }
            place_path(bl.operators.last()?, data, function, &local, depth + 1)
        }
        Value::If(_, present, absent)
            if matches!(absent.unspan(), Value::Call(op, _) if op_name(data, *op) == "OpNullRefSentinel")
                || matches!(absent.unspan(), Value::Null) =>
        {
            rec(present)
        }
        Value::Call(op, args) if !args.is_empty() => {
            let name = op_name(data, *op);
            match name {
                "OpCreateStack" | "OpVarRef" | "OpSlotTag" | "OpGetStackRef" => rec(&args[0]),
                "OpRefFromChildRec" => step(&args[0], Step::Child),
                "OpGetVector" | "OpVectorRef" | "OpGetVectorNullable" => step(&args[0], Step::Elem),
                _ if name == "OpGetField"
                    || (name.starts_with("OpGet") && args.len() == 2)
                    || crate::data::NarrowIntKind::is_get_op(name) =>
                {
                    let Some(Value::Int(off)) = args.get(1).map(Value::unspan) else {
                        return None;
                    };
                    step(&args[0], Step::Field(*off))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// A local spelled `&` (`a = &t.left`), never a parameter.
fn is_link_local(function: &Function, v: u16) -> bool {
    !function.is_argument(v)
        && (function.is_amp_link(v) || matches!(function.tp(v).base(), Type::RefVar(_)))
}

/// Does `outer` name a place that strictly contains `inner`'s?
fn strictly_inside(outer: &(u16, Vec<Step>), inner: &(u16, Vec<Step>)) -> bool {
    outer.0 == inner.0 && outer.1.len() < inner.1.len() && inner.1.starts_with(&outer.1)
}

fn enabled() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_NESTED_REF_ARGS").is_some())
}

/// A call node's callee (`None` for a function value), its parameters' types and names, and
/// its arguments; `None` for anything that is not a call of a function.
type CallSite<'a> = (Option<u32>, Vec<(Type, String)>, &'a [Value]);

fn call_site<'a>(node: &'a Value, data: &Data, function: &Function) -> Option<CallSite<'a>> {
    match node {
        Value::Call(c, args) if (*c as usize) < data.definitions.len() => {
            let cdef = data.def(*c);
            if !matches!(cdef.def_type, DefType::Function) {
                return None;
            }
            let params = cdef
                .attributes
                .iter()
                .map(|a| (a.typedef.clone(), a.name.clone()))
                .collect();
            Some((Some(*c), params, args))
        }
        Value::CallRef(fv, args) => {
            let Type::Function(ptypes, ..) = function.tp(*fv).base() else {
                return None;
            };
            let params = ptypes
                .iter()
                .enumerate()
                .map(|(i, t)| (t.clone(), format!("parameter {}", i + 1)))
                .collect();
            Some((None, params, args))
        }
        _ => None,
    }
}

/// The refusal's sentence: the callee by name, or a function value.
fn refusal_message(
    data: &Data,
    callee: Option<u32>,
    root: &str,
    outer: &str,
    inner: &str,
) -> String {
    match callee {
        Some(c) => {
            let fname = data.def(c).original_name();
            format!(
                "cannot pass `{fname}` a place inside `{root}` and a place inside that one — \
                 `{fname}` writes `{outer}` whole, which ends the place `{inner}` names, so a \
                 write through `{inner}` after it would be lost. Pass the inner place in a call \
                 of its own"
            )
        }
        None => format!(
            "cannot pass a function value a place inside `{root}` and a place inside that one \
             — the function it holds may write its {outer} whole, which ends the place its \
             {inner} names. Call the function by name, or pass the inner place in a call of its \
             own"
        ),
    }
}

/// Where the closures of one body capture a local's record, in program order with the loops
/// around each build, and where each call sits: a capture SHARES the local's record at a call
/// when it was built before it, or in a loop around both (a later pass's call follows an
/// earlier pass's build).
pub(super) struct CaptureBuilds {
    /// local → (pre-order position, the loops around it) of each closure build capturing it
    builds: HashMap<u16, Vec<(usize, Vec<usize>)>>,
    /// a node → its pre-order position, the last position inside it, and the loops around it
    at: HashMap<*const Value, (usize, usize, Vec<usize>)>,
}

impl CaptureBuilds {
    fn of(code: &Value, data: &Data) -> Self {
        fn walk(
            v: &Value,
            data: &Data,
            loops: &mut Vec<usize>,
            n: &mut usize,
            out: &mut CaptureBuilds,
        ) {
            let here = *n;
            *n += 1;
            if let Value::Block(bl) = v.unspan()
                && bl.name == "fn_ref_with_closure"
            {
                for op in &bl.operators {
                    if let Value::Call(d, args) = op.unspan()
                        && op_name(data, *d) == "OpSetDbRef"
                        && let Some(Value::Var(x)) = args.get(2).map(Value::unspan)
                    {
                        out.builds
                            .entry(*x)
                            .or_default()
                            .push((here, loops.clone()));
                    }
                }
            }
            let is_loop = matches!(v.unspan(), Value::Loop(_));
            if is_loop {
                loops.push(here);
            }
            v.for_each_child(&mut |c| walk(c, data, loops, n, out));
            if is_loop {
                loops.pop();
            }
            out.at
                .insert(std::ptr::from_ref(v), (here, *n - 1, loops.clone()));
        }
        let mut out = CaptureBuilds {
            builds: HashMap::default(),
            at: HashMap::default(),
        };
        walk(code, data, &mut Vec::new(), &mut 0, &mut out);
        out
    }

    /// Does a closure built before `call` — its arguments included, which run first — or in a
    /// loop around both, share `x`'s record there?
    fn shared_at(&self, x: u16, call: &Value) -> bool {
        let Some(builds) = self.builds.get(&x) else {
            return false;
        };
        let Some((_, end, loops)) = self.at.get(&std::ptr::from_ref(call)) else {
            return true;
        };
        builds
            .iter()
            .any(|(b, around)| b <= end || around.iter().any(|l| loops.contains(l)))
    }
}

/// @C186, `@FR-Col-Assign` — a link to an element of a keyed collection (`e = &h[k]`), handed
/// to a `&` record parameter the callee writes whole.  The element sits under its key, and the
/// callee, which cannot know that, would write the new record's key fields with the rest: the
/// collection would hold a record its own key no longer finds.  A write through the link in
/// the frame that bound it keeps the key (`Parser::keyed_link_write`); handed on, it is
/// refused.
fn keyed_link_refusal(
    data: &Data,
    callee: Option<u32>,
    param: &(Type, String),
    arg: &Value,
    function: &Function,
    written: &HashMap<u32, HashMap<u16, Whole>>,
    k: usize,
) -> Option<String> {
    if !record_link_param(&param.0) || crate::keys::env_set("LOFT_NO_KEYED_LINK_WRITE") {
        return None;
    }
    // The link itself, as a `&` argument spells it: the variable, or its frame cell.
    let root = match arg.unspan() {
        Value::Var(v) => *v,
        Value::Call(d, a)
            if matches!(op_name(data, *d), "OpCreateStack" | "OpVarRef")
                && let [Value::Var(v)] = a.as_slice() =>
        {
            *v
        }
        _ => return None,
    };
    if !function.is_keyed_link(root) {
        return None;
    }
    match callee {
        None => {}
        Some(c) => {
            u16::try_from(k)
                .ok()
                .and_then(|k| written.get(&c).and_then(|s| s.get(&k)))?;
        }
    }
    let name = function.name(root);
    let (to, who, it) = param_words(data, callee, &param.1);
    Some(format!(
        "cannot pass `{name}` to {to} — `{name}` names an element of a keyed collection, and \
         {who} may write {it} whole, key fields included, so the collection would hold a record \
         its key no longer finds. Write the record through `{name}` here, which keeps its key, \
         or store it with `collection[key] = …`"
    ))
}

/// @C185, `@FR-L-CapHeap`, `@FR-L-CapOwn` — a local a CLOSURE captures, handed to a `&` record
/// parameter the callee gives a new record: by a swap (the record the closure shares is
/// released while it still reads it), or by a write into a NULLABLE place, which installs a
/// record where the local was null — a record the capture, which named nothing, never
/// releases.  The closure shares the record the local held when it was built, and which record
/// that is after such a call is a run-time fact; refused at the call.  A write into a non-null
/// place lands in the record the closure shares, and runs.  A struct-enum is shared as a
/// struct is, so it is asked the same.
#[expect(
    clippy::too_many_arguments,
    reason = "one call argument with the facts of the call and of its frame"
)]
fn captured_local_refusal(
    data: &Data,
    callee: Option<u32>,
    param: &(Type, String),
    arg: &Value,
    function: &Function,
    written: &HashMap<u32, HashMap<u16, Whole>>,
    env: &HashMap<u16, &Value>,
    k: usize,
    builds: &CaptureBuilds,
    call: &Value,
) -> Option<String> {
    if crate::env_once!(std::env::var_os("LOFT_NO_CAPTURED_REF_REFUSAL").is_some()) {
        return None;
    }
    let Type::RefVar(inner) = param.0.base() else {
        return None;
    };
    let nullable = matches!(**inner, Type::Optional(_));
    if !matches!(inner.base(), Type::Reference(_, _) | Type::Enum(_, true, _)) {
        return None;
    }
    let (root, steps) = place_path(arg, data, function, env, 0)?;
    if !steps.is_empty() || function.is_argument(root) || !builds.shared_at(root, call) {
        return None;
    }
    let whole = match callee {
        None => Some(Whole::Swap),
        Some(c) => u16::try_from(k)
            .ok()
            .and_then(|k| written.get(&c).and_then(|s| s.get(&k)).copied()),
    }?;
    if whole == Whole::Into && !nullable {
        return None;
    }
    let name = function.name(root);
    let (to, who, it) = param_words(data, callee, &param.1);
    Some(format!(
        "cannot pass `{name}` to {to} — a closure captures `{name}`, and {who} may give {it} a \
         new record: the closure goes on sharing the record `{name}` held when it was built, and \
         nothing releases the new one once. Build the closure after the call, or keep the value \
         in a field of a struct the closure captures"
    ))
}

/// `@FR-B-Ref-Reshape`, `@FR-F-ParamHeap` — a `&` record argument the callee may point at
/// another record or write null (`Whole::Swap`, a function value included) releases the record
/// its place held, in the callee.  A plain heap argument of the same call that names that
/// record, or a place inside it, shares its store and would read it released: refused, and the
/// message names the copy that keeps the read.
fn released_sibling_refusal(
    data: &Data,
    (callee, params, args): (Option<u32>, &[(Type, String)], &[Value]),
    refs: &[usize],
    function: &Function,
    written: &HashMap<u32, HashMap<u16, Whole>>,
    env: &HashMap<u16, &Value>,
) -> Option<String> {
    for &k in refs {
        if !record_link_param(&params[k].0) {
            continue;
        }
        let whole = match callee {
            None => Some(value_whole(&params[k].0)),
            Some(c) => u16::try_from(k)
                .ok()
                .and_then(|k| written.get(&c).and_then(|s| s.get(&k)).copied()),
        };
        if whole != Some(Whole::Swap) {
            continue;
        }
        let Some(outer) = place_path(&args[k], data, function, env, 0) else {
            continue;
        };
        for (j, arg) in args.iter().enumerate().take(params.len()) {
            let tp = &params[j].0;
            if j == k
                || matches!(tp.base(), Type::RefVar(_))
                || !Type::RefVar(Box::new(tp.clone())).is_amp_rebindable_heap()
            {
                continue;
            }
            let Some(inner) = place_path(arg, data, function, env, 0) else {
                continue;
            };
            if inner.0 == outer.0
                && inner.1.starts_with(&outer.1)
                && !callee.is_some_and(|c| dead_at_swap(data, c, k, j))
            {
                let name = function.name(outer.0);
                let (to, who, it) = param_words(data, callee, &params[k].1);
                let other = &params[j].1;
                return Some(format!(
                    "cannot pass `{name}` to {to} and, in the same call, to `{other}` — {who} \
                     may write {it} null or point it at another record, which releases the \
                     record `{other}` reads. Bind a copy before the call (`d = {name};`) and pass `d` for `{other}`"
                ));
            }
        }
    }
    None
}

/// `@FR-B-Ref-Reshape` — *"LIVENESS is the condition, not existence"*: is `callee`'s plain
/// parameter `j` dead where its `&` parameter `k` is swapped?  So when the first swap is a
/// statement of the body's own, `k = …`, nothing before it writes `k` or hands it on, and
/// nothing after it reads `j`: the swap's right-hand side reads `j` before the record is
/// released (`lift(slot, child) { slot = child; }`).  Anything else keeps the refusal.
fn dead_at_swap(data: &Data, callee: u32, k: usize, j: usize) -> bool {
    let def = data.def(callee);
    let (Some(pk), Some(pj)) = (def.attributes().get(k), def.attributes().get(j)) else {
        return false;
    };
    let (pk, pj) = (
        def.variables.var(pk.var_name()),
        def.variables.var(pj.var_name()),
    );
    let Value::Block(bl) = def.code.unspan() else {
        return false;
    };
    let swap = |op: &Value| matches!(op.unspan(), Value::Set(x, rhs) if *x == pk && !is_repoint(rhs, data));
    let Some(at) = bl.operators.iter().position(swap) else {
        return false;
    };
    let touches_k = |op: &Value| {
        op.any_node(&mut |n| match n {
            Value::Set(x, rhs) => *x == pk && !is_repoint(rhs, data),
            Value::Call(_, args) | Value::CallRef(_, args) => args
                .iter()
                .any(|a| passed_param(a, data, &def.variables) == Some(pk)),
            _ => false,
        })
    };
    let reads_j = |op: &Value| op.any_node(&mut |n| matches!(n, Value::Var(x) if *x == pj));
    !bl.operators[..at].iter().any(touches_k) && !bl.operators[at + 1..].iter().any(reads_j)
}

/// The words a refusal at a `&` argument names its parameter with: (the parameter, the callee,
/// the place) — `the `&` parameter `slot` of `put``, `put`, `slot` for a call by name; a
/// function value's parameters have no names.
fn param_words(data: &Data, callee: Option<u32>, pname: &str) -> (String, String, String) {
    match callee {
        Some(c) => {
            let f = data.def(c).original_name();
            (
                format!("the `&` parameter `{pname}` of `{f}`"),
                format!("`{f}`"),
                format!("`{pname}`"),
            )
        }
        None => (
            "a `&` parameter of a function value".to_string(),
            "the function it holds".to_string(),
            "that parameter".to_string(),
        ),
    }
}

/// The compiler temps and `&` link locals of `code` bound exactly once, each to its binding:
/// such a variable is read through what it was bound to, and one bound twice names no place.
fn bound_once<'c>(code: &'c Value, function: &Function) -> HashMap<u16, &'c Value> {
    let mut binds: HashMap<u16, Vec<&Value>> = HashMap::default();
    code.walk(&mut |node| {
        if let Value::Set(var, rhs) = node
            && (function.is_compiler_generated(*var) || is_link_local(function, *var))
            && !matches!(rhs.unspan(), Value::Null)
        {
            binds.entry(*var).or_default().push(rhs);
        }
    });
    binds
        .into_iter()
        .filter(|(_, rhs)| rhs.len() == 1)
        .map(|(var, rhs)| (var, rhs[0]))
        .collect()
}

/// The refusals of one definition's calls: each call with a `&` record argument whose place
/// strictly contains another `&` argument's place, where the callee writes that outer
/// parameter whole (`written`) or is a function value.
pub(super) fn nested_ref_arg_refusals(
    data: &Data,
    d_nr: u32,
    written: &HashMap<u32, HashMap<u16, Whole>>,
) -> Vec<ReshapeRefusal> {
    let mut out = Vec::new();
    if !enabled() {
        return out;
    }
    let def = data.def(d_nr);
    if !matches!(def.def_type, DefType::Function) || matches!(def.code, Value::Null) {
        return out;
    }
    let function = &def.variables;
    let env = bound_once(&def.code, function);
    let file = def.position.file.to_string();
    let builds = CaptureBuilds::of(&def.code, data);
    walk_lined(&def.code, def.position.line, &mut |node, line| {
        let Some((callee, params, args)) = call_site(node, data, function) else {
            return;
        };
        let refs: Vec<usize> = (0..args.len().min(params.len()))
            .filter(|&i| matches!(params[i].0.base(), Type::RefVar(_)))
            .collect();
        // A `&` argument refused on its own (a keyed link, a captured local), then a plain
        // argument the call's swap would release.
        let message = refs
            .iter()
            .find_map(|&k| {
                keyed_link_refusal(data, callee, &params[k], &args[k], function, written, k)
                    .or_else(|| {
                        captured_local_refusal(
                            data, callee, &params[k], &args[k], function, written, &env, k,
                            &builds, node,
                        )
                    })
            })
            .or_else(|| {
                released_sibling_refusal(
                    data,
                    (callee, &params, args),
                    &refs,
                    function,
                    written,
                    &env,
                )
            });
        if let Some(message) = message {
            out.push(ReshapeRefusal {
                file: file.clone(),
                line,
                message,
            });
            return;
        }
        if refs.len() < 2 {
            return;
        }
        let paths: Vec<Option<(u16, Vec<Step>)>> = refs
            .iter()
            .map(|&i| place_path(&args[i], data, function, &env, 0))
            .collect();
        for (a, &k) in refs.iter().enumerate() {
            let Some(outer) = paths[a]
                .as_ref()
                .filter(|_| record_link_param(&params[k].0))
            else {
                continue;
            };
            let whole = match callee {
                None => Some(value_whole(&params[k].0)),
                Some(c) => u16::try_from(k)
                    .ok()
                    .and_then(|k| written.get(&c).and_then(|s| s.get(&k)).copied()),
            };
            let Some(whole) = whole else {
                continue;
            };
            // A write INTO the outer record keeps its in-line places; what hangs below an
            // out-of-line step (a child record, an element) is released with the old value.
            let nested = refs.iter().enumerate().find(|&(b, _)| {
                b != a
                    && paths[b].as_ref().is_some_and(|inner| {
                        strictly_inside(outer, inner)
                            && (whole == Whole::Swap
                                || inner.1[outer.1.len()..]
                                    .iter()
                                    .any(|s| matches!(s, Step::Elem | Step::Child)))
                    })
            });
            if let Some((_, &j)) = nested {
                let root = function.name(outer.0);
                out.push(ReshapeRefusal {
                    file: file.clone(),
                    line,
                    message: refusal_message(data, callee, root, &params[k].1, &params[j].1),
                });
                return;
            }
        }
    });
    out
}
