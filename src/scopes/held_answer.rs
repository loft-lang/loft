// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapOne` — `r = if d { g } else { h }; r` answers `if d { g } else { h }`.
//!
//! Which closure leaves decides, arm by arm, which record keeps a store two of them captured.
//! Held in a local first, the answer is one name for both and the arms are gone.  A fn local
//! that is bound, answered by the next statement and named nowhere else is that value, so the
//! value is written where the local was read, before anything reads the function's closures.
//! `r = h; if d { r = g; } r` is the same choice with one arm written first.
//!
//! A lambda in an arm got a name for the lambdas that capture the choice to hold it under
//! (`Parser::name_arm_closures`).  Where none did, the name goes, and the arm is its lambda.  A
//! call's closure keeps its name in a loop: the next pass releases it under that name.

use crate::data::{Data, DefType, Type, Value, v_block, v_if, v_set};
use crate::variables::Function;

/// Write every held answer of the functions of `fresh` where it is given.
pub(super) fn answer_in_place(data: &mut Data, fresh: &[u32]) {
    for &d_nr in fresh {
        bind_first_closures(data, d_nr);
        let def = data.def(d_nr);
        if matches!(def.def_type, DefType::Function) {
            let names = unread_arm_names(&def.code, def.variables());
            if !names.is_empty() {
                unname(&mut data.definitions[d_nr as usize].code, &names);
            }
        }
    }
    if !crate::keys::held_answer_in_place() {
        return;
    }
    for &d_nr in fresh {
        let def = data.def(d_nr);
        if !matches!(def.def_type, DefType::Function)
            || !matches!(def.returned().base(), Type::Function(..))
        {
            continue;
        }
        if vars_with_default(&def.code, def.variables()) {
            let def = &mut data.definitions[d_nr as usize];
            let mut code = std::mem::replace(&mut def.code, Value::Null);
            fold_defaults(&mut code, &def.variables);
            def.code = code;
        }
        let def = data.def(d_nr);
        let vars = def.variables();
        let mut held = Vec::new();
        find(&def.code, true, vars, &mut held);
        held.retain(|&r| {
            mentions(&def.code, r) == 2 && !may_answer_a_locals_closure(&def.code, r, vars, data)
        });
        if held.is_empty() {
            continue;
        }
        write(&mut data.definitions[d_nr as usize].code, &held);
    }
}

/// `@FR-L-CapOwn` — `f = made(1); r = same(f); r`: may what `r` is given be the closure a local of
/// this frame still names, handed back by a call?  Then `r` stays: it is the name the release of
/// `f` stands down for, and the call alone at the exit has none.
fn may_answer_a_locals_closure(code: &Value, r: u16, vars: &Function, data: &Data) -> bool {
    let lends = |a: &Value| {
        super::value_may_carry_fnref(a, vars, data)
            && a.any_node(&mut |n| matches!(n, Value::Var(x) if !vars.is_argument(*x)))
    };
    code.any_node(&mut |n| match n {
        Value::Set(v, value) if *v == r => value.any_node(&mut |c| match c {
            Value::Call(f, args) => {
                matches!(data.def(*f).def_type, DefType::Function)
                    && !data.def(*f).is_operator()
                    && matches!(data.def(*f).returned().base(), Type::Function(..))
                    && args.iter().enumerate().any(|(i, a)| {
                        !super::displaced_closure::takes_closure(data, *f, i) && lends(a)
                    })
            }
            Value::CallRef(_, args) => args.iter().any(lends),
            _ => false,
        }),
        _ => false,
    })
}

/// `fwd = made(1); if c { fwd = oth; }`: where a lambda captures the first closure under the name
/// the parser gave it (`Parser::name_displaced_closure`), `fwd = made(1)` binds that name, and
/// `fwd` from it.
fn bind_first_closures(data: &mut Data, d_nr: u32) {
    fn bind(n: &mut Value, x: u16, name: u16, tp: &Type) -> bool {
        if let Value::Set(v, value) = n
            && *v == x
            && !matches!(value.unspan(), Value::Null)
        {
            let first = std::mem::replace(&mut **value, Value::Null);
            **value = v_block(
                vec![v_set(name, first), Value::Var(name)],
                tp.clone(),
                "arm closure",
            );
            return true;
        }
        let mut done = false;
        n.for_each_child_mut(&mut |c| done = done || bind(c, x, name, tp));
        done
    }
    let def = &mut data.definitions[d_nr as usize];
    if !matches!(def.def_type, DefType::Function) {
        return;
    }
    let pairs: Vec<(u16, u16)> = def.variables.first_closures().to_vec();
    for (x, name) in pairs {
        if mentions(&def.code, name) > 0
            && bind(&mut def.code, x, name, def.variables.tp(x))
            && let Value::Block(body) = def.code.unspan_mut()
        {
            body.operators.insert(0, v_set(name, Value::Null));
        }
    }
}

/// The fn local a block binds and answers, and does nothing else.
fn named_value(n: &Value) -> Option<u16> {
    let Value::Block(body) = n.unspan() else {
        return None;
    };
    let [bind, answer] = body.operators.as_slice() else {
        return None;
    };
    match (bind.unspan(), answer.unspan()) {
        (Value::Set(v, _), Value::Var(w)) if v == w => Some(*v),
        _ => None,
    }
}

/// The names that hold an arm's closure for no one: set to null ahead of the branch, bound and
/// answered in the arm, and mentioned nowhere else.
fn unread_arm_names(code: &Value, vars: &Function) -> Vec<u16> {
    let mut names = Vec::new();
    let mut kept = Vec::new();
    code.walk(&mut |n| {
        if let Value::Loop(_) = n {
            n.walk(&mut |c| {
                if !matches!(c, Value::Span(..))
                    && let Some(v) = named_value(c)
                    && !gives_lambda(c)
                {
                    kept.push(v);
                }
            });
        }
    });
    code.walk(&mut |n| {
        if !matches!(n, Value::Span(..))
            && let Some(v) = named_value(n)
            && !kept.contains(&v)
            && !vars.is_argument(v)
            && matches!(vars.tp(v).base(), Type::Function(..))
        {
            names.push(v);
        }
    });
    names.retain(|&v| {
        let mut nulls = 0;
        code.walk(&mut |n| {
            nulls += usize::from(!matches!(n, Value::Span(..)) && sets_null(n, &[v]));
        });
        nulls == 1 && mentions(code, v) == 3
    });
    names
}

/// Is the value the block `n` names a lambda?
fn gives_lambda(n: &Value) -> bool {
    matches!(n.unspan(), Value::Block(body)
        if matches!(body.operators[0].unspan(), Value::Set(_, value)
            if super::capture_copy::built(value).is_some()))
}

fn sets_null(n: &Value, names: &[u16]) -> bool {
    matches!(n.unspan(), Value::Set(v, rhs) if names.contains(v) && matches!(rhs.unspan(), Value::Null))
}

/// Put each arm of `names` back to the lambda it holds.
fn unname(n: &mut Value, names: &[u16]) {
    if named_value(n).is_some_and(|v| names.contains(&v))
        && let Value::Block(body) = n.unspan_mut()
        && let Value::Set(_, value) = body.operators[0].unspan_mut()
    {
        *n = std::mem::replace(&mut **value, Value::Null);
    }
    if let Value::Block(body) | Value::Loop(body) = n.unspan_mut() {
        body.operators.retain(|op| !sets_null(op, names));
    } else if let Value::Insert(ops) = n.unspan_mut() {
        let before = ops.len();
        ops.retain(|op| !sets_null(op, names));
        if ops.len() == 1 && before > 1 {
            *n = ops.remove(0);
        }
    }
    n.for_each_child_mut(&mut |c| unname(c, names));
}

/// How often `code` names `v`: a write, a read or a call through it.
fn mentions(code: &Value, v: u16) -> usize {
    let mut n = 0;
    code.walk(&mut |x| {
        n += usize::from(match x {
            Value::Set(w, _) | Value::Var(w) | Value::CallRef(w, _) | Value::TupleGet(w, _) => {
                *w == v
            }
            Value::FnRef(_, w, _) | Value::FnRefDnr(w) => *w == v,
            _ => false,
        });
    });
    n
}

/// The next statement of `ops` after `i`, past the line marks.
fn next(ops: &[Value], i: usize) -> Option<usize> {
    (i + 1..ops.len()).find(|&j| !matches!(ops[j].unspan(), Value::Line(_)))
}

/// The local statement `i` of `ops` binds and the next one answers, with that one's place.
/// `tail` says whether the last statement of `ops` is what the function answers.
fn held_at(ops: &[Value], from: usize, tail: bool) -> Option<(u16, usize)> {
    let Value::Set(r, _) = ops[from].unspan() else {
        return None;
    };
    let at = next(ops, from)?;
    let answers = match ops[at].unspan() {
        Value::Return(v) => matches!(v.unspan(), Value::Var(w) if w == r),
        Value::Var(w) => w == r && tail && next(ops, at).is_none(),
        _ => false,
    };
    answers.then_some((*r, at))
}

/// The local statement `from` of `ops` gives another local's closure, and the next one gives a
/// second under a condition and nothing else; with that one's place.  The condition reads
/// neither, so it may come first.
fn default_at(ops: &[Value], from: usize, vars: &Function) -> Option<(u16, usize)> {
    let Value::Set(r, first) = ops[from].unspan() else {
        return None;
    };
    let Value::Var(x) = first.unspan() else {
        return None;
    };
    if vars.is_argument(*r) || !matches!(vars.tp(*r).base(), Type::Function(..)) {
        return None;
    }
    let at = next(ops, from)?;
    let Value::If(cond, then, other) = ops[at].unspan() else {
        return None;
    };
    let empty = match other.unspan() {
        Value::Null => true,
        Value::Block(body) => body
            .operators
            .iter()
            .all(|o| matches!(o.unspan(), Value::Line(_))),
        _ => false,
    };
    let sole = |v: &Value| matches!(v.unspan(), Value::Set(w, _) if w == r);
    let rebinds = match then.unspan() {
        Value::Block(body) => {
            body.operators
                .iter()
                .filter(|o| !matches!(o.unspan(), Value::Line(_)))
                .count()
                == 1
                && body.operators.iter().any(sole)
        }
        _ => sole(then),
    };
    (empty && rebinds && mentions(cond, *r) == 0 && mentions(cond, *x) == 0).then_some((*r, at))
}

/// Whether `code` holds a default to fold.
fn vars_with_default(code: &Value, vars: &Function) -> bool {
    let mut any = false;
    code.walk(&mut |n| {
        let ops = match n {
            Value::Block(b) | Value::Loop(b) => &b.operators,
            Value::Insert(ops) => ops,
            _ => return,
        };
        any |= (0..ops.len()).any(|i| default_at(ops, i, vars).is_some());
    });
    any
}

/// Write `r = h; if d { r = g; }` as `r = if d { g } else { h };`.
fn fold_defaults(n: &mut Value, vars: &Function) {
    let ops = match n.unspan_mut() {
        Value::Block(b) | Value::Loop(b) => Some(&mut b.operators),
        Value::Insert(ops) => Some(ops),
        _ => None,
    };
    if let Some(ops) = ops {
        let mut i = 0;
        while i < ops.len() {
            if let Some((r, j)) = default_at(ops, i, vars)
                && let Value::If(cond, then, _) = ops[j].unspan_mut()
            {
                let cond = std::mem::replace(&mut **cond, Value::Null);
                let second = set_value(then, r);
                if let Value::Set(_, first) = ops[i].unspan_mut() {
                    let first_value = std::mem::replace(&mut **first, Value::Null);
                    let arm = |v| v_block(vec![v], vars.tp(r).clone(), "arm");
                    **first = v_if(cond, arm(second), arm(first_value));
                }
                ops.remove(j);
            }
            i += 1;
        }
    }
    n.for_each_child_mut(&mut |c| fold_defaults(c, vars));
}

/// The value the one statement of `arm` gives `r`, taken out of it.
fn set_value(arm: &mut Value, r: u16) -> Value {
    match arm.unspan_mut() {
        Value::Set(w, v) if *w == r => std::mem::replace(&mut **v, Value::Null),
        Value::Block(b) => b
            .operators
            .iter_mut()
            .find(|o| matches!(o.unspan(), Value::Set(..)))
            .map_or(Value::Null, |o| set_value(o, r)),
        _ => Value::Null,
    }
}

fn find(n: &Value, tail: bool, vars: &Function, out: &mut Vec<u16>) {
    match n.unspan() {
        Value::Block(b) => find_in(&b.operators, tail, vars, out),
        Value::Insert(ops) => find_in(ops, tail, vars, out),
        Value::Loop(b) => find_in(&b.operators, false, vars, out),
        Value::If(_, t, f) => {
            find(t, tail, vars, out);
            find(f, tail, vars, out);
        }
        _ => {}
    }
}

fn find_in(ops: &[Value], tail: bool, vars: &Function, out: &mut Vec<u16>) {
    for (i, op) in ops.iter().enumerate() {
        if let Some((r, _)) = held_at(ops, i, tail)
            && !vars.is_argument(r)
            && matches!(vars.tp(r).base(), Type::Function(..))
        {
            out.push(r);
        }
        find(op, tail && next(ops, i).is_none(), vars, out);
    }
}

/// Every local of `held` is bound once and read once, so both places are found by its name.
fn write(n: &mut Value, held: &[u16]) {
    if let Value::Block(b) | Value::Loop(b) = n.unspan_mut() {
        write_in(&mut b.operators, held);
    } else if let Value::Insert(ops) = n.unspan_mut() {
        write_in(ops, held);
    }
    n.for_each_child_mut(&mut |c| write(c, held));
}

fn write_in(ops: &mut Vec<Value>, held: &[u16]) {
    let mut i = 0;
    while i < ops.len() {
        if let Some((r, j)) = held_at(ops, i, true)
            && held.contains(&r)
            && let Value::Set(_, rhs) = ops[i].unspan_mut()
        {
            let value = std::mem::replace(&mut **rhs, Value::Null);
            if let Value::Return(v) = ops[j].unspan_mut() {
                **v = value;
            } else {
                ops[j] = value;
            }
            ops.remove(i);
        }
        i += 1;
    }
}
