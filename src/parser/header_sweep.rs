// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR)

//! `@FR-F-Order` (@PLN250) — every body is read after every header.
//!
//! A program means the same whatever order its items are declared in.  A pass that reads
//! each item whole, in file order, meets a name with no type yet in a body read above the
//! declaration it names: an empty vector grown through a field of a struct declared further
//! down never learns its element type.  So pass 1 walks the program twice.  The header sweep
//! declares every item of every file — a function's signature is read and its body stepped
//! over (`Parser::skip_body`) — and the body sweep walks the same files in the same order,
//! steps over every item that is not a function, and reads each function's body into the
//! definition the header sweep made (`swept_fns`).  Pass 2 is unchanged.
//!
//! The standard library is parsed in one walk: nothing it declares names the program.
//! `LOFT_NO_HEADER_SWEEP=1` turns the sweep off, the first step of a bisect.

use super::Parser;
use crate::lexer::Position;
use crate::lexer::{LexItem, Mode};

/// A place behind every token: a step up to here ends where the tokens do.
const NOWHERE: (u32, u32) = (u32::MAX, u32::MAX);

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

    /// An item's key: its source and place.  By source, not by path: a program file reached
    /// again through a `use` cycle is loaded a second time as a library of the same path, and
    /// each copy keeps the source number the header sweep gave it.
    fn sweep_key(&self, at: &Position) -> (u16, u32, u32) {
        (self.data.source, at.line, at.pos)
    }

    /// The header sweep declared function `d_nr` for the `fn` at `at`.
    pub(super) fn note_swept_fn(&mut self, at: &Position, d_nr: u32) {
        if self.sweeping_headers() && d_nr != u32::MAX {
            self.swept_fns.insert(self.sweep_key(at), d_nr);
            self.note_walk_fn(d_nr);
        }
    }

    /// The function the header sweep declared for the `fn` at `at`.
    pub(super) fn swept_fn(&self, at: &Position) -> u32 {
        self.swept_fns
            .get(&self.sweep_key(at))
            .copied()
            .unwrap_or(u32::MAX)
    }

    /// `@FR-O-Borrow-Final` — on the body sweep, is `d` a function whose body this walk has
    /// not read yet?  Its signature is declared, but what it returns is not: a caller read
    /// before it meets the return a function declared below met on the single walk, which
    /// is none.  A recursive call is excluded, as it was there: the function's own return
    /// is the one being read.
    pub(super) fn body_unread(&self, d: u32) -> bool {
        self.sweeping_bodies()
            && d != self.context
            && !self.pass1_ended.contains(&d)
            // A function placed from its header that the whole program's walk reads after
            // this body is unread as it is there (@PLN249 B18, `walks_later`).
            && (self.swept_fns.values().any(|f| *f == d) || self.walks_later(d))
    }

    /// `@FR-F-Surface` (loft#801) — on the body sweep, the type `name` a file that `use`s this
    /// one declares: the declaration a body naming it above it met as a stub to adopt on the
    /// single walk, bound here now that every header is declared first.
    pub(super) fn importer_type(&mut self, name: &str) -> u32 {
        if !self.sweeping_bodies() {
            return u32::MAX;
        }
        let source = self.data.source;
        self.data.bind_importer_type(name, source)
    }

    /// Does `value` call a text-returning function whose body the header sweep stepped over?
    /// Such a callee may take a hidden buffer that only its body gives it, so a field default
    /// that calls it cannot be judged replayable in place yet: the declaring walk lowers it
    /// into a function, which is sound whatever the body turns out to need.
    pub(super) fn calls_an_unread_text_body(&self, value: &crate::data::Value) -> bool {
        self.sweeping_headers()
            && value.any_node(&mut |v| {
                let crate::data::Value::Call(d, _) = v else {
                    return false;
                };
                let ret = self.data.def(*d).returned().base();
                matches!(ret, crate::data::Type::Text(_)) && self.swept_fns.values().any(|f| f == d)
            })
    }

    /// Pass 1 over the program at `filename`: the header sweep, then the body sweep, each a
    /// whole walk of the files the program reaches; in one walk for the standard library or
    /// under `LOFT_NO_HEADER_SWEEP=1`.
    pub(super) fn first_pass_walks(&mut self, filename: &str, content: Option<&str>) {
        self.sweep_walks(|p| Self::load_main_file(&mut p.lexer, filename, content));
    }

    /// Pass 1 as the two sweeps, `reload` putting the entry's text back in the lexer between
    /// them; one walk for the standard library or under `LOFT_NO_HEADER_SWEEP=1`.
    ///
    /// The body sweep reads the entry under the source the header sweep read it under: every
    /// item and function the header sweep recorded is keyed by that source (`sweep_key`), and a
    /// body sweep under another found none of them, so it read nothing and refused the first
    /// item (the page entry `parse_virtual` parses under the source `data.reset()` leaves).
    pub(super) fn sweep_walks(&mut self, reload: impl Fn(&mut Self)) {
        let entry_source = self.data.source;
        if self.default || crate::env_once!(std::env::var_os("LOFT_NO_HEADER_SWEEP").is_some()) {
            self.parse_file();
            return;
        }
        self.header_sweep = 1;
        self.data.bodied_ahead.clear();
        self.swept_fns.clear();
        self.swept_items.clear();
        self.forward_constants.clear();
        self.mentions.clear();
        self.walk_clear();
        self.walk_boundary();
        self.parse_file();
        self.walk_boundary();
        self.trace_mentions();
        self.walk_rank();
        let stubbed = self.stub_returns();
        self.resolve_deferred_unknowns();
        // @PLN249 B18 — a lone member's functions are declared: its partners' marks bind.
        #[cfg(feature = "mmap")]
        self.bind_late_places();
        self.resolve_forward_generic_returns(false);
        self.data.rewrite_adopted_stubs(&mut self.lexer);
        self.settle_swept_returns(&stubbed);
        for &d in self.swept_fns.values() {
            let n = u16::try_from(self.data.def(d).attributes().len()).unwrap_or(u16::MAX);
            self.data.declared_attrs.insert(d, n);
        }
        if super::sweep_check::on() {
            self.swept_declarations = (0..self.data.definitions())
                .map(|d| crate::headers::declaration(self.data.def(d), self.data.body(d)).0)
                .collect();
        }
        if self.lexer.diagnostics().level() != crate::diagnostics::Level::Fatal {
            // The same walk again: each `use` binds the source number the header sweep gave
            // its file (`use_add_file`), and the imports are applied again as they are reached.
            self.header_sweep = 2;
            self.data.reset();
            self.pending_imports.clear();
            self.applied_imports.clear();
            reload(self);
            self.data.source = entry_source;
            let mark = self.lexer.diagnostics().mark();
            self.walk_boundary();
            self.parse_file();
            self.walk_boundary();
            // What the body sweep finds again where the header sweep read is one finding.
            self.lexer.drop_repeated_diagnostics(mark);
        }
        self.header_sweep = 0;
    }

    /// The functions the header sweep declared whose return is a type's stub: their signature
    /// was read before that type was declared.
    fn stub_returns(&self) -> Vec<u32> {
        use crate::data::Type;
        let mut fns: Vec<u32> = self
            .swept_fns
            .values()
            .copied()
            .filter(|d| match self.data.def(*d).returned() {
                Type::Unknown(_) => true,
                Type::Optional(inner) => matches!(inner.base(), Type::Unknown(_)),
                _ => false,
            })
            .collect();
        fns.sort_unstable();
        fns.dedup();
        fns
    }

    /// `@FR-F-Order` — a signature the header sweep read before a type it returns was declared
    /// (the type's file comes later in a `use` cycle) holds that name's stub (`stubbed`, taken
    /// before the stubs resolve).  When the sweep ends every type is declared, so the return
    /// is the type the name stands for, and the function takes the hidden return buffer its
    /// signature takes when the type is declared first (`parse_function`'s `__retbuf`) — the
    /// return the stubs' own resolution rewrote as well as one still naming its stub.  Settled
    /// before any body reads the signature, a call lowers alike whichever file of the cycle
    /// the program entered first.
    fn settle_swept_returns(&mut self, stubbed: &[u32]) {
        use crate::data::{DefType, Type};
        for &d in stubbed {
            let stub = match self.data.def(d).returned() {
                Type::Unknown(s) => Some((*s, false)),
                Type::Optional(inner) => match inner.base() {
                    Type::Unknown(s) => Some((*s, true)),
                    _ => None,
                },
                _ => None,
            };
            let ret = if let Some((stub, optional)) = stub {
                if stub == 0
                    || matches!(
                        self.data.def_type(stub),
                        DefType::Unknown | DefType::TypeTemplate
                    )
                {
                    continue;
                }
                let named = self.data.named_type(stub);
                if matches!(named.base(), Type::Unknown(_)) {
                    continue;
                }
                if optional {
                    Type::optional(named)
                } else {
                    named
                }
            } else {
                self.data.def(d).returned().clone()
            };
            self.data.definitions[d as usize].returned = ret.clone();
            let def = self.data.def(d);
            if def.def_type != DefType::Function
                || !def.rust().is_empty()
                || def.returned_ref
                || !ret.takes_ret_buffer()
                || self.data.attr(d, "__retbuf") != usize::MAX
            {
                continue;
            }
            let buf = ret.ret_promo_base().clone();
            let a = self.data.add_attribute(&mut self.lexer, d, "__retbuf", buf);
            self.data.definitions[d as usize].attributes[a].hidden = true;
            self.data.definitions[d as usize].attributes[a].name_made = true;
        }
    }

    /// The header sweep has declared a function and stepped over its body: what follows the
    /// body (`#rust`, `#native`) is read, and its variables are left for the body sweep, which
    /// makes them again as it reads the body.
    pub(super) fn end_swept_header(&mut self) -> bool {
        self.lexer.mentions = None;
        self.lexer.has_token(";");
        self.parse_rust();
        self.data.op_code(self.context);
        // Handed off as a read body hands them to its definition, so what is left behind is
        // the same; the body sweep makes them again.
        let file = self.lexer.pos().file;
        crate::variables::Function::new("", file.as_str()).append(&mut self.vars);
        self.last_closure_work_var = u16::MAX;
        self.context = u32::MAX;
        self.in_sandbox = false;
        true
    }

    /// The header sweep read an item from `at` to `end`: the body sweep steps over it there.
    pub(super) fn note_swept_item(&mut self, at: &Position) {
        if self.sweeping_headers() {
            let end = *self.lexer.peek_pos();
            // Reading stops at the end of the file, or where the text is no token: an error
            // token stands at no place, so stepping "up to" it would not move at all.  Up to
            // `NOWHERE` the step ends at that same token, as the reading did.
            let end = if self.lexer.peek().has == LexItem::None {
                NOWHERE
            } else {
                (end.line, end.pos)
            };
            self.swept_items.insert(self.sweep_key(at), end);
            if std::mem::take(&mut self.untyped_constant) {
                self.forward_constants.insert(self.sweep_key(at));
            }
        }
    }

    /// `@FR-F-Order`, `@FR-H-ConstRecord` — the body sweep is at a constant the header sweep read
    /// before the type or function its value names was declared: read it again, so that it has
    /// its type, and the vector it is built in is registered, before the layouts are made and
    /// before pass 2 reads a use (loft#3068).  False when the constant had its type.
    pub(super) fn read_forward_constant(&mut self) -> bool {
        let at = *self.lexer.peek_pos();
        self.forward_constants.contains(&self.sweep_key(&at)) && self.parse_constant()
    }

    /// The body sweep is at an item that is not a function: the header sweep declared it, so
    /// step to where its reading ended.  False when the header sweep read no item here, or none
    /// that takes a token.
    pub(super) fn step_over_item(&mut self) -> bool {
        let at = *self.lexer.peek_pos();
        let Some(&end) = self.swept_items.get(&self.sweep_key(&at)) else {
            return false;
        };
        self.skip_tokens(Some(end), None);
        // What an error left behind can be an item that ended where it began: that is no step, and
        // answering one would come back here for ever.
        *self.lexer.peek_pos() != at
    }

    /// Step over a function body: the group the next token opens.  The identifiers it holds
    /// are the body's mention set in the item index (@PLN251 H2).
    pub(super) fn skip_body(&mut self) {
        let mut names = self.lexer.mentions.take().unwrap_or_default();
        self.skip_tokens(None, Some(&mut names));
        if self.context != u32::MAX {
            self.mentions.insert(self.context, names);
        }
    }

    /// `LOFT_TRACE_MENTIONS=1`: each swept function's mention set, by its name, once the header
    /// sweep has declared every item: `mentions <fn>` and a tab, as a key may hold a space
    /// (`integer(0, 255)`), then the names.
    fn trace_mentions(&self) {
        if !crate::env_once!(std::env::var_os("LOFT_TRACE_MENTIONS").is_some()) {
            return;
        }
        let mut lines: Vec<String> = self
            .mentions
            .iter()
            .filter(|(d, _)| (**d as usize) < self.data.definitions.len())
            .map(|(d, names)| {
                let names: Vec<&str> = names.iter().map(String::as_str).collect();
                format!("mentions {}\t{}", self.data.def(*d).name(), names.join(" "))
            })
            .collect();
        lines.sort();
        for line in lines {
            eprintln!("{line}");
        }
    }

    /// Step over tokens as the parse would read them: up to and including the closer of the
    /// group the next token opens, or — given `to` — up to the token at that line and column.
    ///
    /// Brackets alone do not say where a body ends: a text with a hole hands the hole to the
    /// parser, which reads it as code and hands the closing `}` back to resume the text.  So
    /// this walks holes as [`Parser::peek_paren_value_apart`] does — a text that leaves a hole
    /// open (its own, or a nested literal's) starts a hole at depth 0, a `:` there is a spec
    /// ([`Parser::skip_format_spec_ahead`]), and a `}` there resumes the text.
    pub(super) fn skip_tokens(
        &mut self,
        to: Option<(u32, u32)>,
        mut names: Option<&mut std::collections::BTreeSet<String>>,
    ) {
        let mut depth: i32 = 0;
        // The depth to return to as each open hole closes.
        let mut holes: Vec<i32> = Vec::new();
        // The next string is the rest of a literal a `}` just resumed, not a literal of its own.
        let mut resumed = false;
        loop {
            if holes.is_empty()
                && !resumed
                && let Some(end) = to
            {
                let here = self.lexer.peek_pos();
                if (here.line, here.pos) >= end {
                    return;
                }
            }
            match self.lexer.peek().has {
                LexItem::None => return,
                LexItem::CString(_) => {
                    if let Some(names) = names.as_deref_mut() {
                        names.insert("\"".to_string());
                    }
                    self.lexer.cont();
                    // A resumed rest opens another hole when the lexer is left formatting, as
                    // `parse_string`'s loop asks; `nested_hole_open` is the question of a new
                    // literal, and of a rest it reads the hole of the literal around it.
                    let opens = self.lexer.mode() == Mode::Formatting
                        || (!resumed && self.lexer.nested_hole_open());
                    resumed = false;
                    if opens {
                        self.lexer.set_mode(Mode::Code);
                        holes.push(depth);
                        depth = 0;
                    }
                    continue;
                }
                LexItem::Identifier(_) | LexItem::Token(_) => {
                    if let Some(names) = names.as_deref_mut()
                        && let Some(name) = crate::lexer::Lexer::mention_of(&self.lexer.peek().has)
                        && !names.contains(name)
                    {
                        names.insert(name.to_string());
                    }
                }
                _ => {}
            }
            resumed = false;
            if depth == 0
                && let Some(&outer) = holes.last()
            {
                let closes = if self.lexer.peek_token(":") {
                    self.skip_format_spec_ahead();
                    true
                } else {
                    self.lexer.peek_token("}")
                };
                if closes {
                    if self.lexer.peek_token("}") {
                        self.lexer.set_mode(Mode::Formatting);
                        resumed = true;
                    }
                    holes.pop();
                    depth = outer;
                    continue;
                }
            }
            let outside = holes.is_empty();
            if self.lexer.peek_token("(")
                || self.lexer.peek_token("[")
                || self.lexer.peek_token("{")
            {
                depth += 1;
            } else if self.lexer.peek_token(")")
                || self.lexer.peek_token("]")
                || self.lexer.peek_token("}")
            {
                if depth == 0 && to.is_none() {
                    return;
                }
                depth -= 1;
                if depth == 0 && outside && to.is_none() {
                    self.lexer.cont();
                    return;
                }
            }
            self.lexer.cont();
        }
    }
}
