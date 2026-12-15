// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @F21 — References `&T`: the value-or-place census, the parser's sites
// @PLN236 — the value or the place: the census by the compiler (value-or-place-build.md step 0)

//! The parser's half of the value-or-place census ([`crate::vp_census`]): which binder a
//! variable is, and a report at the parser's current position.

use super::Parser;
use crate::data::{Type, Value};
use crate::lexer::Position;

impl Parser {
    /// The binder `(VP-R1)` names, for a variable the program declared: `param` (a plain
    /// parameter), `linkparam` (a `&` parameter), `loopvar` (an active loop's variable) or
    /// `capture` (a pattern capture).  `None` for a local, a hidden parameter (a return
    /// buffer) and anything the compiler made.
    pub(super) fn vp_binder(&self, v: u16) -> Option<&'static str> {
        if self.context == u32::MAX || !self.vars.exists(v) {
            return None;
        }
        let v = self.vp_declared(v);
        // A capture's variable is one the compiler names (`mv_<field>`) for the program's
        // binding, so it is asked before the compiler-made test.
        if self.vars.pattern_captures.contains(&v) || self.vars.is_captures.contains(&v) {
            return Some("capture");
        }
        if self.vars.is_compiler_generated(v) {
            return None;
        }
        if self.vars.is_argument(v) {
            let declared = self.data.def(self.context).attributes().iter().any(|a| {
                let named = self.vars.var(a.var_name());
                // From a text parameter's first write on, its name reads as the shadow.
                !a.hidden
                    && (named == v
                        || (self.vars.exists(named) && self.vars.promoted_from(named) == v))
            });
            if !declared || self.is_hidden_param(v) {
                return None;
            }
            return Some(if matches!(self.vars.tp(v).base(), Type::RefVar(_)) {
                "linkparam"
            } else {
                "param"
            });
        }
        self.vars.is_active_loop_var(v).then_some("loopvar")
    }

    /// The variable the program declared for `v`: a written text parameter (and a tuple one
    /// carrying text) is read through its owned shadow `__tp_<name>` from the first write on
    /// (`promote_text_param`), and the shadow is the parameter as far as the program can tell.
    pub(super) fn vp_declared(&self, v: u16) -> u16 {
        let promoted = self.vars.promoted_from(v);
        if promoted != u16::MAX && self.vars.exists(promoted) {
            promoted
        } else {
            v
        }
    }

    /// One census line at the parser's current position, naming variable `v`.
    pub(super) fn vp_report(&self, kind: &str, v: u16, detail: &str) {
        let pos = *self.lexer.pos();
        self.vp_report_at(kind, v, &pos, detail);
    }

    /// One census line at `at`, naming variable `v` (none when `v` is no variable).
    pub(super) fn vp_report_at(&self, kind: &str, v: u16, at: &Position, detail: &str) {
        let name = if self.vars.exists(v) {
            crate::variables::author_spelling(self.vars.written_name(self.vp_declared(v)))
        } else {
            String::new()
        };
        self.vp_report_named(kind, &name, at, detail);
    }

    /// One census line at `at`, naming `name`.
    pub(super) fn vp_report_named(&self, kind: &str, name: &str, at: &Position, detail: &str) {
        crate::vp_census::report(
            kind,
            &self.vp_fn_name(),
            name,
            (at.file.as_str(), at.line, at.pos),
            detail,
        );
    }

    /// The binder an enclosing name is, asked at a lambda's exit: a declared parameter by its
    /// name first — a scalar one a closure writes is boxed into a cell the compiler made —
    /// then the variable the name finds.
    fn vp_binder_named(&self, name: &str) -> Option<(&'static str, u16)> {
        if self.context != u32::MAX
            && let Some(a) = self
                .data
                .def(self.context)
                .attributes()
                .iter()
                .find(|a| !a.hidden && a.name == name)
        {
            let link = matches!(a.typedef.base(), Type::RefVar(_));
            return Some((
                if link { "linkparam" } else { "param" },
                self.vars.var(a.var_name()),
            ));
        }
        let v = self.vars.var(crate::variables::VarName::written(name));
        self.vp_binder(v).map(|b| (b, v))
    }

    /// Inside a lambda: note `=` / `⊕=` on a captured name, judged at the lambda's exit by
    /// [`Self::vp_closure_census`], when the enclosing variables are back.  Pass 1 only: on
    /// pass 2 a write to a boxed capture does not come through the assignment.
    pub(super) fn vp_note_capture_assign(&mut self, to: &Value, var_nr: u16, op: &str) {
        if !self.first_pass || !crate::vp_census::on() || self.captured_names.is_empty() {
            return;
        }
        let tv = match to.unspan() {
            Value::Var(tv) => *tv,
            _ => var_nr,
        };
        if !self.vars.exists(tv) {
            return;
        }
        let name = self.vars.name(tv).to_string();
        if self.captured_names.iter().any(|(n, _)| *n == name) {
            let at = *self.lexer.pos();
            self.vp_capture_assigns
                .push((self.context, name, op == "=", at));
        }
    }

    /// At a lambda's exit, with the enclosing variables back: each binder the lambda writes
    /// (`(VP-R9)`: a closure may write of a captured name what the body may) —
    /// `closure-assign:<binder>` for `=`, `closure-compound:<binder>` for `⊕=`, each at its
    /// statement, and `closure-write:<binder>` for a captured binder written otherwise.  On
    /// pass 1, where the notes are taken; every fact it asks is settled there.
    pub(super) fn vp_closure_census(&mut self, lambda: u32) {
        if !self.first_pass || !crate::vp_census::on() || lambda == u32::MAX {
            return;
        }
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.vp_capture_assigns)
            .into_iter()
            .partition(|(l, ..)| *l == lambda);
        self.vp_capture_assigns = rest;
        for (_, name, set, at) in &mine {
            if let Some((binder, v)) = self.vp_binder_named(name) {
                let kind = format!(
                    "closure-{}:{binder}",
                    if *set { "assign" } else { "compound" }
                );
                let tp = self.vars.tp(v).source_name(&self.data);
                self.vp_report_named(&kind, name, at, &tp);
            }
        }
        let at = *self.data.def(lambda).position();
        for name in self.data.def(lambda).mutated_captures() {
            if mine.iter().any(|(_, n, ..)| n == name) {
                continue;
            }
            if let Some((binder, v)) = self.vp_binder_named(name) {
                let tp = self.vars.tp(v).source_name(&self.data);
                self.vp_report_named(&format!("closure-write:{binder}"), name, &at, &tp);
            }
        }
    }

    /// With the census on: is `var` a `&` collection parameter?  `warn_redundant_amp` asks it
    /// the question it asks a `&` record, and only counts the answer.
    pub(super) fn vp_amp_collection(&self, var: u16) -> bool {
        crate::vp_census::on()
            && self.vars.exists(var)
            && matches!(self.vars.tp(var).base(), Type::RefVar(inner) if crate::data::is_collection(inner))
    }

    /// A `&` parameter never written whole: `amp-same:parts` for a record, which the advice
    /// `slow-reference-parameter` is also told of, `amp-same:collection` for a collection.
    /// Answers whether the advice is skipped: it is a record's.
    pub(super) fn vp_amp_same(&self, var: u16, collection: bool) -> bool {
        if crate::vp_census::on() {
            let tp = self.vars.tp(var).source_name(&self.data);
            let kind = if collection {
                "amp-same:collection"
            } else {
                "amp-same:parts"
            };
            self.vp_report(kind, var, &tp);
        }
        collection
    }

    /// The function the census reports in, as the program wrote its name.
    pub(super) fn vp_fn_name(&self) -> String {
        if self.context == u32::MAX {
            String::new()
        } else {
            self.data.def(self.context).original_name()
        }
    }
}
