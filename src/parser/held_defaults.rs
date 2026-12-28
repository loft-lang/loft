// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `f = move; f(a, b)` — the defaults of the function a VARIABLE holds (`@FR-F-Default-Held`,
//! loft#3240).  A variable knows a default where every function its body assigns to it has that
//! same default there.  The call fills it as a direct call does; whether the variable can hold
//! anything else is asked once its body has been read, so an assignment further down counts too.

use super::{Parser, Type, Value};
use crate::data::Position;
use crate::diagnostics::{Level, diagnostic_format};
use crate::variables::{Function, VarName};

/// A call through a variable that left arguments out.
pub(crate) struct HeldDefault {
    /// The function being parsed; the one around it, once a lambda's captured call moves out.
    frame: u32,
    var: u16,
    name: String,
    /// The function whose defaults it was given, and the arguments left out.
    given: u32,
    omitted: std::ops::Range<usize>,
    pos: Position,
}

impl Parser {
    /// The functions fn local `v`, called `name`, may hold by its assignments so far; `None`
    /// where one of them, a parameter, a written type or a local bound some other way says
    /// nothing.  `vars` is the table `v` is in; `u16::MAX` there is a capture the frame relays.
    fn held_functions(&self, vars: &Function, v: u16, name: &str) -> Option<Vec<u32>> {
        let mut held = Vec::new();
        if self.capture_context.iter().any(|(n, _)| n == name) {
            held.extend(self.capture_held.get(name)?);
        } else if v == u16::MAX {
            return None;
        }
        let (mut seen, mut work) = (Vec::new(), vec![v]);
        work.retain(|&v| v != u16::MAX);
        while let Some(d) = work.pop() {
            if seen.contains(&d) {
                continue;
            }
            seen.push(d);
            let captured = self.capture_context.iter().any(|(n, _)| n == vars.name(d));
            if vars.is_argument(d) && !captured || vars.is_annotated(d) {
                return None;
            }
            match vars.fn_sources(d) {
                Some(given) if given.opaque => return None,
                Some(given) => {
                    held.extend(&given.made);
                    work.extend(&given.named);
                    if captured && d != v {
                        held.extend(self.capture_held.get(vars.name(d))?);
                    }
                }
                None if captured && d == v => {}
                None if captured => held.extend(self.capture_held.get(vars.name(d))?),
                None => return None,
            }
        }
        held.sort_unstable();
        held.dedup();
        (!held.is_empty()).then_some(held)
    }

    /// [`Self::held_functions`] of the body being parsed.  A lambda that writes its capture says
    /// nothing: the write goes to its record, not to a local.
    fn held_here(&self, v: u16, name: &str) -> Option<Vec<u32>> {
        let rebound = self.rebound_captures.get(&self.context);
        if rebound.is_some_and(|names| names.iter().any(|n| n == name))
            || self
                .written_fn_captures
                .iter()
                .any(|(d, n)| *d == self.context && n == name)
        {
            return None;
        }
        self.held_functions(&self.vars, v, name)
    }

    /// `f = …` in a lambda where `f` is a fn local it captured: on pass 2 the place written is a
    /// field of the closure's record, which has no variable to note the function on.
    pub(super) fn note_captured_fn_write(&mut self, to: &Value, op: &str) {
        if op != "=" || self.first_pass || self.closure_param == u16::MAX {
            return;
        }
        let record = self.data.def(self.context).closure_record();
        if record == u32::MAX {
            return;
        }
        let captured: Vec<String> = self
            .capture_context
            .iter()
            .filter(|(_, t)| matches!(t.base(), Type::Function(..)))
            .map(|(n, _)| n.clone())
            .collect();
        for name in captured {
            let attr = self.capture_attr(self.context, record, &name);
            if attr != usize::MAX
                && self.get_field(record, attr, Value::Var(self.closure_param)) == *to.unspan()
            {
                self.written_fn_captures.push((self.context, name));
                return;
            }
        }
    }

    /// The functions each captured fn local of `ctx` may hold, by name.
    pub(super) fn held_by_captures(
        &self,
        ctx: &[(String, Type)],
        outer: &Function,
    ) -> std::collections::HashMap<String, Vec<u32>> {
        let mut held = self.capture_held.clone();
        for (name, tp) in ctx {
            let v = outer.var(VarName::written(name));
            if v == u16::MAX || !matches!(tp.base(), Type::Function(..)) {
                continue;
            }
            match self.held_functions(outer, v, name) {
                Some(made) => held.insert(name.clone(), made),
                None => held.remove(name),
            };
        }
        held
    }

    /// The arguments of a call through fn local `v` with the ones it left out filled in; `None`
    /// where it left none out or `v` knows no default for one.
    pub(super) fn fill_held_defaults(
        &mut self,
        v: u16,
        name: &str,
        params: usize,
        (list, types): (&[Value], &[Type]),
        pos: &Position,
    ) -> Option<(Vec<Value>, Vec<Type>)> {
        let omitted = list.len()..params;
        if omitted.is_empty() {
            return None;
        }
        let held = self.held_functions(&self.vars, v, name)?;
        let knows = |d: u32| {
            omitted.clone().all(|a| {
                self.data.def(d).attributes().get(a).is_some_and(|a| {
                    a.value != Value::Null || matches!(a.typedef, Type::Optional(_))
                })
            })
        };
        if !held.iter().all(|&d| knows(d)) {
            return None;
        }
        let (mut list, mut types) = (list.to_vec(), types.to_vec());
        self.add_defaults_to(held[0], params, &mut list, &mut types);
        for a in omitted.clone() {
            if list[a] == Value::Null {
                types[a] = Type::Null;
            }
        }
        if !self.first_pass {
            self.held_defaults.push(HeldDefault {
                frame: self.context,
                var: v,
                name: name.to_string(),
                given: held[0],
                omitted,
                pos: *pos,
            });
        }
        Some((list, types))
    }

    /// The body of the function being parsed is read: every call in it that was given a default
    /// is held against all its variable may hold.  A captured variable's is asked again at the end
    /// of the body around the lambda ([`Self::hand_out_held_defaults`]).
    pub(super) fn check_held_defaults(&mut self, body: &Value) {
        // A variable handed on by `&` holds what the other side wrote.
        body.any_node(&mut |n| {
            if let Value::Call(op, args) = n
                && let [Value::Var(v)] = args.as_slice()
                && matches!(self.vars.tp(*v).base(), Type::Function(..))
                && self.data.def(*op).name() == "OpCreateStack"
            {
                self.vars.note_linked_fn(*v);
            }
            false
        });
        let captured: Vec<String> = self
            .capture_context
            .iter()
            .filter(|(_, t)| matches!(t.base(), Type::Function(..)))
            .map(|(n, _)| n.clone())
            .collect();
        let calls = std::mem::take(&mut self.held_defaults);
        for call in calls {
            if call.frame != self.context {
                self.held_defaults.push(call);
                continue;
            }
            let same = |d: u32| {
                call.omitted.clone().all(|a| {
                    let value = |d: u32| self.data.def(d).attributes().get(a).map(|a| &a.value);
                    value(d) == value(call.given)
                })
            };
            if self
                .held_here(call.var, &call.name)
                .is_some_and(|held| held.into_iter().all(same))
            {
                if captured.contains(&call.name) {
                    self.held_defaults.push(call);
                }
                continue;
            }
            crate::diagnostic_at!(
                self.lexer,
                &call.pos,
                Level::Error,
                "'{}' may hold functions with different defaults for argument {} — write the argument",
                call.name,
                call.omitted.start + 1
            );
        }
    }

    /// Lambda `d` is read and `outer` is the table of the function around it, which may assign
    /// the variable of a captured call further down.
    pub(super) fn hand_out_held_defaults(&mut self, d: u32, outer_context: u32, outer: &Function) {
        for call in &mut self.held_defaults {
            if call.frame == d {
                call.frame = outer_context;
                call.var = outer.var(VarName::written(&call.name));
            }
        }
    }
}
