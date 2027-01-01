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
//!
//! Nor is a link made of one of them, whole (`@FR-B-Ref-Source`): not by a bind (`l = &p`),
//! an argument to a `&` parameter (`set(p)`), a receiver `self: &τ` (`p.reset()`) or a
//! `-> &τ` exit (`{ p }`).  A link is the name that replaces what it names, and these three
//! view a value they cannot replace.  A part of one links: it is a place of its own.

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
    /// pattern capture of the function being parsed.  `since` is where `alias_spelled` stood
    /// when the target's parse began: a capture that is a second name for the matched
    /// variable is known by the name it was spelled with, not by its variable.
    pub(crate) fn refuse_binder_assign(&mut self, to: &Value, pos: &Position, since: usize) {
        if self.first_pass {
            return;
        }
        let Value::Var(v) = to.unspan() else {
            return;
        };
        // `@FR-P-CapNoAssign` — `p = …` where `p` names the matched tuple variable itself.
        if let Some((_, name)) = self
            .alias_spelled
            .get(since..)
            .and_then(|s| s.iter().rev().find(|(a, _)| a == v))
        {
            let name = crate::variables::author_spelling(name);
            self.refuse_capture_assign(&name, pos);
            return;
        }
        match self.vp_binder(*v) {
            Some("param") => self.refuse_param_assign(*v, pos),
            Some("loopvar") => self.refuse_loop_var_assign(*v, pos),
            Some("capture") => {
                let name =
                    crate::variables::author_spelling(self.vars.written_name(self.vp_declared(*v)));
                self.refuse_capture_assign(&name, pos);
            }
            _ => {}
        }
    }

    /// `@FR-B-Declare` (@C221) — `x: T = …` declares a variable, so it is refused where a local
    /// `x` still exists (`v`, made before this left-hand side: below `made`).  Read as a write to
    /// that local it would give it the new type without a word, whatever its own type had promised
    /// (loft#3668).  A parameter, a loop variable and a pattern capture have their own refusal,
    /// [`Self::refuse_binder_assign`]; a `&` parameter has none, and is refused here.  Asked on pass 1: pass 2 knows
    /// every local before its bind.
    pub(crate) fn refuse_redeclared_local(&mut self, v: u16, made: u16, pos: &Position) -> bool {
        if !self.first_pass
            || v >= made
            || self.bind_after_end.is_some_and(|(ended, _)| ended == v)
            || self.binder_assign_refused(v, "=")
            || (self.vars.is_argument(v) && self.vp_binder(v).is_none())
        {
            return false;
        }
        let name = crate::variables::author_spelling(self.vars.written_name(v));
        crate::diagnostic_at!(
            self.lexer,
            pos,
            Level::Error,
            "`{name}` is declared already and still exists here: write `{name} = …` to change it, \
             or give the new variable a name of its own"
        );
        true
    }

    fn refuse_capture_assign(&mut self, name: &str, pos: &Position) {
        crate::diagnostic_at!(
            self.lexer,
            pos,
            Level::Error,
            "`{name}` is a pattern capture and is not assigned: give the new value a \
             name of its own (`next = …`)"
        );
        self.new_name_fix();
    }

    /// Is this assignment to the parameter `v` the filling of a default: its value is
    /// `v ?? …`, or a test proved `v` null where it stands?  Asked with the lexer just past
    /// the `=`.
    fn fills_a_default(&mut self, v: u16) -> bool {
        let name = self.vars.written_name(v).to_string();
        self.lexer.peek_coalesce_of(&name) || self.narrowed_null.contains(&v)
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
        } else if self.fills_a_default(v) {
            // `@FR-F-ParamNoAssign` — `x = x ?? 0`, and an assignment where a test proved `x`
            // null, fill a default: `x: &τ?` would write it into the caller's variable and
            // refuse `f(null)`, the call the default is for.  The one cure, in the idiom's own
            // spelling.
            crate::diagnostic_at!(
                self.lexer,
                pos,
                Level::Error,
                "`{name}` is a parameter and is not assigned: give the value with its default a \
                 name of its own (`next = {name} ?? …`)"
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
        if let Some(cure) = self.vars.loop_element_place(v).map(replace_spelling) {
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

    /// The element loop variable `name` stands for while it walks `spelling` of type
    /// `walked`, spelled as a place of the program's: by its index in a vector
    /// (`units[u#index]`), by its key in a keyed collection (`h[u.k]`).  `None` when the walk
    /// is not over a place the program names (a call's answer, a slice, a range, a text),
    /// where the loop variable stands for no element of the program's own.
    pub(crate) fn loop_element_place(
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
            Some(format!("{coll}[{key}]"))
        };
        match walked.base() {
            Type::Vector(..) => Some(format!("{coll}[{name}#index]")),
            Type::Hash(_, keys, _) => keyed(keys.iter().map(String::as_str).collect()),
            Type::Sorted(_, keys, _) | Type::Index(_, keys, _) => {
                keyed(keys.iter().map(|(k, _)| k.as_str()).collect())
            }
            _ => None,
        }
    }

    /// Refuse a link made of `v` whole when `v` is a parameter that is not `&`, a loop
    /// variable or a pattern capture (`@FR-B-Ref-Source`), at `pos`.  Answers whether it
    /// refused.  Each message names the spellings that compile: for a parameter `&`, for a
    /// loop variable over a collection the element's own place, and a copy with a name of
    /// its own (a place return, which a copy cannot answer, names the value return).
    pub(crate) fn refuse_binder_link(&mut self, v: u16, how: &LinkOf, pos: &Position) -> bool {
        if self.first_pass {
            return false;
        }
        let kind = match self.vp_binder(v) {
            Some("param") => "a parameter",
            Some("loopvar") => "a loop variable",
            Some("capture") => "a pattern capture",
            // A `-> &τ` body's exits are checked once the body is parsed, its loops closed:
            // a `return x` inside `for x in …` names a variable that served as the loop's.
            None if matches!(how, LinkOf::Return)
                && !self.vars.is_compiler_generated(self.vp_declared(v))
                && self.vars.was_loop_var(self.vp_declared(v)) =>
            {
                "a loop variable"
            }
            _ => return false,
        };
        let d = self.vp_declared(v);
        // Only a link that can replace what it names is refused: a `const` parameter and a
        // view of a const value (a loop over a `const` collection) have their own refusal in
        // every form (`@FR-Const-Value`), and a `-> &const τ` exit writes nothing.
        if (kind == "a parameter" && self.vars.is_const_any(d))
            || self.const_views.contains_key(&(self.context, d))
            || (matches!(how, LinkOf::Return) && self.data.def(self.context).returned_const)
        {
            return false;
        }
        let name = crate::variables::author_spelling(self.vars.written_name(d));
        let shown = self.vars.tp(d).source_name(&self.data);
        let what = match how {
            LinkOf::Bind => "no link is made of it".to_string(),
            LinkOf::Arg { callee, param } if param.is_empty() => {
                format!("is not handed to a `&` parameter of `{callee}`")
            }
            LinkOf::Arg { callee, param } => {
                format!("is not handed to the `&` parameter `{param}` of `{callee}`")
            }
            LinkOf::Receiver { callee } => {
                format!("is not the receiver of `{callee}`, which takes `self: &…`")
            }
            LinkOf::Return => "is not returned as a place".to_string(),
        };
        let mut cures = Vec::new();
        // A generator takes no `&` parameter (`@FR-G-Yield`), so it is offered none.
        let generator = matches!(
            self.data.def(self.context).returned.base(),
            Type::Iterator(..)
        );
        if kind == "a parameter" && !self.is_lambda_context() && !generator {
            cures.push(format!(
                "declare `{name}: &{shown}` to reach the caller's value"
            ));
        }
        // A keyed element is handed to no `&` parameter (@C186: a whole write would move it
        // off its key), so only a vector's element is named as the one to hand on.
        if kind == "a loop variable"
            && let Some(place) = self.vars.loop_element_place(v).map(str::to_string)
        {
            match how {
                LinkOf::Bind => cures.push(format!("link the element, `&{place}`")),
                LinkOf::Return => cures.push(format!("return the element, `{place}`")),
                _ if place.ends_with("#index]") => {
                    cures.push(format!("hand on the element, `{place}`"));
                }
                _ => {}
            }
        }
        cures.push(if matches!(how, LinkOf::Return) {
            format!("return by value (`-> {shown}`)")
        } else {
            format!("give a copy a name of its own (`copy = {name}`)")
        });
        crate::diagnostic_at!(
            self.lexer,
            pos,
            Level::Error,
            "`{name}` is {kind} and {what}: {}",
            cures.join(", or ")
        );
        true
    }
}

/// How a link would be made of a binder (`@FR-B-Ref-Source`): the four forms the refusal
/// tells apart in its message.
pub(crate) enum LinkOf {
    /// `l = &p`.
    Bind,
    /// `set(p)`, where `set` takes `param: &τ`; `param` is empty for a function value's
    /// parameter, which has no name.  A plain parameter handed on so is refused here rather than
    /// given a copy of its own (`@C188`, superseded by this rule).
    Arg { callee: String, param: String },
    /// `p.reset()`, where `reset` takes `self: &τ`.
    Receiver { callee: String },
    /// A `-> &τ` exit `{ p }`.
    Return,
}

/// The write that replaces the element at `place` (`Parser::loop_element_place`): by index in
/// a vector, through a link by its key in a keyed collection, which keeps the key
/// (`@FR-Col-Assign`).  A vector's place is the one spelled with `#index`.
fn replace_spelling(place: &str) -> String {
    if place.ends_with("#index]") {
        format!("{place} = …")
    } else {
        format!("l = &{place}; l = …")
    }
}
