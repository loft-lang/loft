// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! `@FR-F-Order` (@PLN251 R1, R2) — which bodies' facts a walk may read, kept on [`Data`] so
//! that the parser and the analyses it calls with `&Data` ask the same rule.
//!
//! A walk of one body may read the declarations, its own body, and the facts of other bodies
//! that are FINAL.  A body's facts are final once its walk in this pass has ended, or when its
//! unit was read before this one (the standard library for a program, an earlier file of the
//! standard library for a later one).  A body in ANOTHER file of the reader's `use` cycle is
//! never final for it: which of two files that use each other is walked first depends on which
//! one the program reached first, and a build of one of them alone places the other from its
//! header.  The files of a cycle are one group to each other (design.md § The group rule), so
//! their units are the same in every build and every entry order (@PLN249's gate).  The parser asks through `Parser::row_of`; an analysis
//! that reads another body's `code`, `variables` or return calls [`Data::trace_row_read`], which
//! under `LOFT_TRACE_ROWS=1` names each read of a body that is not final yet — the count R2
//! drives to zero.

use crate::data::Data;
use std::collections::{HashMap, HashSet};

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

/// The walks that have ended, per pass, and where the unit being parsed starts.
#[derive(Clone, Default)]
pub(crate) struct Rows {
    /// `(first_pass, d)` for every body whose walk in that pass has ended.
    pub(crate) walked: HashSet<(bool, u32)>,
    /// The first definition of the unit being parsed: every one below it is an earlier unit's.
    pub(crate) unit_first_def: u32,
    /// Each source in a `use` cycle of two or more files, with the cycle's smallest source:
    /// two sources with the same entry use each other, directly or through others.  Set once
    /// the header sweep has read every file's `use`s ([`Data::settle_use_cycles`]).
    pub(crate) cycle: HashMap<u16, u16>,
    /// For `LOFT_TRACE_ROWS` only: `(the body walked, first pass, the standard library)` while
    /// a body's walk is open, so an analysis handed `&Data` can name its reader.
    pub(crate) reading: Option<(u32, bool, bool)>,
    /// For `LOFT_TRACE_ROWS` only: the reads found since the outermost open walk began, printed
    /// once each, sorted, when it closes — so the report does not depend on when an analysis
    /// asks, or how often.
    pub(crate) found: crate::data::PassCell<std::collections::BTreeSet<String>>,
}

impl Data {
    /// May the walk of `context` (in the first pass or not; reading the standard library or a
    /// program) read the facts body `d` fills?
    pub(crate) fn row(&self, d: u32, context: u32, first_pass: bool, default: bool) -> Row {
        self.row_after(d, context, first_pass, default, true)
    }

    /// [`Data::row`], with the walks that have ended counted (`walked`) or not: without them a
    /// body is `Final` only for a reason the walk order cannot change.
    fn row_after(
        &self,
        d: u32,
        context: u32,
        first_pass: bool,
        default: bool,
        walked: bool,
    ) -> Row {
        if (d as usize) >= self.definitions.len() {
            Row::Late
        } else if Data::is_bound_stub_name(self.def(d).name())
            // A bound holder's method stub, an operator or a `#rust` function: a declaration
            // that never gets a loft body, so it has no row to fill (`is_native_callee`
            // counts a body still ahead of this walk as one).
            || self.is_native_callee(d)
            || (!default && self.def(d).is_stdlib())
            || (!self.cycle_peer(d, context)
                && (d < self.rows.unit_first_def
                    || (walked && self.rows.walked.contains(&(first_pass, d)))))
        {
            Row::Final
        } else if d == context {
            Row::Group
        } else {
            Row::Late
        }
    }

    /// Is body `d` in another file of the `use` cycle the walk of `context` is in?
    pub(crate) fn cycle_peer(&self, d: u32, context: u32) -> bool {
        if (context as usize) >= self.definitions.len() {
            return false;
        }
        let (a, b) = (self.def(d).source, self.def(context).source);
        a != b
            && self
                .rows
                .cycle
                .get(&a)
                .is_some_and(|c| self.rows.cycle.get(&b) == Some(c))
    }

    /// The header sweep has read every file's `use`s: note each source in a cycle of two or
    /// more files that use each other, for [`Self::cycle_peer`].
    pub(crate) fn settle_use_cycles(&mut self) {
        let mut sources: Vec<u16> = self.definitions.iter().map(|d| d.source).collect();
        sources.sort_unstable();
        sources.dedup();
        let uses: HashMap<u16, Vec<u16>> =
            sources.iter().map(|s| (*s, self.uses_of(*s))).collect();
        let reach = |from: u16| -> HashSet<u16> {
            let mut seen = HashSet::new();
            let mut todo = vec![from];
            while let Some(s) = todo.pop() {
                for n in uses.get(&s).into_iter().flatten() {
                    if seen.insert(*n) {
                        todo.push(*n);
                    }
                }
            }
            seen
        };
        let reached: HashMap<u16, HashSet<u16>> = sources.iter().map(|s| (*s, reach(*s))).collect();
        let mut cycle = HashMap::new();
        for s in &sources {
            let peers: Vec<u16> = sources
                .iter()
                .copied()
                .filter(|t| t != s && reached[s].contains(t) && reached[t].contains(s))
                .collect();
            if let Some(least) = peers.iter().copied().min() {
                cycle.insert(*s, least.min(*s));
            }
        }
        self.rows.cycle = cycle;
    }

    /// `LOFT_TRACE_ROWS=1`: report that `site` reads `column` of body `d`, when a walk is open
    /// and `d`'s row is not final for it.  A read of the walked body's own row is no finding.
    /// `LOFT_TRACE_ROWS=all` reports the reads of a body that is final only because its walk
    /// ended before this one too: the reads another walk order could make late.
    pub(crate) fn trace_row_read(&self, d: u32, column: &str, site: &str) {
        let Some(all) = crate::env_once!(@value Option<bool>,
            std::env::var("LOFT_TRACE_ROWS").ok().map(|v| v == "all"))
        else {
            return;
        };
        let Some((reader, first_pass, default)) = self.rows.reading else {
            return;
        };
        // `all` asks about the program: the standard library's own walk is no part of it.
        if d == reader || (d as usize) >= self.definitions.len() || (*all && default) {
            return;
        }
        if self.row_after(d, reader, first_pass, default, !all) != Row::Final {
            let line = format!(
                "rows {} {} reads {} {} at {}",
                if first_pass { "first" } else { "final" },
                self.def(reader).name(),
                self.def(d).name(),
                column,
                site
            );
            self.rows.found.with(|found| found.insert(line));
        }
    }

    /// The outermost walk has closed: print what [`Data::trace_row_read`] found in it.
    pub(crate) fn trace_rows_flush(&self) {
        for line in self.rows.found.with(std::mem::take) {
            eprintln!("{line}");
        }
    }
}
