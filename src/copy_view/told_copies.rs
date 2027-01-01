// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)
//! Can a program tell a copy of a record from the place it was made from, where neither is written?
//! In three ways, and a rule that names the place for the copy asks for all of them here:
//!
//! - a copy hook runs on every copy, and a drop hook on its release (`@FR-H-Copy-Lease`);
//! - a file is read from the position its record holds, and a read moves it (`@FR-H-Handle`);
//! - `&a == &b` asks whether two names are one record, and a copy is the same one only as itself
//!   (`@FR-B-Copy`).  Asked of the types that are compared, not of who compares what: a function
//!   that reads its parameter hands it on, and no row says what the last of them asks.
//!
//! Of a name that only its own function reads, that function's tests say it.  One that is handed to
//! another function asks what the whole program compares.  In a per-file build that is read off the
//! asking function's own file, and a record the file hands to another one's function, or to a
//! function value, counts as compared: the other file may change, and the unit that asks is kept.
//! The standard library compares none.

use std::collections::{HashMap, HashSet};

use super::Reach;
use crate::data::{Data, DefType, Deps, Type, Value};
use crate::variables::Function;
use crate::variants::in_reach;

/// What tells copies in a program, read off its bodies at the first question.
#[derive(Default)]
pub(crate) struct ToldCopies {
    /// The records identity is asked of, by the file that asks (one entry for a whole build).
    compared: HashMap<String, Vec<u32>>,
}

/// Why a copy of a value of type `tp`, whose records are `rd`, can be told from its place whoever
/// reads it: by a hook, or by the position of a file.
pub(crate) fn told_by_value(data: &Data, tp: &Type, rd: u32) -> Result<(), &'static str> {
    if crate::lease::copy_observed(data, tp) {
        return Err("a copy or a release of it runs a hook");
    }
    if holds_a_file(data, rd) {
        return Err("a file in it is read from a position of its own");
    }
    Ok(())
}

fn holds_a_file(data: &Data, rd: u32) -> bool {
    Reach::new(data, data.def_nr("File")).holds(&Type::Reference(rd, Deps::none()))
}

impl ToldCopies {
    /// Why an identity test may tell the record `rd`, or a record in it, that `views` name in
    /// `asker` from a copy.
    pub(crate) fn told_by_identity(
        &mut self,
        data: &Data,
        asker: u32,
        views: &HashSet<u16>,
        rd: u32,
    ) -> Result<(), &'static str> {
        let whole = Type::Reference(rd, Deps::none());
        let meets = |compared: &[u32]| {
            compared
                .iter()
                .any(|&c| c == ANY || Reach::new(data, c).holds(&whole))
        };
        let mut own = Vec::new();
        tests_in(data, asker, &mut own);
        if meets(&own) {
            return Err("an identity test may tell it from its copy");
        }
        if !handed_on(data.body(asker).code(), data, views) {
            return Ok(());
        }
        let file = if data.per_file {
            data.def(asker).position.file.to_string()
        } else {
            String::new()
        };
        let compared = self
            .compared
            .entry(file)
            .or_insert_with(|| compared(data, asker));
        if meets(compared) {
            return Err("an identity test in a function it is handed to may tell it from its copy");
        }
        Ok(())
    }
}

/// `@FR-B-View`, `@FR-H-Handle-Copy` — the plain binds of a place in `code` that take their copy though
/// nothing writes one: a file in it is read, here or in a function it is handed to, from a position
/// that is the copy's own.
pub(crate) fn file_binds(code: &Value, vars: &Function, data: &Data) -> Vec<u16> {
    let file = data.def_nr("File");
    let mut asked: Vec<(u16, bool)> = Vec::new();
    code.walk(&mut |n| {
        if let Value::Set(v, rhs) = n
            && !matches!(rhs.unspan(), Value::Null)
            && !vars.tp(*v).depend().is_empty()
            && !asked.iter().any(|(x, _)| x == v)
            && crate::scopes::plain_bind(vars, *v, rhs)
        {
            let mut held = Vec::new();
            records_in(vars.tp(*v), &mut held);
            let holds = held.first().is_some_and(|&rd| holds_a_file(data, rd))
                && !data.type_owns_droppable_anywhere(vars.tp(*v));
            asked.push((*v, holds));
        }
    });
    let named = |x: &u16| matches!(vars.tp(*x).base(), Type::Reference(d, _) if *d == file);
    asked.retain(|&(v, holds)| {
        holds && {
            let views = viewers(vars, v);
            views.iter().any(named) || handed_on(code, data, &views)
        }
    });
    asked.into_iter().map(|(v, _)| v).collect()
}

/// `v` and the locals that borrow it, at any depth.
fn viewers(vars: &Function, v: u16) -> HashSet<u16> {
    let mut views = HashSet::from([v]);
    let mut open = vec![v];
    while let Some(at) = open.pop() {
        for x in 0..vars.count() {
            if vars.tp(x).depend().contains(&at) && views.insert(x) {
                open.push(x);
            }
        }
    }
    views
}

/// Is a record that `views` name handed to a function, which may ask who it is?
fn handed_on(code: &Value, data: &Data, views: &HashSet<u16>) -> bool {
    let names = |a: &Value| a.any_node(&mut |n| matches!(n, Value::Var(v) if views.contains(v)));
    code.any_node(&mut |n| match n {
        Value::CallRef(_, args) => args.iter().any(names),
        Value::Call(f, args) => {
            let def = data.def(*f);
            !def.name().starts_with("Op")
                && def.name() != "t_6vector_len"
                && args.iter().enumerate().any(|(i, a)| {
                    let mut taken = Vec::new();
                    if let Some(p) = def.attributes().get(i) {
                        records_in(&p.typedef, &mut taken);
                    }
                    !taken.is_empty() && names(a)
                })
        }
        _ => false,
    })
}

/// An operand no name gives a type: the test may be of any record.
const ANY: u32 = u32::MAX;

/// The records that the functions `asker` may hand one to compare.
fn compared(data: &Data, asker: u32) -> Vec<u32> {
    let mut out = Vec::new();
    for d in 0..data.definitions() {
        if data.def_type(d) != DefType::Function
            || data.per_file && data.def(d).position.file != data.def(asker).position.file
        {
            continue;
        }
        tests_in(data, d, &mut out);
        if data.per_file {
            handed_apart(data, d, &mut out);
        }
    }
    out
}

/// The records that the identity tests of `d` compare.  A test against null asks presence, which a
/// place answers as its copy does.
fn tests_in(data: &Data, d: u32, out: &mut Vec<u32>) {
    let (eq, ne) = (data.def_nr("OpEqRef"), data.def_nr("OpNeRef"));
    let sentinel = data.def_nr("OpNullRefSentinel");
    let is_null = |x: &Value| match x.unspan() {
        Value::Null => true,
        Value::Call(d, a) => *d == sentinel && a.is_empty(),
        _ => false,
    };
    let vars = data.body(d).variables();
    data.body(d).code().walk(&mut |n| {
        if let Value::Call(op, args) = n
            && (*op == eq || *op == ne)
            && let [l, r] = &args[..]
            && !is_null(l)
            && !is_null(r)
            && !made(vars, l)
            && !made(vars, r)
        {
            let c = record_named(vars, l).or_else(|| record_named(vars, r));
            add(c.unwrap_or(ANY), out);
        }
    });
}

/// The records `d` hands to a function of another file, or to a function value.
fn handed_apart(data: &Data, d: u32, out: &mut Vec<u32>) {
    let vars = data.body(d).variables();
    for v in 0..vars.count() {
        taken_by(vars.tp(v), out);
    }
    data.body(d).code().walk(&mut |n| {
        if let Value::Call(f, _) = n {
            let apart = !in_reach(data, d, *f);
            for a in data.def(*f).attributes() {
                taken_by(&a.typedef, out);
                if apart {
                    records_in(&a.typedef, out);
                }
            }
        }
    });
}

fn add(record: u32, out: &mut Vec<u32>) {
    if !out.contains(&record) {
        out.push(record);
    }
}

/// What a function value of type `tp` is handed.
fn taken_by(tp: &Type, out: &mut Vec<u32>) {
    if let Type::Function(params, ..) = tp.peel_link().base() {
        for p in params {
            records_in(p, out);
        }
    }
}

/// The records that a value of type `tp` names.
fn records_in(tp: &Type, out: &mut Vec<u32>) {
    match tp.peel_link().base() {
        Type::Reference(d, _)
        | Type::Enum(d, true, _)
        | Type::Sorted(d, ..)
        | Type::Index(d, ..)
        | Type::Hash(d, ..)
        | Type::Radix(d, ..)
        | Type::Trie(d, ..) => add(*d, out),
        Type::Vector(inner, _) => records_in(inner, out),
        Type::Tuple(members) => {
            for m in members {
                records_in(m, out);
            }
        }
        _ => {}
    }
}

/// A local of the compiler's: it compares two for what to release, which shows in no answer.
fn made(vars: &Function, x: &Value) -> bool {
    matches!(x.unspan(), Value::Var(v) if vars.is_compiler_generated(*v))
}

/// The record, or the record of the list, that the name `x` holds.
fn record_named(vars: &Function, x: &Value) -> Option<u32> {
    let Value::Var(v) = x.unspan() else {
        return None;
    };
    let mut named = Vec::new();
    records_in(vars.tp(*v), &mut named);
    named.first().copied()
}
