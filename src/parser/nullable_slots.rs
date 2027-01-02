// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! A nullable struct in a SLOT (`__nullable<S>`, `@FR-L-Null-Which`): the tagged spelling a
//! slot stores, the dense-or-absent value it reads back as, and the writes that mark it
//! present or absent.

use super::{Deps, Parser, Type, Value, v_block, v_if, v_set};

/// The variable that holds the record each arm of a joined value ends in, pushed to `out`: the
/// variable itself, or the one a field or element read ends at (a literal built as a tagged slot
/// is read back out of its temp).  `false` when an arm ends in anything else, such as a call,
/// whose record nothing here names a holder for.
fn arm_holders(value: &Value, data: &crate::data::Data, out: &mut Vec<u16>) -> bool {
    match value.unspan() {
        Value::Var(v) => {
            out.push(*v);
            true
        }
        Value::If(_, t, e) => arm_holders(t, data, out) && arm_holders(e, data, out),
        Value::Block(b) => b
            .operators
            .last()
            .is_some_and(|v| arm_holders(v, data, out)),
        Value::Insert(ops) => ops.last().is_some_and(|v| arm_holders(v, data, out)),
        // A captured record is held by the closure record it is read through.
        Value::Call(d, args)
            if crate::use_analysis::is_projection_op(data, *d)
                || data.def(*d).name() == "OpGetDbRef" =>
        {
            args.first().is_some_and(|v| arm_holders(v, data, out))
        }
        // The absent arm of a slot read through its tag is no record, so nobody holds one.
        Value::Call(d, _) => data.def(*d).name() == "OpNullRefSentinel",
        _ => false,
    }
}

/// Does an arm of the joined `value` read a part of a record, which the value then views?
fn reads_a_part(value: &Value, data: &crate::data::Data) -> bool {
    match value.unspan() {
        Value::If(_, t, e) => reads_a_part(t, data) || reads_a_part(e, data),
        Value::Block(b) => b.operators.last().is_some_and(|v| reads_a_part(v, data)),
        Value::Insert(ops) => ops.last().is_some_and(|v| reads_a_part(v, data)),
        Value::Call(d, args) => {
            !args.is_empty()
                && (crate::use_analysis::is_projection_op(data, *d)
                    || data.def(*d).name() == "OpGetDbRef")
        }
        _ => false,
    }
}

/// Does an arm of the joined `value` build a record literal?
fn builds_a_record(value: &Value) -> bool {
    match value.unspan() {
        Value::If(_, t, e) => builds_a_record(t) || builds_a_record(e),
        Value::Block(b) if matches!(b.name, "ncc" | "ncr") => false,
        Value::Block(b) => b.name == "Object" || b.operators.last().is_some_and(builds_a_record),
        Value::Insert(ops) => ops.last().is_some_and(builds_a_record),
        _ => false,
    }
}

/// How [`Parser::name_discharged_arms`] names the arms of one choice.
#[allow(clippy::struct_excessive_bools)] // four answers about one choice, each asked apart
struct ArmNaming {
    /// The type of each name.
    held: Type,
    /// The value goes into a slot, which takes a copy.
    copied: bool,
    /// An arm hands on a record that somebody else holds.
    lends: bool,
    /// An arm builds a record in a buffer of the frame, and the local has another bind.
    beside_literal: bool,
    /// The local the value is bound to has another bind.
    rebound: bool,
}

/// The closure record behind each arm of a branch that is a captured record read whole.
fn captured_arms(value: &Value, data: &crate::data::Data, out: &mut Vec<u16>) {
    match value.unspan() {
        Value::If(_, t, e) => {
            captured_arms(t, data, out);
            captured_arms(e, data, out);
        }
        Value::Block(b) => {
            if let Some(last) = b.operators.last() {
                captured_arms(last, data, out);
            }
        }
        Value::Insert(ops) => {
            if let Some(last) = ops.last() {
                captured_arms(last, data, out);
            }
        }
        other => {
            if let Some((holder, _)) = crate::use_analysis::captured_place(data, other)
                && !out.contains(&holder)
            {
                out.push(holder);
            }
        }
    }
}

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
        // `@FR-H-Move` — a member of the temporary a tuple is converted through is a read with
        // nothing to run twice, and it names the record the write takes over: named by a stash, the
        // converted tuple's record kept its own release beside the slot's (loft#3524).  A tuple of
        // the program keeps the stash, which takes the member whichever arm of the write runs.
        if !self.first_pass
            && matches!(value.unspan(), Value::TupleGet(t, _) if {
                let name = self.vars.name(*t);
                name.starts_with("__tret_") || name.starts_with("__tconv_")
            })
            && !self.data.on_size_cycle(struct_d)
        {
            return vec![self.nullable_slot_write_of(syn, slot_ref, &value, fresh)];
        }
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
        let mut list = Vec::with_capacity(3);
        let mut value = value;
        self.name_discharged_arms(&mut value, &src_tp, true, true);
        let value = self.name_coalesced(value, &src_tp, &mut list);
        list.push(v_set(src_var, value));
        list.push(self.nullable_slot_write_from(syn, slot_ref, src_var, fresh));
        list
    }

    /// `@FR-L-Null-Which` — does `value` hold `S?` as the slot `__nullable<S>` stores it, tag
    /// first?  It is copied whole; read as a record, its tag would be the first field.
    pub(super) fn in_slot_form(&self, syn: u32, value: &Value) -> bool {
        let tp = match value.unspan() {
            Value::Var(v) => self.vars.tp(*v),
            Value::Block(bl) => &bl.result,
            Value::Call(d, _) => self.data.def(*d).returned(),
            _ => return false,
        };
        matches!(tp.base(), Type::Enum(s, true, _) if *s == syn)
    }

    /// `@FR-O-Complete`, `@FR-H-Move` — an arm of a choice that ends in a `??` or a `!` whose record
    /// lies in a temporary of its own (`if c { d } else { find(k)! }`) names that record first, as
    /// `{ f = find(k)!; f }` does, and the choice hands on the name.  The temporary stayed the
    /// owner otherwise, beside an arm that only lends, and the record was released twice or by
    /// nobody (loft#3349, loft#3356).  Where no arm lends, the local owns what each of them made; a
    /// `!` beside a literal is named too where the local is bound again, as the temporary it tested
    /// kept its release there.
    /// A `??` whose default is a local lends on one path only, so it is named where the local it is
    /// bound to has another store to release (`rebound`).  One whose default is a part of a record
    /// stays as it is, since a name would copy the part.  A choice that is `copied` into a slot names
    /// every one of them.  Answers the temporaries the names took over from.
    /// `LOFT_NO_ARM_JOIN_NAME=1` names none.
    pub(super) fn name_discharged_arms(
        &mut self,
        value: &mut Value,
        tp: &Type,
        copied: bool,
        rebound: bool,
    ) -> Vec<u16> {
        let mut taken = Vec::new();
        if self.first_pass
            || !matches!(tp.base(), Type::Reference(_, _) | Type::Enum(_, true, _))
            || crate::env_once!(std::env::var_os("LOFT_NO_ARM_JOIN_NAME").is_some())
        {
            return taken;
        }
        let naming = ArmNaming {
            held: tp.base().without_deps(),
            copied,
            lends: copied || self.an_arm_lends(value),
            beside_literal: rebound && builds_a_record(value),
            // Beside a part, the local views and a witness holds what it owns.
            rebound: rebound && !reads_a_part(value, &self.data),
        };
        self.name_discharged_arm(value, &naming, false, &mut taken);
        taken
    }

    /// Does an arm of the choice `value` hand on a record that somebody else holds: a local, or a
    /// part of a record?
    fn an_arm_lends(&self, value: &Value) -> bool {
        match value.unspan() {
            Value::If(_, t, e) => self.an_arm_lends(t) || self.an_arm_lends(e),
            Value::Block(b) => b.operators.last().is_some_and(|v| self.an_arm_lends(v)),
            Value::Insert(ops) => ops.last().is_some_and(|v| self.an_arm_lends(v)),
            Value::Var(v) => !self.vars.is_compiler_generated(*v),
            other => reads_a_part(other, &self.data),
        }
    }

    fn name_discharged_arm(
        &mut self,
        value: &mut Value,
        naming: &ArmNaming,
        in_arm: bool,
        taken: &mut Vec<u16>,
    ) {
        match value.unspan_mut() {
            Value::If(_, t, e) => {
                self.name_discharged_arm(t, naming, true, taken);
                self.name_discharged_arm(e, naming, true, taken);
            }
            Value::Block(bl) if matches!(bl.name, "ncc" | "ncr") => {
                if in_arm
                    && (naming.lends || naming.beside_literal && bl.name == "ncr")
                    && let Some(tail) = bl.operators.last()
                    && let Some(holders) = self.holders_to_name(tail, naming)
                {
                    let name = self.create_unique("_arm_answer", &naming.held);
                    self.vars.defined(name);
                    // A name of the program to every pass after: its arm is its scope.
                    self.vars.mark_user_named(name);
                    let bind = v_set(name, std::mem::replace(value, Value::Null));
                    self.bind_moves_owned_join(&bind);
                    let held = naming.held.clone();
                    *value = v_block(vec![bind, Value::Var(name)], held, "arm answer");
                    taken.extend(holders);
                }
            }
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last_mut() {
                    self.name_discharged_arm(last, naming, in_arm, taken);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    self.name_discharged_arm(last, naming, in_arm, taken);
                }
            }
            _ => {}
        }
    }

    /// The temporaries a name takes over from in an arm that ends in `tail`, or `None` where the
    /// arm keeps its form.
    fn holders_to_name(&self, tail: &Value, naming: &ArmNaming) -> Option<Vec<u16>> {
        let mut holders = Vec::new();
        if !arm_holders(tail, &self.data, &mut holders)
            || (!naming.copied && reads_a_part(tail, &self.data))
        {
            return None;
        }
        let own = |h: u16| {
            h < self.vars.count() && self.vars.is_compiler_generated(h) && self.vars.owns_store(h)
        };
        if !own(*holders.first()?) {
            return None;
        }
        let all = holders.len();
        holders.retain(|&h| own(h));
        (holders.len() == all || naming.copied || naming.rebound).then_some(holders)
    }

    /// `@FR-O-Complete` — a `??` hands on the record of the arm it took, and each arm's record
    /// has its holder already: the subject's place, or the temp the default was built in.  Bound
    /// straight into the owning stash, a fresh default was released by both.  So the choice is
    /// named first, as a view of every holder, and the stash copies from the name, as it does
    /// from a local of the author's (`y = a ?? mk(); s.f = y`).  The copy stays: the source may
    /// lie in the slot under another name, and the slot is cleared before it is written.
    ///
    /// A branch with an arm that is a captured record is named the same way, as a view of the
    /// closure record: the scope pass gives each arm that makes a value its owner beside it.
    /// A branch over the frame's own places needs no name, since the stash copies those.
    ///
    /// Every other value comes back as it was, and so does a `??` with an arm that ends in no
    /// variable: nothing here says who holds that one.  `LOFT_NO_COALESCE_NAME=1` binds all of
    /// them straight.
    fn name_coalesced(&mut self, value: Value, tp: &Type, list: &mut Vec<Value>) -> Value {
        let mut holders = Vec::new();
        let named = match value.unspan() {
            Value::Block(bl) if bl.name == "ncc" => bl
                .operators
                .last()
                .is_some_and(|tail| arm_holders(tail, &self.data, &mut holders)),
            // A template types `v[i]!` without the borrow its concrete twin has; the name the
            // `!` tested says it.
            Value::Block(bl) if bl.name == "ncr" && bl.result.depend().is_empty() => {
                if let Some(Value::Var(v)) = bl.operators.last().map(Value::unspan)
                    && !self.vars.tp(*v).depend().is_empty()
                {
                    holders.push(*v);
                }
                !holders.is_empty()
            }
            Value::If(..) | Value::Block(..) => {
                captured_arms(&value, &self.data, &mut holders);
                !holders.is_empty()
            }
            _ => false,
        };
        if self.first_pass
            || !named
            || crate::env_once!(std::env::var_os("LOFT_NO_COALESCE_NAME").is_some())
        {
            return value;
        }
        // `@FR-H-Move` — where every holder is a temporary the choice made its value in (`may() ?? mk()`),
        // and the value has a hook to run, the name takes the value over, as a local of the
        // author's does (`y = may() ?? mk(); s.f = y`): a view of it would leave the hook with the
        // holder too.
        let takes = crate::keys::child_write_moves()
            && self.data.type_owns_droppable_anywhere(tp)
            && holders.iter().all(|&h| {
                h < self.vars.count()
                    && self.vars.is_compiler_generated(h)
                    && self.vars.owns_store(h)
            });
        let name = if takes {
            self.vars.unique("_chosen", tp, &mut self.lexer)
        } else {
            self.vars.work_refs(tp, &mut self.lexer)
        };
        if name == u16::MAX {
            return value;
        }
        if takes {
            list.push(v_set(name, value));
            // Each holder names the record the name took over, or nothing: it lets go of it.
            for h in holders {
                list.push(self.cl("OpInitRefSentinel", &[Value::Var(h)]));
            }
            return Value::Var(name);
        }
        for h in holders {
            if h < self.vars.count() {
                self.vars.depend(name, h);
            }
        }
        list.push(v_set(name, value));
        Value::Var(name)
    }

    /// `@FR-H-Move` — a literal for a `T?` slot is built as the slot's own record, tag and payload
    /// (`NullableSome`).  Where the payload is taken out of that record again — an arm of a choice, a
    /// slot whose payload has a home of its own (`Data::payload_has_home`) — the literal is built as the
    /// plain record it is instead: the write then moves that record, where a payload read out of the
    /// wrapper stayed the wrapper's to release as well (and ran its hook there).  `false`, and `value`
    /// untouched, for anything else.  `LOFT_PLAIN_LITERAL_HOOKS_ONLY=1` does so only for a type with a hook.
    fn plain_literal(&mut self, value: &mut Value, syn: u32) -> bool {
        let Some(struct_d) = self.nullable_payload_struct(syn) else {
            return false;
        };
        let owner = Type::Reference(struct_d, crate::data::Deps::none());
        let Value::Block(bl) = value.unspan_mut() else {
            return false;
        };
        let Some((Value::Var(wrapper), body)) =
            bl.operators.split_last().map(|(l, b)| (l.unspan(), b))
        else {
            return false;
        };
        if !crate::keys::child_write_moves()
            || bl.name != "NullableSome"
            || (!self.data.type_owns_droppable_anywhere(&owner)
                && crate::env_once!(std::env::var_os("LOFT_PLAIN_LITERAL_HOOKS_ONLY").is_some()))
            || body.len() < 3
        {
            return false;
        }
        let wrapper = *wrapper;
        let kt = i32::from(self.data.def(struct_d).known_type());
        // The body stands behind the claim of the wrapper and its tag; where the payload is a record of
        // its own, behind the claim of that one too.
        let mut rest = body[3..].to_vec();
        let claimed = match rest.first().map(Value::unspan) {
            Some(Value::Set(c, rhs))
                if matches!(rhs.unspan(), Value::Call(d, _)
                    if self.data.def(*d).name() == "OpChildRecInPlace") =>
            {
                Some(*c)
            }
            _ => None,
        };
        let held = claimed.unwrap_or(wrapper);
        if claimed.is_some() {
            rest.remove(0);
        } else {
            // No record holds itself in place, so a field of `w` of this type is the payload.
            let get_field = self.data.def_nr("OpGetField");
            for op in &mut rest {
                op.map_nodes(&mut |n| {
                    if let Value::Call(d, args) = n.unspan()
                        && *d == get_field
                        && matches!(args[0].unspan(), Value::Var(w) if *w == wrapper)
                        && matches!(args[2].unspan(), Value::Int(t) if *t == kt)
                    {
                        *n = Value::Var(wrapper);
                    }
                });
            }
        }
        rest.retain(|op| !matches!(op.unspan(), Value::Var(_)));
        self.vars.set_type(held, owner);
        self.vars.clear_skip_free(held);
        bl.operators = vec![
            v_set(held, Value::Null),
            self.cl("OpDatabase", &[Value::Var(held), Value::Int(kt)]),
        ];
        bl.operators.append(&mut rest);
        bl.operators.push(Value::Var(held));
        bl.name = "Object";
        bl.result = Type::Reference(struct_d, crate::data::Deps::frame1(held));
        true
    }

    /// `@FR-B-View` — a stash `src` of `val` views what `val` views: the root of a projection
    /// (`a.1`, `s.h`), or what the tag read of a slot says it views (`c7 = c7.right`, and a
    /// literal wrapped as the slot's record and read back, `w = I { … }` through `w = &p.inner`).
    /// Typed as an owner, the stash was freed at the scope's end beside the root's own release
    /// (`@FR-H-FreeTwice`), and the store records read its bind as a copy left to leak.
    pub(super) fn stash_views(&mut self, src: u16, val: &Value) {
        if let Some(root) = crate::use_analysis::projection_root(val, &self.data)
            && root < self.vars.count()
        {
            self.vars.depend(src, root);
        } else if let Value::Block(bl) = val.unspan()
            && matches!(bl.name, "tuple_member_copy" | "tuple_member_move")
        {
            // A tuple's member stands in a holder of its own, which the block ends in and which
            // releases it.
            if let Some(Value::Var(holder)) = bl.operators.last().map(Value::unspan) {
                self.vars.depend(src, *holder);
            }
        } else if let Value::If(_, present, _) = val.unspan()
            && crate::keys::child_write_moves()
            && let Value::Call(d, _) = present.unspan()
            && self.data.def(*d).name() == "OpRefFromChildRec"
            && let Some(root) = crate::use_analysis::projection_container_var(&self.data, present)
            && root < self.vars.count()
        {
            // A slot read through its tag, whose payload is a record of its own.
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
        self.nullable_slot_write_of(syn, slot_ref, &Value::Var(src_var), fresh)
    }

    /// The same from a source that is READ more than once: a variable or a tuple's member.
    fn nullable_slot_write_of(
        &mut self,
        syn: u32,
        slot_ref: &Value,
        source: &Value,
        fresh: bool,
    ) -> Value {
        if let Some((mut steps, held)) = self.held_slot(syn, slot_ref) {
            steps.push(self.nullable_slot_write_of(syn, &held, source, fresh));
            return Value::Insert(steps);
        }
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
        let mut some = self.build_some_present(some_d, slot_ref.clone(), source.clone());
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
        let is_null = self.cl("OpRefIsNull", std::slice::from_ref(source));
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

    /// Is a value typed `have` a tagged `__nullable<S>` slot meeting exactly the dense `want`?
    pub(crate) fn tagged_for_dense(&self, have: &Type, want: &Type) -> bool {
        self.tagged_pointer_type(have)
            .is_some_and(|(_, pointer)| pointer.base().is_equal(want))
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
        // A choice (an `if`, a `match`) between slots is read at the arm it takes, so each arm is
        // a place read where it stands.  Named whole, a lambda's second pass made a buffer its
        // first had not (loft#3229).
        if !matches!(code.unspan(), Value::Return(_) | Value::Drop(_))
            && Self::tail_terminal_is_branch(code)
        {
            self.read_arm_through_tag(code, tp);
            return true;
        }
        // `@FR-N-Guard` — a variable that views the slot (a `for` over a `vector<S?>`) and that a
        // guard proved present reads as `S`, as a variable holding the pointer does.  The read
        // still asks the tag: an assert's proof may be false under `--production`.
        let proven = matches!(code.unspan(), Value::Var(v) if self.narrowed_non_null.contains(v));
        *code = self.emit_nullable_slot_read(syn, code.clone(), tp);
        let pointer = Self::slot_view_type(code, pointer);
        *tp = if proven {
            pointer.base().clone()
        } else {
            pointer
        };
        true
    }

    /// The type of the slot read `read`, whose declared type is `pointer`: `@FR-B-View` — a read
    /// that names the slot's holder first answers a view of that local, so a binding of it borrows
    /// the holder.  Typed without it, the binding was freed as an owner of its own, behind a
    /// run-time test of the two stores.
    pub(super) fn slot_view_type(read: &Value, pointer: Type) -> Type {
        match read.unspan() {
            Value::Block(b)
                if b.name == "nullable_slot_read"
                    && pointer.depend().is_empty()
                    && !b.result.depend().is_empty() =>
            {
                b.result.clone()
            }
            _ => pointer,
        }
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
        mut slot_ref: Value,
        src_tp: &Type,
    ) -> Value {
        let Some(struct_d) = self.nullable_payload_struct(syn) else {
            return slot_ref;
        };
        if !self.first_pass && self.plain_literal(&mut slot_ref, syn) {
            return slot_ref;
        }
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
        // The view borrows the store `named` holds: with no deps of its own source to inherit
        // (a literal, a block), it names `named`, so a consumer that keeps it — `==`'s
        // temporary of a value struct — borrows rather than frees what the slot's owner frees.
        let result_tp = if src_tp.depend().is_empty() {
            Type::Optional(Box::new(Type::Reference(
                struct_d,
                crate::data::Deps::frame1(named),
            )))
        } else {
            result_tp
        };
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

    /// The absence test of a slot read, as the tag of the read: the slot's word alone where it
    /// has one.  In a place that is not there the word is null and the value's own read answers
    /// null, so the two arms agree and the place needs no question of its own.
    fn slot_word_test(&mut self, slot: &Value, tp: &Type) -> Option<Value> {
        let Some((base, fld)) = self.inline_slot_word(slot) else {
            return self.null_test(slot.clone(), tp, false);
        };
        let word = self.cl("OpGetInt4", &[base, fld]);
        Some(self.cl("OpEqInt", &[word, Value::Int(0)]))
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
            let Some(absent) = self.slot_word_test(code, tp) else {
                return false;
            };
            let null = self.cl("OpNullRefSentinel", &[]);
            // `@FR-E-Report` — the tag's read of the slot reports, the value's is silent.
            let mut value = code.clone();
            super::report_once::silence_all(&self.data, &mut value);
            *code = v_if(absent, null, value);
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
        let Some(absent) = self.slot_word_test(&slot, tp) else {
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
        mut for_payload: Value,
        payload_pos: i32,
        struct_d: u32,
    ) -> Value {
        let struct_kt = self.data.def(struct_d).known_type();
        let disc = self.cl("OpGetEnum", &[for_tag, Value::Int(0)]);
        let as_int = self.cl("OpConvIntFromEnum", &[disc]);
        let is_absent = self.cl("OpEqInt", &[as_int, Value::Int(0)]);
        let present = self.cl("OpNot", &[is_absent]);
        // `@FR-E-Report` — the tag's read of the slot reports, the payload's is silent.
        super::report_once::silence_all(&self.data, &mut for_payload);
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
            && self.data.loft_defined(*c)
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
            // The third: a field of an OPEN instance (`Parser::TV_FIELD`), which each monomorph
            // lowers to the `OpGetField` above.  A `τ?` of a record may be read through its
            // tag there (`lower_open_field`), which is no bare projection, so it stays named.
            Value::Block(bl) if bl.name == Self::TV_FIELD => {
                (!matches!(bl.result, Type::Optional(_))
                    || matches!(bl.result.base(), Type::Vector(..))
                    || crate::data::is_keyed(bl.result.base()))
                    && bl
                        .operators
                        .get(2)
                        .is_some_and(|r| Self::is_repeatable_place(data, r))
            }
            // `@FR-L-CapHeap` — a capture is read out of the closure record at a fixed offset:
            // the lambda's name for the value, as a variable is the frame's.
            Value::Call(d, args) if data.def(*d).name() == "OpGetDbRef" => {
                matches!(args.as_slice(), [rec, at]
                    if matches!(rec.unspan(), Value::Var(_)) && matches!(at.unspan(), Value::Int(_)))
            }
            // The base must be a place, and every other operand — the index, a field's
            // position — free to compute again: `v[step(c)]` is no place to repeat, since each
            // evaluation calls `step` and reads another element (`(E-Once)`, P5-D6).
            Value::Call(d, args) => {
                crate::use_analysis::is_projection_op(data, *d)
                    && args
                        .first()
                        .is_some_and(|a| Self::is_repeatable_place(data, a))
                    && args[1..].iter().all(|a| Self::reads_only_value(data, a))
            }
            _ => false,
        }
    }

    /// Does computing `v` again give the same value and change nothing?  No `Set`, no user
    /// function (which may write or answer differently each time), no call through a fn-ref,
    /// and only the operators that read ([`crate::pure_reuse::reads_only`]).  The fallback is
    /// `true` for every leaf — a literal, a variable — since reading one twice reads it once.
    pub(super) fn reads_only_value(data: &crate::data::Data, v: &Value) -> bool {
        !v.any_node(&mut |n| match n {
            Value::Set(..) | Value::CallRef(..) | Value::Yield(_) | Value::Parallel(_) => true,
            Value::Call(d, _) => {
                (*d as usize) >= data.definitions.len() || {
                    let name = data.def(*d).name();
                    !name.starts_with("Op") || !crate::pure_reuse::reads_only(name)
                }
            }
            _ => false,
        })
    }

    /// Do the members of a tuple literal other than `idx` only read, so that `(a, b).1` may be `b`
    /// alone?  One that calls, writes or mints a record is made before the member is read.
    pub(super) fn other_members_only_read(&self, members: &[Value], idx: usize) -> bool {
        members
            .iter()
            .enumerate()
            .all(|(i, m)| i == idx || Self::reads_only_value(&self.data, m))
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
    /// `@FR-B-Ref-Uniform`, `@FR-C-Ref`, `@FR-L-Null-Tag`: `S?` (`Optional(Reference(S))`), a
    /// bare `S`, a `&S` or `&S?` link, and a bare `null` all answer yes; the tagged enum
    /// itself answers NO, because such a value is already in the slot's own form and wrapping
    /// it a second time would bury the real discriminant one payload deep.
    pub(crate) fn needs_nullable_wrap(&self, syn: u32, src_tp: &Type) -> bool {
        let Some(struct_d) = self.nullable_payload_struct(syn) else {
            return false;
        };
        match src_tp.peel_link() {
            Type::Reference(src_d, _) => *src_d == struct_d,
            Type::Null => true,
            _ => false,
        }
    }

    /// `@FR-E-Once` — a slot's write names its place once per step: the clear, the tag, the
    /// payload.  Repeated, a place whose address runs code (`v[next(c)] = x`, `at(h) = null`) would
    /// run it again for each step and could reach another slot.  An index that runs code is taken
    /// into a temp ([`Self::lift_index_temps`]); where the code stands elsewhere, the slot is bound
    /// to a view and every step goes through that.  The temp comes first because a view bound
    /// through an index that may write the vector reads a copy of it (`copy_written_vector_operands`).
    /// Answers the statements that go ahead of the write, and the slot as the steps name it;
    /// `None`: the place reads the same however often it is named.
    fn held_slot(&mut self, syn: u32, slot: &Value) -> Option<(Vec<Value>, Value)> {
        if self.first_pass
            || !self.addressing_has_effects(slot)
            || crate::env_once!(std::env::var_os("LOFT_NO_HELD_SLOT").is_some())
        {
            return None;
        }
        let mut place = slot.clone();
        if let Some(sets) = self.lift_index_temps(&mut place)
            && !sets.is_empty()
        {
            return Some((sets, place));
        }
        let tp = Type::Enum(syn, true, crate::data::Deps::none());
        let held = self.vars.work_refs_p2(&tp, &mut self.lexer);
        self.vars.mark_inline_ref(held);
        self.vars.set_skip_free(held);
        Some((vec![v_set(held, slot.clone())], Value::Var(held)))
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
        if let Some((mut steps, held)) = self.held_slot(syn, &to) {
            steps.push(self.build_nullable_set_null(syn, held));
            return Value::Insert(steps);
        }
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
