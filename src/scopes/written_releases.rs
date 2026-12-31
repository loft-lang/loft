// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapOwn` (loft#3443) — a closure a call replaces is released where the callee writes.
//!
//! `fn some(l: &fn() -> integer, j: integer, c: boolean) { if c { l = made(j); } }`: whether
//! `some(a, 7, c)` replaces what `a` holds is a fact of the run, so no release beside the call is
//! right.  The write inside is, where `a` alone names its closure: the caller then calls a twin of
//! `some` that lets go of the old closure at each write.  Both halves are read from the text by the
//! walk of [`super::displaced_closure`]: in the caller, that every path to the call leaves `a` the
//! one name of a closure a call answered, or of none; in the callee, that each write replaces such
//! a closure and gives another one.  Where either does not hold, the call stays as it is.
//!
//! A function that writes two such parameters gets a twin for the first and one of that for the
//! second.  `LOFT_NO_WRITTEN_RELEASE=1` keeps every call.

use super::displaced_closure::{Held, follow};
use crate::data::{Data, DefType, Type, Value};
use crate::fxhash::FxHashMap as HashMap;

/// Per function and `&` parameter: does each write there replace a closure the caller owns?
type Able = HashMap<(u32, usize), bool>;

/// Hand each closure a call replaces to a callee that releases it, in every function the scope pass
/// has not settled.
pub(crate) fn release_written(data: &mut Data) {
    if crate::env_once!(crate::keys::env_set("LOFT_NO_WRITTEN_RELEASE")) {
        return;
    }
    let mut able = Able::default();
    for d in 0..data.definitions() {
        if !matches!(data.def(d).def_type, DefType::Function) || data.body(d).variables.done {
            continue;
        }
        let calls = lending_calls(data, d);
        settle(data, d, &calls, &mut able);
        if calls.iter().any(|c| able.get(c) == Some(&true)) {
            release_in(data, d, &mut able);
        }
    }
}

/// The calls of `d` that have a closure as a `&` parameter: the function and the parameter's place.
fn lending_calls(data: &Data, d: u32) -> Vec<(u32, usize)> {
    let mut calls: Vec<(u32, usize)> = Vec::new();
    data.body(d).code.walk(&mut |n| {
        if let Value::Call(g, args) = n {
            for (at, a) in data.def(*g).attributes().iter().enumerate() {
                if at < args.len() && links_a_closure(&a.typedef) && !calls.contains(&(*g, at)) {
                    calls.push((*g, at));
                }
            }
        }
    });
    calls
}

fn links_a_closure(t: &Type) -> bool {
    !t.is_optional()
        && matches!(t.base(), Type::RefVar(inner)
            if !inner.is_optional() && matches!(inner.base(), Type::Function(..)))
}

/// Ask it of `calls` and of what those lend their parameter to.  Each is taken to hold until its body
/// says no, so a function that lends the parameter to itself is asked for the rest of its body.
fn settle(data: &Data, caller: u32, calls: &[(u32, usize)], able: &mut Able) {
    let mut asked: Vec<(u32, u32, usize)> = calls.iter().map(|&(g, at)| (caller, g, at)).collect();
    let mut new: Vec<(u32, usize)> = Vec::new();
    while let Some((from, g, at)) = asked.pop() {
        if able.contains_key(&(g, at)) {
            continue;
        }
        let copied = at < 64 && crate::variants::copied_callee(data, from, g, &["wa", "rl"]);
        able.insert((g, at), copied);
        if copied {
            new.push((g, at));
            asked.extend(lending_calls(data, g).into_iter().map(|(h, i)| (g, h, i)));
        }
    }
    loop {
        let no: Vec<(u32, usize)> = new
            .iter()
            .copied()
            .filter(|c| able[c] && !replaces(data, c.0, c.1, able))
            .collect();
        if no.is_empty() {
            return;
        }
        for c in no {
            able.insert(c, false);
        }
    }
}

/// Does `g` give its parameter `at` closures of the caller's alone, and lose none it held?
fn replaces(data: &Data, g: u32, at: usize, able: &Able) -> bool {
    let v = parameter(data, g, at);
    if v == u16::MAX {
        return false;
    }
    let mut code = data.body(g).code.clone();
    let writes = code.any_node(&mut |n| matches!(n, Value::Set(x, _) if *x == v));
    let asked = |h: u32, i: usize| able.get(&(h, i)) == Some(&true);
    let seen = follow(data, &mut code, g, (v, Held::Sole, true), &asked);
    seen.sole && (writes || !seen.found.is_empty())
}

/// The variable of attribute `at` of `g`.
fn parameter(data: &Data, g: u32, at: usize) -> u16 {
    let def = data.def(g);
    let def_body = data.body(g);
    def_body.variables.var(def.attributes()[at].var_name())
}

/// Call the releasing twins in `d`, for each of its fn locals in turn.
fn release_in(data: &mut Data, d: u32, able: &mut Able) {
    let vars = data.body(d).variables();
    let locals: Vec<u16> = (0..vars.count())
        .filter(|&v| {
            !vars.is_argument(v)
                && !vars.is_compiler_generated(v)
                && !vars.tp(v).is_optional()
                && matches!(vars.tp(v).base(), Type::Function(..))
        })
        .collect();
    for v in locals {
        let mut code = std::mem::replace(&mut data.bodies[d as usize].code, Value::Null);
        let found = {
            let asked = |g: u32, at: usize| able.get(&(g, at)) == Some(&true);
            follow(data, &mut code, d, (v, Held::Unknown, false), &asked).found
        };
        call_twins(data, &mut code, &found, able);
        data.bodies[d as usize].code = code;
    }
}

/// Each call of `code` at an address of `found` calls the twin instead.
fn call_twins(data: &mut Data, code: &mut Value, found: &[(usize, u32, usize)], able: &mut Able) {
    if found.is_empty() {
        return;
    }
    let to: Vec<(usize, u32)> = found
        .iter()
        .map(|(here, g, at)| (*here, releasing_twin(data, *g, *at, able)))
        .collect();
    code.map_nodes(&mut |n| {
        let here = std::ptr::from_ref(n) as usize;
        if let Value::Call(g, _) = n
            && let Some((_, t)) = to.iter().find(|(at, _)| *at == here)
        {
            *g = *t;
        }
    });
}

/// The twin of `g` that releases what its parameter `at` held at each write to it, beside those `g`
/// releases already: a copy, in which `displaced_closure` places the releases after the scan.
fn releasing_twin(data: &mut Data, g: u32, at: usize, able: &mut Able) -> u32 {
    let mask = data.def(g).released_params() | (1u64 << at);
    let of = data.def(g).name.split("@rl").next().unwrap_or_default();
    let name = format!("{of}@rl{mask}");
    // An earlier file of the program may have made it.
    let made = |t: &u32| data.def(*t).name == name && data.def(*t).source == data.def(g).source;
    if let Some(t) = (0..data.definitions()).find(made) {
        return t;
    }
    let t = data.add_ir_twin(
        g,
        crate::twins::Assumption::Variant("written release"),
        &name,
        "a closure a write to a `&` parameter replaces is released there (loft#3443)",
    );
    // What holds of the other parameters of `g` holds of the twin's.
    let more: Vec<_> = able
        .iter()
        .filter(|((f, _), _)| *f == g)
        .map(|((_, i), yes)| ((t, *i), *yes))
        .collect();
    able.extend(more);
    let v = parameter(data, t, at);
    let mut code = std::mem::replace(&mut data.bodies[t as usize].code, Value::Null);
    let found = {
        let asked = |h: u32, i: usize| able.get(&(h, i)) == Some(&true);
        follow(data, &mut code, t, (v, Held::Sole, true), &asked).found
    };
    call_twins(data, &mut code, &found, able);
    data.bodies[t as usize].code = code;
    t
}
