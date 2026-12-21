// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR)

//! `@FR-F-Order` (@PLN251 R1, R2) — which bodies' facts a walk may read, kept on [`Data`] so
//! that the parser and the analyses it calls with `&Data` ask the same rule.
//!
//! A walk of one body may read the declarations, its own body, and the facts of other bodies
//! that are FINAL.  A body's facts are final once its walk in this pass has ended, or when its
//! unit was read before this one (the standard library for a program, an earlier file of the
//! standard library for a later one, a file placed from the header its own build wrote).  The parser asks through `Parser::row_of`; an analysis
//! that reads another body's `code`, `variables` or return calls [`Data::trace_row_read`], which
//! under `LOFT_TRACE_ROWS=1` names each read of a body that is not final yet — the count R2
//! drives to zero.

use crate::data::Data;
use std::collections::HashSet;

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
        } else if d < self.rows.unit_first_def
            // A bound holder's method stub, an operator or a `#rust` function: a declaration
            // that never gets a loft body, so it has no row to fill (`is_native_callee`
            // counts a body still ahead of this walk as one).
            || Data::is_bound_stub_name(self.def(d).name())
            || self.is_native_callee(d)
            // A function placed from its header: its unit was read in the build that wrote
            // the header, so every fact the header carries is that build's final one.
            || self.bodied_elsewhere.contains(&d)
            || (walked && self.rows.walked.contains(&(first_pass, d)))
            || (!default && self.def(d).is_stdlib())
        {
            Row::Final
        } else if d == context {
            Row::Group
        } else {
            Row::Late
        }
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
