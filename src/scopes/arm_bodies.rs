// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-C-Arms` — an arm of a `parallel` block is a function of its own, called with the
//! enclosing locals it reads.
//!
//! An arm runs on a worker, over a frame of its own, and may only read what is around it.  As a
//! part of the enclosing body it shared that body's variables and was passed over by every pass
//! that places a release: its texts, records and hooks each needed a walk of their own.  Made a
//! function ahead of those passes, it is released, hooked and given slots as any other is.

use super::capture_builds::{capture_slot, is_record_local};
use super::loop_names::mentioned;
use crate::data::{Block, Data, Deps, Type, Value};
use crate::variables::Function;

/// Why the definition exists ([`crate::data::Definition::synthetic`]).
pub(crate) const ARM: &str = "parallel arm";

/// Make each arm of the functions in `fresh` a function, and answer the new ones.  An arm that is
/// already a call of a function whose arguments are plain reads stays as it is.
pub(super) fn arms_apart(data: &mut Data, fresh: &[u32]) -> Vec<u32> {
    let mut made = Vec::new();
    if crate::env_once!(std::env::var_os("LOFT_NO_ARM_BODY").is_some()) {
        return made;
    }
    let mut todo: Vec<u32> = fresh.to_vec();
    while let Some(d) = todo.pop() {
        if !data
            .body(d)
            .code()
            .any_node(&mut |n| matches!(n, Value::Parallel(_)))
        {
            continue;
        }
        let mut code = std::mem::replace(&mut data.bodies[d as usize].code, Value::Null);
        let frame = data.body(d).variables.clone();
        let head = head_inits(&mut code, data.body(d));
        let outside = named_outside_arms(&code);
        let from = made.len();
        let mut nr = 0;
        let around = Around {
            function: d,
            named: outside,
            head,
        };
        apart(&mut code, &around, &frame, &mut nr, data, &mut made);
        // What the body itself still names starts as it did; the rest went with the arms.
        if let Value::Block(b) = code.unspan_mut() {
            let named = named_outside_arms(&Value::Block(b.clone()));
            let kept = around.head.into_iter().filter(|(v, _)| named.contains(v));
            b.operators.splice(0..0, kept.map(|(_, init)| init));
        }
        if made.len() > from {
            settle_locals(data, d, &frame, &code);
        }
        data.bodies[d as usize].code = code;
        // An arm of a block in an arm is an arm of the new function.
        todo.extend_from_slice(&made[from..]);
    }
    made
}

/// The function an arm is taken from.
struct Around {
    function: u32,
    /// What its body names outside its `parallel` blocks.
    named: Vec<u16>,
    /// The first values of its buffers ([`head_inits`]).
    head: Vec<(u16, Value)>,
}

/// Take the buffers' first values off the head of the body: the parser gives each the compiler
/// made (`__work_1 = ""`, `__ref_1 = null`) its value there, whatever statement uses it.
fn head_inits(code: &mut Value, def_body: &crate::data::Body) -> Vec<(u16, Value)> {
    let Value::Block(b) = code.unspan_mut() else {
        return Vec::new();
    };
    let first = |op: &Value| match op.unspan() {
        Value::Set(v, first)
            if def_body.variables.is_compiler_generated(*v)
                && match first.unspan() {
                    Value::Null => true,
                    Value::Text(t) => t.is_empty(),
                    _ => false,
                } =>
        {
            Some(*v)
        }
        _ => None,
    };
    let count = b
        .operators
        .iter()
        .take_while(|op| first(op).is_some())
        .count();
    b.operators
        .drain(..count)
        .filter_map(|op| first(&op).map(|v| (v, op)))
        .collect()
}

/// The variables the body names outside its `parallel` blocks.
fn named_outside_arms(code: &Value) -> Vec<u16> {
    fn walk(n: &Value, out: &mut Vec<u16>) {
        if matches!(n, Value::Parallel(_)) {
            return;
        }
        out.extend(mentioned(n));
        n.for_each_child(&mut |c| walk(c, out));
    }
    let mut out = Vec::new();
    walk(code, &mut out);
    out
}

fn apart(
    n: &mut Value,
    around: &Around,
    frame: &Function,
    nr: &mut u16,
    data: &mut Data,
    made: &mut Vec<u32>,
) {
    if let Value::Parallel(arms) = n {
        for arm in arms {
            if let Some(f) = arm_function(arm, around, frame, nr, data) {
                made.push(f);
            }
        }
        return;
    }
    n.for_each_child_mut(&mut |c| apart(c, around, frame, nr, data, made));
}

fn arm_function(
    arm: &mut Value,
    around: &Around,
    frame: &Function,
    nr: &mut u16,
    data: &mut Data,
) -> Option<u32> {
    if let Value::Call(_, args) = arm.unspan()
        && args.iter().all(|a| match a.unspan() {
            // (A buffer the call answers in is the arm's own.)
            Value::Var(v) => around.head.iter().all(|(h, _)| h != v),
            Value::Int(_) => true,
            _ => false,
        })
    {
        return None;
    }
    let d = around.function;
    let (mut named, mut bound) = (Vec::new(), Vec::new());
    arm.walk(&mut |n| {
        named.extend(mentioned(n));
        if let Value::Set(v, _) = n {
            bound.push(*v);
        }
    });
    // `@FR-C-Arms`: an arm binds no enclosing local, so what it binds is its own; what it
    // names and the body names too is read from around it.
    // A text buffer (`__work_N`) each use fills anew, so the arm's function has one of its own.
    let vars = &data.body(d).variables;
    let mut given: Vec<u16> = Vec::new();
    let named_here = named.clone();
    for v in named {
        if !bound.contains(&v)
            && (around.named.contains(&v) || vars.is_argument(v))
            && !vars.label(v).starts_with("__work_")
            && !given.contains(&v)
        {
            given.push(v);
        }
    }
    let mut operators: Vec<Value> = around
        .head
        .iter()
        .filter(|(v, _)| named_here.contains(v) && !given.contains(v))
        .map(|(_, init)| init.clone())
        .collect();
    *nr += 1;
    // Not `<name>…`: a test's name would make a test of each of its arms.
    let name = format!("n___arm_{nr}_{}", data.def(d).name());
    let f = data.add_ir_twin(d, crate::twins::Assumption::Arm(*nr), &name, ARM);
    // The function whose frame the closures of this body were laid out for: an instance's table
    // carries its template's name.
    let laid_out_for = data.fn_def_nr(frame);
    let call = Value::Call(f, given.iter().map(|&v| Value::Var(v)).collect());
    let pos = match &*arm {
        Value::Span(b) => Some(b.0),
        _ => None,
    };
    let body = std::mem::replace(
        arm,
        match pos {
            Some(p) => Value::Span(Box::new((p, call))),
            None => call,
        },
    );
    operators.push(body);
    let types: Vec<Type> = given
        .iter()
        .map(|&v| data.body(d).variables.tp(v).with_deps(&Deps::none()))
        .collect();
    {
        let def = &mut data.definitions[f as usize];
        let def_body = &mut data.bodies[f as usize];
        def.instance_of = laid_out_for;
        def.attributes.clear();
        def.attr_names.clear();
        def.returned = Type::Void;
        def_body.variables.no_arguments();
        def_body.code = Value::Block(Box::new(Block {
            name: "parallel arm",
            operators,
            result: Type::Void,
            scope: 0,
            var_size: 0,
        }));
    }
    let count = given.len() as u16;
    for (at, tp) in types.iter().enumerate() {
        crate::shared_call::insert_param(data, f, at, tp);
    }
    let def = &mut data.definitions[f as usize];
    let def_body = &mut data.bodies[f as usize];
    for (at, v) in given.iter().enumerate() {
        // Every parameter came in front of the variables the arm had.
        let (was, now) = (v + count, at as u16);
        def_body.code.renumber_frame_var(was, now);
        def_body.variables.renumber_frame_in_types(was, now);
    }
    // A parameter has the name of the local it stands for: a closure finds what it keeps by it.
    for (at, v) in given.iter().enumerate() {
        let name = crate::variables::VarName::new(frame.name(*v), frame.name_kind(*v));
        def_body.variables.rename_binding(at as u16, name);
        def.attributes[at].name = frame.name(*v).to_string();
        def.attributes[at].name_made = frame.made(*v);
    }
    let parameters = def.attributes.iter().enumerate();
    def.attr_names = parameters.map(|(i, a)| (a.name.clone(), i)).collect();
    let code = def_body.code.clone();
    settle_locals(data, f, frame, &code);
    Some(f)
}

/// The variable table of `f`, whose body is now `code`: a part of what `frame` was made for.  The
/// locals `code` does not name are retired, and one that only a closure of another part keeps
/// counts as not captured here: its release is this frame's.
fn settle_locals(data: &mut Data, f: u32, frame: &Function, code: &Value) {
    let mut named = Vec::new();
    code.walk(&mut |n| named.extend(mentioned(n)));
    let keeps = |vars: &Function, w: u16, name: &str| {
        is_record_local(vars, w)
            && matches!(vars.tp(w).base(), Type::Reference(record, _)
                if capture_slot(data, frame, *record, name) != usize::MAX
                    || capture_slot(data, frame, *record, &format!("{name}__clos")) != usize::MAX)
    };
    let vars = &data.body(f).variables;
    let elsewhere: Vec<u16> = (0..vars.count())
        .filter(|&v| {
            let name = vars.name(v);
            vars.is_captured(v)
                && (0..frame.count()).any(|w| keeps(frame, w, name))
                && !named.iter().any(|&w| keeps(vars, w, name))
        })
        .collect();
    let vars = &mut data.bodies[f as usize].variables;
    for v in elsewhere {
        vars.not_captured(v);
    }
    vars.retire_unnamed(code);
}
