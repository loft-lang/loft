// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-F-Ret`, `@FR-H-Drop` — an answer is the value its last expression had, and a drop hook runs
//! after that expression.  A function that answers a part of a parameter hands up a view, which its
//! caller copies; a hook that writes that part between the two would show in the answer
//! (loft#3632).  Such a function answers a copy in its return buffer instead
//! ([`crate::variants::copy_in_place`]), made before the first release.
//!
//! Which functions, by what the compiler can see of the releases.  A released value reaches the
//! answer only by what it holds: a function value or a generator, whose captures may lead anywhere,
//! or a stored `reference<T>` where a `T` and the answer may hold one another.  So: one whose
//! released local holds such a thing, and has a hook that runs code no body names
//! ([`crate::use_analysis::release_runs_unseen_code`]) or writes through that reference; and one
//! that hands such an answer on as its own, since the buffer it was given ends with its frame.
//! Every other function keeps its view: a hook that hands a native a number writes nothing here.
//! `LOFT_NO_ANSWER_COPY=1` keeps them all.

use crate::data::{Data, DefType, Type, Value};
use crate::fxhash::FxHashSet as HashSet;

/// Give each function of `fresh` whose releases may write what it answers a copy to answer.
pub(crate) fn copy_before_releases(data: &mut Data, fresh: &[u32]) {
    if !data.any_drop_hook() || crate::env_once!(std::env::var_os("LOFT_NO_ANSWER_COPY").is_some())
    {
        return;
    }
    let borrows: Vec<u32> = fresh
        .iter()
        .copied()
        .filter(|&d| crate::variants::answers_a_part(data, d))
        .collect();
    let mut wanted: Vec<u32> = {
        let _rows = crate::use_analysis::written_params_summary_lazy(data);
        borrows
            .iter()
            .copied()
            .filter(|&d| release_may_write_the_answer(data, d))
            .collect()
    };
    if wanted.is_empty() {
        return;
    }
    let mut known: HashSet<u32> = wanted.iter().copied().collect();
    loop {
        let on: Vec<u32> = borrows
            .iter()
            .copied()
            .filter(|d| !known.contains(d) && hands_on(data, *d, &known))
            .collect();
        if on.is_empty() {
            break;
        }
        known.extend(on.iter().copied());
        wanted.extend(on);
    }
    crate::variants::copy_in_place(data, &wanted);
}

/// Does an exit of `d` answer what a call of one of `known` answered?
fn hands_on(data: &Data, d: u32, known: &HashSet<u32>) -> bool {
    crate::scopes::any_exit(
        data.body(d).code(),
        &mut |e| matches!(e.unspan(), Value::Call(g, _) if known.contains(g)),
    )
}

/// Has `d` a local whose release may write what `d` answers?
fn release_may_write_the_answer(data: &Data, d: u32) -> bool {
    let def = data.def(d);
    let def_body = data.body(d);
    let vars = &def_body.variables;
    let answer = def.returned();
    let mut asked: Vec<Type> = Vec::new();
    (0..vars.count()).any(|v| {
        let tp = vars.tp(v);
        if vars.is_argument(v) || !data.type_owns_droppable_anywhere(tp) || asked.contains(tp) {
            return false;
        }
        asked.push(tp.clone());
        let unseen = crate::use_analysis::release_runs_unseen_code(data, tp)
            && (holds_a_function(data, tp) || names_part_of(data, tp, answer));
        unseen || hook_writes_into(data, tp, answer)
    })
}

/// Does a value of type `tp` hold a function value or a generator, whose captures may lead
/// anywhere?
fn holds_a_function(data: &Data, tp: &Type) -> bool {
    crate::data::type_may_hold(data, tp, &[])
}

/// May a stored reference in a value of type `tp` name a record that the answer holds, or that
/// holds the answer?
fn names_part_of(data: &Data, tp: &Type, answer: &Type) -> bool {
    stored_references(data, tp).iter().any(|t| {
        crate::data::type_may_hold(data, t, std::slice::from_ref(answer))
            || crate::data::type_may_hold(data, answer, std::slice::from_ref(t))
    })
}

/// Does a hook the release of a `tp` runs write through a stored reference into a record that the
/// answer may hold, or that may hold the answer?
fn hook_writes_into(data: &Data, tp: &Type, answer: &Type) -> bool {
    let record = |d| Type::Reference(d, crate::data::Deps::none());
    let mut memo = crate::fxhash::FxHashMap::default();
    (0..data.definitions())
        .filter(|&r| {
            matches!(
                data.def_type(r),
                DefType::Struct | DefType::Enum | DefType::EnumValue
            )
        })
        .filter(|&r| data.drop_hook_nr(r) != u32::MAX)
        .any(|r| {
            let own = record(r);
            // A local spells a variant by its enum.
            let mut owner = vec![own.clone()];
            if data.def_type(r) == DefType::EnumValue {
                owner.push(record(data.def(r).parent()));
            }
            crate::data::type_may_hold(data, tp, &owner)
                && crate::use_analysis::callee_written_params(
                    data,
                    data.drop_hook_nr(r),
                    &mut memo,
                    &mut Vec::new(),
                )
                .contains(&0)
                && names_part_of(data, &own, answer)
        })
}

/// The records a value of type `from` names by a stored `reference<T>`, directly or through what it
/// holds.
fn stored_references(data: &Data, from: &Type) -> Vec<Type> {
    let mut out: Vec<Type> = Vec::new();
    let mut seen: Vec<u32> = Vec::new();
    let mut work: Vec<&Type> = vec![from];
    while let Some(t) = work.pop() {
        if let Type::RefVar(b) | Type::Rewritten(b) | Type::Optional(b) = t {
            work.push(b);
            continue;
        }
        if matches!(t.base(), Type::Reference(_, _) | Type::Enum(_, true, _))
            && t.depend().contains(&u16::MAX)
        {
            out.push(t.base().clone());
        }
        match t.base() {
            Type::Vector(e, _) => work.push(e),
            Type::Tuple(ms) => work.extend(ms),
            Type::Reference(d, _)
            | Type::Enum(d, true, _)
            | Type::Sorted(d, _, _)
            | Type::Index(d, _, _)
            | Type::Hash(d, _, _)
            | Type::Radix(d, _, _)
            | Type::Trie(d, _, _)
                if !seen.contains(d) =>
            {
                seen.push(*d);
                for r in std::iter::once(*d).chain(data.children_of(*d)) {
                    work.extend(data.def(r).attributes.iter().map(|a| &a.typedef));
                }
            }
            _ => {}
        }
    }
    out
}
