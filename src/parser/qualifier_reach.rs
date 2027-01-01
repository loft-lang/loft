// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent): the libraries a qualifier reaches

//! `@FR-F-Reach` (@C209) — a qualifier `L::` names a library its file reaches: one the file
//! names in a `use`, or one a library it reaches names in a `use`.  Another file of the program
//! loading `L` is no reach of this one, so whether a file compiles never depends on the order
//! the program names its libraries, and a file built alone means what it means in the program.
//!
//! The question is asked after the second pass ([`Parser::check_qualifier_reach`]): a file's
//! body is parsed before the bodies of the libraries it uses, so while a qualifier is parsed
//! the `use`s of those libraries may not be recorded yet.  Each qualifier site notes what it
//! resolved ([`Parser::note_qualifier`]); the check reads the finished `use` graph.

use super::{Level, Parser, diagnostic_format};
use crate::lexer::Position;
use std::collections::{HashMap, HashSet};

impl Parser {
    /// A qualifier `name` written at `pos` resolved to library `lib`: noted for
    /// [`Parser::check_qualifier_reach`].  The second pass's sites only, and none of the
    /// standard library's; a qualifier naming the file itself or the standard library reaches
    /// it by definition.
    pub(super) fn note_qualifier(&mut self, name: &str, lib: u16, pos: &Position) {
        if self.first_pass
            || self.default
            || lib == u16::MAX
            || lib == self.data.source
            || lib == crate::data::STD_SOURCE
        {
            return;
        }
        self.qualifier_reach
            .push((self.data.source, name.to_string(), lib, *pos));
    }

    /// `@FR-F-Reach` — refuse each noted qualifier whose library its file does not reach.
    pub(super) fn check_qualifier_reach(&mut self) {
        let notes = std::mem::take(&mut self.qualifier_reach);
        let mut reach: HashMap<u16, HashSet<u16>> = HashMap::new();
        let mut said: HashSet<(&'static str, u32, u32)> = HashSet::new();
        for (from, name, lib, pos) in notes {
            let reached = reach
                .entry(from)
                .or_insert_with(|| self.data.reached_from(from))
                .contains(&lib);
            if reached || !said.insert((pos.file.as_str(), pos.line, pos.pos)) {
                continue;
            }
            let refusal = self.reach_refusal(pos.file.as_str(), &name);
            crate::diagnostic_at!(self.lexer, &pos, Level::Error, "{refusal}");
        }
    }

    /// "Unknown library" for a qualifier `name` that names no loaded library — or, when a
    /// library file of that name is there to load, the `@FR-F-Reach` refusal with its cure:
    /// the file names a library its `use`s do not reach, in whatever order the program loads
    /// it.
    pub(super) fn unknown_library(&mut self, name: &str) {
        if super::packages::file_exists(&self.lib_path(name)) {
            let file = self.lexer.pos().file;
            let refusal = self.reach_refusal(file.as_str(), name);
            diagnostic!(self.lexer, Level::Error, "{refusal}");
        } else {
            diagnostic!(self.lexer, Level::Error, "Unknown library '{name}'");
        }
    }

    /// The `@FR-F-Reach` refusal of qualifier `name` in `file`, with its cure.
    fn reach_refusal(&mut self, file: &str, name: &str) -> String {
        let declare = self.declare_too(file, name);
        format!(
            "`{name}::` names a library this file does not `use` — another file of the program loading it does not reach this one\n  fix: add `use {name};` to this file{declare}"
        )
    }
}
