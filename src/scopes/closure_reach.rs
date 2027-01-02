// Copyright (c) 2027 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-P-Cap-View`, `@FR-L-CapWrite` — the places of a function that a call writes through a
//! closure: one it calls, one it hands on, or one such a closure captured and calls itself.
//!
//! A captured variable is one variable in every function that reads it, so a place is found by
//! where its variable was made ([`Origin`]): two closures of one function that captured `a` write
//! one place, whichever of them calls the other.
//!
//! Which function a value is, [`Frame`] answers (`parser::par_input`).  One it cannot name, an
//! element of a list or the answer of a call, may be any closure that writes the variable.

use super::disturbance::{CAPTURE_SLOT_BIT, ContainerAt, DisturbedParams, ParamDisturbance};
use super::places::{ParamPlace, compose_param_at};
use crate::data::{Data, Type, Value};
use crate::fxhash::FxHashMap as HashMap;
use crate::parser::par_input::{Frame, Functions, builders};
use crate::use_analysis::ANY_FIELD;
use std::cell::RefCell;

/// The function that made a captured variable, the variable, and whether the capture is that
/// variable itself and not a link to a part of it.
type Origin = (u32, u16, bool);

/// A place of the calling function, where it sits, the closure that writes it, and the write.
pub(super) type Reached = (ParamPlace, ContainerAt, u32, ParamDisturbance);

pub(super) struct ClosureReach<'a> {
    data: &'a Data,
    disturbed: &'a DisturbedParams,
    /// Every closure that writes something it captured.
    writers: Vec<u32>,
    origins: RefCell<HashMap<(u32, i32), Vec<Origin>>>,
    runs: RefCell<HashMap<u32, Functions>>,
}

impl<'a> ClosureReach<'a> {
    /// `None` for a program in which no closure writes what it captured.
    pub(super) fn of(data: &'a Data, disturbed: &'a DisturbedParams) -> Option<Self> {
        let mut writers: Vec<u32> = disturbed
            .iter()
            .filter(|(_, places)| places.keys().any(|(slot, _)| slot & CAPTURE_SLOT_BIT != 0))
            .map(|(&d, _)| d)
            .collect();
        writers.sort_unstable();
        (!writers.is_empty()).then(|| ClosureReach {
            data,
            disturbed,
            writers,
            origins: RefCell::default(),
            runs: RefCell::default(),
        })
    }

    /// What the call `n` in the function `frame` writes through closures.
    pub(super) fn written_by(&self, frame: &Frame, n: &Value) -> Vec<Reached> {
        let run = self.run_by(frame, &frame.renamed(n, self.data), &mut Vec::new());
        let closures = if run.unknown {
            &self.writers
        } else {
            &run.known
        };
        let mut out = Vec::new();
        for d in closures {
            let Some(places) = self.disturbed.get(d) else {
                continue;
            };
            for (&(slot, inner), pd) in places {
                if slot & CAPTURE_SLOT_BIT == 0 {
                    continue;
                }
                let off = i32::from(slot & !CAPTURE_SLOT_BIT) * 4;
                for (maker, v, itself) in self.origin(*d, off) {
                    for base in self.names_in(frame, maker, v) {
                        let mut pd = *pd;
                        let inner = if itself { inner } else { ANY_FIELD };
                        if !itself {
                            pd.span = None;
                        }
                        let (place, at) =
                            compose_param_at(base, ContainerAt::at(0, None), inner, pd.at);
                        out.push((place, at, *d, pd));
                    }
                }
            }
        }
        out.sort_unstable_by_key(|(place, _, d, _)| (*place, *d));
        out
    }

    /// The places the variable `v` of the function `maker` is in `frame`: itself, and each capture
    /// of it.
    fn names_in(&self, frame: &Frame, maker: u32, v: u16) -> Vec<ParamPlace> {
        if frame.def_nr == maker {
            return vec![(v, ANY_FIELD)];
        }
        let Some(closure) = frame.closure else {
            return Vec::new();
        };
        frame
            .captures
            .iter()
            .filter(|off| {
                self.origin(frame.def_nr, **off)
                    .iter()
                    .any(|o| (o.0, o.1) == (maker, v))
            })
            .filter_map(|off| crate::use_analysis::capture_place(closure, *off))
            .collect()
    }

    /// The variables the capture at `off` in the record of closure `d` stands for.
    fn origin(&self, d: u32, off: i32) -> Vec<Origin> {
        if let Some(known) = self.origins.borrow().get(&(d, off)) {
            return known.clone();
        }
        // A closure that captures itself ends here.
        self.origins.borrow_mut().insert((d, off), Vec::new());
        let mut out: Vec<Origin> = Vec::new();
        for (around, builds) in builders(d, self.data) {
            for (_, filled) in builds.iter().flatten().filter(|(at, _)| *at == off) {
                let whole = match filled.unspan() {
                    Value::Var(v) => Some(*v),
                    _ => None,
                };
                let roots = crate::use_analysis::arg_roots(self.data, filled);
                for v in around.with_places(roots, self.data) {
                    let itself = whole == Some(v);
                    let found = match usize::from(v).checked_sub(usize::from(around.vars.count())) {
                        None => vec![(around.def_nr, v, itself)],
                        Some(at) => self
                            .origin(around.def_nr, around.captures[at])
                            .into_iter()
                            .map(|(m, v, i)| (m, v, i && itself))
                            .collect(),
                    };
                    for o in found {
                        if !out.contains(&o) {
                            out.push(o);
                        }
                    }
                }
            }
        }
        out.sort_unstable();
        self.origins.borrow_mut().insert((d, off), out.clone());
        out
    }

    /// The functions the call `n` in `frame` runs through a function value, with those they run
    /// themselves.
    fn run_by(&self, frame: &Frame, n: &Value, asked: &mut Vec<u32>) -> Functions {
        let mut run = self.values_run(frame, n);
        let mut at = 0;
        while let Some(&d) = run.known.get(at) {
            at += 1;
            let further = self.run_inside(d, asked);
            run = run.join(further);
        }
        run
    }

    /// The functions the body of `d` runs through the function values it captured or made.
    fn run_inside(&self, d: u32, asked: &mut Vec<u32>) -> Functions {
        if let Some(known) = self.runs.borrow().get(&d) {
            return known.clone();
        }
        if asked.contains(&d) || *self.data.body(d).code() == Value::Null {
            return Functions::default();
        }
        asked.push(d);
        let frame = Frame::of(self.data, d);
        let mut run = Functions::default();
        frame.code.walk(&mut |n| {
            if matches!(n, Value::Call(..) | Value::CallRef(..)) {
                run = std::mem::take(&mut run).join(self.run_by(&frame, n, asked));
            }
        });
        asked.pop();
        // Inside a circle of calls the answer is that of the call that opened it.
        if asked.is_empty() {
            self.runs.borrow_mut().insert(d, run.clone());
        }
        run
    }

    /// The function values the call `n` itself runs: the one it calls, and each one it hands on,
    /// by itself or in a record.
    fn values_run(&self, frame: &Frame, n: &Value) -> Functions {
        let (called, args) = match n.unspan() {
            Value::CallRef(f, args) => (Some(*f), args),
            Value::Call(d, args) if !self.data.def(*d).name().starts_with("Op") => (None, args),
            _ => return Functions::default(),
        };
        let mut run = called.map_or_else(Functions::default, |f| self.value(frame, &Value::Var(f)));
        for a in args {
            run = run.join(self.handed(frame, a));
        }
        run
    }

    /// The functions a call may run that is handed `arg`.
    fn handed(&self, frame: &Frame, arg: &Value) -> Functions {
        let mut whole = arg.unspan();
        while let Value::Insert(ops) = whole
            && let Some(last) = ops.last()
        {
            whole = last.unspan();
        }
        let roots = crate::use_analysis::arg_roots(self.data, whole);
        let held = |is: &dyn Fn(&Type) -> bool| {
            roots.iter().any(|v| {
                let Some(at) = usize::from(*v).checked_sub(usize::from(frame.vars.count())) else {
                    return is(frame.vars.tp(*v));
                };
                let made = self.origin(frame.def_nr, frame.captures[at]);
                made.iter()
                    .any(|(m, v, _)| is(self.data.body(*m).variables().tp(*v)))
            })
        };
        if answers_a_function(whole)
            || held(&|t| matches!(t.peel_link().base(), Type::Function(..)))
        {
            self.value(frame, arg)
        } else if held(&|t| crate::copy_view::carries_a_function(self.data, t.peel_link().base())) {
            Functions {
                known: Vec::new(),
                unknown: true,
            }
        } else {
            Functions::default()
        }
    }

    /// The functions the value `of` may be.  A parameter is what the call that gave it says.
    fn value(&self, frame: &Frame, of: &Value) -> Functions {
        if let Value::Var(v) = of.unspan()
            && *v < frame.vars.count()
            && frame.vars.is_argument(*v)
        {
            return Functions::default();
        }
        frame.functions(of, &[], self.data, &mut Vec::new())
    }
}

/// Is `n` itself a function value, by its form?  A name's type says it for a name.
fn answers_a_function(n: &Value) -> bool {
    match n.unspan() {
        Value::FnRef(..) => true,
        Value::Block(b) => matches!(b.result.base(), Type::Function(..)),
        Value::If(_, t, e) => answers_a_function(t) || answers_a_function(e),
        _ => false,
    }
}
