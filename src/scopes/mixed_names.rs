// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapOwn`, `@FR-H-FreeTwice` — one name for a closure of the frame's own and for one that a
//! call answers: `f = fn() { k }; if c { f = made(2) }`.
//!
//! A call's closure is its caller's, so `f` releases what it holds.  Released through its record
//! local as well, the frame's own closure went twice where the call was not reached, and was read
//! after its release where `f` was called later in a loop.  Here the record is `f`'s from the build
//! on, and its local lets go of it: one name holds each closure, on every path.
//!
//! What such a record captured stays the frame's.  `f` never leaves, so the record is left behind,
//! and "a record left BEHIND never frees at all": it borrows, as a record in a struct that stays
//! does (`capture_adoption::handed_host_records`).
//!
//! The text decides all of it, and what it cannot decide keeps the lowering it had.
//! `LOFT_NO_MIXED_NAME_BORROW=1` withholds the answer.

use super::capture_adoption::Lifetimes;
use super::closure_keep::{closure_build, only_calls_argument, record_built};
use super::displaced_closure::answers_own_closure;
use crate::data::{Data, Type, Value};
use crate::fxhash::FxHashMap as HashMap;
use crate::variables::Function;

/// What the body does with one fn local.
#[derive(Default)]
struct Name {
    /// The record locals of the closures built for it.
    built: Vec<u16>,
    /// Is it given a call's closure?
    answered: bool,
    /// Is it given or used in a way that is none of those below?
    other: bool,
}

/// `(record local, record type)` of each closure that is built for a name which stays in the frame
/// and is given a call's closure elsewhere, where all it captured keeps its value while that name
/// lives.
pub(super) fn frame_builds(data: &Data, function: &Function, code: &Value) -> Vec<(u16, u32)> {
    if !(0..function.count()).any(|v| super::capture_builds::is_record_local(function, v))
        || crate::env_once!(crate::keys::env_set("LOFT_NO_MIXED_NAME_BORROW"))
    {
        return Vec::new();
    }
    let mut names: HashMap<u16, Name> = HashMap::default();
    read(code, data, function, &mut names);
    let mut found: Vec<(u16, u16)> = names
        .iter()
        .filter(|(f, n)| n.answered && !n.other && releases_its_closure(function, **f))
        .filter_map(|(f, n)| match n.built[..] {
            [record] => Some((*f, record)),
            _ => None,
        })
        .collect();
    if found.is_empty() {
        return Vec::new();
    }
    found.sort_unstable();
    let mut lives = Lifetimes::default();
    lives.read(
        code,
        data,
        (data.def_nr("OpDatabase"), data.def_nr("OpSetDbRef")),
    );
    found
        .into_iter()
        .filter(|(f, record)| lives.outlive(*record, &[*f]))
        .filter_map(|(_, record)| match function.tp(record).base() {
            Type::Reference(tp, _) => Some((record, *tp)),
            _ => None,
        })
        .collect()
}

/// Is `f` a local of the program's that holds a function and that no closure captured?
pub(super) fn names_a_closure(function: &Function, f: u16) -> bool {
    f < function.count()
        && matches!(function.tp(f).base(), Type::Function(..))
        && !function.is_argument(f)
        && !function.is_captured(f)
        && !function.is_compiler_generated(f)
}

/// Does fn local `f` release what it holds?  Its type names the record local instead where that
/// one does (`f = made(1); f = fn() { k }`).
pub(super) fn releases_its_closure(function: &Function, f: u16) -> bool {
    !function
        .tp(f)
        .depend()
        .iter()
        .any(|&r| r < function.count() && super::capture_builds::is_record_local(function, r))
}

/// Every use of a fn local in `n`.  A call of it and a call that only calls it leave it alone.  Any
/// other read may give its closure a second name or hand it out, and counts as `other`.
fn read(n: &Value, data: &Data, function: &Function, names: &mut HashMap<u16, Name>) {
    match n.unspan() {
        Value::Set(f, rhs) if names_a_closure(function, *f) => {
            let name = names.entry(*f).or_default();
            if let Some((_, build)) = closure_build(n) {
                match record_built(build, data) {
                    Some(record) => name.built.push(record),
                    None => name.other = true,
                }
            } else if answers_own_closure(rhs, function, data) {
                name.answered = true;
            } else if !matches!(rhs.unspan(), Value::Null | Value::Int(_)) {
                name.other = true;
            }
        }
        Value::Var(f) | Value::FnRef(_, f, _) | Value::FnRefDnr(f)
            if names_a_closure(function, *f) =>
        {
            names.entry(*f).or_default().other = true;
        }
        Value::CallRef(f, args) => {
            for a in args {
                // A closure's own record is handed to its body beside the arguments.
                let own = matches!(a.unspan(), Value::Call(d, of)
                    if data.def(*d).name() == "OpFnRefClosure"
                        && matches!(of.first().map(Value::unspan), Some(Value::Var(g)) if g == f));
                if !own {
                    read(a, data, function, names);
                }
            }
            return;
        }
        Value::Call(d, args) => {
            for (i, a) in args.iter().enumerate() {
                let lent = matches!(a.unspan(), Value::Var(_)) && only_calls_argument(data, *d, i);
                if !lent {
                    read(a, data, function, names);
                }
            }
            return;
        }
        _ => {}
    }
    n.unspan()
        .for_each_child(&mut |c| read(c, data, function, names));
}
