// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-E-Place` — a place behind a `-> &T` call that has an effect of its own, beside an operand
//! that moves the list the place lies in: `pick(e, 0).h[grow(e, 1)]`.
//!
//! Such a call runs once, in its turn, so its place cannot be addressed again after `grow` has run
//! (`super::args` does that for a call that only answers a place).  An operator that READS the place
//! gets a copy of the record the call answered (`super::link_keep`).  A write to a copy would be lost,
//! so an operator that WRITES there is refused ([`refusals`]), as `(B-Ref-Reshape)` refuses it for a
//! function handed such an element.
//!
//! A write to a list of a linked group owes every other member the element, so the parser holds the
//! record the call answered over the key and the value ([`HELD`]).  Where one of them may move that
//! record the write is refused too.

use super::disturbance::{CAPTURE_SLOT_BIT, ContainerAt, DisturbedParams, ViewCause};
use super::link_keep::{link_under, moves_the_room, moves_through_a_name};
use super::places::{ParamPlace, call_arg_at, compose_param_at};
use super::reshape_refusals::{
    ReshapeRefusal, callee_answers_element_in, may_be_disturbed, walk_lined,
};
use crate::data::{Data, DefType, Type, Value};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::use_analysis::{ANY_FIELD, names_a_place};
use crate::variables::Function;

/// The operand of operator call `n` that starts at an acting link call, with that call, the
/// variable its place lives in and the operands evaluated after it.
pub(super) struct Beside<'v> {
    pub(super) link: &'v Value,
    pub(super) holder: u16,
    pub(super) later: &'v [Value],
    path: &'v Value,
}

pub(super) fn beside<'v>(n: &'v Value, data: &Data) -> Option<Beside<'v>> {
    let Value::Call(d, args) = n else {
        return None;
    };
    if args.len() < 2 || !data.def(*d).name().starts_with("Op") {
        return None;
    }
    args[..args.len() - 1]
        .iter()
        .enumerate()
        .find_map(|(i, path)| {
            let (link, holder) = link_under(path, data)?;
            let Value::Call(l, _) = link.unspan() else {
                return None;
            };
            (!super::args::place_call_repeats(data, *l)).then_some(Beside {
                link,
                holder,
                later: &args[i + 1..],
                path,
            })
        })
}

/// The operand operator `name` writes the place of.
fn written_operand(name: &str) -> Option<usize> {
    crate::pure_reuse::text_write_target(name).or_else(|| {
        (super::args::VECTOR_MUTATORS.contains(&name)
            || super::disturbance::is_growth_op(name)
            || matches!(name, "OpHashRemove" | "OpCreateStack"))
        .then_some(0)
    })
}

/// The operators of `code` that reach a place something writes: each step of a path that is written,
/// removed from, linked to or handed to a function that writes it, also through the name the
/// compiler gave it.
pub(super) fn written_places(
    code: &Value,
    vars: &Function,
    data: &Data,
    memo: &mut HashMap<u32, HashSet<u16>>,
) -> HashSet<*const Value> {
    let mut out: HashSet<*const Value> = HashSet::default();
    let mut names: HashSet<u16> = HashSet::default();
    code.walk(&mut |n| match n {
        Value::Call(d, args) => {
            let name = data.def(*d).name();
            if name.starts_with("Op") {
                let Some(at) = written_operand(name) else {
                    return;
                };
                out.insert(std::ptr::from_ref(n));
                if let Some(target) = args.get(at) {
                    steps(target, data, &mut out, &mut names);
                }
                if name == "OpHashRemove"
                    && let Some(record) = args.get(1)
                {
                    steps(record, data, &mut out, &mut names);
                }
            } else if data.loft_defined(*d) {
                let written =
                    crate::use_analysis::callee_written_params(data, *d, memo, &mut Vec::new());
                for (j, arg) in args.iter().enumerate() {
                    if u16::try_from(j).is_ok_and(|j| written.contains(&j)) {
                        steps(arg, data, &mut out, &mut names);
                    }
                }
            }
        }
        Value::Set(x, from) if vars.names_a_place(*x) => {
            names.insert(*x);
            steps(from, data, &mut out, &mut names);
        }
        _ => {}
    });
    loop {
        let before = names.len();
        code.walk(&mut |n| {
            if let Value::Set(x, from) = n
                && names.contains(x)
                && (vars.is_compiler_generated(*x) || vars.names_a_place(*x))
            {
                steps(from, data, &mut out, &mut names);
            }
        });
        if names.len() == before {
            return out;
        }
    }
}

/// The steps of the path `v`, outermost first, and the variable it ends in.
fn steps(v: &Value, data: &Data, out: &mut HashSet<*const Value>, names: &mut HashSet<u16>) {
    match v {
        Value::Span(b) => steps(&b.1, data, out, names),
        Value::Var(x) => {
            names.insert(*x);
        }
        Value::Call(d, args) if names_a_place(data, *d) => {
            out.insert(std::ptr::from_ref(v));
            if let Some(base) = args.first() {
                steps(base, data, out, names);
            }
        }
        Value::Block(b) if matches!(b.name, "ncr" | "ncc") => {
            if let Some(Value::Set(_, from)) = b.operators.first().map(Value::unspan) {
                steps(from, data, out, names);
            }
        }
        _ => {}
    }
}

/// Does the path of `at` cross an element between the link call and its end?
pub(super) fn crosses_an_element(v: &Value, link: &Value, data: &Data) -> bool {
    if std::ptr::eq(v.unspan(), link) {
        return false;
    }
    match v.unspan() {
        Value::Call(d, args) => {
            data.def(*d).name() != "OpGetField"
                || args
                    .first()
                    .is_some_and(|b| crosses_an_element(b, link, data))
        }
        _ => true,
    }
}

/// May the place that link call `link` answers lie in the list at field `field` of `root`?
fn answers_from(link: &Value, root: u16, field: u32, data: &Data) -> bool {
    let Value::Call(l, args) = link.unspan() else {
        return true;
    };
    let mut answers = false;
    for (p, arg) in args.iter().enumerate() {
        let Some((base, at)) = call_arg_at(arg, data) else {
            // (A link of a link: its own argument holds the place.)
            answers |= link_under(arg, data).is_some_and(|(_, holder)| holder == root);
            continue;
        };
        if base.0 != root {
            continue;
        }
        let inside = match (base.1, field) {
            (ANY_FIELD, f) => f,
            _ if at.depth > 0 && base.1 != field => continue,
            _ => ANY_FIELD,
        };
        answers |= u16::try_from(p)
            .ok()
            .and_then(|p| callee_answers_element_in(*l, p, inside, data, 0))
            .unwrap_or(true);
    }
    answers
}

/// The functions the function values of a body hold, and the variables their closures captured.
struct Values {
    targets: HashMap<u16, u32>,
    captures: HashMap<u16, Vec<(i32, u16)>>,
}

/// What moves a list.
enum Mover {
    Called(String),
    /// A step written in the key or value itself.
    Written,
}

/// What in `v` moves the list the place of `at` lies in.  A function value nothing is known of is taken
/// to move what it is handed.
fn mover(
    v: &Value,
    at: &Beside,
    disturbed: &DisturbedParams,
    values: &Values,
    vars: &Function,
    data: &Data,
) -> Option<Mover> {
    let mut found = None;
    let record = match at.link.unspan() {
        Value::Call(l, _) => match Type::peel_link(&data.def(*l).returned).base() {
            Type::Reference(d, _) | Type::Enum(d, true, _) => Some(*d),
            _ => None,
        },
        _ => None,
    };
    let inner_moves = crosses_an_element(at.path, at.link, data);
    v.walk(&mut |n| {
        if found.is_some() {
            return;
        }
        let (callee, args, captured, name) = match n {
            Value::Call(d, args) if data.loft_defined(*d) => {
                (*d, args, None, data.def(*d).original_name())
            }
            Value::Call(d, args) => {
                if moves_the_room(data.def(*d).name())
                    && args.first().and_then(|a| call_arg_at(a, data)).is_some_and(
                        |((root, field), base)| {
                            root == at.holder
                                && (base.depth == 0 || inner_moves)
                                && answers_from(at.link, root, field, data)
                        },
                    )
                {
                    found = Some(Mover::Written);
                }
                return;
            }
            Value::CallRef(f, args) => {
                let name = vars.written_name(*f).to_string();
                let Some(&d) = values.targets.get(f) else {
                    if args.iter().any(|a| {
                        call_arg_at(a, data).is_some_and(|((x, _), _)| {
                            x == at.holder
                                && may_be_disturbed(data, vars.tp(x), &mut HashSet::default())
                        })
                    }) {
                        found = Some(Mover::Called(name));
                    }
                    return;
                };
                (d, args, values.captures.get(f), name)
            }
            _ => return,
        };
        // The place a slot names here: an argument, or a local the closure captured.
        let base_of = |slot: u16| -> Option<(ParamPlace, ContainerAt)> {
            if slot & CAPTURE_SLOT_BIT == 0 {
                return args
                    .get(usize::from(slot))
                    .and_then(|a| call_arg_at(a, data));
            }
            let off = i32::from(slot & !CAPTURE_SLOT_BIT) * 4;
            captured?
                .iter()
                .find(|&&(o, _)| o == off)
                .map(|&(_, x)| ((x, ANY_FIELD), ContainerAt::at(0, None)))
        };
        let moves = disturbed.get(&callee).is_some_and(|m| {
            m.iter().any(|(&(slot, inner), d)| {
                matches!(d.cause, ViewCause::Grown | ViewCause::Reshaped)
                    && (d.at.depth == 0 || inner_moves)
                    && base_of(slot).is_some_and(|(base, base_at)| {
                        let (place, _) = compose_param_at(base, base_at, inner, d.at);
                        place.0 == at.holder && answers_from(at.link, place.0, place.1, data)
                    })
            })
        }) || args.iter().enumerate().any(|(i, a)| {
            call_arg_at(a, data).is_some_and(|((root, _), _)| root == at.holder)
                && u16::try_from(i).is_ok_and(|i| {
                    moves_through_a_name(data, callee, i, record, &mut HashSet::default())
                })
        });
        if moves {
            found = Some(Mover::Called(name));
        }
    });
    found
}

/// A write to a list of a linked group in `ops`: the record it holds, found through an acting link call,
/// the operands that run while it is held, each with whether it is the key, and its line.
struct GroupWrite<'v> {
    at: Beside<'v>,
    operands: Vec<(&'v Value, bool)>,
    line: Option<u32>,
}

fn group_writes<'v>(ops: &'v [Value], vars: &Function, data: &Data) -> Vec<GroupWrite<'v>> {
    let mut out = Vec::new();
    for (k, op) in ops.iter().enumerate() {
        let Value::Set(held, path) = op.unspan() else {
            continue;
        };
        if !holds_a_group_record(vars, *held) {
            continue;
        }
        let Some((link, holder)) = link_under(path, data) else {
            continue;
        };
        let names = |n: &Value, v: u16| n.any_node(&mut |u| matches!(u, Value::Var(x) if *x == v));
        let held_over = ops[k + 1..]
            .iter()
            .rposition(|o| names(o, *held))
            .map_or(&ops[ops.len()..], |last| &ops[k + 1..=k + 1 + last]);
        // The element is found through the held record, by its index or its key.
        let found = held_over.iter().find_map(|o| match o.unspan() {
            Value::Set(_, path) if names(path, *held) => Some(path.as_ref()),
            _ => None,
        });
        let operands = held_over.iter().map(|o| {
            let is_key = match o.unspan() {
                Value::Set(v, path) => {
                    found.is_some_and(|f| std::ptr::eq(f, path.as_ref()) || names(f, *v))
                }
                _ => false,
            };
            (o, is_key)
        });
        out.push(GroupWrite {
            at: Beside {
                link,
                holder,
                later: &[],
                path,
            },
            operands: operands.collect(),
            line: ops[..k].iter().rev().find_map(|o| match o.unspan() {
                Value::Line(n) => Some(*n),
                _ => None,
            }),
        });
    }
    out
}

/// The local that holds the record of a group's list over a key or a value that may move it
/// (`Parser::hold_calling_place`).
const HELD: &str = "_called_";

/// Is `v` such a local?
pub(super) fn holds_a_group_record(vars: &Function, v: u16) -> bool {
    vars.is_compiler_generated(v) && vars.name(v).starts_with(HELD)
}

/// The block that makes the record a group's element is given, in front of the search for the element
/// (`Parser::value_first`).
pub(crate) const VALUE_FIRST: &str = "value_first";

pub(super) fn is_value_first(op: &Value) -> bool {
    matches!(op.unspan(), Value::Block(b) if b.name == VALUE_FIRST)
}

/// Does `v` call a function that moves a list otherwise than by adding to it?
pub(super) fn calls_that_shift(
    v: &Value,
    vars: &Function,
    data: &Data,
    disturbed: &DisturbedParams,
    targets: &super::args::FnTargets,
    seen: &mut std::collections::HashMap<u32, bool>,
) -> bool {
    v.any_node(&mut |n| {
        let (args, shifts) = match n {
            Value::Call(d, args) if data.loft_defined(*d) => (args, true),
            Value::CallRef(_, args) => (args, true),
            _ => return false,
        };
        // Its arguments are nodes of their own; one that is handed no record moves nothing.
        shifts
            && args.iter().any(|a| {
                !matches!(a.unspan(), Value::Var(x) if crate::data::is_scalar(vars.tp(*x)))
                    && call_arg_at(a, data).is_some()
            })
            && super::args::list_move(n, None, data, Some(disturbed), targets, seen)
                == super::args::ListMove::Other
    })
}

/// A record is held over what may move it only behind a link call with an effect of its own, or where the
/// key moves elements otherwise than by adding; behind any other link call, where the value does so, it is
/// held once the value is made.  The path of any other is written out again where the held name stands, and
/// finds the record where it is then.  Asked once every body is parsed, since a
/// function further down may be the one called.
pub(super) fn name_idle_paths_again(data: &mut Data, database: &crate::database::Stores) {
    let holds = |d: u32, data: &Data| {
        let vars = &data.def(d).variables;
        !vars.done && (0..vars.count()).any(|v| holds_a_group_record(vars, v))
    };
    let holding: Vec<u32> = (0..data.definitions())
        .filter(|&d| holds(d, data))
        .collect();
    if holding.is_empty() {
        return;
    }
    let disturbed = {
        let _param_writes = crate::parser::param_writes_summary_lazy(data);
        let _written_params = crate::use_analysis::written_params_summary_lazy(data);
        super::disturbance::disturbed_params_map(data, Some(database))
    };
    let mut seen = std::collections::HashMap::default();
    for d in holding {
        let def = data.def(d);
        let vars = &def.variables;
        let targets = super::phase::collect_fnref_targets(&def.code, vars);
        let mut idle: HashMap<u16, Value> = HashMap::default();
        // Held, once the value is made.
        let mut late: HashSet<u16> = HashSet::default();
        def.code.walk(&mut |n| {
            let ops = match n {
                Value::Insert(ops) => ops,
                Value::Block(b) | Value::Loop(b) => &b.operators,
                _ => return,
            };
            for (k, op) in ops.iter().enumerate() {
                let Value::Set(v, path) = op.unspan() else {
                    continue;
                };
                let link = link_under(path, data);
                if !holds_a_group_record(vars, *v)
                    || link.is_some_and(|(link, _)| {
                        !matches!(link.unspan(), Value::Call(l, _) if super::args::place_call_repeats(data, *l))
                    })
                {
                    continue;
                }
                let mut shifts = |op: &Value| calls_that_shift(op, vars, data, &disturbed, &targets, &mut seen);
                // The key runs up to the first use of the held name.
                let used = ops[k + 1..].iter().position(|o| o.reads_var(*v)).map_or(k, |u| k + 1 + u);
                if ops[k + 1..=used].iter().any(|o| !is_value_first(o) && shifts(o)) {
                    continue;
                }
                if link.is_some() && ops[k + 1..=used].iter().any(|o| is_value_first(o) && shifts(o)) {
                    late.insert(*v);
                    continue;
                }
                let path = match path.unspan() {
                    Value::Call(op, args)
                        if data.def(*op).name() == "OpGetField" && args.get(1) == Some(&Value::Int(0)) =>
                    {
                        args[0].clone()
                    }
                    _ => path.as_ref().clone(),
                };
                idle.insert(*v, path);
            }
        });
        if idle.is_empty() && late.is_empty() {
            continue;
        }
        let mut code = std::mem::replace(&mut data.definitions[d as usize].code, Value::Null);
        code.map_nodes(&mut |n| {
            if let Value::Insert(ops) = n
                && let Some(at) = ops
                    .iter()
                    .position(|o| matches!(o.unspan(), Value::Set(v, _) if late.contains(v)))
                && let Some(made) = ops.iter().position(is_value_first)
                && at < made
            {
                ops[at..=made].rotate_left(1);
            }
            if let Value::Set(v, _) = n
                && idle.contains_key(v)
            {
                *n = Value::Insert(Vec::new());
            } else if let Value::Var(v) = n
                && let Some(path) = idle.get(v)
            {
                *n = path.clone();
            }
        });
        data.definitions[d as usize].code = code;
    }
}

fn refusal(
    file: String,
    line: u32,
    at: &Beside,
    by: Mover,
    is_key: bool,
    data: &Data,
) -> ReshapeRefusal {
    let called = match at.link.unspan() {
        Value::Call(l, _) => data.def(*l).original_name(),
        _ => String::new(),
    };
    let (what, short) = if is_key { ("key", 'k') } else { ("value", 'v') };
    let (by, first) = match by {
        Mover::Called(f) => (format!("`{f}`"), format!("`{short} = {f}(…);`")),
        Mover::Written => (format!("its {what}"), format!("`{short} = …;`")),
    };
    ReshapeRefusal {
        file,
        line,
        message: format!(
            "cannot write to what `{called}` answers while {by} moves the list it lies in — `{called}` \
             has an effect of its own, so it runs once, before {by}, and the write would be lost. \
             Take the {what} first ({first}), then write"
        ),
    }
}

/// The writes of definition `d_nr` that would land in the room a list has left.
pub(super) fn refusals(
    data: &Data,
    d_nr: u32,
    disturbed: Option<&DisturbedParams>,
) -> Vec<ReshapeRefusal> {
    let def = data.def(d_nr);
    let mut out: Vec<ReshapeRefusal> = Vec::new();
    let Some(disturbed) = disturbed else {
        return out;
    };
    if !matches!(def.def_type, DefType::Function)
        || !crate::keys::link_in_place_enabled()
        || !def
            .code
            .any_node(&mut |n| matches!(n, Value::Call(..)) && beside(n, data).is_some())
    {
        return out;
    }
    let vars = &def.variables;
    let written = written_places(&def.code, vars, data, &mut HashMap::default());
    let values = if (0..vars.count()).any(|v| matches!(vars.tp(v).base(), Type::Function(..))) {
        Values {
            targets: super::phase::collect_fnref_targets(&def.code, vars)
                .into_iter()
                .filter(|&(_, d)| d != u32::MAX)
                .collect(),
            captures: super::phase::collect_fnref_captures(&def.code, vars, data),
        }
    } else {
        Values {
            targets: HashMap::default(),
            captures: HashMap::default(),
        }
    };
    walk_lined(&def.code, def.position.line, &mut |n, line| {
        let ops: &[Value] = match n.unspan() {
            Value::Block(b) | Value::Loop(b) => &b.operators,
            Value::Insert(ops) => ops,
            _ => &[],
        };
        for w in group_writes(ops, vars, data) {
            let by = w.operands.iter().find_map(|&(v, is_key)| {
                Some((is_key, mover(v, &w.at, disturbed, &values, vars, data)?))
            });
            if let Some((is_key, by)) = by {
                let file = def.position.file.to_string();
                let line = w.line.unwrap_or(line);
                out.push(refusal(file, line, &w.at, by, is_key, data));
            }
        }
        // Of the values a write stores only that of a keyed element (`c[k] = v`): it is filed by a
        // search of the collection, in the room the list left.
        let Value::Call(op, _) = n else {
            return;
        };
        let name = data.def(*op).name();
        if !written.contains(&std::ptr::from_ref(n))
            || !(names_a_place(data, *op)
                || matches!(name, "OpInsertVector" | "OpRemoveVector" | "OpSetKeyed"))
        {
            return;
        }
        let Some(at) = beside(n, data) else {
            return;
        };
        let Some((i, by)) = at
            .later
            .iter()
            .enumerate()
            .find_map(|(i, v)| Some((i, mover(v, &at, disturbed, &values, vars, data)?)))
        else {
            return;
        };
        let is_key = name != "OpSetKeyed" || i > 0;
        let file = def.position.file.to_string();
        out.push(refusal(file, line, &at, by, is_key, data));
    });
    out.dedup_by(|a, b| a.line == b.line && a.message == b.message);
    out
}
