// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! Returning a tuple: a stored tuple unboxed at the tail, and a tail tuple written through the
//! caller's work reference.

use super::{Parser, Type, Value, v_block, v_set};
use crate::data::Deps;
use crate::lexer::Position;

impl Parser {
    /// loft#3151 — a tuple returned through a record is written member by member, so each member is
    /// a store into a declared field and is asked what a field's store is
    /// ([`Parser::field_store_mismatch`]).  Reports a tuple with one that does not fit, or with
    /// another number of members, and answers `true`.  Asked by both return sites.
    pub(crate) fn returned_tuple_misfit(
        &mut self,
        t: &Type,
        result: &Type,
        context: &str,
        pos: &Position,
    ) -> bool {
        if self.first_pass || !self.tuple_misfit(result, t) {
            return false;
        }
        let declared = self
            .tuple_hint_type(result)
            .unwrap_or_else(|| result.clone());
        self.refuse_convert(context, t, &declared, pos);
        true
    }

    /// Has the tuple `have` a member that does not go into its member of `want`, or another number
    /// of them?  Asked of a returned tuple and of one written whole through a `&` link.
    pub(crate) fn tuple_misfit(&mut self, want: &Type, have: &Type) -> bool {
        // The same key is the same tuple: a record shared by two modules' tuples keeps the members
        // of the one that made it (`@FR-G-Key`), which are not this tuple's own.
        let shared = matches!((have.base(), want), (Type::Tuple(elems), Type::Reference(d, _))
            if self.data.tuple_key(elems) == self.data.def(*d).name());
        !shared && self.tuple_members_fit(want, have) == Some(false)
    }

    /// The store each member of a returned tuple owes before the record is written from it, as a
    /// tuple stored anywhere else does: a narrow member its fit (`@FR-I-Narrow`), a wider one its
    /// conversion (`@FR-C-Tuple` over `@FR-C-Num`, loft#3153).
    pub(crate) fn store_returned_members(&mut self, tail: &mut Value, have: &Type, want: &Type) {
        if self.first_pass {
            return;
        }
        let (Some(have), Some(want)) = (self.tuple_elems(have), self.tuple_elems(want)) else {
            return;
        };
        self.narrow_tuple_members(tail, &want, &have);
        self.widen_tail_members(tail, &have, &want);
    }

    /// Each literal the tail ends in, its members at the declared types.  A tuple in a variable is
    /// converted where it is read, below.
    fn widen_tail_members(&mut self, tail: &mut Value, have: &[Type], want: &[Type]) {
        match tail {
            Value::Span(b) => self.widen_tail_members(&mut b.1, have, want),
            Value::If(_, then_branch, else_branch) => {
                self.widen_tail_members(then_branch, have, want);
                self.widen_tail_members(else_branch, have, want);
            }
            Value::Block(b) => {
                if let Some(last) = b.operators.last_mut() {
                    self.widen_tail_members(last, have, want);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    self.widen_tail_members(last, have, want);
                }
            }
            Value::Tuple(members) => {
                for (member, (h, w)) in members.iter_mut().zip(have.iter().zip(want)) {
                    if !self.member_changes_representation(h, w) {
                        continue;
                    }
                    if matches!(member.unspan(), Value::Tuple(_))
                        && let (Some(h), Some(w)) = (self.tuple_elems(h), self.tuple_elems(w))
                    {
                        self.widen_tail_members(member, &h, &w);
                    } else {
                        self.convert(member, h, w);
                    }
                }
            }
            _ => {}
        }
    }

    /// Does each member of the tuple `have` go into its member of the tuple `want`?  `None` where
    /// one of them is no tuple.
    fn tuple_members_fit(&mut self, want: &Type, have: &Type) -> Option<bool> {
        let (want, have) = (self.tuple_elems(want)?, self.tuple_elems(have)?);
        Some(
            want.len() == have.len()
                && want.iter().zip(&have).all(|(w, h)| {
                    self.tuple_members_fit(w, h)
                        .unwrap_or_else(|| !self.field_store_mismatch("=", u16::MAX, w, h))
                }),
        )
    }

    /// loft#1742 — a heap-carrying tuple returned straight from a CALL arrives in its stored
    /// spelling (`__tuple<text,integer>`), which the return's tuple rewrite does not take, so a
    /// member widening into the declared `__tuple<text,float>` (`@FR-C-Num`) failed `convert`.
    /// Bound to a stack-tuple local first — the shape the same function written
    /// `a: (text, integer) = mk(); a` has — the rewrite writes each member at the declared type,
    /// converting it.  Answers the tail's new type, or `None` when the tail is not that pair.
    /// Asked by both return sites, the tail of a body and a `return` statement.
    pub(crate) fn unbox_stored_tuple_tail(
        &mut self,
        t: &Type,
        result: &Type,
        tail: &mut Value,
    ) -> Option<Type> {
        let (Type::Reference(d, _), Type::Reference(r, _)) = (t, result) else {
            return None;
        };
        if self.first_pass
            || d == r
            || !self.data.def(*d).name().starts_with("__tuple<")
            || !self.data.def(*r).name().starts_with("__tuple<")
            || !self.changes_representation(t, result)
        {
            return None;
        }
        let (elems, declared) = (
            self.declared_tuple_elements(t),
            self.declared_tuple_elements(result),
        );
        if elems.len() != declared.len()
            || !elems
                .iter()
                .zip(&declared)
                .all(|(x, y)| x.is_equal(y) || self.member_changes_representation(x, y))
        {
            return None;
        }
        let unboxed = self.unbox_tuple_from_dbref(tail.clone(), &elems);
        let src = Type::Tuple(Self::unboxed_member_types(&unboxed, &elems));
        let tmp = self.create_unique("_tret", &src);
        *tail = v_block(
            vec![v_set(tmp, unboxed), Value::Var(tmp)],
            src.clone(),
            "tuple_return_unbox",
        );
        Some(src)
    }

    pub(crate) fn rewrite_tail_tuple_to_synthetic_struct(
        &mut self,
        synthetic_d_nr: u32,
        tail: &mut Value,
    ) {
        // A7.1: allocate ONE shared work-ref up front, then descend
        // recursively through `If` / `Block` / `Insert` / `Span`
        // wrappers so every leaf `Value::Tuple` writes into the same
        // record.  Sharing avoids ref_return promoting two separate
        // hidden args (one per branch); the function then returns a
        // single work-ref whose value is well-defined at the join
        // point.  Mirrors the unification done by P236's
        // `unify_if_branches_work_refs` for struct returns.
        let synth_ref_type = Type::Reference(synthetic_d_nr, Deps::none());
        let w = self.vars.work_refs(&synth_ref_type, &mut self.lexer);
        let known_type = self.data.def(synthetic_d_nr).known_type();
        self.rewrite_tail_tuple_with_work_ref(synthetic_d_nr, known_type, w, tail);
    }

    /// `@FR-F-Ret`, @C155 — a tail leaf that is a CALL answering this same stored tuple
    /// (`if n == 0 { (p, n) } else { tp(n - 1, p) }`) arrives unboxed: `{tuple_unbox __ref_b =
    /// call(…, __ref_a); (__ref_b.0, …)}`, which the member copy below then writes into `w`.
    /// The call delivers into a buffer of its own and the copy follows it, so a self-call
    /// there is no tail (R-TailSelf left it a call — 10 000 frames — where the same call as
    /// the body's tail jumps).  The call is handed `w` as its buffer instead, the one-buffer
    /// chain `{ w = call(…, w); w }` the body tail takes (`chain_site_set_shape`): the callee
    /// writes the members where the copy would have put them, and nothing follows the call.
    ///
    /// Only that exact leaf: a call whose LAST argument is its hidden `__retbuf` and whose
    /// stored tuple is the one `w` holds.  Anything else answers `false` and keeps the copy —
    /// a call that RETURNS a view of an argument (`returns_borrowed_view`) included, because
    /// what comes back there is not `w`, and a different tuple type, whose members the copy
    /// converts.
    fn deliver_tuple_call_leaf(&mut self, synthetic_d_nr: u32, w: u16, tail: &mut Value) -> bool {
        if self.first_pass {
            return false;
        }
        let Value::Block(b) = tail.unspan() else {
            return false;
        };
        if b.name != "tuple_unbox" || b.operators.len() != 2 {
            return false;
        }
        let Some(Value::Set(_, call)) = b.operators.first().map(Value::unspan) else {
            return false;
        };
        let Value::Call(d, args) = call.unspan() else {
            return false;
        };
        let def = self.data.def(*d);
        let takes_buffer = def
            .attributes()
            .last()
            .is_some_and(|a| a.hidden && a.label() == "__retbuf")
            && args.len() == def.attributes().len();
        if !takes_buffer
            || def.returns_borrowed_view()
            || !matches!(def.returned().base(), Type::Reference(td, _) if *td == synthetic_d_nr)
        {
            return false;
        }
        let (d, mut args) = (*d, args.clone());
        *args.last_mut().expect("a buffer argument") = Value::Var(w);
        *tail = crate::data::v_block(
            vec![crate::data::v_set(w, Value::Call(d, args)), Value::Var(w)],
            Type::Reference(synthetic_d_nr, Deps::frame1(w)),
            "one_buffer_chain",
        );
        true
    }

    /// A tail that stays as it is where a tuple is built into its record: one that leaves, one that
    /// answers a record already, or an absent one.  A tuple left standing would be dropped, and the
    /// record read unfilled with nothing said, so any other form is a defect of the compiler.  (A
    /// variable, a member or a call that answers a tuple is taken by `stack_tuple_leaf_in` first.)
    fn expect_no_tuple_left(&self, tail: &Value) {
        let known = matches!(
            tail.unspan(),
            Value::Null
                | Value::Return(_)
                | Value::Break(_)
                | Value::Continue(_)
                | Value::Call(..)
                | Value::CallRef(..)
                | Value::Var(_)
                | Value::TupleGet(..)
        );
        assert!(
            known
                || self.first_pass
                || self.lexer.diagnostics().level() >= crate::diagnostics::Level::Error,
            "internal compiler error — `{}` builds a tuple as a record from a form the builder does \
             not know: {tail:?}",
            self.data.def(self.context).name()
        );
    }

    /// `@FR-C-Tuple` — a leaf that is a stack tuple of another type than the record `w` holds: a
    /// member with a `?` the leaf lacks, or one that is converted (`integer` into `float`).  The
    /// leaf's own type gives no offset of the record, so it is written as the literal of its
    /// members, read from the local it is in or from one that holds it.  Answers `false`, leaving
    /// the leaf, where the two types are one.
    fn write_other_tuple_leaf(
        &mut self,
        synthetic_d_nr: u32,
        known_type: u16,
        w: u16,
        tail: &mut Value,
    ) -> bool {
        let Some(elems) = Self::stack_tuple_leaf_in(tail, &self.data, &self.vars) else {
            return false;
        };
        let may_be_absent = matches!(tail.unspan(), Value::Var(v)
            if matches!(self.vars.tp(*v), Type::Optional(_)));
        let declared: Vec<Type> = self
            .data
            .def(synthetic_d_nr)
            .attributes()
            .iter()
            .map(|a| a.typedef.clone())
            .collect();
        if self.first_pass
            || may_be_absent
            || declared.len() != elems.len()
            || self.data.is_open_instance(synthetic_d_nr)
            || elems.iter().any(|e| self.data.mentions_type_var(e))
            || self.data.tuple_key(&elems) == self.data.def(synthetic_d_nr).name()
        {
            return false;
        }
        let (held, v) = if let Value::Var(v) = tail.unspan() {
            (None, *v)
        } else {
            let v = self.create_unique("_tret", &Type::Tuple(elems.clone()));
            self.vars.defined(v);
            (Some(v_set(v, tail.clone())), v)
        };
        let mut members = Vec::with_capacity(elems.len());
        for (i, (s, d)) in elems.iter().zip(&declared).enumerate() {
            let mut member = Value::TupleGet(v, i as u16);
            if self.member_changes_representation(s, d) {
                self.convert(&mut member, s, d);
            }
            members.push(member);
        }
        *tail = Value::Tuple(members);
        self.rewrite_tail_tuple_with_work_ref(synthetic_d_nr, known_type, w, tail);
        if let Some(held) = held {
            let built = std::mem::replace(tail, Value::Null);
            *tail = v_block(
                vec![held, built],
                Type::Reference(synthetic_d_nr, Deps::frame1(w)),
                "tuple_return_unbox",
            );
        }
        true
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one walk over the shapes a tuple tail takes, each arm writing the same work reference"
    )]
    pub(crate) fn rewrite_tail_tuple_with_work_ref(
        &mut self,
        synthetic_d_nr: u32,
        known_type: u16,
        w: u16,
        tail: &mut Value,
    ) {
        // Before the walk: the leaf is itself a block, which the `Block` arm would enter.
        if self.deliver_tuple_call_leaf(synthetic_d_nr, w, tail) {
            return;
        }
        match tail {
            Value::Span(b) => {
                self.rewrite_tail_tuple_with_work_ref(synthetic_d_nr, known_type, w, &mut b.1);
                return;
            }
            Value::If(_, then_branch, else_branch) => {
                self.rewrite_tail_tuple_with_work_ref(synthetic_d_nr, known_type, w, then_branch);
                self.rewrite_tail_tuple_with_work_ref(synthetic_d_nr, known_type, w, else_branch);
                return;
            }
            Value::Block(b) => {
                if let Some(last) = b.operators.last_mut() {
                    self.rewrite_tail_tuple_with_work_ref(synthetic_d_nr, known_type, w, last);
                }
                b.result = Type::Reference(synthetic_d_nr, Deps::frame1(w));
                return;
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    self.rewrite_tail_tuple_with_work_ref(synthetic_d_nr, known_type, w, last);
                }
                return;
            }
            _ => {}
        }
        // loft#821 — a leaf that IS a stack tuple but is not written as one.  Reading it
        // element-by-element is what the literal path does too; `emit_tuple_set_ops`
        // stashes the source once and writes each element at the record's own offset.
        // One of ANOTHER tuple type (`(L, integer)` into `(L?, float)`) is written member by member at
        // the record's own fields first.
        if self.write_other_tuple_leaf(synthetic_d_nr, known_type, w, tail) {
            return;
        }
        if let Some(mut elems) = Self::stack_tuple_leaf_in(tail, &self.data, &self.vars) {
            // A nested generic call is still aimed at its template here, whose answer is written in
            // type variables: the record's own members say what it is in this instance.
            if elems.iter().any(|e| self.data.mentions_type_var(e)) {
                elems = self.stored_tuple_elements(&Type::Reference(synthetic_d_nr, Deps::none()));
            }
            let src = tail.clone();
            let mut ops = vec![
                crate::data::v_set(w, Value::Null),
                self.cl(
                    "OpDatabase",
                    &[Value::Var(w), Value::Int(i32::from(known_type))],
                ),
            ];
            ops.extend(self.emit_tuple_set_ops(&Value::Var(w), 0, &elems, src.clone()));
            ops.push(Value::Var(w));
            // `@FR-L-Null` (loft#3201) — a `T?` handed up by a `-> T?` may hold nothing: its answer
            // is then no record, where a record built of null members would read as present.
            let absent = match src.unspan() {
                Value::Var(v)
                    if !self.first_pass
                        && matches!(self.vars.tp(*v), Type::Optional(_))
                        && matches!(self.data.def(self.context).returned(), Type::Optional(_)) =>
                {
                    let held = self.vars.tp(*v).base().clone();
                    Some(self.coalesce_not_null(&src, &held))
                }
                _ => None,
            };
            *tail = crate::data::v_block(
                ops,
                Type::Reference(synthetic_d_nr, Deps::frame1(w)),
                "synthetic_tuple_return",
            );
            if let Some(present) = absent {
                let built = std::mem::replace(tail, Value::Null);
                *tail = crate::data::v_if(present, built, self.cl("OpNullRefSentinel", &[]));
            }
            return;
        }
        let elements = match std::mem::replace(tail, Value::Null) {
            // `@FR-G-Mono` — written here, every member of an open tuple landed at the offset of
            // no field, so the write went outside the record.
            literal @ Value::Tuple(_) if self.data.is_open_instance(synthetic_d_nr) => {
                *tail = crate::data::v_block(
                    vec![Value::Var(w), literal],
                    Type::Reference(synthetic_d_nr, Deps::frame1(w)),
                    Self::TV_TUPLE_BOX,
                );
                return;
            }
            Value::Tuple(elems) => elems,
            other => {
                self.expect_no_tuple_left(&other);
                *tail = other;
                return;
            }
        };
        let mut ops: Vec<Value> = Vec::with_capacity(elements.len() + 3);
        ops.push(crate::data::v_set(w, Value::Null));
        ops.push(self.cl(
            "OpDatabase",
            &[Value::Var(w), Value::Int(i32::from(known_type))],
        ));
        for (i, elem) in elements.into_iter().enumerate() {
            // E1 (pre-existing, gate-OFF too): a bare-`null` tuple element must become the
            // field's TYPED null (`OpConvIntFromNull` → the i64 sentinel, etc.), exactly as
            // struct-field construction does. Raw `Value::Null` made native emit `()` into the
            // typed slot, a type mismatch; interp tolerated it. `self.null` peels `Optional` to the base
            // sentinel, so a `τ?` element types correctly too.
            // A `null` for a nullable COLLECTION member is the reserved ABSENT id in the
            // slot, exactly as `H { xs: null }` writes it (loft#917) — `self.null(&ftp)`
            // appends nothing and leaves an EMPTY collection, so `(null, 2)` read back as
            // `[]` and `miss.0 == null` answered false, on both backends.
            // The null arrives as a bare `Value::Null` from a concrete declaration and as the
            // TYPED null a template gave a `T?` element (`OpNullRefSentinel()`, since the
            // template compiled `T` as a record) from a monomorph — one absence, two
            // spellings, and the slot takes the same id for both.
            let is_null_elem = match elem.unspan() {
                Value::Null => true,
                Value::Call(d, args) if args.is_empty() => {
                    let n = self.data.def(*d).name();
                    n == "OpNullRefSentinel" || (n.starts_with("OpConv") && n.ends_with("FromNull"))
                }
                _ => false,
            };
            if is_null_elem
                && let stored = self.data.attr_type(synthetic_d_nr, i)
                && (matches!(stored.base(), Type::Vector(_, _))
                    || crate::parser::vectors::is_keyed(stored.base()))
                && (matches!(stored, Type::Optional(_))
                    || self.data.attr_nullable(synthetic_d_nr, i))
                && let Some(pos) = crate::data::stored_tuple_offsets_for_def(
                    &self.data,
                    &self.database,
                    synthetic_d_nr,
                    self.data.def(synthetic_d_nr).attributes().len(),
                )
                .and_then(|o| o.get(i).copied())
            {
                let mark = self.mark_collection_absent(&Value::Var(w), i32::from(pos));
                ops.push(mark);
                continue;
            }
            let elem = if matches!(elem.unspan(), Value::Null) {
                let ftp = self.data.attr_type(synthetic_d_nr, i).clone();
                self.null(&ftp)
            } else {
                elem
            };
            // loft#1109 — `set_field_no_check` copies a heap member INTO the record's own
            // storage, so the frame-local backing a tuple literal wraps the member in
            // (`tuple_member_copy`) is a copy this path immediately copies again.
            // Unwrapping to the source leaves exactly one copy and the same semantics: the
            // record still owns its member and the local still cannot alias it.
            // (The copy says what it copies: a place that is a slot is one unwrapped too, where the
            // bare read of it has no type of its own.)
            let copied = elem.clone();
            let elem = match self.tuple_member_copy_source(&elem) {
                Some(src) => src,
                None => elem,
            };
            // A NULLABLE record member is a TAGGED slot (`__nullable<S>`: discriminant +
            // payload), and a dense `S` written into it by the plain field write lands on
            // the discriminant — presence becomes a data byte, and `(x, 1)` read back as
            // `4294967199` where `x.a` was `7`, on both backends: every writer of such a slot
            // goes through the tag (`@FR-L-Null-Tag`).  The tagged write the element-wise
            // path already uses (`tuple_elem_tag_write`) decides from the STORED type and
            // the member's own spelling, so ask it first and fall back to the field write.
            // The member's spelling is the ELEMENT's own static type, not the slot's: a
            // struct literal in a `S?` position is already lowered to the tagged
            // `__nullable<S>::Some` record (`#NullableSome`), and so is a nullable field
            // read (`#ncc`), and for those the plain copy IS the right write — wrapping one
            // a second time buried the real discriminant one payload deep and `(NvW { nv_n:
            // 7 }, 9)` read `2`, the tag, for `7` (tests 1123/1139 on the corpus census).
            // Only a dense pointer — a `S` or `S?` local, a parameter, a call — needs the tag.
            let tagged = match self.data.attr_type(synthetic_d_nr, i) {
                Type::Enum(syn, true, _) => self.nullable_payload_struct(syn).and_then(|payload| {
                    if self.in_slot_form(syn, &copied) {
                        return None;
                    }
                    let spelled = Type::Optional(Box::new(Type::Reference(payload, Deps::none())));
                    let pos = crate::data::stored_tuple_offsets_for_def(
                        &self.data,
                        &self.database,
                        synthetic_d_nr,
                        self.data.def(synthetic_d_nr).attributes().len(),
                    )
                    .and_then(|o| o.get(i).copied())?;
                    self.tuple_elem_tag_write(
                        synthetic_d_nr,
                        i,
                        &Value::Var(w),
                        pos,
                        &spelled,
                        &elem,
                    )
                }),
                _ => None,
            };
            match tagged {
                Some(writes) => ops.extend(writes),
                None => {
                    ops.push(self.set_field_no_check(synthetic_d_nr, i, 0, Value::Var(w), elem));
                }
            }
        }
        ops.push(Value::Var(w));
        *tail = crate::data::v_block(
            ops,
            Type::Reference(synthetic_d_nr, Deps::frame1(w)),
            "synthetic_tuple_return",
        );
    }
}
