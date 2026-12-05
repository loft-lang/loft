// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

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

/// One step of a place path: a field at a byte offset, or an element of a collection (any
/// element, so two element steps may be the same element).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Field(i32),
    Elem,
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
fn is_repoint(rhs: &Value, data: &Data) -> bool {
    matches!(rhs.unspan(), Value::Call(d, _) if matches!(op_name(data, *d), "OpCreateStack" | "OpVarRef"))
}

/// Every definition's `&` record parameters it writes WHOLE, closed over the call graph: a
/// whole write of the parameter itself, the parameter handed on to a `&` parameter a callee
/// writes whole, or handed to a function value, which may.
pub(super) fn whole_written_ref_params(data: &Data) -> HashMap<u32, HashSet<u16>> {
    let mut out: HashMap<u32, HashSet<u16>> = HashMap::default();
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
                out.entry(d_nr).or_default().insert(*p);
            }
            Value::CallRef(_, args) => {
                for a in args {
                    if let Some(p) = passed_param(a, data, function)
                        && is_ref_param(p)
                    {
                        out.entry(d_nr).or_default().insert(p);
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
    loop {
        let mut changed = false;
        for &(caller, p, callee, i) in &edges {
            if out.get(&callee).is_some_and(|s| s.contains(&i))
                && out.entry(caller).or_default().insert(p)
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
                "OpCreateStack" | "OpVarRef" | "OpSlotTag" | "OpRefFromChildRec"
                | "OpGetStackRef" => rec(&args[0]),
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

/// The refusals of one definition's calls: each call with a `&` record argument whose place
/// strictly contains another `&` argument's place, where the callee writes that outer
/// parameter whole (`written`) or is a function value.
pub(super) fn nested_ref_arg_refusals(
    data: &Data,
    d_nr: u32,
    written: &HashMap<u32, HashSet<u16>>,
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
    // A compiler temp bound once is read through its binding; one bound twice names no place.
    let mut binds: HashMap<u16, Vec<&Value>> = HashMap::default();
    def.code.walk(&mut |node| {
        if let Value::Set(var, rhs) = node
            && (function.is_compiler_generated(*var) || is_link_local(function, *var))
            && !matches!(rhs.unspan(), Value::Null)
        {
            binds.entry(*var).or_default().push(rhs);
        }
    });
    let env: HashMap<u16, &Value> = binds
        .into_iter()
        .filter(|(_, rhs)| rhs.len() == 1)
        .map(|(var, rhs)| (var, rhs[0]))
        .collect();
    let file = def.position.file.to_string();
    walk_lined(&def.code, def.position.line, &mut |node, line| {
        let Some((callee, params, args)) = call_site(node, data, function) else {
            return;
        };
        let refs: Vec<usize> = (0..args.len().min(params.len()))
            .filter(|&i| matches!(params[i].0.base(), Type::RefVar(_)))
            .collect();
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
            let writes = callee.is_none_or(|c| {
                u16::try_from(k).is_ok_and(|k| written.get(&c).is_some_and(|s| s.contains(&k)))
            });
            if !writes {
                continue;
            }
            let nested = refs.iter().enumerate().find(|&(b, _)| {
                b != a
                    && paths[b]
                        .as_ref()
                        .is_some_and(|inner| strictly_inside(outer, inner))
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
