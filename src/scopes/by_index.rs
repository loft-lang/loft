// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! @C193, @PLN236 C13 step 2 (`@FR-B-Ref-Reshape`, `@FR-B-Disturb`) — an element handed to a callee
//! that GROWS its container follows its element: the call names the callee's BY-INDEX form.
//!
//! `spawn(v[1], v)` with `fn spawn(e: &Rec, all: vector<Rec>) { all += [x]; e.n = 20 }` is a
//! call the refusal reads as a hazard: the growth may move every element of `v` while `e`
//! names one.  A growth changes no position, so the element stays at index 1.  The call
//! becomes `spawn@ix0_1(1, v)`: a copy of `spawn` that takes the INDEX where it took the
//! element, binds the link `e = &all[i]` on entry, and is otherwise the same body.  The link is
//! then an in-frame link, which @C191 binds again after each growth that leaves it naming its
//! element (`link_reaim`).  Nothing is kept or tested at run time: the call site names one
//! compiled body (`@PLN239` P4's variant registry, `p4-variant-registry.md`).
//!
//! The calls rewritten are exactly the ones the refusal reports as an element of a container
//! the callee grows or removes from ([`super::reshape_refusals::GrowthHazard`]), and nothing
//! else, so a form is made only where a call is retargeted to it.  A form's own body is a frame
//! like any other: where the in-frame walk cannot follow the link across what the callee does
//! (a new value of the container, a move in a loop or forwarded to another function, a move
//! after a followed removal), the form is withdrawn after the re-aim and the call keeps its
//! refusal ([`withdraw_refused`]).  An insert or a removal by position in the form's own block,
//! or in an arm under it, is followed there (C13 steps 1 and 5), so the call runs; a removal of
//! the element itself leaves the form's link on a kept copy (C14).

use super::disturbance::{DisturbedParams, RemovedParams};
use super::reshape_refusals::{GrowthHazard, arg_target, def_reshape_hazards};
use crate::data::{Data, DefType, Deps, I32, Type, Value};
use std::collections::HashMap;

/// The origin tag of a by-index form.
const WHY: &str = "a by-index form (@PLN236 C13 step 2)";

/// Placeholders in a projection template: the container's root, and the indices from here up.
const ROOT: u16 = u16::MAX - 1;
const HOLE: u16 = u16::MAX - 64;

pub(crate) fn enabled() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_BY_INDEX").is_some())
}

fn report() -> bool {
    crate::env_once!(std::env::var("LOFT_BY_INDEX").is_ok_and(|v| v == "report"))
}

/// What a call hands its callee's by-index form: the element argument `elem`, the container
/// argument `container`, the projection from the container to the element with
/// placeholders for its root and indices, and the caller's index expressions.
struct Shape {
    elem: usize,
    container: usize,
    template: Value,
    holes: Vec<Value>,
}

/// A form made, and the calls retargeted to it: each caller with the original call, in the
/// order its body names the form, so a withdrawal can put them back.
pub(crate) struct Made {
    pub form: u32,
    pub callers: Vec<(u32, Vec<Value>)>,
}

/// The value an argument hands on, past `OpCreateStack` and `OpVarRef`, and past the temp a
/// lifting preamble inside the argument binds (`&vector` parameters take their place so).
fn handed(arg: &Value, data: &Data) -> Value {
    let mut t = arg.tail().unspan();
    if let Value::Call(d, a) = t
        && matches!(data.def(*d).name(), "OpCreateStack" | "OpVarRef")
        && let Some(first) = a.first()
    {
        t = first.tail().unspan();
    }
    if let Value::Var(v) = t {
        let mut bound = None;
        arg.walk(&mut |n| {
            if let Value::Set(s, rhs) = n
                && s == v
            {
                bound = Some(rhs.unspan().clone());
            }
        });
        if let Some(b) = bound {
            return b;
        }
    }
    t.clone()
}

/// The element projection argument `arg` passes: the projection itself, the one the temp a
/// lifting preamble binds, or the one a form's own link was bound by.
fn passed_projection(arg: &Value, data: &Data, links: &HashMap<u16, Value>) -> Option<Value> {
    if let Value::Var(t) = arg_target(arg, data) {
        let mut found = None;
        arg.walk(&mut |n| {
            if let Value::Set(s, rhs) = n
                && s == t
            {
                found = Some(rhs.unspan().clone());
            }
        });
        return found.or_else(|| links.get(t).cloned());
    }
    Some(handed(arg, data))
}

/// `proj` split at `root`: the template with placeholders, the indices into `holes`.  Only an
/// element read (`OpGetVector`, `OpVectorRef` for a linked record) and a field read (`OpGetField`) with literal operands step.
fn split(proj: &Value, root: &Value, data: &Data, holes: &mut Vec<Value>) -> Option<Value> {
    if crate::parser::fit::same_place(data, proj, root) {
        return Some(Value::Var(ROOT));
    }
    let Value::Call(d, args) = proj.unspan() else {
        return None;
    };
    match data.def(*d).name() {
        "OpGetVector" if args.len() == 3 => {
            let base = split(&args[0], root, data, holes)?;
            let n = u16::try_from(holes.len()).ok().filter(|n| *n < 60)?;
            holes.push(args[2].clone());
            Some(Value::Call(
                *d,
                vec![base, args[1].clone(), Value::Var(HOLE + n)],
            ))
        }
        // A LINKED record type (one a keyed collection holds) is stored in a vector as a
        // pointer, and its element read is `OpVectorRef(v, i)`: the same projection.
        "OpVectorRef" if args.len() == 2 => {
            let base = split(&args[0], root, data, holes)?;
            let n = u16::try_from(holes.len()).ok().filter(|n| *n < 60)?;
            holes.push(args[1].clone());
            Some(Value::Call(*d, vec![base, Value::Var(HOLE + n)]))
        }
        "OpGetField" if !args.is_empty() => {
            if !args[1..]
                .iter()
                .all(|a| matches!(a.unspan(), Value::Int(_) | Value::Long(_)))
            {
                return None;
            }
            let base = split(&args[0], root, data, holes)?;
            let mut a = args.clone();
            a[0] = base;
            Some(Value::Call(*d, a))
        }
        _ => None,
    }
}

/// Why the call `args` of `callee` takes no by-index form for element argument `elem` inside
/// container argument `container`, or its shape.
fn shape_of(
    data: &Data,
    callee: u32,
    args: &[Value],
    elem: usize,
    container: usize,
    links: &HashMap<u16, Value>,
) -> Result<Shape, &'static str> {
    let def = data.def(callee);
    let def_body = data.body(callee);
    if !matches!(def.def_type, DefType::Function) || matches!(def_body.code, Value::Null) {
        return Err("not a function with a body");
    }
    if def_body.variables.done {
        return Err("the callee is compiled already");
    }
    // The parameters up to the element and the container are the first variables, in order
    // (a hidden buffer after them may be a local promoted anywhere).
    let params = def_body.variables.arguments();
    let upto = elem.max(container);
    if params.len() != def.attributes.len()
        || params.len() <= upto
        || params[..=upto]
            .iter()
            .enumerate()
            .any(|(i, v)| usize::from(*v) != i)
    {
        return Err("parameters are not the first variables");
    }
    let Ok(p) = u16::try_from(elem) else {
        return Err("too many parameters");
    };
    let ptp = def_body.variables.tp(p);
    let inner = match ptp.base() {
        Type::RefVar(i) => i.as_ref(),
        t => t,
    };
    if !matches!(inner.base(), Type::Reference(d, _) if data.def_type(*d) == DefType::Struct) {
        return Err("the element parameter is no record");
    }
    let mut rebound = false;
    def_body.code.walk(&mut |n| {
        if matches!(n, Value::Set(v, _) if *v == p) {
            rebound = true;
        }
    });
    if rebound {
        return Err("the callee binds the element parameter again");
    }
    if def.returned.depend().contains(&p) || def.returned_ref_param == p {
        return Err("the callee answers the element parameter");
    }
    let proj = passed_projection(&args[elem], data, links).ok_or("no projection")?;
    let root = handed(&args[container], data);
    let mut holes = Vec::new();
    let Some(template) = split(&proj, &root, data, &mut holes) else {
        if report() {
            let op = if let Value::Call(d, _) = proj.unspan() {
                data.def(*d).name()
            } else {
                ""
            };
            eprintln!("by-index\tprojection {op} {proj:?}\tcontainer {root:?}");
        }
        return Err("not a projection of the container");
    };
    if holes.is_empty() {
        return Err("no element read in the projection");
    }
    if holes.len() > 1 && def.returned_ref_param != u16::MAX {
        return Err("the callee answers a parameter and the projection has several indices");
    }
    Ok(Shape {
        elem,
        container,
        template,
        holes,
    })
}

/// The template with its placeholders filled: the root by `root`, index `n` by `holes[n]`.
fn fill(template: &Value, root: u16, holes: &[u16]) -> Value {
    let mut t = template.clone();
    fn go(n: &mut Value, root: u16, holes: &[u16]) {
        if let Value::Var(v) = n {
            if *v == ROOT {
                *v = root;
            } else if *v >= HOLE && *v < ROOT {
                *v = holes[usize::from(*v - HOLE)];
            }
            return;
        }
        n.for_each_child_mut(&mut |c| go(c, root, holes));
    }
    go(&mut t, root, holes);
    t
}

/// Build `callee`'s by-index form for `shape`, named `name`: answers the form and its link
/// with the bind that names it.
fn build(data: &mut Data, callee: u32, shape: &Shape, name: &str) -> (u32, u16, Value) {
    let j = shape.elem;
    let form = data.add_ir_twin(
        callee,
        crate::twins::Assumption::ByIndex(u16::try_from(j).unwrap_or(u16::MAX)),
        name,
        WHY,
    );
    let extra = shape.holes.len() - 1;
    for m in 0..extra {
        crate::shared_call::insert_param(data, form, j + 1 + m, &I32);
    }
    let shift = |x: usize| if x > j { x + extra } else { x };
    let p = u16::try_from(j).unwrap_or(u16::MAX);
    let k = u16::try_from(shift(shape.container)).unwrap_or(u16::MAX);
    let holes: Vec<u16> = (0..shape.holes.len())
        .map(|m| {
            if m == 0 {
                p
            } else {
                p + u16::try_from(m).unwrap_or(0)
            }
        })
        .collect();
    let def = &mut data.definitions[form as usize];
    let def_body = &mut data.bodies[form as usize];
    let mut code = std::mem::replace(&mut def_body.code, Value::Null);
    let scope = match &code {
        Value::Block(bl) => bl.scope,
        _ => 0,
    };
    let vars = &mut def_body.variables;
    let orig = vars.name(p).to_string();
    let el_tp = match vars.tp(p).base() {
        Type::RefVar(i) => i.as_ref().clone(),
        t => t.clone(),
    }
    .with_deps(&Deps::frame1(k));
    let el = vars.add_unique("ix", &el_tp, scope);
    let mentions = vars.save_mentions(p);
    vars.restore_mentions(el, mentions);
    code.renumber_frame_var(p, el);
    vars.renumber_frame_in_types(p, el);
    let index = format!("__ix_{orig}");
    vars.rename_binding(p, crate::variables::VarName::made(&index));
    vars.rename_binding(el, crate::variables::VarName::new(&orig, vars.name_kind(p)));
    vars.set_type(p, I32.clone());
    vars.set_amp_link(el);
    let a = &mut def.attributes[j];
    a.name.clone_from(&index);
    a.name_made = true;
    a.typedef = I32.clone();
    def.attr_names.remove(&orig);
    def.attr_names.insert(index, j);
    let bind = fill(&shape.template, k, &holes);
    if let Value::Block(bl) = &mut code {
        bl.operators
            .insert(0, Value::Set(el, Box::new(bind.clone())));
    }
    def_body.code = code;
    (form, el, bind)
}

/// Retarget, in `code`, each call whose node is in `to` to its form, with its arguments; the
/// original call is kept per form, in walk order.
fn retarget(
    code: &mut Value,
    to: &HashMap<*const Value, (u32, Vec<Value>)>,
    kept: &mut HashMap<u32, Vec<Value>>,
) {
    let key = std::ptr::from_ref(code.unspan());
    if let Some((form, args)) = to.get(&key) {
        let node = code.unspan_mut();
        let original = std::mem::replace(node, Value::Call(*form, args.clone()));
        kept.entry(*form).or_default().push(original);
        return;
    }
    code.for_each_child_mut(&mut |c| retarget(c, to, kept));
}

/// Does the hazard call `n` in `caller`, with its hazards `hs`, take a by-index form?  The
/// callee, the form's shape and the call's arguments with the indices in the element's place.
fn decide(
    data: &Data,
    caller: u32,
    n: &Value,
    hs: &[&GrowthHazard],
    links: &HashMap<u16, Value>,
) -> Option<(u32, Shape, Vec<Value>)> {
    let first = hs[0];
    let target = first.callee;
    // A call through a function value reaches the form only where the value holds one named
    // function with nothing captured: the form is then called by name.
    let (args, through) = match n.unspan() {
        Value::Call(_, args) => (args, false),
        Value::CallRef(_, args) => (args, true),
        _ => return None,
    };
    let why = if through
        && (data.def(target).label().starts_with("n___lambda_")
            || data.def(target).closure_record() != u32::MAX)
    {
        Err("a function value holding a lambda")
    } else if !hs.iter().all(|h| h.grown || h.reshaped) {
        Err("the callee does more than grow or remove")
    } else if hs
        .iter()
        .any(|h| h.elem != first.elem || h.container != first.container || h.callee != target)
    {
        Err("more than one element or container")
    } else {
        shape_of(data, target, args, first.elem, first.container, links)
    };
    if report() {
        eprintln!(
            "by-index\t{}\t{}\t{}",
            data.def(caller).name,
            data.def(target).name,
            match &why {
                Ok(_) => "taken",
                Err(w) => w,
            }
        );
    }
    let shape = why.ok()?;
    let mut new_args: Vec<Value> = args[..shape.elem].to_vec();
    new_args.extend(shape.holes.iter().cloned());
    new_args.extend(args[shape.elem + 1..].iter().cloned());
    Some((target, shape, new_args))
}

/// @PLN236 C13 step 2 — give each call that hands a callee an element of a container the
/// callee grows that callee's by-index form, closed under the calls the forms make.  Runs on
/// the parser's bodies before the re-aim (@C191) and the refusal read them.
/// Compute the lazy summaries before the first rewrite, so they describe the bodies as the pass
/// found them, as eager ones would.
fn settle_summaries(data: &Data) {
    crate::parser::settle_param_writes(data);
    crate::use_analysis::settle_written_params(data);
}

pub(crate) fn rewrite_program(data: &mut Data, database: &crate::database::Stores) -> Vec<Made> {
    if !enabled() {
        return Vec::new();
    }
    // Lazy, settled before the first rewrite: a program with nothing to rewrite skips them.
    let _param_writes = crate::parser::param_writes_summary_lazy(data);
    let _written_params = crate::use_analysis::written_params_summary_lazy(data);
    let mut queue: Vec<u32> = (0..data.definitions())
        .filter(|&d| {
            let def = data.def(d);
            let def_body = data.body(d);
            matches!(def.def_type, DefType::Function)
                && !def_body.variables.done
                && !matches!(def_body.code, Value::Null)
        })
        .collect();
    let removed: RemovedParams = super::disturbance::removed_params_map(data);
    let disturbed: Option<DisturbedParams> = crate::keys::callee_disturb_enabled()
        .then(|| super::disturbance::disturbed_params_map(data, Some(database)));
    let mut built: HashMap<(u32, usize, usize, String), u32> = HashMap::new();
    let mut count: HashMap<u32, usize> = HashMap::new();
    let mut links_of: HashMap<u32, HashMap<u16, Value>> = HashMap::new();
    let mut made: Vec<Made> = Vec::new();
    let mut at = 0;
    while at < queue.len() {
        let caller = queue[at];
        at += 1;
        crate::data::checkpoint_def("parse/reshape-refusals/by-index", data, caller);
        let mut hazards: Vec<GrowthHazard> = Vec::new();
        def_reshape_hazards(
            data,
            caller,
            &removed,
            disturbed.as_ref(),
            database,
            Some(&mut hazards),
        );
        if hazards.is_empty() {
            continue;
        }
        let mut by_call: HashMap<*const Value, Vec<&GrowthHazard>> = HashMap::new();
        for h in &hazards {
            by_call.entry(h.call).or_default().push(h);
        }
        let links = links_of.remove(&caller).unwrap_or_default();
        // The calls, decided on the body as it stands.
        let mut decided: Vec<(*const Value, u32, Shape, Vec<Value>)> = Vec::new();
        {
            let def = data.def(caller);
            let def_body = data.body(caller);
            let mut calls: Vec<&Value> = Vec::new();
            def_body.code.walk(&mut |n| {
                if by_call.contains_key(&std::ptr::from_ref(n)) {
                    calls.push(n);
                }
            });
            for n in calls {
                if let Some((target, shape, new_args)) =
                    decide(data, caller, n, &by_call[&std::ptr::from_ref(n)], &links)
                {
                    decided.push((std::ptr::from_ref(n), target, shape, new_args));
                }
            }
        }
        if decided.is_empty() {
            continue;
        }
        settle_summaries(data);
        let mut to: HashMap<*const Value, (u32, Vec<Value>)> = HashMap::new();
        for (node, callee, shape, new_args) in decided {
            let key = (
                callee,
                shape.elem,
                shape.container,
                format!("{:?}", shape.template),
            );
            let form = if let Some(f) = built.get(&key) {
                *f
            } else {
                let n = count.entry(callee).or_default();
                *n += 1;
                let name = format!("{}@ix{}_{}", data.def(callee).name, shape.elem, n);
                let (f, el, bind) = build(data, callee, &shape, &name);
                links_of.entry(f).or_default().insert(el, bind);
                built.insert(key, f);
                queue.push(f);
                made.push(Made {
                    form: f,
                    callers: Vec::new(),
                });
                f
            };
            to.insert(node, (form, new_args));
        }
        let mut code = std::mem::replace(&mut data.bodies[caller as usize].code, Value::Null);
        let mut kept: HashMap<u32, Vec<Value>> = HashMap::new();
        retarget(&mut code, &to, &mut kept);
        data.bodies[caller as usize].code = code;
        for (form, originals) in kept {
            if let Some(m) = made.iter_mut().find(|m| m.form == form) {
                m.callers.push((caller, originals));
            }
        }
    }
    made
}

/// After the re-aim: a form whose own body the refusal still reads a hazard in is withdrawn —
/// its calls get their original arguments and callee back, and refuse as before — and its body
/// goes, since nothing calls it.  A call put back inside another form can leave that form
/// refused in turn, so the check repeats until nothing changes.
pub(crate) fn withdraw_refused(data: &mut Data, database: &crate::database::Stores, made: &[Made]) {
    if made.is_empty() {
        return;
    }
    let mut gone: Vec<bool> = vec![false; made.len()];
    loop {
        let _param_writes = crate::parser::param_writes_summary(data);
        let _written_params = crate::use_analysis::written_params_summary(data);
        let removed = super::disturbance::removed_params_map(data);
        let disturbed = crate::keys::callee_disturb_enabled()
            .then(|| super::disturbance::disturbed_params_map(data, Some(database)));
        let refused: Vec<usize> = (0..made.len())
            .filter(|&i| {
                !gone[i]
                    && !def_reshape_hazards(
                        data,
                        made[i].form,
                        &removed,
                        disturbed.as_ref(),
                        database,
                        None,
                    )
                    .is_empty()
            })
            .collect();
        if refused.is_empty() {
            break;
        }
        for i in refused {
            gone[i] = true;
            let m = &made[i];
            if report() {
                eprintln!("by-index\t{}\twithdrawn", data.def(m.form).name);
            }
            for (caller, originals) in &m.callers {
                let mut code =
                    std::mem::replace(&mut data.bodies[*caller as usize].code, Value::Null);
                let mut left = originals.iter();
                restore(&mut code, m.form, &mut left);
                data.bodies[*caller as usize].code = code;
            }
            data.bodies[m.form as usize].code = Value::Null;
        }
    }
}

fn restore<'a>(code: &mut Value, form: u32, left: &mut impl Iterator<Item = &'a Value>) {
    if let Value::Call(f, _) = code.unspan()
        && *f == form
        && let Some(o) = left.next()
    {
        *code.unspan_mut() = o.clone();
        return;
    }
    code.for_each_child_mut(&mut |c| restore(c, form, left));
}
