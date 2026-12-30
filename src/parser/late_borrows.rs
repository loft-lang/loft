// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-O-Borrow-Final` (loft#3582) — the parameters a function answers by way of a call pass 1
//! read before its callee was settled.
//!
//! A function's return borrows a parameter when a function it calls answers what it was handed.
//! In a circle of calls one member is read before another, so the borrow that comes through the
//! later one is missing from the first, and a caller lowered above it takes a view of its own
//! record for a fresh one: it copies the answer and frees it.  Pass 1 therefore notes each
//! parameter a body hands on, and between the passes the returns are closed over those notes.
//! A borrow too many is safe: the return is then its buffer or a view, which a caller asks
//! already.

use super::Parser;
use crate::data::{DefType, Deps, Type, Value};

/// Parameter `param` of `caller`, or a view into it, handed to a callee as its argument `at`.
pub(crate) struct HandedParam {
    caller: u32,
    param: u16,
    /// The callee, or `u32::MAX` for a name no definition held yet: then `name` in `source`.
    callee: u32,
    source: u16,
    name: String,
    at: u16,
}

/// Can a value of this type be a view of a record or a collection somebody else owns?
fn may_view(tp: &Type) -> bool {
    match tp.base() {
        Type::Text(_) | Type::Function(..) => false,
        Type::Tuple(elems) => elems.iter().any(may_view),
        Type::RefVar(inner) => may_view(inner),
        Type::Enum(_, is_ref, _) => *is_ref,
        t => {
            matches!(
                t,
                Type::Reference(..)
                    | Type::Vector(..)
                    | Type::Sorted(..)
                    | Type::Hash(..)
                    | Type::Index(..)
                    | Type::Radix(..)
                    | Type::Trie(..)
            )
        }
    }
}

impl Parser {
    /// Pass 1 read a call to `callee` (`name` in `source`) with `args` of `types`: note each
    /// parameter of the body being read that it hands on.
    pub(super) fn note_handed_params(
        &mut self,
        callee: u32,
        source: u16,
        name: &str,
        args: &[Value],
        types: &[Type],
    ) {
        if self.context == u32::MAX || !crate::keys::late_borrows() {
            return;
        }
        for (at, (arg, tp)) in args.iter().zip(types).enumerate() {
            if !may_view(tp) {
                continue;
            }
            for param in self.viewed_params(arg, tp) {
                self.handed_params.push(HandedParam {
                    caller: self.context,
                    param,
                    callee,
                    source,
                    name: if callee == u32::MAX {
                        format!("n_{name}")
                    } else {
                        String::new()
                    },
                    at: at as u16,
                });
            }
        }
    }

    /// The parameters of the body being read that `arg`, of type `tp`, is or looks into.
    fn viewed_params(&self, arg: &Value, tp: &Type) -> Vec<u16> {
        let mut seen: Vec<u16> = tp.depend();
        if let Value::Var(v) = arg.unspan()
            && !seen.contains(v)
        {
            seen.push(*v);
        }
        let attrs = &self.data.def(self.context).attr_names;
        let mut out = Vec::new();
        let mut i = 0;
        while let Some(&v) = seen.get(i) {
            i += 1;
            if v >= self.vars.count() {
                continue;
            }
            if let Some(&a) = attrs.get(self.vars.name(v)) {
                out.push(a as u16);
                continue;
            }
            for d in self.vars.tp(v).depend() {
                if !seen.contains(&d) {
                    seen.push(d);
                }
            }
        }
        out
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
        let deps = def.returned().depend();
        let hidden = |&a: &u16| attrs.get(a as usize).is_none_or(|a| a.hidden);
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

    /// Between the passes, once every buffer is reserved: [`Self::settle_list_return`] of all.
    pub(super) fn settle_list_returns(&mut self) {
        for d in 0..self.data.definitions() {
            self.settle_list_return(d);
        }
    }

    /// Between the passes: every return that may be a parameter by way of a call names it.
    pub(super) fn close_late_borrows(&mut self) {
        let handed = std::mem::take(&mut self.handed_params);
        // (caller, its parameter, callee, the callee's argument)
        let mut edges: Vec<(u32, u16, u32, u16)> = Vec::new();
        for h in &handed {
            if !may_view(self.data.def(h.caller).returned()) {
                continue;
            }
            for c in self.handed_to(h) {
                if matches!(self.data.def_type(c), DefType::Function)
                    && may_view(self.data.def(c).returned())
                {
                    edges.push((h.caller, h.param, c, h.at));
                }
            }
        }
        let mut grown = true;
        while grown {
            grown = false;
            for &(caller, param, callee, at) in &edges {
                if !self.data.def(callee).returned().depend().contains(&at) {
                    continue;
                }
                let mut deps = self.data.def(caller).returned().depend();
                if deps.contains(&param) {
                    continue;
                }
                deps.push(param);
                let returned = self
                    .data
                    .def(caller)
                    .returned()
                    .with_deps(&Deps::attrs(deps));
                self.data.def_mut(caller).returned = returned;
                grown = true;
            }
        }
    }

    /// The definitions the call of `h` may reach, now that every one is declared.
    fn handed_to(&self, h: &HandedParam) -> Vec<u32> {
        if h.callee != u32::MAX {
            return vec![h.callee];
        }
        let source = if h.source == u16::MAX {
            self.data.def(h.caller).source
        } else {
            h.source
        };
        let mut d = self.data.source_nr(source, &h.name);
        if d == u32::MAX {
            d = self.data.def_nr(&h.name);
        }
        if d == u32::MAX {
            self.data
                .overload_routines(h.name.strip_prefix("n_").unwrap_or(&h.name))
        } else {
            vec![d]
        }
    }
}
