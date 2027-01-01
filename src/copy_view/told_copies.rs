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
//! In a per-file build what is compared is read off the asking function's own file, and a record
//! that file hands to another one's function, or to a function value, counts as compared: the
//! other file may change, and the unit that asks is kept.  The standard library compares none.

use std::collections::HashMap;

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

impl ToldCopies {
    /// Why a copy of a value of type `tp`, whose records are `rd`, can be told from its place in
    /// `asker`.
    pub(crate) fn told(
        &mut self,
        data: &Data,
        asker: u32,
        tp: &Type,
        rd: u32,
    ) -> Result<(), &'static str> {
        if crate::lease::copy_observed(data, tp) {
            return Err("a copy or a release of it runs a hook");
        }
        let whole = Type::Reference(rd, Deps::none());
        let holds = |inner: u32| Reach::new(data, inner).holds(&whole);
        if holds(data.def_nr("File")) {
            return Err("a file in it is read from a position of its own");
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
        if compared.iter().any(|&c| c == ANY || holds(c)) {
            return Err("an identity test may tell it from its copy");
        }
        Ok(())
    }
}

/// An operand no name gives a type: the test may be of any record.
const ANY: u32 = u32::MAX;

fn compared(data: &Data, asker: u32) -> Vec<u32> {
    let (eq, ne) = (data.def_nr("OpEqRef"), data.def_nr("OpNeRef"));
    let sentinel = data.def_nr("OpNullRefSentinel");
    // A test against null asks presence, which a place answers as its copy does.
    let is_null = |x: &Value| match x.unspan() {
        Value::Null => true,
        Value::Call(d, a) => *d == sentinel && a.is_empty(),
        _ => false,
    };
    let mut out = Vec::new();
    for d in 0..data.definitions() {
        if data.def_type(d) != DefType::Function
            || data.per_file && data.def(d).position.file != data.def(asker).position.file
        {
            continue;
        }
        let vars = data.body(d).variables();
        if data.per_file {
            for v in 0..vars.count() {
                taken_by(vars.tp(v), &mut out);
            }
        }
        data.body(d).code().walk(&mut |n| match n {
            Value::Call(op, args) if *op == eq || *op == ne => {
                if let [l, r] = &args[..]
                    && !is_null(l)
                    && !is_null(r)
                    && !made(vars, l)
                    && !made(vars, r)
                {
                    let c = record_named(vars, l)
                        .or_else(|| record_named(vars, r))
                        .unwrap_or(ANY);
                    add(c, &mut out);
                }
            }
            Value::Call(f, _) if data.per_file => {
                let apart = !in_reach(data, d, *f);
                for a in data.def(*f).attributes() {
                    taken_by(&a.typedef, &mut out);
                    if apart {
                        records_in(&a.typedef, &mut out);
                    }
                }
            }
            _ => {}
        });
    }
    out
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
