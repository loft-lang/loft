// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! @I60 — Which binding a closure's capture means, where one name is bound more than once.
//!
//! `@FR-B-Scope` — a bind after its name's block ended starts a new binding, and at another type
//! it is a variable of its own (`q#400021`) under the same spelling.  A closure captures by
//! spelling, and the list of locals a closure writes (`Definition::scalars_to_box`) holds
//! spellings, so with two variables under one the cell went to the first: the closure then wrote
//! a cell the captured variable never had (loft#3017).  These are the facts that say which
//! variable is meant, filled in pass 1 where each closure ends and its spelling still names it.

use super::Parser;
use crate::parser::vectors::boxed_cell_def;
use crate::variables::{Function, VarName};
use std::collections::{BTreeSet, HashMap, HashSet};

/// See the module text.  Pass 1 fills it, pass 2 reads it.
#[derive(Default)]
pub(crate) struct CaptureBindings {
    /// `(lambda, spelling)` — the definition that holds the captured variable, and its number.
    of: HashMap<(u32, String), (u32, u16)>,
    /// The keys of `of` whose lambda captures through the record of a lambda around it, so that
    /// the variable is not one of the body it is written in.
    through: HashSet<(u32, String)>,
    /// `(definition, spelling)` — the variables of that spelling a closure writes.
    written: HashMap<(u32, String), BTreeSet<u16>>,
    /// `(definition, line, column)` of a bound name — the variable the bind was split off to.
    split_at: HashMap<(u32, u32, u32), u16>,
}

impl CaptureBindings {
    /// Do the closures of `parent` that write `name` write the variable `v`?  Yes where nothing
    /// is recorded: the name then has one binding.
    pub(crate) fn writes(&self, parent: u32, name: &str, v: u16) -> bool {
        self.written
            .get(&(parent, name.to_string()))
            .is_none_or(|s| s.contains(&v))
    }

    /// Is `v` recorded as written by a closure of `parent`, under whatever spelling?
    pub(crate) fn is_written(&self, parent: u32, v: u16) -> bool {
        self.written
            .iter()
            .any(|((d, _), s)| *d == parent && s.contains(&v))
    }

    /// The variable of `parent` that `lambda` captures as `name`, where that is recorded.
    pub(crate) fn captured(&self, parent: u32, lambda: u32, name: &str) -> Option<u16> {
        self.of
            .get(&(lambda, name.to_string()))
            .filter(|(d, _)| *d == parent)
            .map(|(_, v)| *v)
    }

    /// Does `lambda` capture, as `name`, a variable of `parent` that a closure writes?
    pub(crate) fn captures_written(&self, parent: u32, lambda: u32, name: &str) -> bool {
        self.captured(parent, lambda, name)
            .is_none_or(|v| self.writes(parent, name, v))
    }

    /// The variables `name` boxes in `parent`: the ones a closure writes, and where none is
    /// recorded `now`, what the spelling names.  A parameter whose name passed to a local of its
    /// own (`promote_text_param`) is that local.
    pub(crate) fn boxed(&self, parent: u32, name: &str, now: u16, vars: &Function) -> Vec<u16> {
        let Some(set) = self.written.get(&(parent, name.to_string())) else {
            return vec![now];
        };
        let promoted = vars.promoted_text_args();
        set.iter()
            .map(|&v| if promoted.contains(&(now, v)) { now } else { v })
            .collect()
    }
}

impl CaptureBindings {
    /// The author's name `old` had passed to the new local `new` (`withdraw_written_text_buffer`).
    pub(crate) fn moved(&mut self, parent: u32, old: u16, new: u16) {
        for ((d, _), s) in &mut self.written {
            if *d == parent && s.remove(&old) {
                s.insert(new);
            }
        }
        for at in self.of.values_mut() {
            if *at == (parent, old) {
                at.1 = new;
            }
        }
    }
}

impl Parser {
    /// Pass 1, where `lambda` ends and `outer`, the table of the body around it, still has each
    /// captured spelling naming the variable that was captured.
    pub(crate) fn note_capture_bindings(&mut self, lambda: u32, parent: u32, outer: &Function) {
        if !self.first_pass || parent == u32::MAX {
            return;
        }
        let nested = self.lambdas_within(lambda);
        for (name, _) in &self.captured_names {
            if self.capture_owner.get(name).is_some_and(|d| *d != parent) {
                continue;
            }
            let v = outer.var(VarName::written(name));
            if v == u16::MAX {
                continue;
            }
            for d in std::iter::once(lambda).chain(nested.iter().copied()) {
                let key = (d, name.clone());
                if d != lambda && !self.capture_bindings.of.contains_key(&key) {
                    self.capture_bindings.through.insert(key.clone());
                }
                self.capture_bindings.of.entry(key).or_insert((parent, v));
            }
            let written = self.data.def(lambda).mutated_captures().contains(name)
                || self
                    .relayed_capture_writes
                    .get(&lambda)
                    .is_some_and(|r| r.contains(name));
            if written && self.data.def(parent).scalars_to_box().contains(name) {
                self.capture_bindings
                    .written
                    .entry((parent, name.clone()))
                    .or_default()
                    .insert(v);
            }
        }
    }

    /// The lambdas nested in `lambda`, at any depth.
    fn lambdas_within(&self, lambda: u32) -> Vec<u32> {
        let mut out: Vec<u32> = Vec::new();
        let mut todo = vec![lambda];
        while let Some(d) = todo.pop() {
            for &n in self.fn_lambdas.get(&d).into_iter().flatten() {
                if !out.contains(&n) {
                    out.push(n);
                    todo.push(n);
                }
            }
        }
        out
    }

    /// The variable of the body being parsed that `lambda`, a lambda of that body, captures as
    /// `name`.  Three are asked by the spelling: a capture through the record of a lambda around
    /// it, which is no variable of this body; a parameter, whose name a written capture passes
    /// to a local of its own; and an unrecorded name, which has one variable.
    pub(crate) fn captured_here(&self, lambda: u32, name: &str) -> u16 {
        let key = (lambda, name.to_string());
        match self.capture_bindings.of.get(&key) {
            Some((_, v))
                if !self.capture_bindings.through.contains(&key)
                    && *v < self.vars.count()
                    && !self.vars.is_argument(*v) =>
            {
                *v
            }
            _ => self.vars.var(VarName::written(name)),
        }
    }

    /// `(G-Mono)` — the instance `inst` of the template lambda `lambda`, made for the body
    /// `owner`, captures what the template's does: the table of a generic's instance is its
    /// template's, number for number.
    pub(crate) fn instance_captures(&mut self, lambda: u32, inst: u32, owner: u32) {
        let b = &mut self.capture_bindings;
        let held: Vec<(String, u16)> =
            b.of.iter()
                .filter(|((l, _), _)| *l == lambda)
                .map(|((_, n), (_, v))| (n.clone(), *v))
                .collect();
        for (name, v) in held {
            if b.through.contains(&(lambda, name.clone())) {
                b.through.insert((inst, name.clone()));
            }
            b.of.insert((inst, name), (owner, v));
        }
    }

    /// Pass 1: the bind of the name at `at` was split off to the variable `v`.
    pub(crate) fn note_split_bind(&mut self, at: Option<(u32, u32)>, v: u16) {
        if self.first_pass
            && v != u16::MAX
            && let Some((line, pos)) = at
        {
            self.capture_bindings
                .split_at
                .insert((self.context, line, pos), v);
        }
    }

    /// Pass 2: where pass 1 split the bind of `name` at `at` off and either variable is held in a
    /// cell, the spelling names the new one from here, BEFORE the target is read.  A cell is
    /// written through its read, so the assignment cannot change its target afterwards as it
    /// does for a plain local (`rebind_after_block`).
    pub(crate) fn enter_split_bind(&mut self, name: &str, at: (u32, u32)) {
        if self.first_pass {
            return;
        }
        let Some(&v) = self
            .capture_bindings
            .split_at
            .get(&(self.context, at.0, at.1))
        else {
            return;
        };
        let old = self.vars.var(VarName::written(name));
        let celled =
            |v: u16| v != u16::MAX && boxed_cell_def(self.vars.tp(v), &self.data).is_some();
        if old == v || !(celled(v) || celled(old)) {
            return;
        }
        self.vars.set_name(VarName::written(name), v);
        if let Some(frame) = self.block_rebinds.last_mut() {
            frame.push((name.to_string(), old));
        }
    }
}
