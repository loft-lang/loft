// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! Named arguments of a call of an overload set (`@FR-Disp-Applicable`, loft#3462): a name is part
//! of what the call says, so a definition without a parameter of that name does not take it, and
//! each argument is held against the parameter it names.  `f(1, c: 4)` reaches
//! `f(a: integer, c: float)` beside `f(a: integer, b: integer)`.
//!
//! [`Parser::place_named`] puts the arguments in the order of the parameters, a skipped parameter
//! marked [`GAP`], and the ordinary selection runs over the definitions that have the names there
//! ([`Parser::placed_as`]).

use super::dispatch::{Rank, Selection};
use super::{Parser, Type, Value};
use crate::data::{DefType, Position};
use crate::diagnostics::{Level, diagnostic_format};

/// The name of a parameter the call left out: no parameter is called so.
pub(super) const GAP: &str = "=";

/// The arguments of a call in the order of the parameters; a [`GAP`] has no value yet.
pub(super) struct Placed {
    pub(super) list: Vec<Value>,
    pub(super) types: Vec<Type>,
    pub(super) names: Vec<String>,
}

pub(super) enum Named {
    /// The name has no overload set: the one definition it has takes the names itself.
    Apart,
    /// No definition takes the names, or no one of them the types: reported.
    Refused,
    Placed(Placed),
}

impl Parser {
    pub(super) fn is_named_gap(&self, i: usize) -> bool {
        self.placed_names.get(i).is_some_and(|n| n == GAP)
    }

    /// Has definition `d` each named argument's parameter where the argument was put, and a
    /// default for each parameter the call left out?
    pub(super) fn placed_as(&self, d: u32) -> bool {
        if self.placed_names.is_empty() || d == u32::MAX {
            return true;
        }
        let params: Vec<_> = self
            .data
            .def(d)
            .attributes
            .iter()
            .filter(|p| !p.hidden)
            .collect();
        self.placed_names.iter().enumerate().all(|(i, n)| {
            n.is_empty()
                || params.get(i).is_some_and(|p| {
                    if n == GAP {
                        p.value != Value::Null
                    } else {
                        p.name == *n
                    }
                })
        })
    }

    /// What the names add to the spelling a dispatcher is kept under: a call that gives names
    /// chooses between other definitions than the one by position.
    pub(super) fn by_names(&self) -> String {
        if self.placed_names.is_empty() {
            return String::new();
        }
        let names: Vec<&str> = self
            .placed_names
            .iter()
            .map(|n| if n == GAP { "0" } else { n.as_str() })
            .collect();
        format!("#by#{}", names.join("#"))
    }

    /// The names [`Self::by_names`] put behind `spelling`, taken up again; the spelling without them.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn take_by_names<'a>(&mut self, spelling: &'a str) -> &'a str {
        self.placed_names.clear();
        let Some((bare, names)) = spelling.split_once("#by#") else {
            return spelling;
        };
        // (`__w<n>` numbers a dispatcher built again.)
        let names = names
            .rsplit_once("__w")
            .filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            .map_or(names, |(n, _)| n);
        self.placed_names = names
            .split('#')
            .map(|n| if n == "0" { GAP } else { n }.to_string())
            .collect();
        bare
    }

    /// Which parameter of `d` each argument goes to, `given` of them by position; `None` where
    /// `d` lacks a name, or the call gave it by position already.  `whole` asks for a default on
    /// every parameter left out too.
    fn named_places(
        &self,
        d: u32,
        given: usize,
        names: &[&str],
        whole: bool,
    ) -> Option<Vec<usize>> {
        let attrs = self.data.def(d).attributes();
        let mut slots: Vec<usize> = (0..given).collect();
        for n in names {
            let at = self.data.attr(d, n);
            if at == usize::MAX || slots.contains(&at) {
                return None;
            }
            slots.push(at);
        }
        let fits = slots
            .iter()
            .all(|&s| attrs.get(s).is_some_and(|a| !a.hidden))
            && (!whole
                || attrs
                    .iter()
                    .enumerate()
                    .all(|(i, a)| a.hidden || slots.contains(&i) || a.value != Value::Null));
        fits.then_some(slots)
    }

    /// The definition whose parameter `name` types the argument being read (a short lambda, a
    /// bare variant): any that takes the names so far, where they agree about that parameter, or
    /// `u32::MAX`.  `None` where no definition of an overload set takes them.
    pub(super) fn named_hint(
        &self,
        source: u16,
        called: &str,
        given: usize,
        named: &[(String, Value, Type)],
        name: &str,
    ) -> Option<u32> {
        let set = self.data.source_nr(source, called);
        if set == u32::MAX || self.data.def_type(set) != DefType::Dynamic {
            return None;
        }
        let by_name: Vec<&str> = named
            .iter()
            .map(|(n, _, _)| n.as_str())
            .chain([name])
            .collect();
        let mut found: Option<(u32, Type)> = None;
        for a in &self.data.def(set).attributes {
            let Type::Routine(r) = a.typedef.base() else {
                continue;
            };
            let Some(at) = self
                .named_places(*r, given, &by_name, false)
                .and_then(|s| s.last().copied())
            else {
                continue;
            };
            let tp = self.data.attr_type(*r, at);
            match &found {
                None => found = Some((*r, tp)),
                Some((_, other)) if *other == tp => {}
                Some(_) => return Some(u32::MAX),
            }
        }
        found.map(|(d, _)| d)
    }

    /// Puts the arguments of a call of `called` in the order of the parameters.
    pub(super) fn place_named(
        &mut self,
        source: u16,
        called: &str,
        own_only: bool,
        (list, types): (&[Value], &[Type]),
        named: &[(String, Value, Type)],
        at: Option<&Position>,
    ) -> Named {
        let set = self.data.source_nr(source, called);
        if set == u32::MAX || self.data.def_type(set) != DefType::Dynamic {
            return Named::Apart;
        }
        for (i, (n, _, _)) in named.iter().enumerate() {
            if named[..i].iter().any(|(m, _, _)| m == n) {
                if !self.first_pass {
                    diagnostic!(self.lexer, Level::Error, "Duplicate named argument '{n}'");
                }
                return Named::Refused;
            }
        }
        let by_name: Vec<&str> = named.iter().map(|(n, _, _)| n.as_str()).collect();
        let mut all: Vec<Type> = types.to_vec();
        all.extend(named.iter().map(|(_, _, t)| t.clone()));
        let routed = self.data.routed_types(&all);
        let given = types.len();
        let mut fit: Vec<(u32, Vec<usize>)> = self
            .overload_members(source, called, &routed, own_only)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|d| {
                self.named_places(d, given, &by_name, true)
                    .map(|slots| (d, slots))
            })
            .collect();
        // The set need not hold the receiver's own one method (`Data::candidates`).
        if fit.is_empty()
            && given > 0
            && let Some(own) = self
                .data
                .candidates(source, called, &routed[0])
                .into_iter()
                .find_map(|d| {
                    self.named_places(d, given, &by_name, true)
                        .map(|slots| (d, slots))
                })
        {
            fit.push(own);
        }
        // As the call reads, for a refusal.
        let mut written = vec![String::new(); given];
        written.extend(by_name.iter().map(|n| (*n).to_string()));
        let chosen = if fit.is_empty() {
            self.refuse_named(called, &all, &Selection::NoneApplicable, at, written);
            None
        } else if self.one_shape(&fit) {
            Some(0)
        } else {
            self.nearest_named(called, &fit, &all, &routed, at, written)
        };
        let Some((d, slots)) = chosen.map(|i| fit[i].clone()) else {
            return Named::Refused;
        };
        let past_last = slots.iter().max().map_or(0, |m| m + 1);
        let mut placed = Placed {
            list: vec![Value::Null; past_last],
            types: vec![Type::Unknown(0); past_last],
            names: vec![GAP.to_string(); past_last],
        };
        let values = list.iter().chain(named.iter().map(|(_, v, _)| v));
        for (i, (s, v)) in slots.iter().zip(values).enumerate() {
            placed.list[*s] = v.clone();
            placed.types[*s] = all[i].clone();
            placed.names[*s] = if i < given {
                String::new()
            } else {
                by_name[i - given].to_string()
            };
        }
        // A call a variant decides is one of a function with a parameter for each argument, so
        // what was left out is filled in for it (`Parser::dynamic_dispatcher`).
        if placed.names.iter().any(|n| n == GAP) && self.by_variant(&fit, &routed) {
            self.add_defaults_to(d, past_last, &mut placed.list, &mut placed.types);
        }
        Named::Placed(placed)
    }

    /// Do all of `fit` put the arguments at the same parameters, with the same defaults between
    /// them?
    fn one_shape(&self, fit: &[(u32, Vec<usize>)]) -> bool {
        let (d, slots) = &fit[0];
        let last = slots.iter().max().copied().unwrap_or(0);
        let left_out = |d: u32, i: usize| self.data.def(d).attributes()[i].value.unspan().clone();
        fit[1..].iter().all(|(o, s)| {
            s == slots
                && (0..last).all(|i| slots.contains(&i) || left_out(*o, i) == left_out(*d, i))
        })
    }

    /// Does the run-time variant of an argument decide between `fit`?
    fn by_variant(&self, fit: &[(u32, Vec<usize>)], args: &[Type]) -> bool {
        args.iter().enumerate().any(|(i, t)| {
            self.decided_enum_of(t).is_some_and(|e| {
                fit.iter()
                    .any(|(d, s)| self.param_names_variant(*d, s[i], e))
            })
        })
    }

    /// The one of `fit` nearest to the arguments where the definitions put them at different
    /// parameters (`@FR-Disp-Specific`, asked of the arguments given).  Where a value's variant,
    /// or a type variable, decides which definition it is, there is no one order to hand the
    /// arguments on in.
    fn nearest_named(
        &mut self,
        called: &str,
        fit: &[(u32, Vec<usize>)],
        types: &[Type],
        routed: &[Type],
        at: Option<&Position>,
        written: Vec<String>,
    ) -> Option<usize> {
        if routed.iter().any(Type::is_unknown) {
            return None;
        }
        if self.by_variant(fit, routed) || routed.iter().any(|t| self.data.mentions_type_var(t)) {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "the named arguments of `{called}` stand at different places in its definitions, and which definition it is shows only later — give the arguments by position"
                );
            }
            return None;
        }
        let mut ranked: Vec<(u32, Vec<Rank>)> = Vec::new();
        for (d, slots) in fit {
            let last = slots.iter().max().map_or(0, |m| m + 1);
            let mut whole = vec![Type::Unknown(0); last];
            self.placed_names = vec![GAP.to_string(); last];
            for (i, s) in slots.iter().enumerate() {
                whole[*s] = routed[i].clone();
                self.placed_names[*s].clear();
            }
            let ranks = self.definition_ranks(*d, &whole);
            self.placed_names.clear();
            if let Some(r) = ranks {
                ranked.push((*d, slots.iter().map(|s| r[*s]).collect()));
            }
        }
        let place = |d: u32, i: usize| {
            fit.iter()
                .find(|(o, _)| *o == d)
                .map_or(i, |(_, slots)| slots[i])
        };
        match self.least(&ranked, &place) {
            Selection::One(d) => fit.iter().position(|(o, _)| *o == d),
            sel => {
                self.refuse_named(called, types, &sel, at, written);
                None
            }
        }
    }

    fn refuse_named(
        &mut self,
        called: &str,
        types: &[Type],
        sel: &Selection,
        at: Option<&Position>,
        written: Vec<String>,
    ) {
        if !self.first_pass {
            self.placed_names = written;
            self.report_selection(called, types, sel, at);
            self.placed_names.clear();
        }
    }
}
