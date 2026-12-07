// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@FR-I-Index`, `@FR-I-Position` — a move before a walk's element, followed where it is made
//! (@PLN236 C13 step 4, P3-D15).
//!
//! A registered walk follows its element across an insert or a removal in its body, but
//! `x#index` is the position the element was read at: after `v.remove(0)` the program's
//! `v[x#index]` named the element after `x`.  The compiler writes the fix-up BESIDE each move
//! it can see on the walked vector — one off when the move lies before the element — so
//! `x#index` names `x` again and a use reads nothing (no use reads the walk table).  The removal of the element itself leaves the index where it was
//! (C14).  A move the compiler cannot see — a callee handed the vector — leaves the index as
//! it is; its second form waits on the variant registry (@PLN239 P4, P3-D39).
//!
//! The loop variable follows too (`(I-Item)`, C13 step 4): beside each followed move it is read
//! again at `x#index`, so a write through it after the move lands in its element, and a removal
//! of the element itself first copies it into the loop's keep record, which the variable then
//! names (C14, the owner's G2: it can be observed and changed, the changes land nowhere).  The
//! keep is a local of the iteration, released at its rebind and at the iteration's end — the
//! compiler decides it.  Only where every move in the body is followed: any other disturbance
//! keeps `(I-Item)`'s copy for the whole iteration.  And only where a removal is the last move
//! its pass can make ([`MoveOrder`]): after one, the variable is the keep or a view into the
//! vector, which a later move could tell apart only by testing it at run time.
//!
//! `LOFT_NO_WALK_MOVE_FOLLOW=1` writes no fix-up; `LOFT_NO_LOOP_VAR_FOLLOW=1` keeps the copy.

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
    eq: u32,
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
            eq: data.def_nr("OpEqInt"),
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
            ids.eq,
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
    views: Option<&'a LoopViews>,
    kept: std::cell::Cell<bool>,
}

/// The loop variables a followed move re-aims, the element's size, and the keep record a
/// removal of the element itself copies it into.
struct LoopViews {
    views: Vec<u16>,
    /// The element size the cursor's read names; `None` for a LINKED record type, which a
    /// vector stores by pointer and the cursor reads with `OpVectorRefNullable`.
    size: Option<Value>,
    /// A local of the loop's pass: it owns the copy, released at the next copy and at the
    /// pass's end.
    keep: u16,
    kt: Value,
}

impl Parser {
    /// Write the fix-up beside each insert and removal on the walked vector in `body`, the
    /// statements of a registered walk's loop after its step.
    pub(super) fn follow_moves_before_the_element(
        &mut self,
        ops: &mut Vec<Value>,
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
        if ops.is_empty() {
            return;
        }
        let vectors = walked_vectors(&ops[1..], movers, vec_expr, ids);
        if vectors.is_empty() {
            return;
        }
        let views = self.loop_views(ops, vec_expr, &vectors, ids, scope);
        let w = Walked {
            index,
            vectors: &vectors,
            scope,
            ids,
            views: views.as_ref(),
            kept: std::cell::Cell::new(false),
        };
        for stmt in &mut ops[1..] {
            self.follow_in(stmt, &w);
        }
        if let Some(lv) = &views
            && w.kept.get()
        {
            ops.insert(1, v_set(lv.keep, Value::Null));
        }
    }

    /// The loop variables bound from the walk's cursor (`e = __cur_e`), where every move in the
    /// body is one this pass follows.  `None` keeps `(I-Item)`'s copy.
    fn loop_views(
        &mut self,
        ops: &[Value],
        vec_expr: &Value,
        vectors: &[Value],
        ids: FollowIds,
        scope: u16,
    ) -> Option<LoopViews> {
        if crate::env_once!(std::env::var_os("LOFT_NO_LOOP_VAR_FOLLOW").is_some()) {
            return None;
        }
        let Value::Set(cur, rhs) = ops.first()?.unspan() else {
            return None;
        };
        let Value::Call(read, args) = rhs.tail().unspan() else {
            return None;
        };
        // The cursor's read, in either spelling: a record stored in line, or a LINKED one (a
        // type a keyed collection holds), which a vector stores by pointer.  Which one a type
        // takes depends on declarations far from the walk, so both follow alike (@C191).
        let size = match (self.data.def(*read).name(), args.len()) {
            ("OpGetVectorNullable" | "OpGetVector", 3) => Some(args[1].clone()),
            ("OpVectorRefNullable" | "OpVectorRef", 2) => None,
            _ => return None,
        };
        let views: Vec<u16> = ops[1..]
            .iter()
            .filter_map(|s| match s.unspan() {
                Value::Set(v, r) if matches!(r.unspan(), Value::Var(c) if c == cur) => Some(*v),
                _ => None,
            })
            .collect();
        let first = *views.first()?;
        let Value::Var(vec_var) = vec_expr.unspan() else {
            return None;
        };
        let walked = self.vars.tp(*vec_var).peel_link().base().clone();
        let mut rest = ops[1..].to_vec();
        for s in &mut rest {
            drop_followed_moves(s, vectors, ids);
        }
        if rest
            .iter()
            .any(|s| self.disturbance_in(s, &walked).is_some())
        {
            return None;
        }
        let mut order = MoveOrder::default();
        for s in &ops[1..] {
            order.visit(s, vectors, ids, false);
        }
        if order.unfollowable {
            return None;
        }
        let keep_tp = self.vars.tp(first).without_deps();
        let kt = match keep_tp.base() {
            Type::Reference(d, _) | Type::Enum(d, true, _) => {
                Value::Int(i32::from(self.data.def(*d).known_type()))
            }
            _ => return None,
        };
        let keep = self.vars.add_unique("walk_keep", &keep_tp, scope);
        self.vars.defined(keep);
        Some(LoopViews {
            views,
            size,
            keep,
            kt,
        })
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
        // C14 — the element itself: copied into the keep record before it goes.
        let own = w.views.map(|lv| {
            let own = self.vars.add_unique("walk_own", &Type::Boolean, w.scope);
            self.vars.defined(own);
            let len = FollowIds::call(w.ids.len, vec![vector.clone()]);
            let at = v_if(
                FollowIds::call(w.ids.lt, vec![Value::Var(k), Value::Int(0)]),
                FollowIds::call(w.ids.add, vec![Value::Var(k), len]),
                Value::Var(k),
            );
            ops.push(v_set(
                own,
                FollowIds::call(w.ids.eq, vec![at, Value::Var(w.index)]),
            ));
            let read = self.element_at(&vector, lv, w);
            let keep = Value::Var(lv.keep);
            let copy = vec![
                self.cl("OpFreeRef", std::slice::from_ref(&keep)),
                self.cl("OpDatabase", &[keep.clone(), lv.kt.clone()]),
                self.cl("OpCopyRecord", &[read, keep, lv.kt.clone()]),
            ];
            ops.push(v_if(
                Value::Var(own),
                v_block(copy, Type::Void, "walk follow"),
                Value::Null,
            ));
            w.kept.set(true);
            own
        });
        ops.push(v_set(r, FollowIds::call(w.ids.remove, args)));
        let fix = index_fixup(k, &vector, 1, w.ids.lt, w.ids.min, w);
        ops.push(v_if(
            Value::Var(r),
            v_block(vec![fix], Type::Void, "walk follow"),
            Value::Null,
        ));
        if let (Some(lv), Some(own)) = (w.views, own) {
            let kept = lv
                .views
                .iter()
                .map(|e| {
                    v_set(
                        *e,
                        self.cl(
                            "OpGetField",
                            &[Value::Var(lv.keep), Value::Int(0), lv.kt.clone()],
                        ),
                    )
                })
                .collect();
            let reaim = self.reaim(&vector, lv, w);
            // Named for the scope pass: a move whose fix-up holds this block leaves the loop
            // variable naming its element, and so does not end it (`index_proof::followed_moves`).
            ops.push(v_block(
                vec![v_if(
                    Value::Var(own),
                    v_block(kept, Type::Void, "walk follow"),
                    v_block(reaim, Type::Void, "walk follow"),
                )],
                Type::Void,
                "walk follow reaim",
            ));
        }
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
        let fix = index_fixup(k, &vector, -1, w.ids.le, w.ids.add, w);
        let inserted = FollowIds::call(
            w.ids.not,
            vec![FollowIds::call(w.ids.is_null, vec![Value::Var(x)])],
        );
        let mut then = vec![fix];
        if let Some(lv) = w.views {
            then.push(v_block(
                self.reaim(&vector, lv, w),
                Type::Void,
                "walk follow reaim",
            ));
        }
        ops.push(v_if(
            inserted,
            v_block(then, Type::Void, "walk follow insert"),
            Value::Null,
        ));
        Value::Insert(ops)
    }

    /// `v[x#index]`, read as the walk's cursor reads it.
    fn element_at(&self, vector: &Value, lv: &LoopViews, w: &Walked<'_>) -> Value {
        match &lv.size {
            Some(size) => Value::Call(
                self.data.def_nr("OpGetVectorNullable"),
                vec![vector.clone(), size.clone(), Value::Var(w.index)],
            ),
            None => Value::Call(
                self.data.def_nr("OpVectorRefNullable"),
                vec![vector.clone(), Value::Var(w.index)],
            ),
        }
    }

    /// Each loop variable read again at `x#index`, after the fix-up.
    fn reaim(&self, vector: &Value, lv: &LoopViews, w: &Walked<'_>) -> Vec<Value> {
        lv.views
            .iter()
            .map(|e| v_set(*e, self.element_at(vector, lv, w)))
            .collect()
    }
}

/// `if k < 0 { if k + len + bias < i { i ± 1 } } else if k < i (or <=) { i ± 1 }`: the
/// position `k` names, against the length after the move.
fn index_fixup(k: u16, vector: &Value, bias: i32, before: u32, step: u32, w: &Walked<'_>) -> Value {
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

/// `s` with each move on the walked vector gone: what disturbs the walk besides them.
fn drop_followed_moves(s: &mut Value, vectors: &[Value], ids: FollowIds) {
    if let Value::Call(d, args) = s.unspan()
        && (*d == ids.remove || *d == ids.insert)
        && names_walked(args.first(), vectors)
    {
        *s = Value::Null;
        return;
    }
    // An insert's splice writes the element it made, which no view names: the whole splice is
    // the move.
    if let Value::Block(bl) = s.unspan()
        && bl.name == "insert"
        && s.any_node(&mut |n| {
            matches!(n, Value::Call(d, args) if *d == ids.insert && names_walked(args.first(), vectors))
        })
    {
        *s = Value::Null;
        return;
    }
    s.for_each_child_mut(&mut |c| drop_followed_moves(c, vectors, ids));
}

/// Is every removal of the walked vector the LAST move its pass can make?  After a removal
/// the loop variable may be the kept copy (its own element went) or a view re-aimed into
/// the vector, and which of the two is decided as the pass runs; a later move's re-aim
/// cannot tell them apart without a test of the variable's state, which the lowering does
/// not make (`@FR-I-Item`).  So a move textually after a removal, or a removal inside a loop
/// of the body (it may run again), leaves the loop variable to the copy.
#[derive(Default)]
struct MoveOrder {
    removed: bool,
    unfollowable: bool,
}

impl MoveOrder {
    fn visit(&mut self, node: &Value, vectors: &[Value], ids: FollowIds, in_loop: bool) {
        if self.unfollowable {
            return;
        }
        // Matched bare: a `Span` hands its node to the walk below.
        let removal = matches!(node, Value::Call(d, args)
            if *d == ids.remove && names_walked(args.first(), vectors));
        let insert = matches!(node, Value::Call(d, args)
            if *d == ids.insert && names_walked(args.first(), vectors));
        if removal || insert {
            if self.removed || (removal && in_loop) {
                self.unfollowable = true;
            }
            self.removed |= removal;
        }
        let in_loop = in_loop || matches!(node, Value::Loop(_));
        node.for_each_child(&mut |c| self.visit(c, vectors, ids, in_loop));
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
