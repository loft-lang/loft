// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! @I60 — the scope and lifetime tracker.  `@FR-B-Copy` — may a call of a function run code that no body names?
//!
//! What a function value or a generator writes is no fact of any body, so whatever was handed to
//! one may change where it runs.  A function runs such code itself by a call through a function
//! value, a step of a generator or a `par` block; and it does by each function it calls that does,
//! and by each drop hook that does and that it may run.  A native of a library, and a function
//! whose body and header are not at hand, may do anything with what they are handed.
//!
//! A function that only keeps a function value or hands it on answers no: the later call that runs
//! it answers yes.
//!
//! Not told apart: `by_holder(e, build: fn(Holder) -> …)` answers yes although each caller hands
//! it a function it names.  "Runs its parameter `build`", settled where the caller names it, would
//! answer more.
//!
//! The answer is a part of a function's row in `use_analysis::WrittenParams`, and a header carries
//! it (`scopes::FACT_RUNS_UNSEEN`).

use crate::data::{Data, DefType, Type, Value};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};

/// What a closed [`Unseen`] answers.
#[derive(Clone, Default)]
pub(crate) struct Answers {
    yes: HashSet<u32>,
    /// The types whose drop hook runs unseen code.
    dropped: Vec<Type>,
}

impl Answers {
    /// May a call of `d` run code that no body names?
    pub(crate) fn runs(&self, d: u32) -> bool {
        self.yes.contains(&d)
    }

    /// May the release of a value of type `tp` run such code, in a drop hook?
    pub(crate) fn release_runs(&self, data: &Data, tp: &Type) -> bool {
        !self.dropped.is_empty() && crate::data::type_may_hold(data, tp, &self.dropped)
    }
}

/// The functions that may run unseen code, gathered body by body and then closed over the calls.
#[derive(Default)]
pub(crate) struct Unseen {
    yes: HashSet<u32>,
    calls: HashMap<u32, HashSet<u32>>,
}

impl Unseen {
    /// Take the answer the header of `d` gives.
    pub(crate) fn placed(&mut self, data: &Data, d: u32) {
        let says = crate::scopes::placed_fact(data, d, crate::scopes::FACT_RUNS_UNSEEN);
        if says.flatten().is_some() {
            self.yes.insert(d);
        }
    }

    /// `d` has no body here and no header that speaks for it.
    pub(crate) fn no_body(&mut self, data: &Data, d: u32) {
        let def = data.def(d);
        if def.def_type == DefType::Function
            && !def.name().starts_with("Op")
            && !is_quiet_native(data, d)
        {
            self.yes.insert(d);
        }
    }

    /// Read the body of `d`.
    pub(crate) fn body(&mut self, data: &Data, d: u32) {
        let mut called = HashSet::default();
        let mut itself = false;
        data.body(d).code().walk(&mut |n| match n {
            Value::CallRef(..) | Value::Parallel(_) => itself = true,
            Value::Call(c, _) => {
                let name = data.def(*c).name();
                if name == "OpCoroutineNext" {
                    itself = true;
                } else if !name.starts_with("Op") {
                    called.insert(*c);
                }
            }
            _ => {}
        });
        if itself {
            self.yes.insert(d);
        }
        self.calls.insert(d, called);
    }

    /// Close the answers over the calls and the drop hooks.  The scope pass puts the calls of the
    /// hooks in, so a body answers for them by the types of its variables: one that may hold a
    /// value whose hook runs unseen code may release that value.
    pub(crate) fn close(mut self, data: &Data) -> Answers {
        let mut hooks = hooks_of(data);
        let mut dropped: Vec<Type> = Vec::new();
        loop {
            let before = self.yes.len();
            for (d, called) in &self.calls {
                if called.iter().any(|c| self.yes.contains(c)) {
                    self.yes.insert(*d);
                }
            }
            let (run, rest): (Vec<_>, Vec<_>) =
                hooks.into_iter().partition(|(d, _)| self.yes.contains(d));
            hooks = rest;
            for (_, of) in run {
                self.yes.extend(self.calls.keys().copied().filter(|&f| {
                    let vars = data.body(f).variables();
                    (0..vars.count()).any(|v| {
                        crate::data::type_may_hold(data, vars.tp(v), std::slice::from_ref(&of))
                    })
                }));
                dropped.push(of);
            }
            if self.yes.len() == before {
                return Answers {
                    yes: self.yes,
                    dropped,
                };
            }
        }
    }
}

/// Is `d` a native of the standard library that runs no function of the program (loft#3790)?  None of them
/// takes a function value; the `parallel_*` ones take a function by its number.
/// `LOFT_NO_QUIET_NATIVES=1` finds none.
fn is_quiet_native(data: &Data, d: u32) -> bool {
    let def = data.def(d);
    def.source == crate::data::STD_SOURCE
        && data.is_native_callee(d)
        && !def.name().starts_with("n_parallel_")
        && !crate::env_once!(std::env::var_os("LOFT_NO_QUIET_NATIVES").is_some())
}

/// Every drop hook and cascade of the program, with the type it releases.
fn hooks_of(data: &Data) -> Vec<(u32, Type)> {
    if !data.any_drop_hook() {
        return Vec::new();
    }
    (0..data.definitions())
        .filter(|&d| data.is_drop_function(d))
        .filter_map(|d| {
            let of = data.def(d).attributes().first()?;
            Some((d, of.typedef.peel_link().base().clone()))
        })
        .collect()
}
