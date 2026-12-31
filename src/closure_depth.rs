// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapOwn` — how many closures deep an answer holds a parameter.
//!
//! `fn wrap(f) { fn() { f() } }` answers a closure made over `f`: one deep, and a caller's name for
//! the answer reaches `f`'s closure through it (`capture_takeover::captured_params`).
//! `fn nest(f) { wrap(wrap(f)) }` answers one made over that one, and nothing the caller names
//! reaches `f`'s.

use crate::data::{Data, Type, Value};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};

/// Does the closure `f` answers hold the one of its parameter `param` two or more closures deep, on
/// some path?
pub(crate) fn buried(data: &Data, f: u32, param: usize) -> bool {
    depth_of(data, f, param, &mut Vec::new()) > 1
}

/// Does every exit of `f` answer a closure that holds the one of its parameter `param`?  A function
/// met again on the way (`asked`) is not known to.
pub(crate) fn kept_by_each_exit(data: &Data, f: u32, param: usize, asked: &mut Vec<u32>) -> bool {
    let Some(v) = local_of(data, f, param) else {
        return false;
    };
    if asked.contains(&f) {
        return false;
    }
    asked.push(f);
    let def = data.def(f);
    let def_body = data.body(f);
    // A name counts where each value it is given holds the parameter.  One that does not may be
    // read ahead of the bind that says so, in a loop: the walk starts again without it.
    let mut lost: HashSet<u16> = HashSet::default();
    let mut held;
    loop {
        held = HashSet::default();
        held.insert(v);
        let before = lost.len();
        def_body.code.walk(&mut |n| {
            if let Value::Set(x, value) = n
                && !matches!(value.unspan(), Value::Null)
                && !lost.contains(x)
            {
                if holds(data, value, &held, asked) {
                    held.insert(*x);
                } else {
                    lost.insert(*x);
                }
            }
            if let Some((record, x)) = captured_by(data, n)
                && held.contains(&x)
            {
                held.insert(record);
            }
        });
        if lost.len() == before {
            break;
        }
    }
    let mut each = !lost.contains(&v) && holds(data, &def_body.code, &held, asked);
    def_body.code.walk(&mut |n| {
        if let Value::Return(e) = n {
            each = each && holds(data, e, &held, asked);
        }
    });
    asked.pop();
    each
}

/// The closure record `n` writes a captured closure into, and the name of that closure.
fn captured_by(data: &Data, n: &Value) -> Option<(u16, u16)> {
    let Value::Call(put, args) = n else {
        return None;
    };
    let [record, _, value, ..] = args.as_slice() else {
        return None;
    };
    let (Value::Var(record), Value::Call(read, of)) = (record.unspan(), value.unspan()) else {
        return None;
    };
    let Some(Value::Var(x)) = of.first().map(Value::unspan) else {
        return None;
    };
    (data.def(*put).name() == "OpSetDbRef" && data.def(*read).name() == "OpFnRefClosure")
        .then_some((*record, *x))
}

/// Does the value `n` hold the parameter whichever way it runs, `held` the locals that do?
fn holds(data: &Data, n: &Value, held: &HashSet<u16>, asked: &mut Vec<u32>) -> bool {
    match n.unspan() {
        Value::Var(x) => held.contains(x),
        // A closure built here: its record's fills say what it holds (`captured_by`).
        Value::FnRef(_, record, _) => held.contains(record),
        Value::If(_, t, e) => holds(data, t, held, asked) && holds(data, e, held, asked),
        Value::Block(b) if b.name == "fn_ref_with_closure" => b
            .operators
            .iter()
            .any(|op| op.any_node(&mut |c| matches!(c, Value::Var(x) if held.contains(x)))),
        Value::Block(b) => b
            .operators
            .last()
            .is_some_and(|l| holds(data, l, held, asked)),
        Value::Insert(ops) => ops.last().is_some_and(|l| holds(data, l, held, asked)),
        Value::Return(v) => holds(data, v, held, asked),
        Value::Call(g, args) => args
            .iter()
            .enumerate()
            .any(|(i, a)| holds(data, a, held, asked) && kept_by_each_exit(data, *g, i, asked)),
        _ => false,
    }
}

/// The most closures between what `f` answers and its parameter: 0 where the answer is the
/// parameter itself or does not hold it.  Two stands for any more.  A function met again on the way
/// (`asked`) adds nothing its other calls do not.
fn depth_of(data: &Data, f: u32, param: usize, asked: &mut Vec<u32>) -> u8 {
    let def = data.def(f);
    let def_body = data.body(f);
    let is_closure = |t: &Type| matches!(t.base(), Type::Function(..));
    if asked.contains(&f) || !is_closure(def.returned()) {
        return 0;
    }
    let Some(v) = local_of(data, f, param) else {
        return 0;
    };
    asked.push(f);
    let mut held: HashMap<u16, u8> = HashMap::default();
    held.insert(v, 0);
    // A name may be bound below its first reader in a loop: the walk goes on while one deepened.
    let mut answer = 0;
    loop {
        let before = held.clone();
        def_body.code.walk(&mut |n| {
            if let Some((record, x)) = captured_by(data, n)
                && let Some(d) = held.get(&x).copied()
            {
                let at = held.entry(record).or_insert(0);
                *at = (d + 1).min(2).max(*at);
            }
            let (to, value) = match n {
                Value::Set(x, value) => (Some(*x), &**value),
                Value::Return(value) => (None, &**value),
                _ => return,
            };
            if let Some(d) = depth(data, value, &held, asked) {
                match to {
                    Some(x) => {
                        let at = held.entry(x).or_insert(d);
                        *at = d.max(*at);
                    }
                    None => answer = d.max(answer),
                }
            }
        });
        if held == before {
            break;
        }
    }
    answer = depth(data, &def_body.code, &held, asked).map_or(answer, |d| d.max(answer));
    asked.pop();
    answer
}

/// The local that is parameter `param` in the body of `f`.
fn local_of(data: &Data, f: u32, param: usize) -> Option<u16> {
    let def = data.def(f);
    let def_body = data.body(f);
    let name = &def.attributes().get(param)?.name;
    (0..def_body.variables.count())
        .find(|&v| def_body.variables.is_argument(v) && def_body.variables.name(v) == name)
}

/// May `f` answer its parameter `param` itself?
fn answers_param(data: &Data, f: u32, param: usize) -> bool {
    let of = crate::closure_copy::gives(data, f, &mut HashSet::default());
    local_of(data, f, param).is_some_and(|v| of.params.contains(&v))
}

/// How deep the value `n` holds the parameter, where it does; `held` says so of the locals.
fn depth(data: &Data, n: &Value, held: &HashMap<u16, u8>, asked: &mut Vec<u32>) -> Option<u8> {
    match n.unspan() {
        Value::Var(x) => held.get(x).copied(),
        // A closure built here: its record's fills say what it holds (`captured_by`).
        Value::FnRef(_, record, _) => held.get(record).copied(),
        Value::If(_, t, e) => depth(data, t, held, asked).max(depth(data, e, held, asked)),
        Value::Block(b) => b.operators.last().and_then(|l| depth(data, l, held, asked)),
        Value::Insert(ops) => ops.last().and_then(|l| depth(data, l, held, asked)),
        Value::Return(v) => depth(data, v, held, asked),
        Value::Call(g, args) => {
            let over = crate::capture_takeover::captured_params(data, *g);
            let mut deepest = None;
            for (i, a) in args.iter().enumerate() {
                let Some(d) = depth(data, a, held, asked) else {
                    continue;
                };
                let more = if over.contains(&i) {
                    depth_of(data, *g, i, asked).max(1)
                } else {
                    depth_of(data, *g, i, asked)
                };
                if more > 0 || answers_param(data, *g, i) {
                    deepest = deepest.max(Some((d + more).min(2)));
                }
            }
            deepest
        }
        // Through a function value nothing says how deep: as deep as can be told.
        Value::CallRef(_, args) => args
            .iter()
            .any(|a| depth(data, a, held, asked).is_some())
            .then_some(2),
        _ => None,
    }
}
