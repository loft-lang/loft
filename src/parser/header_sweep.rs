// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! `@FR-F-Order` (@PLN250) — every body is read after every header.
//!
//! A program means the same whatever order its items are declared in.  Pass 1 used to read
//! each item whole, in file order, so a body read above a declaration it names met a name
//! with no type yet: an empty vector grown through a field of a struct declared further down
//! never learnt its element type.  So pass 1 walks the program twice.  The header sweep
//! declares every item of every file — a function's signature is read and its body stepped
//! over (`Lexer::skip_group`) — and the body sweep walks the same files in the same order,
//! steps over every item that is not a function, and reads each function's body into the
//! definition the header sweep made (`swept_fns`).  Pass 2 is unchanged.
//!
//! The standard library is parsed in one walk: nothing it declares names the program.
//! `LOFT_NO_HEADER_SWEEP=1` turns the sweep off, the first step of a bisect.

use super::Parser;
use crate::lexer::LexItem;
use crate::lexer::Position;

impl Parser {
    /// Does this walk make the definitions — pass 1, outside the body sweep?
    pub(super) fn declares(&self) -> bool {
        self.first_pass && self.header_sweep != 2
    }

    /// Is this walk the header sweep, which steps over every function body?
    pub(super) fn sweeping_headers(&self) -> bool {
        self.header_sweep == 1
    }

    /// Is this walk the body sweep, which reads bodies into definitions already made?
    pub(super) fn sweeping_bodies(&self) -> bool {
        self.header_sweep == 2
    }

    fn sweep_key(at: &Position) -> (String, u32, u32) {
        (at.file.to_string(), at.line, at.pos)
    }

    /// The header sweep declared function `d_nr` for the `fn` at `at`.
    pub(super) fn note_swept_fn(&mut self, at: &Position, d_nr: u32) {
        if self.sweeping_headers() && d_nr != u32::MAX {
            self.swept_fns.insert(Self::sweep_key(at), d_nr);
        }
    }

    /// The function the header sweep declared for the `fn` at `at`.
    pub(super) fn swept_fn(&self, at: &Position) -> u32 {
        self.swept_fns
            .get(&Self::sweep_key(at))
            .copied()
            .unwrap_or(u32::MAX)
    }

    /// Pass 1 over the program at `filename`: the header sweep, then the body sweep, each a
    /// whole walk of the files the program reaches; in one walk for the standard library or
    /// under `LOFT_NO_HEADER_SWEEP=1`.
    pub(super) fn first_pass_walks(&mut self, filename: &str, content: Option<&str>) {
        if self.default || crate::env_once!(std::env::var_os("LOFT_NO_HEADER_SWEEP").is_some()) {
            self.parse_file();
            return;
        }
        self.header_sweep = 1;
        self.swept_fns.clear();
        self.parse_file();
        if self.lexer.diagnostics().level() != crate::diagnostics::Level::Fatal {
            // The same walk again: each `use` binds the source number the header sweep gave
            // its file (`use_add_file`), and the imports are applied again as they are reached.
            self.header_sweep = 2;
            self.data.reset();
            self.data.source = crate::data::MAIN_SOURCE;
            self.pending_imports.clear();
            self.applied_imports.clear();
            Self::load_main_file(&mut self.lexer, filename, content);
            self.parse_file();
        }
        self.header_sweep = 0;
    }

    /// The header sweep has declared a function and stepped over its body: what follows the
    /// body (`#rust`, `#native`) is read, and its variables are left for the body sweep, which
    /// makes them again as it reads the body.
    pub(super) fn end_swept_header(&mut self) -> bool {
        self.lexer.has_token(";");
        self.parse_rust();
        self.data.op_code(self.context);
        let file = self.lexer.pos().file;
        self.vars = crate::variables::Function::new("", file.as_str());
        self.last_closure_work_var = u16::MAX;
        self.context = u32::MAX;
        self.in_sandbox = false;
        true
    }

    /// The body sweep is at an item that is not a function: the header sweep declared it,
    /// so step over it — to its `;`, or past its first `{ … }`.  A constant's value may hold
    /// a group, so a constant ends at its `;` only.
    pub(super) fn step_over_item(&mut self) {
        // A constant starts with `const` or its UPPER_CASE name; every other item with its
        // keywords (`struct`, `value struct`, `enum`, `type`, `interface`, `capability`).
        let constant = self.lexer.peek_token("const")
            || matches!(&self.lexer.peek().has,
                LexItem::Identifier(t) if t.starts_with(|c: char| c.is_ascii_uppercase()));
        let block_item = !constant;
        loop {
            match &self.lexer.peek().has {
                LexItem::None => return,
                LexItem::Token(t) if *t == ";" => {
                    self.lexer.cont();
                    return;
                }
                LexItem::Token(t) if matches!(*t, "{" | "(" | "[") => {
                    let brace = *t == "{";
                    self.lexer.skip_group();
                    if brace && block_item {
                        return;
                    }
                }
                LexItem::Token(t) if matches!(*t, "}" | ")" | "]") => return,
                _ => self.lexer.step(),
            }
        }
    }
}
