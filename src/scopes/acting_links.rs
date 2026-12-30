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
fn crosses_an_element(v: &Value, link: &Value, data: &Data) -> bool {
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
    /// A step written in the key itself.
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
        // Only a key or an index: the value a write stores is no step of its path.
        let Value::Call(op, _) = n else {
            return;
        };
        let name = data.def(*op).name();
        if !written.contains(&std::ptr::from_ref(n))
            || !(names_a_place(data, *op) || matches!(name, "OpInsertVector" | "OpRemoveVector"))
        {
            return;
        }
        let Some(at) = beside(n, data) else {
            return;
        };
        let Value::Call(l, _) = at.link.unspan() else {
            return;
        };
        let Some(by) = at
            .later
            .iter()
            .find_map(|v| mover(v, &at, disturbed, &values, vars, data))
        else {
            return;
        };
        let link = data.def(*l).original_name();
        let (by, first) = match by {
            Mover::Called(f) => (format!("`{f}`"), format!("`k = {f}(…);`")),
            Mover::Written => ("its key".to_string(), "`k = …;`".to_string()),
        };
        out.push(ReshapeRefusal {
            file: def.position.file.to_string(),
            line,
            message: format!(
                "cannot write to what `{link}` answers while {by} moves the list it lies in — \
                 `{link}` has an effect of its own, so it runs once, before {by}, and the write \
                 would be lost. Take the key first ({first}), then write"
            ),
        });
    });
    out.dedup_by(|a, b| a.line == b.line && a.message == b.message);
    out
}
