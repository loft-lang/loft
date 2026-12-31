// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@FR-E-Assert` (@C202) — a shipped build (`--ship`) carries no assertion, so a coding standard may
//! require assertions without making the code that ships slower.  Run once over every body
//! when parsing ends, before the scope pass lifts any call out of a condition:
//!
//! - an `assert` (a plain call of `n_assert`, a field's check, or the `"assert"` block whose
//!   message is built only when it fails) whose condition has no EFFECT is removed whole,
//!   condition and message;
//! - one whose condition has an effect keeps the condition's evaluation and loses only the
//!   halt, so the two builds answer alike: a shipped build answers as the program with its
//!   pure assertions deleted;
//! - an assertion HELPER — a function that answers nothing, holds an assertion, and has no
//!   effect once its assertions are gone (`assert_eq`, a user's `check_invariants`) — loses
//!   every call whose arguments have no effect.  A helper made of helpers is found the same
//!   way, so the strip repeats until no helper is added.
//!
//! Safe because an assertion's facts (`@FR-N-Guard`) change what the compiler accepts and
//! warns, never which check it emits: the read behind a proving assertion is the same checked
//! operation as without it.  The facts are read while parsing, before this runs.
//!
//! An EFFECT is what a shipped build would lose by not evaluating a condition: a call of a
//! function whose gate updates or appends (`@FR-Cap-Safe`: every standard-library function that
//! reaches the host carries one), a C binding or an ungated native of another library (both
//! unknown), a write into a store the condition did not make, a call through a function value
//! (its target is unknown), a `yield`, and a call of a loft function whose body has one.  An
//! assertion is none: it is gone from every body.  Every unknown answers "effect", which
//! keeps a condition: that costs a shipped build speed, never an answer.

use super::Parser;
use crate::data::{Data, Type, Value};
use crate::fxhash::FxHashSet as HashSet;

impl Parser {
    /// Strip the assertions of a shipped build; nothing in any other build.  Once, when the
    /// program's parse ends: a helper is found by the assertions its body holds, so the
    /// standard library's bodies must still hold theirs.
    pub(super) fn strip_ship_assertions(&mut self, default: bool) {
        if default || self.first_pass || !crate::ship_tier::shipped_units() {
            return;
        }
        strip(&mut self.data);
    }
}

/// Remove the assertions of every body (module doc).
pub(crate) fn strip(data: &mut Data) {
    // `@FR-E-Assert` — an `assert`, and a loop marker's check (@C203), which is one by
    // another name.
    let assert_nr = [data.def_nr("n_assert"), data.def_nr("n___loop_check")];
    if assert_nr[0] == u32::MAX {
        return;
    }
    let fns: Vec<u32> = (0..data.definitions())
        .filter(|&d| !matches!(data.body(d).code, Value::Null))
        .collect();
    let mut helpers: HashSet<u32> = HashSet::default();
    loop {
        let effectful = effectful_functions(data, &fns);
        let asserting: HashSet<u32> = fns
            .iter()
            .copied()
            .filter(|&f| holds_assertion(data, &data.body(f).code, assert_nr, &helpers))
            .collect();
        for &f in &fns {
            let mut code = std::mem::replace(&mut data.bodies[f as usize].code, Value::Null);
            strip_body(data, f, &mut code, assert_nr, &helpers, &effectful);
            drop_unused_work_buffers(data, f, &mut code);
            data.bodies[f as usize].code = code;
        }
        let found: Vec<u32> = asserting
            .into_iter()
            .filter(|&f| {
                !helpers.contains(&f)
                    && matches!(data.def(f).returned.base(), Type::Void)
                    && !effectful.contains(&f)
            })
            .collect();
        if found.is_empty() {
            return;
        }
        helpers.extend(found);
    }
}

/// Is `d` a helper found so far, or an instance of a generic one?  An instance's body is
/// filled after parsing from its template's, stripped by then, so it is the helper its
/// template is; its key names the template (`@FR-G-Key`, read by `Data::split_key`).
fn is_helper(data: &Data, d: u32, helpers: &HashSet<u32>) -> bool {
    helpers.contains(&d)
        || Data::split_key(data.def(d).name()).is_some_and(|k| {
            let t = match data.def_nr(k.rest) {
                u32::MAX => data.any_source_nr(k.rest),
                t => t,
            };
            k.kind == crate::data::KeyKind::Instance && helpers.contains(&t)
        })
}

/// A work buffer the parser reserved for a stripped condition or message — a text it was
/// formatted into (`__work_N`) or a record a call in it answered into (`__ref_N`): its only
/// mention left is the empty value the function's head gives it, which goes too, so a
/// shipped build does not set up, hold or free a buffer nothing uses.
fn drop_unused_work_buffers(data: &Data, f: u32, code: &mut Value) {
    // The set the parser keeps while it parses a function is not stored with it; the name
    // is what the C writer reads a work buffer by too.
    let vars = data.body(f).variables();
    let is_work = |x: u16| {
        let l = vars.label(x);
        l.starts_with("__work") || l.starts_with("__ref_")
    };
    let is_init = |val: &Value| match val.unspan() {
        Value::Text(t) => t.is_empty(),
        Value::Null => true,
        _ => false,
    };
    let mut used: HashSet<u16> = HashSet::default();
    code.walk(&mut |n| match n {
        Value::Set(x, val) if is_work(*x) && !is_init(val) => {
            used.insert(*x);
        }
        Value::Var(x) if is_work(*x) => {
            used.insert(*x);
        }
        _ => {}
    });
    let Value::Block(bl) = code else {
        return;
    };
    bl.operators.retain(|op| {
        !matches!(op.unspan(), Value::Set(x, val) if is_work(*x) && is_init(val) && !used.contains(x))
    });
}

/// Does `code` hold an assertion: a call of `n_assert` or of a helper found so far?
fn holds_assertion(data: &Data, code: &Value, assert_nr: [u32; 2], helpers: &HashSet<u32>) -> bool {
    code.any_node(
        &mut |n| matches!(n, Value::Call(d, _) if assert_nr.contains(d) || is_helper(data, *d, helpers)),
    )
}

/// The condition of an `"assert"` block: the one `if` it holds.
fn assert_block_test(v: &Value) -> Option<&Value> {
    match v {
        Value::Block(bl) if bl.name == "assert" => match bl.operators.as_slice() {
            [only] => match only.unspan() {
                Value::If(test, _, _) => Some(test),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

/// What an assertion with condition `test` leaves in a shipped build: nothing, or the
/// condition's evaluation alone when it has an effect.
fn kept(data: &Data, f: u32, test: &Value, effectful: &HashSet<u32>) -> Value {
    if condition_effect(data, f, test, effectful) {
        Value::If(
            Box::new(test.clone()),
            Box::new(crate::data::v_block(Vec::new(), Type::Void, "assert")),
            Box::new(Value::Null),
        )
    } else {
        Value::Null
    }
}

fn strip_body(
    data: &Data,
    f: u32,
    code: &mut Value,
    assert_nr: [u32; 2],
    helpers: &HashSet<u32>,
    effectful: &HashSet<u32>,
) {
    code.map_nodes(&mut |v| {
        // A statement of a block (or of the list a field check is spliced in with) that is
        // gone leaves the list, so no empty statement is written in its place.
        let list = match v {
            Value::Block(bl) => Some(&mut bl.operators),
            Value::Insert(ops) => Some(ops),
            _ => None,
        };
        if let Some(list) = list {
            list.retain_mut(|op| {
                let stripped = stripped(data, f, op.unspan(), assert_nr, helpers, effectful);
                match stripped {
                    Some(Value::Null) => false,
                    Some(kept) => {
                        *op = kept;
                        true
                    }
                    None => true,
                }
            });
        } else if let Some(kept) = stripped(data, f, v, assert_nr, helpers, effectful) {
            *v = kept;
        }
    });
}

/// What a shipped build keeps of `v` when it is an assertion or a helper call: `Some(Null)`
/// for nothing, `Some(e)` for the evaluation of an effectful condition; `None` when `v` is
/// neither.
fn stripped(
    data: &Data,
    f: u32,
    v: &Value,
    assert_nr: [u32; 2],
    helpers: &HashSet<u32>,
    effectful: &HashSet<u32>,
) -> Option<Value> {
    if let Some(test) = assert_block_test(v) {
        return Some(kept(data, f, test, effectful));
    }
    let Value::Call(d, args) = v else {
        return None;
    };
    if assert_nr.contains(d) {
        // The passing and failing calls inside an `"assert"` block test a constant; the block
        // itself is replaced before its calls are reached.
        return args.first().map(|test| kept(data, f, test, effectful));
    }
    (is_helper(data, *d, helpers) && !args.iter().any(|a| condition_effect(data, f, a, effectful)))
        .then_some(Value::Null)
}

/// The loft functions whose body has an effect (the least fixed point: a function joins once
/// its body has one, a call of a function already in the set among them).
fn effectful_functions(data: &Data, fns: &[u32]) -> HashSet<u32> {
    let mut set: HashSet<u32> = HashSet::default();
    loop {
        let mut grew = false;
        for &f in fns {
            if !set.contains(&f) && body_effect(data, f, &set) {
                set.insert(f);
                grew = true;
            }
        }
        if !grew {
            return set;
        }
    }
}

/// Does a call of the native or operator `d` have an effect whatever its arguments are?
fn native_effect(data: &Data, d: u32) -> bool {
    let def = data.def(d);
    let cap = def.cap();
    cap.ends_with("#update")
        || cap.ends_with("#append")
        || !def.c_sig.is_empty()
        || (cap.is_empty()
            && def.source != crate::data::STD_SOURCE
            && !def.name().starts_with("Op"))
}

/// The argument positions a call of `d` writes: an operator's write target, or a native's
/// `&` parameter.
fn written_args(data: &Data, d: u32) -> Vec<usize> {
    let def = data.def(d);
    let name = def.name();
    let mut out: Vec<usize> = crate::pure_reuse::own_writes(name)
        .map(|ts| ts.iter().flatten().copied().collect())
        .unwrap_or_default();
    if super::writes_its_first_argument(name) && !out.contains(&0) {
        out.push(0);
    }
    for (k, a) in def.attributes().iter().enumerate() {
        if matches!(a.typedef.base(), Type::RefVar(_)) && !out.contains(&k) {
            out.push(k);
        }
    }
    out
}

/// Has `v` an effect?  `set_outside` says whether a `Set` of a variable writes past the
/// evaluation, `write_outside` whether a store rooted at it is one the evaluation did not make.
fn effect_in(
    data: &Data,
    v: &Value,
    effectful: &HashSet<u32>,
    set_outside: &dyn Fn(u16) -> bool,
    write_outside: &dyn Fn(u16) -> bool,
) -> bool {
    v.any_node(&mut |n| match n {
        Value::CallRef(..) | Value::Yield(_) => true,
        Value::Set(x, _) => set_outside(*x),
        Value::Call(d, args) => {
            if (*d as usize) >= data.definitions.len() {
                return true;
            }
            if !matches!(data.body(*d).code, Value::Null) {
                return effectful.contains(d);
            }
            native_effect(data, *d)
                || written_args(data, *d).into_iter().any(|t| {
                    args.get(t)
                        .is_some_and(|a| crate::pure_reuse::root(a, data).is_none_or(write_outside))
                })
        }
        _ => false,
    })
}

/// Has the body of loft function `f` an effect: one of the list in the module doc, a write
/// rooted at a parameter (its own return buffer excepted) counted as one?
fn body_effect(data: &Data, f: u32, effectful: &HashSet<u32>) -> bool {
    let def = data.def(f);
    let def_body = data.body(f);
    let vars = def_body.variables();
    let retbuf = def.hidden_return_buffer_attr();
    let params: HashSet<u16> = def
        .attributes()
        .iter()
        .enumerate()
        .filter(|(i, _)| Some(*i) != retbuf)
        .map(|(_, a)| vars.var(a.var_name()))
        .filter(|&v| v != u16::MAX)
        .collect();
    // A `Set` of a plain parameter rebinds this function's copy; of a `&` one, the
    // caller's variable.  A store rooted at any parameter is the caller's.
    effect_in(
        data,
        &def_body.code,
        effectful,
        &|x| params.contains(&x) && matches!(vars.tp(x).base(), Type::RefVar(_)),
        &|x| params.contains(&x),
    )
}

/// Has the condition `test` of an assertion in function `f` an effect?  A variable is the
/// condition's own when it is a compiler temporary (`__…`) or its first mention in the
/// condition is a `Set` that does not read it; any other is outside.
fn condition_effect(data: &Data, f: u32, test: &Value, effectful: &HashSet<u32>) -> bool {
    let vars = data.body(f).variables();
    let mut read: HashSet<u16> = HashSet::default();
    let mut own: HashSet<u16> = HashSet::default();
    test.walk(&mut |n| match n {
        Value::Set(x, val) => {
            if !read.contains(x) && !val.any_node(&mut |m| matches!(m, Value::Var(y) if y == x)) {
                own.insert(*x);
            }
        }
        Value::Var(x) => {
            read.insert(*x);
        }
        _ => {}
    });
    let outside = |x: u16| !own.contains(&x) && !vars.label(x).starts_with("__");
    effect_in(data, test, effectful, &outside, &outside)
}
