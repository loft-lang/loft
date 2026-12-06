// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! `@FR-I-Index`, `@FR-I-Position` — a move before a walk's element, followed where it is made
//! (@PLN236 C13 step 4, P3-D15).
//!
//! A registered walk follows its element across an insert or a removal in its body, but
//! `x#index` is the position the element was read at: after `v.remove(0)` the program's
//! `v[x#index]` named the element after `x`.  The compiler writes the fix-up BESIDE each move
//! it can see on the walked vector — one off when the move lies before the element — so
//! `x#index` names `x` again and a use reads nothing (the walk table is not read at a use:
//! owner, 2026-12-06).  The removal of the element itself leaves the index where it was
//! (C14).  A move the compiler cannot see — a callee handed the vector — leaves the index as
//! it is; its second form waits on the variant registry (@PLN239 P4, P3-D39).
//!
//! `LOFT_NO_WALK_MOVE_FOLLOW=1` writes no fix-up.

use super::{Data, Parser, Type, Value, v_block, v_if, v_set};

#[derive(Clone, Copy)]
struct FollowIds {
    remove: u32,
    insert: u32,
    len: u32,
    lt: u32,
    le: u32,
    add: u32,
    min: u32,
    is_null: u32,
    not: u32,
    create_stack: u32,
    var_ref: u32,
}

impl FollowIds {
    fn of(data: &Data) -> Option<Self> {
        let ids = Self {
            remove: data.def_nr("OpRemoveVector"),
            insert: data.def_nr("OpInsertVector"),
            len: data.def_nr("OpLengthVector"),
            lt: data.def_nr("OpLtInt"),
            le: data.def_nr("OpLeInt"),
            add: data.def_nr("OpAddInt"),
            min: data.def_nr("OpMinInt"),
            is_null: data.def_nr("OpRefIsNull"),
            not: data.def_nr("OpNot"),
            create_stack: data.def_nr("OpCreateStack"),
            var_ref: data.def_nr("OpVarRef"),
        };
        let all = [
            ids.remove,
            ids.insert,
            ids.len,
            ids.lt,
            ids.le,
            ids.add,
            ids.min,
            ids.is_null,
            ids.not,
        ];
        all.iter().all(|d| *d != u32::MAX).then_some(ids)
    }

    fn call(d: u32, args: Vec<Value>) -> Value {
        Value::Call(d, args)
    }
}

/// One walk: its index variable and the expressions that name the vector it walks.
struct Walked<'a> {
    index: u16,
    vectors: &'a [Value],
    scope: u16,
    ids: FollowIds,
}

impl Parser {
    /// Write the fix-up beside each insert and removal on the walked vector in `body`, the
    /// statements of a registered walk's loop after its step.
    pub(super) fn follow_moves_before_the_element(
        &mut self,
        body: &mut [Value],
        index: u16,
        vec_expr: &Value,
        movers: Vec<Value>,
        scope: u16,
    ) {
        if crate::env_once!(std::env::var_os("LOFT_NO_WALK_MOVE_FOLLOW").is_some()) {
            return;
        }
        let Some(ids) = FollowIds::of(&self.data) else {
            return;
        };
        let vectors = walked_vectors(body, movers, vec_expr, ids);
        if vectors.is_empty() {
            return;
        }
        let w = Walked {
            index,
            vectors: &vectors,
            scope,
            ids,
        };
        for stmt in body {
            self.follow_in(stmt, &w);
        }
    }

    fn follow_in(&mut self, node: &mut Value, w: &Walked<'_>) {
        if let Value::Set(x, rhs) = node.unspan()
            && let Value::Call(d, args) = rhs.unspan()
            && *d == w.ids.insert
            && names_walked(args.first(), w.vectors)
        {
            let (x, args) = (*x, args.clone());
            *node.unspan_mut() = self.followed_insert(x, args, w);
            return;
        }
        node.for_each_child_mut(&mut |c| self.follow_in(c, w));
        if let Value::Call(d, args) = node.unspan()
            && *d == w.ids.remove
            && names_walked(args.first(), w.vectors)
        {
            let args = args.clone();
            *node.unspan_mut() = self.followed_removal(args, w);
        }
    }

    /// The index the move is at, read once: a variable as it is (so the walk's proof of a
    /// removal after the element, @C190, still reads it), anything else into a new local.
    fn move_index(
        &mut self,
        args: &mut [Value],
        at: usize,
        ops: &mut Vec<Value>,
        w: &Walked<'_>,
    ) -> u16 {
        if let Some(Value::Var(k)) = args.get(at).map(Value::unspan) {
            return *k;
        }
        let tp = self.vars.tp(w.index).clone();
        let k = self.vars.add_unique("walk_move_at", &tp, w.scope);
        self.vars.defined(k);
        ops.push(v_set(k, std::mem::replace(&mut args[at], Value::Var(k))));
        k
    }

    /// `if k < 0 { if k + len + bias < i { i ± 1 } } else if k < i (or <=) { i ± 1 }`: the
    /// position `k` names, against the length after the move.
    fn index_fixup(
        &self,
        k: u16,
        vector: &Value,
        bias: i32,
        before: u32,
        step: u32,
        w: &Walked<'_>,
    ) -> Value {
        let ids = w.ids;
        let i = Value::Var(w.index);
        let shift = || {
            v_set(
                w.index,
                FollowIds::call(step, vec![i.clone(), Value::Int(1)]),
            )
        };
        let from_end = FollowIds::call(
            ids.add,
            vec![
                FollowIds::call(ids.len, vec![vector.clone()]),
                Value::Int(bias),
            ],
        );
        let normalised = FollowIds::call(ids.add, vec![Value::Var(k), from_end]);
        v_if(
            FollowIds::call(ids.lt, vec![Value::Var(k), Value::Int(0)]),
            v_block(
                vec![v_if(
                    FollowIds::call(before, vec![normalised, i.clone()]),
                    v_block(vec![shift()], Type::Void, "walk follow"),
                    Value::Null,
                )],
                Type::Void,
                "walk follow",
            ),
            v_block(
                vec![v_if(
                    FollowIds::call(before, vec![Value::Var(k), i.clone()]),
                    v_block(vec![shift()], Type::Void, "walk follow"),
                    Value::Null,
                )],
                Type::Void,
                "walk follow",
            ),
        )
    }

    /// `r = OpRemoveVector(v, tp, k); if r { <one off where k lay before the element> }; r`.
    /// A removal answers false where it removed nothing; the length after it is one less, so
    /// a negative `k` names `k + len + 1`.  The element's own removal leaves the index (C14).
    fn followed_removal(&mut self, mut args: Vec<Value>, w: &Walked<'_>) -> Value {
        let mut ops = Vec::new();
        let k = self.move_index(&mut args, 2, &mut ops, w);
        let r = self
            .vars
            .add_unique("walk_removed", &Type::Boolean, w.scope);
        self.vars.defined(r);
        let vector = args[0].clone();
        ops.push(v_set(r, FollowIds::call(w.ids.remove, args)));
        let fix = self.index_fixup(k, &vector, 1, w.ids.lt, w.ids.min, w);
        ops.push(v_if(
            Value::Var(r),
            v_block(vec![fix], Type::Void, "walk follow"),
            Value::Null,
        ));
        ops.push(Value::Var(r));
        v_block(ops, Type::Boolean, "walk follow remove")
    }

    /// `x = OpInsertVector(v, size, k, tp); if x != null { <one on where k lay at or before
    /// the element> }`.  The length after it is one more, so a negative `k` names `k + len - 1`.
    fn followed_insert(&mut self, x: u16, mut args: Vec<Value>, w: &Walked<'_>) -> Value {
        let mut ops = Vec::new();
        let k = self.move_index(&mut args, 2, &mut ops, w);
        let vector = args[0].clone();
        ops.push(v_set(x, FollowIds::call(w.ids.insert, args)));
        let fix = self.index_fixup(k, &vector, -1, w.ids.le, w.ids.add, w);
        let inserted = FollowIds::call(
            w.ids.not,
            vec![FollowIds::call(w.ids.is_null, vec![Value::Var(x)])],
        );
        ops.push(v_if(
            inserted,
            v_block(vec![fix], Type::Void, "walk follow"),
            Value::Null,
        ));
        Value::Insert(ops)
    }
}

fn names_walked(arg: Option<&Value>, vectors: &[Value]) -> bool {
    arg.is_some_and(|a| vectors.contains(a.unspan()))
}

/// The variable a vector expression is read from: `v`, or `b` of `b.v` / `b.s.v`.
fn root_var(expr: &Value) -> Option<u16> {
    match expr.unspan() {
        Value::Var(v) => Some(*v),
        Value::Call(_, args) => root_var(args.first()?),
        _ => None,
    }
}

/// The expressions that name the walked vector in `body`: the walk's own copy, and each one a
/// move names the walk's source by (`movers`) whose variable the body neither re-binds nor
/// hands on by reference (a callee handed `&v` may give it a new vector, after which `v`
/// names another).  A field given a new vector in the body isolates the walk onto a copy,
/// whose place no move names.
fn walked_vectors(
    body: &[Value],
    mut out: Vec<Value>,
    vec_expr: &Value,
    ids: FollowIds,
) -> Vec<Value> {
    if matches!(vec_expr.unspan(), Value::Var(_)) && !out.contains(vec_expr.unspan()) {
        out.push(vec_expr.unspan().clone());
    }
    out.retain(|e| {
        let Some(v) = root_var(e) else {
            return false;
        };
        !body.iter().any(|s| {
            s.any_node(&mut |n| match n {
                Value::Set(x, _) => *x == v,
                Value::Call(d, a) if *d == ids.create_stack || *d == ids.var_ref => {
                    matches!(a.first().map(Value::unspan), Some(Value::Var(x)) if *x == v)
                }
                _ => false,
            })
        })
    });
    out
}
