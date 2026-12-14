// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@C192`, `@FR-I-Remove`, `@FR-B-Ref-Write` — on a LIST, a removal through a link is the word
//! `slot#remove`, and the whole write `slot = slot.next` through a link is refused.
//!
//! On a list node — a struct with one field of its own kind ([`Data::list_link_field`]) — the
//! step `slot = &slot.next` and the unlink `slot = slot.next` differ by one `&`, and the unlink
//! drops nothing a lint could see: a forgotten `&` emptied a list in silence.  The removal is
//! spelled `slot#remove`, the word a loop variable and a cursor already have for "take the item
//! I stand on out of what holds it"; it parses as the unlink it is, so both backends keep one
//! lowering.  A tree keeps `slot = slot.left`: which child moves up is the program's to say.

use super::expressions::stashed_slot_read;
use crate::data::{Type, Value};
use crate::diagnostics::{Fix, FixKind, Level, diagnostic_format};
use crate::parser::Parser;

/// One step of a field path: the field's position in its record, or its attribute number.
#[derive(Clone, Copy)]
enum FieldStep {
    Pos(i32),
    Attr(usize),
}

impl Parser {
    /// The field path `v.next…` an `=` through the link `v` reads, when `v` names a list node:
    /// one name per step, the link's own field first.  `None` for any other right side.
    fn list_unlink_path(&self, v: u16, rhs: &Value) -> Option<Vec<String>> {
        let d = self.slot_link_node(v).or_else(|| self.var_link_node(v))?;
        self.data.list_link_field(d)?;
        let mut steps = Vec::new();
        let (mut base, mut step) = self.field_step(rhs)?;
        loop {
            steps.push(step);
            if self.link_root(&base) == Some(v) {
                break;
            }
            (base, step) = self.field_step(&base)?;
        }
        let mut names = Vec::new();
        let mut node = d;
        for step in steps.iter().rev() {
            let a = match *step {
                FieldStep::Attr(a) => a,
                FieldStep::Pos(pos) => {
                    let kt = self.data.def(node).known_type();
                    (0..self.data.attributes(node)).find(|a| {
                        i32::from(self.database.position(kt, &self.data.attr_name(node, *a))) == pos
                    })?
                }
            };
            if a >= self.data.attributes(node) {
                return None;
            }
            names.push(self.data.attr_name(node, a));
            let next = self.data.out_of_line_def(&self.data.attr_type(node, a))?;
            node = self.data.nullable_payload_struct(next).unwrap_or(next);
        }
        Some(names)
    }

    /// A local `&τ` link bound to a whole VARIABLE that keeps its frame slot (a parameter, a
    /// local copied whole or captured): the node `τ` names, held out of line.  Such a link is
    /// typed `&τ` where a field link is a view, and is no slot link, so
    /// [`Parser::slot_link_node`] does not answer for it; it is a link to a list all the same.
    fn var_link_node(&self, v: u16) -> Option<u32> {
        if v == u16::MAX || !self.vars.exists(v) || self.vars.is_argument(v) {
            return None;
        }
        if !matches!(self.vars.tp(v).base(), Type::RefVar(_)) {
            return None;
        }
        let d = self.data.out_of_line_def(self.vars.tp(v))?;
        Some(self.data.nullable_payload_struct(d).unwrap_or(d))
    }

    /// The field read a step of a path is, and the value it reads from: `OpGetField(base, pos,
    /// kt)` read whole as a record (`OpRefFromChildRec`), out of a stash, or through the tag of
    /// a `__nullable<S>` record (`@C182`); in a generic body, before its node has a layout, the
    /// read `tvfield(d, attr, base)` that names the attribute itself.
    fn field_step(&self, read: &Value) -> Option<(Value, FieldStep)> {
        let mut at = read.clone();
        for _ in 0..6 {
            match at.unspan() {
                Value::Call(g, args) => match self.data.def(*g).name() {
                    "OpGetField" => {
                        let Some(Value::Int(pos)) = args.get(1).map(Value::unspan) else {
                            return None;
                        };
                        return Some((args.first()?.clone(), FieldStep::Pos(*pos)));
                    }
                    "OpRefFromChildRec" => at = args.first()?.clone(),
                    _ => return None,
                },
                Value::If(c, t, e) => {
                    at = crate::data::tag_read_payload(&self.data, c, t, e)?.clone()
                }
                Value::Block(bl) if bl.name == "tvfield" => {
                    let (Some(Value::Int(attr)), Some(base)) =
                        (bl.operators.get(1).map(Value::unspan), bl.operators.get(2))
                    else {
                        return None;
                    };
                    return Some((base.clone(), FieldStep::Attr(usize::try_from(*attr).ok()?)));
                }
                Value::Block(_) => at = stashed_slot_read(&at)?.clone(),
                _ => return None,
            }
        }
        None
    }

    /// `@C192` — refuse `slot = slot.next` through a link to a list node.  `true` when refused.
    pub(super) fn refuse_list_unlink(&mut self, op: &str, to: &Value, rhs: &Value) -> bool {
        if self.first_pass || op != "=" || self.amp_pending || self.unlink_word {
            return false;
        }
        let Value::Var(v) = to.unspan() else {
            return false;
        };
        let Some(path) = self.list_unlink_path(*v, rhs) else {
            return false;
        };
        let link = self.vars.name(*v).to_string();
        let word = if path.len() == 1 {
            format!("{link}#remove")
        } else {
            vec![format!("{link}#remove;"); path.len()].join(" ")
        };
        let gone = if path.len() == 1 {
            format!("the node `{link}` names")
        } else {
            format!("{} nodes from the one `{link}` names on", path.len())
        };
        let path = path.join(".");
        diagnostic!(
            self.lexer,
            Level::Error,
            "`{link} = {link}.{path}` through a link to a list removes {gone}, and differs from \
             the step `{link} = &{link}.{path}` by one `&` only: to remove, write `{word}`; to \
             step on, write `{link} = &{link}.{path}`"
        );
        self.lexer.fix_last(Fix {
            kind: FixKind::Conditional,
            title: format!("remove with `{word}`"),
            condition: Some(format!("the node `{link}` names is meant to go")),
            edit: None,
            concept: "references `&T`",
            concept_ref: "@F21",
        });
        self.lexer.fix_last(Fix {
            kind: FixKind::Conditional,
            title: format!("step with `{link} = &{link}.{path}`"),
            condition: Some("the code walks the list".to_string()),
            edit: None,
            concept: "references `&T`",
            concept_ref: "@F21",
        });
        true
    }

    /// `@C192`, `@FR-I-Remove` — `name#remove` on a link `v`: the unlink of the list node it
    /// names, parsed as `name = name.<link field>`.  `None` when `v` is no link, so the caller
    /// reports the loop-variable form; `Some(Null)` once refused (a link to a tree or to a
    /// record with no field of its own kind) or on the first pass, where the node's fields may
    /// not be known yet and only the whole write is recorded.
    pub(crate) fn remove_through_link(&mut self, name: &str, v: u16) -> Option<Value> {
        if v == u16::MAX || !self.vars.exists(v) {
            return None;
        }
        let param = self.vars.is_argument(v);
        let link = if param {
            matches!(self.vars.tp(v).base(), Type::RefVar(_))
        } else {
            // `@FR-F-Order` — on pass 1 a link bound only to fields of a type declared below is
            // not lowered yet, and a link to a parameter that also steps into a field is a
            // view on pass 2: their `&` binds gave both link facts.
            self.vars.is_amp_link(v)
                || self.slot_links.get(self.context, name).is_some()
                // A link to a whole variable that keeps its frame slot is typed `&τ`.
                || matches!(self.vars.tp(v).base(), Type::RefVar(_))
        };
        if !link {
            return None;
        }
        let node = self
            .data
            .out_of_line_def(self.vars.tp(v))
            .map(|d| self.data.nullable_payload_struct(d).unwrap_or(d));
        let field = node.and_then(|d| self.data.list_link_field(d).map(|a| (d, a)));
        if let Some((d, a)) = field {
            let field = self.data.attr_name(d, a);
            return Some(self.parse_unlink_word(name, &field));
        }
        if self.first_pass {
            if !param {
                self.slot_links.whole_write(self.context, v, name);
            }
            return Some(Value::Null);
        }
        let d = node?;
        let own: Vec<String> = (0..self.data.attributes(d))
            .filter(|a| {
                self.data.field_is_out_of_line(d, *a)
                    && self
                        .data
                        .out_of_line_def(&self.data.attr_type(d, *a))
                        .map(|f| self.data.nullable_payload_struct(f).unwrap_or(f))
                        == Some(d)
            })
            .map(|a| self.data.attr_name(d, a))
            .collect();
        let tp = self.data.def(d).name().to_string();
        if own.is_empty() {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`{name}#remove` removes a node of a list, and `{tp}` has no field of its own kind \
                 to take its place: write `{name} = null` to empty the place"
            );
        } else {
            let each = own
                .iter()
                .map(|f| format!("`{name} = {name}.{f}`"))
                .collect::<Vec<_>>()
                .join(" or ");
            diagnostic!(
                self.lexer,
                Level::Error,
                "`{name}#remove` removes a node of a list, and `{tp}` links to its own kind more \
                 than once, so which child takes its place is the program's to say: write {each}"
            );
        }
        Some(Value::Null)
    }

    /// Parse `name = name.field` where `name#remove` stands: a lexer over that text alone, set at
    /// the word's line so what it reports and records points there.
    fn parse_unlink_word(&mut self, name: &str, field: &str) -> Value {
        let at = *self.lexer.pos();
        let text = format!(
            "{}{name} = {name}.{field}",
            "\n".repeat(at.line.saturating_sub(1) as usize)
        );
        let mut lexer = crate::lexer::Lexer::default();
        lexer.parse_string(&text, at.file.as_str());
        let outer = std::mem::replace(&mut self.lexer, lexer);
        let was = std::mem::replace(&mut self.unlink_word, true);
        let mut code = Value::Null;
        self.expression(&mut code);
        self.unlink_word = was;
        let walked = std::mem::replace(&mut self.lexer, outer);
        if !self.first_pass {
            self.diagnostics.fill(walked.diagnostics());
        }
        code
    }
}
