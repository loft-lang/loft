// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR)

//! `@FR-F-Order` (@PLN251 R1) — the parser's door to the one reader of another body's facts
//! ([`crate::rows`]).  Every site that reads a fact a body fills — a callee's parameter writes,
//! its return's dependencies, its purity — asks [`Parser::row_of`] whether it may, so "may I
//! read this yet?" has one answer.

use super::Parser;
pub(crate) use crate::rows::Row;

impl Parser {
    /// May the walk of `self.context` read the facts body `d` fills?
    pub(crate) fn row_of(&self, d: u32) -> Row {
        let row = self
            .data
            .row(d, self.context, self.first_pass, self.default);
        // A function placed from its header is final, unless this pass's walk of the whole
        // program reads it after the body being read (@PLN249 B18): then it is late there.
        if row == Row::Final && self.read_later(d) {
            Row::Late
        } else {
            row
        }
    }

    /// Generic instance `d` was filled from template `g`'s body: its row is final when the
    /// template's is, as its body is made at once from the template's.
    pub(crate) fn row_instance(&mut self, d: u32, g: u32) {
        if self.row_of(g) == Row::Final || self.data.final_templates.contains(&g) {
            self.data.rows.walked.insert((self.first_pass, d));
        }
    }

    /// The walk of `self.context` in this pass has ended: its facts are final for the walks
    /// after it in this pass.
    pub(crate) fn row_walked(&mut self) {
        if self.context != u32::MAX {
            self.data
                .rows
                .walked
                .insert((self.first_pass, self.context));
        }
    }

    /// A body's walk opens: `LOFT_TRACE_ROWS` names its reader until [`Self::row_close`].
    pub(crate) fn row_open(&mut self) -> Option<(u32, bool, bool)> {
        let was = self.data.rows.reading;
        if self.context != u32::MAX {
            self.data.rows.reading = Some((self.context, self.first_pass, self.default));
        }
        was
    }

    /// The walk [`Self::row_open`] opened has ended: the enclosing walk reads again.
    pub(crate) fn row_close(&mut self, was: Option<(u32, bool, bool)>) {
        self.data.rows.reading = was;
        if was.is_none() {
            self.data.trace_rows_flush();
        }
    }
}
