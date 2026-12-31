// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@FR-I-Index`, `@FR-I-Item` — a move that a function called in a walk's body makes on the
//! walked list, through whatever it was handed: the list, a record that holds it, or a call
//! further down.
//!
//! The walk hands the called function's followed form (`place_follow`) a copy of its index, and
//! reads off that copy what the call did: how far the element moved, or that it is gone.  Index,
//! cursor and loop variables move with it, as beside a move of the walk's own body
//! (`walk_follow`).  A call that may do more than the copy can tell is left to the walk table.
//!
//! The walks are decided function by function, and a form is a copy of a decided function: the
//! calls are marked while the walks are decided and pointed at their forms after the last one.
//!
//! `LOFT_NO_WALK_CALL_FOLLOW=1` leaves every such call as it was.

use super::place_follow::{Follow, Kinds};
use super::walk_follow::{LoopViews, Own, Walked};
use super::{Parser, Type, Value, v_block, v_if, v_set};
use crate::data::I32;

/// The block a followed call stands in.
const MARK: &str = "walk follow call";

/// The calls in one walk's body that move the walked list.
pub(crate) struct WalkCalls {
    /// The walk's index variable.
    index: u16,
    /// The walked element, its index in `at`.
    follow: Follow,
    /// The copy of the index the calls are handed.
    at: u16,
    /// Each call, and whether it removes: at most one element then, and nothing else.
    calls: Vec<(Value, bool)>,
}

/// A marked call: the function it stands in, the copy of the index, and what the copy follows.
pub(crate) type MarkedCall = (u32, u16, Follow);

impl WalkCalls {
    fn removes(&self, n: &Value) -> Option<bool> {
        let n = n.unspan();
        self.calls.iter().find(|(c, _)| c == n).map(|(_, r)| *r)
    }
}

impl Parser {
    /// Notes the calls in `body` that move the list `vec_expr` walks, `code` the function they
    /// stand in.  `false`: there is none, or one that is not followed.
    pub(super) fn note_walk_calls(
        &mut self,
        body: &[Value],
        code: &Value,
        (vec_expr, index): (&Value, u16),
        followed: &dyn Fn(&Self, &Value) -> bool,
    ) -> bool {
        self.walk_calls = None;
        if !super::walk_follow::call_follow_enabled() {
            return false;
        }
        let Some((follow, facts)) = self.walked_place(code, vec_expr, index) else {
            return false;
        };
        // A name given another record in the body is no way to the list any more.
        let rebound = |n: &Value| matches!(n, Value::Set(v, _) if *v == follow.root());
        if body.iter().any(|s| s.any_node(&mut |n| rebound(n))) {
            return false;
        }
        let mut found: Vec<&Value> = Vec::new();
        for s in body {
            self.outer_calls(s, followed, &mut found);
        }
        let mut calls: Vec<(Value, bool)> = Vec::new();
        for n in found {
            let kinds = match self.moves_made(n, (&follow, &facts), code) {
                Ok(k) if k.is_none() => continue,
                Ok(k) => k,
                Err(why) => {
                    self.note_walk(why);
                    return false;
                }
            };
            let removes = kinds.one_removal();
            if !(removes || kinds.only_inserts()) {
                return false;
            }
            if !calls.iter().any(|(c, _)| c == n) {
                calls.push((n.clone(), removes));
            }
        }
        if calls.is_empty() {
            return false;
        }
        let at = self.vars.add_unique("walk_at", &I32, u16::MAX);
        self.vars.defined(at);
        self.walk_calls = Some(WalkCalls {
            index,
            follow: follow.with_index(at),
            at,
            calls,
        });
        true
    }

    /// The calls of functions the program or a library wrote in `s`, the outermost of each.
    fn outer_calls<'v>(
        &self,
        s: &'v Value,
        skip: &dyn Fn(&Self, &Value) -> bool,
        out: &mut Vec<&'v Value>,
    ) {
        let n = s.unspan();
        let call = match n {
            Value::Call(d, _) => !self.data.def(*d).name().starts_with("Op"),
            Value::CallRef(..) => true,
            _ => false,
        };
        if call {
            if !skip(self, n) {
                out.push(n);
            }
            return;
        }
        n.for_each_child(&mut |c| self.outer_calls(c, skip, out));
    }

    /// A call of the operator `name`.
    pub(super) fn op_call(&self, name: &str, args: &[Value]) -> Value {
        Value::Call(self.data.def_nr(name), args.to_vec())
    }

    /// `n` as the move of the walked list it makes, for the decisions that read a walk's body:
    /// an insert, as the body writes one, or a removal.
    pub(super) fn walk_call_as_move(&self, n: &Value, vec_expr: &Value) -> Option<Value> {
        let w = self.walk_calls.as_ref()?;
        let list = vec_expr.unspan().clone();
        Some(if w.removes(n)? {
            self.op_call("OpRemoveVector", &[list, Value::Int(0), Value::Null])
        } else {
            let zero = Value::Int(0);
            let insert = self.op_call(
                "OpInsertVector",
                &[list, zero.clone(), zero.clone(), zero.clone()],
            );
            v_block(vec![v_set(w.at, insert)], Type::Void, "insert")
        })
    }

    /// The call `node`, where it moves the list `w` walks, with a copy of the index beside it and
    /// what the walk keeps moved after it.  `false` leaves the call as it is.
    pub(super) fn follow_walk_call(&mut self, node: &mut Value, w: &Walked<'_>) -> bool {
        let Some(noted) = &self.walk_calls else {
            return false;
        };
        if noted.index != w.index || w.bound.is_some() || matches!(w.own, Own::Gone) {
            return false;
        }
        let Some(removes) = noted.removes(node) else {
            return false;
        };
        let (at, follow) = (noted.at, noted.follow.clone());
        // One copy serves every call of the walk, and one round of fix-ups all of them.
        let here = self.context;
        if !(self.walk_marked.iter()).any(|(d, a, _)| (*d, *a) == (here, at)) {
            self.walk_marked.push((here, at, follow));
        }
        let call = std::mem::replace(node.unspan_mut(), Value::Null);
        let result = match &call {
            Value::Call(d, _) => self.data.def(*d).returned.without_deps(),
            Value::CallRef(f, _) => match self.vars.tp(*f).peel_link().base() {
                Type::Function(_, r, ..) => r.without_deps(),
                _ => Type::Void,
            },
            _ => Type::Void,
        };
        let i = w.index;
        let mut ops = vec![v_set(at, Value::Var(i))];
        if removes && let Some(lv) = w.views {
            // Which element goes is known after the call, when there is no reading it.
            ops.push(self.keep_element(&w.vectors[0], lv, w));
        }
        let answer = (!matches!(result.base(), Type::Void)).then(|| {
            let a = self.vars.add_unique("walk_answer", &result, w.scope);
            self.vars.defined(a);
            a
        });
        ops.push(answer.map_or(call.clone(), |a| v_set(a, call)));
        let mut moved = Vec::new();
        if let Own::Next(n) = w.own {
            // `n` stands as far behind the element as it did.
            let by = self.cl("OpMinInt", &[Value::Var(at), Value::Var(i)]);
            moved.push(v_set(n, self.cl("OpAddInt", &[Value::Var(n), by])));
        }
        moved.push(v_set(i, Value::Var(at)));
        let reaim = |p: &Self, lv: &LoopViews| {
            v_block(
                p.reaim(&w.vectors[0], lv, w),
                Type::Void,
                "walk follow reaim",
            )
        };
        if removes {
            let mut gone = Vec::new();
            if let Own::Next(n) = w.own {
                // The element behind it stands in its place now.
                gone.push(v_set(n, Value::Var(i)));
            }
            if let Some(lv) = w.views {
                gone.push(v_block(
                    self.aim_at_keep(lv),
                    Type::Void,
                    "walk follow reaim",
                ));
                moved.push(reaim(self, lv));
            }
            ops.push(v_if(
                self.cl("OpLtInt", &[Value::Var(at), Value::Int(0)]),
                v_block(gone, Type::Void, "walk follow"),
                v_block(moved, Type::Void, "walk follow"),
            ));
        } else {
            if let Some(lv) = w.views {
                moved.push(reaim(self, lv));
            }
            ops.append(&mut moved);
        }
        if let Some(a) = answer {
            ops.push(Value::Var(a));
        }
        *node.unspan_mut() = v_block(ops, result, MARK);
        true
    }

    /// Points each marked call at the followed form of the function it calls.
    pub(super) fn follow_marked_calls(&mut self) {
        for (d, at, follow) in std::mem::take(&mut self.walk_marked) {
            let mut code = self.data.body(d).code.clone();
            let mut vars = self.data.body(d).variables.clone();
            self.follow_marked(&mut vars, &mut code, at, &follow);
            let def = &mut self.data.definitions[d as usize];
            let def_body = &mut self.data.bodies[d as usize];
            def_body.code = code;
            def_body.variables = vars;
        }
    }

    /// Is `v` a followed call whose copy of the index is `at`?
    pub(super) fn is_marked(v: &Value, at: u16) -> bool {
        matches!(v, Value::Block(b) if b.name == MARK
            && matches!(b.operators.first(), Some(Value::Set(x, _)) if *x == at))
    }
}

impl Kinds {
    fn only_inserts(self) -> bool {
        self.insert && !(self.remove || self.reverse || self.renew)
    }

    fn one_removal(self) -> bool {
        self.remove && !(self.insert || self.reverse || self.renew || self.again)
    }
}
