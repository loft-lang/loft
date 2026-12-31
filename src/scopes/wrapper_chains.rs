// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapOwn` (loft#3401) — a closure a call makes over a closure another call made over `x`.
//!
//! `f = made(i); if i == 1 { b = wrap(f); a = wrap(b) }` in a loop, `a` from outside it: `a` holds
//! `b`'s closure and that one holds `f`'s.  The end of `f` hands its closure on by the name `b`
//! (`closure_keep::made_over_dead`), so `b` lives as long as `f` does.  Two shapes break that, and
//! both are made the one that holds: the name of a call written inside the other
//! (`wrap(wrap(f))`) is a statement of the pass ([`name_inner_calls`], [`splice`]), and a name the
//! text gives a block inside the one of `f` is declared ahead of that block ([`beside`]).  Where a
//! loop stands between the two, a later pass gives `b` another closure while `a` may keep an
//! earlier one: such a program is refused ([`crossed`], `@C211`).
//! `LOFT_NO_WRAPPER_CHAIN_NAMES=1` leaves the names as the text has them.

use super::kept_closure::{At, Body};
use crate::data::{Data, DefType, Type, Value, v_set};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

/// What the name of a closure a call answers inside another call begins with (`held_answer`).
const HANDED_BACK: &str = "handed back ";

fn off() -> bool {
    crate::env_once!(crate::keys::env_set("LOFT_NO_WRAPPER_CHAIN_NAMES"))
}

/// The locals the closure that the call `value` answers was made over.
fn made_over(value: &Value, data: &Data) -> Vec<u16> {
    // Handed over through a value, it may be: the answer is the only one to hold it.
    let handed = crate::variants::by_value::handed_locals(value);
    if !handed.is_empty() {
        return handed;
    }
    let Value::Call(g, args) = value.unspan() else {
        return Vec::new();
    };
    super::wrapped_builds::wrapped_params(data, *g)
        .into_iter()
        .filter_map(|p| match args.get(p).map(Value::unspan) {
            Some(Value::Var(x)) => Some(*x),
            _ => None,
        })
        .collect()
}

/// `(name, local)` for each name a loop of `code` gives a closure a call made over the local.
pub(super) fn over(data: &Data, code: &Value) -> Vec<(u16, u16)> {
    let mut out = Vec::new();
    code.walk(&mut |l| {
        if let Value::Loop(b) = l {
            for op in &b.operators {
                op.walk(&mut |n| {
                    if let Value::Set(a, rhs) = n {
                        out.extend(made_over(rhs, data).into_iter().map(|x| (*a, x)));
                    }
                });
            }
        }
    });
    out.sort_unstable();
    out.dedup();
    out
}

/// The records built in a loop pass for a closure a call makes another over, which a name from
/// outside the pass keeps or the function answers, where what they captured does not stay with the
/// frame (`mixed_names::frame_builds`): as one kept itself, each owns a copy of what the pass did
/// not make.
pub(super) fn kept_under_a_wrapper(
    body: &Body,
    code: &Value,
    vars: &Function,
    data: &Data,
) -> HashSet<u16> {
    let mut out = HashSet::default();
    let borrows = super::mixed_names::frame_builds(data, vars, code);
    for (f, rhs, at) in body.sets() {
        let Value::Block(build) = rhs.unspan() else {
            continue;
        };
        if let Some(record) = super::closure_keep::record_built(build, data)
            && build.name == "fn_ref_with_closure"
            && !at.loops.is_empty()
            && !borrows.iter().any(|(r, _)| *r == record)
            && kept(body, *f, at, vars, data).is_some()
        {
            out.insert(record);
        }
    }
    out
}

/// The arguments of the call `value` its closure is not made over, where it is made over one.
pub(super) fn beside_what_it_wraps<'a>(value: &'a Value, data: &Data) -> Option<Vec<&'a Value>> {
    if made_over(value, data).is_empty() {
        return None;
    }
    let Value::Call(g, args) = value.unspan() else {
        return None;
    };
    let over = super::wrapped_builds::wrapped_params(data, *g);
    let wrapped = |p: usize| over.contains(&p) && matches!(args[p].unspan(), Value::Var(_));
    Some(
        (0..args.len())
            .filter(|p| !wrapped(*p))
            .map(|p| &args[p])
            .collect(),
    )
}

/// Give the inner call of `a = wrap(over(p))` in a loop a name in the statement before it, where
/// `p` is a local record or collection: its end asks the name.  Runs ahead of the choice of a
/// moved variant, which would hand the unnamed closure to `wrap`.  Only where the call is the
/// first argument that is no constant: a call may change what a later one reads.
pub(crate) fn name_inner_calls(data: &mut Data, d_nr: u32) {
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    if off()
        || !matches!(def.def_type, DefType::Function)
        || !def_body.code
            .any_node(&mut |n| over_a_place(n, &def_body.variables, data).is_some())
    {
        return;
    }
    let mut code = std::mem::replace(&mut data.bodies[d_nr as usize].code, Value::Null);
    let mut vars = data.bodies[d_nr as usize].variables.clone();
    name_in_lists(&mut code, false, &mut vars, data);
    let def = &mut data.definitions[d_nr as usize];
    let def_body = &mut data.bodies[d_nr as usize];
    def_body.code = code;
    def_body.variables = vars;
}

/// `w = wrap; a = w(f)` in a loop: a call through a name that holds one function, or closures of one
/// lambda, on every run is a call of that one, which tells what its closure is made over; a lambda
/// takes the closure the name holds behind the arguments.  Only where it takes no more than that.
/// `LOFT_NO_NAMED_WRAPPER_CALL=1` leaves the call as it is.
pub(crate) fn call_by_name(data: &mut Data, d_nr: u32) {
    if crate::env_once!(crate::keys::env_set("LOFT_NO_NAMED_WRAPPER_CALL"))
        || !matches!(data.def(d_nr).def_type, DefType::Function)
    {
        return;
    }
    let mut target: HashMap<u16, (u32, bool)> = HashMap::default();
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    def_body.code.walk(&mut |n| {
        if let Value::Set(_, rhs) = n
            && let Value::CallRef(w, args) = rhs.unspan()
            && let Some((g, closure)) = called(data, d_nr, *w, args.len())
            && matches!(data.def(g).returned().base(), Type::Function(..))
        {
            target.insert(*w, (g, closure));
        }
    });
    if !target.is_empty() {
        let mut code = std::mem::replace(&mut data.bodies[d_nr as usize].code, Value::Null);
        let half = data.def_nr("OpFnRefClosure");
        by_name(&mut code, false, &target, half);
        data.bodies[d_nr as usize].code = code;
    }
}

/// The function a call through `w` with `given` arguments reaches on every run, and whether it takes
/// the closure `w` holds behind them.
pub(crate) fn called(data: &Data, d_nr: u32, w: u16, given: usize) -> Option<(u32, bool)> {
    let takes = |g: u32| data.def(g).attributes();
    if let Some(g) = crate::closure_copy::known_target(data, d_nr, w) {
        return (takes(g).len() == given).then_some((g, false));
    }
    let g = crate::closure_copy::known_lambda(data, d_nr, w)?;
    let of = takes(g);
    (of.len() == given + 1 && of.last().is_some_and(|a| a.label() == "__closure"))
        .then_some((g, true))
}

fn by_name(n: &mut Value, looped: bool, target: &HashMap<u16, (u32, bool)>, half: u32) {
    let n = n.unspan_mut();
    let looped = looped || matches!(n, Value::Loop(_));
    if looped
        && let Value::Set(_, rhs) = n
        && let Value::CallRef(w, args) = rhs.unspan_mut()
        && let Some((g, closure)) = target.get(w)
    {
        let mut args = std::mem::take(args);
        if *closure {
            args.push(Value::Call(half, vec![Value::Var(*w)]));
        }
        *rhs.unspan_mut() = Value::Call(*g, args);
    }
    n.for_each_child_mut(&mut |c| by_name(c, looped, target, half));
}

/// The argument of the call `n` that [`name_inner_calls`] names.
fn over_a_place(n: &Value, vars: &Function, data: &Data) -> Option<usize> {
    let Value::Call(g, args) = n else {
        return None;
    };
    let constant = |a: &Value| matches!(a.unspan(), Value::Int(_) | Value::Boolean(_));
    let at = args.iter().position(|a| !constant(a))?;
    let own = |x: u16| !vars.is_argument(x) && !matches!(vars.tp(x).base(), Type::Function(..));
    (super::wrapped_builds::wrapped_params(data, *g).contains(&at)
        && made_over(&args[at], data).into_iter().any(own))
    .then_some(at)
}

fn name_in_lists(n: &mut Value, looped: bool, vars: &mut Function, data: &Data) {
    let n = n.unspan_mut();
    let looped = looped || matches!(n, Value::Loop(_));
    if looped && let Value::Block(b) | Value::Loop(b) = n {
        let mut i = 0;
        while i < b.operators.len() {
            if let Value::Set(_, rhs) = b.operators[i].unspan_mut()
                && let Some(at) = over_a_place(rhs.unspan(), vars, data)
                && let Value::Call(_, args) = rhs.unspan_mut()
                && let Value::Call(inner, _) = args[at].unspan()
            {
                let tp = data.def(*inner).returned().without_deps();
                let t = vars.add_temp_var(&format!("{HANDED_BACK}{}", vars.count()), &tp);
                let call = std::mem::replace(&mut args[at], Value::Var(t));
                b.operators.insert(i, v_set(t, call));
                i += 1;
            }
            i += 1;
        }
    }
    n.for_each_child_mut(&mut |c| name_in_lists(c, looped, vars, data));
}

/// The names of `code` that end up as the chain above needs them.
pub(super) fn name_each(code: &mut Value, vars: &mut Function, data: &Data) {
    if off() {
        return;
    }
    first_names(code, vars, data);
    let wraps = |g: u32, _: &[Value]| super::wrapped_builds::wrapped_params(data, g);
    for b in chained(code, vars, data) {
        super::value_names::one_name_per_wrapped(code, b, vars, &wraps);
    }
    declare_beside(code, vars, data);
}

/// The locals in a loop that hold a closure a call made over another local, and are handed to
/// such a call themselves.
fn chained(code: &Value, vars: &Function, data: &Data) -> Vec<u16> {
    let pairs = over(data, code);
    let handed: HashSet<u16> = pairs.iter().map(|(_, x)| *x).collect();
    let mut out: Vec<u16> = pairs
        .into_iter()
        .filter(|(b, x)| {
            x != b && handed.contains(b) && !vars.is_argument(*x) && !vars.is_argument(*b)
        })
        .map(|(b, _)| b)
        .collect();
    out.dedup();
    out
}

/// Read a second name of a closure (`c = f; a = wrap(c)`) as the first: both are bound once, so
/// they are one closure wherever `c` is read, and the end of `f` asks the names made over `f`.
fn first_names(code: &mut Value, vars: &Function, data: &Data) {
    let mut binds: HashMap<u16, (usize, Option<u16>)> = HashMap::default();
    let mut handed: HashSet<u16> = HashSet::default();
    code.walk(&mut |n| {
        if let Value::Set(t, rhs) = n
            && !matches!(rhs.unspan(), Value::Null)
        {
            let of = match rhs.unspan() {
                Value::Var(y) if y != t => Some(*y),
                _ => None,
            };
            let e = binds.entry(*t).or_insert((0, None));
            *e = (e.0 + 1, of);
        }
        handed.extend(made_over(n, data));
    });
    let first = |c: u16| {
        let mut at = c;
        while let Some((1, Some(y))) = binds.get(&at)
            && !vars.is_argument(*y)
            && matches!(vars.tp(*y).base(), Type::Function(..))
            && binds.get(y).is_some_and(|b| b.0 == 1)
        {
            at = *y;
        }
        at
    };
    let of: HashMap<u16, u16> = handed
        .into_iter()
        .filter(|c| !vars.is_argument(*c) && matches!(vars.tp(*c).base(), Type::Function(..)))
        .map(|c| (c, first(c)))
        .filter(|(c, f)| c != f)
        .collect();
    if !of.is_empty() {
        read_first(code, false, &of, data);
    }
}

fn read_first(n: &mut Value, looped: bool, of: &HashMap<u16, u16>, data: &Data) {
    let n = n.unspan_mut();
    let looped = looped || matches!(n, Value::Loop(_));
    if looped && let Value::Call(g, args) = n {
        for p in super::wrapped_builds::wrapped_params(data, *g) {
            if let Some(Value::Var(c)) = args.get_mut(p).map(Value::unspan_mut)
                && let Some(f) = of.get(c)
            {
                *c = *f;
            }
        }
    }
    n.for_each_child_mut(&mut |c| read_first(c, looped, of, data));
}

/// Declare each such name beside the value its closure was made over, where a block of that
/// value's loop pass holds the name.
fn declare_beside(code: &mut Value, vars: &mut Function, data: &Data) {
    let mut made = Vec::new();
    let mut over: HashSet<u16> = HashSet::default();
    code.walk(&mut |n| {
        if let Value::Set(b, rhs) = n {
            for x in made_over(rhs, data) {
                over.insert(x);
                if x != *b && !vars.is_argument(*b) && !vars.is_argument(x) {
                    made.push((*b, x));
                }
            }
        }
    });
    made.retain(|(b, _)| over.contains(b));
    made.sort_unstable();
    made.dedup();
    if made
        .iter()
        .any(|(b, _)| vars.name(*b).starts_with(HANDED_BACK))
    {
        splice(code, false, vars);
    }
    // The name of a longer chain follows the one it was made over: outermost value first.
    let mut again = true;
    while again {
        again = false;
        for (b, x) in made.clone() {
            let mut apart = Vec::new();
            again |= beside(code, false, b, x, vars, &mut apart);
            for own in apart {
                let more: Vec<(u16, u16)> = made
                    .iter()
                    .flat_map(|&(c, y)| [(own, y), (c, own)].into_iter().zip([c == b, y == b]))
                    .filter(|(_, of_b)| *of_b)
                    .map(|(pair, _)| pair)
                    .collect();
                made.extend(more);
            }
        }
    }
}

/// Put the statements that name such a call and use it in the list of the loop pass they stand in:
/// as a group of their own they give the name no place in the pass.
fn splice(n: &mut Value, looped: bool, vars: &Function) {
    let n = n.unspan_mut();
    let looped = looped || matches!(n, Value::Loop(_));
    if looped && let Value::Block(b) | Value::Loop(b) = n {
        let names_one = |op: &Value| matches!(op.unspan(), Value::Set(t, _) if vars.name(*t).starts_with(HANDED_BACK));
        let mut at = 0;
        while at < b.operators.len() {
            if let Value::Insert(ops) = b.operators[at].unspan_mut()
                && ops.iter().any(names_one)
            {
                let ops = std::mem::take(ops);
                b.operators.splice(at..=at, ops);
            } else {
                at += 1;
            }
        }
    }
    n.for_each_child_mut(&mut |c| splice(c, looped, vars));
}

fn names(n: &Value, v: u16) -> bool {
    n.any_node(&mut |m| match m {
        Value::Set(t, _) | Value::Var(t) | Value::CallRef(t, _) | Value::FnRefDnr(t) => *t == v,
        _ => false,
    })
}

/// In the list of a loop pass that binds `x`: is `b` first bound in a block of a later statement?
/// Then it is declared ahead of that statement.  A block after it that binds `b` has a local of
/// that name, and gets one here too.
fn beside(
    n: &mut Value,
    looped: bool,
    b: u16,
    x: u16,
    vars: &mut Function,
    apart: &mut Vec<u16>,
) -> bool {
    let n = n.unspan_mut();
    let looped = looped || matches!(n, Value::Loop(_));
    if looped && let Value::Block(list) | Value::Loop(list) = n {
        let ops = &mut list.operators;
        let bound = ops
            .iter()
            .position(|op| matches!(op.unspan(), Value::Set(t, _) if *t == x));
        if let Some(from) = bound {
            if ops[..=from].iter().any(|op| names(op, b)) {
                return false;
            }
            let at = (from + 1..ops.len()).find(|i| names(&ops[*i], b));
            let Some(at) = at else {
                return false;
            };
            if matches!(ops[at].unspan(), Value::Set(t, _) if *t == b) || !in_a_block(&ops[at], b) {
                return false;
            }
            if ops[at + 1..]
                .iter()
                .any(|later| names(later, b) && !in_a_block(later, b))
            {
                return false;
            }
            for later in &mut ops[at + 1..] {
                if names(later, b) {
                    let tp = vars.tp(b).clone();
                    let own = vars.add_temp_var(&format!("__fbeside_{}", vars.count()), &tp);
                    rename(later, b, own);
                    apart.push(own);
                }
            }
            ops.insert(at, v_set(b, Value::Null));
            return true;
        }
    }
    let mut done = false;
    n.for_each_child_mut(&mut |c| done |= !done && beside(c, looped, b, x, vars, apart));
    done
}

/// Is `b` a name of a block in `n`, with no loop around that block: set first by the statement
/// that begins its use?
fn in_a_block(n: &Value, b: u16) -> bool {
    match n.unspan() {
        Value::Loop(_) => false,
        Value::Block(l) => match l.operators.iter().find(|op| names(op, b)) {
            Some(op) => match op.unspan() {
                Value::Set(t, rhs) if *t == b => !names(rhs, b),
                _ => in_a_block(op, b),
            },
            None => false,
        },
        other => {
            let (mut held, mut all) = (false, true);
            other.for_each_child(&mut |c| {
                if names(c, b) {
                    held = true;
                    all &= in_a_block(c, b);
                }
            });
            held && all
        }
    }
}

fn rename(n: &mut Value, from: u16, to: u16) {
    let n = n.unspan_mut();
    if let Value::Set(x, _) | Value::Var(x) | Value::CallRef(x, _) | Value::FnRefDnr(x) = n
        && *x == from
    {
        *x = to;
    }
    n.for_each_child_mut(&mut |c| rename(c, from, to));
}

/// A chain a loop stands in: `keeper`, from outside the pass of `value`, takes on `line` a closure
/// made over `name`'s, which an inner loop makes over `value`'s.  `name` is none where the text
/// writes one call inside the other.
pub(super) struct Crossed {
    pub(super) keeper: u16,
    pub(super) name: Option<u16>,
    pub(super) value: u16,
    pub(super) line: u32,
}

/// The locals the closure `value` answers was made over through a call written inside it.
fn made_over_inside(value: &Value, data: &Data) -> Vec<u16> {
    let Value::Call(g, args) = value.unspan() else {
        return Vec::new();
    };
    super::wrapped_builds::wrapped_params(data, *g)
        .into_iter()
        .filter_map(|p| args.get(p))
        .flat_map(|a| {
            let mut xs = made_over(a, data);
            xs.extend(made_over_inside(a, data));
            xs
        })
        .collect()
}

/// The chains of `body` that no name shows whole at the end of the value they begin with.
pub(super) fn crossed(body: &Body, vars: &Function, data: &Data) -> Vec<Crossed> {
    let mut out: Vec<Crossed> = Vec::new();
    for (b, rhs, at) in body.sets() {
        let direct = made_over(rhs, data).into_iter().map(|x| (x, false));
        let inside = made_over_inside(rhs, data).into_iter().map(|x| (x, true));
        for (x, nested) in direct.chain(inside) {
            let Some(home) = body.first_bind(x, vars).filter(|h| !h.loops.is_empty()) else {
                continue;
            };
            if vars.is_argument(x) || !crosses(at, home) {
                continue;
            }
            let found = if nested && outside(body, *b, home, vars) {
                Some((*b, at.line, None))
            } else {
                kept(body, *b, home, vars, data).map(|(k, line)| (k, line, Some(*b)))
            };
            if let Some((keeper, line, name)) = found
                && !out.iter().any(|c| c.line == line && c.keeper == keeper)
            {
                out.push(Crossed {
                    keeper,
                    name,
                    value: x,
                    line,
                });
            }
        }
    }
    out
}

/// `@C218` — a name of a chain that a block or an inner loop gives another closure after `keeper`,
/// from outside the loop, took one made over it: which of the two it names at the end of the pass
/// is a fact of the run.
pub(super) struct Rebound {
    pub(super) keeper: u16,
    pub(super) name: u16,
    pub(super) line: u32,
}

/// The names of `body`, the walk of `code`, that such a bind leaves open.
pub(super) fn rebound(code: &Value, body: &Body, vars: &Function, data: &Data) -> Vec<Rebound> {
    let mut out: Vec<Rebound> = Vec::new();
    for (b, rhs, _) in body.sets() {
        for x in made_over(rhs, data) {
            let Some(home) = body.first_bind(x, vars).filter(|h| !h.loops.is_empty()) else {
                continue;
            };
            if x == *b || vars.is_argument(x) || out.iter().any(|r| r.name == *b) {
                continue;
            }
            let Some((keeper, _)) = kept(body, *b, home, vars, data) else {
                continue;
            };
            let taken = body.sets().iter().position(|(_, rhs, _)| {
                made_over(rhs, data).contains(b) || made_over_inside(rhs, data).contains(b)
            });
            let nested = binds_in_a_block(code, *b);
            let binds = body.sets().iter().enumerate().filter(|(_, s)| s.0 == *b);
            let later = binds
                .zip(nested)
                .find(|((i, _), nested)| *nested && taken.is_some_and(|t| *i > t));
            if let Some(((_, (_, _, at)), _)) = later {
                out.push(Rebound {
                    keeper,
                    name: *b,
                    line: at.line,
                });
            }
        }
    }
    out
}

/// For each bind of `b` in `n`, in the order of the text: does it stand in a block of a statement
/// behind one that binds `b`, in the same list?
fn binds_in_a_block(n: &Value, b: u16) -> Vec<bool> {
    fn walk(n: &Value, b: u16, open: bool, out: &mut Vec<bool>) {
        let n = n.unspan();
        if let Value::Set(t, _) = n
            && *t == b
        {
            out.push(open);
        }
        if let Value::Block(l) | Value::Loop(l) = n {
            let mut bound = false;
            for op in &l.operators {
                let direct = matches!(op.unspan(), Value::Set(t, _) if *t == b);
                walk(op, b, open || bound && !direct, out);
                bound |= direct;
            }
        } else {
            n.for_each_child(&mut |c| walk(c, b, open, out));
        }
    }
    let mut out = Vec::new();
    walk(n, b, false, &mut out);
    out
}

/// Does a loop stand between the pass `home` and `at`?
fn crosses(at: &At, home: &At) -> bool {
    at.loops.len() > home.loops.len() && at.loops.starts_with(&home.loops)
}

/// Is `t` from outside the pass `home`?
fn outside(body: &Body, t: u16, home: &At, vars: &Function) -> bool {
    vars.is_argument(t)
        || body
            .first_bind(t, vars)
            .is_some_and(|f| !f.loops.starts_with(&home.loops))
}

/// The name from outside the pass `home` that takes a closure made over the one in `b`, directly
/// or by another of them, and the line.
fn kept(body: &Body, b: u16, home: &At, vars: &Function, data: &Data) -> Option<(u16, u32)> {
    let mut chain = vec![b];
    let mut next = 0;
    while let Some(&from) = chain.get(next) {
        next += 1;
        for (t, rhs, at) in body.sets() {
            let over =
                made_over(rhs, data).contains(&from) || made_over_inside(rhs, data).contains(&from);
            let copy = from != b && matches!(rhs.unspan(), Value::Var(y) if *y == from);
            if !at.loops.starts_with(&home.loops) || !(over || copy) {
                continue;
            }
            if outside(body, *t, home, vars) {
                return Some((*t, at.line));
            }
            if !chain.contains(t) {
                chain.push(*t);
            }
        }
    }
    None
}
