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
        let def_body = data.body(d_nr);
        if matches!(def.def_type, DefType::Function) {
            let names = unread_arm_names(&def_body.code, def_body.variables());
            if !names.is_empty() {
                unname(&mut data.bodies[d_nr as usize].code, &names);
            }
        }
    }
    for &d_nr in fresh {
        fold_held_answer(data, d_nr);
        answer_chosen_apart(data, d_nr);
        name_handed_back(data, d_nr);
    }
}

/// Write each answer `d_nr` holds in a fn local where it is given.
pub(crate) fn fold_held_answer(data: &mut Data, d_nr: u32) {
    if !crate::keys::held_answer_in_place() {
        return;
    }
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    if !matches!(def.def_type, DefType::Function)
        || !matches!(def.returned().base(), Type::Function(..))
    {
        return;
    }
    if vars_with_default(&def_body.code, def_body.variables()) {
        let def = &mut data.definitions[d_nr as usize];
        let def_body = &mut data.bodies[d_nr as usize];
        let mut code = std::mem::replace(&mut def_body.code, Value::Null);
        fold_defaults(&mut code, &def_body.variables);
        def_body.code = code;
    }
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    let mut held = Vec::new();
    find(&def_body.code, true, def_body.variables(), &mut held);
    held.retain(|&r| mentions(&def_body.code, r) == 2);
    if !held.is_empty() {
        write(&mut data.bodies[d_nr as usize].code, &held);
    }
}

/// `@FR-L-CapOne` — `s2 = if p { s1 } else { outer }; if early { s2 } else { outer }`: an arm that
/// names a fn local whose closure the text cannot tell leaves by an exit of its own, as `if early {
/// return s2; } outer` does.  One exit for both arms stood the frame's other names down for `s2`
/// and for `outer`, and the one not answered was released by nobody.
/// A closure built in a loop keeps the one exit: its records hand their capture on
/// (`ClosureKeep::kept_captures`).
/// `LOFT_NO_MIXED_NAME_RELEASE=1` keeps the one exit.
fn answer_chosen_apart(data: &mut Data, d_nr: u32) {
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    if crate::keys::mixed_name_release_off()
        || !matches!(def.def_type, DefType::Function)
        || !matches!(def.returned().base(), Type::Function(..))
    {
        return;
    }
    let vars = def_body.variables();
    if any_exit(&def_body.code, &mut |e| {
        matches!(e, Value::Var(v) if !vars.is_argument(*v)
        && super::capture_adoption::captured_record(vars, &def_body.code, *v).is_none()
        && !super::capture_adoption::built_in_a_loop(
            data,
            &def_body.code,
            &super::capture_adoption::possible_records(vars, &def_body.code, *v),
        ))
    }) {
        crate::variants::exit_by_arm(&mut data.bodies[d_nr as usize].code);
    }
}

/// `@FR-L-CapOwn` — `f = made(1); g = f; same(f)`: a call at an exit may hand back a closure the
/// frame still names, and could not be handed the closure itself (`variants::hand_over_closures`:
/// `f` is not its one name).  Its answer gets a name, and so does each closure a call makes for
/// it, there and where a local takes the answer (`r = one(f, made(2))`), for the releases of the
/// frame to stand down for.  A closure another one captured is left alone: which record owns it is
/// not decided by a name (D-clo-54).  `LOFT_NO_HAND_BACK_NAME=1` names none.
fn name_handed_back(data: &mut Data, d_nr: u32) {
    if crate::keys::hand_back_name_off() || !matches!(data.def(d_nr).def_type, DefType::Function) {
        return;
    }
    name_made_for_locals(data, d_nr);
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    if !matches!(def.returned().base(), Type::Function(..))
        || !any_exit(&def_body.code, &mut |e| to_name(e, def_body.variables(), data))
    {
        return;
    }
    let mut code = std::mem::replace(&mut data.bodies[d_nr as usize].code, Value::Null);
    let mut vars = data.bodies[d_nr as usize].variables.clone();
    let tp = data.def(d_nr).returned().without_deps();
    crate::variants::exit_by_arm(&mut code);
    name_returns(&mut code, &tp, &mut vars, data);
    if let Value::Block(body) = code.unspan_mut()
        && let Some(last) = body.operators.last()
        && to_name(last, &vars, data)
    {
        let answer = body.operators.pop().expect("the last statement");
        let r = name_answer(answer, &tp, &mut vars, data, &mut body.operators);
        body.operators.push(Value::Var(r));
    }
    let def = &mut data.definitions[d_nr as usize];
    let def_body = &mut data.bodies[d_nr as usize];
    def_body.code = code;
    def_body.variables = vars;
}

/// [`hands_back`], and no closure of the frame captured what `call` is handed.
fn to_name(call: &Value, vars: &Function, data: &Data) -> bool {
    let captured =
        |a: &Value| a.any_node(&mut |n| matches!(n, Value::Var(v) if vars.is_captured(*v)));
    hands_back(call, vars, data)
        && match call.unspan() {
            Value::Call(_, args) => !args.iter().any(|a| !is_literal(a) && captured(a)),
            n => !captured(n),
        }
}

/// Is `a` a closure written in place?  What it captured is not handed on by its name.
fn is_literal(a: &Value) -> bool {
    matches!(a.unspan(), Value::Block(b) if b.name == "fn_ref_with_closure")
}

/// Give each closure a call makes for the call a fn local takes the answer of a name.
fn name_made_for_locals(data: &mut Data, d_nr: u32) {
    fn takes_made(n: &Value, vars: &Function, data: &Data) -> bool {
        let Value::Set(r, value) = n else {
            return false;
        };
        matches!(vars.tp(*r).base(), Type::Function(..))
            && to_name(value, vars, data)
            && made_args(value, vars, data).contains(&true)
    }
    fn name(n: &mut Value, vars: &mut Function, data: &Data) {
        if takes_made(n, vars, data)
            && let Value::Set(_, value) = n
        {
            let mut ops = Vec::new();
            let handed = name_args(value, vars, data, &mut ops);
            let set = std::mem::replace(n, Value::Null);
            ops.push(set);
            ops.extend(let_go(&handed));
            *n = Value::Insert(ops);
            return;
        }
        n.for_each_child_mut(&mut |c| name(c, vars, data));
    }
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    if !def_body.code
        .any_node(&mut |n| takes_made(n, def_body.variables(), data))
    {
        return;
    }
    let mut code = std::mem::replace(&mut data.bodies[d_nr as usize].code, Value::Null);
    let mut vars = data.bodies[d_nr as usize].variables.clone();
    name(&mut code, &mut vars, data);
    let def = &mut data.definitions[d_nr as usize];
    let def_body = &mut data.bodies[d_nr as usize];
    def_body.code = code;
    def_body.variables = vars;
}

/// Which arguments of `call` are themselves calls that answer a function value, and are lent to
/// `call`: one it takes over is released there.  A closure written in place beside one of them is
/// named with it, the callee answering either (`larger(fn() { p() }, made(1))`).
fn made_args(call: &Value, vars: &Function, data: &Data) -> Vec<bool> {
    let made = |a: &Value| match a.unspan() {
        Value::Call(f, _) => matches!(data.def(*f).returned().base(), Type::Function(..)),
        Value::CallRef(p, _) => matches!(vars.tp(*p).base(), Type::Function(_, r, ..)
            if matches!(r.base(), Type::Function(..))),
        _ => false,
    };
    match call.unspan() {
        Value::Call(f, args) => {
            let takes = |i: usize| super::displaced_closure::takes_closure(data, *f, i);
            let beside = args.iter().enumerate().any(|(i, a)| made(a) && !takes(i));
            args.iter()
                .enumerate()
                .map(|(i, a)| (made(a) || beside && is_literal(a)) && !takes(i))
                .collect()
        }
        Value::CallRef(_, args) => args.iter().map(made).collect(),
        _ => Vec::new(),
    }
}

/// The names in `handed` let go of the closures a call took over (`variants::LET_GO`).
fn let_go(handed: &[u16]) -> Option<Value> {
    (!handed.is_empty()).then(|| {
        let sets = handed.iter().map(|&v| v_set(v, Value::Null)).collect();
        v_block(sets, Type::Void, crate::variants::LET_GO)
    })
}

/// Does `ask` hold for the value of an exit of `code`: a return's, the last statement's, or an
/// arm's of either?
pub(crate) fn any_exit(code: &Value, ask: &mut impl FnMut(&Value) -> bool) -> bool {
    fn arms(v: &Value, ask: &mut impl FnMut(&Value) -> bool) -> bool {
        match v.unspan() {
            Value::If(_, t, e) => arms(t, ask) || arms(e, ask),
            Value::Block(b) => b.operators.last().is_some_and(|l| arms(l, ask)),
            Value::Return(_) => false,
            v => ask(v),
        }
    }
    arms(code, ask) || code.any_node(&mut |n| matches!(n, Value::Return(v) if arms(v, ask)))
}

fn name_returns(n: &mut Value, tp: &Type, vars: &mut Function, data: &Data) {
    if let Value::Return(answer) = n
        && to_name(answer, vars, data)
    {
        let answer = std::mem::replace(&mut **answer, Value::Null);
        let mut ops = Vec::new();
        let r = name_answer(answer, tp, vars, data, &mut ops);
        ops.push(Value::Return(Box::new(Value::Var(r))));
        *n = Value::Insert(ops);
        return;
    }
    n.for_each_child_mut(&mut |c| name_returns(c, tp, vars, data));
}

/// Bind `answer` to a name of its own, after each closure a call makes for it.
fn name_answer(
    mut answer: Value,
    tp: &Type,
    vars: &mut Function,
    data: &Data,
    ops: &mut Vec<Value>,
) -> u16 {
    let handed = name_args(&mut answer, vars, data, ops);
    let r = vars.add_temp_var(&format!("handed back {}", vars.count()), tp);
    ops.push(v_set(r, answer));
    ops.extend(let_go(&handed));
    r
}

/// Bind each closure a call makes for `call` to a name, in `ops`, in the order they are made.
/// Answers the names of those `call` takes over, which let go of them after it.
fn name_args(call: &mut Value, vars: &mut Function, data: &Data, ops: &mut Vec<Value>) -> Vec<u16> {
    let params: Vec<Type> = match call.unspan() {
        Value::Call(f, _) => data
            .def(*f)
            .attributes()
            .iter()
            .map(|a| a.typedef.clone())
            .collect(),
        Value::CallRef(p, _) => match vars.tp(*p).base() {
            Type::Function(params, ..) => params.clone(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    let named = made_args(call, vars, data);
    let last = named.iter().rposition(|&m| m).map_or(0, |at| at + 1);
    let callee = match call.unspan() {
        Value::Call(f, _) => Some(*f),
        _ => None,
    };
    let callee_owns =
        |i: usize| callee.is_some_and(|f| super::displaced_closure::takes_closure(data, f, i));
    let mut handed = Vec::new();
    if let Value::Call(_, args) | Value::CallRef(_, args) = call.unspan_mut() {
        for (i, a) in args.iter_mut().enumerate().take(last) {
            // An argument before a named one is evaluated before it still.
            let scalar = params.get(i).is_some_and(|t| {
                matches!(
                    t.base(),
                    Type::Integer(_)
                        | Type::Boolean
                        | Type::Float
                        | Type::Single
                        | Type::Character
                        | Type::Enum(_, false, _)
                )
            });
            let calls = a.any_node(&mut |n| matches!(n, Value::Call(..) | Value::CallRef(..)));
            let given_up = callee_owns(i) && calls;
            let Some(at) = params
                .get(i)
                .filter(|_| named[i] || given_up || (scalar && calls))
            else {
                continue;
            };
            let at = at.without_deps();
            let value = std::mem::replace(a, Value::Null);
            let r = name_answer(value, &at, vars, data, ops);
            if given_up {
                handed.push(r);
            }
            *a = Value::Var(r);
        }
    }
    handed
}

/// Is `call` one that answers a function value, and may hand back a closure this frame names or
/// made for it?
pub(crate) fn hands_back(call: &Value, vars: &Function, data: &Data) -> bool {
    let lends = |a: &Value| {
        super::value_may_carry_fnref(a, vars, data)
            && a.any_node(&mut |n| match n {
                Value::Var(x) => !vars.is_argument(*x),
                Value::Call(f, _) => matches!(data.def(*f).returned().base(), Type::Function(..)),
                _ => false,
            })
    };
    match call.unspan() {
        Value::Call(f, args) => {
            matches!(data.def(*f).def_type, DefType::Function)
                && !data.def(*f).is_operator()
                && matches!(data.def(*f).returned().base(), Type::Function(..))
                && args
                    .iter()
                    .enumerate()
                    .any(|(i, a)| !super::displaced_closure::takes_closure(data, *f, i) && lends(a))
        }
        Value::CallRef(_, args) => {
            crate::keys::given_answer_refusal_off() && args.iter().any(lends)
        }
        _ => false,
    }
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
    let def_body = &mut data.bodies[d_nr as usize];
    if !matches!(def.def_type, DefType::Function) {
        return;
    }
    let pairs: Vec<(u16, u16)> = def_body.variables.first_closures().to_vec();
    for (x, name) in pairs {
        if mentions(&def_body.code, name) > 0
            && bind(&mut def_body.code, x, name, def_body.variables.tp(x))
            && let Value::Block(body) = def_body.code.unspan_mut()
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
