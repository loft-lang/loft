// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! A parameter is never the target of `=` (`@FR-F-ParamNoAssign`, @PLN236 VP-R1).
//!
//! A parameter's type is the value it was handed and how it is bound, and neither changes in the
//! function: `p = …` is refused, whatever `p`'s type.  The refusal names both spellings that
//! compile — a name of its own for the new value, which the caller does not see, or a `&`
//! parameter, whose assignment replaces the caller's value.  `⊕=` and a write to a part stay.
//!
//! `LOFT_NO_VP_PARAM_ASSIGN=1` admits the assignment again (the first bisect step).

use crate::data::Value;
use crate::diagnostics::{Fix, FixKind, Level, diagnostic_format};
use crate::lexer::Position;
use crate::parser::Parser;

impl Parser {
    /// Refuse `to = …` when `to` names a declared parameter of the function being parsed.
    /// Is `op` on `v` the `=` this refusal answers?  The `const` write guard gives way to it,
    /// so a `const` parameter's `=` is told once.
    pub(crate) fn param_assign_refused(&self, v: u16, op: &str) -> bool {
        op == "="
            && !crate::env_once!(std::env::var_os("LOFT_NO_VP_PARAM_ASSIGN").is_some())
            && self.vp_binder(v) == Some("param")
    }

    pub(crate) fn refuse_param_assign(&mut self, to: &Value, pos: &Position) {
        if self.first_pass {
            return;
        }
        let Value::Var(v) = to.unspan() else {
            return;
        };
        if !self.param_assign_refused(*v, "=") {
            return;
        }
        // A written text parameter arrives as its shadow; the message names the parameter.
        let v = self.vp_declared(*v);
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
        self.lexer.fix_last(Fix {
            kind: FixKind::Conditional,
            title: "give the new value a name of its own".to_string(),
            condition: Some("the caller keeps the value it handed in".to_string()),
            edit: None,
            concept: "parameter",
            concept_ref: "@F21",
        });
    }
}
