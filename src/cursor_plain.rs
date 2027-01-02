// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I64 — Bytecode compiler (IR to bytecode): a rewrite every backend reads

//! `@FR-R-CursorPlain` — a cursor over a vector or a text notes, on every item, the position
//! `#index` answers and the item `#remove` takes.  Both are read only through a type that
//! keeps them, and a cursor cannot gain what its type does not keep (`@FR-I-Keep`).  So a
//! fresh cursor whose receiver — the parameter it is the argument of, or the variable the
//! program binds it to — is typed without `#index` and `#remove` is made by the twin that
//! notes nothing (`__cursor_vector_plain`, `__cursor_vector_rev_plain`, `__cursor_text_plain`
//! in `default/05_coroutine.loft`): the same items in the same order.
//!
//! Runs before the scope pass, where a cursor argument still stands in its call.
//! `LOFT_NO_CURSOR_PLAIN=1` keeps every note; `LOFT_TRACE_CURSOR_PLAIN=1` names each fresh
//! cursor a receiver takes, and whether it notes.

use crate::data::{CursorKeeps, Data, DefType, Type, Value};
use crate::variables::Function;

fn off() -> bool {
    crate::env_once!(std::env::var("LOFT_NO_CURSOR_PLAIN").is_ok_and(|v| v != "0"))
}

fn trace() -> bool {
    crate::env_once!(std::env::var("LOFT_TRACE_CURSOR_PLAIN").is_ok_and(|v| v != "0"))
}

/// The twin of the noting cursor `d` that notes nothing, where the program has one.
fn plain_twin(data: &Data, d: u32) -> Option<u32> {
    let def = data.def(d);
    let name = def.name.as_str();
    if def.def_type != DefType::Function
        || !(name.ends_with("n___cursor_vector")
            || name.ends_with("n___cursor_vector_rev")
            || name == "n___cursor_text")
    {
        return None;
    }
    let twin = data.def_nr_seen_by(d, &format!("{name}_plain"));
    (twin != u32::MAX).then_some(twin)
}

/// What a receiver typed `t` keeps of a cursor's notes: `None` when it is no cursor type (a
/// generic parameter, say, which may stand for one that keeps them).
fn kept(t: &Type) -> Option<CursorKeeps> {
    match t.peel_link().base() {
        Type::Iterator(_, _, k) => Some(CursorKeeps(
            k.0 & (CursorKeeps::INDEX | CursorKeeps::REMOVE),
        )),
        _ => None,
    }
}

struct Pass<'a> {
    data: &'a Data,
    vars: &'a Function,
    fname: &'a str,
    done: usize,
}

impl Pass<'_> {
    /// `made`, received where the type is `t`: the plain twin when it is a fresh noting cursor
    /// and `t` keeps neither note.
    fn receive(&mut self, made: &mut Value, t: &Type) {
        let Value::Call(d, _) = made.unspan_mut() else {
            return;
        };
        let Some(twin) = plain_twin(self.data, *d) else {
            return;
        };
        let name = &self.data.def(*d).name;
        match kept(t) {
            Some(k) if k.0 == 0 => {
                if trace() {
                    eprintln!("cursor-plain: {} {name} notes nothing", self.fname);
                }
                *d = twin;
                self.done += 1;
            }
            Some(k) => {
                if trace() {
                    eprintln!(
                        "cursor-plain: {} {name} notes: its receiver keeps {}",
                        self.fname,
                        k.render()
                    );
                }
            }
            None => {
                if trace() {
                    eprintln!(
                        "cursor-plain: {} {name} notes: its receiver names no cursor type",
                        self.fname
                    );
                }
            }
        }
    }

    fn walk(&mut self, node: &mut Value) {
        let node = node.unspan_mut();
        match node {
            Value::Call(f, args) => {
                let callee = self.data.def(*f);
                let callee_body = self.data.body(*f);
                if callee.def_type == DefType::Function
                    && !matches!(callee_body.code(), Value::Null)
                {
                    let params = callee_body.variables.arguments();
                    for (a, &p) in args.iter_mut().zip(&params) {
                        let t = callee_body.variables.tp(p).clone();
                        self.receive(a, &t);
                    }
                }
            }
            // A variable the compiler made holds what its expression made, whatever its own
            // type says: only a variable of the program is a receiver.
            Value::Set(v, made) if !self.vars.is_compiler_generated(*v) => {
                let t = self.vars.tp(*v).clone();
                self.receive(made, &t);
            }
            _ => {}
        }
        node.for_each_child_mut(&mut |c| self.walk(c));
    }
}

/// Make every fresh cursor whose receiver keeps no note by its plain twin.  Answers the sites
/// changed.
pub fn rewrite_program(data: &mut Data) -> usize {
    if off() {
        return 0;
    }
    let mut total = 0;
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if def.def_type != DefType::Function
            || matches!(def_body.code(), Value::Null)
            || def_body.variables.done
            || !def_body
                .code()
                .any_node(&mut |n| matches!(n, Value::Call(c, _) if plain_twin(data, *c).is_some()))
        {
            continue;
        }
        let mut code = std::mem::replace(&mut data.bodies[d as usize].code, Value::Null);
        let def = data.def(d);
        let def_body = data.body(d);
        let mut pass = Pass {
            data,
            vars: &def_body.variables,
            fname: &def.name,
            done: 0,
        };
        pass.walk(&mut code);
        total += pass.done;
        data.bodies[d as usize].code = code;
    }
    crate::rewrite_census::fired("R-CursorPlain", total);
    total
}
