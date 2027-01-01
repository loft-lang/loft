// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! What the view walk notes about the captures of a pattern (`@FR-P-Cap-View`): which ones a
//! statement ends, which a closure or a linked group still reads, and which writes through one
//! move the list it was found in (`@FR-E-Place`).  What becomes of them is
//! `scopes::capture_keep` and `scopes::capture_writes`.
use super::{Disturbance, DisturbedParams, RemovedParams, ViewCause, ViewState, ViewWalk};
use crate::data::{Data, Value};
use crate::variables::Function;

impl ViewWalk<'_> {
    /// The writes of `code` through a capture, with what moves the capture's place in each.
    pub(in crate::scopes) fn capture_writes(
        code: &Value,
        function: &Function,
        data: &Data,
        removed: &RemovedParams,
        disturbed: Option<&DisturbedParams>,
        database: &crate::database::Stores,
        start_line: u32,
    ) -> crate::scopes::capture_writes::Beside {
        let mut walk = Self::start(
            code,
            function,
            data,
            Some(removed),
            disturbed,
            Some(database),
            start_line,
            &[],
            None,
            true,
        );
        walk.keeps = Some(crate::scopes::capture_keep::CaptureKeeps::default());
        walk.through.collect();
        walk.walk_block(std::slice::from_ref(code));
        walk.through
    }

    /// The captures shaken before a statement, taken out so [`Self::captures_shaken`] sees which
    /// ones the statement itself ends.
    pub(super) fn captures_before(&mut self) -> Vec<(u16, Disturbance)> {
        if self.keeps.is_none() {
            return Vec::new();
        }
        let held: Vec<u16> = self
            .shaken
            .keys()
            .copied()
            .filter(|&v| crate::scopes::capture_keep::ends_with_its_place(self.function, v))
            .collect();
        held.into_iter()
            .filter_map(|v| self.shaken.remove(&v).map(|d| (v, d)))
            .collect()
    }

    /// `@FR-P-Cap-View` — does `stmt` bind the capture `v` before every read it makes of it?
    /// Then `v` views nothing that an earlier turn of a loop ended, and in front of `stmt` there
    /// is nothing to copy (`LOFT_NO_CAPTURE_BOUND_WITHIN=1`).
    pub(super) fn capture_bound_within(&self, stmt: &Value, v: u16) -> bool {
        !crate::env_once!(std::env::var_os("LOFT_NO_CAPTURE_BOUND_WITHIN").is_some())
            && crate::scopes::capture_keep::ends_with_its_place(self.function, v)
            && crate::scopes::capture_keep::binds_before_reads(stmt, v)
    }

    /// Note the captures a closure `stmt` builds holds.
    pub(super) fn note_captures_built(&mut self, stmt: &Value) {
        if self.keeps.is_none() {
            return;
        }
        let mut held: Vec<u16> = Vec::new();
        if stmt.any_node(
            &mut |n| matches!(n, Value::Var(v) if self.function.label(*v).starts_with("___clos")),
        ) {
            stmt.walk(&mut |n| {
                if let Value::Var(v) = n
                    && !held.contains(v)
                    && self.function.is_captured(*v)
                    && crate::scopes::capture_keep::views_a_place(self.function, *v)
                {
                    held.push(*v);
                }
            });
        }
        held.retain(|v| !self.capture_bound_within(stmt, *v));
        if let Some(keeps) = self.keeps.as_mut() {
            for v in held {
                keeps.build(v);
            }
        }
    }

    /// Note the appends to a linked group `stmt` makes through a capture that may have ended.
    pub(super) fn note_group_appends(&mut self, stmt: &Value) {
        let Some(keeps) = self.keeps.as_mut() else {
            return;
        };
        if self.function.group_write_views.is_empty() {
            return;
        }
        stmt.walk(&mut |n| {
            if let Some((v, opens)) =
                crate::scopes::capture_keep::group_append(n, self.function, self.data)
            {
                keeps.read(v);
                keeps.append(v, std::ptr::from_ref(n), opens);
            }
        });
    }

    /// Note the captures the statement at hand ended, and put back what was shaken before it.
    pub(super) fn captures_shaken(&mut self, before: Vec<(u16, Disturbance)>) {
        let Some(keeps) = self.keeps.as_mut() else {
            return;
        };
        for (&v, d) in &self.shaken {
            if d.provisional == 0
                && crate::scopes::capture_keep::ends_with_its_place(self.function, v)
            {
                keeps.end(v);
            }
        }
        for (v, d) in before {
            self.shaken.entry(v).or_insert(d);
        }
    }

    /// The captures `stmt` writes through are as they were in front of it, but for one a move in
    /// `stmt` itself ends.
    pub(super) fn keep_written(&mut self, stmt: &Value, written: Vec<ViewState>) {
        for state in written {
            let (view, before, _) = state;
            let by = self.shaken.get(&view).filter(|_| before.is_none());
            let grown = by.is_some_and(|d| d.cause == ViewCause::Grown);
            let node = std::ptr::from_ref(stmt.unspan());
            if by.is_none() || !(self.through).moves(node, view, grown, self.keeps.as_ref()) {
                self.restore_states(std::iter::once(state));
            }
        }
    }
}
