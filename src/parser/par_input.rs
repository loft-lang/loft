// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@FR-C-ParInput` — a `par` body that writes what its workers read through a closure it runs.
//!
//! The write stands in the closure's own body, so no walk of the loop's body shows it, and what a
//! closure writes is known once every body is final: the question is kept until then.

use crate::data::{Data, Type, Value};
use crate::diagnostics::{Level, diagnostic_format};
use crate::fxhash::FxHashSet;
use crate::parser::Parser;
use crate::parser::match_arms::values_assigned;
use crate::variables::Function;

/// The body of one `par` loop that runs a closure, recorded on pass 2.
pub(crate) struct ParBodyCheck {
    pub(crate) def_nr: u32,
    pub(crate) body: Value,
    /// Every name of a place the workers read, with the refusal a write of it gets.
    pub(crate) read: Vec<(u16, String)>,
    pub(crate) at: crate::lexer::Position,
}

/// The closures a piece of code runs or hands on: the function values it names, and the function
/// fields it reads (the record and the field's offset).
#[derive(Default)]
struct Run {
    names: Vec<u16>,
    fields: Vec<(Value, i32)>,
}

impl Run {
    fn collect(&mut self, code: &Value, vars: &Function, data: &Data) {
        code.walk(&mut |n| match n {
            Value::CallRef(f, _) => self.name(*f),
            Value::Var(v)
                if *v < vars.count() && matches!(vars.tp(*v).base(), Type::Function(..)) =>
            {
                self.name(*v);
            }
            Value::Block(b) if b.name == "fn_ref_field_read" => {
                if let Some(Value::Call(get, args)) = b.operators.first().map(Value::unspan)
                    && data.def(*get).name() == "OpGetInt4"
                    && let [place, off] = args.as_slice()
                    && let Value::Int(off) = off.unspan()
                {
                    let field = (place.unspan().clone(), *off);
                    if !self.fields.contains(&field) {
                        self.fields.push(field);
                    }
                }
            }
            _ => {}
        });
    }

    fn name(&mut self, v: u16) {
        if !self.names.contains(&v) {
            self.names.push(v);
        }
    }
}

/// Does `build` put a closure into the function field at `off` of `place`?
fn fills_field(build: &Value, place: &Value, off: i32, data: &Data) -> bool {
    build.any_node(&mut |n| {
        matches!(n, Value::Call(set, args)
            if data.def(*set).name() == "OpSetInt4"
                && matches!(args.as_slice(), [p, o, v]
                    if p.unspan() == place
                        && matches!(o.unspan(), Value::Int(o) if *o == off)
                        && matches!(v.unspan(), Value::FnRefDnr(_))))
    })
}

/// The locals the closures `body` runs write through what they captured.  A name stands for every
/// closure the function `code` gives it, by another name of it too, and a closure over a closure
/// runs the one it captured.
fn written_by_closures(body: &Value, code: &Value, vars: &Function, data: &Data) -> FxHashSet<u16> {
    let mut run = Run::default();
    run.collect(body, vars, data);
    let mut written = FxHashSet::default();
    let (mut name, mut field) = (0, 0);
    loop {
        if let Some(&f) = run.names.get(name) {
            name += 1;
            for given in values_assigned(code, f) {
                written.extend(crate::use_analysis::closure_written_captures(given, data));
                run.collect(given, vars, data);
            }
        } else if let Some((place, off)) = run.fields.get(field).cloned() {
            field += 1;
            code.walk(&mut |n| {
                if let Value::Block(b) = n
                    && (b.name == "fn_ref_field_set" || b.name == crate::parser::FN_FIELD_REPLACE)
                    && fills_field(n, &place, off, data)
                {
                    written.extend(crate::use_analysis::closure_written_captures(n, data));
                    for op in &b.operators {
                        run.collect(op, vars, data);
                    }
                }
            });
        } else {
            return written;
        }
    }
}

impl Parser {
    /// `@FR-C-ParInput` — refuse every recorded `par` body whose closures write what the workers
    /// read.
    pub(crate) fn check_par_bodies(&mut self) {
        for c in std::mem::take(&mut self.par_body_checks) {
            if (c.def_nr as usize) >= self.data.definitions.len() {
                continue;
            }
            let def = self.data.def(c.def_nr);
            let def_body = self.data.body(c.def_nr);
            let written = written_by_closures(&c.body, def_body.code(), def_body.variables(), &self.data);
            if let Some((_, message)) = c.read.iter().find(|(n, _)| written.contains(n)) {
                diagnostic_at!(self.lexer, &c.at, Level::Error, "{message}");
            }
        }
    }
}
