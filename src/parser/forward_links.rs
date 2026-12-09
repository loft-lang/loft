// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `(F-Order)` (`@C168`), `@FR-B-Ref-Write` — the pass-1 facts of a `&` link whose node type is
//! declared BELOW the function that links it.
//!
//! Pass 1 decides what a local link is (`Parser::slot_links`) and which linked locals live in a
//! head node (`Parser::mint_head_cells`) from the binds it parses, and pass 2 lowers against
//! those facts.  With `struct L` declared below, pass 1 parses `cur = &l.next` before `L` has
//! fields: the read is an unresolved `Value::Drop` with no field left in it, and `l` has a stub's
//! type.  Judged there, the bind counted as a link to something other than a field and `l` as no
//! head-node candidate, so the same program answered differently by where `L` was declared: a
//! `cur = null` through the link wrote nothing, a stepped link was refused its whole write, the
//! `cur = cur.next` unlink went unrefused and `cur = &l` was refused as a retype.  Here such a
//! bind keeps the field names it read and is judged at the end of pass 1, when every declaration
//! is in, as it would have been with the types declared above.

use crate::data::{Data, DefType, Type, Value};
use crate::diagnostics::{Level, diagnostic_format};
use crate::parser::Parser;

/// The struct or struct-enum a local of type `tp` names, read through `&`, `?` and a stub a
/// declaration has since adopted: `None` for anything else, and for a stub still undeclared.
fn node_def(data: &Data, tp: &Type) -> Option<u32> {
    let (inner, _) = tp.peel_link().peel_optional();
    let d = match inner.base() {
        Type::Reference(d, _) | Type::Unknown(d) | Type::Enum(d, true, _) => *d,
        _ => return None,
    };
    (d != 0 && matches!(data.def_type(d), DefType::Struct | DefType::Enum)).then_some(d)
}

impl Parser {
    /// Pass 1 — does `tp` name a type whose declaration has not been parsed yet (a stub)?  Such
    /// a local may still turn out to be a head-node candidate (`Parser::head_candidate`).
    pub(crate) fn names_undeclared_type(&self, tp: &Type) -> bool {
        let (inner, _) = tp.peel_link().peel_optional();
        matches!(inner.base(), Type::Reference(d, _) | Type::Unknown(d)
            if *d != 0 && self.data.def_type(*d) == DefType::Unknown)
    }

    /// Pass 1 — the field read `<receiver>.<member>` off a receiver of no known type: keep the
    /// local the chain starts at and its field names, one per `.`.  A method call (`member` is
    /// `None`) or a chain that starts elsewhere keeps nothing.
    pub(crate) fn note_unresolved_read(&mut self, receiver: &Value, member: Option<String>) {
        let Some(name) = member else {
            self.unresolved_read = None;
            return;
        };
        match receiver.unspan() {
            Value::Var(r) => self.unresolved_read = Some((*r, vec![name])),
            Value::Drop(_) if self.unresolved_read.is_some() => {
                if let Some((_, path)) = &mut self.unresolved_read {
                    path.push(name);
                }
            }
            _ => self.unresolved_read = None,
        }
    }

    /// Pass 1 — the local and field names `rhs` reads when it is the last unresolved field read:
    /// a `Value::Drop` per `.` around the local the chain starts at.
    fn unresolved_path(&self, rhs: &Value) -> Option<(u16, Vec<String>)> {
        let (root, path) = self.unresolved_read.as_ref()?;
        let mut at = rhs.unspan();
        let mut depth = 0;
        while let Value::Drop(inner) = at {
            depth += 1;
            at = inner.unspan();
        }
        (matches!(at, Value::Var(v) if v == root) && depth == path.len())
            .then(|| (*root, path.clone()))
    }

    /// Pass 1 — `link = &<unresolved field read>`: record the bind to be judged at the end of
    /// pass 1.  `true` when recorded; the link's facts exist from here, so a whole write before
    /// or after it folds in as for any other bind.
    pub(crate) fn defer_unresolved_bind(&mut self, link: u16, rhs: &Value) -> bool {
        let Some((root, path)) = self.unresolved_path(rhs) else {
            return false;
        };
        let name = self.vars.name(link).to_string();
        self.slot_links.note(self.context, link, &name);
        self.unresolved_binds.push((self.context, name, root, path));
        true
    }

    /// End of pass 1, every declaration in — judge each deferred bind as `note_slot_link` would
    /// have with the types declared above: a bind to a field held out of line is a FIELD bind,
    /// any other names a place in line.  A link stepping from its own node (`cur = &cur.next`)
    /// reads that node's type off the link's other binds, so the rounds repeat while one settles.
    pub(crate) fn settle_unresolved_binds(&mut self) {
        self.settle_late_links();
        let mut binds = std::mem::take(&mut self.unresolved_binds);
        let mut node_of_link: std::collections::HashMap<(u32, String), u32> =
            std::collections::HashMap::new();
        // A link bound to a whole local (`cur = &l`) names that local's node.
        for (f, link, src) in &self.head_links {
            if let Some(n) = node_def(&self.data, &self.late_local_type(*f, *src)) {
                node_of_link.entry((*f, link.clone())).or_insert(n);
            }
        }
        let mut verdicts: Vec<((u32, String), bool)> = Vec::new();
        loop {
            let before = binds.len();
            binds.retain(|(f, link, root, path)| {
                let vars = &self.data.definitions[*f as usize].variables;
                let start = if vars.exists(*root) {
                    node_def(&self.data, &self.late_local_type(*f, *root)).or_else(|| {
                        (vars.name(*root) == link)
                            .then(|| node_of_link.get(&(*f, link.clone())).copied())
                            .flatten()
                    })
                } else {
                    None
                };
                let Some(mut d) = start else {
                    return true;
                };
                let mut field = false;
                for (i, name) in path.iter().enumerate() {
                    let a = self.data.attr(d, name);
                    if a == usize::MAX {
                        field = false;
                        break;
                    }
                    let tp = self.data.attr_type(d, a);
                    if i + 1 == path.len() {
                        field = self.data.field_is_out_of_line(d, a);
                        if let Some(n) = node_def(&self.data, &tp) {
                            node_of_link.entry((*f, link.clone())).or_insert(n);
                        }
                        break;
                    }
                    match node_def(&self.data, &tp) {
                        Some(n) => d = n,
                        None => break,
                    }
                }
                verdicts.push(((*f, link.clone()), field));
                false
            });
            if binds.is_empty() || binds.len() == before {
                break;
            }
        }
        // What never settled (a chain through something that is no struct) names no field.
        verdicts.extend(binds.into_iter().map(|(f, link, _, _)| ((f, link), false)));
        for ((f, link), field) in verdicts {
            if let Some(facts) = self.slot_links.get_mut(f, &link) {
                if field {
                    facts.field = true;
                } else {
                    facts.other = true;
                    facts.inline = true;
                }
            }
        }
    }
}

impl Parser {
    /// End of pass 1 — a link whose first write is `link = &src`, `src` bound to an item
    /// declared below, had no type on pass 1, so a later write gave it that one: `cur = null`
    /// typed it null, and pass 2 refused the bind as a retype from null.  With the item known,
    /// the link takes the type the bind gives it with the item declared above, `&τ`, and pass
    /// 2 judges every later write against that (`@FR-F-Order`: the same diagnostics in every
    /// order).
    fn settle_late_links(&mut self) {
        for (f, link, src) in std::mem::take(&mut self.late_link_binds) {
            let tp = self.late_local_type(f, src);
            let vars = &self.data.definitions[f as usize].variables;
            if !matches!(tp.base(), Type::Reference(..))
                || !matches!(vars.tp(link).base(), Type::Unknown(0) | Type::Null)
            {
                continue;
            }
            self.data.definitions[f as usize]
                .variables
                .set_type(link, Type::RefVar(Box::new(tp.depending(src))));
        }
    }

    /// Pass 1 — `x = fwd()` or `x = L { … }` for a function or struct declared further down:
    /// pass 1 has no type for the value, so the local stays unknown, and only a value that IS
    /// that call or literal names the type the local will have.  Pass 1 builds nothing for
    /// one, so the bind's value is the destination hint left in place (`x` itself) or absent,
    /// or the call itself when the function is declared and only its return type is not;
    /// `fwd().f`, `[L {…}]` or `g(L {…})` leave a value of their own.
    pub(crate) fn note_forward_bind(&mut self, to: &Value, rhs: Option<&Value>) {
        let Some(item) = self.last_forward_value.take() else {
            return;
        };
        let Value::Var(v) = to.unspan() else {
            return;
        };
        let d = self.data.def_nr(&item);
        let bare = match rhs.map(Value::unspan) {
            None | Some(Value::Null) => true,
            Some(Value::Var(r)) => r == v,
            // A function declared above whose return names a type declared below: its call.
            Some(Value::Call(c, _)) => *c == d,
            _ => false,
        };
        if !bare
            || !self.vars.exists(*v)
            || self.vars.is_argument(*v)
            || !matches!(self.vars.tp(*v).base(), Type::Unknown(0))
        {
            return;
        }
        self.late_local_sources.push((self.context, *v, item));
    }

    /// Pass 1 — the call of `def` (`d`, `u32::MAX` when not declared yet) as a forward value:
    /// a function declared below, or one whose return names a type declared below.
    pub(crate) fn forward_value(&self, d: u32, def: &str) -> Option<String> {
        (d == u32::MAX
            || (self.data.def_type(d) == DefType::Function
                && self.names_undeclared_type(self.data.def(d).returned())))
        .then(|| def.to_string())
    }

    /// End of pass 1 — the type local `v` of function `f` has: its own, or, when pass 1 left it
    /// unknown, that of the item declared below it was bound to (`note_forward_bind`).
    pub(crate) fn late_local_type(&self, f: u32, v: u16) -> Type {
        let vars = &self.data.definitions[f as usize].variables;
        let own = vars.tp(v).clone();
        if !matches!(own.base(), Type::Unknown(0)) {
            return own;
        }
        for (lf, lv, item) in &self.late_local_sources {
            if *lf != f || *lv != v {
                continue;
            }
            let d = self.data.def_nr(item);
            if d == u32::MAX {
                continue;
            }
            return match self.data.def_type(d) {
                DefType::Function
                    if !matches!(self.data.def(d).returned().base(), Type::Unknown(0)) =>
                {
                    self.data.def(d).returned().without_deps()
                }
                DefType::Struct => Type::Reference(d, crate::data::Deps::none()),
                _ => continue,
            };
        }
        own
    }
}

impl Parser {
    /// Pass 2 — `link = &…`: remember whether the bind names a DENSE head-node local.
    pub(crate) fn note_dense_head_link(&mut self, link: u16, code: &Value) {
        if self.first_pass || link == u16::MAX {
            return;
        }
        match self.head_cell_of(code) {
            Some(l) if self.vars.head_dense(l) => {
                self.dense_head_link.insert((self.context, link), l);
            }
            _ => {
                self.dense_head_link.remove(&(self.context, link));
            }
        }
    }

    /// Pass 2 — `link = null` while the link names a dense local: the local is declared
    /// non-null, and a `&τ` link to it holds no null.  Pass 1 refuses it as a retype of the link
    /// when it types the link `&τ` there — that is, when `τ` is declared above; the head node
    /// the local lives in holds a `τ?` field, so pass 2 says it itself, in pass 1's words.
    pub(crate) fn refuse_null_into_dense_head(&mut self, code: &Value, tp: &Type) {
        if self.first_pass || !matches!(tp.base(), Type::Null) {
            return;
        }
        let Value::Var(link) = code else {
            return;
        };
        let Some(&l) = self.dense_head_link.get(&(self.context, *link)) else {
            return;
        };
        let cell = self.vars.head_cell(l);
        if cell == u32::MAX {
            return;
        }
        let node = self.data.attr_type(cell, 0).peel_optional().0.clone();
        let from = self.data.written_type_name(&Type::RefVar(Box::new(node)));
        let name = self.vars.name(*link).to_string();
        diagnostic!(
            self.lexer,
            Level::Error,
            "Variable '{name}' cannot change type from {from} to null; use a new variable name or cast with 'as'"
        );
    }
}
