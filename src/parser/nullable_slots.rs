// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! A nullable struct in a SLOT (`__nullable<S>`, `@FR-L-Null-Which`): the tagged spelling a
//! slot stores, the dense-or-absent value it reads back as, and the writes that mark it
//! present or absent.

use super::{Deps, Parser, Type, Value, v_block, v_if, v_set};

impl Parser {
    /// @PLN25 single-payload — emit the steps that turn a `Some` record (`some_ref`, type
    /// `some_d`) into the PRESENT state from a dense-`S` source `src`: set the discriminant
    /// present (offset 0), then copy the whole dense `S` into the inline `payload` field.
    /// Single-payload makes `Some = { enum, payload: S }`, so this is ONE record copy (the
    /// `Reference` arm of `set_field_check` emits the `OpGetField`+`OpCopyRecord`), replacing
    /// the per-field copy loops the individual-field layout forced.  The caller owns the
    /// null branch (set the discriminant 0) and any source stashing.
    pub(crate) fn build_some_present(
        &mut self,
        some_d: u32,
        some_ref: Value,
        src: Value,
    ) -> Vec<Value> {
        let payload_attr = self.data.attr(some_d, "payload");
        vec![
            self.cl(
                "OpSetEnum",
                &[some_ref.clone(), Value::Int(0), Value::Enum(2, u16::MAX)],
            ),
            self.set_field_no_check(some_d, payload_attr, 0, some_ref, src),
        ]
    }

    /// The dense struct a synthetic `__nullable<S>` wraps, or `None` for any other type.
    ///
    /// Reads it off the `Some` variant's `payload` field rather than parsing the enum's
    /// NAME, so it answers with the def the layout actually uses.
    pub(crate) fn nullable_payload_struct(&self, syn: u32) -> Option<u32> {
        self.data.nullable_payload_struct(syn)
    }

    /// Write a value that is spelled `S?` into a slot that is STORED as the tagged
    /// `__nullable<S>` — one home for the three positions that hold such a slot inline: a
    /// struct field, a collection element, and a tuple member.
    ///
    /// Enforces `@FR-L-Null-Tag`: an inline struct slot has no out-of-band absent value the way
    /// a `DbRef` field does — it spends its whole width on real values — so `S?` is the tagged
    /// `__nullable<S>` (discriminant, then the payload) rather than `@FR-L-Null`'s sentinel in
    /// the same bytes.  A PRESENT value therefore has
    /// to say it is present. Copying the dense `S` in raw leaves the discriminant aliased with
    /// the payload's first byte, and then presence is decided by whatever that byte holds: a
    /// legitimate `S { a: 0, … }` reads back ABSENT, and a `float` first member reads absent
    /// for every value whose low byte is zero.
    ///
    /// The source arrives DENSE because it is parsed against the spelling the author writes
    /// (`S?`), which is `Optional(Reference(S))` — the enum is the STORAGE spelling and exists
    /// only in the layout. So the write is: stash the source once, set the discriminant
    /// present and copy the dense payload when it is non-null, and otherwise leave the slot
    /// absent. `build_nullable_set_null` is what the absent arm uses, so a slot being
    /// REASSIGNED releases the payload it held instead of leaking it.
    ///
    /// The PRESENT arm releases it too, for the same reason and with the same op: both arms
    /// clobber the slot in place, so a `Some` payload holding a keyed collection or a nested
    /// store is orphaned unless the write says otherwise. Exactly one clear on either path —
    /// `build_nullable_set_null` carries the absent arm's — because `OpClearKeyed` reads the
    /// discriminant, and a second one over a slot whose discriminant still says `Some` would
    /// release the same claims twice.
    ///
    /// `slot_ref` addresses the slot itself — an `OpGetField` at the enum's own type.
    /// Answers the statements to emit; the caller decides where they go.
    pub(crate) fn emit_nullable_slot_write(
        &mut self,
        syn: u32,
        slot_ref: &Value,
        value: Value,
        fresh: bool,
    ) -> Vec<Value> {
        let Some(struct_d) = self.nullable_payload_struct(syn) else {
            return Vec::new();
        };
        // The stash is typed by the PAYLOAD struct, not by the source expression: a bare
        // `null` member has type `Type::Null`, which names no storage to stash into.
        let src_tp = Type::Reference(struct_d, crate::data::Deps::none());
        let src_var = self.vars.work_refs(&src_tp, &mut self.lexer);
        if src_var == u16::MAX {
            return Vec::new();
        }
        // `@FR-B-View` — a stash of a PROJECTION (`a.1`, `s.h`) binds the member as it is, so
        // it views the projection's root and frees nothing; typed as the owner it was freed
        // at the scope's end beside the root's own release of that member
        // (`@FR-H-FreeTwice`).  `LOFT_NO_STASH_VIEW_DEP=1` leaves it typed as an owner.
        // A RECURSIVE payload (`@C182`'s linked child) is the exception: its source may hold
        // the slot itself (`child(e) = e.solid` writes a record into its own child), so the
        // stash stays an owner — a copy taken at the bind, `@FR-B-Copy`'s — and the slot's
        // clear cannot reach what is copied.  Borrowed, the copy walked into the subtree it
        // was writing and never ended.
        if !self.first_pass && !stash_view_dep_off() && !self.data.on_size_cycle(struct_d) {
            self.stash_views(src_var, &value);
        }
        let mut list = vec![v_set(src_var, value)];
        list.push(self.nullable_slot_write_from(syn, slot_ref, src_var, fresh));
        list
    }

    /// `@FR-B-View` — a stash `src` of `val` views what `val` views: the root of a projection
    /// (`a.1`, `s.h`), or what the tag read of a slot says it views (`c7 = c7.right`, and a
    /// literal wrapped as the slot's record and read back, `w = I { … }` through `w = &p.inner`).
    /// Typed as an owner, the stash was freed at the scope's end beside the root's own release
    /// (`@FR-H-FreeTwice`), and the store records read its bind as a copy left to leak.
    fn stash_views(&mut self, src: u16, val: &Value) {
        if let Some(root) = crate::use_analysis::projection_root(val, &self.data)
            && root < self.vars.count()
        {
            self.vars.depend(src, root);
        } else if let Value::Block(bl) = val.unspan()
            && bl.name == "nullable_slot_read"
        {
            let mut deps = bl.result.depend();
            // The read picks its payload out of the name its first bind sets (`named`, or the
            // call's `owner`): the answer views that name.
            if let Some(Value::Set(named, _)) = bl.operators.first() {
                deps.push(*named);
            }
            for d in deps {
                if d < self.vars.count() {
                    self.vars.depend(src, d);
                }
            }
        }
    }

    /// [`Self::emit_nullable_slot_write`] from a value already held in `src_var`, a reference
    /// local of the payload struct (or the sentinel): the slot takes its own copy of it, or
    /// is emptied when it is null.  For a source that IS a variable, so no stash is needed —
    /// a stash `Set` from a variable is a record copy on `--native`, which nothing releases
    /// (loft#2146's store-back).
    pub(crate) fn nullable_slot_write_from(
        &mut self,
        syn: u32,
        slot_ref: &Value,
        src_var: u16,
        fresh: bool,
    ) -> Value {
        let some_d = self.data.variant_of(syn, "Some");
        let kt = self.data.def(syn).known_type();
        let mut present = Vec::with_capacity(3);
        // `@FR-H-Claim` — a FRESH slot, an element the construction just minted, holds no value yet, so
        // there is nothing to release and nothing to read: its bytes are not zero by any
        // promise.  Every other slot may hold a previous value whose payload is released.
        // `@FR-H-Removed` — a payload with a home of its own is written by `OpSetChildRec`, in
        // place over a present child, so a stored reference to it reads the new value as any
        // overwrite's does; a clear here would end the child and the reference with it.
        let homed = self
            .nullable_payload_struct(syn)
            .is_some_and(|d| self.data.payload_has_home(d));
        if kt != u16::MAX && !fresh && !homed {
            present.push(self.cl(
                "OpClearKeyed",
                &[slot_ref.clone(), Value::Int(i32::from(kt))],
            ));
        }
        let mut some = self.build_some_present(some_d, slot_ref.clone(), Value::Var(src_var));
        if fresh {
            self.mark_copies_fresh(&mut some);
        }
        present.extend(some);
        let absent = if fresh {
            self.cl(
                "OpSetEnum",
                &[slot_ref.clone(), Value::Int(0), Value::Enum(0, u16::MAX)],
            )
        } else {
            self.build_nullable_set_null(syn, slot_ref.clone())
        };
        let is_null = self.cl("OpRefIsNull", &[Value::Var(src_var)]);
        let not_null = self.cl("OpNot", &[is_null]);
        v_if(not_null, Value::Insert(present), absent)
    }

    /// Flag every record copy in `steps` as writing a FRESH destination
    /// (`keys::COPY_FRESH_DEST`): the payload of a slot the construction just minted has no
    /// previous value for the copy to release.
    pub(crate) fn mark_copies_fresh(&self, steps: &mut [Value]) {
        fn mark(v: &mut Value, copy: u32) {
            match v {
                Value::Span(b) => mark(&mut b.1, copy),
                Value::Call(d, args) if *d == copy => {
                    if let Some(Value::Int(tp)) = args.get_mut(2) {
                        *tp |= i32::from(crate::keys::COPY_FRESH_DEST);
                    }
                    v.for_each_child_mut(&mut |c| mark(c, copy));
                }
                _ => v.for_each_child_mut(&mut |c| mark(c, copy)),
            }
        }
        let copy = self.data.def_nr("OpCopyRecord");
        for step in steps {
            mark(step, copy);
        }
    }

    /// The POINTER spelling a tagged `__nullable<S>` value takes once it leaves its slot:
    /// `Optional(Reference(S))` carrying the slot's deps — or `None` when `tp` is not a
    /// tagged nullable.  The type half of [`Self::read_through_tag`], for a site that has
    /// to know the local's type before the value's read exists (the tuple destructure).
    pub(crate) fn tagged_pointer_type(&self, tp: &Type) -> Option<(u32, Type)> {
        self.data.tagged_pointer_type(tp)
    }

    /// `@FR-L-Null-Which` — a tagged `__nullable<S>` is a SLOT's spelling of `S?` (an
    /// embedded field, a vector element, a tuple member); everywhere else `S?` is the
    /// pointer, `nullref` for absence.  A tagged value reaching a non-slot position — a
    /// local's bind, a `??` or `?` subject — is therefore read through its tag HERE, once,
    /// and both the value and its type become the pointer.  `false` when `tp` was not a
    /// tagged nullable and nothing moved.  Left in the slot's spelling, a local took
    /// whichever spelling its LAST assignment parsed and the other assignment's value went
    /// in unconverted (loft#1367), and a `??` joined a tagged arm with a pointer arm and
    /// refused the program naming the synthetic (`__nullable<S>?`).
    ///
    /// BOTH passes, so the local's type is the pointer on each: a `vector<S?>` element is the
    /// synthetic from pass 1 (the element type is rewritten where the vector type resolves),
    /// and converting only on pass 2 typed the local as the slot on pass 1 and refused pass
    /// 2's pointer as a type change.  The pass-1 VALUE may come back unconverted — the
    /// emitter declines while the layout has no known type yet — and is rebuilt anyway.
    pub(crate) fn read_through_tag(&mut self, code: &mut Value, tp: &mut Type) -> bool {
        let Some((syn, pointer)) = self.tagged_pointer_type(tp) else {
            // A struct-enum slot is the same rule with the discriminant in its own bytes.
            return self.read_through_enum_slot(code, tp);
        };
        *code = self.emit_nullable_slot_read(syn, code.clone(), tp);
        *tp = pointer;
        true
    }

    /// Read a tagged `__nullable<S>` slot back as the dense-or-absent value its declared
    /// type `S?` promises — the mirror of [`emit_nullable_slot_write`].
    ///
    /// The read half of `@FR-L-Null-Tag`.  A reader that takes the slot's address as if it were
    /// a dense `S` is wrong twice: it
    /// starts at the DISCRIMINANT rather than at the payload, so every field answers with its
    /// predecessor's value, and it has no way to say "absent" at all, so a cleared slot reads
    /// as a present record of zeroes. Consult the discriminant and project the payload, or
    /// answer the reference null sentinel — which is what `S?` means outside the slot.
    ///
    /// The discriminant test is spelled exactly as the inline null test is
    /// (`operators.rs::enum_null`), so a slot written by one and read by the other cannot
    /// disagree about which values are present.
    pub(crate) fn emit_nullable_slot_read(
        &mut self,
        syn: u32,
        slot_ref: Value,
        src_tp: &Type,
    ) -> Value {
        let Some(struct_d) = self.nullable_payload_struct(syn) else {
            return slot_ref;
        };
        let some_kt = {
            let some_d = self.data.variant_of(syn, "Some");
            self.data.def(some_d).known_type()
        };
        let struct_kt = self.data.def(struct_d).known_type();
        if some_kt == u16::MAX || struct_kt == u16::MAX {
            return slot_ref;
        }
        let payload_pos = i32::from(self.database.position(some_kt, "payload"));
        // The result is a view into the store holding the slot, so it inherits `src_tp`'s
        // store dependencies. Carrying those deps ensures `scan_args` and the call lock
        // bracket lift and protect the backing store across calls rather than leaking a
        // callee's minted return record (loft#1105).
        let dense = Type::Reference(struct_d, crate::data::Deps::none()).with_deps_of(src_tp);
        let result_tp = Type::Optional(Box::new(dense));
        // The slot is read TWICE — once for the discriminant, once for the payload — so an
        // expression that is not free to repeat is named first.  A projection chain
        // (`OpGetField(v, …)`, the tuple-element route) IS free to repeat: it is address
        // arithmetic with no store in it.  Anything else can be a whole `??` block, whose
        // default arm BUILDS a value, and evaluating that twice mints two stores and orphans
        // one.
        if Self::is_repeatable_place(&self.data, &slot_ref)
            || Self::is_place_through_discharge(&self.data, &slot_ref)
        {
            let pick = self.nullable_pick(slot_ref.clone(), slot_ref, payload_pos, struct_d);
            return pick;
        }
        // loft#2577 — a slot read off a CALL's answer (`f().0` of a `(S?, …)`) views a store no
        // variable names: the view's deps were the call's (none), so the scope pass took the
        // `??` over it for a fresh record of its own and lifted the call into a temporary it
        // released before the view was read.  The call is bound to a local of this scope
        // first — the spelling `t = f(); t.0` has — so the slot is a place of that local, the
        // view names it, and the local releases the answer when its scope ends.
        // `LOFT_NO_SLOT_CALL_OWNER=1` (STORE_RECORDS.md § The checks): the call stays inline,
        // as before loft#2577.
        if !crate::env_once!(std::env::var_os("LOFT_NO_SLOT_CALL_OWNER").is_some())
            && let Some((call, ret)) = self.slot_call_root(&slot_ref)
        {
            // A function-scope work ref, not a local of the read's own block: a binding of the
            // view (`t0 = f().0`) outlives that block, and a block local released the answer at
            // the block's end while the binding, its dep gone with the local, freed it again.
            let owner = self.vars.work_refs(&ret, &mut self.lexer);
            if owner == u16::MAX {
                return slot_ref;
            }
            self.vars.defined(owner);
            let mut rooted = slot_ref.clone();
            self.replace_slot_root(&mut rooted, Value::Var(owner));
            let viewed = Type::Optional(Box::new(Type::Reference(
                struct_d,
                crate::data::Deps::frame1(owner),
            )));
            let pick = self.nullable_pick(rooted.clone(), rooted, payload_pos, struct_d);
            return v_block(vec![v_set(owner, call), pick], viewed, "nullable_slot_read");
        }
        let named = self.vars.work_refs(src_tp, &mut self.lexer);
        if named == u16::MAX {
            return slot_ref;
        }
        // The name BORROWS — it holds a `DbRef` into a store the container owns — so the
        // scope-exit sweep must not free it, and it allocates nothing of its own.
        self.vars.set_skip_free(named);
        self.vars.mark_inline_ref(named);
        let pick = self.nullable_pick(Value::Var(named), Value::Var(named), payload_pos, struct_d);
        v_block(
            vec![v_set(named, slot_ref), pick],
            result_tp,
            "nullable_slot_read",
        )
    }

    /// Is `code` a nullable STRUCT-ENUM read that is still its SLOT — a field or a
    /// `vector<E?>` element, or a variable that views one?  Layout.md `(L-Null)` spells the
    /// absence of such a slot as discriminant 0 in its own bytes, so the value is a
    /// sub-reference into the holder and never itself null.  The two shapes are exactly the
    /// two slot branches of [`Parser::null_test`], which is where the question was first
    /// answered: an `OpGetField` read (a field, and an element, which is read as a field at
    /// offset 0) and a variable [`Parser::var_holds_enum_slot`] says is one.
    /// The tagged `__nullable<S>` has its own reader ([`Self::read_through_tag`]).
    pub(crate) fn enum_slot_view(&self, code: &Value, tp: &Type) -> bool {
        if !matches!(tp, Type::Optional(_)) {
            return false;
        }
        let Type::Enum(e_nr, true, _) = tp.base() else {
            return false;
        };
        if self.data.def(*e_nr).name.starts_with("__nullable<") {
            return false;
        }
        self.inline_slot_word(code).is_some()
            || matches!(code.unspan(), Value::Var(v) if self.var_holds_enum_slot(*v, tp))
            || self.call_returns_enum_slot(code)
    }

    /// A call handing back an `E?` slot ([`Parser::call_returns_enum_slot`]), named once — a
    /// borrow of the holder's slot — with its absence test: the slot's word is 0, or the call
    /// named no place at all (a `null` exit).
    pub(crate) fn named_slot_call(
        &mut self,
        call: &Value,
        tp: &Type,
    ) -> Option<(Value, u16, Value)> {
        let named = self.vars.work_refs(tp.base(), &mut self.lexer);
        if named == u16::MAX {
            return None;
        }
        self.vars.set_skip_free(named);
        self.vars.mark_inline_ref(named);
        let no_place = self.cl("OpRefIsNull", &[Value::Var(named)]);
        let word = self.cl("OpGetInt4", &[Value::Var(named), Value::Int(0)]);
        let empty = self.cl("OpEqInt", &[word, Value::Int(0)]);
        Some((
            v_set(named, call.clone()),
            named,
            v_if(no_place, Value::Boolean(true), empty),
        ))
    }

    /// `(L-Null-Which)` for a nullable struct-enum slot: a value LEAVING the slot for a
    /// position that is not a slot — a local, a parameter, a return, a `??` or `?` subject,
    /// the base of a field read — is the pointer, `nullref` when the slot is absent.  Left as
    /// the slot's sub-reference it was present to every handle test and read as a record of
    /// zeroes (loft#1529).  The type is unchanged (`E?` either way), so this is pass-2 only.
    /// The slot is read twice, for the tag and as the value, which a projection is free to
    /// do.  A slot read off a CALL's record (`fresh().e`) is not: the call is named once and
    /// the slot re-read off the name.  Argument lifting would name it too, but only after
    /// parsing, which is too late for this decision, so the name takes the lift's place and
    /// with it the lift's OWNERSHIP of the delivered record — marked as a borrow instead, the
    /// record was never released (one `Holder` store per call, on both backends).
    pub(crate) fn read_through_enum_slot(&mut self, code: &mut Value, tp: &Type) -> bool {
        if self.first_pass || !self.enum_slot_view(code, tp) {
            return false;
        }
        if Self::is_repeatable_place(&self.data, code) {
            let Some(absent) = self.null_test(code.clone(), tp, false) else {
                return false;
            };
            let null = self.cl("OpNullRefSentinel", &[]);
            *code = v_if(absent, null, code.clone());
            return true;
        }
        if self.call_returns_enum_slot(code) {
            let Some((bind, named, absent)) = self.named_slot_call(code, tp) else {
                return false;
            };
            let null = self.cl("OpNullRefSentinel", &[]);
            *code = v_block(
                vec![bind, v_if(absent, null, Value::Var(named))],
                tp.clone(),
                "enum_slot_read_named",
            );
            return true;
        }
        let Value::Call(get_d, args) = code.unspan().clone() else {
            return false;
        };
        let Some(base) = args.first() else {
            return false;
        };
        let Value::Call(call_d, _) = base.unspan() else {
            return false;
        };
        let holder_d = match self.data.def(*call_d).returned().base() {
            Type::Reference(d, _) => *d,
            _ => return false,
        };
        let named = self
            .vars
            .work_refs(&Type::Reference(holder_d, Deps::none()), &mut self.lexer);
        if named == u16::MAX {
            return false;
        }
        self.vars.mark_inline_ref(named);
        // A PROJECTION base (`f()[i]`, an element read) is a view into its container's store,
        // never a delivered record: the name borrows it, and freeing it released the
        // container — a double free of a vector the frame owns, and the caller's own store
        // where the container was a buffer it lent (loft#2443; `Own::Borrowed`).
        if self.data.op_sets().projections.contains(call_d) {
            self.vars.set_skip_free(named);
        }
        let mut slot_args = args.clone();
        slot_args[0] = Value::Var(named);
        let slot = Value::Call(get_d, slot_args);
        let Some(absent) = self.null_test(slot.clone(), tp, false) else {
            return false;
        };
        let null = self.cl("OpNullRefSentinel", &[]);
        // `@FR-B-View` — the payload is a READ of the record `named` holds, so whatever binds it
        // borrows `named` (and `named` releases it).  Typed dep-less, `x = fresh_h(k).e` owned
        // the record too: freed under `x` and again at `named`'s rebind (`@FR-H-FreeTwice`).
        // `LOFT_NO_SLOT_READ_VIEW=1` leaves it typed as an owner.
        let read_tp = if slot_read_view_off() {
            tp.clone()
        } else {
            tp.depending(named)
        };
        *code = v_block(
            vec![v_set(named, base.clone()), v_if(absent, null, slot)],
            read_tp,
            "enum_slot_read_named",
        );
        true
    }

    /// `if <discriminant is set> { <payload> } else { <the reference null sentinel> }` — the
    /// body of [`Self::emit_nullable_slot_read`], with the slot's address supplied twice
    /// because the tag and the payload are two reads of it.
    pub(super) fn nullable_pick(
        &mut self,
        for_tag: Value,
        for_payload: Value,
        payload_pos: i32,
        struct_d: u32,
    ) -> Value {
        let struct_kt = self.data.def(struct_d).known_type();
        let disc = self.cl("OpGetEnum", &[for_tag, Value::Int(0)]);
        let as_int = self.cl("OpConvIntFromEnum", &[disc]);
        let is_absent = self.cl("OpEqInt", &[as_int, Value::Int(0)]);
        let present = self.cl("OpNot", &[is_absent]);
        let mut payload = self.cl(
            "OpGetField",
            &[
                for_payload,
                Value::Int(payload_pos),
                Value::Int(i32::from(struct_kt)),
            ],
        );
        // `@FR-H-Removed` — a payload with a home of its own (`Data::payload_has_home`) is a
        // child record: the field holds its number, read as every out-of-line field is.
        if self.data.payload_has_home(struct_d) {
            payload = self.cl("OpRefFromChildRec", &[payload]);
        }
        let absent = self.cl("OpNullRefSentinel", &[]);
        v_if(present, payload, absent)
    }

    /// Is this value free to evaluate TWICE — a variable, or a projection chain rooted at one?
    ///
    /// A projection is address arithmetic: it reads a `DbRef` out of a place and allocates
    /// nothing, so repeating it costs a few instructions.  Everything else is assumed to have
    /// an effect worth keeping to one evaluation — a block that BUILDS a value is the case
    /// that matters, since repeating it mints a second store nothing then frees.
    /// The CALL a projection chain is rooted in (`OpGetField(f(…), …)`, through further
    /// projections) and the type the call answers — `None` when the root is anything else or
    /// the callee is not loft-defined (a native's answer names no store of this frame's).
    fn slot_call_root(&mut self, v: &Value) -> Option<(Value, Type)> {
        let Value::Call(d, args) = v.unspan() else {
            return None;
        };
        if !crate::use_analysis::is_projection_op(&self.data, *d) {
            return None;
        }
        let first = args.first()?;
        if let Value::Call(c, _) = first.unspan()
            && !crate::use_analysis::is_projection_op(&self.data, *c)
            && self.data.def(*c).is_loft_defined()
        {
            let ret = self.data.def(*c).returned().clone();
            let ret = self.boxed_tuple_return(ret).without_deps();
            return matches!(ret.base(), Type::Reference(_, _)).then(|| (first.clone(), ret));
        }
        self.slot_call_root(first)
    }

    /// Replace the call at the root of a projection chain ([`Self::slot_call_root`]) by `with`:
    /// the same descent, through projections to the first call that is not one.
    fn replace_slot_root(&self, v: &mut Value, with: Value) {
        let target = match v {
            Value::Span(b) => &mut b.1,
            other => other,
        };
        let Value::Call(_, args) = target else {
            return;
        };
        let Some(first) = args.first_mut() else {
            return;
        };
        let projection = matches!(first.unspan(), Value::Call(c, _) if crate::use_analysis::is_projection_op(&self.data, *c));
        if projection {
            self.replace_slot_root(first, with);
        } else {
            *first = with;
        }
    }

    pub(super) fn is_repeatable_place(data: &crate::data::Data, v: &Value) -> bool {
        match v.unspan() {
            Value::Var(_) => true,
            // A projection has two IR spellings and both are address arithmetic: the CALL
            // (`OpGetField`, `OpGetVector`, …) and `TupleGet`, which reads one element off a
            // stack tuple.  Answering only the first would stash a value that was free to
            // repeat — harmless, but it is the same half-answer the `spellings` screen exists
            // to find, so both are here.
            Value::TupleGet(_, _) => true,
            Value::Call(d, args) => {
                crate::use_analysis::is_projection_op(data, *d)
                    && args
                        .first()
                        .is_some_and(|a| Self::is_repeatable_place(data, a))
            }
            _ => false,
        }
    }

    /// Is `v` a projection chain rooted in a bare-variable discharge — `x!.f`, `(x ?? return).f`?
    ///
    /// Free to repeat: the discharge reads `x` and tests it, minting nothing, and a second
    /// evaluation repeats a test the first already passed.  The slot reader asks this beside
    /// [`Self::is_repeatable_place`] so `x!.f` of an `S?` field reads inline as `x.f` does.
    /// Named into a hidden local instead, the read became a projection of that local, which
    /// names no place a disturbance reaches: a reassignment of `x` released the record the
    /// view still read (loft#2447).  Kept off `is_repeatable_place`, whose other callers read
    /// its answer as "this is a handle or a place" and not only as "this may be repeated".
    fn is_place_through_discharge(data: &crate::data::Data, v: &Value) -> bool {
        match v.unspan() {
            Value::Call(d, args) if crate::use_analysis::is_projection_op(data, *d) => {
                args.first().is_some_and(|a| {
                    crate::use_analysis::discharged_variable(a).is_some()
                        || Self::is_place_through_discharge(data, a)
                })
            }
            _ => false,
        }
    }

    /// The SOURCE spelling of a stored element type — the one the author wrote.
    ///
    /// A member declared `S?` is stored as the tagged `Enum(__nullable<S>)` (`@FR-L-Null-Tag`)
    /// while the author wrote `Optional(Reference(S))`, and the synthetic `__tuple<…>` def is
    /// NAMED by the second. So a list read straight off the def's attributes is in the storage
    /// spelling, and handing that to anything which re-derives the def from its element types
    /// mints a DIFFERENT tuple — different offsets, and every member after the tagged one read
    /// or written at the wrong place. It also hides the member from
    /// [`Self::needs_nullable_wrap`], which asks about the declared type.
    ///
    /// Everything that is not a nullable-struct wrapper answers unchanged, so this is safe to
    /// apply to a whole element list.
    pub(crate) fn source_spelling(&self, stored: &Type) -> Type {
        let Type::Enum(syn, true, deps) = stored else {
            return stored.clone();
        };
        match self.nullable_payload_struct(*syn) {
            Some(struct_d) => Type::Optional(Box::new(Type::Reference(struct_d, deps.clone()))),
            None => stored.clone(),
        }
    }

    /// Is this element type the DENSE spelling of `syn`'s payload — i.e. a value parsed
    /// against it arrives needing [`emit_nullable_slot_write`]?
    ///
    /// `S?` (`Optional(Reference(S))`), a bare `S` and a bare `null` all answer yes; the
    /// tagged enum itself answers NO, because such a value is already in the slot's own form
    /// and wrapping it a second time would bury the real discriminant one payload deep.
    pub(crate) fn needs_nullable_wrap(&self, syn: u32, src_tp: &Type) -> bool {
        let Some(struct_d) = self.nullable_payload_struct(syn) else {
            return false;
        };
        match src_tp.base() {
            Type::Reference(src_d, _) => *src_d == struct_d,
            Type::Null => true,
            _ => false,
        }
    }

    /// `@C182`, C18 step 5b — the `__nullable<τ>` a LINKED tagged field's content row `kt`
    /// names, when `kt` is one: a recursive struct's `τ?` field links a tagged record.
    pub(crate) fn linked_tag_syn(&self, kt: i32) -> Option<u32> {
        if self.first_pass || kt <= 0 || !crate::data::linked_tag_enabled() {
            return None;
        }
        let kt = u16::try_from(kt).ok()?;
        if !self.database.type_name(kt).starts_with("__nullable<") {
            return None;
        }
        (0..self.data.definitions()).find(|&d| {
            self.data.def(d).known_type() == kt && self.data.def(d).name.starts_with("__nullable<")
        })
    }

    /// `@C182`, C18 step 5b — a `&` link local re-pointed at a LINKED tagged field
    /// (`cur = &n; …; cur = &cur.next`, the first bind naming a variable): the link names the
    /// `S?` the field holds, so it is given the payload when the tag says present and null when
    /// absent — never the tagged record itself, whose bytes are not an `S`.
    pub(crate) fn link_repoint_through_tag(&mut self, code: &mut Value, to: &Value) {
        let Value::Var(v) = *to.unspan() else {
            return;
        };
        if !matches!(self.vars.tp(v).base(), Type::RefVar(_)) {
            return;
        }
        let Value::Set(sv, rhs) = code else {
            return;
        };
        if *sv != v {
            return;
        }
        let Some(syn) = self.linked_tag_read(rhs) else {
            return;
        };
        let src = Type::Enum(syn, true, crate::data::Deps::none()).with_deps_of(self.vars.tp(v));
        let read = self.emit_nullable_slot_read(syn, (**rhs).clone(), &src);
        **rhs = read;
    }

    /// `@C182`, C18 step 5b — the LINKED tagged field read a value read through its tag came
    /// from ([`Self::emit_nullable_slot_read`] over `OpRefFromChildRec(OpGetField(…))`): the
    /// place the value is, for a site that wants the place rather than what it holds (a `&`
    /// argument).  `None` for any other value.
    pub(crate) fn tag_read_place(&self, val: &Value) -> Option<Value> {
        let slot = self.tag_read_slot(val)?;
        self.linked_tag_read(&slot).map(|_| slot)
    }

    /// The tagged slot a value read through its tag ([`Self::emit_nullable_slot_read`]) reads:
    /// a link variable or a field read, as it was before the read.
    pub(crate) fn tag_read_slot(&self, val: &Value) -> Option<Value> {
        let slot = match val.unspan() {
            Value::If(_, t, _) => match t.unspan() {
                Value::Call(g, ga) if self.data.def(*g).name() == "OpGetField" => {
                    ga.first()?.clone()
                }
                _ => return None,
            },
            Value::Block(bl) if bl.name == "nullable_slot_read" => {
                match bl.operators.first()?.unspan() {
                    Value::Set(_, rhs) => (**rhs).clone(),
                    _ => return None,
                }
            }
            _ => return None,
        };
        Some(slot)
    }

    /// `@C182`, C18 step 5b — the `__nullable<τ>` whose tagged record `val` is, when `val` reads
    /// a LINKED tagged field as it stands (`OpRefFromChildRec(OpGetField(…, kt))`).
    /// `@C182`, C18 step 5b — the record a value of a LINKED tagged child is: its payload,
    /// read through the tag (`nullref` when absent); any other value as it is.  A reference
    /// stored to such a child names that record, never the wrapper around it.
    pub(crate) fn linked_payload_of(&mut self, val: Value, tp: &Type) -> Value {
        match self.linked_tag_read(&val) {
            Some(syn) => self.emit_nullable_slot_read(syn, val, tp),
            None => val,
        }
    }

    pub(crate) fn linked_tag_read(&self, val: &Value) -> Option<u32> {
        let Value::Call(r, a) = val.unspan() else {
            return None;
        };
        if self.data.def(*r).name() != "OpRefFromChildRec" {
            return None;
        }
        let Value::Call(g, ga) = a.first()?.unspan() else {
            return None;
        };
        if self.data.def(*g).name() != "OpGetField" {
            return None;
        }
        match ga.get(2).map(Value::unspan) {
            Some(Value::Int(kt)) => self.linked_tag_syn(*kt),
            _ => None,
        }
    }

    /// `@C182`, C18 step 5b — a whole write of `val` into the LINKED tagged field `field` (its
    /// link names a `__nullable<τ>` record, content row `kt`).  A value already in the tagged
    /// form (a `Some` literal) and a `null` take `OpSetChildRec` as they are.  A dense `τ` is
    /// wrapped: when it is null the child is released; when it is the payload of the child
    /// the field already holds (`t.left = insert(t.left, k)` handing its argument back) nothing
    /// moves; otherwise a `Some` record is built from it and copied in, which keeps the write
    /// right when the value lies inside the child it replaces (`t.left = t.left!.left`).
    pub(crate) fn linked_tag_set(
        &mut self,
        field: &Value,
        kt: i32,
        syn: u32,
        val: &Value,
    ) -> Value {
        let k = Value::Int(kt);
        if self.is_null_source(val) {
            self.note_slot_nulled(field);
            let null = self.cl("OpNullRefSentinel", &[]);
            return self.cl("OpSetChildRec", &[field.clone(), null, k]);
        }
        if let Value::Block(bl) = val.unspan()
            && matches!(bl.result.base(), Type::Enum(e, true, _) if *e == syn)
        {
            if let Some(demoted) = self.place_demote_tagged(field, kt, syn, bl) {
                return demoted;
            }
            if let Some(built) = self.tagged_literal_in_child(field, kt, bl) {
                return built;
            }
            return self.cl("OpSetChildRec", &[field.clone(), val.clone(), k]);
        }
        // A tagged record already named (a literal's field value bound first): copied as it is,
        // its tag included.
        if let Value::Var(v) = val.unspan()
            && matches!(self.vars.tp(*v).base(), Type::Enum(e, true, _) if *e == syn)
        {
            return self.cl("OpSetChildRec", &[field.clone(), val.clone(), k]);
        }
        if let Some(done) = self.linked_tag_move_or_build(field, kt, syn, val) {
            return done;
        }
        // Another linked field read whole (`t.left = t.left!.right`): the value is that field's
        // tagged record, absent or present, and is copied as it is.
        if self.linked_tag_read(val) == Some(syn) {
            return self.cl("OpSetChildRec", &[field.clone(), val.clone(), k]);
        }
        let Some(struct_d) = self.nullable_payload_struct(syn) else {
            return self.cl("OpSetChildRec", &[field.clone(), val.clone(), k]);
        };
        let some_d = self.data.variant_of(syn, "Some");
        let some_kt = self.data.def(some_d).known_type();
        let struct_kt = self.data.def(struct_d).known_type();
        if some_d == u32::MAX || some_kt == u16::MAX || struct_kt == u16::MAX {
            return self.cl("OpSetChildRec", &[field.clone(), val.clone(), k]);
        }
        let payload_pos = i32::from(self.database.position(some_kt, "payload"));
        // The stash, as a tagged slot's write names its source (`emit_nullable_slot_write`):
        // a projection's stash views its root, a call's owns the call's store.
        // `@FR-B-OutOfLine` — a call that may answer its argument (`t.left = insert(t.left, k)`)
        // is bound as a BORROW, never copied at the bind: the write is a no-op where the call
        // answered the field's own payload, and a store the callee minted is copied once and
        // released (`Parser::write_back_call`'s rule, for the tagged link).
        let written_back = self.write_back_borrow(field, val);
        let src_tp = Type::Reference(struct_d, Deps::none());
        let src = match written_back {
            Some((r, _, _)) => r,
            None => self.vars.work_refs(&src_tp, &mut self.lexer),
        };
        let wrap = self
            .vars
            .work_refs(&Type::Enum(syn, true, Deps::none()), &mut self.lexer);
        if src == u16::MAX || wrap == u16::MAX {
            return self.cl("OpSetChildRec", &[field.clone(), val.clone(), k]);
        }
        if written_back.is_none() && !stash_view_dep_off() {
            self.stash_views(src, val);
        }
        let null = self.cl("OpNullRefSentinel", &[]);
        let release = self.cl("OpSetChildRec", &[field.clone(), null, k.clone()]);
        let child = self.cl("OpRefFromChildRec", std::slice::from_ref(field));
        let held = self.cl(
            "OpGetField",
            &[
                child,
                Value::Int(payload_pos),
                Value::Int(i32::from(struct_kt)),
            ],
        );
        let same = self.cl("OpEqRef", &[Value::Var(src), held]);
        let mut build = vec![
            v_set(wrap, Value::Null),
            self.cl(
                "OpDatabase",
                &[Value::Var(wrap), Value::Int(i32::from(some_kt))],
            ),
        ];
        build.extend(self.build_some_present(some_d, Value::Var(wrap), Value::Var(src)));
        build.push(self.cl("OpSetChildRec", &[field.clone(), Value::Var(wrap), k]));
        let is_null = self.cl("OpRefIsNull", &[Value::Var(src)]);
        let mut ops = vec![
            v_set(src, val.clone()),
            v_if(
                is_null,
                release,
                v_if(
                    same,
                    Value::Null,
                    v_block(build, Type::Void, "linked_tag_some"),
                ),
            ),
        ];
        if let Some((r, buf, host)) = written_back {
            let distinct = self.cl("OpDistinctStore", &[Value::Var(r), Value::Var(host)]);
            let free = self.cl("OpFreeRefIfDistinct", &[Value::Var(r), Value::Var(buf)]);
            ops.push(v_if(distinct, free, Value::Null));
        }
        v_block(ops, Type::Void, "linked_tag_set")
    }

    /// @PLN25 E2a.5 / loft#896 — emit "this `__nullable<S>` slot is ABSENT" against `to`, the
    /// slot's own `OpGetField`/element ref.
    ///
    /// A nullable struct field or vector element is the synthetic enum stored INLINE, so
    /// absence is discriminant `0` — not the `store_nr` null sentinel a real DbRef uses, since
    /// an inline slot has no DbRef of its own. Emitting a `copy_ref` here instead produces
    /// `OpCopyRecord(null, dest, …)`, which is a silent no-op on the interpreter and does not
    /// compile at all on native (`OpCopyRecord(cell, (), …)` — `()` where a `DbRef` is
    /// expected). The inline form of `== null` reads this same discriminant
    /// (`operators.rs::enum_null`), which is what makes the write and the test agree.
    ///
    /// A present `Some` carrying a heap payload (text, nested vector) is released FIRST via
    /// `OpClearKeyed` → `remove_claims`; without it the old payload leaks until the host store
    /// dies. That op reads the discriminant, so it is for a slot that HOLDS a value — an
    /// assignment's.  A slot the construction just minted holds none (its bytes are not zero
    /// by any promise) and takes the fresh form of [`Self::emit_nullable_slot_write`].
    pub(crate) fn build_nullable_set_null(&mut self, syn: u32, to: Value) -> Value {
        let set_null = self.cl(
            "OpSetEnum",
            &[to.clone(), Value::Int(0), Value::Enum(0, u16::MAX)],
        );
        let kt = self.data.def(syn).known_type();
        if !self.first_pass && kt != u16::MAX {
            let free = self.cl("OpClearKeyed", &[to, Value::Int(i32::from(kt))]);
            return v_block(vec![free, set_null], Type::Void, "nullable_elem_set_null");
        }
        set_null
    }
}

/// `LOFT_NO_STASH_VIEW_DEP=1` (STORE_RECORDS.md § The checks): a nullable slot write's stash of
/// a projection is typed as an owner — the re-free the store records must then report.
fn stash_view_dep_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_STASH_VIEW_DEP").is_some())
}

/// `LOFT_NO_SLOT_READ_VIEW=1` (STORE_RECORDS.md § The checks): a tagged-slot read off a call's
/// record is typed as an owner of that record — the re-free the store records must then report.
fn slot_read_view_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_SLOT_READ_VIEW").is_some())
}

impl Parser {
    /// `@FR-R-Demote`'s PLACE clause over a linked tagged field (`@C182`):
    /// `h.next = Node { …, next: h.next }`.  The literal arrives as its `Some` record `tmp` built
    /// in a store of its own, its fields written into `tmp`'s payload and the place's own
    /// wrapper linked into its `g` field.  Built so, both links copy what the place holds.
    /// Instead the literal is written into the wrapper the place holds: given one, marked
    /// present, where the place is empty or absent; where it is present, its payload first
    /// moves into a fresh wrapper of the same store, which becomes the payload's own `g`.
    /// Nothing the place holds is copied.  `None` — the copy stands — for any other shape:
    /// a literal that reads the place's root anywhere else, or names `tmp` other than as
    /// the root of a payload write.
    fn place_demote_tagged(
        &mut self,
        field: &Value,
        kt: i32,
        syn: u32,
        bl: &crate::data::Block,
    ) -> Option<Value> {
        if self.first_pass || !crate::keys::demote_enabled() {
            return None;
        }
        let struct_d = self.nullable_payload_struct(syn)?;
        let some_d = self.data.variant_of(syn, "Some");
        if some_d == u32::MAX {
            return None;
        }
        let some_kt = self.data.def(some_d).known_type();
        let skt = self.data.def(struct_d).known_type();
        if some_kt == u16::MAX || skt == u16::MAX {
            return None;
        }
        let pp = i32::from(self.database.position(some_kt, "payload"));
        let skt = i32::from(skt);
        let literal = self.tagged_place_literal(field, pp, bl)?;
        let wview = Type::Enum(syn, true, crate::data::Deps::frame1(literal.host));
        let wrap = self.demote_local("demote_wrap", &wview);
        let k = Value::Int(kt);
        let sk = Value::Int(skt);
        let read = self.cl("OpRefFromChildRec", std::slice::from_ref(field));
        let claim = self.cl("OpChildRec", &[field.clone(), k.clone()]);
        let is_null = self.cl("OpRefIsNull", &[Value::Var(wrap)]);
        let given = v_if(is_null, v_set(wrap, claim), Value::Null);
        let tag = self.cl("OpGetEnum", &[Value::Var(wrap), Value::Int(0)]);
        let tag = self.cl("OpConvIntFromEnum", &[tag]);
        let absent = self.cl("OpEqInt", &[tag, Value::Int(0)]);
        let clear = self.cl("OpClearKeyed", &[Value::Var(wrap), k.clone()]);
        let fresh = vec![clear, self.mark_present(wrap)];
        // The present payload moves into a fresh wrapper of the same store, which the payload's
        // `g` (zeroed by the move) then names.
        let payload = self.cl(
            "OpGetField",
            &[Value::Var(wrap), Value::Int(pp), sk.clone()],
        );
        let demote = self.demote_payload(payload, literal.g_off, &k, &sk, pp, &wview);
        let mut list = vec![
            v_set(wrap, read),
            given,
            v_if(
                absent,
                v_block(fresh, Type::Void, "demote_place_fresh"),
                v_block(demote, Type::Void, "demote_place"),
            ),
        ];
        list.extend(literal.writes.iter().map(|wr| {
            let mut c = wr.clone();
            rename_var(&mut c, literal.tmp, wrap);
            c
        }));
        crate::rewrite_census::fired("R-Demote/place", 1);
        Some(v_block(list, Type::Void, "demote_place_write"))
    }

    /// The demote of [`Self::place_demote_tagged`]'s present payload: one `OpDemoteRec` of the
    /// payload into a fresh tagged record its `g` field names; under `LOFT_NO_DIRECT_DEMOTE=1`
    /// that record is placed, marked present, filled and adopted op by op.
    fn demote_payload(
        &mut self,
        payload: Value,
        g_off: i32,
        k: &Value,
        sk: &Value,
        pp: i32,
        wview: &Type,
    ) -> Vec<Value> {
        if crate::parser::objects::direct_demote() {
            return vec![self.cl(
                "OpDemoteRec",
                &[
                    payload,
                    Value::Int(g_off),
                    sk.clone(),
                    k.clone(),
                    Value::Int(pp),
                ],
            )];
        }
        let child = self.demote_local("demote_child", wview);
        let place = self.cl("OpPlaceRecord", &[payload.clone(), k.clone()]);
        let child_payload = self.cl(
            "OpGetField",
            &[Value::Var(child), Value::Int(pp), sk.clone()],
        );
        let out = self.cl("OpMoveField", &[payload.clone(), child_payload, sk.clone()]);
        let g = self.cl("OpGetField", &[payload, Value::Int(g_off), k.clone()]);
        let adopt = self.cl("OpAdoptChildRec", &[g, Value::Var(child), k.clone()]);
        vec![v_set(child, place), self.mark_present(child), out, adopt]
    }

    /// The literal [`Self::place_demote_tagged`] rewrites, read off its `Some` record: the
    /// record `tmp`, the offset of the field that links the place's own wrapper, the other
    /// writes (each rooted at `tmp`'s payload `OpGetField(tmp, pp, _)`) and the place's root.
    /// `None` for any other shape.
    fn tagged_place_literal(
        &self,
        field: &Value,
        pp: i32,
        bl: &crate::data::Block,
    ) -> Option<TaggedPlaceLiteral> {
        let ops: Vec<&Value> = bl.operators.iter().map(Value::unspan).collect();
        let last = ops.len().checked_sub(1)?;
        if last < 3 {
            return None;
        }
        let at_db =
            usize::from(matches!(ops[0], Value::Set(_, v) if matches!(v.unspan(), Value::Null)));
        let Value::Call(db, dargs) = ops[at_db] else {
            return None;
        };
        let Some(Value::Var(tmp)) = dargs.first().map(Value::unspan) else {
            return None;
        };
        let tmp = *tmp;
        if self.data.def(*db).name() != "OpDatabase" || ops[last] != &Value::Var(tmp) {
            return None;
        }
        let set_child = self.data.def_nr("OpSetChildRec");
        let get_field = self.data.def_nr("OpGetField");
        let set_enum = self.data.def_nr("OpSetEnum");
        let from_child = self.data.def_nr("OpRefFromChildRec");
        let payload_of_tmp = |v: &Value| {
            matches!(v.unspan(), Value::Call(gf, ga) if *gf == get_field
                && ga.len() == 3
                && ga[0].unspan() == &Value::Var(tmp)
                && ga[1].unspan() == &Value::Int(pp))
        };
        // The literal's field writes, an `Insert` group flattened.
        let mut body: Vec<&Value> = Vec::new();
        for op in &ops[at_db + 1..last] {
            match op {
                Value::Insert(group) => body.extend(group.iter().map(Value::unspan)),
                other => body.push(other),
            }
        }
        let mut g_off: Option<i32> = None;
        let mut writes: Vec<Value> = Vec::new();
        for op in &body {
            if let Value::Call(d, args) = op {
                // the tag the literal sets: the rewrite sets it itself
                if *d == set_enum && args.first().map(Value::unspan) == Some(&Value::Var(tmp)) {
                    continue;
                }
                // the one link of the place's own wrapper into the payload's `g`
                if *d == set_child
                    && args.len() == 3
                    && matches!(args[1].unspan(), Value::Call(rf, ra) if *rf == from_child
                        && ra.first().map(Value::unspan) == Some(field.unspan()))
                    && let Value::Call(gf, ga) = args[0].unspan()
                    && *gf == get_field
                    && ga.first().is_some_and(payload_of_tmp)
                    && let Some(Value::Int(off)) = ga.get(1).map(Value::unspan)
                    && g_off.is_none()
                {
                    g_off = Some(*off);
                    continue;
                }
            }
            writes.push((*op).clone());
        }
        let g_off = g_off?;
        let mut roots: Vec<u16> = Vec::new();
        field.walk(&mut |nd| {
            if let Value::Var(v) = nd {
                roots.push(*v);
            }
        });
        let host = *roots.first()?;
        // No write reads the place's root, and every mention of `tmp` roots a payload write.
        fn bare(v: &Value, tmp: u16, ok: &dyn Fn(&Value) -> bool) -> bool {
            if ok(v) {
                return false;
            }
            if v.names_var_here(tmp) {
                return true;
            }
            let mut hit = false;
            v.for_each_child(&mut |c| hit |= bare(c, tmp, ok));
            hit
        }
        for wr in &writes {
            if roots.iter().any(|v| wr.reads_var(*v)) || bare(wr, tmp, &payload_of_tmp) {
                return None;
            }
        }
        Some(TaggedPlaceLiteral {
            tmp,
            g_off,
            writes,
            host,
        })
    }

    /// `@FR-R-InPlaceLiteral` for a linked tagged field (`@C182`) — the `Some` literal `bl`
    /// written whole into `field` is built IN the wrapper the field holds
    /// (`OpChildRecInPlace`: the present wrapper reset, its number kept, or a fresh one),
    /// where it was built in a store of its own and copied in.  Only for a literal whose field
    /// values read no record and no collection: the wrapper is reset before they are
    /// evaluated.  `LOFT_NO_CHILD_LITERAL=1` keeps the copy.
    fn tagged_literal_in_child(
        &mut self,
        field: &Value,
        kt: i32,
        bl: &crate::data::Block,
    ) -> Option<Value> {
        if self.first_pass || kt <= 0 || !crate::parser::members::child_literal_enabled() {
            return None;
        }
        if bl.name != "NullableSome" {
            return None;
        }
        let Some(Value::Var(w)) = bl.operators.last().map(Value::unspan) else {
            return None;
        };
        let w = *w;
        let db = self.data.def_nr("OpDatabase");
        let at = bl.operators.iter().position(|op| {
            matches!(op.unspan(), Value::Call(d, a) if *d == db
                && matches!(a.first().map(Value::unspan), Some(Value::Var(x)) if *x == w))
        })?;
        let mut plain = true;
        for op in &bl.operators {
            op.walk(&mut |nd| {
                if let Value::Var(x) = nd
                    && *x != w
                {
                    let tp = self.vars.tp(*x);
                    if !(crate::data::is_scalar(tp) || matches!(tp.base(), Type::Text(_))) {
                        plain = false;
                    }
                }
                if let Value::Block(b) = nd
                    && (b.name == "Object" || b.name == "NullableSome")
                {
                    plain = false;
                }
            });
        }
        if !plain {
            return None;
        }
        let claim = self.cl("OpChildRecInPlace", &[field.clone(), Value::Int(kt)]);
        let last = bl.operators.len() - 1;
        let ops: Vec<Value> = bl
            .operators
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != last)
            .map(|(i, op)| {
                if i == at {
                    v_set(w, claim.clone())
                } else {
                    op.clone()
                }
            })
            .collect();
        self.vars.set_skip_free(w);
        crate::rewrite_census::fired("R-InPlaceLiteral/child", 1);
        Some(Value::Insert(ops))
    }

    /// The two forms of [`Self::linked_tag_set`] that copy nothing: `@FR-B-OutOfLine`'s MOVE
    /// over the wrapper — a child read rooted at the field's own child (`cur = cur.left`
    /// through a link, `t.left = t.left!.right`), whole or read back through a slot read,
    /// installs that child's wrapper by its number — and a `Some` literal wrapped and read
    /// back (`cur = Tree { … }` through a `&Tree?` link), built in the field's wrapper.
    fn linked_tag_move_or_build(
        &mut self,
        field: &Value,
        kt: i32,
        syn: u32,
        val: &Value,
    ) -> Option<Value> {
        let whole = (self.linked_tag_read(val) == Some(syn)).then_some(val);
        if let Some(src) = whole.or_else(|| Self::slot_read_source(val))
            && let Some(moved) = self.move_child(field, kt, src)
        {
            return Some(moved);
        }
        let lit = Self::slot_read_of_literal(val)?;
        self.tagged_literal_in_child(field, kt, &lit)
    }

    /// The value a tagged slot read unwraps: `{ x = <src>; if tag(x) … payload(x) else
    /// sentinel }` answers `src`.
    fn slot_read_source(val: &Value) -> Option<&Value> {
        let Value::Block(rd) = val.unspan() else {
            return None;
        };
        if rd.name != "nullable_slot_read" || rd.operators.len() != 2 {
            return None;
        }
        match rd.operators[0].unspan() {
            Value::Set(_, src) => Some(src),
            _ => None,
        }
    }

    /// The `Some` literal a tagged slot read reads back: `{ x = NullableSome{…}; if tag(x) …
    /// payload(x) else sentinel }`, the literal's wrap undone at once.
    fn slot_read_of_literal(val: &Value) -> Option<crate::data::Block> {
        let Value::Block(rd) = val.unspan() else {
            return None;
        };
        if rd.name != "nullable_slot_read" || rd.operators.len() != 2 {
            return None;
        }
        let Value::Set(_, src) = rd.operators[0].unspan() else {
            return None;
        };
        match src.unspan() {
            Value::Block(lit) if lit.name == "NullableSome" => Some((**lit).clone()),
            _ => None,
        }
    }

    /// A compiler local of the demote that borrows: it views `h`'s store and frees nothing.
    fn demote_local(&mut self, name: &str, tp: &Type) -> u16 {
        let v = self.create_unique(name, tp);
        self.vars.defined(v);
        self.vars.set_skip_free(v);
        v
    }

    /// `OpSetEnum(v, 0, Some)`: a tagged record marked present.
    fn mark_present(&mut self, v: u16) -> Value {
        self.cl(
            "OpSetEnum",
            &[Value::Var(v), Value::Int(0), Value::Enum(2, u16::MAX)],
        )
    }
}

/// What [`Parser::tagged_place_literal`] reads off a literal written into a linked field.
struct TaggedPlaceLiteral {
    tmp: u16,
    g_off: i32,
    writes: Vec<Value>,
    host: u16,
}

/// `v` with every `Var(from)` renamed `to`.
fn rename_var(v: &mut Value, from: u16, to: u16) {
    if let Value::Var(x) = v
        && *x == from
    {
        *x = to;
        return;
    }
    v.for_each_child_mut(&mut |c| rename_var(c, from, to));
}
