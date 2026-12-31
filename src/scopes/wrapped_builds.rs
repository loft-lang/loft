// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapOwn` — a closure written in a loop that a call makes another closure over.
//!
//! `f = fn() { i + 4 }; a = wrap(f)`, where `wrap` answers a closure that calls its parameter and
//! `a` is from outside the loop.  The answer of a call (`f = made(i)`) is its name's, and the end
//! of that name hands it to the closure in `a` (`capture_takeover`).  A closure written in place
//! has a record local as well, whose end frees it and asks nobody.  So such a closure is made its
//! name's from the build on, and one written in the call itself gets a name for it.
//! `LOFT_NO_WRAPPED_BUILD_MOVE=1` does neither.

use super::closure_keep::{builds_given, given_beside};
use crate::data::{Data, Type, Value, v_set};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

fn off() -> bool {
    crate::env_once!(crate::keys::env_set("LOFT_NO_WRAPPED_BUILD_MOVE"))
}

/// The parameters of `g` that the closure it answers captures.
pub(super) fn wrapped_params(data: &Data, g: u32) -> Vec<usize> {
    if matches!(data.def(g).returned().base(), Type::Function(..)) {
        crate::capture_takeover::captured_params(data, g)
    } else {
        Vec::new()
    }
}

/// The closure parameters `g` takes over: a moved variant's.
fn taken_params(data: &Data, g: u32) -> Vec<usize> {
    let moved = data.def(g).moved_params();
    data.def(g)
        .attributes()
        .iter()
        .enumerate()
        .take(64)
        .filter(|(p, a)| moved & (1 << p) != 0 && matches!(a.typedef.base(), Type::Function(..)))
        .map(|(p, _)| p)
        .collect()
}

/// `@FR-L-CapOwn` — give a closure written inside a call a name in the statement before it, as the
/// text could have (`g = fn() { f() }; wrap(g)`), where only a name can hand it over: the call is
/// what the function answers (`fn plus(f) { wrap(fn() { f() }) }`), or a loop binds a closure that
/// holds it more than one deep.  Runs ahead of the choice of a moved variant.
/// `LOFT_NO_NAMED_BUILT_ARGUMENT=1` leaves it unnamed.
pub(crate) fn name_built_arguments(data: &mut Data, d_nr: u32) {
    fn built(n: &Value, data: &Data, vars: &Function, nested: bool, out: &mut HashSet<usize>) {
        // A call through a value takes over the closure it is handed (`variants::by_value`).
        if let Some(Value::CallRef(w, args)) = crate::variants::by_value::called(n) {
            if crate::variants::by_value::taken_through(vars, *w) == 0 {
                return;
            }
            for a in args {
                match a.unspan() {
                    Value::Block(b) if b.name == "fn_ref_with_closure" => {
                        out.insert(std::ptr::from_ref(&**b) as usize);
                    }
                    inner => built(inner, data, vars, nested, out),
                }
            }
            return;
        }
        let Value::Call(g, args) = n.unspan() else {
            return;
        };
        let wrapped = wrapped_params(data, *g);
        for (p, a) in args.iter().enumerate() {
            match a.unspan() {
                Value::Block(b) if b.name == "fn_ref_with_closure" => {
                    if nested && wrapped.contains(&p) || crate::closure_depth::buried(data, *g, p) {
                        out.insert(std::ptr::from_ref(&**b) as usize);
                    }
                }
                inner => built(inner, data, vars, nested, out),
            }
        }
    }
    fn bound(n: &Value, looped: bool, data: &Data, vars: &Function, out: &mut HashSet<usize>) {
        let n = n.unspan();
        let looped = looped || matches!(n, Value::Loop(_));
        if looped && let Value::Set(_, rhs) = n {
            built(rhs, data, vars, false, out);
        }
        n.for_each_child(&mut |c| bound(c, looped, data, vars, out));
    }
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    if crate::env_once!(crate::keys::env_set("LOFT_NO_NAMED_BUILT_ARGUMENT"))
        || !matches!(def.def_type, crate::data::DefType::Function)
        || !def_body
            .code
            .any_node(&mut |n| matches!(n, Value::Block(b) if b.name == "fn_ref_with_closure"))
    {
        return;
    }
    let mut leaves: HashSet<usize> = HashSet::default();
    if matches!(def.returned().base(), Type::Function(..)) {
        super::any_exit(&def_body.code, &mut |e| {
            built(e, data, &def_body.variables, true, &mut leaves);
            false
        });
    }
    bound(
        &def_body.code,
        false,
        data,
        &def_body.variables,
        &mut leaves,
    );
    if !leaves.is_empty() {
        let def_body = &mut data.bodies[d_nr as usize];
        lists(&mut def_body.code, true, &leaves, &mut def_body.variables);
    }
}

/// Can the closure local `f` holds leave this frame with the name: every closure it is given is a
/// call's, or built here in a record that can leave its local?
pub(crate) fn leaves_with(data: &Data, function: &Function, code: &Value, f: u16) -> bool {
    builds_given(f, data, function, code, true).is_some()
}

/// Bind each closure written as an argument of such a call to a local of its own, in the statement
/// before it.  Only where everything the call reads ahead of it is a local or a constant, which
/// the build cannot change, and the record can leave its local ([`given_beside`]): the name is there
/// to take it.  Any other call keeps the closure where it is.
pub(super) fn name_each(code: &mut Value, vars: &mut Function, data: &Data) {
    if off() {
        return;
    }
    let mut leaves: HashSet<usize> = HashSet::default();
    leaving(code, None, code, vars, data, &mut leaves);
    if !leaves.is_empty() {
        lists(code, false, &leaves, vars);
    }
}

/// The closures written in such a call whose record can leave its local, by the build's address.
/// `pass` is the innermost loop around `n`: what it does not make is not the record's to take.
fn leaving(
    n: &Value,
    pass: Option<&Value>,
    code: &Value,
    vars: &Function,
    data: &Data,
    out: &mut HashSet<usize>,
) {
    let n = n.unspan();
    let pass = if matches!(n, Value::Loop(_)) {
        Some(n)
    } else {
        pass
    };
    if let Value::Call(g, args) = n {
        for p in wrapped_params(data, *g) {
            let made_here = |x: u16| {
                pass.is_some_and(|l| l.any_node(&mut |m| matches!(m, Value::Set(t, _) if *t == x)))
            };
            let borrowed = |x: u16| vars.is_argument(x) || pass.is_some() && !made_here(x);
            if let Some(Value::Block(b)) = args.get(p).map(Value::unspan)
                && given_beside(args[p].unspan(), data, vars, code, &borrowed, false).is_some()
            {
                out.insert(std::ptr::from_ref(&**b) as usize);
            }
        }
    }
    n.for_each_child(&mut |c| leaving(c, pass, code, vars, data, out));
}

fn lists(n: &mut Value, looped: bool, leaves: &HashSet<usize>, vars: &mut Function) {
    let n = n.unspan_mut();
    let looped = looped || matches!(n, Value::Loop(_));
    if looped && let Value::Block(b) | Value::Loop(b) = n {
        let mut at = 0;
        while at < b.operators.len() {
            let mut named = Vec::new();
            let stmt = b.operators[at].unspan_mut();
            let value = match stmt {
                Value::Set(_, rhs) | Value::Return(rhs) => rhs.unspan_mut(),
                other => other,
            };
            name_args(value, &mut named, leaves, vars);
            let count = named.len();
            b.operators.splice(at..at, named);
            at += count + 1;
        }
    }
    n.for_each_child_mut(&mut |c| lists(c, looped, leaves, vars));
}

/// Name the closures written as arguments of the call `n`, the innermost first; the binds go to
/// `out` in the order they run.
fn name_args(n: &mut Value, out: &mut Vec<Value>, leaves: &HashSet<usize>, vars: &mut Function) {
    let (Value::Call(_, args) | Value::CallRef(_, args)) = n else {
        return;
    };
    for arg in args.iter_mut() {
        match arg.unspan_mut() {
            Value::Var(_) | Value::Int(_) | Value::Boolean(_) | Value::Null => {}
            Value::Block(b) if leaves.contains(&(std::ptr::from_ref(&**b) as usize)) => {
                let name = format!("__fwrap_{}", vars.count());
                let t = vars.add_temp_var(&name, &b.result.without_deps());
                let build = std::mem::replace(arg, Value::Var(t));
                out.push(v_set(t, build));
            }
            inner => {
                name_args(inner, out, leaves, vars);
                return;
            }
        }
    }
}

/// The records of the closures that move to their name, each with the backings it takes along.
/// Only where the record can leave its local ([`builds_given`]).
pub(super) fn moved(data: &Data, function: &Function, code: &Value) -> HashMap<u16, Vec<u16>> {
    let mut out = HashMap::default();
    if off() {
        return out;
    }
    // In a loop a call that holds the closure takes it; anywhere, one that owns its parameter.
    fn given(
        n: &Value,
        looped: bool,
        data: &Data,
        function: &Function,
        names: &mut Vec<(u16, bool)>,
    ) {
        let n = n.unspan();
        let looped = looped || matches!(n, Value::Loop(_));
        if let Value::Call(g, args) = n {
            let mut params: Vec<(usize, bool)> = taken_params(data, *g)
                .into_iter()
                .map(|p| (p, true))
                .collect();
            if looped {
                params.extend(wrapped_params(data, *g).into_iter().map(|p| (p, false)));
            }
            for (p, taken) in params {
                if let Some(Value::Var(f)) = args.get(p).map(Value::unspan)
                    && !function.is_argument(*f)
                    && !names.iter().any(|(n, _)| n == f)
                {
                    names.push((*f, taken));
                }
            }
        }
        if let Value::CallRef(_, args) = n {
            for f in args
                .iter()
                .filter_map(crate::variants::by_value::handed_local)
            {
                if !function.is_argument(f) && !names.iter().any(|(n, _)| *n == f) {
                    names.push((f, true));
                }
            }
        }
        n.for_each_child(&mut |c| given(c, looped, data, function, names));
    }
    let mut names: Vec<(u16, bool)> = Vec::new();
    given(code, false, data, function, &mut names);
    for (f, taken) in names {
        out.extend(builds_given(f, data, function, code, taken).unwrap_or_default());
    }
    out
}
