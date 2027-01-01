// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! @C179 / `@FR-H-WriteLocked` — `exposed-write`: a function that writes a value between
//! `expose(tag, v)` and `release(tag, v)` is told so when it is built.
//!
//! An exposed value is pinned for a host, which reads its bytes in place until `release`; not
//! writing it meanwhile is the program's contract, and a release build does not test it.  A
//! field write lands where the host may read it mid-frame, and a push, an insert, a clear or a
//! text append may MOVE the bytes the host holds addresses into.  This lint catches the case a
//! function can see on its own: a statement after `expose(tag, v)` — `v` a variable — and
//! before `release(tag, v)` or a rebind of `v` (`v = …` binds a new value, which is not
//! exposed) that writes through `v`: a store write rooted at it, or a call whose callee writes
//! the parameter `v` is handed to (`find_written_vars`, the parser's one answer to "which
//! variables does this statement write").  The walk follows the statements in order and reads
//! both arms of an `if` and a loop's body once: a lint, not a proof — a write reached only
//! through a function the exposed value was handed to earlier, or after a `release` on one arm
//! only, is outside it; the verify build and the interpreter still refuse it when it runs.

use crate::data::Value;
use crate::diagnostics::{Level, diagnostic_format};
use crate::lexer::Position;
use crate::parser::{Parser, find_written_vars};

/// What the walk carries: the exposed variables with the line of their `expose`, the position
/// of the statement it is in, and the writes found.
struct Walk {
    expose: u32,
    release: u32,
    exposed: Vec<(u16, u32)>,
    at: Option<Position>,
    line: u32,
    hits: Vec<(u16, u32, Option<Position>, u32)>,
    callees: crate::fxhash::FxHashMap<u32, Vec<bool>>,
}

impl Parser {
    /// `exposed-write` over the function just parsed (see the module header).
    pub(crate) fn warn_exposed_writes(&mut self) {
        if self.first_pass {
            return;
        }
        let expose = self.data.def_nr("OpExpose");
        let release = self.data.def_nr("OpRelease");
        if expose == u32::MAX {
            return;
        }
        let code = self.data.body(self.context).code().clone();
        if !code.any_node(&mut |n| matches!(n, Value::Call(d, _) if *d == expose)) {
            return;
        }
        let mut w = Walk {
            expose,
            release,
            exposed: Vec::new(),
            at: None,
            line: 0,
            hits: Vec::new(),
            callees: crate::fxhash::FxHashMap::default(),
        };
        self.exposed_walk(&code, &mut w);
        for (v, exposed_at, at, line) in w.hits {
            let name = self.vars.written_name(v).to_string();
            let msg = format!(
                "this writes '{name}', which is exposed to the host (`expose` on line \
                 {exposed_at}) until `release`: the host reads its bytes in place, and a write \
                 there — a push, insert, clear or text append above all — can hand it stale or \
                 moved data; call `release` first, or write a copy (`w = {name}`)"
            );
            let pos = at.unwrap_or_else(|| {
                let mut p = *self.lexer.pos();
                p.line = line;
                p.pos = 0;
                p
            });
            crate::diagnostic_at!(
                self.lexer,
                &pos,
                Level::Warning,
                code = "exposed-write",
                "{msg}"
            );
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: "call `release` before this write".to_string(),
                condition: Some(
                    "the host no longer reads the value here; otherwise write a copy".to_string(),
                ),
                edit: None,
                concept: "a value exposed to the host",
                concept_ref: "@F103",
            });
        }
    }

    fn exposed_walk(&self, node: &Value, walk: &mut Walk) {
        match node {
            Value::Span(span) => {
                let outer = walk.at;
                walk.at = Some(span.0);
                self.exposed_walk(&span.1, walk);
                walk.at = outer;
            }
            Value::Line(n) => {
                walk.line = *n;
                walk.at = None;
            }
            Value::Block(block) | Value::Loop(block) => {
                for op in &block.operators {
                    self.exposed_walk(op, walk);
                }
            }
            Value::If(test, then, other) => {
                self.exposed_check(test, walk);
                self.exposed_walk(then, walk);
                self.exposed_walk(other, walk);
            }
            Value::Call(d, args) if *d == walk.expose || *d == walk.release => {
                if let Some(Value::Var(x)) = args.get(1).map(Value::unspan) {
                    walk.exposed.retain(|(e, _)| e != x);
                    if *d == walk.expose {
                        walk.exposed.push((*x, walk.line));
                    }
                }
            }
            Value::Set(x, rhs) => {
                self.exposed_check(rhs, walk);
                walk.exposed.retain(|(e, _)| e != x);
            }
            other => self.exposed_check(other, walk),
        }
    }

    /// The writes statement `v` makes through an exposed variable, recorded once per statement.
    fn exposed_check(&self, v: &Value, w: &mut Walk) {
        if w.exposed.is_empty() {
            return;
        }
        let mut written = crate::fxhash::FxHashSet::default();
        find_written_vars(v, &self.data, &self.vars, &mut written, &mut w.callees);
        for &(e, line) in &w.exposed {
            if written.contains(&e) {
                w.hits.push((e, line, w.at, w.line));
            }
        }
    }
}
