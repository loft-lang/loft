// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! `@FR-F-Order` (@PLN251 R1) — the one reader of another body's facts.
//!
//! A walk of one body may read the declarations, its own body, and the facts of other bodies
//! that are FINAL.  A body's facts are final once its walk in this pass has ended, or when its
//! unit was read before this one (the standard library for a program, an earlier file of the
//! standard library for a later one).  Every site that reads
//! a fact a body fills — a callee's parameter writes, its return's dependencies, its purity —
//! asks [`Parser::row_of`] whether it may, so "may I read this yet?" has one answer.
//!
//! While R1 moves the sites, each site still decides by its own test, and
//! [`Parser::row_checked`] compares that test with `row_of`: `LOFT_ROW_CHECK=1` prints each
//! disagreement, which is a site whose test and the invariant answer otherwise.

use super::Parser;

/// What a walk may take of another body's facts (@PLN251 design.md § One reader).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Row {
    /// The body's walk in this pass has ended, or its unit was read before: final.
    Final,
    /// The reader's own body: read by its declaration and its lookahead row.
    Group,
    /// Neither: the body is walked later in this pass, so what it filled is the last pass's.
    Late,
}

fn row_check() -> bool {
    crate::env_once!(std::env::var_os("LOFT_ROW_CHECK").is_some())
}

/// `LOFT_ROW_USE=1`: each site takes [`Parser::row_of`]'s answer instead of its own test — the
/// measurement of what moving the sites changes, before they move.
fn row_use() -> bool {
    crate::env_once!(std::env::var_os("LOFT_ROW_USE").is_some())
}

impl Parser {
    /// May the walk of `self.context` read the facts body `d` fills?
    pub(crate) fn row_of(&self, d: u32) -> Row {
        // A body's own row is final once its walk has ended, and `Group` while it is walked.
        if (d as usize) >= self.data.definitions.len() {
            Row::Late
        } else if d < self.unit_first_def
            // A bound holder's method stub is a declaration that never gets a body.
            || crate::data::Data::is_bound_stub_name(self.data.def(d).name())
            || self.walked.contains(&(self.first_pass, d))
            || (!self.default && self.data.def(d).is_stdlib())
        {
            Row::Final
        } else if d == self.context {
            Row::Group
        } else {
            Row::Late
        }
    }

    /// `today`, the answer of `site`'s own test to "is `d`'s row final?", returned as it is;
    /// under `LOFT_ROW_CHECK=1` a disagreement with [`Self::row_of`] is printed.
    pub(crate) fn row_checked(&self, site: &'static str, d: u32, today: bool) -> bool {
        if row_check() {
            let row = self.row_of(d);
            if (row == Row::Final) != today {
                let name = |n: u32| {
                    if (n as usize) < self.data.definitions.len() {
                        self.data.def(n).name.clone()
                    } else {
                        format!("#{n}")
                    }
                };
                eprintln!(
                    "row-check {site} pass={} reader={} callee={} today={} row={row:?}",
                    if self.first_pass { 1 } else { 2 },
                    name(self.context),
                    name(d),
                    if today { "final" } else { "open" }
                );
            }
        }
        if row_use() {
            return self.row_of(d) == Row::Final;
        }
        today
    }

    /// Generic instance `d` was filled from template `g`'s body: its row is final when the
    /// template's is, as its body is made at once from the template's.
    pub(crate) fn row_instance(&mut self, d: u32, g: u32) {
        if self.row_of(g) == Row::Final || self.data.final_templates.contains(&g) {
            self.walked.insert((self.first_pass, d));
        }
    }

    /// The walk of `self.context` in this pass has ended: its facts are final for the walks
    /// after it in this pass.
    pub(crate) fn row_walked(&mut self) {
        if self.context != u32::MAX {
            self.walked.insert((self.first_pass, self.context));
        }
    }
}
