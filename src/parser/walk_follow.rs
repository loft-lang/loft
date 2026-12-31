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
pub(super) struct FollowIds {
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
    own_remove: u32,
    create_stack: u32,
    var_ref: u32,
    clear: u32,
    hash_remove: u32,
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
            own_remove: data.def_nr("OpRemove"),
            create_stack: data.def_nr("OpCreateStack"),
            var_ref: data.def_nr("OpVarRef"),
            clear: data.def_nr("OpClearVector"),
            hash_remove: data.def_nr("OpHashRemove"),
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
pub(super) struct Walked<'a> {
    pub(super) index: u16,
    pub(super) vectors: &'a [Value],
    pub(super) scope: u16,
    ids: FollowIds,
    pub(super) views: Option<&'a LoopViews>,
    kept: std::cell::Cell<bool>,
    /// What a removal of the walk's own place moves besides the index (@PLN241 P1b step b).
    pub(super) own: Own,
    /// A slice walk's bound its step reads: the end `hi` forward, the start `lo` reverse.  A
    /// move before it shifts it as it shifts the index, so the slice keeps the elements it
    /// had (`@FR-I-Position`, the table's `lo` and `hi`).
    pub(super) bound: Option<u16>,
    /// The walk's own view of its vector (`_vector_N`), where the loop still reads it: a
    /// fix-up reads the vector through it rather than through a mover's expression that
    /// unwraps a lookup, which it would otherwise repeat at each use.
    view: Option<Value>,
}

impl Walked<'_> {
    /// The vector a fix-up beside `mover` reads: the walk's view where the mover's
    /// expression holds a block (`db.bags["a"]!.items`), the expression itself otherwise.
    /// Both name the walked vector (`names_exactly`).
    fn fixup_vector(&self, mover: &Value) -> Value {
        match &self.view {
            Some(v) if mover.any_node(&mut |n| matches!(n, Value::Block(_))) => v.clone(),
            _ => mover.clone(),
        }
    }
}

/// The walk's view `vec_expr`, where it is a variable `code` still reads.
fn live_view(vec_expr: &Value, code: &[Value]) -> Option<Value> {
    let Value::Var(v) = vec_expr.unspan() else {
        return None;
    };
    code.iter()
        .any(|s| s.any_node(&mut |n| matches!(n, Value::Var(x) if x == v)))
        .then_some(Value::Var(*v))
}

/// What a move does to a plain walk beyond the index `x#index` (`@FR-I-Index`).
#[derive(Clone, Copy)]
pub(super) enum Own {
    /// A registered walk steps from the table.
    Index,
    /// A plain reverse walk steps down from the index to the element before the place, which
    /// no removal at or after it moves.  Where its body both removes and inserts, `gone` says
    /// the element given last was removed since the step: the walk stands in the gap it left,
    /// and an insert at the index is behind it, as the table's `gone` (`@FR-I-Position`).
    Down(Option<u16>),
    /// A plain forward walk steps to its cursor `n`, `@FR-I-Next`'s next position, kept beside
    /// the index: `n` is one past the index until the element itself is removed, then the
    /// index itself, where the element after it now is.  Each move shifts `n` by the
    /// lowering table as it shifts the index, so the step reads a number, not a mark.  So
    /// `n == i` is the table's `gone`: an insert at `i` then lands behind the walk.
    Next(u16),
    /// A walk whose vector is `holder[at]`, `at` the index: the removal of the walked vector
    /// itself leaves no place for it, so `at` becomes null and the walk's next read of its
    /// vector is the empty one, which ends the walk (`(I-Position)`, a walk whose vector
    /// left).
    Gone,
}

/// The loop variables a followed move re-aims, the element's size, and the keep record a
/// removal of the element itself copies it into.
pub(super) struct LoopViews {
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
    /// `@FR-I-Item`, `@FR-I-Remove` (C14) — the walk's own removal `e#remove` of a vector, where
    /// a loop variable is read after it, spelled as the removal by index `v.remove(e#index)`
    /// (`drop OpRemoveVector(v, tp, e#index)`, as the parser writes it): the plain walk follows
    /// that one — the writes before it land in the element, and the loop variable then names a
    /// keep holding the removed element, which can be read and changed while the changes land
    /// nowhere.  As the walk's own `OpRemove` it was a move nothing followed, so the scope pass
    /// copied the loop variable at its bind and every write before the removal was lost.  The
    /// two removals are one removal: the walk's step after either reads the next element, on
    /// the plain step and on the table.  The same where `x#index` is read after it: `OpRemove`
    /// steps the index back for the plain step, the removal by index leaves it on the place x
    /// was removed at (`@FR-I-Index`).  Left alone where neither is read after it: there is
    /// nothing to keep or to name, and the walk's own step already answers.
    /// `LOFT_NO_OWN_REMOVAL_BY_INDEX=1`.
    pub(super) fn own_removal_by_index(&self, loop_node: &mut Value, index: u16) {
        if crate::env_once!(std::env::var_os("LOFT_NO_OWN_REMOVAL_BY_INDEX").is_some()) {
            return;
        }
        let op_remove = self.data.def_nr("OpRemove");
        let by_index = self.data.def_nr("OpRemoveVector");
        let Value::Loop(lp) = loop_node else {
            return;
        };
        let Some(Value::Set(cur, _)) = lp.operators.first().map(Value::unspan) else {
            return;
        };
        let cur = *cur;
        let views: Vec<u16> = lp.operators[1..]
            .iter()
            .filter_map(|s| match s.unspan() {
                Value::Set(v, r) if matches!(r.unspan(), Value::Var(c) if *c == cur) => Some(*v),
                _ => None,
            })
            .collect();
        // The walk's own removal of a VECTOR element: `on` names the collection kind in its
        // low six bits (0 a vector; bit 6 the reverse walk), so a vector's has six zero bits.
        let own = |n: &Value| {
            matches!(n, Value::Call(d, args) if *d == op_remove
                && matches!(args.first().map(Value::unspan), Some(Value::Var(i)) if *i == index)
                && matches!(args.get(2).map(Value::unspan), Some(Value::Int(on)) if on.trailing_zeros() >= 6))
        };
        // A read after the removal of a loop variable, or of `x#index` itself: the removal
        // `OpRemove` makes steps the index back to the element before, for the plain step,
        // while x#index must name the place x was removed at (`@FR-I-Index`), which the removal
        // by index leaves.  The index the removal itself reads is not a read after it.
        fn scan(
            n: &Value,
            own: &impl Fn(&Value) -> bool,
            reads: &impl Fn(u16) -> bool,
            seen: &mut (bool, bool),
        ) {
            if own(n) {
                seen.0 = true;
                return;
            }
            if seen.0 && matches!(n, Value::Var(v) if reads(*v)) {
                seen.1 = true;
            }
            n.for_each_child(&mut |c| scan(c, own, reads, seen));
        }
        let reads = |v: u16| v == index || views.contains(&v);
        let mut seen = (false, false);
        for s in &lp.operators[1..] {
            scan(s, &own, &reads, &mut seen);
        }
        if !seen.1 {
            return;
        }
        fn respell(n: &mut Value, own: &impl Fn(&Value) -> bool, by_index: u32) {
            if own(n)
                && let Value::Call(_, args) = n
                && let [ix, coll, _, tp] = args.as_slice()
            {
                let call = Value::Call(by_index, vec![coll.clone(), tp.clone(), ix.clone()]);
                *n = Value::Drop(Box::new(call));
                return;
            }
            n.for_each_child_mut(&mut |c| respell(c, own, by_index));
        }
        for s in &mut lp.operators[1..] {
            respell(s, &own, by_index);
        }
    }

    /// `@FR-I-Item`, `@FR-I-Remove` (C14) — a walk of a keyed collection (a `hash`, an
    /// `index`, …) that removes its own record, `e#remove`, with a loop variable
    /// read after it: the record is copied into a keep the loop's pass owns before it goes, and
    /// the loop variables are bound to the keep after it, in a `walk follow keep` block.  The
    /// writes before the removal land in the record, and the variable then holds the removed
    /// one, which can be read and changed while the changes land nowhere.  The view walk reads
    /// the block as a removal its loop variables follow (`ViewWalk::kept_by_own_removal`), so
    /// they stay views of the record up to it.  Unfollowed, the variable was copied at its bind
    /// and every write before the removal was lost.  A loop that rebinds a loop variable itself
    /// is left alone: the variable may name another record than the one the removal takes.
    /// `LOFT_NO_OWN_KEYED_REMOVAL_KEEP=1`.
    pub(super) fn own_keyed_removal_keep(&mut self, loop_node: &mut Value, scope: u16) {
        if crate::env_once!(std::env::var_os("LOFT_NO_OWN_KEYED_REMOVAL_KEEP").is_some()) {
            return;
        }
        let hash_remove = self.data.def_nr("OpHashRemove");
        let op_remove = self.data.def_nr("OpRemove");
        let Value::Loop(lp) = loop_node.unspan() else {
            return;
        };
        let Some(Value::Set(cur, _)) = lp.operators.first().map(Value::unspan) else {
            return;
        };
        let cur = *cur;
        let views: Vec<u16> = lp.operators[1..]
            .iter()
            .filter_map(|s| match s.unspan() {
                Value::Set(v, r) if matches!(r.unspan(), Value::Var(c) if *c == cur) => Some(*v),
                _ => None,
            })
            .collect();
        let Some(&first) = views.first() else {
            return;
        };
        // The walk's own removal: of the record it stands on from a snapshot walk
        // (`OpHashRemove(h, cur, tp)`), or through its live cursor on a keyed collection
        // (`OpRemove(state, coll, on, tp)`, the state its step reads; `on`'s low six bits name
        // the kind, and a vector's — none set — is `own_removal_by_index`'s).
        let step = lp.operators[0].clone();
        let own = |n: &Value| match n {
            Value::Call(d, args) if *d == hash_remove => {
                matches!(args.get(1).map(Value::unspan), Some(Value::Var(c)) if *c == cur)
            }
            Value::Call(d, args) if *d == op_remove => {
                matches!(args.get(2).map(Value::unspan), Some(Value::Int(on)) if on.trailing_zeros() < 6)
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(st))
                        if step.any_node(&mut |m| matches!(m, Value::Var(x) if x == st)))
            }
            _ => false,
        };
        let mut removed = false;
        let mut read_after = false;
        let mut rebound = false;
        for s in &lp.operators[1..] {
            let bind = matches!(s.unspan(), Value::Set(v, r)
                if views.contains(v) && matches!(r.unspan(), Value::Var(c) if *c == cur));
            s.walk(&mut |n| {
                if own(n) {
                    removed = true;
                } else if let Value::Set(v, _) = n
                    && views.contains(v)
                    && !bind
                {
                    rebound = true;
                } else if removed && matches!(n, Value::Var(v) if views.contains(v)) {
                    read_after = true;
                }
            });
        }
        if !read_after || rebound {
            return;
        }
        let keep_tp = self.vars.tp(first).without_deps();
        let kt = match keep_tp.base() {
            Type::Reference(d, _) | Type::Enum(d, true, _) => {
                Value::Int(i32::from(self.data.def(*d).known_type()))
            }
            _ => return,
        };
        let keep = self.vars.add_unique("walk_keep", &keep_tp, scope);
        self.vars.defined(keep);
        let k = Value::Var(keep);
        let copy = vec![
            self.cl("OpFreeRef", std::slice::from_ref(&k)),
            self.cl("OpDatabase", &[k.clone(), kt.clone()]),
            self.cl("OpCopyRecord", &[Value::Var(cur), k.clone(), kt.clone()]),
        ];
        let reaim: Vec<Value> = views
            .iter()
            .map(|v| {
                v_set(
                    *v,
                    self.cl("OpGetField", &[k.clone(), Value::Int(0), kt.clone()]),
                )
            })
            .collect();
        fn wrap(n: &mut Value, own: &impl Fn(&Value) -> bool, copy: &[Value], reaim: &[Value]) {
            if own(n) {
                let mut ops = copy.to_vec();
                ops.push(std::mem::replace(n, Value::Null));
                ops.push(v_block(reaim.to_vec(), Type::Void, "walk follow reaim"));
                *n = v_block(ops, Type::Void, "walk follow keep");
                return;
            }
            n.for_each_child_mut(&mut |c| wrap(c, own, copy, reaim));
        }
        let Value::Loop(lp) = loop_node.unspan_mut() else {
            return;
        };
        for s in &mut lp.operators[1..] {
            wrap(s, &own, &copy, &reaim);
        }
        lp.operators.insert(1, v_set(keep, Value::Null));
    }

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
            own: Own::Index,
            bound: None,
            view: live_view(vec_expr, ops),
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
        // C13 step 4 — a call a walk-followed form follows is a removal here.
        let marked: Vec<Value> = ops[1..]
            .iter()
            .map(|s| self.calls_as_moves(s, vectors, ids))
            .collect();
        let mut rest = marked.clone();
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
        for s in &marked {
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

    /// `@FR-I-Position`, `@FR-R-WalkPlain` — @PLN241 P1b step b: a plain walk over a whole
    /// vector whose every move in its body is an insert or a removal by a name of the walked
    /// vector ([`followable_names`], checked by the caller) follows those moves without the
    /// walk table.  Beside each move the fix-up of [`index_fixup`] keeps the index on the
    /// element it gave, and a forward walk's cursor ([`Own::Next`]) on the element it gives
    /// next: the step is `i = n`, and `n = i + 1` opens the pass (the lowering table, README §
    /// The lowering).  A reverse walk steps down from the index and needs no cursor.  The loop
    /// variables follow their element as a registered walk's do ([`Self::loop_views`],
    /// `@FR-I-Item`): the plain step changes how the index moves, not what the loop variable
    /// names.  A walk over a slice `v[lo..hi]` (`slice`, its two bound variables) keeps the
    /// bound its step reads on the same elements: `hi` forward, where the slice's own cursor
    /// `_next` is the walk's `n`, and `lo` reverse.  Answers the statements to put before the
    /// loop (the cursor's start), or `None` when the step is not the shape this rewrites (the
    /// walk then stays on the table).
    #[expect(
        clippy::too_many_arguments,
        reason = "one walk's shape: its index, vector, names, direction, slice and scope"
    )]
    pub(super) fn follow_moves_in_a_plain_walk(
        &mut self,
        loop_node: &mut Value,
        index: u16,
        vec_expr: &Value,
        vectors: &[Value],
        rev: bool,
        slice: Option<(u16, u16)>,
        scope: u16,
    ) -> Option<Vec<Value>> {
        let ids = FollowIds::of(&self.data)?;
        let Value::Loop(lp) = loop_node.unspan_mut() else {
            return None;
        };
        let slice_cursor = match slice {
            Some(_) if !rev => Some(slice_cursor(lp.operators.first()?, index, ids.add)?),
            _ => None,
        };
        if !rev && slice.is_none() && !has_forward_step(lp.operators.first()?, index, ids.add) {
            return None;
        }
        let views = self.loop_views(&lp.operators, vec_expr, vectors, ids, scope);
        let view = live_view(vec_expr, &lp.operators);
        let (header, body) = lp.operators.split_first_mut()?;
        let (own, init) = if rev {
            if removes_and_inserts(body, vectors, ids, index)
                || own_removal_may_repeat(body, index, ids.own_remove)
                || clears(body, vectors, ids)
            {
                let gone = self.vars.add_unique("walk_gone", &Type::Boolean, scope);
                self.vars.defined(gone);
                (
                    Own::Down(Some(gone)),
                    vec![v_set(gone, Value::Boolean(false))],
                )
            } else {
                (Own::Down(None), Vec::new())
            }
        } else if let Some(next) = slice_cursor {
            // The slice's step already reads its cursor: `i = n; n = i + 1`.
            (Own::Next(next), Vec::new())
        } else {
            let tp = self.vars.tp(index).clone();
            let next = self.vars.add_unique("walk_next", &tp, scope);
            self.vars.defined(next);
            cursor_step(header, index, next, ids.add);
            (Own::Next(next), vec![v_set(next, one_past(index, ids))])
        };
        // `x#last` asks whether a next element is there: forward at `i + 1`, which is the
        // cursor until the element itself goes; then the cursor is the index, where the
        // element after it now is.  So it reads the cursor (`@FR-I-Position`).  A slice reads
        // its cursor already, and a reverse walk the index below, which the fix-ups keep.
        if let Own::Next(next) = own {
            for stmt in body.iter_mut() {
                last_reads_cursor(stmt, index, next, ids);
            }
        }
        let w = Walked {
            index,
            vectors,
            scope,
            ids,
            views: views.as_ref(),
            kept: std::cell::Cell::new(false),
            own,
            bound: slice.map(|(lo, hi)| if rev { lo } else { hi }),
            view,
        };
        for stmt in body {
            self.follow_in(stmt, &w);
        }
        if let Some(lv) = &views
            && w.kept.get()
        {
            lp.operators.insert(1, v_set(lv.keep, Value::Null));
        }
        if let Own::Next(next) = own
            && slice_cursor.is_none()
        {
            lp.operators.insert(1, v_set(next, one_past(index, ids)));
        }
        if let Own::Down(Some(gone)) = own {
            lp.operators.insert(1, v_set(gone, Value::Boolean(false)));
        }
        Some(init)
    }

    /// `@FR-I-Position`, `@FR-R-WalkPlain` — the holder's moves, followed (@PLN241 step 3): a
    /// plain walk whose vector is read at `holder[at]` keeps `at` on that vector across each
    /// insert and removal its body makes on `holder`, with the same fix-up a walk's own index
    /// takes ([`index_fixup`]).  The removal of the walked vector itself makes `at` null
    /// ([`Own::Gone`]): the walk's next read of its vector is the empty one, and the step ends
    /// the walk, as the table ends a walk whose vector left.  Answers `None`, rewriting
    /// nothing, when the walk has no `iter next` header that reads it.
    pub(super) fn follow_holder_index(
        &mut self,
        loop_node: &mut Value,
        at: u16,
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
        let vectors = [holder.clone()];
        let w = Walked {
            index: at,
            vectors: &vectors,
            scope,
            ids,
            views: None,
            kept: std::cell::Cell::new(false),
            own: Own::Gone,
            bound: None,
            view: None,
        };
        for stmt in body {
            self.follow_in(stmt, &w);
        }
        Some(())
    }

    fn follow_in(&mut self, node: &mut Value, w: &Walked<'_>) {
        // C13 step 4 — a callee's move, followed in a form of the callee.
        if self.followed_call(node, w) || self.follow_walk_call(node, w) {
            return;
        }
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
        // `clear`: nothing is ahead, and the element given last is gone.  Forward the walk
        // stands before the first place, `i = -1; n = 0`, so an element added later is given
        // (`@FR-I-Position`, as the table's `place = -1`); a slice ends where it starts.
        // Reverse it ends.
        if let Value::Call(d, args) = node.unspan()
            && *d == w.ids.clear
            && names_walked(args.first(), w.vectors)
        {
            let mut ops = vec![node.unspan().clone(), v_set(w.index, Value::Int(-1))];
            match w.own {
                Own::Next(n) => ops.push(v_set(n, Value::Int(0))),
                Own::Down(Some(gone)) => ops.push(v_set(gone, Value::Boolean(true))),
                Own::Index | Own::Down(None) | Own::Gone => return,
            }
            if let Some(b) = w.bound {
                ops.push(v_set(b, Value::Int(0)));
            }
            *node.unspan_mut() = v_block(ops, Type::Void, "walk follow");
            return;
        }
        if let Value::Call(d, args) = node.unspan()
            && *d == w.ids.remove
            && names_walked(args.first(), w.vectors)
        {
            let args = args.clone();
            *node.unspan_mut() = self.followed_removal(args, w);
            return;
        }
        if let Value::Call(d, args) = node.unspan()
            && *d == w.ids.hash_remove
            && matches!(w.own, Own::Next(_) | Own::Down(_) | Own::Index)
            && w.bound.is_none()
            && names_walked(args.first(), w.vectors)
        {
            let args = args.clone();
            *node.unspan_mut() = self.followed_hash_removal(args, w);
            return;
        }
        // `x#remove` is `OpRemove` on the walk's own index.  Forward it steps the index back to
        // the element before the place when it removed: the cursor is the place again, one
        // past that index, and the index the place x was removed at (`@FR-I-Index`), so
        // `n == i` says the walk stands in the gap.  Reverse it leaves the index, and `gone`
        // says so.  Where the element is already gone it removes nothing (`@FR-I-Remove`):
        // asked of `n == i` or `gone`, so a second removal in one pass reads no neighbour.
        if let Value::Call(d, args) = node.unspan()
            && *d == w.ids.own_remove
            && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == w.index)
        {
            let call = node.unspan().clone();
            // Forward, a `clear` leaves `i` before the first place: no element there either.
            let present = match w.own {
                Own::Next(n) => v_if(
                    FollowIds::call(w.ids.lt, vec![Value::Var(w.index), Value::Int(0)]),
                    Value::Boolean(false),
                    FollowIds::call(
                        w.ids.not,
                        vec![FollowIds::call(
                            w.ids.eq,
                            vec![Value::Var(n), Value::Var(w.index)],
                        )],
                    ),
                ),
                Own::Down(Some(gone)) => FollowIds::call(w.ids.not, vec![Value::Var(gone)]),
                Own::Index | Own::Down(None) | Own::Gone => return,
            };
            let ops = match w.own {
                Own::Next(n) => {
                    let tp = self.vars.tp(w.index).clone();
                    let at = self.vars.add_unique("walk_own_at", &tp, w.scope);
                    self.vars.defined(at);
                    let mut ops = vec![
                        v_set(at, Value::Var(w.index)),
                        call,
                        v_set(n, one_past(w.index, w.ids)),
                        v_set(w.index, Value::Var(at)),
                    ];
                    // Forward, a slice's end lies past the element: one less.
                    if let Some(hi) = w.bound {
                        ops.push(v_set(
                            hi,
                            FollowIds::call(w.ids.min, vec![Value::Var(hi), Value::Int(1)]),
                        ));
                    }
                    ops
                }
                Own::Down(Some(gone)) => vec![call, v_set(gone, Value::Boolean(true))],
                Own::Index | Own::Down(None) | Own::Gone => return,
            };
            *node.unspan_mut() = v_if(
                present,
                v_block(ops, Type::Void, "walk follow"),
                Value::Null,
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
        let vector = w.fixup_vector(&args[0]);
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
            ops.push(self.keep_own_element(own, &vector, lv, w));
            own
        });
        ops.push(v_set(r, FollowIds::call(w.ids.remove, args)));
        self.after_removal(r, k, &vector, own, w, &mut ops);
        v_block(ops, Type::Boolean, "walk follow remove")
    }

    /// `@FR-Col-Group`, `@FR-I-Position` — `OpHashRemove(v, rec, tp)` of the walked vector: a
    /// linked group's vector member letting a record go, at a place only the store knows.  A
    /// record is in the vector once, so the walk learns where it lay from its own element:
    /// the element itself when `rec` is it, before it when the element then stands one place
    /// lower, after it otherwise.  The fix-up is a removal's at `k`: the index, one below it,
    /// or the length before the removal.  Every comparison the fix-up makes, of `k` with the
    /// index and the cursor, answers for that `k` as for the true place.  A slice's bound
    /// would need the true place, so a walk over a slice keeps the table
    /// (`followable_body_moves`).  A walk on the table steps from it, and the fix-up moves
    /// only its index, so `x#index` stays x's position (`@FR-I-Index`, loft#2851).
    fn followed_hash_removal(&mut self, args: Vec<Value>, w: &Walked<'_>) -> Value {
        let ids = w.ids;
        let i = Value::Var(w.index);
        let vector = w.fixup_vector(&args[0]);
        let int_tp = self.vars.tp(w.index).clone();
        // The element's identity, borrowed from the walked vector's root.  Named as the
        // lowering's record lookups are (`__ref_`), which the scope pass keeps a view across a
        // removal: the unlink frees nothing, and every comparison runs before a sibling's
        // removal frees the record.
        let rec_tp = match args[1].unspan() {
            Value::Var(v) => self.vars.tp(*v).without_deps(),
            _ => Type::Reference(0, crate::data::Deps::none()),
        };
        let cur_tp = match root_var(&vector) {
            Some(root) => rec_tp.with_deps(&crate::data::Deps::frame1(root)),
            None => rec_tp,
        };
        let hl = self.vars.add_unique("walk_hash_len", &int_tp, w.scope);
        let cur = self.vars.add_unique("_ref_walk_cur", &cur_tp, w.scope);
        let own = self.vars.add_unique("walk_own", &Type::Boolean, w.scope);
        let r = self
            .vars
            .add_unique("walk_removed", &Type::Boolean, w.scope);
        let k = self.vars.add_unique("walk_move_at", &int_tp, w.scope);
        for v in [hl, cur, own, r, k] {
            self.vars.defined(v);
        }
        let vref = self.data.def_nr("OpVectorRefNullable");
        let eq_ref = self.data.def_nr("OpEqRef");
        let lt = |a: Value, b: Value| FollowIds::call(ids.lt, vec![a, b]);
        let is_null = |v: u16| FollowIds::call(ids.is_null, vec![Value::Var(v)]);
        let below = FollowIds::call(ids.add, vec![i.clone(), Value::Int(-1)]);
        let mut ops = vec![
            v_set(hl, FollowIds::call(ids.len, vec![vector.clone()])),
            // A negative index would read from the end: before the first place is no element.
            v_set(
                cur,
                Value::Call(
                    vref,
                    vec![
                        vector.clone(),
                        v_if(lt(i.clone(), Value::Int(0)), Value::Var(hl), i.clone()),
                    ],
                ),
            ),
            v_set(
                own,
                v_if(
                    is_null(cur),
                    Value::Boolean(false),
                    Value::Call(eq_ref, vec![Value::Var(cur), args[1].clone()]),
                ),
            ),
        ];
        if let Some(lv) = w.views {
            ops.push(self.keep_own_element(own, &vector, lv, w));
        }
        ops.push(Value::Call(w.ids.hash_remove, args));
        ops.push(v_set(
            r,
            lt(
                FollowIds::call(ids.len, vec![vector.clone()]),
                Value::Var(hl),
            ),
        ));
        // At or past the end every element lies before the index; before the first place,
        // after it.
        let moved_down = v_if(
            lt(Value::Int(0), i.clone()),
            Value::Call(
                eq_ref,
                vec![
                    Value::Call(vref, vec![vector.clone(), below.clone()]),
                    Value::Var(cur),
                ],
            ),
            Value::Boolean(false),
        );
        ops.push(v_set(
            k,
            v_if(
                Value::Var(own),
                i.clone(),
                v_if(
                    is_null(cur),
                    v_if(lt(i, Value::Int(0)), Value::Var(hl), below.clone()),
                    v_if(moved_down, below, Value::Var(hl)),
                ),
            ),
        ));
        self.after_removal(r, k, &vector, w.views.map(|_| own), w, &mut ops);
        ops.pop();
        v_block(ops, Type::Void, "walk follow remove")
    }

    /// C14 — `if own { <the element copied into the keep record> }`, before it goes.
    fn keep_own_element(
        &mut self,
        own: u16,
        vector: &Value,
        lv: &LoopViews,
        w: &Walked<'_>,
    ) -> Value {
        v_if(
            Value::Var(own),
            self.keep_element(vector, lv, w),
            Value::Null,
        )
    }

    /// The element copied into the keep record.
    pub(super) fn keep_element(&mut self, vector: &Value, lv: &LoopViews, w: &Walked<'_>) -> Value {
        let read = self.element_at(vector, lv, w);
        let keep = Value::Var(lv.keep);
        let copy = vec![
            self.cl("OpFreeRef", std::slice::from_ref(&keep)),
            self.cl("OpDatabase", &[keep.clone(), lv.kt.clone()]),
            self.cl("OpCopyRecord", &[read, keep, lv.kt.clone()]),
        ];
        w.kept.set(true);
        v_block(copy, Type::Void, "walk follow")
    }

    /// The loop variables bound to the keep record.
    pub(super) fn aim_at_keep(&self, lv: &LoopViews) -> Vec<Value> {
        lv.views
            .iter()
            .map(|e| {
                v_set(
                    *e,
                    self.op_call(
                        "OpGetField",
                        &[Value::Var(lv.keep), Value::Int(0), lv.kt.clone()],
                    ),
                )
            })
            .collect()
    }

    /// After a removal that answered `r`, at `k`: the fix-up where it removed, the loop
    /// variables bound to the keep (the element's own removal) or read again, then `r`.
    fn after_removal(
        &mut self,
        r: u16,
        k: u16,
        vector: &Value,
        own: Option<u16>,
        w: &Walked<'_>,
        ops: &mut Vec<Value>,
    ) {
        let mut fix = vec![removal_fixup(k, vector, w)];
        if let Some(b) = w.bound {
            fix.push(index_fixup(k, vector, 1, w.ids.lt, w.ids.min, (b, b), w));
        }
        ops.push(v_if(
            Value::Var(r),
            v_block(fix, Type::Void, "walk follow"),
            Value::Null,
        ));
        if let (Some(lv), Some(own)) = (w.views, own) {
            let kept = self.aim_at_keep(lv);
            let reaim = self.reaim(vector, lv, w);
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
    }

    /// `x = OpInsertVector(v, size, k, tp); if x != null { <one on where k lay at or before
    /// the element> }`.  The length after it is one more, so a negative `k` names `k + len - 1`.
    fn followed_insert(&mut self, x: u16, mut args: Vec<Value>, w: &Walked<'_>) -> Value {
        let mut ops = Vec::new();
        let k = self.move_index(&mut args, 2, &mut ops, w);
        let vector = w.fixup_vector(&args[0]);
        ops.push(v_set(x, FollowIds::call(w.ids.insert, args)));
        let i = w.index;
        // An insert at or before the index moves the cursor: `k <= i`, which is `k < n` while
        // `n` is one past the place.  Where the walk's own element was removed `n` is the index
        // itself, and an insert there lands in the gap the element left, behind the walk, as
        // the table's `gone` places it (`@FR-I-Position`).
        let fix = match w.own {
            Own::Next(next) => v_block(
                vec![
                    index_fixup(k, &vector, -1, w.ids.le, w.ids.add, (next, i), w),
                    index_fixup(k, &vector, -1, w.ids.le, w.ids.add, (i, i), w),
                ],
                Type::Void,
                "walk follow",
            ),
            // Reverse, an insert at the index lands before the element given last, ahead of
            // the walk, unless that element was removed: then it is in the gap, behind.
            Own::Down(Some(gone)) => v_if(
                FollowIds::call(w.ids.eq, vec![at_of(k, &vector, -1, w.ids), Value::Var(i)]),
                v_if(
                    Value::Var(gone),
                    Value::Null,
                    index_fixup(k, &vector, -1, w.ids.le, w.ids.add, (i, i), w),
                ),
                index_fixup(k, &vector, -1, w.ids.le, w.ids.add, (i, i), w),
            ),
            Own::Index | Own::Down(None) | Own::Gone => {
                index_fixup(k, &vector, -1, w.ids.le, w.ids.add, (i, i), w)
            }
        };
        let inserted = FollowIds::call(
            w.ids.not,
            vec![FollowIds::call(w.ids.is_null, vec![Value::Var(x)])],
        );
        let mut then = vec![fix];
        // An insert before a slice's bound moves it (`k < b`): one at the end itself lands
        // past the slice.
        if let Some(b) = w.bound {
            then.push(index_fixup(k, &vector, -1, w.ids.lt, w.ids.add, (b, b), w));
        }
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
    pub(super) fn reaim(&self, vector: &Value, lv: &LoopViews, w: &Walked<'_>) -> Vec<Value> {
        lv.views
            .iter()
            .map(|e| v_set(*e, self.element_at(vector, lv, w)))
            .collect()
    }
}

/// `if k < 0 { if k + len + bias < p { t ± 1 } } else if k < p (or <=) { t ± 1 }`: the
/// position `k` names, against the length after the move, compared with `p` and moving `t`
/// (`(t, p)` is `(i, i)` for the index, `(n, n)` or `(n, i)` for a forward walk's cursor).
/// The fix-up beside a removal at `k` of the walked vector, run where it removed: the index,
/// and what the walk keeps beside it ([`Own`]), move where the removal lay before them.
fn removal_fixup(k: u16, vector: &Value, w: &Walked<'_>) -> Value {
    let i = w.index;
    match w.own {
        Own::Index | Own::Down(None) => index_fixup(k, vector, 1, w.ids.lt, w.ids.min, (i, i), w),
        // The element itself, asked before the fix-up moves the index: the walk then
        // stands in the gap it left.
        Own::Down(Some(gone)) => v_block(
            vec![
                v_if(
                    FollowIds::call(w.ids.eq, vec![at_of(k, vector, 1, w.ids), Value::Var(i)]),
                    v_set(gone, Value::Boolean(true)),
                    Value::Null,
                ),
                index_fixup(k, vector, 1, w.ids.lt, w.ids.min, (i, i), w),
            ],
            Type::Void,
            "walk follow",
        ),
        // The cursor moves where the removal lay before IT: before the element, or the
        // element itself, which leaves the cursor on the index (`n` was `i + 1`).
        Own::Next(next) => v_block(
            vec![
                index_fixup(k, vector, 1, w.ids.lt, w.ids.min, (next, next), w),
                index_fixup(k, vector, 1, w.ids.lt, w.ids.min, (i, i), w),
            ],
            Type::Void,
            "walk follow",
        ),
        // Asked of the index before the fix-up: null compares below every position, so
        // the fix-up then leaves it null.
        Own::Gone => v_block(
            vec![
                own_place_gone(k, vector, w),
                index_fixup(k, vector, 1, w.ids.lt, w.ids.min, (i, i), w),
            ],
            Type::Void,
            "walk follow",
        ),
    }
}

/// The position a move at `k` names, after it: a negative `k` counts from the end, the length
/// before the move being `len + bias`.
fn at_of(k: u16, vector: &Value, bias: i32, ids: FollowIds) -> Value {
    v_if(
        FollowIds::call(ids.lt, vec![Value::Var(k), Value::Int(0)]),
        FollowIds::call(
            ids.add,
            vec![
                Value::Var(k),
                FollowIds::call(
                    ids.add,
                    vec![
                        FollowIds::call(ids.len, vec![vector.clone()]),
                        Value::Int(bias),
                    ],
                ),
            ],
        ),
        Value::Var(k),
    )
}

/// Whether `body` both removes from the walked vector (by any spelling) and inserts into it:
/// only then can an insert land in the gap a removed element left.
fn removes_and_inserts(body: &[Value], vectors: &[Value], ids: FollowIds, index: u16) -> bool {
    let mut removes = false;
    let mut inserts = false;
    for stmt in body {
        stmt.any_node(&mut |n| {
            if let Value::Call(d, args) = n {
                if *d == ids.insert && names_walked(args.first(), vectors) {
                    inserts = true;
                }
                if (*d == ids.remove && names_walked(args.first(), vectors))
                    || (*d == ids.own_remove
                        && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == index))
                {
                    removes = true;
                }
            }
            false
        });
    }
    removes && inserts
}

fn index_fixup(
    k: u16,
    vector: &Value,
    bias: i32,
    before: u32,
    step: u32,
    (target, place): (u16, u16),
    w: &Walked<'_>,
) -> Value {
    let ids = w.ids;
    let i = Value::Var(place);
    let shift = || {
        v_set(
            target,
            FollowIds::call(step, vec![Value::Var(target), Value::Int(1)]),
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

/// Does `body` clear the walked vector?  A reverse walk then keeps `gone`, which the clear
/// sets: no element is left for `x#remove`.
fn clears(body: &[Value], vectors: &[Value], ids: FollowIds) -> bool {
    body.iter().any(|s| {
        s.any_node(
            &mut |n| matches!(n, Value::Call(d, a) if *d == ids.clear && names_walked(a.first(), vectors)),
        )
    })
}

/// `@FR-I-Position` — `v.clear()` in a walk's body is the standard library's one-statement
/// `clear`, which the walk forms read as the move it makes: `OpClearVector(v)` in its place.
pub(super) fn spell_vector_clears(body: &mut [Value], data: &Data) {
    let op = data.def_nr("OpClearVector");
    if op == u32::MAX {
        return;
    }
    let is_clear = |d: u32| {
        let def = data.def(d);
        let def_body = data.body(d);
        def.original_name() == "clear" && def.position.file.as_str().ends_with("01_code.loft") && {
            let mut calls = 0;
            let mut only = true;
            def_body.code.walk(&mut |n| {
                if let Value::Call(c, a) = n {
                    calls += 1;
                    only &= *c == op
                        && matches!(a.as_slice(), [x] if matches!(x.unspan(), Value::Var(0)));
                }
            });
            calls == 1 && only
        }
    };
    for stmt in body {
        stmt.map_nodes(&mut |n| {
            if let Value::Call(d, args) = n
                && args.len() == 1
                && is_clear(*d)
            {
                *n = Value::Call(op, std::mem::take(args));
            }
        });
    }
}

/// Can the walk's own removal `x#remove` run twice in one pass: it is written twice, or once
/// inside a loop of the body?  The plain step steps the index back at each, so only the walk
/// that knows its element is gone answers the second ([`Own`]).
pub(super) fn own_removal_may_repeat(body: &[Value], index: u16, own_remove: u32) -> bool {
    fn count(n: &Value, index: u16, own_remove: u32, in_loop: bool, seen: &mut usize) {
        if let Value::Call(d, args) = n
            && *d == own_remove
            && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == index)
        {
            *seen += if in_loop { 2 } else { 1 };
        }
        let in_loop = in_loop || matches!(n, Value::Loop(_));
        n.for_each_child(&mut |c| count(c, index, own_remove, in_loop, seen));
    }
    let mut seen = 0;
    for s in body {
        count(s, index, own_remove, false, &mut seen);
    }
    seen > 1
}

/// `if (k < 0 ? k + len + 1 : k) == at { at = null }`: the removal took the walked vector
/// out of its holder (`len` is the length after it).
fn own_place_gone(k: u16, vector: &Value, w: &Walked<'_>) -> Value {
    let ids = w.ids;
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
    v_if(
        FollowIds::call(ids.eq, vec![at, Value::Var(w.index)]),
        v_block(
            vec![v_set(w.index, Value::Int(i32::MIN))],
            Type::Void,
            "walk follow",
        ),
        Value::Null,
    )
}

/// `i + 1`.
fn one_past(index: u16, ids: FollowIds) -> Value {
    FollowIds::call(ids.add, vec![Value::Var(index), Value::Int(1)])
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

/// In each `x#last` of a forward whole walk, `if i + 1 < 0 { true } else { len(v) <= i + 1 }`,
/// `i + 1` becomes the cursor `n`.
fn last_reads_cursor(node: &mut Value, index: u16, next: u16, ids: FollowIds) {
    let one_on = |e: &Value| {
        matches!(e.unspan(), Value::Call(d, a) if *d == ids.add
            && matches!(a.as_slice(), [l, r] if matches!(l.unspan(), Value::Var(v) if *v == index)
                && matches!(r.unspan(), Value::Int(1))))
    };
    let is_last = |n: &Value| {
        let Value::If(cond, then_b, else_b) = n.unspan() else {
            return false;
        };
        matches!(then_b.unspan(), Value::Boolean(true))
            && matches!(cond.unspan(), Value::Call(d, a) if *d == ids.lt
                && matches!(a.as_slice(), [e, z] if one_on(e) && matches!(z.unspan(), Value::Int(0))))
            && matches!(else_b.unspan(), Value::Call(d, a) if *d == ids.le
                && matches!(a.as_slice(), [l, e] if one_on(e)
                    && matches!(l.unspan(), Value::Call(ld, _) if *ld == ids.len)))
    };
    if is_last(node) {
        node.map_nodes(&mut |n| {
            if one_on(n) {
                *n = Value::Var(next);
            }
        });
        return;
    }
    node.for_each_child_mut(&mut |c| last_reads_cursor(c, index, next, ids));
}

/// A forward slice walk's cursor `n`, read off its step `i = n; n = n + 1`.
fn slice_cursor(header: &Value, index: u16, add: u32) -> Option<u16> {
    let mut found = None;
    header.any_node(&mut |n| {
        if let Value::Set(x, rhs) = n
            && *x == index
            && let Value::Var(c) = rhs.unspan()
            && header.any_node(&mut |m| is_forward_step(m, *c, add))
        {
            found = Some(*c);
            return true;
        }
        false
    });
    found
}

/// `i = i + 1` becomes `i = n`: the step reads the cursor the moves kept.
fn cursor_step(header: &mut Value, index: u16, next: u16, add: u32) {
    header.map_nodes(&mut |n| {
        if is_forward_step(n.unspan(), index, add)
            && let Value::Set(_, rhs) = n.unspan_mut()
        {
            **rhs = Value::Var(next);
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

/// The variable a vector expression is read from: `v`, or `b` of `b.v` / `b.s.v`, or of
/// `b.h["k"]!.v` (the unwrap reads what its temporary was set to).
fn root_var(expr: &Value) -> Option<u16> {
    match expr.unspan() {
        Value::Var(v) => Some(*v),
        Value::Call(_, args) => root_var(args.first()?),
        Value::Block(bl) if bl.name == "ncr" => match bl.operators.first().map(Value::unspan) {
            Some(Value::Set(_, rhs)) => root_var(rhs),
            _ => None,
        },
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

// ── A removal a callee makes, followed (@PLN236 C13 steps 4 and 5, P3-D39) ──

/// The origin tag of a walk-followed form.
const FORM_WHY: &str = "a walk-followed form (@PLN236 C13 step 4)";

/// The moves a form must not make besides its one removal: every operator that inserts,
/// removes, clears or reorders.
const MOVES: [&str; 13] = [
    "OpRemoveVector",
    "OpInsertVector",
    "OpClearVector",
    "OpRemove",
    "OpHashRemove",
    "OpKeepRange",
    "OpKeepVectorRange",
    "OpPrependVector",
    "OpSortVector",
    "OpReverseVector",
    "OpClear",
    "OpClearKeyed",
    "OpSetKeyed",
];

/// `LOFT_NO_WALK_CALL_FOLLOW=1` leaves a callee's removal to the walk table, as before.
pub(super) fn call_follow_enabled() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_WALK_CALL_FOLLOW").is_some())
}

/// Does `code`, the body of a callee handed the walked vector at parameter `p`, remove from
/// `p` exactly once and otherwise only read it — no loop, no function value, no `yield`, no
/// other move of any vector, `p` handed to no call and bound to nothing?  Only such a removal
/// is the one move its pass can make, which the walk's keep needs (`MoveOrder`).  Every node
/// this does not name answers no: a `Var(p)` anywhere but a read or the removal counts
/// against the match of `uses` and `allowed`, so an unnamed shape declines, the safe side.
fn removes_once(code: &Value, p: u16, data: &Data) -> bool {
    let is_p = |a: &Value| matches!(a.unspan(), Value::Var(v) if *v == p);
    let (mut uses, mut allowed, mut removals, mut bad) = (0usize, 0usize, 0usize, false);
    code.walk(&mut |n| match n {
        Value::Var(v) if *v == p => uses += 1,
        Value::Loop(_) | Value::CallRef(..) | Value::Yield(_) => bad = true,
        Value::Set(v, _) if *v == p => bad = true,
        Value::Call(d, args) => {
            let name = data.def(*d).name();
            if MOVES.contains(&name) {
                if name == "OpRemoveVector" && args.first().is_some_and(is_p) {
                    removals += 1;
                    allowed += 1;
                } else {
                    bad = true;
                }
                allowed += args.iter().skip(1).filter(|a| is_p(a)).count();
            } else if name.starts_with("Op") {
                let reads = name.starts_with("OpGet")
                    || name.starts_with("OpLength")
                    || name.starts_with("OpVectorRef");
                let here = args.iter().filter(|a| is_p(a)).count();
                if reads {
                    allowed += here;
                } else if here > 0 {
                    bad = true;
                }
            } else if args.iter().any(is_p) {
                bad = true;
            }
        }
        _ => {}
    });
    !bad && removals == 1 && uses == allowed
}

impl Parser {
    /// `@FR-I-Position`, `@FR-I-Item` (C13 step 4, P3-D39) — the parameter at which this call
    /// hands the walked vector (one of `vectors`) to a callee whose removal from it a
    /// walk-followed form can follow, or `None`.  The callee is a function of this program
    /// with a body, not the caller itself, with no hidden parameter and an answer that borrows
    /// nothing; the vector goes to one parameter of vector type, and every other argument
    /// holds no store, so no other parameter reaches the walked vector; the body removes from
    /// it once ([`removes_once`]).
    pub(super) fn followable_call(
        &self,
        d: u32,
        args: &[Value],
        vectors: &[Value],
    ) -> Option<usize> {
        if !call_follow_enabled() || d == self.context || d >= self.data.definitions() {
            return None;
        }
        let def = self.data.def(d);
        let def_body = self.data.body(d);
        if !matches!(def.def_type, super::DefType::Function)
            || matches!(def_body.code.unspan(), Value::Null)
            || def_body.variables.done
            || !def.returned.depend().is_empty()
            || args.len() != def.attributes.len()
            || def
                .attributes
                .iter()
                .any(|a| a.hidden || a.name_made || a.name.starts_with("__"))
            || def.name().contains('@')
        {
            return None;
        }
        let mut handed = None;
        for (i, a) in args.iter().enumerate() {
            if names_walked(Some(a), vectors) {
                if handed.is_some() {
                    return None;
                }
                handed = Some(i);
            } else if crate::data::holds_dbref(&def.attributes[i].typedef)
                || matches!(def.attributes[i].typedef.base(), Type::RefVar(_))
            {
                return None;
            }
        }
        let p = handed?;
        let pv = u16::try_from(p).ok()?;
        if !matches!(def.attributes[p].typedef.base(), Type::Vector(..)) {
            return None;
        }
        removes_once(&def_body.code, pv, &self.data).then_some(p)
    }

    /// `stmt` with each call [`Self::followable_call`] admits written as the removal it makes,
    /// `OpRemoveVector(<the walked vector>, 0, null)`, and each one the walk noted as the move it
    /// makes ([`Self::walk_call_as_move`]): what the move order and the disturbance check read in
    /// place of the call.
    fn calls_as_moves(&self, stmt: &Value, vectors: &[Value], ids: FollowIds) -> Value {
        fn apply(n: &mut Value, f: &dyn Fn(&Value) -> Option<Value>) {
            if let Some(m) = f(n) {
                *n.unspan_mut() = m;
                return;
            }
            n.for_each_child_mut(&mut |c| apply(c, f));
        }
        let mut out = stmt.clone();
        apply(&mut out, &|n| {
            if let Some(m) = vectors.first().and_then(|v| self.walk_call_as_move(n, v)) {
                return Some(m);
            }
            let Value::Call(d, args) = n.unspan() else {
                return None;
            };
            let p = self.followable_call(*d, args, vectors)?;
            Some(Value::Call(
                ids.remove,
                vec![args[p].clone(), Value::Int(0), Value::Null],
            ))
        });
        out
    }

    /// The walk-followed form of `callee` for parameter `p`: a twin that takes the walk's index
    /// and cursor by `&` after its parameters — and, where the walk keeps its loop variable's
    /// element (`keep`: its type, type number and element size), the keep and an own flag —
    /// and makes beside its one removal from `p` the fix-up the walk's own body would make
    /// there ([`removal_fixup`]), copying the element into the keep first where the removal
    /// takes it (C14).  One form per callee, parameter and keep shape.
    fn walk_followed_form(
        &mut self,
        callee: u32,
        param: usize,
        index_tp: &Type,
        keep: Option<(Type, Value, Option<Value>)>,
        ids: FollowIds,
    ) -> u32 {
        let base = self.data.def(callee).name().to_string();
        let name = format!("{base}@wf{}{param}", if keep.is_some() { "k" } else { "" });
        // A callee of a library keeps its forms beside it, in its own source.
        let of = self.data.def(callee);
        let key = crate::data::made_key(&name, of.made);
        let known = self.data.source_nr(of.source, &key);
        if known != u32::MAX {
            return known;
        }
        let pv = u16::try_from(param).unwrap_or(u16::MAX);
        let form = self.data.add_ir_twin(
            callee,
            crate::twins::Assumption::WalkFollowed(pv),
            &name,
            FORM_WHY,
        );
        let count = self.data.def(form).attributes.len();
        let ref_int = Type::RefVar(Box::new(index_tp.clone()));
        let at = crate::shared_call::insert_param(&mut self.data, form, count, &ref_int);
        let next = crate::shared_call::insert_param(&mut self.data, form, count + 1, &ref_int);
        let kept = keep.map(|(tp, kt, size)| {
            let ktp = Type::RefVar(Box::new(Type::optional(tp.clone())));
            let slot = crate::shared_call::insert_param(&mut self.data, form, count + 2, &ktp);
            let own = crate::shared_call::insert_param(
                &mut self.data,
                form,
                count + 3,
                &Type::RefVar(Box::new(Type::Boolean)),
            );
            FormKeep {
                slot,
                own,
                kt,
                size,
                tp,
            }
        });
        let fops = FormOps::of(&self.data, ids);
        let lexer = &mut self.lexer;
        let def = &mut self.data.definitions[form as usize];
        let def_body = &mut self.data.bodies[form as usize];
        let mut code = std::mem::replace(&mut def_body.code, Value::Null);
        let scope = match code.unspan() {
            Value::Block(b) => b.scope,
            _ => 0,
        };
        let vector = Value::Var(pv);
        let vectors = [vector.clone()];
        let walked = Walked {
            index: at,
            vectors: &vectors,
            scope,
            ids,
            views: None,
            kept: std::cell::Cell::new(false),
            own: Own::Next(next),
            bound: None,
            view: None,
        };
        let mut site = FormSite {
            vars: &mut def_body.variables,
            lexer,
            fops,
            walked: &walked,
            keep: kept.as_ref(),
            index_tp,
        };
        fn each(node: &mut Value, site: &mut FormSite<'_, '_>) {
            if !site.rewrite(node) {
                node.for_each_child_mut(&mut |c| each(c, site));
            }
        }
        each(&mut code, &mut site);
        self.data.bodies[form as usize].code = code;
        form
    }

    /// The call `node` to a callee [`Self::followable_call`] admits, as its walk-followed form:
    /// handed the walk's index and cursor by `&` (and the keep and an own flag where the walk
    /// follows its loop variables), and followed by the loop variables read again — at the
    /// keep where the callee removed their element, at `x#index` otherwise — in the block the
    /// scope pass knows a followed removal by (`walk follow remove` holding `walk follow
    /// reaim`, `index_proof::followed_moves`).  `false` leaves the call as it is.
    fn followed_call(&mut self, node: &mut Value, w: &Walked<'_>) -> bool {
        let Value::Call(d, args) = node.unspan() else {
            return false;
        };
        let Own::Next(next) = w.own else {
            return false;
        };
        if w.bound.is_some() {
            return false;
        }
        let Some(p) = self.followable_call(*d, args, w.vectors) else {
            return false;
        };
        let (callee, mut args) = (*d, args.clone());
        let vector = w.fixup_vector(&args[p]);
        let index_tp = self.vars.tp(w.index).clone();
        let keep = w.views.map(|lv| {
            (
                self.vars.tp(lv.keep).without_deps(),
                lv.kt.clone(),
                lv.size.clone(),
            )
        });
        let form = self.walk_followed_form(callee, p, &index_tp, keep, w.ids);
        let stack = |v: u16| FollowIds::call(w.ids.create_stack, vec![Value::Var(v)]);
        args.push(stack(w.index));
        args.push(stack(next));
        let result = self.data.def(callee).returned.clone();
        let mut ops = Vec::new();
        let own = w.views.map(|lv| {
            let own = self.vars.add_unique("walk_own", &Type::Boolean, w.scope);
            self.vars.defined(own);
            ops.push(v_set(own, Value::Boolean(false)));
            args.push(stack(lv.keep));
            args.push(stack(own));
            w.kept.set(true);
            own
        });
        let call = Value::Call(form, args);
        let answer = if matches!(result.base(), Type::Void) {
            ops.push(call);
            None
        } else {
            let a = self.vars.add_unique("walk_answer", &result, w.scope);
            self.vars.defined(a);
            ops.push(v_set(a, call));
            Some(a)
        };
        if let (Some(lv), Some(own)) = (w.views, own) {
            let kept = self.aim_at_keep(lv);
            let reaim = self.reaim(&vector, lv, w);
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
        if let Some(a) = answer {
            ops.push(Value::Var(a));
        }
        *node.unspan_mut() = v_block(ops, result, "walk follow remove");
        true
    }
}

/// A walk-followed form's keep: the `&R?` parameter the caller's keep arrives in, the `&boolean`
/// own flag, the element's type number and size, and its type.
struct FormKeep {
    slot: u16,
    own: u16,
    kt: Value,
    size: Option<Value>,
    tp: Type,
}

/// The operators a walk-followed form's removal is written with.
#[derive(Clone, Copy)]
struct FormOps {
    ids: FollowIds,
    get_vn: u32,
    vref_n: u32,
    copy: u32,
    database: u32,
    held: u32,
}

impl FormOps {
    fn of(data: &Data, ids: FollowIds) -> Self {
        Self {
            ids,
            get_vn: data.def_nr("OpGetVectorNullable"),
            vref_n: data.def_nr("OpVectorRefNullable"),
            copy: data.def_nr("OpCopyRecord"),
            database: data.def_nr("OpDatabase"),
            held: data.def_nr("OpConvBoolFromRef"),
        }
    }
}

/// The form's body as its removal is rewritten: its variables, and what the removal follows.
struct FormSite<'a, 'w> {
    vars: &'a mut crate::variables::Function,
    lexer: &'a mut crate::lexer::Lexer,
    fops: FormOps,
    walked: &'a Walked<'w>,
    keep: Option<&'a FormKeep>,
    index_tp: &'a Type,
}

impl FormSite<'_, '_> {
    /// `node`, where it is the form's removal from the walked parameter, as the walk's own
    /// removal is followed: the own flag and the keep where the walk keeps its element, the
    /// removal, the fix-up of the index and the cursor where it removed, then its answer.
    fn rewrite(&mut self, node: &mut Value) -> bool {
        let ids = self.fops.ids;
        let Value::Call(d, args) = node.unspan() else {
            return false;
        };
        if *d != ids.remove || !names_walked(args.first(), self.walked.vectors) {
            return false;
        }
        let mut args = args.clone();
        let vector = args[0].clone();
        let scope = self.walked.scope;
        let mut ops = Vec::new();
        let at_k = if let Some(Value::Var(v)) = args.get(2).map(Value::unspan) {
            *v
        } else {
            let v = self.vars.add_unique("walk_move_at", self.index_tp, scope);
            self.vars.defined(v);
            ops.push(v_set(v, std::mem::replace(&mut args[2], Value::Var(v))));
            v
        };
        if let Some(keep) = self.keep {
            ops.push(self.own_and_keep(keep, at_k, &vector));
        }
        let removed = self.vars.add_unique("walk_removed", &Type::Boolean, scope);
        self.vars.defined(removed);
        ops.push(v_set(removed, FollowIds::call(ids.remove, args)));
        ops.push(v_if(
            Value::Var(removed),
            v_block(
                vec![removal_fixup(at_k, &vector, self.walked)],
                Type::Void,
                "walk follow",
            ),
            Value::Null,
        ));
        ops.push(Value::Var(removed));
        *node.unspan_mut() = v_block(ops, Type::Boolean, "walk follow remove");
        true
    }

    /// `own = (at_k, from the end where negative) == index; if own { <the element copied into
    /// the keep> }`.  The keep is the caller's, null at the call: a fresh record is installed in
    /// it as a whole write into an empty `&R?` place is (`param_install`).
    fn own_and_keep(&mut self, keep: &FormKeep, at_k: u16, vector: &Value) -> Value {
        let ids = self.fops.ids;
        let index = Value::Var(self.walked.index);
        let len = FollowIds::call(ids.len, vec![vector.clone()]);
        let pos = v_if(
            FollowIds::call(ids.lt, vec![Value::Var(at_k), Value::Int(0)]),
            FollowIds::call(ids.add, vec![Value::Var(at_k), len]),
            Value::Var(at_k),
        );
        let read = match &keep.size {
            Some(size) => Value::Call(
                self.fops.get_vn,
                vec![vector.clone(), size.clone(), index.clone()],
            ),
            None => Value::Call(self.fops.vref_n, vec![vector.clone(), index.clone()]),
        };
        let work = self.vars.work_refs_p2(&keep.tp, self.lexer);
        self.vars.set_skip_free(work);
        let fresh = v_block(
            vec![
                v_set(work, Value::Null),
                Value::Call(self.fops.database, vec![Value::Var(work), keep.kt.clone()]),
                Value::Var(work),
            ],
            keep.tp.clone(),
            Parser::PARAM_INSTALL,
        );
        let empty = FollowIds::call(
            ids.not,
            vec![Value::Call(self.fops.held, vec![Value::Var(keep.slot)])],
        );
        v_block(
            vec![
                v_set(keep.own, FollowIds::call(ids.eq, vec![pos, index])),
                v_if(
                    Value::Var(keep.own),
                    v_block(
                        vec![
                            v_if(empty, v_set(keep.slot, fresh), Value::Null),
                            Value::Call(
                                self.fops.copy,
                                vec![read, Value::Var(keep.slot), keep.kt.clone()],
                            ),
                        ],
                        Type::Void,
                        "walk follow",
                    ),
                    Value::Null,
                ),
            ],
            Type::Void,
            "walk follow",
        )
    }
}
