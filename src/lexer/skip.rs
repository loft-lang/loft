// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! Stepping over a bracketed group without parsing it (@PLN250, `@FR-F-Order`).
//!
//! The header sweep declares every item of a program before any body is read, so it reads a
//! function's signature and steps over its body.  The step must end exactly where parsing
//! the body ends.  Brackets alone do not say where that is: a text literal with a hole hands
//! the hole to the parser, which reads it as code and hands the closing `}` back to the
//! lexer to resume the text (`Parser::parse_string`).  So the step follows the same
//! protocol: a hole's expression runs to its `:` or `}` at depth 0, its spec to the `}` that
//! resumes the text — the generic walk `Parser::skip_owned_spec` takes — and a text inside a
//! hole opens holes of its own.

use super::{LexItem, Lexer, Mode};

impl Lexer {
    /// Step over the group the next token opens (`{`, `(` or `[`), up to and including its
    /// closer.  A closer with no opener, or the end of the input, ends the step there.
    pub fn skip_group(&mut self) {
        let mut depth = 0u32;
        loop {
            match &self.peek.has {
                LexItem::None => return,
                LexItem::Token(t) if matches!(*t, "{" | "(" | "[") => depth += 1,
                LexItem::Token(t) if matches!(*t, "}" | ")" | "]") => {
                    if depth <= 1 {
                        self.cont();
                        return;
                    }
                    depth -= 1;
                }
                _ => {}
            }
            self.step();
        }
    }

    /// Consume one token; a text that opens a hole is consumed with its holes.
    pub fn step(&mut self) {
        let text = matches!(self.peek.has, LexItem::CString(_));
        self.cont();
        if text {
            self.skip_holes();
        }
    }

    /// The text just consumed left a hole open: step over each of its holes and the text
    /// pieces between them, as `Parser::parse_string` reads them.
    fn skip_holes(&mut self) {
        while self.mode == Mode::Formatting {
            self.set_mode(Mode::Code);
            self.whitespace();
            let mut depth = 0u32;
            loop {
                match &self.peek.has {
                    LexItem::None => return,
                    LexItem::Token(t) if matches!(*t, "{" | "(" | "[") => depth += 1,
                    LexItem::Token(t) if matches!(*t, "}" | ")" | "]") => {
                        if depth == 0 {
                            break;
                        }
                        depth -= 1;
                    }
                    LexItem::Token(":") if depth == 0 => break,
                    _ => {}
                }
                self.step();
            }
            // The spec, if any, and the `}` that hands back the rest of the text.
            loop {
                match &self.peek.has {
                    LexItem::None => return,
                    LexItem::CString(_) => break,
                    _ => {}
                }
                if self.peek_token("}") {
                    self.set_mode(Mode::Formatting);
                    continue;
                }
                self.cont();
            }
            // The rest of the text; a further hole in it keeps the loop going.
            self.cont();
        }
    }
}
