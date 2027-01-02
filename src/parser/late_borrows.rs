// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! @I58 — Parser (two-pass recursive descent to IR): what a return borrows, settled between the passes.
//!
//! `@FR-O-Borrow-Final` (loft#3582) — the parameters a function answers by way of a call pass 1
//! read before its callee was settled.
//!
//! A function's return borrows a parameter when a call it ANSWERS hands that parameter back.  In
//! a circle of calls one member is read before another, so the borrow that comes through the
//! later one is missing from the first, and a caller lowered above it takes a view of its own
//! record for a fresh one: it copies the answer and frees it.  At the end of each body pass 1
//! therefore keeps the way its answer comes (`AnswerFlow`), and between the passes the returns
//! are closed over those.
//!
//! Only a call whose answer reaches the return counts.  A borrow too many is no safe guess: a
//! caller that hands the answer on beside its argument is refused for it (`@FR-B-Disturb`), and
//! a list is copied into itself (loft#3586).

use super::Parser;
use crate::data::{DefType, Deps, Type, Value};
use std::collections::HashMap;

/// How a body's answer comes about: step 0 is the return, and each edge leads to a value it may
/// be or look into.
pub(crate) struct AnswerFlow {
    caller: u32,
    /// From, to, and what must hold: the callee answers its argument of that number.
    edges: Vec<(u32, u32, Option<(u32, u16)>)>,
    /// The steps that are a parameter of `caller`.
    params: Vec<(u32, u16)>,
}

impl AnswerFlow {
    fn edge(&mut self, from: u32, to: u32, when: Option<(u32, u16)>) {
        if from != to && !self.edges.contains(&(from, to, when)) {
            self.edges.push((from, to, when));
        }
    }
}

/// The walk that builds an [`AnswerFlow`]: the values each local is set to, and its step.
struct AnswerWalk<'a> {
    parser: &'a Parser,
    set: HashMap<u16, Vec<&'a Value>>,
    step: HashMap<u16, u32>,
    steps: u32,
    flow: AnswerFlow,
}

impl<'a> AnswerWalk<'a> {
    fn new_step(&mut self) -> u32 {
        self.steps += 1;
        self.steps
    }

    /// `v` is what step `from` may be, when `when` holds.
    fn value(&mut self, from: u32, v: &'a Value, when: Option<(u32, u16)>) {
        match v.unspan() {
            Value::Var(n) | Value::TupleGet(n, _) => self.local(from, *n, when),
            Value::Return(inner) => self.value(from, inner, when),
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last() {
                    self.value(from, last, when);
                }
            }
            Value::Insert(items) => {
                if let Some(last) = items.last() {
                    self.value(from, last, when);
                }
            }
            Value::If(_, yes, no) => {
                self.value(from, yes, when);
                self.value(from, no, when);
            }
            Value::Tuple(members) => {
                for m in members {
                    self.value(from, m, when);
                }
            }
            Value::Call(c, args) => self.call(from, *c, args, when),
            _ => {}
        }
    }

    /// A call answers what its callee's return names: an operator's is declared, a function's
    /// is known once the returns are closed.
    fn call(&mut self, from: u32, c: u32, args: &'a [Value], when: Option<(u32, u16)>) {
        let def = self.parser.data.def(c);
        if !matches!(def.def_type(), DefType::Function) || !may_view(def.returned()) {
            return;
        }
        let fixed = !def.native.is_empty() || !def.rust.is_empty();
        let mut from = from;
        if when.is_some() {
            let own = self.new_step();
            self.flow.edge(from, own, when);
            from = own;
        }
        let named = def.returned().depend();
        for (at, arg) in args.iter().enumerate() {
            let at = at as u16;
            if fixed && named.contains(&at) {
                self.value(from, arg, None);
            } else if !fixed
                && def
                    .attributes()
                    .get(at as usize)
                    .is_some_and(|a| !a.hidden && may_view(&a.typedef))
            {
                self.value(from, arg, Some((c, at)));
            }
        }
    }

    fn local(&mut self, from: u32, n: u16, when: Option<(u32, u16)>) {
        let vars = &self.parser.vars;
        if n >= vars.count() {
            return;
        }
        if let Some(&to) = self.step.get(&n) {
            self.flow.edge(from, to, when);
            return;
        }
        let to = self.new_step();
        self.step.insert(n, to);
        self.flow.edge(from, to, when);
        let def = self.parser.data.def(self.flow.caller);
        if let Some(&a) = def.attr_names.get(vars.name(n))
            && def.attributes().get(a).is_some_and(|a| !a.hidden)
        {
            self.flow.params.push((to, a as u16));
        }
        for d in vars.tp(n).depend() {
            self.local(to, d, None);
        }
        // `@FR-B-Copy` — what a call answers is copied into a local the program names, so the
        // local answers a record of its own (`z = f(p) ?? d; z`); only a link names the place.
        if vars.is_user_named(n) && !vars.is_amp_link(n) && !crate::keys::named_copy_flow_off() {
            return;
        }
        for v in self.set.get(&n).cloned().unwrap_or_default() {
            self.value(to, v, None);
        }
    }
}

/// Can a value of this type be a view of a record or a collection somebody else owns?
fn may_view(tp: &Type) -> bool {
    match tp.base() {
        Type::Tuple(elems) => elems.iter().any(may_view),
        Type::RefVar(inner) => may_view(inner),
        Type::Enum(_, is_ref, _) => *is_ref,
        Type::Reference(..)
        | Type::Vector(..)
        | Type::Sorted(..)
        | Type::Hash(..)
        | Type::Index(..)
        | Type::Radix(..)
        | Type::Trie(..) => true,
        _ => false,
    }
}

impl Parser {
    /// Pass 1 read the body of `d`: keep how its answer comes about, where a call has a part
    /// in it.
    pub(super) fn note_answer_flow(&mut self, d: u32) {
        let def = self.data.def(d);
        let def_body = self.data.body(d);
        if !crate::keys::late_borrows()
            || !matches!(def.def_type(), DefType::Function)
            || !may_view(def.returned())
            // A tuple is answered in a record of its own, its members copied in (`@FR-F-Ret`).
            || match def.returned().base() {
                Type::Tuple(_) => true,
                Type::Reference(t, _) => self.data.def(*t).name().starts_with("__tuple<"),
                _ => false,
            }
            || !def
                .attributes()
                .iter()
                .any(|a| !a.hidden && may_view(&a.typedef))
        {
            return;
        }
        let mut set: HashMap<u16, Vec<&Value>> = HashMap::new();
        let mut exits: Vec<&Value> = vec![def_body.code()];
        def_body.code().walk(&mut |v| match v {
            Value::Set(n, to) => set.entry(*n).or_default().push(to),
            Value::Return(inner) => exits.push(inner),
            _ => {}
        });
        let mut walk = AnswerWalk {
            parser: self,
            set,
            step: HashMap::new(),
            steps: 0,
            flow: AnswerFlow {
                caller: d,
                edges: Vec::new(),
                params: Vec::new(),
            },
        };
        for v in exits {
            walk.value(0, v, None);
        }
        let flow = walk.flow;
        self.trace_answer_flow(&flow);
        if !flow.params.is_empty() {
            self.answer_flows.push(flow);
        }
    }

    /// `@FR-F-Ret` (loft#3586) — a list is answered in the hidden buffer the caller handed over,
    /// on every exit, so the return of a function that has one names that buffer and no
    /// parameter.  Named, a caller took the answer for a view of its argument and copied it into
    /// the buffer it already stood in: every element came back twice.
    pub(super) fn settle_list_return(&mut self, d: u32) {
        let def = self.data.def(d);
        if !matches!(def.def_type(), DefType::Function)
            || def.returned_ref
            || !matches!(def.returned().base(), Type::Vector(..))
            || !crate::keys::late_borrows()
        {
            return;
        }
        let attrs = def.attributes();
        let Some(buffer) = def
            .hidden_return_buffer_attr()
            .filter(|&a| matches!(attrs[a].typedef.base(), Type::Vector(..)))
        else {
            return;
        };
        self.name_the_buffer_alone(d, buffer);
    }

    /// The return of `d`, answered in its hidden parameter `buffer` on every exit, names no visible one.
    fn name_the_buffer_alone(&mut self, d: u32, buffer: usize) {
        let def = self.data.def(d);
        let attrs = def.attributes();
        let hidden = |&a: &u16| attrs.get(a as usize).is_none_or(|a| a.hidden);
        let deps = def.returned().depend();
        if deps.iter().all(hidden) {
            return;
        }
        let mut kept: Vec<u16> = deps.iter().copied().filter(hidden).collect();
        if kept.is_empty() {
            kept.push(buffer as u16);
        }
        let returned = def.returned().with_deps(&Deps::attrs(kept));
        self.data.def_mut(d).returned = returned;
    }

    /// `@FR-F-Ret`, `@FR-O-Owner` (loft#3710) — a function on a circle of calls answers a record of
    /// its own, in the buffer it is handed: what its partners answer hangs on what it does, so none
    /// of them could say whose record came back.  Between the passes, once every buffer is reserved;
    /// pass 2 makes the copy where an exit answers a parameter's place ([`Parser::lends_on_a_circle`]).
    /// `LOFT_NO_CIRCLE_COPY=1` lends it as before.
    pub(super) fn settle_circle_returns(&mut self) {
        self.answering_circles.clear();
        if !crate::keys::circle_copy() {
            return;
        }
        let calls = super::work_buffer::static_calls(&self.data);
        let n = self.data.definitions();
        for group in super::work_buffer::callee_first_groups(&calls, n).iter() {
            if group.len() < 2 {
                continue;
            }
            for &d in group {
                let def = self.data.def(d);
                let record = matches!(
                    def.returned().base(),
                    Type::Reference(..) | Type::Enum(_, true, _)
                );
                if !record || def.returned_ref || !matches!(def.def_type(), DefType::Function) {
                    continue;
                }
                if let Some(buffer) = def.hidden_return_buffer_attr() {
                    self.name_the_buffer_alone(d, buffer);
                    self.answering_circles.insert(d);
                }
            }
        }
    }

    /// Between the passes, once every buffer is reserved: [`Self::settle_list_return`] of all.
    pub(super) fn settle_list_returns(&mut self) {
        for d in 0..self.data.definitions() {
            self.settle_list_return(d);
        }
    }

    /// Between the passes: every return that is a parameter by way of a call names it.
    pub(super) fn close_late_borrows(&mut self) {
        let flows = std::mem::take(&mut self.answer_flows);
        let mut grown = true;
        while grown {
            grown = false;
            for f in &flows {
                let mut deps = self.data.def(f.caller).returned().depend();
                let had = deps.len();
                let mut reached = vec![0];
                let mut i = 0;
                while let Some(&at) = reached.get(i) {
                    i += 1;
                    for &(from, to, when) in &f.edges {
                        if from == at
                            && !reached.contains(&to)
                            && when.is_none_or(|(c, a)| {
                                self.data.def(c).returned().depend().contains(&a)
                            })
                        {
                            reached.push(to);
                        }
                    }
                }
                for &(step, param) in &f.params {
                    if reached.contains(&step) && !deps.contains(&param) {
                        deps.push(param);
                    }
                }
                if deps.len() > had {
                    let returned = self
                        .data
                        .def(f.caller)
                        .returned()
                        .with_deps(&Deps::attrs(deps));
                    self.data.def_mut(f.caller).returned = returned;
                    grown = true;
                }
            }
        }
    }

    /// `LOFT_STATE_TRACE`'s `flow` line: the steps of one kept answer, `from>to`, a step a call
    /// takes named with the callee and the argument it answers.
    fn trace_answer_flow(&self, flow: &AnswerFlow) {
        if !self.state_trace_on() {
            return;
        }
        let params: Vec<String> = flow
            .params
            .iter()
            .map(|(s, a)| format!("{s}={a}"))
            .collect();
        let edges: Vec<String> = flow
            .edges
            .iter()
            .map(|(from, to, when)| match when {
                Some((c, a)) => format!("{from}>{to}@{}.{a}", self.data.def(*c).name()),
                None => format!("{from}>{to}"),
            })
            .collect();
        eprintln!(
            "state 1 flow {} params [{}] edges [{}]",
            self.data.def(flow.caller).name(),
            params.join(","),
            edges.join(",")
        );
    }
}
