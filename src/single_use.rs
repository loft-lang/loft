// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-R-SingleUse`'s statement clause — a temporary assigned a pure value and read once, by
//! the next statement, is that value, decided in the IR phase for both backends.
//!
//! A comprehension binds each element to `_comp_N` and appends it in the next statement
//! (`_comp_1 = i * i + salt; OpPushInt(v, _comp_1)`): a store and a load per element.  When the
//! value is pure — operators over locals and literals, nothing that writes, calls user code or
//! faults into anything observable — and everything the next statement evaluates before the
//! read is pure too, moving the value into the read changes no order anyone can see.  The
//! temporary must be assigned once and read once in the whole function, and never captured.
//!
//! `LOFT_NO_SINGLE_USE=1` keeps every temporary (it also switches the inlined-body clause off,
//! `leaf_inline`); `LOFT_TRACE_SINGLE_USE=1` names each function and count.
use crate::data::{Data, DefType, Value};
use crate::same_read::pure;

fn off() -> bool {
    crate::env_once!(std::env::var("LOFT_NO_SINGLE_USE").is_ok_and(|v| v != "0"))
}

fn trace() -> bool {
    crate::env_once!(std::env::var("LOFT_TRACE_SINGLE_USE").is_ok_and(|v| v != "0"))
}

/// How often `node` reads and assigns each variable, as `(reads, sets)` per variable number:
/// one walk for the whole function (loft#2620 — counted per candidate, the walk was the
/// square of the function's size).
fn uses(node: &Value, counts: &mut crate::fxhash::FxHashMap<u16, (usize, usize)>) {
    match node {
        Value::Var(n) => counts.entry(*n).or_default().0 += 1,
        Value::Set(n, _) => counts.entry(*n).or_default().1 += 1,
        // Transparent: the wrapped node is counted as its child, below.
        Value::Span(_) => {}
        _ => {}
    }
    node.for_each_child(&mut |c| uses(c, counts));
}

/// The value a single-expression block wraps, or the node itself.
fn bare(v: &Value) -> &Value {
    if let Value::Block(b) = v.unspan() {
        let ops: Vec<&Value> = b
            .operators
            .iter()
            .filter(|o| !matches!(o, Value::Line(_)))
            .collect();
        if let [only] = ops.as_slice() {
            return bare(only);
        }
    }
    v
}

/// Does `next` read `t` once, with only pure operands evaluated before the read?  `Some(true)`
/// once the read is found, `Some(false)` while still looking, `None` when an impure operand
/// precedes it or the shape is not followed.
fn read_after_pure(data: &Data, next: &Value, t: u16) -> Option<bool> {
    match next.unspan() {
        Value::Var(n) if *n == t => Some(true),
        Value::Call(_, args) => {
            for a in args {
                match read_after_pure(data, a, t) {
                    Some(true) => return Some(true),
                    Some(false) if pure(data, a) => {}
                    _ => return None,
                }
            }
            Some(false)
        }
        other => pure(data, other).then_some(false),
    }
}

fn substitute(v: &mut Value, t: u16, e: &mut Option<Value>) {
    if matches!(v, Value::Var(n) if *n == t) {
        if let Some(e) = e.take() {
            *v = e;
        }
        return;
    }
    v.for_each_child_mut(&mut |c| substitute(c, t, e));
}

fn rewrite_in(
    data: &Data,
    vars: &crate::variables::Function,
    counts: &crate::fxhash::FxHashMap<u16, (usize, usize)>,
    node: &mut Value,
) -> usize {
    let mut moved = 0;
    node.for_each_child_mut(&mut |c| moved += rewrite_in(data, vars, counts, c));
    let block = match node {
        // A loop's body is a block of statements like any other (a comprehension's is).
        Value::Block(b) | Value::Loop(b) => b,
        _ => return moved,
    };
    let mut at = 0;
    while at + 1 < block.operators.len() {
        let Value::Set(tmp, e) = &block.operators[at] else {
            at += 1;
            continue;
        };
        let tmp = *tmp;
        // The name and capture tests first: only a comprehension temporary is a candidate.
        if !vars.label(tmp).starts_with("_comp_") || vars.is_captured(tmp) {
            at += 1;
            continue;
        }
        let value = bare(e).clone();
        let (reads, sets) = counts.get(&tmp).copied().unwrap_or_default();
        let admitted = reads == 1
            && sets == 1
            && pure(data, &value)
            && matches!(value.unspan(), Value::Call(..))
            && read_after_pure(data, &block.operators[at + 1], tmp) == Some(true);
        if admitted {
            block.operators.remove(at);
            substitute(&mut block.operators[at], tmp, &mut Some(value));
            moved += 1;
        } else {
            at += 1;
        }
    }
    moved
}

/// Move every admitted temporary into its read; answers how many.
pub fn rewrite_program(data: &mut Data) -> usize {
    if off() {
        return 0;
    }
    let mut total = 0;
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if def.def_type != DefType::Function || matches!(def_body.code(), Value::Null) {
            continue;
        }
        let vars = def_body.variables.clone();
        if !(0..vars.count()).any(|v| vars.label(v).starts_with("_comp_")) {
            continue;
        }
        let name = def.name().to_string();
        // Counted on the body as it stands before any move: a move leaves the counts of the
        // other temporaries as they were (it substitutes one read of the moved one).
        let mut counts = crate::fxhash::FxHashMap::default();
        uses(def_body.code(), &mut counts);
        let mut code = std::mem::replace(&mut data.bodies[d as usize].code, Value::Null);
        let n = rewrite_in(data, &vars, &counts, &mut code);
        data.bodies[d as usize].code = code;
        if n > 0 {
            if trace() {
                eprintln!("single-use: {name} — {n} temporary(ies) moved into their read");
            }
            data.bodies[d as usize].variables.reset_intervals();
            crate::scopes::compute_function_intervals(data, d);
            crate::scopes::assign_function_slots(data, d);
            total += n;
        }
    }
    crate::rewrite_census::fired("R-SingleUse", total);
    total
}
