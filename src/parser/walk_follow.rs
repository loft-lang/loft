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
//! `LOFT_NO_WALK_MOVE_FOLLOW=1` writes no fix-up.

use super::{Data, Parser, Type, Value, v_block, v_if, v_set};
use crate::data::{DefType, Deps};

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
    eq: u32,
    own_remove: u32,
    copy_record: u32,
    database: u32,
    get_nullable: u32,
    get_field: u32,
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
            eq: data.def_nr("OpEqInt"),
            own_remove: data.def_nr("OpRemove"),
            copy_record: data.def_nr("OpCopyRecord"),
            database: data.def_nr("OpDatabase"),
            get_nullable: data.def_nr("OpGetVectorNullable"),
            get_field: data.def_nr("OpGetField"),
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
            ids.own_remove,
            ids.copy_record,
            ids.database,
            ids.get_nullable,
            ids.get_field,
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
    /// A plain forward walk's flag that its next step stays on the index: the element there
    /// was removed, and the one after it moved into its place (@PLN241 P1b step b).  A
    /// registered walk steps from the table and has none.
    stay: Option<u16>,
    /// The loop variable that follows its element (@PLN241 P3); `None` where it keeps
    /// `(I-Item)`'s copy.
    follows: Option<LoopVar>,
}

/// @C192 (`@FR-I-Item`, `@FR-I-Position`) — @PLN241 P3, the loop variable that follows its element
/// (@PLN236 C14, G2).  Beside each move the walk follows, the variable is aimed at the element
/// the walk stands on again (`var = read`); at the removal of that element its value is copied
/// into the walk's `home` first and the variable is aimed there, so it keeps the removed record
/// and a write through it lands nowhere.  `at_home` says the variable names the home, which no
/// later move re-aims; the walk's step clears it.  The home is one record the walk makes before
/// its loop and the scope pass frees where the walk's block ends, on every path: its end is the
/// compiler's, the same on every run.
#[derive(Clone)]
pub(super) struct LoopVar {
    var: u16,
    home: u16,
    at_home: u16,
    /// The element read at the walk's index, as its step reads it.
    read: Value,
    kt: i32,
}

/// The block names the scope pass reads a followed move by (`scopes::index_proof`): a removal,
/// and the re-aim beside an insert.
pub(crate) const FOLLOWS_REMOVE: &str = "walk variable follows remove";
pub(crate) const FOLLOWS: &str = "walk variable follows";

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
            stay: None,
            follows: None,
        };
        for stmt in body {
            self.follow_in(stmt, &w);
        }
    }

    /// `@FR-I-Position`, `@FR-R-WalkPlain` — @PLN241 P1b step b: a plain walk over a whole
    /// vector whose every move in its body is an insert or a removal by a name of the walked
    /// vector ([`followable_names`], checked by the caller) follows those moves without the
    /// walk table.  Beside each move the fix-up of [`index_fixup`] keeps the index on the
    /// element it gave; a removal of that element itself sets the forward walk's stay flag,
    /// so its next step reads the same index, where the next element now is (the lowering
    /// table, README § The lowering).  A reverse walk steps down from the index and needs no
    /// flag.  Answers the statements to put before the loop (the one that clears the flag), or
    /// `None` when the step is not the shape this rewrites (the walk then stays on the table).
    ///
    /// `follow_var` asks for the loop variable to follow as well (@PLN241 P3,
    /// [`LoopVar`]): a walk whose vector is re-read through a holder that grows keeps
    /// `(I-Item)`'s copy, since the growth may move the vector the variable views.
    pub(super) fn follow_moves_in_a_plain_walk(
        &mut self,
        loop_node: &mut Value,
        index: u16,
        vectors: &[Value],
        rev: bool,
        scope: u16,
        follow_var: bool,
    ) -> Option<Vec<Value>> {
        let ids = FollowIds::of(&self.data)?;
        let Value::Loop(lp) = loop_node.unspan_mut() else {
            return None;
        };
        let (header, body) = lp.operators.split_first_mut()?;
        let (stay, mut init) = if rev {
            (None, Vec::new())
        } else {
            if !has_forward_step(header, index, ids.add) {
                return None;
            }
            let stay = self.vars.add_unique("walk_stay", &Type::Boolean, scope);
            self.vars.defined(stay);
            stay_step(header, index, stay, ids.add, self.vars.tp(index));
            (Some(stay), vec![v_set(stay, Value::Boolean(false))])
        };
        let follows = if follow_var {
            self.loop_variable_that_follows(header, body, index, scope, ids)
                .map(|(f, more)| {
                    init.extend(more);
                    f
                })
        } else {
            None
        };
        let w = Walked {
            index,
            vectors,
            scope,
            ids,
            stay,
            follows,
        };
        for stmt in body {
            self.follow_in(stmt, &w);
        }
        Some(init)
    }

    /// `@FR-I-Item` — @PLN241 P3 for a plain walk whose only move is the removal of its own
    /// element (`e#remove`): the loop variable stays a view of the element, and is copied into
    /// the walk's home at that removal only ([`LoopVar`]).  Answers the statements to put
    /// before the loop, or `None` where the variable keeps `(I-Item)`'s copy.
    pub(super) fn follow_own_removals(
        &mut self,
        loop_node: &mut Value,
        index: u16,
        scope: u16,
    ) -> Option<Vec<Value>> {
        let ids = FollowIds::of(&self.data)?;
        let Value::Loop(lp) = loop_node.unspan_mut() else {
            return None;
        };
        let (header, body) = lp.operators.split_first_mut()?;
        let own = |n: &Value| {
            matches!(n, Value::Call(d, a) if *d == ids.own_remove
                && matches!(a.first().map(Value::unspan), Some(Value::Var(x)) if *x == index))
        };
        if !body.iter().any(|s| s.any_node(&mut |n| own(n))) {
            return None;
        }
        let (follows, init) = self.loop_variable_that_follows(header, body, index, scope, ids)?;
        let w = Walked {
            index,
            vectors: &[],
            scope,
            ids,
            stay: None,
            follows: Some(follows),
        };
        for stmt in body {
            self.follow_in(stmt, &w);
        }
        Some(init)
    }

    /// The loop variable of the walk `header` steps, when it can follow its element
    /// ([`LoopVar`]): bound once from the step's element (`e = __cur_e`), a record of a struct
    /// held in the vector, never bound again or handed on by reference in `body`, and the
    /// step's element read nowhere else.  Clears `at_home` in the step and answers the
    /// statements that make the home before the loop.  `None` — the variable keeps
    /// `(I-Item)`'s copy — for any other shape, and under `LOFT_NO_WALK_FOLLOW_VAR=1`.
    fn loop_variable_that_follows(
        &mut self,
        header: &mut Value,
        body: &[Value],
        index: u16,
        scope: u16,
        ids: FollowIds,
    ) -> Option<(LoopVar, Vec<Value>)> {
        if crate::env_once!(std::env::var("LOFT_NO_WALK_FOLLOW_VAR").is_ok_and(|v| v != "0")) {
            return None;
        }
        let Value::Set(cur, step) = header.unspan() else {
            return None;
        };
        let cur = *cur;
        let Value::Block(next) = step.unspan() else {
            return None;
        };
        if next.name != "iter next" {
            return None;
        }
        let read = next.operators.last()?.unspan().clone();
        if !matches!(&read, Value::Call(d, a) if *d == ids.get_nullable
            && matches!(a.get(2).map(Value::unspan), Some(Value::Var(x)) if *x == index))
        {
            return None;
        }
        let mut var = None;
        for s in body {
            if let Value::Set(e, rhs) = s.unspan()
                && matches!(rhs.unspan(), Value::Var(c) if *c == cur)
            {
                if var.is_some() {
                    return None;
                }
                var = Some(*e);
            }
        }
        let var = var?;
        // A nullable variable (`e: Rec?`) is not a walk's view of a record held in place: it
        // keeps the copy.
        let (shape, nullable) = self.vars.tp(var).peel_optional();
        let Type::Reference(d, _) = shape.clone() else {
            return None;
        };
        if nullable {
            return None;
        }
        if !matches!(self.data.def_type(d), DefType::Struct) {
            return None;
        }
        // A closure that captures the variable may outlive the walk, and with it the home the
        // variable is aimed at after its own removal: the variable keeps the copy, which the
        // closure's record holds (`@FR-L-CapOwn`).
        if self.vars.is_captured(var) {
            return None;
        }
        // The variable is bound once, by the step, and handed on by value only; the step's
        // element is read by that bind only.
        let mut binds = 0;
        let mut other = false;
        for s in body {
            s.walk(&mut |n| match n {
                Value::Set(x, rhs) if *x == var => {
                    binds += 1;
                    if !matches!(rhs.unspan(), Value::Var(c) if *c == cur) {
                        other = true;
                    }
                }
                Value::Call(f, a) if *f == ids.create_stack || *f == ids.var_ref => {
                    if matches!(a.first().map(Value::unspan), Some(Value::Var(x)) if *x == var) {
                        other = true;
                    }
                }
                _ => {}
            });
        }
        let cur_reads = body
            .iter()
            .map(|s| {
                let mut n = 0;
                s.walk(&mut |c| {
                    if matches!(c, Value::Var(x) if *x == cur) {
                        n += 1;
                    }
                });
                n
            })
            .sum::<usize>();
        if other || binds != 1 || cur_reads != 1 {
            return None;
        }
        let kt = i32::from(self.data.def(d).known_type());
        let home = self
            .vars
            .add_unique("walk_home", &Type::Reference(d, Deps::none()), scope);
        self.vars.defined(home);
        let at_home = self.vars.add_unique("walk_at_home", &Type::Boolean, scope);
        self.vars.defined(at_home);
        if let Value::Set(_, step) = header.unspan_mut()
            && let Value::Block(next) = step.unspan_mut()
        {
            let at = 1.min(next.operators.len());
            next.operators
                .insert(at, v_set(at_home, Value::Boolean(false)));
        }
        let init = vec![
            v_set(at_home, Value::Boolean(false)),
            v_set(home, Value::Null),
            FollowIds::call(ids.database, vec![Value::Var(home), Value::Int(kt)]),
        ];
        Some((
            LoopVar {
                var,
                home,
                at_home,
                read,
                kt,
            },
            init,
        ))
    }

    /// `@FR-I-Position`, `@FR-R-WalkPlain` — the holder's moves, followed (@PLN241 step 3): a
    /// plain walk whose vector is read at `holder[at]` keeps `at` on that vector across each
    /// insert and removal its body makes on `holder`, with the same fix-up a walk's own index
    /// takes ([`index_fixup`]).  The removal of the walked vector itself sets `gone`, and the
    /// walk's next step ends the walk, as the table ends a walk whose vector left.  Answers
    /// `None`, rewriting nothing, when the walk has no `iter next` header to end it in.
    pub(super) fn follow_holder_index(
        &mut self,
        loop_node: &mut Value,
        at: u16,
        gone: u16,
        holder: &Value,
        scope: u16,
    ) -> Option<()> {
        let ids = FollowIds::of(&self.data)?;
        let Value::Loop(lp) = loop_node.unspan_mut() else {
            return None;
        };
        let (header, body) = lp.operators.split_first_mut()?;
        if !header.any_node(&mut |n| matches!(n, Value::Block(b) if b.name == "iter next")) {
            return None;
        }
        let mut ended = false;
        header.map_nodes(&mut |n| {
            if !ended
                && let Value::Block(b) = n.unspan_mut()
                && b.name == "iter next"
            {
                b.operators.insert(
                    0,
                    v_if(
                        Value::Var(gone),
                        v_block(vec![Value::Break(0)], Type::Void, "walk gone"),
                        Value::Null,
                    ),
                );
                ended = true;
            }
        });
        let vectors = [holder.clone()];
        let w = Walked {
            index: at,
            vectors: &vectors,
            scope,
            ids,
            stay: Some(gone),
            follows: None,
        };
        for stmt in body {
            self.follow_in(stmt, &w);
        }
        Some(())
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
        } else if let Some(f) = &w.follows
            && let Value::Call(d, args) = node.unspan()
            && *d == w.ids.own_remove
            && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == w.index)
        {
            // `e#remove`: the element the variable names leaves, so its value goes home first.
            let removal = node.unspan().clone();
            let away = FollowIds::call(w.ids.not, vec![Value::Var(f.at_home)]);
            *node.unspan_mut() = v_block(
                vec![
                    v_if(
                        away.clone(),
                        v_block(vec![f.keep(w.ids)], Type::Void, FOLLOWS),
                        Value::Null,
                    ),
                    removal,
                    v_if(
                        away,
                        v_block(f.go_home(w.ids), Type::Void, FOLLOWS),
                        Value::Null,
                    ),
                ],
                Type::Void,
                FOLLOWS_REMOVE,
            );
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
        // P3: is it the variable's own element, asked before the removal (`len` the length
        // before it)?  Then its value goes home first.
        let own = w.follows.as_ref().map(|f| {
            let own = self.vars.add_unique("walk_own", &Type::Boolean, w.scope);
            self.vars.defined(own);
            let at = v_if(
                FollowIds::call(w.ids.lt, vec![Value::Var(k), Value::Int(0)]),
                FollowIds::call(
                    w.ids.add,
                    vec![
                        Value::Var(k),
                        FollowIds::call(w.ids.len, vec![vector.clone()]),
                    ],
                ),
                Value::Var(k),
            );
            ops.push(v_set(
                own,
                v_if(
                    Value::Var(f.at_home),
                    Value::Boolean(false),
                    FollowIds::call(w.ids.eq, vec![at, Value::Var(w.index)]),
                ),
            ));
            ops.push(v_if(
                Value::Var(own),
                v_block(vec![f.keep(w.ids)], Type::Void, FOLLOWS),
                Value::Null,
            ));
            own
        });
        ops.push(v_set(r, FollowIds::call(w.ids.remove, args)));
        let mut fix = index_fixup(k, &vector, 1, w.ids.lt, w.ids.min, w);
        if let Some(stay) = w.stay {
            // Asked of the index before the fix-up moves it: a removal before the element
            // moves the index onto the place the check would compare.
            fix = v_block(
                vec![stay_at_own_removal(k, &vector, stay, w), fix],
                Type::Void,
                "walk follow",
            );
        }
        ops.push(v_if(
            Value::Var(r),
            v_block(vec![fix], Type::Void, "walk follow"),
            Value::Null,
        ));
        let name = if let (Some(f), Some(own)) = (&w.follows, own) {
            ops.push(v_if(
                Value::Var(own),
                v_block(f.go_home(w.ids), Type::Void, FOLLOWS),
                f.reaim(w.ids),
            ));
            FOLLOWS_REMOVE
        } else {
            "walk follow remove"
        };
        ops.push(Value::Var(r));
        v_block(ops, Type::Boolean, name)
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
        ops.push(v_if(
            inserted,
            v_block(vec![fix], Type::Void, "walk follow"),
            Value::Null,
        ));
        if let Some(f) = &w.follows {
            ops.push(f.reaim(w.ids));
        }
        Value::Insert(ops)
    }
}

impl LoopVar {
    /// `OpCopyRecord(var, home, kt)`: the element's value, kept before it leaves.
    fn keep(&self, ids: FollowIds) -> Value {
        FollowIds::call(
            ids.copy_record,
            vec![
                Value::Var(self.var),
                Value::Var(self.home),
                Value::Int(self.kt),
            ],
        )
    }

    /// `at_home = true; var = home.0`: the variable views the home's record through a
    /// projection, as it viewed the element.  A plain `var = home` would copy it
    /// (`@FR-B-Copy`); the projection is bound where the variable is a view and copied where
    /// the scope pass keeps `(I-Item)`'s copy, so the home is never freed twice.
    fn go_home(&self, ids: FollowIds) -> Vec<Value> {
        vec![
            v_set(self.at_home, Value::Boolean(true)),
            v_set(
                self.var,
                FollowIds::call(
                    ids.get_field,
                    vec![Value::Var(self.home), Value::Int(0), Value::Int(self.kt)],
                ),
            ),
        ]
    }

    /// @C192 — `if !at_home { var = <the element at the walk's index> }`: a move before the
    /// element shifted it, and an insert may have moved the whole vector.
    fn reaim(&self, ids: FollowIds) -> Value {
        v_if(
            FollowIds::call(ids.not, vec![Value::Var(self.at_home)]),
            v_block(
                vec![v_set(self.var, self.read.clone())],
                Type::Void,
                FOLLOWS,
            ),
            Value::Null,
        )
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

/// `if (k < 0 ? k + len + 1 : k) == i { stay = true }`: the removal took the element the walk
/// stands on (`len` is the length after it).
fn stay_at_own_removal(k: u16, vector: &Value, stay: u16, w: &Walked<'_>) -> Value {
    let ids = w.ids;
    let i = Value::Var(w.index);
    let at = v_if(
        FollowIds::call(ids.lt, vec![Value::Var(k), Value::Int(0)]),
        FollowIds::call(
            ids.add,
            vec![
                Value::Var(k),
                FollowIds::call(
                    ids.add,
                    vec![
                        FollowIds::call(ids.len, vec![vector.clone()]),
                        Value::Int(1),
                    ],
                ),
            ],
        ),
        Value::Var(k),
    );
    // `at == i` as `at <= i && i <= at`: the follow ids carry no equality.
    let same = v_if(
        FollowIds::call(ids.le, vec![at.clone(), i.clone()]),
        FollowIds::call(ids.le, vec![i, at]),
        Value::Boolean(false),
    );
    v_if(
        same,
        v_block(
            vec![v_set(stay, Value::Boolean(true))],
            Type::Void,
            "walk follow",
        ),
        Value::Null,
    )
}

/// Is the walk's step `i = i + 1`, inside its `iter next` header?
pub(super) fn has_forward_step(header: &Value, index: u16, add: u32) -> bool {
    header.any_node(&mut |n| is_forward_step(n, index, add))
}

fn is_forward_step(n: &Value, index: u16, add: u32) -> bool {
    matches!(n, Value::Set(x, rhs) if *x == index
        && matches!(rhs.unspan(), Value::Call(d, a) if *d == add
            && matches!(a.as_slice(), [l, r] if matches!(l.unspan(), Value::Var(v) if *v == index)
                && matches!(r.unspan(), Value::Int(1)))))
}

/// `i = if stay { stay = false; i } else { i + 1 }`.
fn stay_step(header: &mut Value, index: u16, stay: u16, add: u32, tp: &Type) {
    header.map_nodes(&mut |n| {
        if is_forward_step(n.unspan(), index, add)
            && let Value::Set(_, rhs) = n.unspan_mut()
        {
            let step = std::mem::replace(rhs.as_mut(), Value::Null);
            **rhs = v_if(
                Value::Var(stay),
                v_block(
                    vec![v_set(stay, Value::Boolean(false)), Value::Var(index)],
                    tp.clone(),
                    "walk stay",
                ),
                step,
            );
        }
    });
}

/// The names of the walked vector [`Parser::follow_moves_in_a_plain_walk`] follows a move
/// by: the walk's own copy and each of `movers` the body neither re-binds nor hands on.
pub(super) fn followable_names(
    body: &[Value],
    movers: Vec<Value>,
    vec_expr: &Value,
    data: &Data,
) -> Vec<Value> {
    match FollowIds::of(data) {
        Some(ids) => walked_vectors(body, movers, vec_expr, ids),
        None => Vec::new(),
    }
}

pub(super) fn names_walked(arg: Option<&Value>, vectors: &[Value]) -> bool {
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
