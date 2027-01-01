// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! Returning a vector: a view of an argument or a field copied into the return buffer, arm by arm, at
//! the tail and at a `return` in the middle of a body.

use super::control::value_call_arm_copy_off;
use super::match_arms::arm_frees_view_deps;
use super::{Parser, Type, Value, v_if};
use crate::data::Deps;
use crate::variables::VarName;

fn linked_list_copy_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_LINKED_LIST_COPY").is_some())
}

impl Parser {
    /// #437 + c5/#448 residual — the fresh-local vector deps of a tail expression
    /// that OWNS a fresh store: a named non-argument local vector (#437), OR a
    /// literal / comprehension whose block result owns a `__vdb` store (every dep
    /// a non-argument local — the c5 residual). `None` if it borrows an argument,
    /// already delivers into `__retbuf` (its dep is the hidden buffer arg), or
    /// isn't a fresh-owned vector. The precondition for renaming its store onto
    /// `__retbuf` so the fn delivers via NRVO instead of returning a bare store an
    /// NRVO caller's chain would orphan.
    pub(super) fn fresh_owned_vector_deps(&self, v: &Value) -> Option<Vec<u16>> {
        match v.unspan() {
            // #437 — a named non-argument local vector with a backing store.
            //
            // loft#938 — `ret_promo_base`, because the LOCAL's own type carries the `?` too.
            // `v = src(i); return v;` from a `-> vector<T>?` types `v` as
            // `Optional(Vector(…, [__ref_1]))`, which matched no arm here, so the tail
            // intercept in `block_result` never fired and `ref_return` was never reached at
            // ALL for that function — no `LOFT_TRACE_RETPROMO` line, the `returned` deps left
            // empty, and the callee handing back its own `__ref_1` store while the caller's
            // `__retbuf` stayed untouched and was freed empty.  Every neighbouring gate had
            // already been peeled (six of them); this one is on the RETURNED VALUE rather
            // than on the return TYPE, which is why it outlived the sweep that fixed them.
            // Identity while `LOFT_NULLABLE_RETBUF` is off.
            // `!d.is_empty()` reads @FR-O-Proxy as "has a backing store", and a
            // VIEW of another local reads non-empty too (`e = vv[0]; return e;` deps on
            // `vv`).  This arm answers with the local's DEPS, which for an owner is its
            // own mint — the store to rename — and for a view is somebody else's store:
            // `vv`, a `vector<vector<T>>` container, was renamed onto the `vector<T>`
            // -shaped `__retbuf` and the store it abandoned leaked one per call.  A view
            // owns nothing to rename (@FR-O-Move), so it is not this arm's answer; it is
            // `tail_ret_view_local`'s, which delivers it by COPY instead.
            Value::Var(o)
                if self.vars.exists(*o)
                    && !self.vars.is_argument(*o)
                    && !self.var_views_local(*o)
                    && matches!(self.vars.tp(*o).ret_promo_base(), Type::Vector(_, d) if !d.is_empty()) =>
            {
                let Type::Vector(_, d) = self.vars.tp(*o).ret_promo_base() else {
                    unreachable!()
                };
                Some(d.iter().copied().collect())
            }
            // c5 residual — a fresh literal / comprehension block that owns its
            // store. Every dep must be a non-argument local; this excludes a block
            // already delivering into `__retbuf` (whose dep is the hidden buffer
            // arg) and an arg / struct-field borrow (copied, not renamed).
            Value::Block(bl) => match bl.result.ret_promo_base() {
                Type::Vector(_, d)
                    if !d.is_empty()
                        && d.iter()
                            .all(|&x| self.vars.exists(x) && !self.vars.is_argument(x)) =>
                {
                    Some(d.iter().copied().collect())
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// loft#1101 — the VIEW counterpart of [`fresh_owned_vector_deps`](Self::fresh_owned_vector_deps)
    /// for an explicit `return <local>` tail: a named non-argument local that BORROWS
    /// another local's store (`vv = […]; e = vv[0]; return e;`).  Reads the same two
    /// facts the promotion ladder's rung does — the dep list, and the statement that
    /// defined the local — so the explicit and implicit spellings cannot disagree.
    ///
    /// It answers the LOCAL ITSELF rather than that local's deps, and the difference is
    /// the whole point.  An owner's deps ARE the store to rename onto `__retbuf`; a
    /// view's deps are the store somebody else owns, so handing them over renames a
    /// container onto an element-shaped buffer and orphans what it abandoned.  Naming
    /// the local instead puts the explicit-return spelling on exactly the candidate the
    /// IMPLICIT tail already uses (`ls = ["e"]`), where the promotion ladder's
    /// `var_views_local` rung declines the rename and `Bind` copies the view into the
    /// buffer — value semantics, @FR-O-Move.
    ///
    /// Answering `None` here instead is not the same thing and was measured: with no
    /// candidate the `return` is never stripped, the vector arm below never delivers it,
    /// and the signature stays a BARE vector — the pre-#437 shape whose NRVO caller
    /// chains into a buffer the callee never writes, so `--native` answered an empty
    /// vector while the interpreter looked clean.
    pub(super) fn tail_ret_view_local(&self, body: &[Value], v: &Value) -> Option<Vec<u16>> {
        match v.unspan() {
            Value::Var(o)
                if self.vars.exists(*o)
                    && !self.vars.is_argument(*o)
                    && (self.var_views_local(*o)
                        || self.var_defined_by_projection(body, *o)
                        || self.call_bound_view_of_argument(body, *o)
                        || self.views_an_argument_list(*o))
                    && matches!(self.vars.tp(*o).ret_promo_base(), Type::Vector(_, _)) =>
            {
                Some(vec![*o])
            }
            _ => None,
        }
    }

    /// `@FR-F-Ret`, loft#2692 — does local `o`'s dep list name a VISIBLE argument?  Such a
    /// local may be a view of the caller's store (`x = later(p)`, `later` publishing a borrow
    /// of its argument), so it is no fresh owner whose deps can be renamed onto the buffer:
    /// handed over as `["p"]`, the explicit `return x` was published as a borrow of `p` while
    /// the run that answered a fresh vector returned a store the frame then freed.  A hidden
    /// argument (the return buffer itself) is not a view of anything the caller passed.
    ///
    /// Only a local some assignment binds from a CALL: a projection or an alias of the argument
    /// itself (`e = v[i]`, `x = p`) is a definite view and keeps its borrow (`@FR-O-Move`); the
    /// call is what may answer a store of this frame's instead.
    fn call_bound_view_of_argument(&self, body: &[Value], o: u16) -> bool {
        fn any_call_def(node: &Value, v: u16) -> bool {
            match node.unspan() {
                Value::Set(w, rhs) if *w == v => matches!(rhs.unspan(), Value::Call(_, _)),
                Value::Insert(ops) => ops.iter().any(|x| any_call_def(x, v)),
                Value::Block(bl) => bl.operators.iter().any(|x| any_call_def(x, v)),
                Value::If(_, t, e) => any_call_def(t, v) || any_call_def(e, v),
                Value::Set(_, rhs) => any_call_def(rhs, v),
                _ => false,
            }
        }
        let attrs = self.data.def(self.context).attributes();
        matches!(self.vars.tp(o).ret_promo_base(), Type::Vector(_, d) if d.iter().any(|&a| {
            self.vars.is_argument(a) && attrs.get(a as usize).is_some_and(|at| !at.hidden)
        })) && body.iter().any(|s| any_call_def(s, o))
    }

    /// `@FR-F-Ret` — does the local `o` name a list that lies in what the caller passed (`w = p[0]!`,
    /// `w = if c { p[0]! } else { … }`)?  Answered, it is copied out, as the tail `w` is.
    /// `LOFT_NO_LIST_PART_ANSWER_COPY=1` hands up the caller's own list.
    fn views_an_argument_list(&self, o: u16) -> bool {
        let attrs = self.data.def(self.context).attributes();
        Self::lists_answered_whole(self.vars.tp(o))
            && self.vars.tp(o).depend().iter().any(|&a| {
                self.vars.is_argument(a) && attrs.get(a as usize).is_some_and(|at| !at.hidden)
            })
    }

    /// #448 — is the fn's `returned` type already classified to deliver into the
    /// hidden return-buffer attribute `buf_attr`? When so, EVERY return path must
    /// deliver into `__retbuf`, or the caller's buffer free orphans a path that
    /// builds its own store. The precondition for the copy-into-buffer rewrite of
    /// a fresh-local tail (so it does not re-derive / overwrite the classification).
    pub(super) fn returned_uses_buffer(&self, buf_attr: u16) -> bool {
        // loft#938 — a nullable collection return carries the same dep under its `?`, so
        // ask the base.  Identity while `LOFT_NULLABLE_RETBUF` is off.
        matches!(
            self.data.def(self.context).returned().ret_promo_base(),
            Type::Vector(_, d) if d.contains(&buf_attr)
        )
    }

    /// #448 — does any statement BEFORE the tail contain a `return` that already
    /// DELIVERS into the return buffer `buf` (its value's terminal is the `__retbuf`
    /// var — the lowered shape of an early `return <call>` that NRVO-adopted into
    /// the buffer)? This is the precise precondition for COPYING a fresh-local tail
    /// into `__retbuf`: the buffer is already TAKEN, so `tail_ret_local` cannot
    /// RENAME the tail onto it. When NO early return delivers the buffer (e.g. the
    /// stdlib `split_text`'s early `return [self]` literal, or a plain single-return
    /// fn), the tail must still be renamed — copying it instead orphans the original
    /// store (the 104-split-text regression). Stays within this fn's own control
    /// flow (does not descend into nested fn / closure bodies).
    pub(super) fn body_has_buffer_return(stmts: &[Value], buf: u16) -> bool {
        fn terminal_is_buf(v: &Value, buf: u16) -> bool {
            match v.unspan() {
                Value::Var(o) => *o == buf,
                Value::Block(bl) => bl.operators.last().is_some_and(|x| terminal_is_buf(x, buf)),
                Value::Insert(ops) => ops.last().is_some_and(|x| terminal_is_buf(x, buf)),
                _ => false,
            }
        }
        fn walk(v: &Value, buf: u16) -> bool {
            match v.unspan() {
                Value::Return(inner) => terminal_is_buf(inner, buf),
                Value::Drop(inner) => walk(inner, buf),
                Value::If(_, t, f) => walk(t, buf) || walk(f, buf),
                Value::Block(bl) => bl.operators.iter().any(|x| walk(x, buf)),
                Value::Insert(ops) => ops.iter().any(|x| walk(x, buf)),
                _ => false,
            }
        }
        stmts.iter().any(|s| walk(s, buf))
    }

    /// Rewrite a tail whose terminal is a bare local `v` — through spans and a `return` —
    /// into `if OpVectorIsNull(v) { null } else { v }`, the branch
    /// [`Self::materialize_vector_arms_into`] delivers one arm at a time.  `false` when the
    /// terminal is not a bare local, and the tail is left as it was.
    /// Every arm of a branch that ends in a nullable vector local other than the buffer `w`
    /// is split on that local's null test (`split_nullable_vector_tail`, per arm).  An arm
    /// already split is left as it is.
    fn split_nullable_vector_arms(
        &self,
        op: &mut Value,
        w: u16,
        is_null_nr: u32,
        sentinel_nr: u32,
    ) {
        match op {
            Value::Span(sp) => {
                self.split_nullable_vector_arms(&mut sp.1, w, is_null_nr, sentinel_nr)
            }
            Value::Return(inner) | Value::Drop(inner) => {
                self.split_nullable_vector_arms(inner, w, is_null_nr, sentinel_nr);
            }
            Value::If(cond, then_arm, else_arm) => {
                let split_already = matches!(cond.unspan(), Value::Call(d, _) if *d == is_null_nr)
                    && matches!(then_arm.unspan(), Value::Call(d, args) if *d == sentinel_nr && args.is_empty());
                if !split_already {
                    self.split_nullable_vector_arms(then_arm, w, is_null_nr, sentinel_nr);
                    self.split_nullable_vector_arms(else_arm, w, is_null_nr, sentinel_nr);
                }
            }
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last_mut() {
                    self.split_nullable_vector_arms(last, w, is_null_nr, sentinel_nr);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    self.split_nullable_vector_arms(last, w, is_null_nr, sentinel_nr);
                }
            }
            Value::Var(v)
                if *v != w
                    && matches!(self.vars.tp(*v), Type::Optional(_))
                    && matches!(self.vars.tp(*v).base(), Type::Vector(_, _)) =>
            {
                Self::split_nullable_vector_tail(op, is_null_nr, sentinel_nr);
            }
            _ => {}
        }
    }

    /// Is `tail`'s value never null: a block or a variable whose own type has no `?`?
    /// Anything else (a call, a branch) answers `false`, so the caller keeps its null path.
    /// The one variable an element-read tail (`vv[0]`, `vv[k]`) views, when the tail is such a
    /// read: `None` for anything else, a call or a local included, which have legs of their own.
    pub(super) fn vector_view_tail_root(&self, tail: &Value) -> Option<u16> {
        if crate::env_once!(std::env::var_os("LOFT_NO_VIEW_TAIL_BIND").is_some()) {
            return None;
        }
        let v = match tail {
            Value::Span(b) => return self.vector_view_tail_root(&b.1),
            Value::Return(inner) => return self.vector_view_tail_root(inner),
            Value::Call(d, _) if self.data.def(*d).name() == "OpGetField" => tail,
            _ => return None,
        };
        if let Some(held) = self.held_record_root(v) {
            return Some(held);
        }
        let roots = crate::use_analysis::view_root_slots(&self.data, v)?;
        match roots.as_slice() {
            [r] if *r < self.vars.count() => Some(*r),
            _ => None,
        }
    }

    /// The local that holds the record a member is read out of, for a member of a record no
    /// variable names (`boxed(i)!.w`, `boxed(i)!.s.v`: `Parser::hold_member_of_temp`), or a copy of
    /// its part (`boxed(i).s.v`), or the local an element is checked in (`many(i)[0]!.s.v`).
    pub(super) fn held_record_root(&self, read: &Value) -> Option<u16> {
        match read.unspan() {
            Value::Return(inner) => self.held_record_root(inner),
            Value::Call(d, args) if self.data.def(*d).name() == "OpGetField" => {
                self.held_record_root(args.first()?)
            }
            Value::Block(bl)
                if matches!(bl.name, "inline ref" | "inline ref copy")
                    || (bl.name == "ncr" && !bl.result.depend().is_empty()) =>
            {
                match bl.operators.last()?.unspan() {
                    Value::Var(w) => Some(*w),
                    _ => None,
                }
            }
            // `(boxed(i) ?? dense(5)).w`: the subject's local, or the default's work-ref beside it.
            Value::Block(bl) if bl.name == "ncc" => match bl.operators.last()?.unspan() {
                Value::If(_, subject, _) => match subject.unspan() {
                    Value::Var(w) => Some(*w),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        }
    }

    /// The value a tail answers, taken out of its `Return`/`Span` wrapping.
    pub(super) fn take_tail_value(tail: &mut Value) -> Value {
        match tail {
            Value::Span(b) => Self::take_tail_value(&mut b.1),
            Value::Return(inner) => Self::take_tail_value(inner),
            other => std::mem::replace(other, Value::Null),
        }
    }

    pub(super) fn tail_cannot_be_null(&self, tail: &Value) -> bool {
        match tail {
            Value::Span(b) => self.tail_cannot_be_null(&b.1),
            Value::Return(inner) => self.tail_cannot_be_null(inner),
            Value::Block(bl) => !matches!(bl.result, Type::Optional(_) | Type::Unknown(_)),
            Value::Var(v) => !matches!(self.vars.tp(*v), Type::Optional(_)),
            _ => false,
        }
    }

    /// The value that a tail of plain blocks, `{ { …; v } }`, answers, through spans and a
    /// `return`: the last statement of the innermost block whose own answer may be null.  Any
    /// other tail is itself.  `LOFT_NO_BLOCK_TAIL_DELIVERY=1` answers the tail as it stands.
    pub(super) fn nullable_block_tail(tail: &mut Value) -> &mut Value {
        let descends = match tail.unspan() {
            Value::Return(inner) => matches!(inner.unspan(), Value::Block(_)),
            Value::Block(bl) => {
                bl.name == "block"
                    && matches!(bl.result, Type::Optional(_))
                    && !bl.operators.is_empty()
            }
            _ => false,
        };
        if !descends || crate::env_once!(std::env::var_os("LOFT_NO_BLOCK_TAIL_DELIVERY").is_some())
        {
            return tail;
        }
        let last = match tail.unspan_mut() {
            Value::Return(inner) => inner.as_mut(),
            Value::Block(bl) => bl.operators.last_mut().expect("asked above"),
            other => return other,
        };
        // (A field of a record that dies with the block is held in a copy first.)
        if matches!(last, Value::Insert(ops) if !ops.is_empty())
            && let Value::Insert(ops) = last
        {
            return Self::nullable_block_tail(ops.last_mut().expect("asked above"));
        }
        Self::nullable_block_tail(last)
    }

    pub(super) fn split_nullable_vector_tail(
        tail: &mut Value,
        is_null_nr: u32,
        sentinel_nr: u32,
    ) -> bool {
        match tail {
            Value::Span(b) => Self::split_nullable_vector_tail(&mut b.1, is_null_nr, sentinel_nr),
            Value::Return(inner) => {
                Self::split_nullable_vector_tail(inner, is_null_nr, sentinel_nr)
            }
            Value::Var(v) => {
                let v = *v;
                *tail = Value::If(
                    Box::new(Value::Call(is_null_nr, vec![Value::Var(v)])),
                    Box::new(Value::Call(sentinel_nr, Vec::new())),
                    Box::new(Value::Var(v)),
                );
                true
            }
            _ => false,
        }
    }

    /// @PLN85 cluster II — PER-ARM, native-safe vector NRVO delivery. Descends a
    /// `match`/`if` to each arm's terminal local-vector `Var` and rewrites it to
    /// `Insert([OpClearVector(w), OpAppendVector(w, <local>, rec_tp),
    /// OpFreeRef(<local's __vdb dep>)…, w])`: the arm's element copy is delivered
    /// into the caller's return buffer `w`, the now-dead local backing store is
    /// freed, and the arm yields `w`. So the `If` yields `w` (a hidden param) from
    /// every arm — a return-`if` the native generator already handles — and the
    /// append source is a bare `Var` (not an `if`, which native can't scope in
    /// expression position). This delivers into the eager `__retbuf` work-ref store
    /// (fixing the interp orphan leak) while staying native-compilable. `null` arms
    /// (an exhaustive match's unreachable fall-through) are left untouched.
    pub(super) fn materialize_vector_arms_into(
        &mut self,
        elm: &Type,
        op: &mut Value,
        w: u16,
    ) -> bool {
        // `@FR-N-Shape` — an arm answering a NULLABLE vector local into a `vector<T>?` result
        // answers null where the local holds null, as a bare nullable tail does
        // (`split_nullable_vector_tail`).  Copied into the buffer, its absence became an EMPTY
        // vector: `if c { r } else { m = f(); return m }` answered `[]` for a null `m`, in
        // silence on both backends.
        if matches!(self.data.def(self.context).returned(), Type::Optional(_)) {
            let is_null = self.data.def_nr("OpVectorIsNull");
            let sentinel = self.data.def_nr("OpNullRefSentinel");
            self.split_nullable_vector_arms(op, w, is_null, sentinel);
        }
        let mut consumed = Vec::new();
        self.materialize_vector_arms_collect(elm, op, w, &mut consumed)
    }

    /// Copy `view`, a vector another place holds, into the return buffer `w`.  A result declared
    /// `vector<T>?` answers `null` where the view is absent (`@FR-L-Null`): `OpReplaceVector`
    /// carries the absence over, which a clear and an append turned into an empty vector.
    pub(super) fn copy_view_into(&mut self, w: u16, view: Value, elm: &Type) -> Vec<Value> {
        let rec_tp = self.append_elem_tp(elm);
        let args = [Value::Var(w), view, Value::Int(rec_tp)];
        if matches!(self.data.def(self.context).returned(), Type::Optional(_)) {
            return vec![self.cl("OpReplaceVector", &args)];
        }
        vec![
            self.cl("OpClearVector", &[Value::Var(w)]),
            self.cl("OpAppendVector", &args),
        ]
    }

    /// Insert `OpFreeRef(local)` into an arm that did NOT consume `local` — the
    /// cross-arm half of the owned-fresh consume below: the preamble owned-init
    /// allocates the local's store on EVERY path, so the path that never appends
    /// from it must still free it (an already-freed/null ref free is a no-op).
    fn push_arm_free(&mut self, arm: &mut Value, local: u16) {
        let free = self.cl("OpFreeRef", &[Value::Var(local)]);
        match arm {
            Value::Span(b) => self.push_arm_free(&mut b.1, local),
            Value::Insert(ops) if !ops.is_empty() => {
                ops.insert(ops.len() - 1, free);
            }
            Value::Block(bl) if !bl.operators.is_empty() => {
                let n = bl.operators.len() - 1;
                bl.operators.insert(n, free);
            }
            other => {
                let value = std::mem::replace(other, Value::Null);
                *other = Value::Insert(vec![free, value]);
            }
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one walk over the shapes a vector arm takes, all delivering into the same buffer"
    )]
    fn materialize_vector_arms_collect(
        &mut self,
        elm: &Type,
        op: &mut Value,
        w: u16,
        consumed: &mut Vec<u16>,
    ) -> bool {
        match op {
            Value::Span(b) => self.materialize_vector_arms_collect(elm, &mut b.1, w, consumed),
            Value::Return(inner) | Value::Drop(inner) => {
                self.materialize_vector_arms_collect(elm, inner, w, consumed)
            }
            // `@FR-O-Opaque` — an arm that calls through a function value answers the store
            // that call made, never `w`: the call cannot be handed `w`, so it runs into a
            // `__fwd` local and `w` is filled from it, as the tail's forward copy does
            // (`emit_forward_copy_409`).  Left as it stood, the arm handed back a store its
            // caller reads as its own buffer, and only the run-time hand-up freed it.
            // `LOFT_NO_VALUE_CALL_ARM_COPY=1` leaves the arm.  A generic's call is one too: no
            // buffer names its list (loft#3554).
            _ if (self.tail_calls_through_a_value(op) && !value_call_arm_copy_off())
                || matches!(op, Value::Call(d, _) if self.data.answers_unnamed_list(*d)) =>
            {
                let fwd =
                    self.create_unique("__fwd", &Type::Vector(Box::new(elm.clone()), Deps::none()));
                self.vars.defined(fwd);
                let call = std::mem::replace(op, Value::Null);
                let mut ops = vec![crate::data::v_set(fwd, call)];
                ops.extend(self.fill_buffer_from(w, fwd, elm));
                ops.push(Value::Var(w));
                *op = crate::data::v_block(
                    ops,
                    Type::Vector(Box::new(elm.clone()), Deps::frame1(w)),
                    "fwd_copy_arm",
                );
                true
            }
            Value::If(_, t, f) => {
                let mut ct = Vec::new();
                let mut cf = Vec::new();
                let a = self.materialize_vector_arms_collect(elm, t, w, &mut ct);
                let b2 = self.materialize_vector_arms_collect(elm, f, w, &mut cf);
                // An owned-fresh local consumed in ONE arm was preamble-allocated on
                // BOTH paths — free it on the sibling path too, else that path leaks
                // the untouched store (the `?? [literal]` then-path).
                for &l in &ct {
                    if !cf.contains(&l) {
                        self.push_arm_free(f, l);
                    }
                }
                for &l in &cf {
                    if !ct.contains(&l) {
                        self.push_arm_free(t, l);
                    }
                }
                consumed.append(&mut ct);
                consumed.append(&mut cf);
                a || b2
            }
            // A template's field read, whose offset its instances fill in, is a projection too.
            Value::Block(bl) if bl.name == crate::data::TV_FIELD => {
                let read = std::mem::replace(op, Value::Null);
                let mut seq = self.copy_view_into(w, read, elm);
                seq.push(Value::Var(w));
                *op = Value::Insert(seq);
                true
            }
            // loft#1491 — an arm that BINDS the buffer from a call before yielding it
            // (`{ buf = head(n); buf }`) has rebound `w` to the call's OWN `__ref_N`, so
            // the `Var(w)` tail below is no longer the buffer it names: the callee filled
            // one store, the caller handed in another, and the one the caller never
            // adopts is orphaned — one leaked store per call, on both backends.  The same
            // arm written as a bare `{ head(n) }` is clean, which is what says the value
            // is right and only the DELIVERY is wrong.
            //
            // `nrvo_collapse_tail_set` is the fix and already exists: it redirects a
            // `Set(cv, Call(…))` whose callee takes a hidden return buffer to deliver
            // into `cv` itself.  It was reached only at the FUNCTION tail, and this is the
            // same shape one block down.  Asking it here needs no new rule — its own
            // step (1) declines every block whose tail is not `Var(w)`, so passing `[w]`
            // gates it to exactly the arm this is for.
            Value::Block(bl) => {
                let mut ops = std::mem::take(&mut bl.operators);
                self.nrvo_collapse_tail_set(&mut ops, &[w]);
                bl.operators = ops;
                // @FR-O-Proxy asks oracle — which record names the backing, the accumulator or its
                // block; the free below asks @FR-O-Override of the backing itself.
                let bare = bl.operators.last().is_some_and(|last| {
                    matches!(last.unspan(), Value::Var(v)
                        if *v != w && self.vars.tp(*v).depend().is_empty())
                });
                let released = consumed.len();
                let delivered = bl.operators.last_mut().is_some_and(|last| {
                    self.materialize_vector_arms_collect(elm, last, w, consumed)
                });
                // `@FR-H-DropOnce` — a literal's accumulator that lost its deps to another bind
                // names no backing for the arm to free; the block that built it still does.  Left
                // to the scope's end, the backing's hooks ran over the elements just handed on.
                // A local released above owned its list itself (a generic's answer,
                // `join-arm-owner`): its block carries the type of the whole branch, and the
                // backing that names is another arm's, which this path never wrote
                // (`@FR-H-Free`).
                if delivered
                    && bare
                    && consumed.len() == released
                    && crate::keys::built_return_first()
                    && let Some(Value::Insert(seq)) = bl.operators.last_mut().map(Value::unspan_mut)
                {
                    let at = seq.len() - 1;
                    for d in bl.result.depend() {
                        // @FR-O-Proxy asks free — with @FR-O-Override's veto, as the arm below.
                        if self.vars.label(d).starts_with("__vdb_")
                            && !self.vars.is_argument(d)
                            && self.vars.proxy_says_owned(d)
                        {
                            seq.insert(at, self.cl("OpFreeRef", &[Value::Var(d)]));
                        }
                    }
                }
                delivered
            }
            Value::Insert(ops) => {
                let mut taken = std::mem::take(ops);
                self.nrvo_collapse_tail_set(&mut taken, &[w]);
                *ops = taken;
                ops.last_mut().is_some_and(|last| {
                    self.materialize_vector_arms_collect(elm, last, w, consumed)
                })
            }
            // A local whose value is a VIEW OF `w` — `_vec_N: vector<T>["__vdb_1"]` where
            // `__vdb_1` IS the buffer — already holds its answer in the buffer, so it is
            // `w` one indirection down and the `*v != w` guard above does not see it.
            // Delivering it emits `OpClearVector(w); OpAppendVector(w, v)`, which empties
            // the buffer before appending it to itself (the arm answered `[]`), and the
            // dep-free leg below then frees `w` — the CALLER's store.  Leave it alone.
            // `.base()`, so a NULLABLE vector local is the same arm: `return b ?? [4]` yields
            // `b: vector<T>?` on the present path, and read as `Type::Optional` it fell past
            // this leg and was handed back AS IS — a vector living in the frame's own store,
            // which the caller never adopts and nothing frees (one leaked store per call, on
            // the interpreter alone).  The value is right either
            // way; only the DELIVERY was missing (loft#1618).
            // loft#1936 — an arm answering a top-level vector CONSTANT answers a view of the
            // write-locked constant store, which is not the buffer: it is delivered as a copy,
            // as an arm answering a local is.  Left as it was, the arm handed the constant
            // itself back, and a caller filling a FIELD through the buffer read the field
            // empty on `--native` (`S { t: vif(1) }.t` gave `[]`).  Nothing is freed: the
            // constant store is no frame's.
            Value::Call(..) if self.is_const_view(op) => {
                let view = std::mem::replace(op, Value::Null);
                let rec_tp = self.append_elem_tp(elm);
                let clear = self.cl("OpClearVector", &[Value::Var(w)]);
                let append = self.cl("OpAppendVector", &[Value::Var(w), view, Value::Int(rec_tp)]);
                *op = Value::Insert(vec![clear, append, Value::Var(w)]);
                true
            }
            Value::Var(v)
                if *v != w
                    && !self.vars.tp(*v).depend().contains(&w)
                    && (matches!(self.vars.tp(*v).base(), Type::Vector(_, _))
                        || self.names_a_linked_list(*v)) =>
            {
                let local = *v;
                let deps = self.vars.tp(local).depend();
                let rec_tp = self.append_elem_tp(elm);
                let clear = self.cl("OpClearVector", &[Value::Var(w)]);
                let append = self.cl(
                    "OpAppendVector",
                    &[Value::Var(w), Value::Var(local), Value::Int(rec_tp)],
                );
                let mut seq = vec![clear, append];
                // Free the now-dead local backing store(s) the arm built (the
                // append copied their elements into `w`); without this the
                // interpreter orphans them. Idempotent with any scope-exit free.
                // EXCEPT a `skip_free` arm — a BORROWED VIEW (a match-field binding
                // `_mv_items_1 = OpGetField(e,…)`) that does NOT own its backing store
                // (it aliases the subject `e`); freeing its deps would over-free `e`
                // (@PLN85 match_return). The append already copied its elements into `w`.
                if !self.vars.is_skip_free(local) {
                    // @FR-O-Proxy asks free — the arm's own backing store is released here,
                    // and the proxy is asked WITH its @FR-O-Override veto as one question
                    // ([`Function::proxy_says_owned`]) rather than leaning on the enclosing
                    // test.  The enclosing test stays because the `else` arm below frees the
                    // deps and needs the same veto; what changes is that this free states its
                    // own obligation instead of inheriting one from a block boundary.
                    if self.vars.proxy_says_owned(local)
                        && self.vars.is_work_ref(local)
                        && !self.vars.is_argument(local)
                    {
                        // OWNED-FRESH local (dep-cleared — e.g. the `?? [literal]`
                        // default work-vector): it OWNS its store, and its only use
                        // is INSIDE this arm, which runs AFTER the pre-return frees
                        // scopes emits.  Consume it HERE (the append copied it into
                        // `w`); the matching pre-return free is DROPPED by
                        // `insert_free`'s reads-filter (scopes.rs) — NOT via
                        // skip_free, which would also suppress the work-ref
                        // preamble owned-alloc (`gen_set_first_vector_null` reads
                        // skip_free as "borrows, no store") and crash the arm's
                        // PreAlloc on a null store.  The early free was a genuine
                        // use-after-free: interp read the freed store silently
                        // (LOFT_POISON SIGSEGVs), native crashed on the 65535
                        // sentinel.  Any residual scope-exit free stays idempotent
                        // (a second free of the sentinelled ref is a no-op).
                        seq.push(self.cl("OpFreeRef", &[Value::Var(local)]));
                        self.vars.set_arm_consumed(local);
                        consumed.push(local);
                    } else {
                        for d in deps {
                            // Only a dep that OWNS its store (`@FR-O-Proxy`): a dep that is
                            // itself a view (`e = vv[0]` over `vv`, a view of `__vdb_1`) is
                            // released by its owner, and freed here it released the owner's
                            // store a second time (`@FR-H-FreeTwice`).
                            // `LOFT_ARM_FREES_VIEW_DEPS=1` frees every dep.
                            // @FR-O-Proxy asks free — `proxy_says_owned` carries @FR-O-Override's veto.
                            // A PARAMETER is the caller's store, whatever its proxy says: an
                            // arm answering a binding of the subject (`match v { [h, ..t] => t,
                            // whole => whole }`) copied it into `w` and freed the caller's
                            // vector — a double free on both backends.
                            // `LOFT_ARM_FREES_PARAM_DEPS=1` frees it again.
                            if self.vars.is_argument(d) && !crate::keys::arm_frees_param_deps() {
                                continue;
                            }
                            if self.vars.proxy_says_owned(d) || arm_frees_view_deps() {
                                seq.push(self.cl("OpFreeRef", &[Value::Var(d)]));
                            }
                        }
                    }
                }
                seq.push(Value::Var(w));
                *op = Value::Insert(seq);
                true
            }
            // A PROJECTION arm — `q.items`, `v[i]`, a keyed lookup — yields a view of a
            // store this frame does not own, and @FR-F-Ret says a returned whole heap value
            // is owned, never a view.  The buffered non-null return copies such a tail
            // (`Delivery::CopyBorrow`), but a nullable return always branches on its null
            // arm, and the projecting arm reached this walk as a call carrying no hidden
            // buffer, which the arm below has nothing to substitute — so the view escaped
            // and the caller's bind aliased the callee's argument field.  Copy
            // the projection's elements into `w`; the source is the argument's store, so
            // nothing is freed here.
            //
            // Both spellings of a projection: the call (`OpGetField` / `OpGetVector` /
            // `OpVectorRef` / `OpGetRecord`) and a tuple element (`TupleGet`), which carries
            // its base as a variable number and is a view of that tuple's store the same way.
            Value::TupleGet(_, _) => {
                let proj = std::mem::replace(op, Value::Null);
                let mut seq = self.copy_view_into(w, proj, elm);
                seq.push(Value::Var(w));
                *op = Value::Insert(seq);
                true
            }
            // A CAPTURE read (`OpGetDbRef(__closure, off)`) is a projection out of the
            // closure record exactly as `OpGetField` is one out of a struct, and `(O-Buffer)`
            // asks every arm of a vector return to be delivered into the caller's buffer.
            // The closure rules called a capture "a separate route" and it was left
            // with NO leg at all, so a branch with a captured default answered its own
            // closure's store on that arm while the sibling arm answered the buffer — one
            // return, two provenances, which no caller can tell apart.  Measured:
            // `g = fn(q: vector<integer>?) -> vector<integer> { q ?? cap }` called in a loop
            // left `len(cap) == 0` and every later read null, on both backends.  The copy is
            // what the sibling arm already pays; the closure keeps its own store, so nothing
            // is freed here — the same terms as the projection leg below.
            // An item a cursor keeps (`peek(c)`) is the cursor's in the same way.
            Value::Call(d, _)
                if matches!(self.data.def(*d).name(), "OpGetDbRef" | "OpCursorPeek") =>
            {
                let proj = std::mem::replace(op, Value::Null);
                let mut seq = self.copy_view_into(w, proj, elm);
                seq.push(Value::Var(w));
                *op = Value::Insert(seq);
                true
            }
            Value::Call(d, _) if crate::use_analysis::is_projection_op(&self.data, *d) => {
                let proj = std::mem::replace(op, Value::Null);
                let mut seq = self.copy_view_into(w, proj, elm);
                seq.push(Value::Var(w));
                *op = Value::Insert(seq);
                true
            }
            Value::Call(_, _) => {
                // #437/@PLN85 cluster V cluster I-b (O-Move): a Call-terminal arm
                // (`head(0,value)`) writes its OWN hidden `__ref_N` buffer, which
                // this materialiser left untouched (only `Var` terminals above were
                // rewritten).  The epilogue then freed that `__ref_N` while it was
                // the arm's returned value — a dangling ref / silent clobber.
                // Substitute the arm's hidden buffer ref onto the shared return
                // buffer `w` and unregister it (no null-init, no scope-exit free),
                // exactly as `ref_return` does for a bare-call return — so EVERY
                // arm of a materialised single-tail vector match delivers into the
                // one buffer.  `buf == w` (an arm already writing the buffer) is a
                // no-op via the guard, so this is idempotent.
                let mut changed = false;
                for buf in Self::collect_hidden_ref_args(op, &self.data) {
                    if buf != w {
                        Self::substitute_work_ref(op, buf, w);
                        self.vars.unregister_work_ref(buf);
                        changed = true;
                    }
                }
                changed
            }
            _ => false,
        }
    }

    /// #415 — does the block's tail expression read a STRUCT vector field
    /// (`b.v` where the base is a `Reference`), as opposed to a whole var, a
    /// call, or a vector INDEX read (`vv[i]`, base is a `Vector`)? Gates the
    /// implicit-tail copy below: only a struct-field borrow of an argument needs
    /// copying into the return buffer.
    ///
    /// A vector INDEX / nested-element read (`OpGetField(OpGetVector …)`) is
    /// DELIBERATELY excluded.  #426 (A.1) probed generalizing this funnel to the
    /// index-read tail (`fn idx0(w) -> vector { w[0] }`): forcing it through this
    /// `__retbuf` copy path collides the forward temp's inner-element view
    /// store-nr with a freed sibling store once the caller frame has released a
    /// vector store (the `borrow_tail_copy_104` return-buffer model is proven only
    /// for whole-arg / struct-field tails).  The index-read RETURN (#426B) stays
    /// ALIASED until that store-reuse / return-buffer substrate is fixed (routed
    /// forward, the a7 class).
    pub(super) fn tail_is_struct_field_read(&self, l: &[Value]) -> bool {
        let mut v = match l.last() {
            Some(v) => v,
            None => return false,
        };
        loop {
            match v.unspan() {
                Value::Return(inner) | Value::Drop(inner) => v = inner,
                Value::Block(bl) => match bl.operators.last() {
                    Some(x) => v = x,
                    None => return false,
                },
                Value::Call(d, args) => {
                    if *d != self.data.def_nr("OpGetField") {
                        return false;
                    }
                    return match args.first().map(Value::unspan) {
                        // A NULLABLE record parameter (`s: S?`) too: its field is a view of the
                        // caller's record as much as a dense one's is, and the copy below tests
                        // absence where the answer is nullable (loft#2585).
                        Some(Value::Var(bv)) => {
                            let tp = self.vars.tp(*bv).peel_optional().0;
                            matches!(tp, Type::Reference(_, _))
                                || !linked_list_copy_off()
                                    && matches!(tp, Type::RefVar(to)
                                        if matches!(to.base(), Type::Reference(_, _)))
                        }
                        // loft#2585 — an ELEMENT of an argument (`{ h[0] }`, read as
                        // `OpGetField(OpGetVector(h, …), 0, <vector>)`), or a field further
                        // down one (`{ o.inner.items }`): `(F-Ret)` makes the
                        // answer the caller's own, and the caller adopts the one-buffer result
                        // it is published as, so a write through it wrote the argument.  The
                        // store-reuse hazard #426 met on this path was the premature free
                        // `reclaim_safe` fixed; the copy is the field tail's.
                        // A NULLABLE answer (`-> vector<T>? { v[i] }`) is copied only where the
                        // element is present (`copy_borrow_tail_into_retbuf`'s guarded form):
                        // `(L-Null)` keeps a copy of an absent value absent.
                        Some(base) => self.projection_rooted_at_argument(base),
                        None => false,
                    };
                }
                _ => return false,
            }
        }
    }

    /// Is `v` a projection chain — any read of a place inside another
    /// (`use_analysis::names_a_place`), at any depth — whose root is an argument of this
    /// function?  A discharge on the way (`o?.items`, `o!.items`, `(o ?? d).items`) reads from
    /// whichever arm it takes, so one arm rooted there is enough: the other is a record this
    /// frame builds and frees.
    fn projection_rooted_at_argument(&self, v: &Value) -> bool {
        self.an_arm_answers(v, &[], &|e| match e.unspan() {
            Value::Var(bv) => self.vars.is_argument(*bv),
            Value::Call(d, args) => {
                crate::use_analysis::names_a_place(&self.data, *d)
                    && args
                        .first()
                        .is_some_and(|a| self.projection_rooted_at_argument(a))
            }
            _ => false,
        })
    }

    /// Row-104 funnel: does the body tail return a WHOLE vector PARAMETER
    /// directly (`fn idv(v) -> vector { v }` — the implicit-tail sibling of an
    /// explicit `return v`)?  Such a tail borrows the caller's store, so
    /// returning the param as-is ALIASES the argument.  Returns the param var
    /// so the caller can copy it into `__retbuf` — the same value-semantics
    /// COPY the explicit `return v` path (`parse_return`) and the struct-field
    /// tail (`tail_is_struct_field_read`, #415) both perform.  Narrowed to a
    /// bare `Var` that is a vector argument, `vector<T>?` as well as `vector<T>` (the copy keeps
    /// an absent one absent): index / call / field tails keep their existing handling, which
    /// already gives them value semantics (A.2).
    pub(super) fn tail_whole_arg_vector(&self, l: &[Value]) -> Option<u16> {
        let mut v = l.last()?;
        loop {
            match v.unspan() {
                Value::Return(inner) | Value::Drop(inner) => v = inner,
                Value::Block(bl) => v = bl.operators.last()?,
                Value::Insert(ops) => v = ops.last()?,
                Value::Var(bv) => {
                    return (self.vars.is_argument(*bv)
                        && (matches!(self.vars.tp(*bv).base(), Type::Vector(_, _))
                            || self.names_a_linked_list(*bv)))
                    .then_some(*bv);
                }
                _ => return None,
            }
        }
    }

    /// `@FR-F-Ret` — is `v` a `&` parameter that stands for a list?  Answered by value, the list is
    /// the caller's as much as a by-value parameter's is, and the function answers a copy of it.
    /// `LOFT_NO_LINKED_LIST_COPY=1` answers the caller's list.
    pub(super) fn names_a_linked_list(&self, v: u16) -> bool {
        !linked_list_copy_off()
            && self.vars.is_argument(v)
            && !self.is_hidden_param(v)
            && matches!(self.vars.tp(v).base(), Type::RefVar(to)
                if matches!(to.base(), Type::Vector(_, _)))
    }

    /// Does `v` read a list through a `&` parameter: the parameter itself, or a member of it?
    pub(super) fn reads_a_linked_list(&self, v: &Value) -> bool {
        let linked = |r: u16| {
            self.vars.is_argument(r)
                && !self.is_hidden_param(r)
                && matches!(self.vars.tp(r).base(), Type::RefVar(_))
        };
        match v.unspan() {
            Value::Var(p) => self.names_a_linked_list(*p),
            Value::Call(d, _) if crate::use_analysis::is_projection_op(&self.data, *d) => {
                !linked_list_copy_off()
                    && crate::use_analysis::view_root_slots(&self.data, v)
                        .is_some_and(|roots| !roots.is_empty() && roots.iter().all(|r| linked(*r)))
            }
            _ => false,
        }
    }

    /// Is `v` a by-value parameter the source names, or a member read out of one?
    pub(super) fn views_a_parameter(&self, v: &Value) -> bool {
        let named = |r: u16| self.vars.is_argument(r) && !self.is_hidden_param(r);
        match v.unspan() {
            Value::Var(p) => named(*p),
            Value::Call(d, _) if crate::use_analysis::is_projection_op(&self.data, *d) => {
                crate::use_analysis::view_root_slots(&self.data, v)
                    .is_some_and(|roots| !roots.is_empty() && roots.iter().all(|r| named(*r)))
            }
            _ => false,
        }
    }

    /// @PLN85 over-free class — does the body tail return a vector LOCAL that
    /// BORROWS a visible argument (its type deps name an arg)?  The canonical
    /// case is a match-arm field binding returned directly
    /// (`Filled { items } => items`, where `items` is a borrowed view of the
    /// subject's `items` field, deps `["c"]`).  Such a tail is neither an
    /// `OpGetField` struct-field read (`tail_is_struct_field_read`) nor a whole
    /// vector ARG (`tail_whole_arg_vector`), so without this it falls through to
    /// the `Rename` path — which promotes the borrowed binding onto the CALLER's
    /// return buffer, aliasing the buffer to the arg's store; the caller's later
    /// buffer free then corrupts the arg (P14 enum-field-vector crash).  Routing
    /// it through `CopyBorrow` copies the view into `__retbuf` (value semantics).
    pub(super) fn tail_borrows_arg(&self, l: &[Value]) -> bool {
        let mut v = match l.last() {
            Some(v) => v,
            None => return false,
        };
        loop {
            match v.unspan() {
                Value::Return(inner) | Value::Drop(inner) => v = inner,
                Value::Block(bl) => match bl.operators.last() {
                    Some(x) => v = x,
                    None => return false,
                },
                Value::Insert(ops) => match ops.last() {
                    Some(x) => v = x,
                    None => return false,
                },
                Value::Var(bv) => {
                    return matches!(self.vars.tp(*bv).base(), Type::Vector(_, _))
                        && self
                            .vars
                            .tp(*bv)
                            .depend()
                            .iter()
                            .any(|&d| self.vars.is_argument(d));
                }
                _ => return false,
            }
        }
    }

    /// Row-104 funnel: copy a BORROWED implicit-tail vector return into the
    /// function's one `__retbuf` buffer and finalize the return-type dep to
    /// `{buf_attr}`, so the caller adopts an independent copy (value
    /// semantics).  The single home for the "the tail borrows a visible arg →
    /// COPY" decision in `block_result`; the struct-field tail (#415) and the
    /// whole-arg param tail (a2) both route here instead of re-deriving the
    /// copy shape inline.  Mirrors the explicit `return <borrow>` copy in
    /// `parse_return` (~4651): capture the tail value into `__fwd`, then
    /// `OpClearVector(buf); OpAppendVector(buf, __fwd); buf`.  Returns true on
    /// success; false (var allocation failed / no tail) tells the caller to
    /// fall back to the `ref_return` path.
    pub(super) fn copy_borrow_tail_into_retbuf(
        &mut self,
        elm: &Type,
        l: &mut [Value],
        buf_attr: u16,
        buf_var: u16,
    ) -> bool {
        let elm_ty = elm.clone();
        let Some(last) = l.last_mut() else {
            return false;
        };
        // Append the borrowed tail value DIRECTLY into the buffer — no `__fwd`
        // local.  This function is only the BORROWED-arg case (the tail views a
        // visible param: a whole-arg vector, a struct-field of an arg), so `orig`
        // never owns its store and never aliases the hidden buffer.  A captured
        // `__fwd` local carried empty deps, so its scope-exit `OpFreeRef` freed
        // the borrowed source — i.e. the caller's vector (P462 over-free, recycled
        // under allocation pressure -> corruption).  Inlining matches the proven
        // explicit `return <borrow>` path in `parse_return`, which appends inline
        // and frees nothing.
        let orig = std::mem::replace(last, Value::Null);
        // loft#2585 — a NULLABLE answer (`-> vector<T>? { v[i] }`, `{ s.v }` of an `s: S?`) hands
        // its absence over in the buffer (`@FR-L-Null`): the absent element itself still names the
        // store it lies in, which a caller that owns the answer would release.
        // `LOFT_NO_ABSENT_VIEW_COPY=1` answers that element.
        let absent = (matches!(self.data.def(self.context).returned(), Type::Optional(_))
            && crate::env_once!(std::env::var_os("LOFT_NO_ABSENT_VIEW_COPY").is_some()))
        .then(|| orig.clone());
        let mut ops = self.copy_view_into(buf_var, orig, &elm_ty);
        ops.push(Value::Var(buf_var));
        let buf_tp = Type::Vector(Box::new(elm_ty.clone()), Deps::frame1(buf_var));
        *last = crate::data::v_block(ops, buf_tp, "borrow_tail_copy_104");
        if let Some(view) = absent {
            let is_null = self.cl("OpVectorIsNull", std::slice::from_ref(&view));
            let copied = std::mem::replace(last, Value::Null);
            *last = crate::data::v_if(is_null, view, copied);
        }
        // Every return delivers once the function is buffer-bound — the sibling of the
        // forwarder leg's delivery (loft#2443).
        let tail = l.len() - 1;
        self.deliver_mid_vector_returns(&elm_ty, &mut l[..tail], buf_var);
        self.set_delivered_vector_return(elm_ty, buf_attr);
        true
    }

    /// Record that this function's vector result is delivered through `buf_attr`, keeping
    /// the DECLARED `?`.
    ///
    /// The deps belong to the storage and the `?` to the value, so re-typing one must not
    /// drop the other (`ref_return` says the same).  Two delivery legs re-set the returned
    /// type as a bare vector, and a lambda declared `-> vector<T>?` whose tail was such a
    /// delivery then published `fn(Bag) -> vector<integer>` on the pass that delivered and
    /// `-> vector<integer>?` on the pass that did not — refused as a type change of the
    /// variable holding it, while the named twin compiled (loft#1347).
    pub(super) fn set_delivered_vector_return(&mut self, elm_ty: Type, buf_attr: u16) {
        let delivered = Type::Vector(Box::new(elm_ty), Deps::attrs(vec![buf_attr]));
        let declared = self.data.def(self.context).returned();
        self.data.definitions[self.context as usize].returned = if declared.ret_promo_peels() {
            Type::optional(delivered)
        } else {
            delivered
        };
    }

    pub(super) fn chain_site_set_shape(
        ret: &Type,
        tail: &mut Value,
        w: u16,
        data: &crate::data::Data,
    ) {
        match tail {
            Value::Span(b) => Self::chain_site_set_shape(ret, &mut b.1, w, data),
            Value::Return(inner) => Self::chain_site_set_shape(ret, inner, w, data),
            // Argument lifting wraps the site call in `Insert([lifts…,
            // call])`; descend to the call so its value still surfaces.
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    Self::chain_site_set_shape(ret, last, w, data);
                }
            }
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last_mut() {
                    Self::chain_site_set_shape(ret, last, w, data);
                }
            }
            // The chain `{ w = call(…, w); w }` reads the call as a DELIVERY into
            // `w`, and the `Set` is then the same-store no-op it is for one.  A callee whose
            // return BORROWS a visible parameter (`fn id(p: S) -> S { p }`, published as
            // `S["p"]`) delivers nothing on that path: the value that comes back is the
            // ARGUMENT's store, so the no-op `Set` aliases `w` to it and the site's own free of
            // the lifted argument that follows the chain releases what `w` now names (`@FR-F-Ret`:
            // the returned whole value is owned by the caller, never a view).  Left as the bare
            // call, the site takes the shape every other call result no binding holds takes
            // (`scopes/free_vars.rs`, the `__ret_tail_N` wrap): a first bind from the call,
            // which copies a borrowed result and adopts a fresh one by the callee's own
            // ownership facts, exactly as the body-tail spelling of the same call already does.
            Value::Call(d, _) if data.def(*d).returns_borrowed_view() => {}
            Value::Call(_, _) => {
                let block_tp = match ret {
                    Type::Reference(td, _) => Type::Reference(*td, Deps::frame1(w)),
                    Type::Vector(it, _) => Type::Vector(it.clone(), Deps::frame1(w)),
                    other => other.clone(),
                };
                let call = std::mem::replace(tail, Value::Null);
                *tail = crate::data::v_block(
                    vec![crate::data::v_set(w, call), Value::Var(w)],
                    block_tp,
                    "one_buffer_chain",
                );
            }
            _ => {}
        }
    }

    /// Does a branch of `tail` end in the buffer `w` itself?
    fn some_end_answers(tail: &Value, w: u16) -> bool {
        match tail.unspan() {
            Value::Var(v) => *v == w,
            Value::Return(inner) => Self::some_end_answers(inner, w),
            Value::If(_, t, f) => Self::some_end_answers(t, w) || Self::some_end_answers(f, w),
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|l| Self::some_end_answers(l, w)),
            Value::Insert(ops) => ops.last().is_some_and(|l| Self::some_end_answers(l, w)),
            _ => false,
        }
    }

    /// Vector counterpart of [`materialize_return_into`]: copy a return
    /// site's vector value into the fn's one buffer by element append —
    /// `{ OpClearVector(w); OpAppendVector(w, <orig>, rec_tp); w }` — the
    /// same element copy the explicit-return vector path has always used.
    /// The clear makes delivery REPLACE the buffer's content: a caller
    /// that re-passes the same buffer (a call inside a loop reuses the
    /// fn-scoped `__ref_N`) must see exactly this invocation's result,
    /// not an accumulation of every iteration's appends.
    pub(super) fn materialize_vector_return_into(&mut self, elm: &Type, tail: &mut Value, w: u16) {
        if let Value::Return(inner) = tail {
            return self.materialize_vector_return_into(elm, inner, w);
        }
        // `@FR-F-Ret` — an end that answers `w` has filled it already: copied, it
        // would be appended to itself.  Beside an end that has not, each is delivered on its own.
        if Self::some_end_answers(tail, w) {
            match tail {
                Value::Span(b) => self.materialize_vector_return_into(elm, &mut b.1, w),
                Value::If(_, t, f) => {
                    self.materialize_vector_return_into(elm, t, w);
                    self.materialize_vector_return_into(elm, f, w);
                }
                Value::Block(bl) => {
                    if let Some(last) = bl.operators.last_mut() {
                        self.materialize_vector_return_into(elm, last, w);
                    }
                }
                Value::Insert(ops) => {
                    if let Some(last) = ops.last_mut() {
                        self.materialize_vector_return_into(elm, last, w);
                    }
                }
                _ => {}
            }
            return;
        }
        let rec_tp = self.append_elem_tp(elm);
        let orig = std::mem::replace(tail, Value::Null);
        // `@FR-F-Ret`, loft#2694 — a local that may BE the buffer (`x = if k == 0 { mk(32) }
        // else { x }`, the call arm delivering into the buffer) is already where the copy would
        // put it on that run: cleared first, the copy read the cleared buffer back, `[]`.  The
        // copy runs only where the two are distinct stores, as a record's does (loft#2673).
        // Asked of the STORES at run time, not of the local's borrow list: a call arm's buffer
        // is substituted onto the return buffer after the list was written (`["__ref_1"]` where
        // the arm fills `__retbuf`), and for a local that is never the buffer the test is
        // always true, so the copy runs as before.
        let src = if let Value::Var(s) = orig.unspan() {
            Some(*s)
        } else {
            None
        };
        let single_literal_backing = |s: u16| {
            !self.vars.is_argument(s) && self.vars.save_mentions(s).1 == 1 && {
                let deps = self.vars.tp(s).depend();
                !deps.is_empty()
                    && deps
                        .iter()
                        .all(|&d| self.vars.exists(d) && self.vars.label(d).starts_with("__vdb"))
            }
        };
        let may_be_buffer = src.is_some_and(|s| s != w && !single_literal_backing(s));
        let clear = self.cl("OpClearVector", &[Value::Var(w)]);
        let append = self.cl("OpAppendVector", &[Value::Var(w), orig, Value::Int(rec_tp)]);
        let copy = if may_be_buffer && let Some(s) = src {
            vec![v_if(
                self.cl("OpDistinctStore", &[Value::Var(s), Value::Var(w)]),
                Value::Insert(vec![clear, append]),
                Value::Null,
            )]
        } else {
            vec![clear, append]
        };
        let mut ops = copy;
        ops.push(Value::Var(w));
        *tail = crate::data::v_block(
            ops,
            Type::Vector(Box::new(elm.clone()), Deps::frame1(w)),
            "one_buffer_vec_copy",
        );
    }

    /// Rewrite every mid-body `return <named local vector>` of a
    /// buffer-bound fn into the delivering shape
    /// `Insert([OpClearVector(buf), OpAppendVector(buf, <local>, rec_tp),
    /// Return(buf)])` — the same element copy + replace semantics as
    /// [`materialize_vector_return_into`].  Sites already delivering
    /// (their innermost return value is the buffer var, whether from the
    /// chain shape or the legacy `__ref_1` injection) are left alone, so
    /// the walk is idempotent across parse passes.  Only bare `Var`
    /// values are rewritten: call-chain sites deliver through the callee,
    /// and every other shape keeps its existing behaviour.
    pub(super) fn deliver_mid_vector_returns(
        &mut self,
        elm: &Type,
        body: &mut [Value],
        buf_var: u16,
    ) {
        for op in body.iter_mut() {
            self.deliver_mid_vector_walk(elm, op, buf_var);
        }
    }

    /// #457 — does `cv` get reassigned to a CALL result anywhere in `body`?
    /// `cv = some_fn(.., __ref_N)` ADOPTS the callee's delivery store, so at the
    /// tail `cv` holds a store DISTINCT from its NRVO buffer.  In-place
    /// `cv += [..]` does NOT count (its `Set` target is the element temp), nor
    /// does the initial `cv: vector = []`.
    pub(super) fn body_reassigns_var_to_call(body: &[Value], cv: u16) -> bool {
        fn walk(node: &Value, cv: u16) -> bool {
            if let Value::Set(w, val) = node
                && *w == cv
                && matches!(val.unspan(), Value::Call(_, _))
            {
                return true;
            }
            match node {
                Value::Set(_, val) => walk(val, cv),
                Value::Call(_, args)
                | Value::Insert(args)
                | Value::Tuple(args)
                | Value::Parallel(args) => args.iter().any(|a| walk(a, cv)),
                Value::Block(bl) | Value::Loop(bl) => bl.operators.iter().any(|o| walk(o, cv)),
                Value::If(c, t, e) => walk(c, cv) || walk(t, cv) || walk(e, cv),
                Value::Iter(_, c, n, e) => walk(c, cv) || walk(n, cv) || walk(e, cv),
                Value::Return(x) | Value::Drop(x) | Value::Yield(x) => walk(x, cv),
                Value::Span(b) => walk(&b.1, cv),
                _ => false,
            }
        }
        body.iter().any(|o| walk(o, cv))
    }

    /// Is `v` a branch each arm of which answers a value: an `if`, or a `match`, which is the
    /// `if` chain its block ends in?
    fn is_branch_value(v: &Value) -> bool {
        match v.unspan() {
            Value::If(..) => true,
            Value::Block(bl) if super::control::is_match_wrapper(bl.name) => bl
                .operators
                .last()
                .is_some_and(|last| matches!(last.unspan(), Value::If(..))),
            _ => false,
        }
    }

    /// Is `v` a call of a loft function that answers a vector in a store of its own and takes no
    /// buffer for it?  An instance of a generic is one.
    pub(super) fn calls_without_a_buffer(&self, v: &Value) -> bool {
        let Value::Call(d, args) = v.unspan() else {
            return false;
        };
        let def = self.data.def(*d);
        self.data.loft_defined(*d)
            && matches!(def.returned().base(), Type::Vector(_, _))
            && !def.returns_borrowed_view()
            && def.hidden_return_buffer_attr().is_none()
            && !args
                .iter()
                .any(|a| matches!(a.unspan(), Value::Var(w) if self.vars.is_caller_hidden_buf(*w)))
    }

    /// Is `v` a projection of a place, or a template's read of a field?
    fn hands_up_a_view(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::Call(d, _) => crate::use_analysis::is_projection_op(&self.data, *d),
            Value::Block(bl) => bl.name == crate::data::TV_FIELD,
            _ => false,
        }
    }

    /// Does an exit of the template being read hand up a call that fills a buffer of the
    /// template's own?
    pub(super) fn hands_on_a_filled_buffer(&self, body: &[Value]) -> bool {
        let fills = |v: &Value| !Self::collect_hidden_ref_args(v, &self.data).is_empty();
        let mut found = body.last().is_some_and(fills);
        for op in body {
            op.walk(&mut |v| found |= matches!(v, Value::Return(inner) if fills(inner)));
        }
        self.data.def_type(self.context) == crate::data::DefType::Generic && found
    }

    fn deliver_mid_vector_walk(&mut self, elm: &Type, op: &mut Value, buf_var: u16) {
        match op {
            Value::Return(inner) => {
                // `.base()`, for the reason the arm materialiser reads it that way: a NULLABLE
                // vector local is the same local one `?` down, and read as `Type::Optional` it
                // fell past this leg and was returned in the frame's own store (loft#1618).
                if let Value::Var(v) = inner.unspan()
                    && *v != buf_var
                    && matches!(self.vars.tp(*v).base(), Type::Vector(_, _))
                {
                    let local = *v;
                    let rec_tp = self.append_elem_tp(elm);
                    // Aliasing-safe deliver: `local` may ALIAS `buf_var` (an
                    // un-reassigned `return out` where `out` borrows the buffer),
                    // and the old `clear(buf); append(buf, out)` then emptied it
                    // (the mid-body-return self-copy).  `OpReplaceVector` no-ops
                    // when the two name the same backing vector.
                    let replace = self.cl(
                        "OpReplaceVector",
                        &[Value::Var(buf_var), Value::Var(local), Value::Int(rec_tp)],
                    );
                    *op =
                        Value::Insert(vec![replace, Value::Return(Box::new(Value::Var(buf_var)))]);
                } else if self.fresh_owned_vector_deps(inner.unspan()).is_some()
                    || (Self::is_built_apart(inner)
                        && !super::return_delivery::slice_tail_delivery_off())
                {
                    // c5/#448 residual sibling — a mid-body `return <fresh literal>`
                    // in an NRVO-promoted vector fn must ALSO deliver into __retbuf,
                    // or the buffer-classified caller frees __retbuf and orphans this
                    // path's store (the `dual` early-path leak). The literal block's
                    // terminal Var is a fresh `_vec`, so the cluster-I per-arm
                    // materialiser delivers it (clear+append+free the __vdb), leaving
                    // the block yielding __retbuf; wrap it back in the `return`.
                    self.materialize_vector_arms_into(elm, inner.unspan_mut(), buf_var);
                } else if !self.is_null_value(inner)
                    && self.answers_apart(inner)
                    && !crate::env_once!(std::env::var_os("LOFT_NO_MID_FORWARD_DELIVERY").is_some())
                {
                    // `@FR-O-Buffer` — a function whose signature names the buffer answers it on
                    // every exit.  A call that answers a store of its own (a `#native` one, a
                    // call through a function value) never writes the buffer, so the exit binds
                    // its answer to a local the scope frees and copies that in, as it does a
                    // returned local (`r = read_bytes(p); return r;`).  Returned as it stood,
                    // the caller read the buffer and never freed the call's store.
                    // `LOFT_NO_MID_FORWARD_DELIVERY=1` returns the call's store again.
                    let fwd = self.create_var(
                        VarName::made("__fwd"),
                        &Type::Vector(Box::new(elm.clone()), Deps::none()),
                    );
                    if fwd != u16::MAX {
                        let call = std::mem::replace(inner.as_mut(), Value::Null);
                        let rec_tp = self.append_elem_tp(elm);
                        let replace = self.cl(
                            "OpReplaceVector",
                            &[Value::Var(buf_var), Value::Var(fwd), Value::Int(rec_tp)],
                        );
                        *op = Value::Insert(vec![
                            crate::data::v_set(fwd, call),
                            replace,
                            Value::Return(Box::new(Value::Var(buf_var))),
                        ]);
                    }
                } else if Self::is_branch_value(inner)
                    || (self.data.def_type(self.context) == crate::data::DefType::Generic
                        && (self.hands_up_a_view(inner)
                            || !Self::collect_hidden_ref_args(inner, &self.data).is_empty()))
                {
                    // A mid-body `return <branch>` — a `??` chain or a `match` is one — delivers ARM BY ARM,
                    // the same walk the tail takes: each arm's own value is copied into the
                    // buffer and the arm that yields a local frees the store it built
                    // (loft#1618).  Without it the branch was returned as it stands, and the
                    // arm that answered a local handed back the frame's store.
                    self.materialize_vector_arms_into(elm, inner.unspan_mut(), buf_var);
                }
            }
            Value::Span(b) => self.deliver_mid_vector_walk(elm, &mut b.1, buf_var),
            Value::Insert(ops) | Value::Parallel(ops) => {
                for o in ops {
                    self.deliver_mid_vector_walk(elm, o, buf_var);
                }
            }
            Value::Block(bl) | Value::Loop(bl) => {
                for o in &mut bl.operators {
                    self.deliver_mid_vector_walk(elm, o, buf_var);
                }
            }
            Value::If(c, t, e) => {
                self.deliver_mid_vector_walk(elm, c, buf_var);
                self.deliver_mid_vector_walk(elm, t, buf_var);
                self.deliver_mid_vector_walk(elm, e, buf_var);
            }
            Value::Iter(_, c, n, e) => {
                self.deliver_mid_vector_walk(elm, c, buf_var);
                self.deliver_mid_vector_walk(elm, n, buf_var);
                self.deliver_mid_vector_walk(elm, e, buf_var);
            }
            // A `return` inside an EXPRESSION — a bind's value (`h = { if c { return []; } … }`,
            // `h = x ?? return []`), a call's or a tuple's operand — leaves the function as one
            // in a statement does, and delivers the same way.  Skipped, its literal's store went
            // back as the frame's own and nothing released it (loft#2555).
            // `LOFT_NO_NESTED_RETURN_DELIVERY=1` stops at statements again.
            Value::Set(_, val)
                if !crate::env_once!(
                    std::env::var_os("LOFT_NO_NESTED_RETURN_DELIVERY").is_some()
                ) =>
            {
                self.deliver_mid_vector_walk(elm, val, buf_var);
            }
            Value::Call(_, args) | Value::Tuple(args)
                if !crate::env_once!(
                    std::env::var_os("LOFT_NO_NESTED_RETURN_DELIVERY").is_some()
                ) =>
            {
                for a in args {
                    self.deliver_mid_vector_walk(elm, a, buf_var);
                }
            }
            // Every other node is a leaf (a variable, a constant) or holds no expression a
            // `return` can sit in, so it has no exit to deliver.
            _ => {}
        }
    }
}
