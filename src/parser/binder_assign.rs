// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! A parameter, a loop variable and a pattern capture are never the target of `=`
//! (@C194; `@FR-F-ParamNoAssign`, `@FR-I-LoopNoAssign`, `@FR-P-CapNoAssign`, @PLN236 VP-R1).
//!
//! How a name is bound is part of its type, and neither changes in a function: `p = …` is
//! refused on any of the three binders, whatever the value's type.  Each refusal names the
//! spellings that compile — a name of its own for the new value; for a parameter a `&`
//! parameter, whose assignment replaces the caller's value; for a loop variable over a
//! collection the write that replaces the element.  `⊕=` and a write to a part stay.

use crate::data::{Type, Value};
use crate::diagnostics::{Fix, FixKind, Level, diagnostic_format};
use crate::lexer::Position;
use crate::parser::Parser;

impl Parser {
    /// Is `op` on `v` the `=` this refusal answers?  The `const` write guard gives way to it,
    /// so a `const` parameter's `=` is told once.
    pub(crate) fn binder_assign_refused(&self, v: u16, op: &str) -> bool {
        op == "=" && matches!(self.vp_binder(v), Some("param" | "loopvar" | "capture"))
    }

    /// Refuse `to = …` when `to` names a declared parameter, an active loop variable or a
    /// pattern capture of the function being parsed.
    pub(crate) fn refuse_binder_assign(&mut self, to: &Value, pos: &Position) {
        if self.first_pass {
            return;
        }
        let Value::Var(v) = to.unspan() else {
            return;
        };
        match self.vp_binder(*v) {
            Some("param") => self.refuse_param_assign(*v, pos),
            Some("loopvar") => self.refuse_loop_var_assign(*v, pos),
            Some("capture") => {
                let name =
                    crate::variables::author_spelling(self.vars.written_name(self.vp_declared(*v)));
                crate::diagnostic_at!(
                    self.lexer,
                    pos,
                    Level::Error,
                    "`{name}` is a pattern capture and is not assigned: give the new value a \
                     name of its own (`next = …`)"
                );
                self.new_name_fix();
            }
            _ => {}
        }
    }

    fn refuse_param_assign(&mut self, v: u16, pos: &Position) {
        // A written text parameter arrives as its shadow; the message names the parameter.
        let v = self.vp_declared(v);
        let name = crate::variables::author_spelling(self.vars.written_name(v));
        let shown = self.vars.tp(v).source_name(&self.data);
        let constant = self.vars.is_const_any(v);
        if constant {
            crate::diagnostic_at!(
                self.lexer,
                pos,
                Level::Error,
                "`{name}` is a `const` parameter and is not assigned: give the new value a name \
                 of its own (`next = …`)"
            );
        } else if self.is_lambda_context() {
            // A lambda's parameter is typed by the call it is handed to, which takes no `&`.
            crate::diagnostic_at!(
                self.lexer,
                pos,
                Level::Error,
                "`{name}` is a parameter and is not assigned: give the new value a name of its \
                 own (`next = …`)"
            );
        } else {
            let link = format!("&{shown}");
            crate::diagnostic_at!(
                self.lexer,
                pos,
                Level::Error,
                "`{name}` is a parameter and is not assigned: give the new value a name of its \
                 own (`next = …`), or declare `{name}: {link}` to replace the caller's value"
            );
            self.lexer.fix_last(Fix {
                kind: FixKind::Conditional,
                title: format!("declare the parameter `{name}: {link}`"),
                condition: Some("the caller is meant to see the new value".to_string()),
                edit: None,
                concept: "reference",
                concept_ref: "@F21",
            });
        }
        self.new_name_fix();
    }

    fn refuse_loop_var_assign(&mut self, v: u16, pos: &Position) {
        let name = crate::variables::author_spelling(self.vars.written_name(self.vp_declared(v)));
        if let Some(cure) = self.vars.loop_replace_cure(v).map(str::to_string) {
            crate::diagnostic_at!(
                self.lexer,
                pos,
                Level::Error,
                "`{name}` is a loop variable and is not assigned: give the new value a name of \
                 its own (`next = …`), or replace the element with `{cure}`"
            );
            self.lexer.fix_last(Fix {
                kind: FixKind::Conditional,
                title: format!("replace the element: `{cure}`"),
                condition: Some("the collection is meant to hold the new value".to_string()),
                edit: None,
                concept: "loop variable",
                concept_ref: "@F21",
            });
        } else {
            crate::diagnostic_at!(
                self.lexer,
                pos,
                Level::Error,
                "`{name}` is a loop variable and is not assigned: give the new value a name of \
                 its own (`next = …`)"
            );
        }
        self.new_name_fix();
    }

    fn new_name_fix(&mut self) {
        self.lexer.fix_last(Fix {
            kind: FixKind::Conditional,
            title: "give the new value a name of its own".to_string(),
            condition: Some("the value the name stands for stays as it is".to_string()),
            edit: None,
            concept: "parameter",
            concept_ref: "@F21",
        });
    }

    /// The spelling that replaces the element loop variable `name` stands for while it walks
    /// `spelling` of type `walked`: by its index in a vector, through a link by its key in a
    /// keyed collection.  `None` when the walk is not over a place the program names (a call's
    /// answer, a slice, a range, a text), where no element of the program's own is replaced.
    pub(crate) fn loop_replace_cure(
        &self,
        name: &str,
        spelling: Option<&str>,
        walked: &Type,
    ) -> Option<String> {
        let coll = spelling?;
        let first = coll.chars().next()?;
        if !(first.is_ascii_alphabetic() || first == '_')
            || !coll
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        {
            return None;
        }
        let keyed = |keys: Vec<&str>| {
            let key = keys
                .iter()
                .map(|k| format!("{name}.{k}"))
                .collect::<Vec<_>>()
                .join(", ");
            Some(format!("l = &{coll}[{key}]; l = …"))
        };
        match walked.base() {
            Type::Vector(..) => Some(format!("{coll}[{name}#index] = …")),
            Type::Hash(_, keys, _) => keyed(keys.iter().map(String::as_str).collect()),
            Type::Sorted(_, keys, _) | Type::Index(_, keys, _) => {
                keyed(keys.iter().map(|(k, _)| k.as_str()).collect())
            }
            _ => None,
        }
    }
}
