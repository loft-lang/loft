// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

use super::left_values::IN_JOIN;
use super::{
    AmpHead, Data, IntegerSpec, Level, OPERATORS, Parser, Position, Type, VOID_LEFT_OPERATORS,
    Value, diagnostic_format, rename, to_default, v_block, v_if, v_set,
};
pub(crate) use crate::variables::VecKey;

// Operator parsing and type dispatch.

/// An integer literal at the width the value needs: `Value::Int` carries an `i32`, so a
/// bound outside that range (a `u32` maximum, say) must be emitted as `Value::Long` or it
/// wraps into a nonsensical guard.  Both are `Type::Integer` at rest, so the choice is
/// invisible downstream.
fn int_literal(n: i64) -> Value {
    i32::try_from(n).map_or(Value::Long(n), Value::Int)
}

impl Parser {
    /// `@FR-H-Drop`, binding.md B-Copy — does `code` project a member straight out
    /// of a struct-literal temp (`Q { g: G { … } }.g`)?  The literal's block delivers its record
    /// into a work-ref that releases it whole; a member bound out of it is a member of a
    /// container (heap.md H-Copy-Refuse lists `mk().h`), so the bind COPIES it — the terminal
    /// wrap below, typed without deps on both passes.  Left an alias, the binding adopted the
    /// literal's record as its own and the binding and the work-ref each freed the store.  A
    /// call result needs none of this: it is lifted into a local first, so its member binds as
    /// a view of that local.  A member that owns a droppable takes the wrap already; a bind of
    /// it is then refused by the lease census (`lease::literal_member_root`).
    fn projects_a_literal_temp(&self, code: &Value) -> bool {
        crate::keys::literal_member_copy()
            && matches!(code.unspan(), Value::Call(pd, args)
                if self.data.def(*pd).name() == "OpGetField"
                    && matches!(args.first().map(Value::unspan),
                        Some(Value::Block(bl)) if bl.name == "Object"))
    }

    /// `@FR-B-View`, `@FR-H-FreeTwice` — a member read straight out of a record no variable names
    /// (`mk(1)!.s`, `(if c { mk(1)! } else { B { … } }).s`) is read out of a work-ref that holds
    /// the record, as the written-out `w = mk(1)!; w.s` is, and borrows it.  The record's own
    /// temporaries end in the scopes that made them; typed as an owner, the bound member released
    /// the store its temporary releases too, or read it after that release.  Answers the work-ref.
    ///
    /// A call's answer needs none of this (the scope pass lifts it into a local), nor does a
    /// `??`, whose temporary is the statement's (`Scopes::ncc_statement_scope`).  A record member
    /// of a literal is copied out ([`Self::projects_a_literal_temp`]), and one that owns a
    /// droppable is a lease (`@FR-H-Lease`), which its own arms decide.
    /// `LOFT_NO_TEMP_MEMBER_HOLD=1` leaves every one an owner.
    fn hold_member_of_temp(
        &mut self,
        code: &mut Value,
        holder: &Type,
        member: &Type,
    ) -> Option<u16> {
        if !crate::data::is_dbref(member.base())
            || !member.depend().is_empty()
            || crate::env_once!(std::env::var_os("LOFT_NO_TEMP_MEMBER_HOLD").is_some())
        {
            return None;
        }
        let Type::Reference(rec, held) = holder.base() else {
            return None;
        };
        if !held.is_empty() || self.data.owns_droppable(*rec) {
            return None;
        }
        let record_member = matches!(member.base(), Type::Reference(_, _));
        // (In a template the read of an open record's field is a block, lowered per instance.)
        let read_from = match code.unspan() {
            Value::Call(pd, args) if self.data.def(*pd).name() == "OpGetField" => args.first(),
            Value::Block(bl) if bl.name == Self::TV_FIELD => bl.operators.get(2),
            _ => None,
        };
        if !read_from.is_some_and(|a| match a.unspan() {
            Value::If(..) => true,
            Value::Block(bl) => match bl.name {
                "Object" => !record_member,
                // (`tv…`: a place or a value the instance decides.)
                name => name != "ncc" && !name.starts_with("inline ref") && !name.starts_with("tv"),
            },
            _ => false,
        }) {
            return None;
        }
        self.hold_projected(code, holder)
    }

    /// `@FR-B-Copy`, `@FR-H-FreeTwice` — a collection member read out of a call's answer
    /// (`x = mk(2).v`), bound to a local that another `=` binds too, a `+=` adds to or a closure
    /// captures.  Bound once and only read, the local views the lifted answer; otherwise it has no
    /// one lift to view, and released the store each lift releases.  So it is lowered as the
    /// spelling that names the record, `t = mk(2); x = t.v`: the call is bound to a work-ref ahead
    /// of the statement (`held_record`) and the member is copied out of it.  Pass 1 counts the binds
    /// and the adds.
    pub(crate) fn name_rebound_record(&mut self, local: u16, code: &mut Value, member: &mut Type) {
        let site = (self.context, local);
        if self.first_pass {
            *self.collection_binds.entry(site).or_insert(0) += 1;
        }
        if !self.has_no_one_lift(local)
            || !crate::data::is_collection(member.base())
            || crate::env_once!(std::env::var_os("LOFT_NO_REBOUND_MEMBER_COPY").is_some())
        {
            return;
        }
        // A closure cannot share a part of a value that has no name where another bind gives the
        // local a value too (`@FR-L-CapOwn`, `scopes::loop_captures`): that refusal reads the bind
        // as it was written, so a part of a part is not named for such a local.
        let shared = self.captured_vars.contains(&site)
            && self.collection_binds.get(&site).is_some_and(|&n| n > 1);
        if let Some((w, held)) = self.name_read_record(code, false, !shared) {
            *member = member.with_deps(&crate::data::Deps::frame1(w));
            self.held_record = Some(held);
        }
    }

    /// Is `local` bound by more than one `=` or `+=`, or captured?  Then no one call's lifted
    /// answer is the store it views.
    pub(crate) fn has_no_one_lift(&self, local: u16) -> bool {
        self.collection_binds
            .get(&(self.context, local))
            .is_some_and(|&n| n > 1)
            || self.vars.is_captured(local)
    }

    /// The arms of a value branch that read a collection member out of a call's answer: each reads
    /// it out of a record the arm names first, as [`Self::name_rebound_record`] does for a
    /// statement.  Pass 2 only.
    pub(crate) fn name_arm_records(&mut self, arm: &mut Value) {
        match arm {
            Value::Span(b) => self.name_arm_records(&mut b.1),
            Value::If(_, t, f) => {
                self.name_arm_records(t);
                self.name_arm_records(f);
            }
            Value::Block(bl) if bl.name != Self::TV_FIELD => {
                if let Some(last) = bl.operators.last_mut() {
                    self.name_arm_records(last);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    self.name_arm_records(last);
                }
            }
            tail => {
                if let Some((_, held)) = self.name_read_record(tail, true, true) {
                    let read = std::mem::replace(tail, Value::Null);
                    *tail = Value::Insert(vec![held, read]);
                }
            }
        }
    }

    /// Let the member read `code` read a work-ref in place of the call's answer it projects:
    /// the work-ref and the bind that fills it, or `None` where `code` is no such read.  `parts`
    /// asks for a member of a member too.
    fn name_read_record(
        &mut self,
        code: &mut Value,
        pass2: bool,
        parts: bool,
    ) -> Option<(u16, Value)> {
        let member = self.data.def_nr("OpGetField");
        let mut read = code;
        while let Value::Span(spanned) = read {
            read = &mut spanned.1;
        }
        let Value::Call(pd, args) = read else {
            return None;
        };
        if *pd != member {
            return None;
        }
        // A member of a member lies in the record at the bottom, at the sum of their places.  The
        // read stays as it was written where that record is not one to name.
        let mut from = args.first()?;
        let mut added = 0;
        while parts
            && matches!(args.get(1), Some(Value::Int(_)))
            && let Value::Call(inner, below) = from.unspan()
            && *inner == member
            && let [record, Value::Int(at), ..] = below.as_slice()
        {
            added += *at;
            from = record;
        }
        let (w, held) = match from.unspan() {
            Value::Call(fd, _)
                if self.data.loft_defined(*fd)
                    && !self.data.def(*fd).returned_ref
                    && matches!(self.data.def(*fd).returned().base(), Type::Reference(_, _)) =>
            {
                let holder = self.data.def(*fd).returned().without_deps();
                let w = if pass2 {
                    self.vars.work_refs_p2(&holder, &mut self.lexer)
                } else {
                    self.vars.work_refs(&holder, &mut self.lexer)
                };
                (w, v_set(w, from.clone()))
            }
            // A member of a discharge or a choice is held already (`hold_member_of_temp`).
            Value::Block(bl) if bl.name == "inline ref" => match bl.operators.as_slice() {
                [Value::Set(w, record), Value::Var(tail)] if w == tail => {
                    (*w, v_set(*w, (**record).clone()))
                }
                _ => return None,
            },
            // A part of a part (`mk(2).s.v`) is copied into a work-ref of its own.
            Value::Block(bl) if parts && bl.name == "inline ref copy" => {
                match bl.operators.split_last() {
                    Some((Value::Var(w), made)) => (*w, Value::Insert(made.to_vec())),
                    _ => return None,
                }
            }
            _ => return None,
        };
        if let Some(Value::Int(at)) = args.get_mut(1) {
            *at += added;
        }
        args[0] = Value::Var(w);
        Some((w, held))
    }

    /// Is `v` a local of the program that pass 1 renamed onto the return buffer?  It is a parameter
    /// by slot on pass 2, and every bind of it is still a copy (`@FR-B-Copy`): pass 1 renamed it
    /// because it is.  `LOFT_NO_BUFFER_MEMBER_COPY=1` answers no, and such a local views a store
    /// this frame releases.
    pub(crate) fn is_renamed_return_buffer(&self, v: u16) -> bool {
        self.return_buffer().is_some_and(|(_, buffer)| buffer == v)
            && !crate::env_once!(std::env::var_os("LOFT_NO_BUFFER_MEMBER_COPY").is_some())
    }

    /// Read the member `code` projects out of a work-ref that holds the projected record.
    fn hold_projected(&mut self, code: &mut Value, holder: &Type) -> Option<u16> {
        let mut read = code;
        while let Value::Span(spanned) = read {
            read = &mut spanned.1;
        }
        let slot = match read {
            Value::Call(_, args) => &mut args[0],
            Value::Block(bl) if bl.name == Self::TV_FIELD => &mut bl.operators[2],
            _ => return None,
        };
        let holder = holder.base().clone();
        let w = self.vars.work_refs(&holder, &mut self.lexer);
        self.vars.mark_inline_ref(w);
        let record = std::mem::replace(slot, Value::Null);
        *slot = v_block(
            vec![v_set(w, record), Value::Var(w)],
            holder.with_deps(&crate::data::Deps::frame1(w)),
            "inline ref",
        );
        Some(w)
    }

    /// `@FR-H-Elide` / @PLN163 P6 — a READ THROUGH a member of a call result as a VIEW: when `proj`
    /// projects a member (of type `d_nr`, owning a droppable) straight out of a user function's
    /// fresh record, bind that record to a work-ref that adopts it and read the member where it
    /// lives, answering the view block and its type.  The record is released once, whole, at the
    /// work-ref's scope end.  Copying the member out instead made a second structure nobody wrote,
    /// whose release had to be handed from the record to the copy.  `None` for any other shape,
    /// which keeps whatever lowering it had.  Asked for a projection a chain reads on
    /// (`mk_s(130).h.id`) and for one handed to a call as an argument (`take(mk().h)`) — an
    /// argument binds without copying (`@FR-F-ParamHeap`); never for one BOUND to a name, which is a
    /// written copy the rules refuse or lease.  A member of a struct-literal temp
    /// (`take(O { … }.h)`) is read through the work-ref the literal already delivers into.
    pub(crate) fn call_member_view(&mut self, proj: &Value, d_nr: u32) -> Option<(Value, Type)> {
        if self.first_pass {
            return None;
        }
        // A member that holds a closure is one such: a copy of it would share what the closure
        // owns, and both releases would free it (`@FR-L-CapOwn`).
        let droppable = self.data.owns_droppable(d_nr)
            || self.type_carries_closure(&Type::Reference(d_nr, crate::data::Deps::none()));
        let Value::Call(pd, pargs) = proj.unspan() else {
            return None;
        };
        if !matches!(
            self.data.def(*pd).name(),
            "OpGetField" | "OpGetVector" | "OpVectorRef"
        ) {
            return None;
        }
        // A member of a STRUCT-LITERAL temp (`take(O { h: H { … } }.h)`) is the
        // same shape one step earlier: the literal's block already delivers its record into a
        // work-ref that owns it and releases it, whole, at that work-ref's scope end (the block's
        // type names it).  So the member is read where it lives, through that owner, and the
        // copy that made a second `H` — released by the copy AND by the literal's cascade — is
        // not made (`@FR-H-Drop`, `@FR-H-Lease`: one structure, one release).  A member that owns
        // no droppable is read the same way: only a BIND copies it out
        // (`projects_a_literal_temp`), so handing it on stays the alias it always was.
        if let Some(Value::Block(bl)) = pargs.first().map(Value::unspan)
            && bl.name == "Object"
            && (if droppable {
                crate::keys::literal_member_view()
            } else {
                crate::keys::literal_member_copy()
            })
            && let Type::Reference(_, deps) = bl.result.base()
            && !deps.is_empty()
        {
            let tp = Type::Reference(d_nr, deps.clone());
            return Some((Value::Call(*pd, pargs.clone()), tp));
        }
        if !droppable {
            return None;
        }
        // A member of a `!`-unwrapped call (`mk(b)!.h`): the `ncr` block binds the call's answer
        // to a temp of its own, released where the statement's block ends, before the read.  The
        // temp becomes the holder, so the record lives until the holder's end; the absence test
        // still runs before the member is read.  `LOFT_NO_UNWRAP_MEMBER_VIEW=1` keeps the copy.
        if let Some(Value::Block(bl)) = pargs.first().map(Value::unspan)
            && bl.name == "ncr"
            && let [Value::Set(tmp, rhs), _, tail] = bl.operators.as_slice()
            && matches!(tail.unspan(), Value::Var(t) if t == tmp)
            && let Value::Call(fd, _) = rhs.unspan()
            && let Some(rec) = self.fresh_call_record(*fd)
            && !crate::keys::unwrap_member_view_off()
        {
            let (pd, tmp) = (*pd, *tmp);
            let mut pargs = pargs.clone();
            let holder = self.vars.work_refs_p2(
                &Type::Reference(rec, crate::data::Deps::none()),
                &mut self.lexer,
            );
            self.vars.mark_inline_ref(holder);
            crate::parser::collections::rename_var(&mut pargs[0], tmp, holder);
            let tp = Type::Reference(d_nr, crate::data::Deps::frame1(holder));
            return Some((
                v_block(vec![Value::Call(pd, pargs)], tp.clone(), "inline ref view"),
                tp,
            ));
        }
        // A NULLABLE record (`-> S?`) read without `!` keeps the copy: that lowering tests for
        // absence before it reads the member, and a view would project out of a record that may
        // not exist.
        let rec = match pargs.first().map(Value::unspan) {
            // A FRESH record (`fresh_call_record`): a returned local, delivered through the
            // callee's hidden return buffer, is as fresh as a literal tail's.  Copying its member
            // out instead released the member twice.
            Some(Value::Call(fd, _))
                if !matches!(self.data.def(*fd).returned(), Type::Optional(_)) =>
            {
                self.fresh_call_record(*fd)?
            }
            // A function value answers a record of its own (loft#2984).
            Some(call) if crate::keys::binds_in_arms() => {
                match self.vars.tp(call.value_call()?).base() {
                    Type::Function(_, ret, _, consts)
                        if !consts.ret_ref() && !matches!(ret.as_ref(), Type::Optional(_)) =>
                    {
                        match ret.base() {
                            Type::Reference(rec, _) => *rec,
                            _ => return None,
                        }
                    }
                    _ => return None,
                }
            }
            _ => return None,
        };
        let pd = *pd;
        let mut pargs = pargs.clone();
        // The holder owns the fresh record, so it carries no deps; a pass-2-only site, so the
        // pass-2 sequence (`work_refs_p2`, loft#848), and its name is an owner's, not a
        // buffer's, so the bind adopts the store the callee minted
        // (`binds_the_callees_minted_store`) instead of copying it out and back.
        let holder = self.vars.work_refs_p2(
            &Type::Reference(rec, crate::data::Deps::none()),
            &mut self.lexer,
        );
        self.vars.mark_inline_ref(holder);
        let call = std::mem::replace(&mut pargs[0], Value::Var(holder));
        let tp = Type::Reference(d_nr, crate::data::Deps::frame1(holder));
        Some((
            v_block(
                vec![v_set(holder, call), Value::Call(pd, pargs)],
                tp.clone(),
                "inline ref view",
            ),
            tp,
        ))
    }

    /// The record a call to user function `fd` answers FRESH — present or absent (`-> S?`), its
    /// deps naming no parameter, at most the callee's hidden return buffer, which a returned
    /// local is delivered through: the caller's own store (`@FR-H-Elide`).  `None` for an
    /// operator, a non-record answer, or one that borrows a parameter.
    fn fresh_call_record(&self, fd: u32) -> Option<u32> {
        let def = self.data.def(fd);
        if def.name().starts_with("Op") {
            return None;
        }
        // `LOFT_NO_BUFFER_MEMBER_VIEW=1` admits the literal tail's empty deps only.
        let buffer = if crate::keys::buffer_member_view_off() {
            None
        } else {
            def.hidden_return_buffer_attr()
                .and_then(|a| u16::try_from(a).ok())
        };
        match def.returned().base() {
            Type::Reference(rec, rd)
                if rd
                    .entries()
                    .all(|e| matches!(e, crate::data::DepEntry::Attr(a) if Some(a) == buffer)) =>
            {
                Some(*rec)
            }
            _ => None,
        }
    }

    /// Whether a DIRECT write (`nr = …` / `nr += …`) with operator `op` to binding
    /// `nr` must be rejected.
    ///
    /// Enforces @FR-Const-Bind and @FR-Const-Value — the two axes of the const model —
    /// for the case where the write TARGET is the bare variable.  @FR-Const-ScalarCollapse
    /// falls out of it: a by-value scalar has no interior distinct from its binding, so
    /// both axes reject and either spelling freezes it fully.  @FR-Const-Compose is the
    /// two axes together, and needs no arm of its own: each rejects its own operation.
    ///
    /// The two const axes reject opposite operations:
    /// - **binding-const** (`const x`, prefix): the slot is write-once — reject a
    ///   rebind (`=`); allow contents mutation (`+=`).
    /// - **value-const** (`p: const T`, type-qualifier): the value is read-only —
    ///   reject contents mutation (`+=`); allow a rebind (`=`) that re-points the slot.
    ///
    /// This guards only writes whose target IS the bare variable.  A mutation through
    /// a value-const binding — `p.x = …`, `p[i] = …` — has no `Value::Var` target and
    /// is caught by `validate_write`'s base-resolution instead.
    /// (Phase 1 of the const model, doc/claude/plans/40-const-fields/const-model.md.)
    pub(crate) fn const_write_blocked(&self, nr: u16, op: &str) -> bool {
        if self.first_pass || nr == u16::MAX {
            return false;
        }
        // The declaration's own initialising bind (`x: const T = …`) sets the value.
        if op == "=" && nr == self.declaring_const {
            return false;
        }
        // (A bind after the block of a `const` name is another variable's, `@FR-B-Scope`.)
        if op == "=" && self.bind_after_end.is_some_and(|(v, _)| v == nr) {
            return false;
        }
        // `@FR-I-LoopWord` — a loop word is a look at the loop's state: no write reaches it.
        if self.vars.is_loop_word(nr) {
            return true;
        }
        let binding = self.vars.is_const_binding(nr);
        let value = self.vars.is_value_const(nr);
        if !binding && !value {
            return false;
        }
        // Rule 1 — scalar collapse: a by-value scalar (integer/float/…/character) has no
        // contents distinct from its binding, so `+=` rewrites the whole value exactly
        // as `=` does.  Both axes therefore make it FULLY immutable (reject `=` AND `+=`).
        // A `&`-reference binding writes THROUGH to its referent, so a value-const `&`
        // param (`& const T`) has no local rebind either — every write mutates the
        // referent — and is likewise fully blocked.
        // `is_scalar` is the one home for which types collapse — the plain enum among them.
        let collapses = crate::data::is_scalar(self.vars.var_type(nr))
            || matches!(self.vars.var_type(nr).base(), Type::RefVar(_));
        // binding-const rejects a rebind (`=`); value-const rejects contents mutation
        // (`+=`) while allowing a `=` rebind that re-points the slot.  Under collapse both
        // reject everything.
        let binding_blocks = binding && (op == "=" || collapses);
        let value_blocks = value && (op != "=" || collapses);
        binding_blocks || value_blocks
    }

    /// Reject a write that `const` forbids on `nr`, reporting against the binding the
    /// SOURCE names.
    ///
    /// The one home for the const question on the assignment path: [`Parser::parse_assign_op_inner`]
    /// calls it before it picks a lowering route, because the answer is a property of the
    /// binding and not of the route.  Held inside a route, the guard is only as complete as
    /// that route's target-shape test, and the shapes it declines fall through unchecked.
    pub(crate) fn guard_const_write(&mut self, nr: u16, op: &str) {
        if !self.const_write_blocked(nr, op) || self.binder_assign_refused(nr, op) {
            return;
        }
        self.report_const_write(nr);
    }

    /// The refusal of a write through `nr` that `const` forbids — the one wording both write
    /// guards (`guard_const_write`, `validate_write`) report.
    ///
    /// A VIEW of a value-const value (`@FR-Const-Value`, `mark_const_view`) says so and names the value:
    /// the author wrote `const` on that, not on the view, and "const variable 'f'" would point at
    /// a declaration that does not exist.
    pub(crate) fn report_const_write(&mut self, nr: u16) {
        if self.vars.is_loop_word(nr) {
            self.refuse_loop_word_write(nr);
            return;
        }
        // `@FR-Const-Foreign` — a binding of foreign data, or a view of one: the author wrote no
        // `const`, so this is asked before the view wording below.
        if self.foreign_bound.contains(&(self.context, nr)) {
            let name = self.vars.written_name(nr).to_string();
            diagnostic!(
                self.lexer,
                Level::Error,
                "Cannot modify '{name}': it holds read-only data the program does not own (a \
                 mapped file or a library's buffer) — copy it first (`w = {name}`, a bind copies) \
                 and write the copy"
            );
            return;
        }
        if let Some(place) = self.const_views.get(&(self.context, nr)).cloned() {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Cannot modify '{}': it is a view of {place}, whose value is read-only; remove \
                 'const' there, or copy what you change into a local",
                self.vars.written_name(nr)
            );
            return;
        }
        // `const_report_var` — see loft#1250: a const text argument is promoted to a
        // `__tp_` local, and the promoted local is not marked an argument, so reporting
        // against it demotes "const parameter" to "const variable".
        let report = self.vars.const_report_var(nr);
        // `@FR-Op-Const` (@C205) — the author wrote no `const`: the operator's operand is read-only.
        if self.const_operands.contains(&(self.context, report)) {
            let name = self.vars.name(report).to_string();
            diagnostic!(
                self.lexer,
                Level::Error,
                "Cannot modify '{name}': an operator's operands are read-only — bind a copy \
                 (`r = {name}`), write the copy and answer it"
            );
            return;
        }
        diagnostic!(
            self.lexer,
            Level::Error,
            "Cannot modify {} '{}'; remove 'const' or use a local copy",
            self.const_noun(report),
            self.vars.name(report)
        );
    }

    /// `@FR-I-LoopWord` — the refusal of a write to a loop word, by `=`, a `&` argument or a `&`
    /// bind: the word is a value the loop answers, not a place the program holds.
    pub(crate) fn refuse_loop_word_write(&mut self, nr: u16) {
        let word = self.loop_word_spelling(nr);
        self.refuse_loop_word(&word);
    }

    /// The one wording of `@FR-I-LoopWord`'s refusal, for the loop word `word` as written.
    pub(crate) fn refuse_loop_word(&mut self, word: &str) {
        diagnostic!(
            self.lexer,
            Level::Error,
            "`{word}` is the loop's own state, read and never written: it takes no `=`, no `&` \
             argument and no `&` link — copy it into a local of your own (`i = {word}`); to jump \
             through a vector, walk it with `while` and an index you keep"
        );
    }

    /// The loop word behind `nr` as a program writes it: the binding number of a second loop of
    /// one name is dropped (`i#1#index` → `i#index`), and a text loop's position, whose local
    /// keeps its older name, reads `#after`.
    pub(crate) fn loop_word_spelling(&self, nr: u16) -> String {
        let name = self.vars.name(nr);
        let (base, word) = name.rsplit_once('#').unwrap_or((name, ""));
        let base = base.rsplit_once('#').map_or(base, |(b, n)| {
            if n.bytes().all(|c| c.is_ascii_digit()) {
                b
            } else {
                base
            }
        });
        let word = if word == "next" { "after" } else { word };
        format!("{base}#{word}")
    }

    /// The appends a text compound `place += code` makes on its work text `var_nr` — the
    /// one spelling the getter place, the deferred field place, a tuple's text and a closure's
    /// text share.
    pub(super) fn text_append_ops(&mut self, code: &Value, tp: &Type, var_nr: u16) -> Vec<Value> {
        if let Value::Insert(cd) = code {
            cd.clone()
        } else if Self::appends_rendering(tp) {
            self.append_rendering(var_nr, tp, code)
        } else if *tp == Type::Character {
            vec![self.cl("OpAppendCharacter", &[Value::Var(var_nr), code.clone()])]
        } else {
            vec![self.cl("OpAppendText", &[Value::Var(var_nr), code.clone()])]
        }
    }

    pub(crate) fn assign_text(
        &mut self,
        code: &mut Value,
        tp: &Type,
        to: &Value,
        op: &str,
        var_nr: u16,
    ) {
        // The const guard is `parse_assign_op_inner`'s, run before it routed here.
        // A text field of a generic struct (`Parser::TV_FIELD`, deferred to each monomorph)
        // is a place too: its compound reads into the work text and writes it back through
        // the deferred field write, as a plain field's does through `OpSetText`.  Without it
        // the append ran on a work text nothing had read or would write back — a panic on the
        // interpreter and a native compile error for `b.name += "x"` in a `Bag<T>` template.
        if op != "="
            && let Value::Block(bl) = to.unspan()
            && bl.name == Self::TV_FIELD
            && let [Value::Int(open), Value::Int(f_nr), receiver] = &bl.operators[..]
        {
            let (open, f_nr, receiver) = (*open, *f_nr, receiver.clone());
            let mut ls = vec![v_set(var_nr, to.clone())];
            ls.extend(self.text_append_ops(code, tp, var_nr));
            ls.push(v_block(
                vec![
                    Value::Int(open),
                    Value::Int(f_nr),
                    Value::Text("=".to_string()),
                    receiver,
                    v_block(
                        vec![Value::Var(var_nr)],
                        self.vars.tp(var_nr).clone(),
                        Self::TV_SELECT_ARG,
                    ),
                ],
                Type::Void,
                Self::TV_FIELD_SET,
            ));
            *code = Value::Insert(ls);
            return;
        }
        // …and its whole write is deferred as it is: each instance writes the value into the
        // field as the twin's `b.name = x` does (`lower_open_field_set`).
        if op == "="
            && let Some((open, f_nr, receiver)) = Self::open_field_place(to)
        {
            *code = v_block(
                vec![
                    Value::Int(open),
                    Value::Int(f_nr),
                    Value::Text("=".to_string()),
                    receiver,
                    v_block(vec![code.clone()], tp.clone(), Self::TV_SELECT_ARG),
                ],
                Type::Void,
                Self::TV_FIELD_SET,
            );
            return;
        }
        if let Value::Call(_, parms) = to.unspan().clone() {
            if op == "=" {
                let mut p = parms.clone();
                p.push(code.clone());
                *code = self.cl("OpSetTextReplace", &p);
            } else {
                let mut ls = vec![v_set(var_nr, to.clone())];
                ls.extend(self.text_append_ops(code, tp, var_nr));
                let mut p = parms.clone();
                p.push(Value::Var(var_nr));
                ls.push(self.cl("OpSetTextReplace", &p));
                *code = Value::Insert(ls);
            }
        } else if let Value::Insert(ls) = code {
            if op == "=" {
                // P217: detect `h = h + expr`: the first Insert entry is a
                // self-append `OpAppendText(var, Var(var))`.  Convert to
                // `+=` semantics by removing the self-append and skipping
                // the up-front clear.  Without this, the clear destroys
                // h's content before the appends read it.
                //
                // The `args[1]` operand is whatever `parse_append_text`
                // received as `code` — a `Var(var)` wrapped by the parser
                // in a `Value::Span` for source-position tracking.  We
                // unspan to compare structural identity, not literal
                // equality (the original `args[1] == Value::Var(var_nr)`
                // check missed every Span-wrapped self-reference and let
                // the clear-then-append path corrupt `h`).
                let self_append = ls.first().is_some_and(|first| {
                    if let Value::Call(_, args) = first.unspan() {
                        args.len() >= 2
                            && matches!(args[0].unspan(), Value::Var(v) if *v == var_nr)
                            && matches!(args[1].unspan(), Value::Var(v) if *v == var_nr)
                    } else {
                        false
                    }
                });
                if self_append {
                    ls.remove(0);
                } else {
                    ls.insert(0, v_set(var_nr, Value::Text(String::new())));
                }
            }
        } else if op == "=" && var_nr != u16::MAX {
            // A branch RHS (`q = if …`, `q = match …`, `q = a ?? b`) delivers per ARM
            // into `q` instead of being lowered as a value — see `try_branch_text_bind`.
            if self.try_branch_text_bind(code, var_nr) {
                // `code` is now a void branch of `Set(q, …)`; nothing further to wrap.
            }
            // detect self-reference (t = t[N..], t = fn(t), etc.)
            // If the RHS reads from the same variable being assigned, use a
            // work text to avoid the clear-before-read problem.
            else if code.reads_var(var_nr) {
                let work = self.vars.work_text(&mut self.lexer);
                let ls = vec![
                    self.cl("OpClearText", &[Value::Var(work)]),
                    self.cl("OpAppendText", &[Value::Var(work), code.clone()]),
                    v_set(var_nr, Value::Var(work)),
                ];
                *code = Value::Insert(ls);
            } else {
                *code = v_set(var_nr, code.clone());
            }
        } else if self.format_append_in_place(var_nr, code, false) {
            // `@FR-R-FormatAppend` — the format's parts are written into the destination.
        } else if Self::appends_rendering(tp) {
            *code = Value::Insert(self.append_rendering(var_nr, tp, code));
        } else if *tp == Type::Character {
            *code = self.cl("OpAppendCharacter", &[Value::Var(var_nr), code.clone()]);
        } else {
            *code = self.cl("OpAppendText", &[Value::Var(var_nr), code.clone()]);
        }
    }

    /// `snapshot_len` is how many ops at the head of `code` are the literal's snapshot of the
    /// destination it reads ([`Parser::snapshot_read_destination`]); the `=` repoint this
    /// inserts lands after them.
    pub(crate) fn create_vector(
        &mut self,
        code: &mut Value,
        f_type: &Type,
        op: &str,
        var_nr: u16,
        snapshot_len: usize,
    ) -> bool {
        // @PLN25 / `@FR-N-Shape` — whether the target needs a record-pointer BACKING is a
        // question about its storage, and `Optional(τ)` shares τ's storage exactly.  Peel
        // the marker for that question; every nullability check downstream reads the
        // unpeeled type, because those ARE about nullability.
        //
        // Unpeeled, this selector missed a `vector<T>?` LOCAL, and only for an EMPTY
        // literal: `v: vector<integer>? = [1, 2]` was rescued by its elements, whose own
        // `build_vector_list` allocates the backing, while `[]` has no element to do it —
        // so nothing ever defined `v` and it reached codegen with no stack slot at all
        // (*"Incorrect var v[65535]"*, an internal compiler error on both backends).  A
        // nullable FIELD is the same shape from the other side: it took the temp path and
        // the EMPTY literal was what rescued it.
        let f_storage = f_type.base();
        if let (Value::Insert(ls), Type::Vector(tp, _)) = (code, f_storage) {
            // The const guard is `parse_assign_op_inner`'s, run before it routed here.
            if op == "=" {
                // Self-concat reassign `v = v + [...]` (sibling of the
                // self-slice `v = v[a..b]`): `parse_append_vector` emitted a
                // leading identity `Set(v, Var(v))` because the concat's
                // accumulator IS the reassignment target.  The `vector_db` splice
                // below allocates a FRESH store for v and repoints v to it (empty)
                // BEFORE that Set / the append read v's OLD contents → v's original
                // elements are lost (only the appended tail survives; `v=[1,2];
                // v=v+[9]` gave `[9]`).  When the body is self-referential, skip
                // the new-store allocation and drop the now-useless identity-set
                // so the parts append IN PLACE to v's existing store — exactly what
                // `v += [...]` does.  The discriminator is the IR shape
                // `Set(var_nr, Var(var_nr))` (absent for `u = v + [9]` →
                // `Set(u, Var(v))` and `v = a + b` → `Set(v, Var(a))`), identical
                // on both parser passes — pass-stable, no alloc divergence.
                let self_ref = ls.first().is_some_and(|first| {
                    matches!(first.unspan(), Value::Set(s, rhs)
                        if *s == var_nr
                            && matches!(rhs.unspan(), Value::Var(r) if *r == var_nr))
                });
                if self_ref {
                    if !self.concat_into_a_held_store(ls, tp, f_type, var_nr, snapshot_len) {
                        ls.remove(0);
                    }
                } else {
                    // Trailing self-reference `v = a + v` (the accumulator `v`
                    // appears as a NON-first operand): the parts loop emitted
                    // `OpAppendVector(v, <operand mentioning v>)` which would read
                    // v AFTER the `vector_db` clear below empties it → v's OLD
                    // contents are lost (the trailing read sees the freshly-copied
                    // prefix instead).  Sibling of the self-slice.  Materialise
                    // each such operand's OLD value into a fresh temp BEFORE the
                    // clear (deep copy while v still holds its contents), then
                    // rewrite the operand to read the temp.  The first-operand
                    // deep-copy (`OpAppendVector(v, Var(a))`, a != v) never matches;
                    // the self-concat first-operand case is the `self_ref` branch
                    // above.  Pass-2 work (vector_db / create_unique are pass-2),
                    // matching the self-slice's temp.
                    let mut prefix: Vec<Value> = Vec::new();
                    if !self.first_pass {
                        let append_nr = self.data.def_nr("OpAppendVector");
                        for stmt in ls.iter_mut() {
                            if let Value::Call(d, args) = stmt
                                && *d == append_nr
                                && args.len() == 3
                                && matches!(args[0].unspan(), Value::Var(t) if *t == var_nr)
                                && self.value_may_read_vector_place(var_nr, &args[1])
                            {
                                let rec = args[2].clone();
                                let tmp = self.create_unique("__trail_tmp", f_type);
                                self.vars.defined(tmp);
                                let mut mat = self.vector_db(tp, tmp);
                                // The OPERAND's value, not `v`'s: they are the same only for
                                // a bare `v`.  An operand that merely READS `v` (`v =
                                // v[..-1] + [v[-1] * 10]`) was replaced by a copy of the
                                // whole of `v`, and its own value was lost (loft#2387).
                                mat.push(self.cl(
                                    "OpAppendVector",
                                    &[Value::Var(tmp), args[1].clone(), rec],
                                ));
                                prefix.extend(mat);
                                args[1] = Value::Var(tmp);
                            }
                        }
                    }
                    // plan-57 cluster II — a literal / comprehension / struct-vector
                    // init already allocated v's store in the RHS body (the literal's
                    // own `vector_db` emitted a head `Set(v, OpGetField(__vdb))`).  The
                    // `=` `vector_db` below would allocate a SECOND, immediately-
                    // orphaned store for v (the 2× store high-watermark).  Skip it when
                    // the body already allocated.  Concat (`OpAppendVector` / `Set(v,
                    // <temp>)`) and reassignment (`a=[1,2,3]; a=[4,5]` — no head alloc)
                    // have no such repoint, so they KEEP the `vector_db`: concat needs
                    // it for v's store, reassignment relies on the fresh store as its
                    // clear (cluster III — unchanged by this fix).  Pure watermark
                    // optimisation; results + lifetimes are identical.
                    let get_field_nr = self.data.def_nr("OpGetField");
                    let body_allocates = ls.iter().any(|stmt| {
                        matches!(stmt.unspan(),
                            Value::Set(s, rhs) if *s == var_nr
                                && matches!(rhs.unspan(), Value::Call(d, _) if *d == get_field_nr))
                    });
                    // Cluster I-d (@PLN85 cluster V) — `a = <call> + …`:
                    // parse_append_vector emits a leading `Set(a, call())` so `a`
                    // ADOPTS the call's fresh `["??"]` store (no copy).  Allocating a
                    // SECOND `__vdb` backing here orphans that empty store — it leaks
                    // when `a` escapes (the N shape: `a = head()+head()`, returned).
                    // The adopt IS the body providing a's store, exactly like the
                    // literal-init `body_allocates` case — so skip `vector_db` too.
                    // A slice that starts the concat (`v = v[..-1] + [x]`, `@FR-Slice-Value`)
                    // is the same: its materialised block mints its own store, and it READS v
                    // — a fresh backing allocated first would empty v before the slice runs.
                    let body_adopts_call = ls.first().is_some_and(|first| {
                        matches!(first.unspan(), Value::Set(s, rhs) if *s == var_nr
                            && (matches!(rhs.unspan(), Value::Call(d, _)
                                if self.data.def(*d).name().starts_with("n_")
                                    && !self.data.is_native_callee(*d)
                                    && !self.data.def(*d).returns_borrowed_view())
                                || matches!(rhs.unspan(), Value::Block(bl) if bl.name == "iter_vec")))
                    });
                    // The materialise prefix reads v while it is still intact, so
                    // it MUST precede the `vector_db` clear: insert prefix ++
                    // vector_db ops together, ahead of the body (prefix first).
                    let mut front = prefix;
                    if !body_allocates && !body_adopts_call {
                        let db_ops = self.vector_db(tp, var_nr);
                        // @PLN85 #492 — `vector_db` no-ops on a non-rebind ARGUMENT (the
                        // NRVO return buffer IS the caller's store, so it cannot get a
                        // fresh backing).  Without a fresh store, a `=` NON-EMPTY literal
                        // reassignment on the buffer (`r = [9,9]` in a JOIN arm, after an
                        // earlier arm's `r = x` filled it) would APPEND to the stale
                        // content instead of REPLACING — the returned vector piles both
                        // arms (`[1,2,3,9,9]`).  Clear the buffer first: `=` is a replace,
                        // so this is correct on a fresh buffer (a no-op) and a filled one.
                        // The empty-literal `v = []` reassign is handled by the
                        // `ls.is_empty()` clear below; a rebind param gets a fresh backing
                        // (`db_ops` non-empty), so neither reaches here.
                        // `@FR-B-Ref-Write` — a `&`-LINKED vector LOCAL (`pe = &e`) is the same
                        // question one step out: a fresh backing would re-point the link,
                        // so the whole-value write must clear the SHARED store and refill
                        // it in place.  `vector_db` DOES allocate for a local, so this arm
                        // drops `db_ops` rather than finding it empty.  The empty literal
                        // (`pe = []`) takes its clear from the `ls.is_empty()` block below.
                        let amp_linked = !self.first_pass && self.is_amp_vector_local(var_nr);
                        if amp_linked {
                            if !ls.is_empty() {
                                front.push(self.cl("OpClearVector", &[Value::Var(var_nr)]));
                            }
                        } else if db_ops.is_empty()
                            && !self.first_pass
                            && self.vars.is_argument(var_nr)
                            && !ls.is_empty()
                        {
                            front.push(self.cl("OpClearVector", &[Value::Var(var_nr)]));
                        } else {
                            front.extend(db_ops);
                        }
                    }
                    // After the literal's snapshot of the destination, when it took one
                    // (`snapshot_read_destination`): the repoint below is the detach the
                    // snapshot must precede.
                    let at = snapshot_len;
                    for (i, p) in front.into_iter().enumerate() {
                        ls.insert(at + i, p);
                    }
                    // `@FR-N-Shape` — peel `Optional` so `= []` clears a nullable vector
                    // local or `&` place link too.
                    if ls.is_empty()
                        && !self.first_pass
                        && var_nr != u16::MAX
                        && matches!(f_type.base(), Type::Vector(_, _))
                    {
                        ls.push(self.cl("OpClearVector", &[Value::Var(var_nr)]));
                    }
                }
            }
            true
        } else {
            false
        }
    }

    /// `@FR-L-CapRebind` — may a closure record built earlier on this pass hold the store vector
    /// local `v` names, so a rebind that reads `v` must move it to a fresh store rather than
    /// work in place?  Off under `LOFT_NO_CAPREBIND_MINT`.
    pub(crate) fn capture_record_holds(&self, v: u16) -> bool {
        !self.first_pass
            && crate::keys::caprebind_mint()
            && self.vars.rebind_must_mint(v)
            && self
                .capture_records
                .get(&(false, self.context, v))
                .is_some_and(|r| !r.is_empty())
    }

    /// `@FR-L-CapRebind` — `v = v + [...]` where a closure record built over `v` holds `v`'s
    /// store.  A rebind is not a mutation-through, so the in-place append the self-concat
    /// otherwise takes would reach the record: `v` takes a fresh store instead, its old value
    /// copied out first.  `false`, changing nothing, where no record holds it.
    fn concat_into_a_held_store(
        &mut self,
        ls: &mut Vec<Value>,
        tp: &Type,
        f_type: &Type,
        var_nr: u16,
        snapshot_len: usize,
    ) -> bool {
        if !self.capture_record_holds(var_nr) {
            return false;
        }
        let append_nr = self.data.def_nr("OpAppendVector");
        let Some(rec) = ls.iter().find_map(|stmt| match stmt.unspan() {
            Value::Call(d, args)
                if *d == append_nr
                    && args.len() == 3
                    && matches!(args[0].unspan(), Value::Var(t) if *t == var_nr) =>
            {
                Some(args[2].clone())
            }
            _ => None,
        }) else {
            return false;
        };
        let tmp = self.create_unique("__trail_tmp", f_type);
        self.vars.defined(tmp);
        let mut front = self.vector_db(tp, tmp);
        front.push(self.cl(
            "OpAppendVector",
            &[Value::Var(tmp), Value::Var(var_nr), rec.clone()],
        ));
        front.extend(self.vector_db(tp, var_nr));
        ls[0] = self.cl(
            "OpAppendVector",
            &[Value::Var(var_nr), Value::Var(tmp), rec],
        );
        for (i, p) in front.into_iter().enumerate() {
            ls.insert(snapshot_len + i, p);
        }
        true
    }

    /// P193: eager init for `local: keyed_collection<T[key]> = []`.
    ///
    /// Without this, the empty `[]` literal parses to `Value::Insert(empty)`
    /// which doesn't match either the `Set(v, Value::Null)` arm of
    /// codegen (which would call `gen_set_first_keyed_null`) nor the
    /// vector-style `create_vector` rewrite.  The variable then has no
    /// init bytecode emitted: subsequent reads hit u16::MAX slot, and
    /// when the FIRST WRITE is inside a loop body the lazy init runs
    /// once per iteration — every iteration zeros the collection's
    /// root pointer.  Symptom: `for i in 0..N { ix += ... }` over a
    /// local-var keyed collection leaves `len(ix) == 1`.
    ///
    /// Fix: rewrite `Set(v, Insert(empty))` to `Set(v, Null)` for
    /// keyed-collection types and op == "=", so the standard codegen
    /// path emits `gen_set_first_keyed_null` at the declaration site
    /// (outside any loop body).
    ///
    /// Returns true when the rewrite happened so the caller short-
    /// circuits the rest of the assign pipeline.
    pub(crate) fn create_keyed(code: &mut Value, f_type: &Type, op: &str, var_nr: u16) -> bool {
        if op != "=" || var_nr == u16::MAX || !crate::parser::vectors::is_keyed(f_type) {
            return false;
        }
        let is_empty_insert = matches!(code, Value::Insert(ls) if ls.is_empty());
        if !is_empty_insert {
            return false;
        }
        // The const guard is `parse_assign_op_inner`'s, asked before it routed here.
        // Codegen's Set(v, Null) arm matches keyed types and dispatches
        // to gen_set_first_keyed_null — emits OpInitRef + OpDatabase
        // for the slot, anchored at the declaration's statement
        // position (NOT inside any enclosing loop body).
        *code = Value::Null;
        true
    }

    /// Is `val` a call to a user-defined function that answers a struct through a
    /// temporary store?  The STRUCTURAL half of the `0x8000` source-free decision,
    /// and deliberately nothing more.
    ///
    /// ⚠ This does NOT say the store is the callee's to give away.  A callee whose
    /// return can hand back an ARGUMENT's record (`fn same(w: S) -> S { w }`) is
    /// structurally a struct-returning call and answers a store the CALLER still
    /// owns.  Every site that sets the bit must therefore ask an ownership question
    /// beside this one, and there are exactly two admissible answers:
    ///
    /// - [`Self::call_gives_away_its_store`] — the conservative answer, for a site
    ///   that emits no @P290 bracket;
    /// - `use_analysis::call_return_frees_source` — the bracket-licensed answer, for
    ///   a site that emits one (`expressions.rs`'s collection bind).
    ///
    /// Folding the conservative clause into THIS predicate instead
    /// fixed the sites that asked no ownership question and silently vetoed the one
    /// site that asked the better one: its `&&` could no longer be reached for a
    /// borrowing callee, so the bracket never licensed the free and the minting arm
    /// of a borrowing signature leaked one store per call
    /// (`loft-suite/attic/scripts/1140-a-returned-keyed-parameter-is-still-the-callers.loft`).
    /// `formal/ownership.md` had already written that outcome down — *"answering the
    /// callee-side half alone would also close the use-after-free, but
    /// conservatively"*.  The two questions are kept apart here so neither can veto
    /// the other again.
    ///
    /// The free bit's behaviour differs under WASM but the query is the same on every
    /// target — call sites in expressions.rs / objects.rs / vectors.rs /
    /// collections.rs are not feature-gated, so this helper must not be either.
    pub(crate) fn is_struct_returning_call(&self, val: &Value) -> bool {
        if self.first_pass {
            return false;
        }
        match val.unspan() {
            Value::Call(fn_nr, args) => {
                let def = &self.data.def(*fn_nr);
                let def_body = &self.data.body(*fn_nr);
                // User function with code (not a built-in op)
                // A body placed from its file's header (@PLN249) is one too: it holds no code
                // here, and `Data::has_loft_body` is the spelling that knows.
                def.name().starts_with("n_")
                    && !def.returned_ref
                    && (*def_body.code() != Value::Null
                        || self.data.bodied_elsewhere.contains(fn_nr))
                    && !self.answers_caller_buffer(*fn_nr, args)
            }
            // Struct constructor blocks allocate a store too — when assigned
            // to a field, the source store is a temporary that should be freed.
            Value::Block(bl) => bl.name == "Object",
            _ => false,
        }
    }

    /// May this site set the `0x8000` source-free bit WITHOUT emitting a @P290
    /// bracket — i.e. is the returned store certainly the callee's to give away?
    ///
    /// [`Self::is_struct_returning_call`] plus the callee-side half of `@FR-O-Move`:
    /// a return whose dep names a visible parameter may hand back that parameter's
    /// store, and the caller must not release what it still owns.  With no bracket
    /// there is no runtime witness to tell the two arms apart, so the answer is no
    /// for the whole signature.
    ///
    /// **What that costs, stated rather than discovered:** the MINTING arm of a
    /// borrowing signature (`fn pick(w: S, c: boolean) -> S { f = S { … }; if c { w }
    /// else { f } }`) then leaks one store per call at these sites.  That is the
    /// deliberate trade `formal/ownership.md` records — a leak is recoverable where a
    /// premature free is not — and the cure is not a cleverer static read but the
    /// bracket, which decides it at runtime: a protected store is refused the free, a
    /// callee-minted one is freed.  A site that wants the minting arm back emits the
    /// bracket and asks `use_analysis::call_return_frees_source` instead.
    pub(crate) fn call_gives_away_its_store(&self, val: &Value) -> bool {
        self.is_struct_returning_call(val)
            && match val.unspan() {
                Value::Call(fn_nr, _) => !self.data.def(*fn_nr).returns_borrowed_view(),
                // An `Object` block mints in place; it borrows no parameter.
                _ => true,
            }
    }

    /// loft#1154 — the `0x8000` source-free decision for a JOIN right-hand side, and the
    /// witnesses the @P290 bracket must mark for it.
    ///
    /// [`Self::is_struct_returning_call`] asks *is the RHS a call*, and
    /// `g = if c { mk(1) } else { mk(2) }` is not one — so the bit was never set and the store
    /// the taken arm's callee minted was copied out of and then abandoned, once per evaluation
    /// of a call arm.
    ///
    /// A join may free its source when EVERY arm is one of two things: a fresh-storage CALL,
    /// whose store nothing else names, or a value the bracket can NAME, which the runtime then
    /// refuses to free.  An arm that is neither leaves the decision unmakeable, and the
    /// conservative never-free stands — a leak, where the alternative is taking the caller's
    /// store out from under it.  That split is why this cannot be a static "are the arms
    /// calls" test: `if c { mk(1) } else { m }` mixes the two, and which arm ran is a runtime
    /// fact.
    ///
    /// `Some(witnesses)` licenses the bit; `None` keeps today's answer.
    pub(crate) fn join_source_frees(&self, code: &Value) -> Option<Vec<u16>> {
        let mut arms: Vec<&Value> = Vec::new();
        Self::join_arms(code.unspan(), &mut arms);
        if arms.len() < 2 {
            return None;
        }
        let mut witnesses: Vec<u16> = Vec::new();
        let mut any_freeing_call = false;
        for a in &arms {
            if self.is_struct_returning_call(a)
                && crate::use_analysis::call_return_frees_source(&self.data, self.context, a)
            {
                any_freeing_call = true;
                witnesses.extend(
                    crate::use_analysis::protectable_ref_args(&self.data, self.context, a).0,
                );
                continue;
            }
            witnesses.extend(crate::use_analysis::view_root_slots(&self.data, a)?);
        }
        any_freeing_call.then_some(witnesses)
    }

    /// The terminal value of every arm an `if` / `else if` chain can answer with.
    ///
    /// A one-operator block is how the parser wraps a bare arm and carries nothing of its own;
    /// a block with construction ops in it is a MINT and is the arm itself.
    fn join_arms<'a>(val: &'a Value, out: &mut Vec<&'a Value>) {
        match val.unspan() {
            Value::If(_, t, f) => {
                Self::join_arms(t, out);
                Self::join_arms(f, out);
            }
            // loft#1157 — `??` is a join in the LANGUAGE and its IR is a block named `ncc`
            // holding the SUBJECT in a temp and then the `if` that chooses.  The arms live in
            // that tail `if`, so reaching them is a descent and not a special case; without it
            // `X ?? mk(…)` kept the conservative never-free and retained the default arm's
            // store.
            //
            // ⚠ The subject reaches that `if` as a plain `Var(__ncc_N)`, and taking it at face
            // value is wrong in the expensive direction: `view_root_slots` NAMES a var, so the
            // bracket would PROTECT the temp — and that temp is the one thing here nobody else
            // owns, so protecting it is what keeps the present-path store alive forever.  The
            // subject's own ASSIGNMENT is what the decision is about, so it is substituted in.
            Value::Block(bl) if bl.name == "ncc" => {
                let Some(last) = bl.operators.last() else {
                    return;
                };
                let subject = bl.operators.iter().find_map(|op| match op.unspan() {
                    Value::Set(v, val) if !matches!(val.unspan(), Value::Null) => {
                        Some((*v, val.as_ref()))
                    }
                    _ => None,
                });
                let mut raw = Vec::new();
                Self::join_arms(last, &mut raw);
                for a in raw {
                    match (a.unspan(), subject) {
                        (Value::Var(v), Some((sv, val))) if *v == sv => out.push(val),
                        _ => out.push(a),
                    }
                }
            }
            // `f()!` handed on (`Self::hand_over_discharged`) is `f()`: its temp owns nothing, so
            // naming it protected the store of the argument `f` answered (loft#3252).
            Value::Block(bl) if let Some(val) = crate::use_analysis::discharged_value(bl) => {
                out.push(val);
            }
            // A value block's arms are its TAIL's: a plain arm block holds the one value, and
            // a `match` lowers to a block that binds its subject first (`scalar_match`,
            // `tuple_match`, `vector_match`, …) and then holds the `if` chain that chooses
            // — the same shape as `ncc` above, without a subject to substitute.  Taking the
            // whole block as one arm made every `match` a value the bracket cannot name, so
            // the conservative never-free stood: `x = match k { 0 => { mk(1) }, _ => { mk(2)
            // } }` on a keyed local copied the taken arm's fresh store out and abandoned it,
            // one per evaluation, where the `if … else if …` spelling of the same program
            // freed it.
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last() {
                    Self::join_arms(last, out);
                }
            }
            other => out.push(other),
        }
    }

    /// Give an OWNING call a home in THIS frame, so a join can VIEW it.
    ///
    /// [`formal/ownership.md`](../../doc/claude/formal/ownership.md) settles the shape:
    /// a join whose arms disagree about ownership is classified conservatively as a
    /// view, and that is correct *"because the OWNED arm is materialised into the
    /// return buffer whose own lifetime frees it"*.  The materialisation was the half
    /// that did not exist — for `??` and then for a plain `if`, an
    /// `else if` chain and every `match` form (loft#1019).  Without it the fresh store
    /// the owning arm allocated is owned by no frame at all, while the consumer reads
    /// the join as a borrow and frees nothing: one leaked record per evaluation,
    /// unbounded in a loop.
    ///
    /// The buffer to bind is the one the call ALREADY carries — a heap-returning
    /// callee is handed a hidden `__ref_N` destination the caller mints and frees
    /// (`add_defaults`), and all that is missing is capturing what the call answered
    /// into it.  Reusing that buffer keeps ONE owner and ONE free; a freshly minted
    /// second work-ref would double-free the callee that DOES deliver through its
    /// buffer, which `is_struct_returning_call` already excludes.
    ///
    /// Answers the rewritten value, or `None` when this value is not an owning call
    /// that needs a home.
    pub(crate) fn materialise_owned_call(&mut self, val: &Value, tp: &Type) -> Option<Value> {
        if self.first_pass {
            return None;
        }
        // A struct LITERAL is already clean for the opposite reason: `parse_object`
        // allocates it into a work-ref this frame frees unconditionally.
        let Value::Call(d_nr, args) = val.unspan() else {
            return None;
        };
        let def = self.data.def(*d_nr);
        // `@FR-G-Own` — a generator step hands its consumer a store of its own, as an owning
        // call does, so in a join that views another arm it needs the same home.
        let step = def.name() == "OpCoroutineNext";
        // `is_loft_defined`, not `is_struct_returning_call`'s `n_` test: a METHOD is
        // stored as `t_<LEN><Type>_<method>` and allocates exactly as a free function
        // does, so a name-shaped gate would leave `bx.make()` leaking while `mk()` was
        // cured — a NAME-vs-SHAPE mistake.
        if !step
            && (!self.data.loft_defined(*d_nr)
            // A callee answering a borrowed VIEW of its arguments allocated nothing,
            // and this frame may free none of what it points at.
            || def.returns_borrowed_view()
            // A callee that DELIVERS through the buffer has already claimed it; binding
            // it again here would free the one store twice.
            || self.answers_caller_buffer(*d_nr, args))
        {
            return None;
        }
        // The callee's own hidden return buffer where it has one; otherwise a fresh
        // work-ref of this frame.  A callee that can answer NULL is not NRVO-promoted and
        // carries no buffer at all (`fn pick(n) -> Cell?`), so asking only for the buffer
        // left exactly those calls owner-less, leaked once a borrowing result no longer
        // adopted them.  Either way the
        // store ends up in a variable `get_free_vars` releases at scope exit.
        let buf = args
            .iter()
            .find_map(|a| match a.unspan() {
                Value::Var(w) if self.vars.is_caller_hidden_buf(*w) => Some(*w),
                _ => None,
            })
            .unwrap_or_else(|| {
                // loft#1872 — the work-ref is written by the call before its one read, so it
                // is an inline ref: its null-init is a sentinel, not a store.  An eager store
                // is a COLLECTION's default, and on the path where the join hands back its
                // other arm nothing names it — one leaked vector per call.
                let w = self.vars.work_refs_p2(&tp.without_deps(), &mut self.lexer);
                self.vars.mark_inline_ref(w);
                w
            });
        Some(v_block(
            vec![v_set(buf, val.clone()), Value::Var(buf)],
            tp.clone(),
            Self::JOIN_ARM_OWNER,
        ))
    }

    /// The variable [`Self::materialise_owned_call`] bound the call to.
    fn home_of(owned: &Value) -> Option<u16> {
        let Value::Block(bl) = owned.unspan() else {
            return None;
        };
        let Value::Var(w) = bl.operators.last()?.unspan() else {
            return None;
        };
        Some(*w)
    }

    /// The name of the block [`Self::materialise_owned_call`] builds, `{ buf = call; buf }`.
    /// `scopes::sink_set_into_arms` recognises the block by it, so the two must not drift.
    pub(crate) const JOIN_ARM_OWNER: &'static str = "join-arm-owner";

    /// Materialise every owning CALL arm of a join whose merged type is a VIEW
    /// (loft#1019).
    ///
    /// `if`, an `else if` chain and all five `match` forms lower to the same tree of
    /// [`Value::If`], so one walk covers them — which is why this is a post-pass over
    /// the assembled value rather than a rewrite repeated at each of the six join
    /// sites.
    ///
    /// Gated on the MERGED type being a view: when every arm is owned the join is
    /// owned too, the consumer's own free claims the store, and a buffer here would
    /// free it a second time.
    ///
    /// A joined VECTOR borrows from each home as it does from a sibling literal's store, and its
    /// type says so: a local bound to it and returned keeps the store of the arm that ran.
    pub(crate) fn own_joined_call_arms(&mut self, code: &mut Value, result_tp: &mut Type) {
        // A struct-`Enum` is the same heap record as a struct (`Type::heap_def_nr`): asked of
        // `Reference` alone, a join of an enum-returning call and a view of an enum field left
        // the call's minted store with no owner (loft#2467's family).
        if self.first_pass || !Self::joined_heap_value(result_tp) || result_tp.depend().is_empty() {
            return;
        }
        let mut homes = Vec::new();
        self.own_join_arm(code, result_tp, &mut homes);
        if matches!(result_tp.base(), Type::Vector(_, _)) && !homes.is_empty() {
            *result_tp =
                result_tp.joined_deps(&result_tp.rewrap_deps(&crate::data::Deps::frame(homes)));
            if let Value::Block(bl) = code.unspan_mut() {
                bl.result = result_tp.clone();
            }
        }
    }

    /// The join results whose owning call arm answers a store of its own, which this frame
    /// must hold when the join is a view (`@FR-O-Complete`): a record, a struct-`Enum` and a
    /// collection.  A call that delivers into the caller's `__ref_N` buffer has its home there
    /// ([`Self::answers_caller_buffer`]); an instance of a generic takes no buffer and answers a
    /// vector in a store of its own.
    fn joined_heap_value(tp: &Type) -> bool {
        matches!(
            tp.base(),
            Type::Reference(_, _) | Type::Enum(_, true, _) | Type::Vector(_, _)
        ) || crate::data::is_keyed(tp)
    }

    /// One arm of [`Self::own_joined_call_arms`]: descend to the value the arm
    /// actually yields — through nested `if`s and to a block's TAIL — and rewrite it
    /// when it is an owning call.
    /// `homes` collects the variables that hold the answers.
    fn own_join_arm(&mut self, arm: &mut Value, tp: &Type, homes: &mut Vec<u16>) {
        match arm.unspan_mut() {
            Value::If(_, t, e) => {
                self.own_join_arm(t, tp, homes);
                self.own_join_arm(e, tp, homes);
            }
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last_mut() {
                    self.own_join_arm(last, tp, homes);
                }
            }
            other => {
                if let Some(owned) = self.materialise_owned_call(other, tp) {
                    homes.extend(Self::home_of(&owned));
                    *other = owned;
                }
            }
        }
    }

    /// Is `tp` a VALUE enum — an enum whose variants carry no payload, so a value of it
    /// is one discriminant BYTE rather than a reference?  True for the bare spelling and
    /// for `τ?` alike, which is the point: a nullable field or parameter arrives as
    /// `Optional(Enum)` and asks the same null question as the bare form.
    ///
    /// The shape is read from the enum DEFINITION's `returned` type, never from the
    /// access type, which is polluted — a field read of a value enum comes back
    /// `Enum(_, true, _)` even though the enum itself has no payload.  A synthetic
    /// `__nullable<S>` is excluded: it is @PLN25's nullable wrapper, whose absent
    /// discriminant is answered by its own path.
    pub(crate) fn is_value_enum(&self, tp: &Type) -> bool {
        matches!(tp.base(), Type::Enum(d, _, _)
            if *d != u32::MAX
                && matches!(self.data.def(*d).returned, Type::Enum(_, false, _))
                && !self.data.def(*d).name.starts_with("__nullable<"))
    }

    /// Is this operand's type still a TYPE VARIABLE — a template's `T` / `T?`, whose
    /// placeholder is an attribute-less struct rather than a real type (loft#1020)?  A link to
    /// one (`s: &T?`) is one too: it is read through (`@FR-B-Ref-Uniform`).
    fn is_type_var_operand(&self, tp: &Type) -> bool {
        match tp.base() {
            Type::RefVar(inner) => self.is_type_var_operand(inner),
            Type::Reference(d, _) => self.data.is_type_var_placeholder(*d),
            _ => false,
        }
    }

    /// The lowering of `x == null` / `x != null` for an operand of CONCRETE type `tp`
    /// — the ONE place that answers *"what is `τ`'s null?"* for a comparison.
    ///
    /// Four types answer it with a dedicated test rather than an equality, each for its
    /// own reason:
    ///
    /// - a **collection** null is the store_nr sentinel, which `OpVectorIsNull` reads;
    ///   `eq_ref`'s `rec == 0` would also match an empty `[]` — for every keyed kind,
    ///   not just `vector`.
    /// - a **float/single** null is the NaN sentinel, and NaN compares unequal to
    ///   everything including itself, so equality can only ever answer false.  Test
    ///   VALIDITY instead — `convert(float, bool)` is `!is_nan` — and read it the right
    ///   way round.
    /// - an **enum** null is discriminant 0 for an inline `__nullable<S>` or a value
    ///   enum, and the store_nr sentinel for a struct-enum reference.
    /// - a nullable **struct reference** holds the store_nr sentinel, which
    ///   `OpRefIsNull` reads; the generic path compared `rec != 0` against the bool
    ///   sentinel and answered false for every input (@PLN99 A5).
    ///
    /// Anything else — an integer, a text, a boolean — answers `None`, and the caller
    /// falls through to the ordinary `==` dispatch against the typed null.
    ///
    /// It is a function of the type ALONE so a generic body can defer it: inside a
    /// template `T?` is `Optional(Reference(<type var>))`, whose placeholder is a
    /// STRUCT, so the reference branch used to win and the monomorph kept `OpRefIsNull`
    /// over an `integer` slot (loft#1020).  [`Parser::rewrite_generic_type_defaults`]
    /// re-asks it once `T` is real.  Answering it anywhere else would mint a sixth
    /// spelling of `τ`'s null.
    /// *"is this collection ABSENT?"* — the ONE lowering both spellings of the question
    /// share: [`null_test`](Parser::null_test)'s `c == null` and
    /// [`coalesce_not_null`](Parser::coalesce_not_null)'s `c ?? d`.
    ///
    /// Enforces @FR-E-Coalesce for a collection subject — `e ?? d` yields `d` for exactly the
    /// null @FR-N-Index and @FR-Col-Lookup define — and it is one lowering because the two
    /// spellings ask one question: a `??` that discharged a null `== null` reports, or the
    /// reverse, would be two answers where the rules give one.
    ///
    /// Absence has two encodings, because a collection is reached two ways: a VALUE (a
    /// local, a parameter, a return, and what a missed lookup or an index past the end
    /// answers — `DbRef::or_null`) carries the store_nr sentinel; a SLOT (a field, a
    /// vector element) holds [`DbRef::ABSENT_REC`] in its four-byte word.
    /// `OpVectorIsNull` (`vector::is_absent_collection`) is the one test that reads both,
    /// and it also reads a reference whose HOLDER has no record — a field read through an
    /// unallocated buffer — as absent, since no slot is there to consult.
    ///
    /// `OpConvBoolFromRef`'s `rec != 0` reads only that last case, which is why the
    /// coalesce used to call every null collection FIELD present: a field read is a
    /// sub-reference whose `rec` is the HOLDER's record, so the default was unreachable
    /// and a `hash` / `index` then dereferenced the absent record.
    fn collection_is_null(&mut self, operand: &Value) -> Value {
        self.cl("OpVectorIsNull", std::slice::from_ref(operand))
    }

    /// Is `operand` a collection its holder keeps, whatever its declared deps say?  A null test
    /// of one must not release it (`@FR-H-FreeTwice`):
    /// - a FIELD read of a temp (`Holder.parse(t).rows == null`) is a view into the temp's store,
    ///   which the temp's own lift releases (`LOFT_NO_NULL_TEST_PROJECTION_VIEW=1` asks no more);
    /// - an item a cursor keeps (`peek(c)`) is the cursor's (`@FR-I-Peek`), also once an instance
    ///   has substituted the deps.
    fn views_a_holder(&self, operand: &Value) -> bool {
        let Value::Call(op, _) = operand.unspan() else {
            return false;
        };
        *op == self.data.def_nr("OpCursorPeek")
            || (crate::use_analysis::is_projection_op(&self.data, *op)
                && !crate::env_once!(
                    std::env::var_os("LOFT_NO_NULL_TEST_PROJECTION_VIEW").is_some()
                ))
    }

    /// Whether the collection `operand` answers is absent.
    fn collection_null_test(&mut self, operand: Value, tp: &Type) -> Value {
        // A heap-owning collection TEMP (a call result) consumed by the null test
        // would be orphaned — `OpVectorIsNull` reads the sentinel and discards the
        // store — so capture it in a work-ref for scopes.rs to free.  A `Var` already
        // owns its store, and an operand whose type declares a BORROW (a field read,
        // `optional(vector(…, deps { items: [0] }))`) is not ours to free at all:
        // freeing it took the holder's storage with it and the next read of the same
        // field dereferenced poison (loft#920).
        let borrows = !tp.depend().is_empty();
        let w = if matches!(operand.unspan(), Value::Var(_))
            || borrows
            || self.views_a_holder(&operand)
        {
            u16::MAX
        } else {
            self.vars.work_refs(tp, &mut self.lexer)
        };
        if w == u16::MAX {
            self.collection_is_null(&operand)
        } else {
            self.vars.mark_inline_ref(w);
            let test = self.collection_is_null(&Value::Var(w));
            crate::data::v_block(
                vec![crate::data::v_set(w, operand), test],
                Type::Boolean,
                "vec-null-workref",
            )
        }
    }

    pub(crate) fn null_test(&mut self, operand: Value, tp: &Type, negate: bool) -> Option<Value> {
        if self.is_type_var_operand(tp) {
            // `@FR-G-Mono` — a type variable has no null of its own: each instance asks this
            // question again at its type (`rewrite_generic_type_defaults`).
            let marker = if negate {
                Self::TV_NULLTEST_NE
            } else {
                Self::TV_NULLTEST_EQ
            };
            return Some(v_block(vec![operand], tp.clone(), marker));
        }
        // @FR-B-Ref-Uniform — a `&τ?` asks the null question its `τ?` asks: the link is the
        // route, never the shape, and every arm below reads the shape.  Unpeeled, a `&S?`
        // missed the struct arm and fell to a compare of a truthiness bit against the boolean
        // null, which never matched, and a `&Shape?` was refused outright.  The
        // operand needs no change: reading a link variable reads its referent.
        let mut tp = tp;
        while let Type::RefVar(inner) = tp {
            tp = inner;
        }
        let is_null = if Self::is_collection_type(tp.base()) {
            self.collection_null_test(operand, tp)
        } else if matches!(tp.base(), Type::Float | Type::Single) {
            // `valid` is is-NON-null, so the two answers are the other way round here.
            let mut valid = operand;
            // A null TEST, not a store — @FR-N-Store admits the read.
            self.convert_admitting(&mut valid, tp, &Type::Boolean);
            return Some(if negate {
                valid
            } else {
                self.cl("OpNot", &[valid])
            });
        } else if let Some(at) = Self::is_existing_tuple(&self.data, tp)
            .then(|| self.tuple_element_ref(&operand))
            .flatten()
        {
            // `@FR-T-Absent`, `@FR-N-Index` — an element read at a trusted index carries no `?`
            // and can still miss.  The element's place answers, so a stored `(null, null)` is
            // there and an index past the end is not, as for an element of any other type.
            self.cl("OpRefIsNull", &[at])
        } else if Self::is_existing_tuple(&self.data, tp) {
            // `@FR-T-Absent` — a tuple a program writes down EXISTS, whatever its members
            // hold: `(null, null)` is a tuple that is THERE, holding two nulls.  So `t == null`
            // is constantly false for it, and `!=` is the tail's negation of that answer.
            // Only an out-of-range read makes a tuple that is not there, and that one takes
            // the arm below (owner ruling 2026-09-16, `tuples.md` D-tup-10).
            //
            // This arm did not exist before that ruling: both spellings folded the MEMBERS, so
            // an all-null written tuple reported itself ABSENT.  That was the "absent iff every
            // member null" convention, which the ruling demotes from the DEFINITION of absence
            // to how the in-flight value happens to be represented.
            Value::Boolean(false)
        } else if Self::is_absent_tuple(&self.data, tp) {
            // `@FR-T-Absent` — the in-flight `(τ₁, …, τₙ)?` an out-of-range read produces is
            // the one tuple that can be absent, and all-null members is how it is REPRESENTED.
            // So this asks the coalesce's own answer and negates it, rather than restating the
            // fold: two spellings of one question that each carried their own member walk would
            // be exactly the drift `(T-Absent)` says must not exist, and the members' sentinels
            // are already `coalesce_not_null`'s to know.
            //
            // Reached for BOTH homes — a stack `(τ, τ)?` and the boxed `ref(__tuple<…>)?` a
            // generic `-> T?` at a tuple delivers — and this arm deliberately precedes the
            // `Optional(Reference)` arm below: a boxed tuple matches that one too, and
            // answering it there would test the RECORD's presence instead of the members.
            //
            // `coalesce_not_null` addresses members through `Value::TupleGet(var, i)`, so it
            // needs a VAR: an operand that is already one is asked directly, and anything
            // else (a call result, an index read) is bound first.  Without the bind it would
            // fall through to its generic arm and test the tuple's raw bytes as a boolean.
            let not_null = if let Value::Var(_) = operand.unspan() {
                self.coalesce_not_null(operand.unspan(), tp.base())
            } else {
                let holder = self.create_unique("nulltest_t", tp.base());
                self.vars.defined(holder);
                let bind = v_set(holder, operand.clone());
                let cond = self.coalesce_not_null(&Value::Var(holder), tp.base());
                v_block(vec![bind, cond], Type::Boolean, "tuple null-test bind")
            };
            self.cl("OpNot", &[not_null])
        } else if self.is_value_enum(tp) {
            // A VALUE enum (`Color`, no payload variants) is a disc byte, and BOTH of
            // its absent bytes are asked for through the one predicate the coalesce and
            // the renderer already use.  Testing the discriminant against 0 alone read a
            // WRITTEN null (255) as a value; testing it against the typed null alone read
            // a zero-init one (0) as a value — and a field never set is the second kind,
            // so `h.c == null` answered `false` for a field that renders `null`.
            //
            // `τ?` is peeled here on purpose: it is the spelling a nullable field or a
            // nullable parameter arrives as, and leaving it to the generic `==` lowering
            // is what let the two encodings disagree.  Read the shape from the enum
            // DEFINITION's `returned` type — the ACCESS type is polluted, since a field
            // read of a simple enum comes back `Enum(_, true, _)`.
            let has_value = self.cl("OpConvBoolFromEnum", &[operand]);
            self.cl("OpNot", &[has_value])
        } else if let Type::Enum(e_def, _, _) = tp.base() {
            // `@FR-N-Shape` — read through `base()`, so `Shape?` asks the same question
            // `Shape` does.  Matching the bare spelling alone left a nullable struct-enum
            // with no test at all: `s == null` was refused outright ("No matching
            // operator '==' on 'Shape?' and 'null'") while the same test on the bare type
            // beside it worked.  Whether a slot may be absent does not change how absence
            // is spelled in it.
            let e_def = *e_def;
            // A synthetic `__nullable<S>` enum backs an INLINE struct field / vector
            // element (no DbRef slot), so null is discriminant 0 — read it directly,
            // NEVER `OpRefIsNull`, whose store_nr test would deref the absent record.
            let inline = e_def != u32::MAX && self.data.def(e_def).name.starts_with("__nullable<");
            if inline {
                let get_enum = self.cl("OpGetEnum", &[operand, Value::Int(0)]);
                let disc = self.cl("OpConvIntFromEnum", &[get_enum]);
                self.cl("OpEqInt", &[disc, Value::Int(0)])
            } else if matches!(tp.base(), Type::Enum(d, true, _)
                    if !self.data.def(*d).name.starts_with("__nullable<"))
                && matches!(operand.unspan(), Value::Var(v) if self.var_holds_enum_slot(*v, tp))
            {
                // loft#1071 — a struct-enum bound FROM an inline element: the `for e in v`
                // loop variable over a `vector<Shape?>`.  It is a sub-reference to the
                // element SLOT, not a handle, so neither the store-pointer sentinel nor
                // its own record says anything — both read "present" for an absent
                // element.  The four-byte word AT that slot is where absence lives, the
                // same word a FIELD read tests below.
                //
                // The discriminator is what the binding VIEWS, followed through the dep
                // chain: the loop variable's own dep names ITSELF, and only its
                // declaration's dep names the vector. A plain local, parameter or return
                // reaches no collection that way and keeps the handle test.
                //
                // A variable that views the vector is not always a slot, though: a local
                // bound from a call that returns an element (`b = head(v)`) has the same
                // deps and holds a whole HANDLE, `nullref` when the callee answered absent.
                // Read through that handle the word says "present" — `head([])` answered a
                // value, and once a returned element read through to `nullref`,
                // `head([null])` did too.  So the handle's own null is asked first and the
                // slot word only of a handle that exists; each shape answers exactly.
                let null_handle = self.cl("OpRefIsNull", std::slice::from_ref(&operand));
                let word = self.cl("OpGetInt4", &[operand, Value::Int(0)]);
                let empty_slot = self.cl("OpEqInt", &[word, Value::Int(0)]);
                v_if(null_handle, Value::Boolean(true), empty_slot)
            } else if self.call_returns_enum_slot(&operand)
                && let Some((bind, _, absent)) = self.named_slot_call(&operand, tp)
            {
                // A place return of an `E?` slot hands back the slot's record: its word says.
                v_block(
                    vec![bind, absent],
                    Type::Boolean,
                    "enum slot call null-test",
                )
            } else if let Some((base, fld)) = self.inline_slot_word(&operand) {
                // loft#1071 — an INLINE slot (a struct field) is a four-byte RECORD
                // POINTER, which cannot hold the twelve-byte store_nr sentinel at all.
                // There absent is pointer `0` — what the field prime writes and what a
                // `null` value now stores — and a PRESENT value always points at a real
                // record, so testing the pointer is exact rather than the ambiguity it
                // would be for a handle.
                //
                // The STORED WORD, not `OpGetField`'s result: reading the field yields a
                // sub-reference whose own `rec` is the HOLDER's record, so it is non-null
                // whatever the slot contains — which is why the read answered "present"
                // for an absent field even once the write was right.
                //
                // The word of a place that is not there — an element past the end, a field of
                // an absent record — is null and not `0`, so the place is asked first
                // (`@FR-E-Truthy`: an absent element is falsy, and `== null` is true of it).
                let may_be_absent = self.slot_place_may_be_absent(&base);
                let repeatable = Self::is_repeatable_place(&self.data, &base);
                let word = self.cl("OpGetInt4", &[base.clone(), fld]);
                if !may_be_absent {
                    self.cl("OpEqInt", &[word, Value::Int(0)])
                } else if repeatable {
                    let empty = self.cl("OpEqInt", &[word, Value::Int(0)]);
                    let there = self.cl("OpConvBoolFromRef", &[base]);
                    v_if(there, empty, Value::Boolean(true))
                } else {
                    // `@FR-E-Once` — a place that runs code (`v[next(c)]`) is read once: `1 / word`
                    // is null for a word of `0` and for a word that is null, and for no other.
                    let some = self.cl("OpDivIntNullable", &[Value::Int(1), word]);
                    let present = self.cl("OpConvBoolFromInt", &[some]);
                    self.cl("OpNot", &[present])
                }
            } else if Self::is_repeatable_place(&self.data, &operand) {
                // A struct-enum reference in a HANDLE (a local, a parameter, a return):
                // null is the store_nr sentinel, NOT `OpEqRef`'s `rec == 0` (a present
                // enum is inline on native).  But a handle is not the only thing a local
                // holds.  `(L-Null)` gives `E` and `E?` one layout and `(N-Store)` lets a
                // `null` into an `E` field or element, so `x = s.e` can bind a
                // sub-reference to a slot whose discriminant is 0 — present to the
                // sentinel, absent to its own bytes.  A present value, handle or slot,
                // always has a variant (they are numbered from 1) in its first word, so
                // "the handle is null, else its first word is 0" is exact for both, and it
                // costs only where a test is written.
                let null_handle = self.cl("OpRefIsNull", std::slice::from_ref(&operand));
                let word = self.cl("OpGetInt4", &[operand, Value::Int(0)]);
                let empty = self.cl("OpEqInt", &[word, Value::Int(0)]);
                v_if(null_handle, Value::Boolean(true), empty)
            } else {
                // A CALL result is a handle the callee built, and reading it twice would
                // build it twice.
                self.cl("OpRefIsNull", &[operand])
            }
        } else if matches!(tp, Type::Optional(_)) && matches!(tp.base(), Type::Reference(_, _)) {
            // Gate on `Optional`, NOT bare `Reference`: a bare `Reference` — a lookup
            // result, an element read trusted by contract — keeps the generic `OpEqRef`
            // dispatch, whose `rec` test is total over every value a read answers
            // (`nullref` has `rec == 0` too, `DbRef::or_null`) and over a reference whose
            // holder has no record, which `OpRefIsNull`'s store-number test is not.
            self.cl("OpRefIsNull", &[operand])
        } else {
            return None;
        };
        Some(if negate {
            self.cl("OpNot", &[is_null])
        } else {
            is_null
        })
    }

    /// May the place a slot lies in be absent, so that its word answers null instead of `0`?
    /// A record a local holds is there unless its type says it may not be.
    fn slot_place_may_be_absent(&self, base: &Value) -> bool {
        match base.unspan() {
            Value::Var(v) => matches!(self.vars.tp(*v), Type::Optional(_)),
            _ => true,
        }
    }

    /// loft#953 — does this call hand back a buffer the CALLER already owns?
    ///
    /// A heap-returning callee is given a hidden destination argument: the caller mints
    /// a `__ref_N` work-ref (`mark_caller_hidden_buf`, `parse_call`'s three heap arms),
    /// the callee fills it, and the value it returns IS that buffer.  The work-ref is a
    /// caller FUNCTION-scope variable with its own scope-exit `OpFreeRef`, so the store
    /// is already spoken for — nothing at the call site may claim it.
    ///
    /// Without this the free-source bit releases the caller's buffer once per call while
    /// the caller still holds it.  In a loop that is a use-after-free on every iteration
    /// after the first: the callee clears and refills a freed store, and once anything
    /// recycles the store number — the callee's own second vector local is enough — the
    /// two collide and rows written earlier read back empty or zeroed.  Silent on both
    /// backends; `LOFT_STRICT_STORES=1` is the witness.
    ///
    /// Same mechanism as `copy_ref`'s carve-out for a `Block "Object"` source, reached
    /// through a call instead of a literal: a source that carries its own scope free
    /// must not also be freed by the copy.  A callee with no hidden buffer allocates its
    /// own store and the caller has no free for it — that is the case the bit exists
    /// for, and it still gets it.
    ///
    /// # Why the return SHAPE is part of the question
    ///
    /// A buffer argument alone does not settle it, because the caller does not always
    /// copy from the call.  `scopes.rs`'s `lift_owned_return` interposes a `__lift_N`
    /// temp for a `Reference` / struct-`Enum` return, and that lift adopts the result
    /// only when it is owned — when the value aliases an argument it takes a private
    /// copy instead:
    ///
    /// ```text
    /// let _src = n_pick(cell, var_t, var_i, var___ref_1);
    /// if _src.store_nr == u16::MAX || _src.store_nr != var_t.store_nr { var___lift_1 = _src; }
    /// else { var___lift_1 = OpDatabase(…); OpCopyRecord(_src, var___lift_1, 79); }
    /// ```
    ///
    /// So by the time the copy runs, its source is a temp that OWNS its store, not the
    /// caller's buffer, and claiming it is right.  A COLLECTION return has no such lift
    /// — the value handed back is the buffer itself — which is why the cut is exactly
    /// there.  `tests/use_analysis.rs`'s `collect` fixture is the witness for the lifted
    /// side; loft#953's is the witness for the unlifted one.
    fn answers_caller_buffer(&self, fn_nr: u32, args: &[Value]) -> bool {
        if !crate::keys::retbuf_claim_guard_enabled() {
            return false;
        }
        // Only the shapes `lift_owned_return` does NOT lift — a collection return, whose
        // hidden buffer IS what the call answers.
        if !crate::parser::vectors::is_collection(self.data.def(fn_nr).returned().base()) {
            return false;
        }
        args.iter()
            .any(|a| matches!(a.unspan(), Value::Var(v) if self.vars.is_caller_hidden_buf(*v)))
    }

    /// Does `val` PRODUCE a whole record of its own, rather than READ a place that already
    /// holds one?
    ///
    /// The question a `&`-linked local's whole-value write has to ask (loft#1376).  A `&` at
    /// a struct projection is invisible in the IR — `pi = &o.j` and `pi = o.j` emit identical
    /// ops (@PLN130 F9) — so a place READ cannot be told apart from a re-point of the link,
    /// and it keeps the binding meaning it has.  A value that MINTS a record has no place
    /// behind it to link to, so a write of one through a link is unambiguously
    /// `@FR-B-Ref-Write`: copy it INTO the place the link names.
    ///
    /// An object literal (a `Block`, or the `Insert` spelling) and a call answer yes; a
    /// builtin `Op*` accessor — the field, element and keyed-element reads every link bind
    /// is built from — answers no, as does a bare variable.
    pub(crate) fn produces_whole_record(&self, val: &Value) -> bool {
        match val.unspan() {
            Value::Block(bl)
                if bl.name == "ncr"
                    && let Some(Value::Set(_, rhs)) = bl.operators.first().map(Value::unspan) =>
            {
                self.produces_whole_record(rhs)
            }
            Value::Block(_) | Value::Insert(_) => true,
            Value::CallRef(v, _) => !self
                .vars
                .tp(*v)
                .function_consts()
                .is_some_and(crate::data::ConstParams::ret_ref),
            Value::Call(d, _) => {
                !self.data.def(*d).name().starts_with("Op") && !self.data.def(*d).returned_ref
            }
            _ => false,
        }
    }

    pub(crate) fn copy_ref(&mut self, to: &Value, code: &Value, f_type: &Type) -> Value {
        // `v[i] = x` on a template's `vector<T?>`: the row is the element's own, which each
        // instance binds to what it stores (`rewrite_indexed_element_write`).
        if let Some(element) = Self::element_place(to).cloned()
            && let Type::Reference(tv, _) = element.base()
            && let Some(holder) = self.data.element_holder_of(*tv)
        {
            let mut value = code.clone();
            if self.is_null_source(&value) {
                self.convert(&mut value, &Type::Null, &element);
            }
            let row = i32::from(self.data.def(holder).known_type());
            #[cfg(not(feature = "wasm"))]
            let row = if matches!(code.unspan(), Value::Call(_, _))
                && self.call_gives_away_its_store(code)
            {
                row | 0x8000
            } else {
                row
            };
            return self.cl("OpCopyRecord", &[value, to.clone(), Value::Int(row)]);
        }
        // @FR-N-Store's fifth position.  `(N-Store)` names *"a field, a collection
        // element"* among the slots a bare `null` may not enter, and the four other
        // positions all ask — the ASSIGNMENT TARGET asked only for a SCALAR target, so
        // the heap half passed in silence.
        //
        // It is asked HERE and not at the parse site, because `x = null` at a heap target
        // spells FIVE different things and only the lowering tells them apart.  Measured, all
        // six on both backends:
        //
        //   * `c[key] = null` on a keyed collection  → `OpHashRemove` — the
        //     documented by-key delete;
        //   * `s.coll = null` on a collection field  → `OpClearVector` / `OpClearKeyed` — that
        //     field's clear, the same thing `s.coll = []` does;
        //   * `n.next = null` on a `reference<T>` POINTER field (#328's share marker) →
        //     `OpSetDbRef(…, OpNullRefSentinel())` — the store LANDS and the slot holds null;
        //   * `s.rec = null` on a dense record field, and `v[i] = null` on a vector element →
        //     `OpCopyRecord(null, …)`, which does nothing at all.
        //
        // Only the last reaches this function, so the ask needs no container test, no keyed
        // test and no pointer-marker test — the four shapes that are not stores never arrive.
        // Gating at the parse site instead needed all three and still got the pointer field
        // wrong, because the marker is not on the resolved target type by then
        // (`issues::issue_328_reference_field_pointer_semantics` is the cell that caught it).
        //
        // The CONSEQUENCE clause is this position's own: the shared default *"the slot holds
        // null"* is measured true for a scalar and for a record travelling as a HANDLE (a
        // `null` argument arrives null, a `return null` reads back null), and false here.  The
        // cure is unchanged and is the real one — a dense field has no discriminant to spend
        // on absence (`synth_nullable_struct_fields`), and the `?` is what creates the room.
        // @C163 — and the null a dense slot cannot hold is the slot type's default, written as
        // `S {}` would be; a type with no default refuses the store, as it refuses `e?`.
        if matches!(code.unspan(), Value::Null) && !self.first_pass {
            match self.data.has_default(f_type.base()) {
                Ok(()) => {
                    let note = format!(
                        "the slot takes `{}`'s default, as `?` gives it",
                        f_type.base().source_name(&self.data)
                    );
                    self.nstore_null_report_as(
                        f_type,
                        "the assignment target",
                        None,
                        false,
                        Some(&note),
                    );
                    if let Some((default, _)) = self.build_default(f_type.base()) {
                        return self.copy_ref(to, &default, f_type);
                    }
                }
                Err(reason) => {
                    let spelled = f_type.base().source_name(&self.data);
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "`null` is stored into a `{spelled}` slot, which has no null and no \
                         default ({reason}) — write a value, or declare the slot `{spelled}?`"
                    );
                }
            }
        }
        let d_nr = self.data.type_def_nr(f_type);
        let tp = self.data.def(d_nr).known_type();
        // When the source is a struct-returning function CALL, set the high
        // bit (0x8000) on the type parameter to signal copy_record to free the
        // callee's temporary store after the deep copy.  Without this, the
        // __ref_N work-ref store the callee allocated to build its return value
        // leaks on every call in a loop.
        //
        // Do NOT set 0x8000 for an inline struct-literal `Block "Object"`
        // source.  Unlike a call's unowned return temporary, the literal's
        // work-ref ALREADY carries its own scope `OpFreeRef`, so the free-source
        // bit double-frees it: the store is released while still owned, then
        // recycled by the next iteration's OpDatabase, corrupting the
        // nested-vector backings of every element written before it (silent
        // data loss on `vec[i] = Struct{…}`; use-after-free SIGSEGV under
        // churn).  Same shape as `OpSetKeyed`'s source, here on the
        // whole-value element-set path.
        #[cfg(not(feature = "wasm"))]
        let tp_val =
            if matches!(code.unspan(), Value::Call(_, _)) && self.call_gives_away_its_store(code) {
                i32::from(tp) | 0x8000
            } else {
                i32::from(tp)
            };
        #[cfg(feature = "wasm")]
        let tp_val = i32::from(tp);
        // `@FR-L-CapOwn` — the closure records the overwrite displaces release what they
        // adopted, between the right-hand side (argument one) and the copy.
        let place = self.release_displaced_closures(to, f_type);
        let (code, tp_val) = self.stage_source_inside_place(to, code, d_nr, tp, tp_val);
        self.cl("OpCopyRecord", &[code, place, Value::Int(tp_val)])
    }

    /// `@FR-H-Copy` — a record delivered into a place leaves it holding the source's VALUE.  The
    /// copy releases what the place owns before it writes, so a source that may lie INSIDE the
    /// place — one that reads through it (`c.tp = match c.tp { Opt { inner } => inner, _ =>
    /// c.tp }`, `v[0] = match v[0] { … }`), or a call whose result borrows a parameter reading
    /// its root — would be read after its record was released, and the place took neither value.
    /// Such a source is copied into a record of its own first, as `__p154_rhs` stages a vector
    /// field's.  A construction needs no stage.  Answers the source and the copy's type
    /// argument: a call's give-away flag moves to the stage's own copy, the one that reads the call's answer.
    ///
    /// A choice (`if`, `match`, `??`) is asked arm by arm, and only the arm whose value lies inside
    /// is staged (loft#3014): a condition reads the place before the write, and an arm that makes
    /// its record has nothing in the place.  `LOFT_NO_ARM_STAGE=1` asks the choice as one source.
    ///
    /// Pass 2 only, from the `__ref_p2_N` sequence: the decision reads deps, which pass 1 has not
    /// finished, and a pass-1 mint would shift every later `__ref_N`.
    pub(super) fn stage_source_inside_place(
        &mut self,
        to: &Value,
        code: &Value,
        td: u32,
        kt: u16,
        tp_val: i32,
    ) -> (Value, i32) {
        if self.first_pass || td == u32::MAX || kt == u16::MAX {
            return (code.clone(), tp_val);
        }
        if crate::use_analysis::place_root(to, &self.data).is_none() {
            return (code.clone(), tp_val);
        }
        if !crate::keys::arm_stage() || !Self::ends_in_value(code) {
            let bound = crate::keys::arm_stage() && self.choice_binds_inside;
            return self.staged_leaf(to, code, td, kt, tp_val, bound);
        }
        let bound = self.choice_binds_inside || self.binds_inside(code, to);
        let mut staged = code.clone();
        Self::each_end(&mut staged, &mut |end| {
            *end = self.staged_leaf(to, end, td, kt, tp_val, bound).0;
        });
        (staged, tp_val)
    }

    /// One value of the source, staged where it may lie inside the place.  `bound`: a local of
    /// the choice around it is bound to a value inside.
    fn staged_leaf(
        &mut self,
        to: &Value,
        code: &Value,
        td: u32,
        kt: u16,
        tp_val: i32,
        bound: bool,
    ) -> (Value, i32) {
        let Some(root) = crate::use_analysis::place_root(to, &self.data) else {
            return (code.clone(), tp_val);
        };
        // A user function answers in a store of its own (a `?` result copied into the caller's
        // buffer) unless its result borrows a parameter; only then can its answer lie in the
        // place.
        // Any other source lies inside the place only by reading THROUGH it: a projection whose
        // base is the place itself.  A sibling (`v[1] = v[0]`) is disjoint, and the place itself
        // (`c.tp = c.tp`) is the copy's identity no-op (`@FR-H-CopySelf`).
        let views_root = match code.unspan() {
            // A local viewing the place may view the place itself (`e = v[0]; …; v[0] = e`, the
            // identity) or a record inside it; which, the type's deps cannot say.  That half is
            // the scope pass's (`(H-Materialise)` for a place write) and is still open.
            Value::Var(_) => bound,
            Value::Block(b) if b.name == "Object" => false,
            Value::Call(d, _) if !self.data.def(*d).name().starts_with("Op") => {
                self.data.def(*d).returns_borrowed_view() && (bound || code.reads_var(root))
            }
            Value::Call(..) => {
                self.reads_through(code, to)
                    || (bound && code.any_node(&mut |n| matches!(n, Value::Var(_))))
            }
            _ => self.reads_through(code, to),
        };
        if !views_root {
            return (code.clone(), tp_val);
        }
        // A call's answer bound to a local of its own is already a copy (`@FR-H-Copy`), owned and
        // released by that local — absent where the call answers null.
        if matches!(code.unspan(), Value::Call(d, _) if !self.data.def(*d).name().starts_with("Op"))
        {
            let w = self.vars.work_refs_p2(
                &Type::Reference(td, crate::data::Deps::none()),
                &mut self.lexer,
            );
            let staged = crate::data::v_block(
                vec![v_set(w, code.clone()), Value::Var(w)],
                Type::Reference(td, crate::data::Deps::frame1(w)),
                "staged_place_source",
            );
            return (staged, tp_val);
        }
        // Any other source is read ONCE, into a view that borrows the root — a local is one
        // already; an absent source stays absent, so the write remains the no-op a `null`
        // delivery is (`(N-Store)`).
        let mut ops = Vec::new();
        let view = if let Value::Var(v) = code.unspan() {
            *v
        } else {
            let view = self.vars.work_refs_p2(
                &Type::Reference(td, crate::data::Deps::frame1(root)),
                &mut self.lexer,
            );
            self.vars.set_skip_free(view);
            self.vars.mark_inline_ref(view);
            ops.push(v_set(view, code.clone()));
            view
        };
        let w = self.vars.work_refs_p2(
            &Type::Reference(td, crate::data::Deps::none()),
            &mut self.lexer,
        );
        let plain = i32::from(kt);
        let kt = Value::Int(plain);
        let copy = crate::data::v_block(
            vec![
                v_set(w, Value::Null),
                self.cl("OpDatabase", &[Value::Var(w), kt]),
                self.cl(
                    "OpCopyRecord",
                    &[Value::Var(view), Value::Var(w), Value::Int(tp_val)],
                ),
                Value::Var(w),
            ],
            Type::Reference(td, crate::data::Deps::frame1(w)),
            "staged_place_source",
        );
        let absent = self.cl("OpRefIsNull", &[Value::Var(view)]);
        let sentinel = self.cl("OpNullRefSentinel", &[]);
        ops.push(crate::data::v_if(absent, sentinel, copy));
        let staged = crate::data::v_block(
            ops,
            Type::Reference(td, crate::data::Deps::frame1(w)),
            "staged_place_source",
        );
        (staged, plain)
    }

    /// `@FR-Op-Back` (@PLN182) — the form an `operator` definition backs, the symbol it is
    /// written with, and the stdlib-operator name a type may still answer it through.
    const OPERATOR_FORMS: &'static [(&'static str, &'static str, &'static str)] = &[
        ("compare", "<", "OpLt"),
        ("plus", "+", "OpAdd"),
        ("minus", "-", "OpMin"),
        ("times", "*", "OpMul"),
        ("divided_by", "/", "OpDiv"),
        ("remainder", "%", "OpRem"),
    ];

    /// The `operator compare` an order form on these operand types reaches
    /// ([`Self::operator_member`]); `written` is the operator the program wrote, which a
    /// refusal names (`<=>`, `>`).
    pub(crate) fn operator_compare(&mut self, types: &[Type], written: &str) -> Option<u32> {
        self.operator_member_as("compare", types, Some(written))
    }

    /// [`Self::operator_member_as`] naming the form's own symbol in a refusal.
    pub(crate) fn operator_member(&mut self, form: &str, types: &[Type]) -> Option<u32> {
        self.operator_member_as(form, types, None)
    }

    /// `@FR-Op-Back` (@PLN182) — the `operator <form>` a binary form on these operand types
    /// reaches: the LEFT operand's member of that name, chosen among its overloads by the
    /// right operand's type exactly as the method call `a.<form>(b)` would.  A plain `fn` of
    /// the name is an ordinary method and reaches nothing here (`@FR-Op-Mark`): where the type
    /// has one and no other way to answer the form, the refusal names it and the answer is
    /// `Some(u32::MAX)`, so the caller does not add a second, vaguer one.  The refusal names
    /// `written` when given, else the form's symbol.
    pub(crate) fn operator_member_as(
        &mut self,
        form: &str,
        types: &[Type],
        written: Option<&str>,
    ) -> Option<u32> {
        // `@FR-Op-Std` — the stdlib's own bodies reach the stdlib's operator definitions, never
        // a user's: nothing to look up while `default/` is parsed (each lookup builds a key).
        if self.default || types.len() != 2 || types.iter().any(Type::is_unknown) {
            return None;
        }
        // Only a program's struct or enum on the left has operator methods: asked first,
        // without allocating, since every `<` and `+` in a program comes through here.
        // A struct literal's type carries the `Rewritten` marker (built in place); the operand
        // is the type under it, or `M { c: 5 } < b` misses `M`'s method.
        // A `&` link is how an operand is BOUND, not what it holds: `p + d` on `p: &V2` is
        // `V2`'s `plus` (`@FR-Op-Left`, `@FR-B-Ref-Uniform`, @PLN236 P5-G3), ranked on the type
        // the link names on either side.
        if !matches!(
            types[0].peel_link(),
            Type::Reference(_, _) | Type::Enum(_, _, _)
        ) {
            // `@FR-Op-Home` (@C206), `@FR-Op-Left` — a built-in on the left reaches the one
            // definition the source of the right operand's type wrote for the pair; the right
            // operand's type only says where to look, and nothing is commuted.
            if matches!(
                types[1].peel_link(),
                Type::Reference(_, _) | Type::Enum(_, _, _)
            ) {
                let (l, r) = (
                    Self::operand_unlinked(&types[0]),
                    Self::operand_unlinked(&types[1]),
                );
                let d = self.data.builtin_left_operator(form, &l, &r);
                if d != u32::MAX {
                    return Some(d);
                }
            }
            return None;
        }
        let mut peeled: Vec<Type> = types.iter().map(Self::operand_unlinked).collect();
        if let Some(e) = self.op_left_enum(form, &peeled[0]) {
            peeled[0] = e;
        }
        let types = &peeled[..];
        let (Type::Reference(left, _) | Type::Enum(left, _, _)) = types[0].base() else {
            return None;
        };
        let left = *left;
        // The left type's own key (`t_<len><T>_<form>`): its one definition, or — a type with
        // several of the name — the overload set under the bare name, chosen among by
        // `@FR-Disp-Select` as `a.<form>(b)` would choose.
        // The operator is keyed by its form behind a `#` (`@FR-Op-Name`); a PLAIN method of the
        // form's name is found apart, for `(Op-Mark)`'s hint below.
        let mut key = self.data.find_op_method(u16::MAX, form, &types[0]);
        if key == u32::MAX {
            key = self.data.find_plain_method(u16::MAX, form, &types[0]);
            if key == u32::MAX {
                return None;
            }
        }
        let routed = self.data.routed_types(types);
        let op = crate::data::Data::op_key(form);
        let set_source = self.data.receiver_overload_source(&op, &types[0]);
        let chosen = if self.data.def(key).operator_form()
            && self.data.has_overload_set_in(set_source, &op)
        {
            match self.select_overload(set_source, &op, &routed) {
                crate::parser::dispatch::Selection::One(d) => d,
                crate::parser::dispatch::Selection::Ambiguous(_) => return None,
                // The set is the NAME's, across receivers: none of its members applying says
                // nothing about this receiver's own definition, which is asked below.
                crate::parser::dispatch::Selection::NoneApplicable
                | crate::parser::dispatch::Selection::NotDecidable => key,
            }
        } else {
            key
        };
        // The LEFT operand's own method (`@FR-Op-Left`), not a member some conversion reached.
        let own = self
            .data
            .visible_params(chosen)
            .first()
            .is_some_and(|t| self.names_own_type(t, left));
        if !own || self.data.visible_params(chosen).len() != 2 {
            return None;
        }
        if self.data.def(chosen).operator_form() {
            // A member that cannot take the operands is no match: the operator is refused
            // naming both types, as with no member at all, never as a bad argument of the call.
            // A template is judged by its instance (`operator_instance`).
            if self.data.def_type(chosen) != crate::data::DefType::Generic
                && self.definition_ranks(chosen, &routed).is_none()
            {
                return None;
            }
            return Some(chosen);
        }
        let (_, table_symbol, old) = Self::OPERATOR_FORMS.iter().find(|(f, _, _)| *f == form)?;
        let symbol = written.unwrap_or(table_symbol);
        if self
            .user_op_method(old, types)
            .is_none_or(|d| d == u32::MAX)
        {
            // Said on the pass that meets it: the operator search below refuses on pass 1 too.
            let t = types[0].base().source_name(&self.data);
            let r = types[1].base().source_name(&self.data);
            // The unmarked method's own result when it takes these operands: the declaration
            // to write is that one, marked.  One that takes other operands says nothing about
            // what `a ⊕ b` should answer.
            let answers = if self.data.params_fit(chosen, types) {
                self.data.def(chosen).returned().source_name(&self.data)
            } else {
                "…".to_string()
            };
            diagnostic!(
                self.lexer,
                Level::Error,
                "`{t}` has a method `{form}`, but `{symbol}` reaches only one written with \
                 `operator`: declare it `operator {form}(self: {t}, other: {r}) -> {answers}`"
            );
            return Some(u32::MAX);
        }
        None
    }

    /// `@FR-C-Var`, `@FR-Op-Left` — the type a VARIANT-typed left operand is read as when it
    /// declares no operator `form` of its own: its enum (`a = Num { v: 2 }; a + b`, `-a`,
    /// `a < b`).  `(Op-Left)` defines `a ⊕ b` by the method call of the left operand's type, and
    /// that call finds the enum's method because a variant satisfies its enum; the record is
    /// the enum's either way, so nothing is converted.  `None` keeps the operand's own type:
    /// not a variant, a variant with its own operator (chosen first), or
    /// `LOFT_NO_VARIANT_OPERATOR=1` (@PLN236 P2-G2).
    fn op_left_enum(&self, form: &str, tp: &Type) -> Option<Type> {
        let e = self.variant_parent_enum(tp)?;
        if crate::env_once!(std::env::var_os("LOFT_NO_VARIANT_OPERATOR").is_some())
            || self.data.find_op_method(u16::MAX, form, tp) != u32::MAX
            || self.data.find_plain_method(u16::MAX, form, tp) != u32::MAX
        {
            return None;
        }
        Some(if matches!(tp, Type::Optional(_)) {
            Type::optional(e)
        } else {
            e
        })
    }

    /// Does an `operator` member's `self` type `t` name the type `own`?  An instance of a
    /// generic struct is minted wherever it is spelled, so a member written for the template
    /// (`self: Pair<T>`) names one instance and the operand (`Pair<integer>`) another: both
    /// are the template's, whose members they share (`Data::method_family`, @PLN236 P5-G1).
    pub(crate) fn names_own_type(&self, t: &Type, own: u32) -> bool {
        matches!(t.base(), Type::Reference(d, _) | Type::Enum(d, _, _)
            if self.data.method_family(*d) == self.data.method_family(own))
    }

    /// An operand's type as the operator lookup ranks it: under its `Rewritten` marker and its
    /// `&` link, its `τ?` kept (an absent right operand is honoured, `@FR-Op-Left`).
    fn operand_unlinked(tp: &Type) -> Type {
        let shape = tp.peel_link().clone();
        if tp.link_nullable() {
            Type::optional(shape)
        } else {
            shape
        }
    }

    /// `@FR-Op-Back` for a UNARY form (`-x` is `x.negate()`): the operand's own `operator` method
    /// of that name taking `self` alone, `Some(u32::MAX)` when only a plain method of the name
    /// exists (`@FR-Op-Mark`, said here), `None` when the type has neither.
    pub(crate) fn operator_unary(&mut self, form: &str, symbol: &str, tp: &Type) -> Option<u32> {
        if self.default || tp.is_unknown() {
            return None;
        }
        let (Type::Reference(own, _) | Type::Enum(own, _, _)) = tp.peel_link() else {
            return None;
        };
        let mut own = *own;
        let mut operand = Self::operand_unlinked(tp);
        if let Some(e) = self.op_left_enum(form, &operand) {
            if let Type::Enum(d, _, _) = e.base() {
                own = *d;
            }
            operand = e;
        }
        let mut m = self.data.find_op_method(u16::MAX, form, &operand);
        if m == u32::MAX {
            m = self.data.find_plain_method(u16::MAX, form, &operand);
            if m == u32::MAX {
                return None;
            }
        }
        let takes = self.data.visible_params(m);
        let mine = takes.first().is_some_and(|t| self.names_own_type(t, own));
        if !mine || takes.len() != 1 {
            return None;
        }
        if self.data.def(m).operator_form() {
            return Some(m);
        }
        let t = operand.base().source_name(&self.data);
        let answers = self.data.def(m).returned().source_name(&self.data);
        diagnostic!(
            self.lexer,
            Level::Error,
            "`{t}` has a method `{form}`, but `{symbol}x` reaches only one written with \
             `operator`: declare it `operator {form}(self: {t}) -> {answers}`"
        );
        Some(u32::MAX)
    }

    /// The call a unary `operator` form lowers to, `x.negate()`; the form's type is the
    /// method's (`@FR-Op-Result`).
    pub(crate) fn unary_through_operator(
        &mut self,
        code: &mut Value,
        form: &str,
        member: u32,
        operand_tp: Type,
    ) -> Type {
        if member == u32::MAX {
            return Type::Unknown(0); // refused, named by `operator_unary`
        }
        let member = match self.operator_instance(member, form, std::slice::from_ref(&operand_tp)) {
            Ok(m) => m,
            Err(predicted) => {
                let operand = code.clone();
                return self.wrap_predicted_place_call(
                    code,
                    member,
                    &[operand],
                    std::slice::from_ref(&operand_tp),
                    predicted,
                );
            }
        };
        let mut call = Value::Null;
        let operand = code.clone();
        let tp = self.call_nr(
            &mut call,
            member,
            &[operand],
            &[operand_tp],
            true,
            &[],
            None,
        );
        *code = call;
        tp
    }

    /// `@FR-Op-Conv` (@PLN182) — `x as T` is ONE call of `x.to_<t>()` when the source type has
    /// an `operator to_<t>` answering exactly `T`; `x as text` calls `operator to_text`, with an
    /// empty spec when the type defines only the spec form.  Answers `Some(true)` when it
    /// built the call, `Some(false)` when an unmarked `fn to_<t>` exists (`@FR-Op-Mark`: the
    /// caller names it if nothing else converts), `None` otherwise.
    pub(crate) fn operator_conversion(
        &mut self,
        code: &mut Value,
        from: &Type,
        to: &Type,
    ) -> Option<bool> {
        // A program without a `to_<t>` of its own pays nothing at a cast to a scalar.  A cast
        // INTO a struct is always asked: the stdlib declares conversions (`operator
        // to_version`) without setting the flag, and the flag is not in a warm stdlib cache,
        // so a cast must not depend on whether the stdlib was parsed or loaded.
        let from = &from.unrewritten();
        let from_tv = match from.base() {
            Type::Reference(tv, _) if self.data.is_type_var_placeholder(*tv) => Some(*tv),
            _ => None,
        };
        if self.default
            || (!self.data.user_operator_conversions
                && from_tv.is_none()
                && !matches!(to.base(), Type::Reference(..)))
        {
            return None;
        }
        let name = self.data.conversion_name(to.base())?;
        let form = crate::data::Data::op_key(&format!("to_{name}"));
        if let Some(tv) = from_tv
            && !self.has_bound_for_method(&form, tv, None)
        {
            return None;
        }
        // `@FR-C-Var`, `@FR-Op-Left`: a VARIANT with no conversion of its own converts through
        // its enum's, as `a + b` reaches the enum's `plus` (@PLN236 P5-G5).
        let widened = if from_tv.is_none() {
            self.op_left_enum(crate::data::Data::form_of_key(&form), from)
        } else {
            None
        };
        let from = widened.as_ref().unwrap_or(from);
        let m = if let Some(tv) = from_tv {
            self.data.def_nr(&self.data.method_key(tv, &form, 1))
        } else {
            self.data.find_op_method(u16::MAX, &form, from.base())
        };
        if m == u32::MAX {
            // A PLAIN `fn to_<t>` is not the operator's key (`@FR-Op-Name`); found by its name,
            // it is the method `@FR-Op-Mark`'s refusal names.
            let plain = if from_tv.is_none() {
                self.data.find_plain_method(
                    u16::MAX,
                    crate::data::Data::form_of_key(&form),
                    from.base(),
                )
            } else {
                u32::MAX
            };
            return (plain != u32::MAX && !self.data.def(plain).operator_form()).then_some(false);
        }
        if !self.data.def(m).operator_form() {
            return Some(false);
        }
        if !self.data.def(m).returned().base().is_same(to.base()) {
            return None;
        }
        let src = code.clone();
        let (args, types) = if self.data.visible_params(m).len() == 2 {
            (
                vec![src, Value::Text(String::new())],
                vec![from.clone(), Type::Text(crate::data::Deps::none())],
            )
        } else {
            (vec![src], vec![from.clone()])
        };
        let tp = self.call_nr(code, m, &args, &types, true, &[], None);
        if tp == Type::Null {
            return Some(false);
        }
        // The form is the call (`@FR-Op-Result`): its result owns what `x.to_t()` would own,
        // so the `as` site takes the call's type instead of grafting the source's deps — a
        // struct the conversion built is the destination's, not a view of `x`.
        self.conv_owned_result = Some(tp);
        Some(true)
    }

    /// The `operator` form an arithmetic symbol backs, for the forms built so far.
    pub(super) fn arith_form(op: &str) -> Option<&'static str> {
        match op {
            "+" => Some("plus"),
            "-" => Some("minus"),
            "*" => Some("times"),
            "/" => Some("divided_by"),
            "%" => Some("remainder"),
            _ => None,
        }
    }

    /// `@FR-Op-Back` — `a + b`, `a - b`, `a * b` on a user type is ONE call of the left
    /// operand's `plus` / `minus` / `times`, its type and value the method's (`@FR-Op-Result`).
    pub(crate) fn arith_through_operator(
        &mut self,
        code: &mut Value,
        form: &str,
        member: u32,
        right: Value,
        right_tp: Type,
        left_tp: Type,
    ) -> Type {
        if member == u32::MAX {
            return Type::Unknown(0); // refused, named by `operator_member`
        }
        let member =
            match self.operator_instance(member, form, &[left_tp.clone(), right_tp.clone()]) {
                Ok(m) => m,
                Err(predicted) => {
                    let left = code.clone();
                    return self.wrap_predicted_place_call(
                        code,
                        member,
                        &[left, right],
                        &[left_tp, right_tp],
                        predicted,
                    );
                }
            };
        let mut call = Value::Null;
        let left = code.clone();
        let tp = self.call_nr(
            &mut call,
            member,
            &[left, right],
            &[left_tp, right_tp],
            true,
            &[],
            None,
        );
        *code = call;
        tp
    }

    /// `@FR-Op-Left` — a TEMPLATE `operator` member (`operator plus<U>(self: W, o: U)`) is
    /// reached the way the call `a.plus(b)` reaches it: instantiated at the operand types.
    /// `Err(predicted)` on the first pass, where the prediction is the whole answer.
    pub(crate) fn operator_instance(
        &mut self,
        m: u32,
        form: &str,
        types: &[Type],
    ) -> Result<u32, Type> {
        if m == u32::MAX || self.data.def_type(m) != crate::data::DefType::Generic {
            return Ok(m);
        }
        if self.first_pass {
            let predicted = self.predict_template_return(m, form, types);
            return if predicted.is_unknown() {
                Ok(u32::MAX)
            } else {
                Err(predicted)
            };
        }
        Ok(self.instantiate_template(m, form, types))
    }

    /// `@FR-Op-Order` — `a ⊕ b` for an order form ⊕ is ONE call of `a.compare(b)`, read against
    /// the `Ordering` it answers: `<` is `Less`, `>` is `Greater`, `<=` is not `Greater`, `>=`
    /// is not `Less`.
    pub(crate) fn order_through_compare(
        &mut self,
        code: &mut Value,
        operator: &str,
        cmp: u32,
        right: Value,
        right_tp: Type,
        left_tp: Type,
    ) -> Type {
        if cmp == u32::MAX {
            return Type::Boolean; // refused, named by `operator_compare`
        }
        let Ok(cmp) = self.operator_instance(cmp, "compare", &[left_tp.clone(), right_tp.clone()])
        else {
            *code = Value::Null;
            return Type::Boolean;
        };
        let mut call = Value::Null;
        let left = code.clone();
        // Reported, as the call spelling is (`@FR-Op-Result`): a nullable operand into a dense
        // parameter warns here exactly as it does in `a.compare(b)`.
        let tp = self.call_nr(
            &mut call,
            cmp,
            &[left, right],
            &[left_tp, right_tp],
            true,
            &[],
            None,
        );
        if tp == Type::Null {
            return Type::Null;
        }
        let (equal, variant) = match operator {
            "<" => (true, "Less"),
            ">" => (true, "Greater"),
            "<=" => (false, "Greater"),
            _ => (false, "Less"),
        };
        let disc = self.data.ordering_discriminant(variant);
        let read = self.cl("OpConvIntFromEnum", &[call]);
        *code = self.cl(
            if equal { "OpEqInt" } else { "OpNeInt" },
            &[read, Value::Int(disc)],
        );
        Type::Boolean
    }

    /// `@FR-Op-EnumNum`, `@C204` — `code <=> right` for two values of one plain enum: the
    /// integer comparison of their variant numbers, written into `code`.  `None` when the
    /// stdlib lacks either operator, and `code` is left as it was.
    fn compare_variant_numbers(&mut self, code: &mut Value, right: &Value) -> Option<Type> {
        let to_int = self.data.def_nr("OpConvIntFromEnum");
        let int_cmp = self
            .data
            .find_op_method(u16::MAX, "compare", &crate::data::I32);
        if to_int == u32::MAX || int_cmp == u32::MAX {
            return None;
        }
        let int = self.data.def(int_cmp).attributes[0].typedef.clone();
        let left = Value::Call(to_int, vec![code.clone()]);
        let right = Value::Call(to_int, vec![right.clone()]);
        let mut call = Value::Null;
        let tp = self.call_nr(
            &mut call,
            int_cmp,
            &[left, right],
            &[int.clone(), int],
            true,
            &[],
            None,
        );
        *code = call;
        Some(tp)
    }

    /// `@FR-Op-Order` (@PLN236 C9) — `a <=> b` is ONE call of the left operand's `operator
    /// compare`, answering its `Ordering`: the form of `compare`, which is not called by name
    /// (`@FR-Op-Name`).  A program type's member is found as `<` finds it (`operator_compare`,
    /// `@FR-Op-Left`, overloads and templates included); a built-in type's is the stdlib's.
    pub(crate) fn three_way_compare(
        &mut self,
        code: &mut Value,
        right: Value,
        right_tp: Type,
        left_tp: Type,
    ) -> Type {
        let ordering = self.data.def_nr("Ordering");
        let answer = Type::Enum(ordering, false, crate::data::Deps::none());
        if left_tp.is_unknown() || right_tp.is_unknown() {
            return answer;
        }
        // Inside a generic, the bound's `operator compare` member (`Ordered`): its stub, which
        // the monomorph resolves to each type's own, as `<` reaches `OpLt`'s.
        if let Type::Reference(tv, _) = left_tp.base()
            && self.data.is_type_var_placeholder(*tv)
        {
            let key = crate::data::Data::op_key("compare");
            let stub = if self.has_bound_for_method(&key, *tv, None) {
                self.data.def_nr(&self.data.method_key(*tv, &key, 2))
            } else {
                u32::MAX
            };
            if stub != u32::MAX {
                let mut call = Value::Null;
                let left = code.clone();
                let tp = self.call_nr(
                    &mut call,
                    stub,
                    &[left, right],
                    &[left_tp, right_tp],
                    true,
                    &[],
                    None,
                );
                *code = call;
                return if tp.is_unknown() { answer } else { tp };
            }
        }
        // `Some(u32::MAX)`: refused already, named by `operator_compare` (`@FR-Op-Mark`).
        let member = self.operator_compare(&[left_tp.clone(), right_tp.clone()], "<=>");
        let refused = member == Some(u32::MAX);
        let cmp = member.unwrap_or_else(|| self.data.find_op_method(u16::MAX, "compare", &left_tp));
        // `@FR-Op-EnumNum`, `@FR-Op-Order`, `@C204` — a plain enum's order is its declaration:
        // `a <=> b` is the comparison of the two variant numbers.
        if cmp == u32::MAX
            && !refused
            && crate::keys::enum_declared_order_enabled()
            && let (Type::Enum(l, false, _), Type::Enum(r, false, _)) =
                (left_tp.base(), right_tp.base())
            && l == r
            && let Some(tp) = self.compare_variant_numbers(code, &right)
        {
            return if tp.is_unknown() { answer } else { tp };
        }
        if cmp == u32::MAX {
            if !self.first_pass && !refused {
                let t = left_tp.base().source_name(&self.data);
                if matches!(left_tp.base(), Type::Enum(_, false, _))
                    && crate::keys::enum_declared_order_enabled()
                {
                    // `@FR-Op-EnumNum` — a plain enum's order is its own declaration's.
                    let u = right_tp.base().source_name(&self.data);
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "`<=>` orders `{t}` by its declaration, against another `{t}`; the right \
                         side is `{u}`"
                    );
                } else {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "`<=>` compares by `operator compare`, and `{t}` has none: declare \
                         `operator compare(self: {t}, other: {t}) -> Ordering`"
                    );
                }
            }
            *code = Value::Null;
            return answer;
        }
        let Ok(cmp) = self.operator_instance(cmp, "compare", &[left_tp.clone(), right_tp.clone()])
        else {
            *code = Value::Null;
            return answer;
        };
        let mut call = Value::Null;
        let left = code.clone();
        let tp = self.call_nr(
            &mut call,
            cmp,
            &[left, right],
            &[left_tp, right_tp],
            true,
            &[],
            None,
        );
        *code = call;
        if tp.is_unknown() { answer } else { tp }
    }

    /** Mutate current code when it reads a value into writing it. This is needed for assignments.
     */
    ///
    /// `@FR-E-Asgn-Compound` step 4 — `place op= e` computes `v₁ op v₂` by `@FR-E-Op`, so the
    /// operator is resolved on the PLACE's type and the RIGHT side's own type `src_tp`, exactly
    /// as the plain `place op e` is.  Typing both operands as the place's type claimed the
    /// right side was something it is not: `p.f += 1` on a `float` field handed `OpAddFloat`
    /// the integer's bits (`1.5` unchanged on the interpreter, rustc refusing the native
    /// source), and `a -= 1` over `OpMin(self: V, o: integer)` looked for `OpMin(V, V)`.
    /// Answers the composed value and its type; the caller judges the type
    /// against the place.
    /// Is `v` a comparison (`==`, `<`, …) or a short-circuit `&&` / `||` (`if a { b } else
    /// { false }`, `if a { true } else { b }`) — the operators a `??` binds looser than?
    fn is_comparison_or_logic(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::If(_, t, f) => {
                matches!(f.unspan(), Value::Boolean(false))
                    || matches!(t.unspan(), Value::Boolean(true))
            }
            Value::Call(d, _) => {
                let n = self.data.def(*d).name();
                ["OpEq", "OpNe", "OpLt", "OpLe", "OpGt", "OpGe"]
                    .iter()
                    .any(|p| n.starts_with(p))
            }
            _ => false,
        }
    }

    /// `@FR-N-Div` and its float twin `@FR-N-Domain` — does `left ⊕ divisor` answer `τ?`
    /// because ⊕ is `/` or `%` and a zero divisor yields the reserved null?  A divisor
    /// provably non-zero (a non-zero constant, a name a guard proved) keeps `τ`.  Captured
    /// before `call_op` consumes the divisor's code.
    pub(crate) fn div_is_nullable(&self, operator: &str, left: &Type, divisor: &Value) -> bool {
        (operator == "/" || operator == "%")
            && (matches!(left.base(), Type::Integer(_))
                || (crate::keys::ndomain_enabled()
                    && matches!(left.base(), Type::Float | Type::Single)))
            && !self.divisor_provably_nonzero(divisor)
    }

    /// The type an arithmetic operator's result takes, given what `call_op` typed it: `τ?`
    /// for a partial `/` or `%` ([`Self::div_is_nullable`]), and for a nullable operand
    /// riding into a value-preserving scalar op (`@FR-N-Prop` — the null already flows
    /// through at run time).  A binary operator and a compound step (`a ⊕= b`) both ask it.
    fn nullable_result(
        operator: &str,
        div_nullable: bool,
        operand_nullable: bool,
        tp: Type,
    ) -> Type {
        if div_nullable && crate::keys::pln25_dn1_enabled() {
            return Type::optional(tp);
        }
        if operand_nullable
            && !matches!(tp, Type::Optional(_))
            && matches!(tp.base(), Type::Integer(_) | Type::Float | Type::Single)
            && matches!(
                operator,
                "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" | "<<" | ">>"
            )
        {
            return Type::optional(tp);
        }
        tp
    }

    pub(crate) fn compute_op_code(
        &mut self,
        op: &str,
        to: &Value,
        val: &Value,
        f_type: &Type,
        src_tp: &Type,
    ) -> (Value, Type) {
        if op == "=" {
            return (val.clone(), src_tp.clone());
        }
        // `@FR-N-Guard` — the READ half of `a ⊕= b` reads `a` where a guard proved it present,
        // so it is typed as that read is (`τ`); the write keeps the place's declared `τ?`.
        let narrowed;
        let f_type = match to.unspan() {
            Value::Var(v)
                if self.vars.exists(*v)
                    && self.narrowed_non_null.contains(v)
                    && matches!(f_type, Type::Optional(_)) =>
            {
                narrowed = f_type.base().clone();
                &narrowed
            }
            _ => f_type,
        };
        // `@FR-Op-Compound` — `a ⊕= b` is `a = a.m(b)` for ⊕'s `operator` method m; the place
        // is read once here and written by the caller.
        if let Some(form) = Self::arith_form(op)
            && let Some(m) = self.operator_member(form, &[f_type.clone(), src_tp.clone()])
        {
            let mut code = to.clone();
            let tp = self.arith_through_operator(
                &mut code,
                form,
                m,
                val.clone(),
                src_tp.clone(),
                f_type.clone(),
            );
            return (code, tp);
        }
        let (name, operands, types) = if op == ">" {
            (
                "Lt",
                [val.clone(), to.clone()],
                [src_tp.clone(), f_type.clone()],
            )
        } else if op == ">=" {
            (
                "Le",
                [val.clone(), to.clone()],
                [src_tp.clone(), f_type.clone()],
            )
        } else {
            (
                rename(op),
                [to.clone(), val.clone()],
                [f_type.clone(), src_tp.clone()],
            )
        };
        // A refusal names the operator the author wrote, `-=`, not the internal `Min`.
        let spelled = match op {
            "+" => "+=",
            "-" => "-=",
            "*" => "*=",
            "/" => "/=",
            "%" => "%=",
            other => other,
        };
        // `@FR-W-Op` — `a ⊕= b` under the 32-bit regime is the 32-bit operation `a ⊕ b` is.
        let regime32 = self.data.width32()
            && matches!(
                op,
                "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" | "<<" | ">>"
            )
            && Self::width32_int(f_type)
            && Self::width32_int(src_tp);
        // `a ⊕= b` answers what `a ⊕ b` answers: a divisor not provably non-zero, or a
        // nullable operand, makes the composed value `τ?` (`@FR-N-Div`, `@FR-N-Prop`), so the
        // write is asked `@FR-N-Store`'s question and an inferred local widens (`@FR-N-Join`).
        let div_nullable = self.div_is_nullable(op, f_type, val);
        let operand_nullable = crate::keys::nprop_enabled()
            && (matches!(f_type, Type::Optional(_)) || matches!(src_tp, Type::Optional(_)));
        let mut code = Value::Null;
        let tp = self.call_op_as(&mut code, name, spelled, &operands, &types);
        let tp = Self::nullable_result(op, div_nullable, operand_nullable, tp);
        if regime32 && let Type::Integer(spec) = tp.base() {
            let narrow = Type::Integer(crate::narrow::IntegerSpec {
                not_null: spec.not_null,
                ..crate::narrow::IntegerSpec::i32()
            });
            let narrow = if matches!(tp, Type::Optional(_)) {
                Type::optional(narrow)
            } else {
                narrow
            };
            if !matches!(op, "&" | "|" | "^") {
                code = self.cl("OpNarrow32", &[code]);
            }
            return (code, narrow);
        }
        (code, tp)
    }

    /// Dispatch an `OpGetX` getter name to the corresponding `OpSetX` setter call.
    pub(crate) fn call_to_set_op(
        &mut self,
        name: &str,
        args: &[Value],
        code: Value,
        _op: &str,
    ) -> Value {
        // The key-write question used to be asked HERE, and that was the defect:
        // this seam is one ROUTE, not the place a write is decided.  `assign_text` builds
        // `OpSetText` without ever arriving, so a `text` key — the only kind of key a `trie`
        // has — was never asked about and re-keyed a record in silence.  The question now
        // lives once in `parse_assign_op_inner`, beside the const guard, which is the point
        // every route still passes through.  Do NOT re-add it here: it would fire twice for
        // every scalar field write.
        match name {
            "OpGetInt" => {
                // f#next = pos: seek the file AND update the stored field.  The position is
                // evaluated ONCE: a seek on a file with no handle open moves `#next` itself, so
                // `f#next = f#next + n` evaluated twice stepped `n` twice (a copy of an opened
                // record has no handle either).  A literal or a variable reads the same
                // twice and is left as it is.
                if args[1] == Value::Int(16)
                    && let Value::Var(v_nr) = &args[0]
                    && self.is_file_var(*v_nr)
                {
                    let mut steps = Vec::new();
                    let pos = if matches!(code.unspan(), Value::Int(_) | Value::Var(_)) {
                        code
                    } else {
                        let tmp = self.create_unique("_next", &crate::parser::fit::fit_var_type());
                        self.vars.defined(tmp);
                        steps.push(v_set(tmp, code));
                        Value::Var(tmp)
                    };
                    // The operator is `seek`'s other spelling: a negative (or null) position
                    // changes nothing, as `seek` answers false for it (loft#2874).
                    let seek = vec![
                        self.cl("OpSeekFile", &[args[0].clone(), pos.clone()]),
                        self.cl("OpSetInt", &[args[0].clone(), args[1].clone(), pos.clone()]),
                    ];
                    steps.push(Value::If(
                        Box::new(self.cl("OpLeInt", &[Value::Int(0), pos])),
                        Box::new(v_block(seek, Type::Void, "seek")),
                        Box::new(Value::Null),
                    ));
                    return Value::Insert(steps);
                }
                self.cl("OpSetInt", &[args[0].clone(), args[1].clone(), code])
            }
            "OpGetByte" => self.cl(
                "OpSetByte",
                &[args[0].clone(), args[1].clone(), args[2].clone(), code],
            ),
            // #334: the nullable byte pair (sentinel-translating twin).
            "OpGetByteNullable" => self.cl(
                "OpSetByteNullable",
                &[args[0].clone(), args[1].clone(), args[2].clone(), code],
            ),
            "OpGetEnum" => self.cl("OpSetEnum", &[args[0].clone(), args[1].clone(), code]),
            // @PLN17: byte-stored boolean write, storing the u8 form 0/1/255 directly.
            "OpGetBoolean" => self.cl("OpSetBoolean", &[args[0].clone(), args[1].clone(), code]),
            "OpGetShort" => self.cl(
                "OpSetShort",
                &[args[0].clone(), args[1].clone(), args[2].clone(), code],
            ),
            // not-null 2-byte field write — reuses the raw `(val - min)` store
            // (the read twin `OpGetShortFull` decodes without a sentinel).
            //
            // All three 2-byte readers share `OpSetShortRaw`'s `(val - min)` store; only
            // their sentinel decode differs.  `OpGetShortRaw` is the narrow-VECTOR
            // element reader, and its absence here is why `v[i] = x` on a
            // `vector<u16>`/`vector<i16>` failed to compile ("Cannot assign to attribute
            // on type 'OpGetShortRaw'") while the same write to a `u16` struct FIELD —
            // which reads through `OpGetShort`/`OpGetShortFull` — compiled fine.
            // `OpGetShortSpare` is the fourth reader of that one store (loft#1615): a
            // non-null two-byte type that kept a top code decodes it as null, and writes
            // `(val - min)` like the other three — `data::NarrowSlot::set_op` says the same
            // thing on the emission side, and leaving it out of this arm reproduces the
            // defect the comment above documents, as `s.y -= 1` on such a field.
            "OpGetShortFull" | "OpGetShortRaw" | "OpGetShortSpare" => self.cl(
                "OpSetShortRaw",
                &[args[0].clone(), args[1].clone(), args[2].clone(), code],
            ),
            "OpGetInt4" => self.cl("OpSetInt4", &[args[0].clone(), args[1].clone(), code]),
            // The unsigned 4-byte pair, one width up from the `OpGetShortRaw` arm above:
            // both readers share `OpSetInt4Raw`'s store and neither takes a `min`, so the
            // shape is `OpGetInt4`'s (ref, fld, val).  Omitting either here reproduces
            // exactly the defect that arm documents — the write side reports "Cannot
            // assign to attribute on type 'OpGetInt4Raw'" and `v[i] = x` stops compiling.
            "OpGetInt4Raw" | "OpGetInt4Full" => {
                self.cl("OpSetInt4Raw", &[args[0].clone(), args[1].clone(), code])
            }
            "OpGetFloat" => self.cl("OpSetFloat", &[args[0].clone(), args[1].clone(), code]),
            "OpGetSingle" => self.cl("OpSetSingle", &[args[0].clone(), args[1].clone(), code]),
            // Plan-22 phase 02d-iv — character / text cell writes
            // route through OpSetCharacter / OpSetText (3-arg
            // shape: ref, fld, val).  Mirrors the existing
            // OpGetInt → OpSetInt mapping above.  Required by
            // 02d-iii's auto-deref'd LHS pattern for boxed-
            // scalar locals + closure-body writes.
            "OpGetCharacter" => {
                self.cl("OpSetCharacter", &[args[0].clone(), args[1].clone(), code])
            }
            "OpGetText" => self.cl("OpSetText", &[args[0].clone(), args[1].clone(), code]),
            "OpGetField" => code,
            "OpSizeFile" => {
                // f#size = n: delegate to set_file_size which validates format and sign.
                let fn_nr = self.data.def_nr("t_4File_set_file_size");
                if fn_nr == u32::MAX {
                    if !self.first_pass {
                        diagnostic!(self.lexer, Level::Error, "set_file_size is not defined");
                    }
                    Value::Null
                } else {
                    Value::Call(fn_nr, vec![args[0].clone(), code])
                }
            }
            _ => {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Cannot assign to attribute on type '{name}'"
                    );
                }
                Value::Null
            }
        }
    }

    /// Is the next token one that cannot begin a value — a separator, a closer, the end of
    /// the input, a binary-only operator or the postfix `?`?  Asked where a value is REQUIRED
    /// (the right of an operator or of an assignment), so a missing one is named instead of
    /// read as nothing (`@FR-G-Prec`): `k = or true` once compiled to `null or true`, and
    /// `n * * 4` was refused as a missing argument of `OpMulInt`.  Of the binary operators
    /// only `-` (negation), `&` (a link) and `|` (a lambda) also open an operand.
    pub(crate) fn operand_absent(&mut self) -> bool {
        // After a fatal lexing error (an unterminated string) the input ends where the
        // error is, so a missing value there is that error's echo, not a second fault.
        if self.lexer.diagnostics().level() == Level::Fatal {
            return false;
        }
        [";", "}", ")", "]", ",", "?"]
            .iter()
            .any(|t| self.lexer.peek_token(t))
            || self.lexer.peek().has == crate::lexer::LexItem::None
            // The binary operators that also START a value: a negation, a `&` link, a closure
            // `|x| …` — and `|| …`, a closure with no parameters.
            || self
                .peek_binary_operator()
                .is_some_and(|(_, op)| !matches!(op, "-" | "&" | "|" | "||"))
    }

    /// The binary operator the next token is, and its level in `OPERATORS`, by one
    /// lookup on the token's text.  Matches exactly what `has_token` matches (a
    /// `LexItem::Token`, keywords included).
    /// Is the next token a comparison (`==` … `<=>`, `OPERATORS`' level 3)?  A name read just
    /// before one is that comparison's left operand, not the value of the whole expression.
    pub(crate) fn next_is_comparison(&self) -> bool {
        matches!(self.peek_binary_operator(), Some((3, _)))
    }

    pub(crate) fn peek_binary_operator(&self) -> Option<(usize, &'static str)> {
        let crate::lexer::LexItem::Token(t) = &self.lexer.peek().has else {
            return None;
        };
        OPERATORS
            .iter()
            .enumerate()
            .find_map(|(level, ops)| ops.iter().find(|op| *op == t).map(|op| (level, *op)))
    }

    /// The binary operators of one expression (`formal/grammar.md` `@FR-G-Prec` / `@FR-G-Assoc`),
    /// starting at level `precedence`: everything looser than that is left to the caller.
    ///
    /// Precedence climbing: the operand first, then a RUN per level an operator
    /// stands at — [`Self::level_run`] consumes every consecutive operator of its level (each
    /// right operand parsed one level tighter, or at its own level for the right-associative
    /// `**` and `??`), so when it returns the next operator is LOOSER, a tighter one having gone
    /// to a right operand.  The levels therefore strictly descend: a run is entered only below
    /// the last one, and never below `precedence`.  Every run reads the expression's entry
    /// `orig_var` and `operand_pos`.  An operand costs one call here, not one per level.
    pub(crate) fn parse_operators(
        &mut self,
        var_tp: &Type,
        code: &mut Value,
        parent_tp: &mut Type,
        precedence: usize,
    ) -> Type {
        if precedence >= OPERATORS.len() {
            return self.parse_primary(var_tp, code, parent_tp);
        }
        if precedence == 0 && !crate::keys::coalesce_left_assoc() {
            self.open_coalesce_group();
        }
        let orig_var = if let Value::Var(nr) = code {
            *nr
        } else {
            u16::MAX
        };
        // A field destination (a literal's field, a field assignment): an operand literal is
        // built straight into it, which a `+` chain then continues (`parse_append_vector`).
        let orig_dest = self.is_field(code).then(|| code.clone());
        let operand_pos = *self.lexer.peek_pos();
        let assigned = self.first_operand();
        let mut current_type = self.parse_primary(var_tp, code, parent_tp);
        if assigned {
            match self.peek_binary_operator() {
                Some((_, next)) => self.opens_with_place(code, next),
                None => self.warn_given_itself(code, &current_type, &operand_pos),
            }
        }
        let mut ceiling = OPERATORS.len();
        loop {
            // `is` stands at the comparison level: `level_run` reads it there when no
            // comparison operator follows.  `@FR-E-Is`: its left operand is the value already
            // parsed here, reduced once; the variant on the right is a name, not an operand.
            let next = self
                .peek_binary_operator()
                .or_else(|| self.lexer.peek_token("is").then_some((3, "is")));
            let Some((level, _)) = next else {
                return current_type;
            };
            // A void left operand followed by an operator that can begin the next statement
            // needs no case here: its run returns without reading it, and the same level is
            // then not entered again, so the operator is left for what follows.
            if level < precedence || level >= ceiling {
                return current_type;
            }
            // loft#2754 — `??` after a run of `||`, `&&` or a comparison at THIS operand: its
            // left side is that whole test, unparenthesised (a parenthesised one is a primary
            // and leaves `ceiling` untouched).  Levels 1–3 of `OPERATORS`.
            self.coalesce_lhs_is_test = level == 0 && (1..=3).contains(&ceiling);
            current_type = self.level_run(
                var_tp,
                code,
                parent_tp,
                level,
                current_type,
                orig_var,
                orig_dest.as_ref(),
                operand_pos,
            );
            self.coalesce_lhs_is_test = false;
            ceiling = level;
        }
    }

    /// The operand of a prefix `&`.  `@C183` — a `&` of a present head-node local links its
    /// field, as its `&` hand-on does (`Parser::head_cell_unnarrow`): a link re-pointed along
    /// `next` must reach the absent end, which the record in the field cannot hold.
    fn parse_amp_operand(&mut self, var_tp: &Type, code: &mut Value, parent_tp: &mut Type) -> Type {
        let mut t = self.parse_part(var_tp, code, parent_tp);
        if !self.first_pass {
            self.head_cell_unnarrow(code, &mut t);
        }
        t
    }

    /// The operand of an expression: a prefix `&<place>` or whatever [`Self::parse_part`]
    /// reads: what every binary operator stands between.
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per prefix form of an operand, read in the order the grammar tries them"
    )]
    fn parse_primary(&mut self, var_tp: &Type, code: &mut Value, parent_tp: &mut Type) -> Type {
        // @C81 — `&` stays one token; its position decides reference or bitwise-and.
        // @PLN87 B-Ref-AnnotationOnly — the FIRST primary of a binding RHS (or of a
        // statement) consumes the head marker; every operand after it sees `false`.
        // Taken before the `&` test so a non-`&` head (`1` in `1 + &a`, the `(` in
        // `(&a)`, a call receiver) consumes it too — that is what makes the `&`
        // arriving later a sub-expression use rather than the whole RHS.
        let at_head = std::mem::take(&mut self.amp_head);
        // @PLN25 — `expr_not_null` says "the field access JUST parsed is non-null", for
        // the operator right after that access; a new operand is never that access.  Without
        // this reset the marker a `d.items` read left set rode into the next operand — a call
        // argument `h(d.items, k ?? 7)`, a tuple element, `d.items += [k ?? 7]` — and the `??`
        // on a plain `k` was reported redundant under the name 'items' while its default was
        // in use (loft#2302).  The `=>` and statement boundaries reset it for the same reason.
        self.expr_not_null = false;
        self.expr_not_null_name.clear();
        // @PLN87 — a PREFIX `&<lvalue>` is a reference-to, distinct from the binary
        // `&` (bitwise-and "Land"). The binary form only ever sits BETWEEN operands,
        // so a `&` seen here at an operand START is the prefix: it flags the `&`-ness
        // via `amp_pending` so `parse_assign_op` can lower a scalar reference to
        // `OpCreateStack`. (`&&` is its own token, so this never mis-fires on
        // logical-and.)
        let amp_start = {
            let p = self.lexer.peek_pos();
            (p.line, p.pos)
        };
        if self.lexer.has_token("&") {
            self.amp_pending = true;
            if at_head == AmpHead::StoredRefField {
                self.amp_stored = super::AmpStored::Open;
            }
            let t = self.parse_amp_operand(var_tp, code, parent_tp);
            // `@FR-B-Ref-StoredRef`, `@FR-N-Present` — `&x!` stored is the place `x`, or a halt.
            let asserted = matches!(
                std::mem::take(&mut self.amp_stored),
                super::AmpStored::Asserted(v) if v == *code
            );
            // `@FR-E-Eq`, @C91 — `&a == &b` asks whether two names are ONE record.  A `&`
            // just before a `==` / `!=`, or opening the right operand of one, is recorded
            // rather than refused; the comparison claims it only when it is that whole
            // operand, and refuses it otherwise (`handle_operator`).
            if self.lexer.peek_token("==")
                || self.lexer.peek_token("!=")
                || self.eq_rhs_at == Some(amp_start)
            {
                self.amp_pending = false;
                let end = {
                    let p = self.lexer.peek_pos();
                    (p.line, p.pos)
                };
                self.amp_identity = Some(super::AmpIdentity {
                    start: amp_start,
                    end,
                    place: Self::is_amp_place(code, &self.data),
                });
                return t;
            }
            // @C77 — `&` binds a live reference, and only as a bind's whole right-hand side.
            // @PLN87 — `&` is a binding marker, NOT a general operator.  It is valid
            // ONLY as the WHOLE right-hand side of an assignment (`a = &b`), which —
            // since loft statements are `;`-terminated — is always followed by `;`
            // (a block-final reference `{ … &x }` by `}`).  `parse_part` has consumed
            // the whole lvalue, so the NEXT token classifies the use:
            //   `=`/`+=`/…  → `&` on the assignment TARGET (`&var = …`)   [error]
            //   not `;`/`}` → `&` as a sub-expression / argument          [error]
            //   `;`/`}`     → a valid binding RHS → check the operand is a PLACE (#1)
            // (Local peek; avoids the global `amp_pending` flag which leaks.)
            if !self.first_pass {
                let next_assign = self.lexer.peek_token("=")
                    || self.lexer.peek_token("+=")
                    || self.lexer.peek_token("-=")
                    || self.lexer.peek_token("*=")
                    || self.lexer.peek_token("%=")
                    || self.lexer.peek_token("/=");
                // What ENDS the operand depends on the position the head opened in.
                // A statement ends at `;` (a block-final one at `}`); a struct-literal
                // field value ends at the `,` before the next field just as well.
                // `@FR-B-Ref-StoredRef` admits the `&` on the strength of the FIELD'S
                // TYPE and conditions it on nothing else, so a `reference<τ>` field
                // that is not the LAST field in the literal is the same legal position
                // — `TrailNN { l: &pool[0], n: 4 }`.  Reading only `;`/`}` refused it,
                // which made the rule's one admitted position depend on field order.
                let next_terminates = self.lexer.peek_token(";")
                    || self.lexer.peek_token("}")
                    || (at_head == AmpHead::StoredRefField && self.lexer.peek_token(","));
                // An invalid `&` must not stay "pending": clear the flag in each
                // error branch so it cannot leak into `parse_assign_op`'s
                // reference-lowering (1160) or the D-bind-7 bare-statement guard
                // in `parse_assign` (which would then double-report).  Only the
                // accepted case (terminates AND is a place) keeps `amp_pending`
                // true, to be consumed by the binding that follows.
                if next_assign {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "`&` cannot appear on the left of an assignment — it marks a \
                             binding as a link to its source at the binding site (`x = &src`), \
                             not an assignment target; drop the `&` (the binding is already linked)"
                    );
                    self.amp_pending = false;
                } else if !next_terminates || at_head == AmpHead::No {
                    // `next_terminates` alone accepts the LAST operand of any
                    // expression (`b = 1 + &a;`, `b += &a;`, `S { x: &a }`, a
                    // block-final `{ 1 + &a }`) — it only proves nothing FOLLOWS
                    // the `&`, not that nothing PRECEDED it.  `at_head` supplies
                    // the other half, so the pair is total.
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "`&` is not a general operator — it binds a reference only as the \
                             whole right-hand side of an assignment (`a = &b`). Pass a `&` \
                             parameter WITHOUT `&` (`f(x)`, the reference comes from the \
                             parameter type); do not use `&` in an argument or sub-expression"
                    );
                    self.amp_pending = false;
                } else if let Value::Var(v) = code.unspan()
                    && self.vars.is_loop_word(*v)
                {
                    // `@FR-I-LoopWord` — a link to a loop word is a write past it.
                    let v = *v;
                    self.refuse_loop_word_write(v);
                    self.amp_pending = false;
                } else if let Value::Call(d, args) = code.unspan()
                    && self.data.def(*d).name() == "OpGetInt"
                    && let [Value::Var(file), Value::Int(8)] = args.as_slice()
                    && self.is_file_var(*file)
                {
                    // `p = &f#offset` is a write past it too.
                    let file = *file;
                    self.refuse_file_offset_write(file);
                    self.amp_pending = false;
                } else if let Some((want, got)) = self.amp_annotation_mismatch(var_tp, &t) {
                    // loft#1639 — `(B-Ref-Intro)` gives the bound variable `&(typeof a)`, so
                    // the link's type comes from the TARGET; `(C-Ref)` converts `τ ↔ &τ` at
                    // ONE τ and has no conversion for a different one.  Unenforced, the link
                    // read and wrote the target's slot at the ANNOTATION's width and bias and
                    // handed the stored code back as a value: `pb: &u16 = &(b: i8 = -1)` read
                    // `127`, the raw byte, and `pf = 5` through it left `f == -123`.
                    // `--native` did not compile at all (`*mut u16 = addr_of_mut!(var_a)`).
                    //
                    // `u8` was the one shape that read correctly, because its bias is zero and
                    // its encoding is the identity — the covered spelling is the one that
                    // cannot fail, which is why this survived.
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a `&` link takes its target's type, so the annotation `&{want}` cannot \
                             re-type a link to a `{got}` — they are different ranges, and the link \
                             would read the stored bytes at the wrong width. Drop the annotation \
                             (`p = &x` takes the target's type), or write `&{got}`"
                    );
                    self.amp_pending = false;
                } else if !Self::is_amp_place(code, &self.data)
                    && matches!(t.base(), Type::Tuple(_))
                {
                    self.refuse_tuple_value_link();
                    self.amp_pending = false;
                } else if matches!(code.unspan(), Value::Block(bl) if bl.name == Self::VARIANT_FIELD)
                {
                    // `@FR-C-Var`, loft#2441 — the tag-switching read of a field the variants lay
                    // out at different offsets names no single place, so it takes no link, as it
                    // takes no write; say that, not "a temporary".
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "this field sits at a different offset in each variant that declares it, \
                         so a `&` link through the enum cannot name one place — declare it \
                         FIRST in every variant, so they lay it out at one offset, or link it \
                         where the variant is known (`if e is V {{ x = &e.f; … }}`)"
                    );
                    self.amp_pending = false;
                } else if matches!(code.unspan(), Value::Block(bl) if bl.name == Self::TV_FIELD)
                    && !self.is_open_slot_repoint(code)
                {
                    self.refuse_open_field_link();
                } else if !Self::is_amp_place(code, &self.data)
                    && !asserted
                    && !self.is_open_slot_repoint(code)
                {
                    // #1 — a valid binding RHS still needs a PLACE operand.
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "`&` requires an addressable operand — a variable, struct field, \
                             or vector element — not a temporary (a literal, computed value, \
                             or call result)"
                    );
                    self.amp_pending = false;
                } else if crate::vp_census::on() {
                    // @PLN236 value-or-place census: a link made of a binder, a `&` stored.
                    let source = match code.unspan() {
                        Value::Var(v) => *v,
                        _ => u16::MAX,
                    };
                    if at_head == AmpHead::StoredRefField {
                        self.vp_report("amp-store", source, "reference field");
                    }
                    if let Some(binder) = self.vp_binder(source)
                        && binder != "linkparam"
                    {
                        self.vp_report(&format!("link-of:{binder}"), source, "bind");
                    }
                }
            }
            return t;
        }
        self.parse_part(var_tp, code, parent_tp)
    }

    /// [`Self::level_run_inner`], with the depth its chained operators took given back.
    #[expect(
        clippy::too_many_arguments,
        reason = "one level's run state, passed whole"
    )]
    fn level_run(
        &mut self,
        var_tp: &Type,
        code: &mut Value,
        parent_tp: &mut Type,
        precedence: usize,
        current_type: Type,
        orig_var: u16,
        orig_dest: Option<&Value>,
        operand_pos: Position,
    ) -> Type {
        // The levels the run's operators took (`enter_depth`) end with the run.
        let depth = self.parse_depth;
        let sign = self
            .peek_binary_operator()
            .map(|(_, op)| (op, *self.lexer.peek_pos(), operand_pos));
        let t = self.level_run_inner(
            var_tp,
            code,
            parent_tp,
            precedence,
            current_type,
            orig_var,
            orig_dest,
            operand_pos,
        );
        self.last_operator = sign;
        self.parse_depth = depth;
        t
    }

    /// One level's operators of an expression whose left operand is already in `code`: every
    /// consecutive operator of level `precedence`, with the state that lives for one such run —
    /// the `+` chain of text / vector operands lowered once, the comparison that may not chain,
    /// `is` at the comparison level.  Returns when the next token is no operator of this level.
    // @F37 — operator set (arithmetic/comparison/logical/bitwise/unary, precedence, **)
    #[expect(clippy::too_many_lines, reason = "inherited")]
    #[expect(
        clippy::too_many_arguments,
        reason = "one level's run state, passed whole"
    )]
    fn level_run_inner(
        &mut self,
        var_tp: &Type,
        code: &mut Value,
        parent_tp: &mut Type,
        precedence: usize,
        mut current_type: Type,
        orig_var: u16,
        orig_dest: Option<&Value>,
        operand_pos: Position,
    ) -> Type {
        let mut ls = Vec::new();
        // @PLN102 pre-freeze — comparison operators are NON-ASSOCIATIVE.  A chain like
        // `a == b == c` (or `a < b < c`) parses as `(a == b) == c`, silently comparing a
        // BOOLEAN to the third operand — a classic footgun.  Reject the second comparison at
        // this level; the explicit `(a == b) == c` still works (its inner compare is a
        // separate parse inside the paren primary), as does `a < b && b < c`.
        let mut compared_at_this_level = false;
        loop {
            // a void left operand cannot have any binary operator
            // applied to it. Returning early prevents the pratt loop from
            // consuming a token that's actually the start of the *next*
            // statement — e.g. `if cond { return 0; }\n -1` where `-1` is
            // the function's tail expression, not `void - 1`.
            //
            // An operator that cannot BEGIN an expression is not that ambiguity: after a void
            // operand it is this operand's, and the program is wrong.  Returning here left the
            // operator unread, so `assert(f(v) == 5, …)` reported the `)` it then expected
            // and three errors after it, and never that `f(v)` has no value.  Name it, and
            // read the right-hand side so the parse stays aligned.
            if matches!(current_type, Type::Void) {
                let at = *self.lexer.peek_pos();
                let Some(op) = self
                    .peek_binary_operator()
                    .filter(|(level, op)| *level == precedence && VOID_LEFT_OPERATORS.contains(op))
                    .map(|(_, op)| op)
                else {
                    return current_type;
                };
                self.lexer.has_token(op);
                if !self.first_pass {
                    diagnostic_at!(
                        self.lexer,
                        &at,
                        Level::Error,
                        "`{op}` needs a value on its left, and the expression before it answers nothing"
                    );
                }
                let mut rhs = Value::Null;
                let mut rhs_parent = Type::Unknown(0);
                self.parse_operators(&Type::Unknown(0), &mut rhs, &mut rhs_parent, precedence + 1);
                current_type = if precedence <= 3 && op != "??" {
                    Type::Boolean
                } else {
                    Type::Unknown(0)
                };
                *code = Value::Null;
                continue;
            }
            // Plan-07 phase 1, step 1.B.1 — capture the operator's source
            // position *before* `has_token` consumes it.  `op_pos` is then
            // threaded into `handle_operator` so the resulting Value::Span
            // points at the operator token (e.g. the `/`), not at whatever
            // the lexer drifted to while parsing the RHS.
            let op_pos = *self.lexer.pos();
            let op_start = {
                let p = self.lexer.peek_pos();
                (p.line, p.pos)
            };
            let mut operator = "";
            if let Some((level, op)) = self.peek_binary_operator()
                && level == precedence
            {
                self.lexer.has_token(op);
                operator = op;
            }
            // `3 + ;` — an operator with nothing on its right.  Reported here, by name, where
            // the right operand is missing; left to run on, the operator's call was built with
            // one argument and refused as "missing argument for parameter 'v2' of `OpAddInt`".
            // `a + +b` keeps its own diagnostic ("'++' is not a valid operator"), written
            // just below where the second `+` is consumed.
            let double_plus = operator == "+" && self.lexer.peek_token("+");
            if !operator.is_empty() && !double_plus && self.operand_absent() {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Expected a value after `{operator}`"
                );
                // A stray `?` (`n ??? 4`) is read past, so the operand after it parses and
                // the line is refused once rather than again at its `;`.
                if !self.lexer.has_token("?") {
                    *code = Value::Null;
                    current_type = Type::Unknown(0);
                    continue;
                }
            }
            if operator.is_empty() {
                // `expr is [not] V₁ | V₂` — variant check at comparison precedence.
                // Returns boolean: true if (or for `is not`, unless) the enum value matches.
                if precedence == 3 && self.lexer.has_token("is") {
                    let save_not = self.lexer.link();
                    let negated = if self.lexer.has_identifier().as_deref() == Some("not") {
                        true
                    } else {
                        self.lexer.revert(save_not);
                        false
                    };
                    if let Some(variant_name) = self.lexer.has_identifier() {
                        current_type =
                            self.parse_is_variant(code, &current_type, &variant_name, negated);
                    } else {
                        // A value after `is` (`x is 3`): read it as the operand the author
                        // wrote, so the condition ends where they ended it and the body that
                        // follows is not mistaken for this operand — otherwise every brace
                        // after it cascades into "Expect token" errors that name nothing here.
                        let mut operand = Value::Null;
                        let mut operand_parent = Type::Unknown(0);
                        self.parse_part(&Type::Unknown(0), &mut operand, &mut operand_parent);
                        if !self.first_pass {
                            diagnostic!(
                                self.lexer,
                                Level::Error,
                                "`is` tests an enum variant (`x is Circle`); to compare with a value, write `==`"
                            );
                        }
                        *code = Value::Null;
                        current_type = Type::Unknown(0);
                    }
                    continue;
                }
                if !ls.is_empty() {
                    // Unwrap RefVar(Text) for text_return work buffer loop variables
                    let effective_type = if let Type::RefVar(inner) = &current_type {
                        if matches!(**inner, Type::Text(_)) {
                            *inner.clone()
                        } else {
                            current_type.clone()
                        }
                    } else {
                        // @PLN25 slice (c): peel `Optional` so a `text?` accumulator enters
                        // the concat path (the nullable-left propagate wrap fires below).
                        current_type.base().clone()
                    };
                    if matches!(effective_type, Type::Text(_) | Type::Character) {
                        // Peeled: a `character?` left operand is a character too (loft#1945) —
                        // unpeeled it took the text path and appended a code point as a text.
                        if effective_type == Type::Character {
                            // a Character variable cannot serve as an OpAppendText
                            // destination.  Prepend it to the parts list and use an empty
                            // text literal as the first operand so parse_append_text
                            // creates a fresh work text.
                            ls.insert(0, (code.clone(), Type::Character));
                            *code = Value::Text(String::new());
                            return self.parse_append_text(
                                code,
                                &Type::Text(crate::data::Deps::none()),
                                &ls,
                                u16::MAX,
                            );
                        }
                        // P223: `orig_var` was captured BEFORE the recursive
                        // `parse_operators` filled `code`.  When the LHS of an
                        // assignment is `s` (so `code` started as `Var(s)`) and
                        // the RHS is a literal-first concat like `"hello " + s`,
                        // `code` ends up as `Text("hello ")` after recursion —
                        // but `orig_var` still points at `s`.  Passing this
                        // stale `orig_var` makes `parse_append_text` use `s` as
                        // the accumulator and emit `OpAppendText(s, "hello ")`
                        // as the first op, which (combined with the
                        // `assign_text` self-reference clear) destroys `s`'s
                        // original content before the second append reads it.
                        // Fall back to a fresh work-text whenever `code`
                        // (unspanned) no longer is `Var(orig_var)`.
                        let effective_orig = if orig_var != u16::MAX
                            && !matches!(code.unspan(), Value::Var(v) if *v == orig_var)
                        {
                            u16::MAX
                        } else {
                            orig_var
                        };
                        return self.parse_append_text(code, &current_type, &ls, effective_orig);
                    } else if matches!(current_type, Type::Vector(_, _)) {
                        return self.parse_append_vector(
                            code,
                            &current_type,
                            &ls,
                            orig_var,
                            orig_dest,
                        );
                    } else if let Type::RefVar(inner) = &current_type
                        && matches!(**inner, Type::Vector(_, _))
                    {
                        return self.parse_append_vector(code, inner, &ls, orig_var, orig_dest);
                    } else if matches!(current_type.base(), Type::Vector(_, _)) {
                        // A NULLABLE vector reaches none of the arms above, and the
                        // fall-through returns the left operand — so `a + b` over two
                        // `vector<T>?`s answered `a`, silently, on both backends.
                        //
                        // Concatenating them is not the fix: the nullable TEXT form
                        // directly above propagates null (`null + "x"` is null), and a
                        // vector has no such lowering to be consistent with yet.  Refuse
                        // it, and name the discharge that already works, rather than
                        // inventing the answer here or keeping the wrong one.
                        // Unguarded by pass, like the vector arms above: the verdict reads
                        // only the resolved left type, so pass 1 can stay silent where the
                        // type is still `Unknown` but never contradict pass 2.  A pass-2-only
                        // diagnostic would go missing in any file that already aborts on
                        // pass 1, which is exactly where the expected-error suite lives.
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "cannot concatenate a nullable `{}` — discharge the `?` \
                             first (`(a ?? []) + (b ?? [])`), since a null operand has \
                             no defined result for a vector",
                            current_type.source_name(&self.data)
                        );
                        return current_type;
                    }
                }
                return current_type;
            }
            // The left operand's abstract alias; checked against the right's below.
            let left_fact = std::mem::take(&mut self.operand_fact);
            // `@FR-E-Eq` — a recorded `&<operand>` is the LEFT side of `&a == &b` only when it
            // spans this whole operand, from `operand_pos` to the operator.
            if let Some(amp) = self.amp_identity.take() {
                let whole = amp.start == (operand_pos.line, operand_pos.pos)
                    && amp.end == op_start
                    && matches!(operator, "==" | "!=");
                if whole {
                    self.eq_amp_left = Some(amp);
                } else {
                    self.refuse_amp_operand();
                }
            }
            // @PLN102 — non-associative comparison guard (see `compared_at_this_level`).
            if matches!(operator, "==" | "!=" | "<" | "<=" | ">" | ">=" | "<=>") {
                if compared_at_this_level && self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "comparison operators do not chain — `{operator}` follows another \
                         comparison, which would compare a boolean to the next operand; \
                         parenthesise (e.g. `(a == b) == c`) or combine with `&&` \
                         (e.g. `a < b && b < c`)"
                    );
                }
                compared_at_this_level = true;
            }
            self.known_var_or_type(code, &operand_pos);
            // Detect '++': not a valid operator in loft. Consume the extra '+',
            // emit an error, and continue as if a single '+' was written.
            if operator == "+" && self.lexer.has_token("+") && !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "'++' is not a valid operator — use '+' for concatenation or addition"
                );
            }
            // `@FR-Slice-Value` — a slice that starts a `+` is the fresh vector of its range,
            // the copy a bind would make of it, so `v[..-1] + [x]` concatenates.
            if operator == "+"
                && ls.is_empty()
                && let Type::Iterator(elm, ..) = current_type.base()
            {
                let want = Type::Vector(elm.clone(), crate::data::Deps::none());
                let is_tp = current_type.clone();
                if let Some(vt) = self.iterator_as_vector(code, &is_tp, &want) {
                    current_type = vt;
                }
            }
            // Unwrap RefVar(Text) for the + text concatenation check
            // `@FR-Op-Left` — a `&vector` on the left joins as the vector it names (`walls +
            // [w]`, `@FR-Col-Concat`); the RefVar arm of the dispatch below reads it in place.
            let eff_type_for_plus = if let Type::RefVar(inner) = &current_type {
                if matches!(**inner, Type::Text(_) | Type::Vector(_, _)) {
                    *inner.clone()
                } else {
                    current_type.clone()
                }
            } else {
                // @PLN25 slice (c): peel `Optional` so a nullable LEFT operand of `+`
                // (`text?`) accumulates into the concat instead of falling to the generic
                // operator lookup (the "No matching operator '+' on 'text?'" reject).
                current_type.base().clone()
            };
            if operator == "+"
                && matches!(
                    eff_type_for_plus,
                    Type::Text(_) | Type::Character | Type::Vector(_, _)
                )
            {
                // Each chained operator is one level of depth for the rest of the run
                // (`crate::limits`); `level_run` gives the levels back when the run ends.
                if !self.enter_depth() {
                    *code = Value::Null;
                    return Type::Unknown(0);
                }
                let mut second_code = Value::Null;
                // @FR-Col-Concat — a vector operand is a value of its own, appended into the concat's
                // accumulator: it is not built in the destination's store.  Parsed under the
                // destination's parent (a struct field's record), a literal operand took that
                // record as its store and never minted one (`S { v: a + [6] }`).
                let mut own_parent = Type::Unknown(0);
                let operand_parent = if matches!(eff_type_for_plus, Type::Vector(_, _)) {
                    &mut own_parent
                } else {
                    &mut *parent_tp
                };
                // …and its elements are the left operand's, so a literal is built as those:
                // `f + [7]` over a `vector<float>` is a list of floats wherever it stands.
                let left_tp = eff_type_for_plus.without_deps();
                let of_left = matches!(&left_tp, Type::Vector(elem, _)
                    if !elem.any_node(&mut |t| t.is_unknown()));
                let operand_tp = if of_left { &left_tp } else { var_tp };
                // …also inside parentheses and in the arms of an `if` or a `match`, which read
                // the expected type as a bound local's do.
                let outer = of_left.then(|| std::mem::replace(&mut self.expected, left_tp.clone()));
                let around = self.stands_in(IN_JOIN);
                let mut tp = self.parse_operators(
                    operand_tp,
                    &mut second_code,
                    operand_parent,
                    precedence + 1,
                );
                self.stands_again(around);
                if let Some(outer) = outer {
                    self.expected = outer;
                }
                // …and so is a slice joined onto a vector (`[x] + v[1..]`).
                if let Type::Vector(want, _) = &eff_type_for_plus
                    && matches!(tp.base(), Type::Iterator(..))
                {
                    let want = Type::Vector(want.clone(), crate::data::Deps::none());
                    let is_tp = tp.clone();
                    if let Some(vt) = self.iterator_as_vector(&mut second_code, &is_tp, &want) {
                        tp = vt;
                    }
                }
                // @FR-E-Concat — a character joins only with text or another character; with an
                // integer it is arithmetic on the code point, on either side (`1 + 'a'` already
                // was), so `'a' + 1` is 98 and not "a1".
                if eff_type_for_plus == Type::Character && ls.is_empty() {
                    match tp.base() {
                        Type::Text(_) | Type::Character | Type::Unknown(_) => {}
                        Type::Integer(_) => {
                            let left = std::mem::replace(code, Value::Null);
                            current_type = self.call_op(
                                code,
                                "+",
                                &[left, second_code],
                                &[current_type.clone(), tp],
                            );
                            let right_fact = std::mem::take(&mut self.operand_fact);
                            self.operand_fact =
                                self.check_binary(operator, &left_fact, &right_fact);
                            continue;
                        }
                        other => {
                            if !self.first_pass {
                                let shown = self.data.display_type_name(other);
                                diagnostic!(
                                    self.lexer,
                                    Level::Error,
                                    "`+` joins a character only with text or another character, \
                                     and adds an integer to its code point; a {shown} is \
                                     neither — write \"{{c}}{{x}}\" to put them side by side"
                                );
                            }
                            *code = Value::Null;
                            current_type = Type::Unknown(0);
                            continue;
                        }
                    }
                }
                ls.push((second_code, tp));
                let right_fact = std::mem::take(&mut self.operand_fact);
                self.operand_fact = self.check_binary(operator, &left_fact, &right_fact);
            } else {
                // Each chained operator is one level of depth for the rest of the run
                // (`crate::limits`); `level_run` gives the levels back when the run ends.  A
                // right-associative operator (`**`, `??`) parses its right operand at its own
                // level inside this call, so its chain counts through the nested runs.
                if !self.enter_depth() {
                    *code = Value::Null;
                    return Type::Unknown(0);
                }
                let divided = (!self.first_pass
                    && matches!(operator, "/" | "%")
                    && Self::is_number(&current_type))
                .then(|| {
                    let sign = Position {
                        line: op_start.0,
                        pos: op_start.1,
                        ..operand_pos
                    };
                    (
                        self.lexer.text_between(&operand_pos, &sign),
                        *self.lexer.peek_pos(),
                    )
                });
                let asks_absence = !self.first_pass && matches!(operator, "??" | "==" | "!=");
                let left_chain = self
                    .take_defaulted_chain(&operand_pos, op_start)
                    .filter(|_| asks_absence);
                let right_from = *self.lexer.peek_pos();
                // (A text's own position is behind its quote.)
                let sign_end = Position {
                    line: op_start.0,
                    pos: op_start.1 + operator.len() as u32,
                    ..operand_pos
                };
                let handled = self.handle_operator(
                    var_tp,
                    code,
                    parent_tp,
                    precedence,
                    &mut current_type,
                    operator,
                    &op_pos,
                );
                if operator == "??" {
                    self.refuse_names_beside("??");
                }
                let right_fact = std::mem::take(&mut self.operand_fact);
                self.operand_fact = self.check_binary(operator, &left_fact, &right_fact);
                self.warn_compared_with_itself(operator, code);
                if asks_absence {
                    let right_to = *self.lexer.peek_pos();
                    let written = self.lexer.consumed_end();
                    let right = self.lexer.text_between(&sign_end, &written).or_else(|| {
                        // The operand stands on a line of its own.
                        let quote = Position {
                            pos: right_from.pos.saturating_sub(1),
                            ..right_from
                        };
                        self.lexer
                            .text_between(&quote, &written)
                            .filter(|t| t.starts_with('"'))
                            .or_else(|| self.lexer.text_between(&right_from, &written))
                    });
                    if let Some(chain) = left_chain {
                        if operator == "??" || right.as_deref() == Some("null") {
                            self.warn_absence_lost(&chain, operator, right.as_deref());
                        }
                    } else if operator != "??"
                        && let Some(chain) =
                            self.take_defaulted_chain(&right_from, (right_to.line, right_to.pos))
                    {
                        let sign = Position {
                            line: op_start.0,
                            pos: op_start.1,
                            ..operand_pos
                        };
                        if self.lexer.text_between(&operand_pos, &sign).as_deref() == Some("null") {
                            self.warn_absence_lost(&chain, operator, None);
                        }
                    }
                }
                if let Some((left, right_start)) = divided {
                    if operator == "/" {
                        let sign = Position {
                            line: op_start.0,
                            pos: op_start.1,
                            ..operand_pos
                        };
                        self.note_whole_division(code, &current_type, left.as_deref(), sign);
                    }
                    self.refuse_defaulted_divisor(operator, left, &right_start, false);
                }
                if let Some(value) = handled {
                    return value;
                }
            }
        }
    }

    pub(crate) fn is_number(tp: &Type) -> bool {
        matches!(tp.base(), Type::Integer(_) | Type::Float | Type::Single)
    }

    /// `@FR-N-Default-Div` — a number's default is 0, which no division takes, so a `?` that
    /// ends the divisor (`a / b?`, `a /= b?`) can only have been meant for the quotient.
    /// `(b?)` in brackets says it on purpose.
    pub(crate) fn refuse_defaulted_divisor(
        &mut self,
        operator: &str,
        left: Option<String>,
        right_start: &Position,
        assigns: bool,
    ) {
        let Some((start, mark, after, tp)) = self.defaulted.clone() else {
            return;
        };
        // The operand is the whole divisor, or all of it behind a minus sign.
        let whole = start == *right_start
            || self.lexer.text_between(right_start, &start).as_deref() == Some("-");
        if self.first_pass || !whole || after != *self.lexer.peek_pos() || !Self::is_number(&tp) {
            return;
        }
        let owner = self.lexer.text_between(&start, &mark);
        let right = self.lexer.text_between(right_start, &mark);
        let sign = operator.trim_end_matches('=');
        let (owner, cure) = match (left, owner, right) {
            (Some(l), Some(o), Some(r)) if !l.is_empty() && !r.is_empty() => {
                let cure = format!("({l} {sign} {r})?");
                let cure = if assigns {
                    format!("{l} = {cure}")
                } else {
                    cure
                };
                (format!("`{o}`"), cure)
            }
            _ if assigns => ("the divisor".to_string(), format!("a = (a {sign} b)?")),
            _ => ("the divisor".to_string(), format!("(a {sign} b)?")),
        };
        diagnostic!(
            self.lexer,
            Level::Error,
            code = "default-as-divisor",
            "the `?` belongs to {owner}, and its default of 0 cannot be a divisor; write `{cure}`"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: format!("give the answer the default — `{cure}`"),
            condition: Some(format!(
                "0 is the right answer when {owner} is missing or 0"
            )),
            edit: None,
            concept: "null coalescing",
            concept_ref: "@F2",
        });
    }

    pub(crate) fn parse_part(
        &mut self,
        var_tp: &Type,
        code: &mut Value,
        parent_tp: &mut Type,
    ) -> Type {
        // Each postfix step (`.field`, `.method()`, `[i]`, `?`) is one level of depth
        // (`crate::limits`) for the rest of the operand; given back when the operand ends.
        let depth = self.parse_depth;
        let t = self.parse_part_inner(var_tp, code, parent_tp);
        self.parse_depth = depth;
        t
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn parse_part_inner(&mut self, var_tp: &Type, code: &mut Value, parent_tp: &mut Type) -> Type {
        // The operand's abstract alias, settled after its primary and each postfix
        // step (`parser::abstract_alias`).
        self.operand_fact = crate::data::AliasFact::Plain;
        self.produced = None;
        // Where the operand starts — `e!` quotes it in the halt's message (`@FR-N-Present`).
        let operand_start = *self.lexer.peek_pos();
        self.read_untyped_constant = false;
        self.written_tuple = None;
        let mut t = self.parse_single(var_tp, code, parent_tp);
        self.settle_operand(code);
        // `@FR-F-Order` — `K(2)` above `const K = f;` above `fn f`: pass 1 has no type for the
        // constant yet, and pass 2 finds the function it holds.
        let untyped_callee = std::mem::take(&mut self.read_untyped_constant);
        // --show-types --trace: log the type after the initial
        // `parse_single` (variable, literal, parenthesised expr).
        self.record_type_trace(&t);
        let mut links = super::absence_lost::DefaultLinks::default();
        while self.lexer.peek_token(".")
            // `[` postfix-indexes a VALUE, and a `Void` subject produced none — so the
            // bracket opens the next expression instead.  `if` is the construct that
            // needs this said: it is an expression, so a bare `if c { … }` STATEMENT
            // reached this chain and swallowed the `[` of the line below it.  A whole
            // function's tail literal was read as an index on the `if`, and the
            // resulting "Indexing a non vector — keyed collections have no
            // generic-constructor expression" named a feature the program never used
            // (loft#910).  `for` / `while` never had it: they are statements and never
            // reach here.  An `if` that DOES yield a value keeps its index —
            // `if c { [1,2] } else { [3,4] }[0]` is unaffected, because its type is a
            // vector, not `Void`.
            || (self.lexer.peek_token("[") && !matches!(t, Type::Void))
            || (self.lexer.peek_token("(")
                && (matches!(t, Type::Function(..))
                    || (untyped_callee && matches!(t, Type::Unknown(_)))))
            || self.lexer.peek_token("?")
            // `@FR-N-Present` — `e!` is written against its operand; a `!` after a space
            // starts the next expression's negation.
            || (self.lexer.peek_token("!")
                && self.lexer.peek_glued()
                && !matches!(t.base(), Type::Void))
        {
            if !self.enter_depth() {
                *code = Value::Null;
                return Type::Unknown(0);
            }
            let recv = std::mem::take(&mut self.operand_fact);
            let written = self.written_tuple.take();
            self.produced = None;
            self.postfix_member.clear();
            self.method_checked = false;
            if self.abstract_on() {
                self.method_receiver = recv.clone();
            }
            // a slice answers the receiver's own type; an element of `vector<vector<…>>` does not
            let recv_tp = if self.abstract_on() {
                t.without_deps()
            } else {
                Type::Null
            };
            let step = if self.lexer.peek_token("[") {
                crate::parser::abstract_alias::Step::Index
            } else if self.lexer.peek_token("?") || self.lexer.peek_token("!") {
                crate::parser::abstract_alias::Step::Fallback
            } else {
                crate::parser::abstract_alias::Step::Member
            };
            // The member a `.` step names, read ahead: `.0` picks a tuple member's fact.
            if self.abstract_on() && self.lexer.peek_token(".") {
                let saved = self.lexer.link();
                self.lexer.cont();
                self.postfix_member = match &self.lexer.peek().has {
                    crate::lexer::LexItem::Integer(i, _) => i.to_string(),
                    crate::lexer::LexItem::Long(i) => i.to_string(),
                    crate::lexer::LexItem::Identifier(n) => n.clone(),
                    _ => String::new(),
                };
                self.lexer.revert(saved);
            }
            self.last_called = u32::MAX;
            self.member_read = None;
            // @PLN116 — postfix default-fallback `x?`.  Handled first (a default-
            // fallback never faults, so it skips the `.`/`[]` span-wrapping below),
            // then re-enter the loop so a following `.`/`[]` chains onto the
            // discharged, now non-null value (`x?.field`).  The lexer's greedy
            // two-char match means `??` never reaches here as two `?` tokens.
            let mark = *self.lexer.peek_pos();
            if self.lexer.has_token("?") {
                self.handle_default_fallback(var_tp, code, &mut t);
                let after = *self.lexer.peek_pos();
                self.defaulted = Some((operand_start, mark, after, t.without_deps()));
                links.defaulted(mark);
                self.check_postfix(&recv, step, false, &Value::Null);
                self.record_type_trace(&t);
                continue;
            }
            links.step(self.lexer.peek_token("."));
            if self.lexer.peek_token("!") {
                let at = *self.lexer.peek_pos();
                let shown = self
                    .lexer
                    .text_between(&operand_start, &at)
                    .unwrap_or_else(|| "a value".to_string());
                self.lexer.has_token("!");
                self.handle_present(var_tp, code, &mut t, &shown, &at);
                self.check_postfix(&recv, step, false, &Value::Null);
                self.record_type_trace(&t);
                continue;
            }
            // Plan-07 phase 1, steps 1.11 + 1.12 — capture the chaining
            // token's source position before `has_token` consumes it.
            // Wrapped when the iteration consumes a fault-prone access
            // (`.` field/method or `[` index — both can deref null or
            // out-of-bounds at runtime).  The `(` chained-call branch
            // is wrapped under step 1.13.
            let chain_pos = *self.lexer.pos();
            let mut wrap_chain = false;
            if !self.first_pass
                && t.is_unknown()
                && let Value::Var(nr) = code
                // A PARAMETER still untyped on pass 2 is a lambda's whose type could not be
                // inferred, and that refusal is already reported once; one "Unknown variable"
                // per read of it only buried it (loft#2085, `@FR-Disp-Hint`).
                && !self.vars.is_argument(*nr)
                // `read-in-own-binding` named the read already.
                && !self.starts_binding(*nr)
                // The element a list's item is built in stands where the item itself has no
                // value: the name that left it so has its report.
                && !(self.vars.name(*nr).starts_with("_elm_")
                    && self.lexer.diagnostics().level() >= Level::Error)
            {
                // Name it, like every sibling site does (`objects.rs` reports `Unknown
                // variable 'x' — did you mean 'y'?`).  A bare "Unknown variable" leaves
                // the reader to find which of the line's names is the unresolved one.
                let name = self.vars.name(*nr).to_string();
                // loft#1008 — a METHOD (`t_<len><Type>_<name>`) has no definition under its
                // bare name, so naming one where a VALUE is wanted reported that the file's
                // own function does not exist. Say what it is instead.
                let receivers = self.method_receivers_named(&name);
                if let Some(msg) = self.generic_value_refusal(&name) {
                    diagnostic!(self.lexer, Level::Error, "{msg}");
                } else if receivers.is_empty() {
                    if let Some(msg) =
                        self.data
                            .import_cure("Unknown variable", &name, self.data.source)
                    {
                        diagnostic!(self.lexer, Level::Error, "{msg}");
                    } else {
                        diagnostic!(self.lexer, Level::Error, "Unknown variable '{name}'");
                    }
                } else {
                    let on = receivers.join("`, `");
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "`{name}` is a method on `{on}`, and a method is not a function VALUE — \
                         there is nothing to bind here. Wrap it: `|x| {{ x.{name}(…) }}`, or \
                         declare the function with a plain first-parameter name (not `self` / \
                         `both`), which makes it a free function and a usable fn-ref"
                    );
                }
            }
            if self.lexer.has_token(".") {
                wrap_chain = true;
                // `@FR-L-Null-Which` — the HOLDER of the field this `.` reaches is the receiver
                // as the field read sees it: a tagged `__nullable<S>` slot is read through its
                // tag first (`field` → `read_through_tag`), so the holder is the pointer `S?`,
                // never the slot.  Recorded in the slot's spelling, a write's right side took
                // the holder for its expected type: `h.root.left = Node { … }` under
                // `root: Node?` built the literal as a tagged `__nullable<Node>` and copied the
                // tag word into the child's `key`, and the group questions
                // `field_site` asks of the holder named the synthetic enum.
                *parent_tp = self
                    .tagged_pointer_type(&t)
                    .map_or_else(|| t.clone(), |(_, pointer)| pointer);
                // Through `base()`: a tuple reached with its `?` on — `v[i]` by a VARIABLE
                // index, or `h[k].t` once `@FR-Col-Lookup` and `(N-Prop)` are both in — is
                // `Optional(Tuple)`, and the bare spelling declined it.  `.0` then fell to the
                // FIELD path, where `0` is not an identifier, and the author was told *"Expect
                // a field name"* about a tuple index that is spelled correctly.
                //
                // The read WORKS rather than being refused, and that is `@FR-T-Absent`'s call,
                // not a convenience: an absent tuple IS a present tuple of null members, so
                // `t.i` has something to answer with.  A refusal here — even a well-worded one
                // naming the discharges — was D-tup-10's own listed deviation, *"`v[i].0` is
                // REFUSED by name where the rule types it `integer?`"*.
                //
                // ⚠ Half closed: the member comes back as `τ`, where the rule says `τᵢ?`.  The
                // remaining half is the representation — `Type::optional` still mints an
                // `Optional(Tuple)` the rule says cannot exist, so the members are bare inside
                // it.  That is the rest of D-tup-10 and it is plan-sized (the flip removes the
                // `Optional` that `?` and `??` syntactically trigger on).
                // `@FR-T-Proj`: `t.i` reads the i-th element, `i` is a COMPILE-TIME literal,
                // and an out-of-range `i` is a STATIC error.  One of THREE sites answering
                // this for the three homes a tuple has — the stack tuple here, a `&(…)`
                // reference tuple in `parse_ref_tuple_elem`, and the record-backed
                // `__tuple<…>` below; all three must answer it alike.
                if let Type::Tuple(ref elems) = *t.base() {
                    let elems = elems.clone();
                    if let Some(idx) = self.lexer.has_long() {
                        let idx = idx as usize;
                        if self.tuple_index_out_of_range(idx, elems.len()) {
                            t = Type::Unknown(0);
                        } else {
                            // P197: propagate parent tuple's deps into the
                            // element type so a returned text/reference
                            // carries the host's lifetime through.  Without
                            // this, `fn f() -> text { ...; a.v.0 }` returns
                            // a `Str` whose ptr points into a freed host.
                            let parent_deps = t.depend();
                            // `@FR-T-Absent` × `(N-Prop)` — a member of an in-flight tuple
                            // (`v[i]` by a variable index, `Optional(Tuple)`) is `τᵢ?`: an absent
                            // tuple is a tuple of null members, and N-Store polices where each
                            // lands (`y: integer = v[i].0` is warned, as the whole tuple is).
                            let in_flight = matches!(t, Type::Optional(_));
                            t = elems[idx].clone();
                            if in_flight {
                                t = Type::optional(t);
                            }
                            // `@FR-O-Oracle`: a projection is Borrowed(BASE), so the element
                            // carries what the whole base borrows — ALL of it.  A tuple's base
                            // deps are the union of its elements' (`Type::depend`), so a literal
                            // built from two hosts (`(h0.s, h1.s).0`) has two, and carrying them
                            // one at a time through `depending` REPLACES rather than accumulates:
                            // only the LAST survived, so every index but the last named the wrong
                            // host.  Reachable only without an intervening bind — a bound tuple
                            // collapses to a single dep on its own variable.
                            if !parent_deps.is_empty() {
                                t = t.with_deps(&crate::data::Deps::frame(parent_deps));
                            }
                            // T1.4: emit TupleGet IR for codegen.
                            // Plan-07 phase 1: unspan() so wraps on `.`
                            // (step 1.12) don't hide the underlying Var
                            // or Tuple shape of the parent expression.
                            let unspanned = code.unspan().clone();
                            let literal = written.is_some();
                            self.written_tuple = written.and_then(|w| w.member(idx));
                            if let Value::Var(var_nr) = unspanned {
                                *code = Value::TupleGet(var_nr, idx as u16);
                            } else if literal
                                && let Value::Tuple(members) = &unspanned
                                && !self.other_members_only_read(members, idx)
                            {
                                // `(f(), 5).1`: a member that runs code is not dropped.
                                // The block holds the member asked for alone, and borrows what
                                // that one does: with the others' buffers in its type a returned
                                // one left theirs unreleased (`@FR-H-Drop`).
                                t = elems[idx].clone();
                                *code =
                                    self.member_after_others(members.clone(), &elems, idx, &mut t);
                            } else if let Value::Tuple(elems_v) = unspanned {
                                // P197: code is already a literal tuple of
                                // per-element reads (e.g. produced by
                                // `get_val::Type::Tuple` for a tuple struct
                                // field).  Materialising the whole tuple
                                // into a `(String, String)` work var causes
                                // a native-codegen borrow lifetime error
                                // because the owned-`String` tuple temp
                                // dies before the returned `&str` is
                                // consumed.  Short-circuit: take the
                                // already-built element read directly.
                                if idx < elems_v.len() {
                                    let (member, member_tp) =
                                        Self::out_of_the_tuple(elems_v[idx].clone(), &elems[idx]);
                                    if matches!(member_tp.base(), Type::Function(..)) {
                                        t = member_tp;
                                    }
                                    *code = member;
                                    self.note_nested_tuple_read(idx);
                                    // A member out of a record no variable names is held as a
                                    // field out of one is (`@FR-B-View`); a place written is not.
                                    if self.peek_assignment().is_none()
                                        && let Value::Call(_, args) = code.unspan()
                                        && let Some(record) = args.first()
                                        && let Some(holder) = self.record_answered(record)
                                        && let Some(w) = self.hold_member_of_temp(
                                            code,
                                            &holder.without_deps(),
                                            &t,
                                        )
                                    {
                                        t = t.with_deps(&crate::data::Deps::frame1(w));
                                    }
                                } else {
                                    *code = Value::Null;
                                }
                            } else if let Some(place) =
                                self.open_tuple_member_place(&unspanned, idx)
                            {
                                // loft#1868 — the member of an element of a tuple of a type
                                // variable: its record's field, deferred to each monomorph.
                                *code = place;
                            } else if let Some(place) =
                                self.stored_tuple_member_place(&unspanned, idx)
                            {
                                // loft#1698 — a stored tuple's member is its record's field.
                                *code = place;
                            } else {
                                // Temporary tuple — store in work var first.
                                let tmp_tp = Type::Tuple(elems.clone());
                                let w = self.vars.work_refs(&tmp_tp, &mut self.lexer);
                                if !self.first_pass {
                                    self.change_var_type(w, &tmp_tp);
                                }
                                let orig = code.clone();
                                // Which member this temp is a view OF — the same fact a
                                // `_tuphold` records, and for the same reason: a copy reading
                                // a heap leaf through the temp has no way back to the tuple
                                // whose type pairs that leaf with the work-ref backing it
                                // (`scopes::tuple_member_backing`), because the temp's own dep
                                // list names the tuple it was projected from and nothing else.
                                // Only a member read answers — a call result or a block names
                                // no tuple to walk back to.
                                if let Some((pb, pi)) = crate::scopes::tuple_projection_of(&orig) {
                                    self.vars.tuphold_origin.insert(w, (pb, Some(pi)));
                                }
                                *code = Value::TupleGet(w, idx as u16);
                                // Prepend Set(w, orig) in a block.
                                *code = crate::data::v_block(
                                    vec![
                                        crate::data::v_set(w, orig),
                                        Value::TupleGet(w, idx as u16),
                                    ],
                                    t.clone(),
                                    "tuple_tmp",
                                );
                            }
                        }
                    } else {
                        self.tuple_member_not_a_literal(code);
                    }
                } else if let Type::RefVar(ref inner) = t
                    && let Type::Tuple(ref elems) = **inner
                {
                    // T1.5: element access through a reference-tuple parameter — pair.0, pair.1.
                    let elems = elems.clone();
                    self.parse_ref_tuple_elem(&mut t, code, &elems);
                // Through `base()`, for the reason the stack spelling above is: the record-backed
                // tuple arrives with its `?` on too — a generic `T?` instantiated at a tuple
                // boxes into `Optional(Reference(__tuple<…>))` — and asking bare sent exactly
                // that value to the field path, which reported *"`__tuple<integer,text>?` is not
                // a tuple"* for a read `@FR-T-Absent` says has an answer (`D-tup-10`).
                } else if let Some(d_nr) = Self::record_tuple_def(&self.data, t.base()) {
                    // P189b: vector-of-tuple loop var / index result —
                    // the loop variable is typed as `Reference(__tuple<…>)`
                    // pointing at inline tuple bytes inside the vector
                    // record.  `.0` / `.1` route through `get_val` so
                    // both interpreter (`OpGetInt(off)` / `OpGetText(off)`)
                    // and native codegen (per-type `stores.store(&db)`
                    // pattern) read at the right field offset.  Element
                    // types come from the synthetic struct's attributes.
                    let elems: Vec<Type> = self
                        .data
                        .def(d_nr)
                        .attributes
                        .iter()
                        .map(|a| a.typedef.clone())
                        .collect();
                    if let Some(idx) = self.lexer.has_long() {
                        let idx = idx as usize;
                        if self.tuple_index_out_of_range(idx, elems.len()) {
                            t = Type::Unknown(0);
                        } else {
                            let elem_tp = elems[idx].clone();
                            // Carry the BASE's lifetime into the element, exactly as the
                            // plain-tuple site above (P197) and the struct-field read in
                            // `fields.rs` already do.  This was the one of the three that
                            // took the synthetic struct's attribute type VERBATIM, so a
                            // stored-tuple element bound off a BORROWED base came out with
                            // NO deps — typed as an owner while holding a handle into
                            // someone else's record, and handed an `OpFreeRef` to match.
                            // That is why a struct-typed element read as a COPY while its
                            // three sibling projections are views (`formal/binding.md`
                            // B-View: a struct-typed projection aliases without `&`).
                            let parent_deps = t.depend();
                            let base_var = match code.unspan() {
                                Value::Var(nr) => Some(*nr),
                                _ => None,
                            };
                            *code = self.stored_tuple_member_read(d_nr, idx, &elems, code.clone());
                            t = elem_tp;
                            // Same `@FR-O-Oracle` reading as the stack-tuple site above.  When the
                            // base is a VARIABLE that variable IS the base, so it alone is the
                            // borrow — which is why the parent deps were dead here (717 of 741
                            // corpus reaches take this arm and the old loop's result was
                            // overwritten by it).  Only a base with no variable of its own falls
                            // back to the union.
                            if let Some(nr) = base_var {
                                t = t.depending(nr);
                            } else if !parent_deps.is_empty() {
                                t = t.with_deps(&crate::data::Deps::frame(parent_deps));
                            }
                        }
                    } else {
                        // `@FR-T-Proj` spells a projection `.i` with a LITERAL index, and
                        // that is the only member a tuple has.  A record-backed tuple is
                        // carried as the synthetic struct `__tuple<…>`, whose attributes are
                        // named `_0`, `_1`, … — so without this arm a named member fell to
                        // the struct-field reader, and the two spellings answered a tuple
                        // differently depending on where it LIVED.  `t._0` read and WROTE a
                        // loop variable's element while the same source over a plain local
                        // was refused, and `t.name` reported *"Unknown field
                        // `__tuple<integer,text>`.name"* — a type the author cannot write,
                        // about a member kind a tuple does not have (the class
                        // `Data::def_is_authored` answers).  The two sibling sites — the stack
                        // tuple and `parse_ref_tuple_elem` — already answer this question
                        // exactly this way; this one asked it as a GUARD on the next token
                        // instead, so its non-literal case had no answer at all.
                        self.tuple_member_not_a_literal(code);
                    }
                } else {
                    // Only a record that borrows nothing can need holding.
                    let holder = matches!(t.base(), Type::Reference(_, held) if held.is_empty())
                        .then(|| t.clone());
                    t = self.field(code, t);
                    if let Some(holder) = holder
                        && let Some(w) = self.hold_member_of_temp(code, &holder, &t)
                    {
                        t = t.with_deps(&crate::data::Deps::frame1(w));
                    }
                }
                // If the method returned an owned ref and more chaining follows, capture
                // it in a work-ref so scopes.rs emits OpFreeRef at end-of-scope.
                // Without this, the store allocated by the callee leaks and the LIFO
                // invariant in database::free() is violated.
                //
                // D-heap-3 (loft#1506) — a projection that ENDS the chain wraps too, when
                // what it projects owns a droppable: `r = mk().h` otherwise binds an ALIAS
                // of the lifted temp, and both names carry owner hooks — one record, its
                // release run twice (and its store freed twice).  Materialising through the
                // same work-ref makes every consumption site see the shape the chained case
                // already produces, and the copy-out hand-off in `scopes.rs` moves the
                // field's release to the copy (`@FR-H-Drop`).  A type with nothing to
                // release keeps the alias lowering — the count cannot differ there, and the
                // copy would be pure cost.
                if !self.first_pass
                    && !matches!(code, Value::Var(_))
                    && let Type::Reference(d_nr, dep) = &t
                    && dep.is_empty()
                    && (self.lexer.peek_token(".")
                        || self.lexer.peek_token("[")
                        || (self.data.owns_droppable(*d_nr)
                            && matches!(code.unspan(), Value::Call(pd, _)
                                if matches!(self.data.def(*pd).name(),
                                    "OpGetField" | "OpGetVector" | "OpVectorRef" | "OpGetDbRef")))
                        || self.projects_a_literal_temp(code))
                {
                    let d_nr = *d_nr;
                    // `@FR-H-Elide` / @PLN163 P6 — a READ THROUGH a member of a call result
                    // (`mk_s(130).h.id`) is a VIEW: the CALL's record is bound to a work-ref that
                    // adopts its fresh store, and the chain reads the member where it lives.  The
                    // record is released once, whole, at the work-ref's scope end.  Copying the
                    // member out instead made a second structure the author never wrote, and a
                    // droppable member then needed its release handed from the call's record to
                    // the copy.  Only for a member that owns a droppable, where the copy was
                    // observable; any other member keeps the copy below.
                    let view = if !self.lexer.peek_token(".") && !self.lexer.peek_token("[") {
                        None
                    } else {
                        self.call_member_view(code, d_nr)
                    };
                    if let Some((viewed, view_tp)) = view {
                        *code = viewed;
                        t = view_tp;
                    } else {
                        let w = self.vars.work_refs(&t.clone(), &mut self.lexer);
                        // Mark as inline-ref temp so parse_code inserts its
                        // null-init after the first user statement, ensuring
                        // it appears after user-scope vars in var_order and is
                        // therefore freed before them (LIFO).
                        self.vars.mark_inline_ref(w);
                        let orig = code.clone();
                        // @PLN85 (the chained field-of-call class) — a PROJECTION
                        // of the value must COPY into `w`, not alias: argument
                        // lifting later splits the inner call into a `__lift_N`
                        // whose scope-exit free runs INSIDE this block, so an
                        // aliasing `Set(w, GetField(call, ..))` left `w` (and
                        // every further projection) dangling into the freed
                        // store — chain depth ≥ 2 read stale data at ANY
                        // consumption site (bind / argument / return / loop) on
                        // BOTH backends; the depth-1 `materialized_view_return`
                        // path was already copy-then-free and is the spec this
                        // mirrors (the @C86 escape rule: a view outliving its
                        // dying temporary materialises).  A direct CALL result
                        // (not a projection) still binds raw — `w` genuinely
                        // adopts that fresh store.
                        let is_projection = matches!(orig.unspan(), Value::Call(pd, _)
                        if matches!(self.data.def(*pd).name(),
                            "OpGetField" | "OpGetVector" | "OpVectorRef" | "OpGetDbRef"));
                        let kt = self.data.def(d_nr).known_type();
                        // A TERMINAL wrap (no further chaining — the D-heap-3 arm of the
                        // condition above) delivers the copy the way a struct LITERAL's block
                        // does: typed WITHOUT deps, so the consuming site ADOPTS the record as
                        // its owner and the existing construction hand-off + buffer pairing
                        // release it exactly once.  A mid-chain wrap keeps the frame dep — the
                        // rest of the chain reads through `w`, which must stay the owner.
                        let terminal = !(self.lexer.peek_token(".") || self.lexer.peek_token("["));
                        let block_deps = if terminal {
                            crate::data::Deps::none()
                        } else {
                            crate::data::Deps::frame1(w)
                        };
                        if is_projection && kt != u16::MAX {
                            let copy_d = self.data.def_nr("OpCopyRecord");
                            *code = v_block(
                                vec![
                                    v_set(w, Value::Null),
                                    self.cl(
                                        "OpDatabase",
                                        &[Value::Var(w), Value::Int(i32::from(kt))],
                                    ),
                                    Value::Call(
                                        copy_d,
                                        vec![orig, Value::Var(w), Value::Int(i32::from(kt))],
                                    ),
                                    Value::Var(w),
                                ],
                                Type::Reference(d_nr, block_deps.clone()),
                                "inline ref copy",
                            );
                            // Parser-emitted materialisation of a projection into a store `w`
                            // owns; see `ParserMaterialise`.
                            crate::copy_manifest::record(
                                &self.data,
                                self.context,
                                w,
                                kt,
                                crate::copy_manifest::Origin::ParserMaterialise,
                            );
                        } else {
                            *code = v_block(
                                vec![v_set(w, orig), Value::Var(w)],
                                Type::Reference(d_nr, crate::data::Deps::frame1(w)),
                                "inline ref",
                            );
                        }
                        t = Type::Reference(
                            d_nr,
                            if is_projection && kt != u16::MAX {
                                block_deps
                            } else {
                                crate::data::Deps::frame1(w)
                            },
                        );
                    }
                }
            } else if self.lexer.has_token("[") {
                wrap_chain = true;
                // #246: record the indexed container's type as the parent,
                // mirroring the `.` field branch above.  Without this, a
                // trailing index (`vv[0]`, or `h.vv[0]` after a `.field`) leaves
                // `parent_tp` either null or stale-from-the-`.`, so a compound
                // append to a vector element can't tell it is appending to a
                // VECTOR (not a struct field).
                *parent_tp = t.clone();
                t = self.parse_index(code, &t);
                self.lexer.token("]");
            } else if self.lexer.has_token("(") {
                // chained call on a Type::Function expression — expr(args).
                if let Type::Function(param_types, ret_type, fn_deps, fn_consts) = t.clone() {
                    // @PLN85 t1 — does the SOURCE fn-ref OWN a freshly-minted
                    // closure?  A closure-factory return (`make_greeter(..)`) carries
                    // a `CalleeFrame` dep (the lambda's `___clos_N` work var); a
                    // borrowed pass-through (`passthru(g)`) or a non-capturing lambda
                    // returns EMPTY deps.  Owned ⇒ this immediately-invoked temp is
                    // the SOLE owner of the freshly-minted closure store (nobody else
                    // frees it), so it must KEEP the ownership dep and be freed at
                    // scope exit; borrowed ⇒ skip_free (the source var frees it, else
                    // a double-free).
                    // Does the SOURCE fn-ref OWN a freshly-minted closure?  A
                    // closure-factory return (`make_greeter(..)`) carries a
                    // `CalleeFrame` dep (the lambda's `___clos_N` work var); a
                    // borrowed pass-through (`passthru(g)`) or a non-capturing lambda
                    // returns EMPTY deps.  Pass 1's type does NOT yet carry the dep
                    // (the lambda propagation runs later), so this reads FALSE there —
                    // fine, because pass-1 IR is discarded and the stamp below is
                    // pass-2-only.
                    // A FORWARDER (`fn fwd(j) { made(j) }`) returns EMPTY deps too, and what
                    // it answers is the caller's (`@FR-L-CapOwn`): where no argument can
                    // carry a function, the closure is none the caller handed in.
                    let owns_closure = fn_deps
                        .entries()
                        .any(|e| matches!(e, crate::data::DepEntry::CalleeFrame(_)))
                        || (!self.first_pass
                            && !crate::keys::displaced_closure_release_off()
                            && crate::scopes::answers_own_closure(code, &self.vars, &self.data));
                    let fn_type = Type::Function(
                        param_types.clone(),
                        ret_type.clone(),
                        if owns_closure {
                            fn_deps.clone()
                        } else {
                            crate::data::Deps::none()
                        },
                        fn_consts,
                    );
                    // Allocate temp variable on BOTH passes (consistent unique counter).
                    let fn_work = self.create_unique("__fn_ref_tmp", &fn_type);
                    self.vars.defined(fn_work);
                    // @PLN85 t1 — stamp `skip_free` ONLY in pass 2 and ONLY for a
                    // BORROWED source.  `skip_free` is a GLOBAL per-var bit that
                    // persists across passes; a pass-1 stamp (where `owns_closure`
                    // reads FALSE for a fresh closure factory, its dep not yet
                    // propagated) poisons the pass-2 role — the counter-coupling
                    // hazard, cf. t3/p179.  An OWNED source (`make_greeter(..)(..)`)
                    // makes this temp the SOLE owner of the freshly-minted closure
                    // store, so it must be freed at scope exit (no stamp); a BORROWED
                    // source's closure DbRef aliases the source's store, so stamping
                    // avoids a double-free (and blocks the insert_free Return-wrap
                    // that would return `()` from a value block, P249-mirror).
                    if !self.first_pass && !owns_closure {
                        self.vars.set_skip_free(fn_work);
                    }
                    // P227 — the fn-ref call through a FIELD, tuple member or other
                    // expression.  Like its two siblings in `control.rs` it pushes the
                    // `&text` work buffers the widest candidate of this signature could
                    // want, because a `&text` points into the CALLER's frame and only the
                    // caller can supply one (loft#1116).  Every site that builds a
                    // text-returning `CallRef` must read the SAME count: `fn_call_ref`
                    // trims the frame against it, so a site one buffer short has a real
                    // buffer trimmed away and the callee reads `__closure` from the wrong
                    // offset.
                    let work_vars =
                        self.fnref_text_buffer_vars(param_types.len(), ret_type.as_ref());
                    // Parse arguments (both passes).
                    let mut list: Vec<Value> = Vec::new();
                    let mut types: Vec<Type> = Vec::new();
                    let mut arg_pos: Vec<Position> = Vec::new();
                    let mut first = true;
                    while !self.lexer.peek_token(")") && !self.lexer.peek_token("") {
                        if !first {
                            self.lexer.token(",");
                        }
                        first = false;
                        arg_pos.push(*self.lexer.peek_pos());
                        let mut arg_val = Value::Null;
                        let arg_tp = self.expression(&mut arg_val);
                        list.push(arg_val);
                        types.push(arg_tp);
                    }
                    self.lexer.token(")");
                    // The answer in THIS frame, as a call through a local has it: the function
                    // type names what it borrows by parameter, and an arm of an `if` joins the
                    // two spaces otherwise (`@FR-O-Borrow`, `@FR-O-Move`).
                    let ret_type = Box::new(Self::fnref_result_type(
                        *ret_type,
                        &types,
                        Self::capturing_fnref_var(&self.vars, fn_work),
                    ));
                    if self.first_pass {
                        self.note_fn_value_hand_ons(&param_types, &list);
                        // The copy of a constant's argument is named on both passes.
                        for (i, expected) in param_types.iter().enumerate() {
                            if let Some(arg) = list.get_mut(i) {
                                self.copy_constant_fn_value_arg(
                                    arg,
                                    &types[i],
                                    expected,
                                    fn_consts.is(i),
                                );
                            }
                        }
                    }
                    if !self.first_pass {
                        if list.len() != param_types.len() {
                            diagnostic!(
                                self.lexer,
                                Level::Error,
                                "a function value of type {} expects {} argument(s), got {}",
                                fn_type.source_name(&self.data),
                                param_types.len(),
                                list.len()
                            );
                            return *ret_type;
                        }
                        for (i, expected) in param_types.iter().enumerate() {
                            if let Some(arg) = list.get(i) {
                                self.report_const_argument(
                                    arg,
                                    expected,
                                    fn_consts.is(i),
                                    crate::parser::ConstHandOff::FnRef {
                                        callee: None,
                                        nr: i,
                                    },
                                );
                            }
                        }
                        let mut converted = list;
                        self.pending_arg_pres.clear();
                        self.pending_arg_posts.clear();
                        for (i, expected) in param_types.iter().enumerate() {
                            self.convert_fn_value_arg(
                                &mut converted[i],
                                &types[i],
                                expected,
                                (i, "a function value"),
                                arg_pos.get(i),
                            );
                            self.copy_constant_fn_value_arg(
                                &mut converted[i],
                                &types[i],
                                expected,
                                fn_consts.is(i),
                            );
                        }
                        self.push_fnref_text_buffers(&mut converted, &work_vars);
                        let pres = std::mem::take(&mut self.pending_arg_pres);
                        let posts = std::mem::take(&mut self.pending_arg_posts);
                        let mut call = Value::CallRef(fn_work, converted);
                        self.wrap_arg_write_backs(&mut call, &ret_type, pres, posts);
                        let orig = std::mem::replace(code, Value::Null);
                        let mut ops = Self::bound_callee(fn_work, orig);
                        ops.push(call);
                        *code = v_block(ops, *ret_type.clone(), "fn_call_tmp");
                    }
                    t = *ret_type;
                } else {
                    // Named on both passes, as the call's own temporary is.
                    self.create_unique("__fn_ref_tmp", &t);
                    while !self.lexer.peek_token(")") && !self.lexer.peek_token("") {
                        self.expression(&mut Value::Null);
                        if !self.lexer.has_token(",") {
                            break;
                        }
                    }
                    self.lexer.token(")");
                    *code = Value::Null;
                }
            }
            // Plan-07 phase 1, steps 1.11 + 1.12 — wrap the chained
            // expression in a Span at the access-token position so
            // runtime null-deref / out-of-bounds errors can be
            // reported with the source location of the offending `.`
            // or `[` token.  Skip when the result is an `Iter` (range
            // subscript like `v[0..5]` produces an iterator that
            // parse_for / iterator() must pattern-match without
            // a Span wrapper) — the access token doesn't fault for
            // a range-subscript shape, only the eventual element
            // reads do, and those go through the normal `[idx]`
            // path inside the rewritten loop.
            if wrap_chain && !self.first_pass && !matches!(code, Value::Iter(_, _, _, _)) {
                let inner = std::mem::replace(code, Value::Null);
                *code = Value::with_span(chain_pos, inner);
            }
            if !self.lexer.peek_token(".") {
                t = self.tuple_value_held_once(code, t);
            }
            self.settle_operand(code);
            let is_slice = self.abstract_on() && t.without_deps() == recv_tp;
            self.check_postfix(&recv, step, is_slice, code);
            // --show-types --trace: log the resulting type after
            // each chaining step (`.field`, `.tuple_idx`, `[idx]`,
            // `(args)`).  Combined with the post-`parse_single`
            // log at the top, this produces a per-step "tape" of
            // how the type evolves through a chained expression
            // like `a.v.0` — the shape that hid the P197 dep loss.
            self.record_type_trace(&t);
        }
        self.chain_read(&links, operand_start, code, &t);
        // `@FR-I-Break` — `#break` after a projection: only a cursor VARIABLE names
        // the loop that walks it, and a cursor kept in a field or an element cannot be broken.
        // A capture is a field of the closure record: on pass 1 its name is a placeholder
        // variable, which steps here as its pass-2 field read does (`@FR-I-Cursor`).
        if self.lexer.peek_token("#")
            && self.lexer.peek_glued()
            && !matches!(code.unspan(), Value::Var(v) if !self.vars.is_capture_placeholder(*v))
        {
            let link = self.lexer.link();
            self.lexer.has_token("#");
            if self.lexer.peek_token("next")
                || matches!(self.lexer.peek().has, crate::lexer::LexItem::Identifier(ref s) if s == "next")
            {
                // `@FR-I-Cursor` (C23-R9) — `h.g#next`, `v[i]#next`: the step of a cursor kept in
                // a field or an element, the call `next(place)` lowers to on that same place.
                return self.place_step(code, &t);
            }
            if self.lexer.has_token("break") {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "`#break` ends the loop walking a cursor VARIABLE, and a cursor kept in a \
                         field or an element cannot be broken — hand the cursor itself to the \
                         function as a parameter, or end the loop where it is walked"
                    );
                }
                *code = Value::Null;
                return Type::Never;
            }
            self.lexer.revert(link);
        }
        t
    }

    /// `@FR-I-Cursor` (C23-R9) — `place#next`, with the lexer on `next`: one step of the
    /// cursor `place` holds (its type `tp`; a variable `c#next` too) — the type's
    /// `operator next` or its bound's stub, or a generator's built-in step — with the place
    /// itself as the receiver, so the cursor in the field or element is the one that moves.
    pub(crate) fn place_step(&mut self, code: &mut Value, tp: &Type) -> Type {
        let at = *self.lexer.peek_pos();
        self.lexer.has_keyword("next");
        let list = [code.clone()];
        let types = [tp.clone()];
        if let Some(stepped) = self.generator_step(code, &list, &types) {
            return stepped;
        }
        if let Some(d) = self.cursor_step(tp) {
            return self.call_nr(code, d, &list, &types, true, &[at], None);
        }
        if !self.first_pass && !tp.is_unknown() && !matches!(tp.base(), Type::Never) {
            diagnostic_at!(
                self.lexer,
                &at,
                Level::Error,
                "`#next` steps a cursor — a generator, or a type with `operator next` — and `{}` \
                 is neither",
                tp.base().source_name(&self.data)
            );
        }
        *code = Value::Null;
        Type::Unknown(0)
    }

    /// T1.5: parse a `.N` element index on a `&(T1, T2, ...)` reference-tuple.
    /// Updates `t` to the element type and rewrites `code` to `TupleGet(var, idx)`
    /// when `code` is a plain variable reference.
    /// The synthesized `__tuple<…>` struct a record-backed tuple receiver names — a plain
    /// `Reference(__tuple<…>)` (a loop variable, a local bound from a heap-tuple return) or the
    /// same behind the `&` a `&(…)` with a heap element denotes (tuples.md T-Ref).  Both read
    /// and write their elements as that struct's fields.
    /// The member types of a NULLABLE tuple — `(τ₁, …)?` in either of its two spellings, the
    /// stack tuple and the `Reference(__tuple<…>)` a stored one names — or `None` when `t` is
    /// not one.
    ///
    /// `@FR-N-Index` is the route that builds the type: `v[i]` on a `vector<(τ, τ)>` is
    /// `(τ, τ)?`, which the type parser refuses to SPELL (`types-history.md` D-Opt-NoNull) and
    /// the index produces anyway.  Every discharge of it works — `??`, `?`, and a chained
    /// `t?.0` — and only the undischarged reads had no answer: a member read and a destructure,
    /// which is why the members come back here rather than a bare yes/no (the destructure
    /// binds its targets to them so its refusal does not cascade).
    pub(crate) fn nullable_tuple_elems(&self, t: &Type) -> Option<Vec<Type>> {
        if !matches!(t, Type::Optional(_)) {
            return None;
        }
        self.tuple_elems(t)
    }

    /// Is `t` a tuple at all — in ANY of its homes, read through any `?` it arrived with?
    ///
    /// `@FR-T-Absent` / `@FR-N-Shape` — the stack tuple and the record-backed `__tuple<…>` are
    /// one notion in two spellings, so a site that asks *"is this a tuple?"* by naming
    /// `Type::Tuple` answers for one of them and silently declines the other.  That is how
    /// `t == null` came to be classified as a tuple question for a stack tuple and as an
    /// ordinary reference comparison for the boxed one, which answered by the RECORD's
    /// presence instead of by the members (`tuples.md` D-tup-10).
    ///
    /// One home, so the classification and [`null_test`](Parser::null_test)'s own gate cannot
    /// drift: they ask this, and a third spelling is added here rather than at either.
    pub(crate) fn is_tuple_shape(data: &crate::data::Data, t: &Type) -> bool {
        matches!(t.base(), Type::Tuple(_)) || Self::record_tuple_def(data, t.base()).is_some()
    }

    /// Can this tuple be ABSENT — is it the in-flight `(τ₁, …, τₙ)?` that an out-of-range read
    /// produces, as opposed to a tuple that exists?
    ///
    /// `@FR-T-Absent` — absence belongs to the `?`, never to the members.  `v[121134133]` on a
    /// `vector<(τ, τ)>` yields `(τ, τ)?`, a type no author may SPELL (`1423` refuses it by name)
    /// and the index produces anyway; it lives in a LOCAL and nowhere else.  Everything a
    /// program can write down is a tuple that EXISTS whatever its members hold — a written
    /// `(τ₁?, …, τₙ?)`, a declared member-nullable return, a field read.  `(null, null)` is such
    /// a tuple: it is there, holding two nulls.
    ///
    /// This is therefore the gate on the three operators that ask about absence — `?` and `??`
    /// discharge one, and `t == null` tests for one — and the distinction is STATIC, decided by
    /// the type on the line, even though both spellings hold the same all-null bytes at run
    /// time.  Both homes qualify: a stack `(τ, τ)?` and the boxed `ref(__tuple<…>)?` that a
    /// generic `-> T?` instantiated at a tuple delivers.
    ///
    /// One home beside [`is_tuple_shape`](Parser::is_tuple_shape), which answers the different
    /// question *"is this a tuple at all"* — the two are asked together and must not drift.
    pub(crate) fn is_absent_tuple(data: &crate::data::Data, t: &Type) -> bool {
        matches!(t, Type::Optional(_)) && Self::is_tuple_shape(data, t)
    }

    /// Does this type carry a tuple that EXISTS — the receiver `?` and `??` have nothing to
    /// discharge from?  The complement of [`is_absent_tuple`](Parser::is_absent_tuple) within
    /// the tuples.
    pub(crate) fn is_existing_tuple(data: &crate::data::Data, t: &Type) -> bool {
        Self::is_tuple_shape(data, t) && !Self::is_absent_tuple(data, t)
    }

    /// The place of the element a tuple-typed `code` reads out of a vector (`v[5]`), whether
    /// the read stands bare or inside the block that unboxes it; `None` for any other tuple.
    pub(crate) fn tuple_element_ref(&self, code: &Value) -> Option<Value> {
        let read = match code.unspan() {
            Value::Block(b) => match b.operators.first().map(Value::unspan) {
                Some(Value::Set(_, src)) if b.name == "tuple_unbox" && b.operators.len() == 2 => {
                    src.unspan()
                }
                _ => return None,
            },
            other => other,
        };
        match read {
            Value::Call(d, _)
                if matches!(
                    self.data.def(*d).name(),
                    "OpGetVector" | "OpGetVectorNullable" | "OpVectorRef" | "OpVectorRefNullable"
                ) =>
            {
                Some(read.clone())
            }
            _ => None,
        }
    }

    /// Does this `?` / `??` subject name a tuple the program HOLDS — a local, a field read, a
    /// literal — rather than an ELEMENT READ, whose value may not be there?
    ///
    /// The type alone cannot separate the two, and that is measured rather than assumed:
    /// `@FR-N-Index` trusts a CONSTANT index by contract, so `v[0]` is typed `(τ₁, …, τₙ)` with no
    /// `?` even though the read can still miss at run time — `823-element-bind-ownership.loft`
    /// asserts exactly that ("an out-of-range tuple element is absent"), and nine shipped
    /// scripts discharge such a read.  Only a VARIABLE index carries the `?` that
    /// [`is_absent_tuple`](Parser::is_absent_tuple) reads.
    ///
    /// So the subject's own spelling decides: a tuple the program holds arrives as its variable
    /// or as a built tuple value (a field read lowers to a tuple of member reads), while an
    /// element read arrives as the block that unboxes it.  Keeping the refusal to the held
    /// spellings is what makes it the owner's 2026-09-16 ruling — `?`/`??` mean nothing on a
    /// tuple that is there — without withdrawing `v[i] ?? d`, which is the idiom the ruling
    /// names as the one that must keep working.
    ///
    /// A CALL is held too — of a function or through a function value, in both of the homes a
    /// tuple return arrives in (the stack tuple, or the boxed `__tuple<…>` a heap-carrying
    /// return travels as): `(T-Absent)` names "a declared member-nullable return" among the
    /// tuples that EXIST, and the one call that answers an absence is a generic `-> T?`
    /// instantiated at a tuple, whose type carries the `?` that
    /// [`is_existing_tuple`](Parser::is_existing_tuple) already reads.  Admitting only the two
    /// spellings above let `mk()?` and `mk() ?? d` compile on a `-> (integer, text)` while the
    /// same discharge of its result held in a local was refused.  An OPERATOR call
    /// is not held: it is the element read itself, the shape the refusal must not reach.
    /// Everything else — the `tuple_unbox` block an element read arrives as, a `??` chain, a
    /// branch — answers no, which can only leave a discharge admitted, never refuse one.
    fn tuple_subject_is_held(data: &crate::data::Data, code: &Value) -> bool {
        match code.unspan() {
            Value::Var(_) | Value::Tuple(_) | Value::CallRef(..) => true,
            // (`t as (integer, text)` is a tuple whatever the text holds.)
            Value::Call(d, _) => {
                let op = data.def(*d);
                !op.is_operator() || op.name() == "OpCastVectorFromText"
            }
            _ => false,
        }
    }

    /// The members of a BOXED tuple whose only difference from `stack`'s elements is each
    /// member's `?`, or `None` when the two types are not that pair.
    ///
    /// `@FR-T-Absent` — a tuple is one loft type written two ways, and
    /// [`unboxes_stored_tuple`](Parser::unboxes_stored_tuple) answers the pair only when the
    /// record's members are `is_equal` to the destination's elements.  A boxed tuple whose
    /// members are NULLABLE — `__tuple<integer?,text?>`, which is what a declared
    /// `-> (integer?, text?)` return carries — therefore declines against the stack spelling an
    /// author writes for it, one `?` per member apart (`D-tup-10`).
    ///
    /// Answered as the RECORD's own member types, never the stack side's, because the caller
    /// needs the spelling that KEEPS the `?`: dropping it would ask a later conversion to put
    /// nullable members into non-null elements, which is the store direction `@FR-N-Store`
    /// refuses.  With the members kept, that conversion is the unbox `unboxes_stored_tuple`
    /// already names and its own equality holds on both sides.
    ///
    /// Compared through `base()` on both sides, so this asks about the MEMBERS and not about a
    /// wrapper either spelling happened to arrive with (`@FR-N-Shape`).
    fn boxed_tuple_members_modulo_null(&self, boxed: &Type, stack: &Type) -> Option<Vec<Type>> {
        let d_nr = Self::record_tuple_def(&self.data, boxed.base())?;
        let Type::Tuple(stack_elems) = stack.base() else {
            return None;
        };
        let attrs = self.data.def(d_nr).attributes();
        if attrs.is_empty() || attrs.len() != stack_elems.len() {
            return None;
        }
        attrs
            .iter()
            .zip(stack_elems)
            .all(|(a, d)| a.typedef.base().is_equal(d.base()))
            .then(|| attrs.iter().map(|a| a.typedef.clone()).collect())
    }

    /// The element types of a TUPLE in any of its spellings, or `None` for a type that is no
    /// tuple.
    ///
    /// `@FR-T-Absent` / `@FR-N-Shape` — a tuple has three homes (the stack tuple, a `&(…)`
    /// link, and the record-backed `__tuple<…>` a heap-carrying tuple is boxed into) and each
    /// of them can arrive with its `?` on, because an index miss, a keyed miss and a generic
    /// `T?` all mint one.  Six spellings of one notion: a site that asks the shape question
    /// through this cannot answer for some of them and refuse the rest, which is how a generic
    /// `T?` at a tuple came to be told *"`__tuple<integer,text>?` is not a tuple"* while the
    /// stack spelling beside it read its members (`D-tup-10`).
    pub(crate) fn tuple_elems(&self, t: &Type) -> Option<Vec<Type>> {
        match t.base() {
            Type::Tuple(elems) => Some(elems.clone()),
            Type::RefVar(inner) => match inner.base() {
                Type::Tuple(elems) => Some(elems.clone()),
                other => self.record_tuple_elems(other),
            },
            other => self.record_tuple_elems(other),
        }
    }

    /// The attribute types of the synthetic `__tuple<…>` record, when `t` is one.
    fn record_tuple_elems(&self, t: &Type) -> Option<Vec<Type>> {
        Self::record_tuple_def(&self.data, t).map(|d| {
            self.data
                .def(d)
                .attributes()
                .iter()
                .map(|a| a.typedef.clone())
                .collect()
        })
    }

    /// The `__tuple<…>` record `t` names, straight or through a link.
    pub(crate) fn record_tuple_def(data: &crate::data::Data, t: &Type) -> Option<u32> {
        let d = match t {
            Type::Reference(d, _) => *d,
            Type::RefVar(inner) => match **inner {
                Type::Reference(d, _) => d,
                _ => return None,
            },
            _ => return None,
        };
        data.def(d).name().starts_with("__tuple<").then_some(d)
    }

    /// `@FR-T-Proj`: a tuple's member is a LITERAL index and nothing else — report a member
    /// that is not one, and CONSUME it.
    ///
    /// The three sites read the index with [`Lexer::has_long`] rather than `has_integer`,
    /// because the lexer splits a numeric literal at `i32::MAX`: above it the token is
    /// `LexItem::Long`, which `has_integer` does not match.  So `t.2147483648` reached THIS
    /// refusal — *"requires a numeric index"* about a literal that plainly is one — while
    /// `t.2147483647` reported the out-of-range error it shares a fault with.  An index that
    /// large is out of range for every tuple; which of the two answers it gets should not
    /// turn on the width the lexer picked.
    ///
    /// The one home for that question, which the three projection sites (stack tuple,
    /// record-backed `__tuple<…>`, `&(…)` reference tuple) each used to answer for
    /// themselves.  Consuming the offending name is the half that was missing everywhere: a
    /// member left in the stream reaches the statement parser, which reports `Expect token ;`
    /// about a statement whose real fault has already been named.
    fn tuple_member_not_a_literal(&mut self, code: &mut Value) {
        diagnostic!(
            self.lexer,
            Level::Error,
            "Tuple element access requires a numeric index (e.g. .0, .1)"
        );
        if self.lexer.has_identifier().is_some() {
            // Consuming the name is not enough on the LEFT of an assignment: `t._0 = 9`
            // then reads as `t = 9`, and the reader is told their tuple *"cannot change
            // type from `__tuple<integer,text>` to integer"* — a second error, about a type
            // they cannot write, in place of the one that is true.  `Value::Drop` is the
            // marker `fields.rs` already uses to keep an errored member access from
            // collapsing into a plain `Value::Var`, and the assignment path reads it.
            *code = Value::Drop(Box::new(code.clone()));
        }
    }

    /// `@FR-T-Proj`: an out-of-range index is a STATIC error, never a runtime null — the
    /// second half of the same question, and the same three sites ask it.
    ///
    /// Reports and answers `true` when `idx` names no element, leaving the caller to pick
    /// its own recovery type.
    fn tuple_index_out_of_range(&mut self, idx: usize, arity: usize) -> bool {
        if idx >= arity {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Tuple index {idx} out of range — tuple has {arity} elements"
            );
            return true;
        }
        false
    }

    /// Read one element of a `&(…)` reference tuple — `@FR-T-Proj` for the reference home,
    /// the third of the three sites that answer it (see the stack-tuple site in
    /// [`Parser::operators`] for the other two).
    fn parse_ref_tuple_elem(&mut self, t: &mut Type, code: &mut Value, elems: &[Type]) {
        if let Some(idx) = self.lexer.has_long() {
            let idx = idx as usize;
            if self.tuple_index_out_of_range(idx, elems.len()) {
                *t = Type::Unknown(0);
            } else {
                *t = elems[idx].clone();
                if let Value::Var(var_nr) = code {
                    *code = Value::TupleGet(*var_nr, idx as u16);
                }
            }
        } else {
            self.tuple_member_not_a_literal(code);
        }
    }

    /// @PLN102 case-B flip grandfather — is `code` a call to a fn DECLARED nullable
    /// (`-> τ?`)?  The domain lattice may narrow such a call's result to non-null at a
    /// specific site (`sqrt(a*a + b*b)`), but a `??` / `== null` guarding it is still a
    /// real defense of a declared-nullable op, never "redundant".  Distinct from a bare
    /// non-null field (`s.nn ?? d`), which IS redundant and still warns.
    pub(super) fn call_declares_nullable(&self, code: &Value) -> bool {
        matches!(code.unspan(), Value::Call(d, _)
            if matches!(self.data.def(*d).returned(), Type::Optional(_)))
    }

    /// The start of the lookahead token, as (line, column).
    pub(crate) fn next_token_at(&self) -> (u32, u32) {
        let at = self.lexer.peek_pos();
        (at.line, at.pos)
    }

    /// Why the subject of the `??` at `at` can never be absent, read from its form
    /// (`@FR-N-Coal`): `e!`, `e ?? return` and `e ?? panic(…)` have stopped or left on an absent
    /// `e` (the `ncr` block), and a struct or a list that is written out always exists.  `None`
    /// for any other form — a plain call, an index or a name may be absent, and its default can
    /// still run.
    fn always_there(&self, code: &Value, tp: &Type, at: (u32, u32)) -> Option<&'static str> {
        match code.unspan() {
            Value::Block(bl) if bl.name == "ncr" => {
                Some("an absent value has already stopped or left before it")
            }
            Value::Block(bl) if bl.name == "Object" => {
                Some("a value that is written out is always there")
            }
            _ if self.list_literal_end == at && Self::is_collection_literal(code, tp) => {
                Some("a value that is written out is always there")
            }
            _ => None,
        }
    }

    /// Desugar `lhs ?? ...` — both the plain-default form and the
    /// `?? return ret_expr` early-return form.  Lifted out of
    /// [`Self::handle_operator`] so each shape has its own focused helper.
    ///
    /// `?? default`         → `if lhs_nonnull { lhs } else { default }`,
    ///                        with a temp for non-trivial lhs.
    ///
    /// `?? return ret_expr` → `{ tmp = lhs; if is_null(tmp) { return ret_expr }; tmp }`.
    fn handle_null_coalesce(
        &mut self,
        var_tp: &Type,
        code: &mut Value,
        precedence: usize,
        ctp: &mut Type,
        op_pos: &Position,
    ) {
        // A tagged slot's value is read through its tag before anything else asks about it:
        // the subject is a pointer from here on (`@FR-L-Null-Which`), so the null test, the
        // default's hint and the result type all see `S?`, never the slot's synthetic.
        self.read_through_tag(code, ctp);
        // Redundant-coalesce warning — fire ONLY when the LHS type is genuinely
        // non-null.  `expr_not_null` tracks the last-read name's not-null-ness but
        // does NOT account for a fault op (`sqrt`, `/`, `ln`, …) nulling a non-null
        // input — `sqrt(non_null_negative)` IS null — so it can be stale-true over an
        // `Optional`-typed result.  The type is the authority: an `Optional` LHS means
        // the `??` is genuinely needed, so gate on it (else the lint contradicts the
        // type system, which correctly REQUIRES the discharge — @PLN102 case E).
        // Grandfather (case-B flip): a call to a fn DECLARED `-> τ?` whose result the
        // domain lattice just narrowed to non-null (`sqrt(a*a+b*b) ?? d`) is a real
        // defense, not redundant — never warn on a declared-nullable-returning call.
        // loft#1003 — `(diagnostic index, line, column)` of a `redundant-coalesce` notice
        // whose deletion span is still open, or `None` when none fired.
        let mut redundant_at: Option<(usize, u32, u32)> = None;
        // `@FR-T-Absent` — a tuple that EXISTS earns the refusal below, and this lint would put
        // a contradictory line above it: it says the default "is never used" while the coalesce
        // it describes is about to be rejected outright.  Measured before the refusal existed,
        // the pair was worse than contradictory — `s.t ?? (9, "d")` on a field holding
        // `(null, null)` warned "never used" and then USED the default, answering `9 d`.
        // `(I-Narrow-Opt)` — into a NARROW integer destination the LHS does not provably fit,
        // `?? d` is the checked narrowing's fallback, not a null discharge: `c.b = over ?? 0`
        // on a `u8` field stores 0 for 999, and the refusal it cures NAMES this spelling as
        // the cure.  Asked through the refusal's own predicate, so lint and refusal cannot
        // disagree about which stores are narrowings (loft#1593 sends every `limit(…)` slot
        // through here as well).
        let narrowing_fallback = Self::is_narrowing_int(ctp.base(), var_tp.base());
        // (`op_pos` is the cursor just past the `??`, two columns wide.)
        let there = self.always_there(code, ctp, (op_pos.line, op_pos.pos.saturating_sub(2)));
        if (self.expr_not_null || there.is_some())
            && !self.first_pass
            && !matches!(ctp, Type::Optional(_))
            && !narrowing_fallback
            && !Self::is_existing_tuple(&self.data, ctp)
            && !matches!(ctp.base(), Type::Function(..))
            && !self.call_declares_nullable(code)
        {
            let why = there.map_or_else(
                || format!("'{}' is 'not null',", self.expr_not_null_name),
                |there| format!("{there}, so the"),
            );
            diagnostic!(
                self.lexer,
                Level::Warning,
                code = "redundant-coalesce",
                "Redundant null coalescing — {why} default is never used",
            );
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Mechanical,
                title: "delete the `?? <default>`".to_string(),
                condition: None,
                // Spelled below, once the default has been parsed and the span has an end
                // (loft#1003).  The notice has to fire HERE — it is about the `??` — but
                // the deletion runs through a default that does not exist yet.
                edit: None,
                concept: "null coalescing",
                concept_ref: "@F2",
            });
            // `op_pos` is the `??`'s own position — the lexer's cursor is no help here,
            // it has already scanned past the default (loft#1003).
            // `op_pos` is the cursor just PAST the `??`, so the token itself starts two
            // columns back.  The lexer's own cursor is no help — it has already scanned
            // beyond the default (loft#1003).
            redundant_at = self
                .lexer
                .last_diagnostic_index()
                .filter(|_| op_pos.pos >= 3)
                .map(|i| (i, op_pos.line, op_pos.pos - 2));
        }
        self.expr_not_null = false;
        // Plan-07 phase 4h — if the `??` LHS is the just-emitted
        // field read site (set by `Parser::field()`), mark the
        // (struct, field) as defended so the not-null hint won't
        // fire on it.  Conservative: covers `p.field ?? default`;
        // complex expressions like `(p.field + 1) ?? 0` and
        // `if p.field != null` are slice-2 work.
        if let Some(key) = self.last_field_read_site.take() {
            self.defended_field_reads.insert(key);
        }

        // C54.G-hybrid: if the LHS is an immediate arithmetic call
        // (`a + b` / `a - b` / etc.), swap it to the Nullable variant so
        // overflow / div-zero produce `i32::MIN` instead of trapping — the
        // `??` below then discharges the null to the RHS.  Only the
        // outermost op gets swapped; nested sub-expressions still trap.
        if !self.first_pass {
            Self::silence_guarded(code, &self.data);
        }

        // @PLN25 slice (b): a `??` discharges null, so its RESULT is the non-null base. Peel
        // any `Optional` from the LHS type here so the null-check builder + the result type
        // see the base (e.g. `Optional<text>` routes exactly as plain `text` did pre-marker).
        // Through a `&` LINK first.  `@FR-C-Ref`: a `&τ` reads through to its
        // referent, so a `??` on a linked slot is a read of the SLOT and its result is the
        // slot's non-null base.  `base()` peels only `Optional`, so for a `&τ?` it was the
        // identity: the coalesce typed its own result `&integer?`, against which EVERY
        // default is a mismatch, and `p ?? 0` inside a `&integer?` parameter was reported as
        // the author's error.
        // `@FR-T-Absent` — the `?` half's rule, for the same reason: `??` discharges an
        // absence, a tuple a program writes down EXISTS, and `(null, null)` is such a tuple
        // rather than an absent one.  Reported and then ALLOWED TO PROCEED, unlike `?`: the
        // right operand still has to be parsed, and returning here would leave `?? <default>`
        // unconsumed and cascade a second error about the default (owner ruling 2026-09-16,
        // `tuples.md` D-tup-10).
        if !self.first_pass
            && Self::is_existing_tuple(&self.data, ctp)
            && Self::tuple_subject_is_held(&self.data, code)
        {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`??` has nothing to discharge — `{}` is a tuple that EXISTS, and only a tuple \
                 read out of range is absent.  Discharge the member you mean (`t.0 ?? d`)",
                ctp.source_name(&self.data)
            );
        }
        // `@FR-N-Opt` — a FUNCTION type has no null, so `??` has nothing to test on one, exactly
        // as `f != null` has nothing to compare.  Refused so the two spellings agree; an
        // absent fn-ref (an element read out of range) is callable and answers its return
        // type's null (`@FR-L-FnAbsent`).  Reported and then allowed to proceed, for the
        // reason the tuple refusal above gives.
        if !self.first_pass && matches!(ctp.base(), Type::Function(..)) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`??` has nothing to test — a function value has no null.  To fall back to \
                 another function, check the index (`if i < len(fs) {{ fs[i] }} else {{ d }}`), \
                 or keep the function in a struct field and discharge the struct (`(acts[k] ?? fallback).f(x)`)"
            );
        }
        *ctp = match &*ctp {
            Type::RefVar(inner) => inner.base().clone(),
            other => other.present(),
        };
        let lhs_type = ctp.clone();
        // @PLN17: boolean now has a real null sentinel (255), so `??` works — the
        // null-check for a boolean LHS is `lhs == null` (raw `== 255`), NOT the
        // value's truthiness (see the Boolean arm in `null_check_builder` below).
        // `false ?? x` stays `false` (false is not null); `null ?? x` → x.
        if self.lexer.has_token("return") {
            self.build_null_coalesce_return(code, ctp, &lhs_type);
        } else if self.lexer.peek_token("break") || self.lexer.peek_token("continue") {
            // `?? break` / `?? continue` leave the loop on a null exactly as `?? return` leaves
            // the function: the word is parsed as the expression it is anywhere else, which
            // checks it stands in a loop and answers `Never` (@FR-N-Coal's `d ⇐ τ` through
            // @FR-C-Never).
            let mut exit = Value::Null;
            self.expression(&mut exit);
            self.null_coalesce_exit(code, ctp, &lhs_type, exit);
        } else {
            self.build_null_coalesce_default(var_tp, code, precedence, ctp, &lhs_type);
        }
        // loft#1003 — the default is parsed, so the deletion now has an end.  Spelling it
        // here is what lets `loft fix` see this fix at all: it reports only fixes carrying
        // an `edit`, which is why it could act on no warning-level fix in the whole index.
        //
        // Only when the whole `?? <default>` sits on ONE line — an `Edit` is a single-line
        // span, and a fix that cannot be placed must not be spelled (the same rule the
        // checked-cast edit above follows).
        if let Some((idx, line, start_col)) = redundant_at
            && let Some((end_line, end_col)) = self.ncc_default_end.take()
            && end_line == line
            && end_col > start_col
        {
            {
                self.lexer.set_fix_edit(
                    idx,
                    0,
                    crate::diagnostics::Edit {
                        line,
                        col: start_col,
                        len: end_col - start_col,
                        text: String::new(),
                    },
                );
            }
        }
        self.ncc_default_end = None;
    }

    /// *"`src` is NOT null"* for a `??` whose subject has type `tp` — the ONE place
    /// that answers it for the coalesce, as [`null_test`](Parser::null_test) does for
    /// the `== null` comparison.
    ///
    /// Which test that is depends on the type, and every arm below exists because a
    /// different representation carries null differently: a tuple in its first field,
    /// a synthetic `__nullable<S>` in its discriminant, the whole heap-DbRef family in
    /// `rec`, a boolean in the `255` byte, and every remaining scalar through its
    /// registered `OpConv*FromX → Boolean`.
    ///
    /// **A type VARIABLE has no answer yet, so it does not get one.**  The
    /// site is stamped [`TV_NULLCHECK`](Parser::TV_NULLCHECK) and
    /// [`rewrite_generic_type_defaults`](Parser::rewrite_generic_type_defaults) re-runs
    /// this same dispatch once `T` is concrete.  A nested generic — where `concrete` is
    /// still an outer template's variable — re-stamps through that same call and stays
    /// deferred, the way loft#1016 / #1020 / #1028 each do.
    /// Enforces the test half of @FR-N-Coal — `e ?? d` discharges `τ?` to `τ`, and this is
    /// the per-representation `is null` that decides whether `d` is taken.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn coalesce_not_null(&mut self, src: &Value, tp: &Type) -> Value {
        if self.is_type_var_operand(tp) {
            // Deferred, NOT decided.  The placeholder is an attribute-less struct, so
            // every arm below would read it as a reference and bake `rec != 0` — which
            // substitution keeps while it rewrites the type around it.
            return v_block(vec![src.clone()], tp.clone(), Self::TV_NULLCHECK);
        }
        // Tuple values are not heap-DbRef and have no `.rec != 0` discriminant;
        // testing the WHOLE tuple as a DbRef (the default `convert(Tuple, Boolean)`
        // path) produces wrong native code (a tuple where a boolean belongs) and
        // silent corruption on interpret (treating bytes as a DbRef tag).
        //
        // `@FR-T-Absent` says which members decide it: **a tuple is absent when EVERY
        // member is null**, `optional((τ₁, …, τₙ)) ≡ (τ₁?, …, τₙ?)`.  So this is an OR of
        // the members' own not-null answers, and it stops at the first present one.
        //
        // Reading only member 0 — the convention this used to carry — is the same test for
        // an OOB read (`OpGetVectorNullable` nulls every member at once) and a DIFFERENT
        // one for every tuple that is partly present, which is the case a program actually
        // builds: `t: (integer?, integer?) = (null, 2)` was discharged WHOLLY, so
        // `(t ?? (9, 9)).1` answered 9 and the present 2 was gone with no diagnostic.
        if let Type::Tuple(elems) = tp
            && !elems.is_empty()
            && let Value::Var(v) = src
        {
            let elems = elems.clone();
            let mut prelude = Vec::new();
            // Fold from the LAST member back, so the emitted form is
            // `if m₀ { true } else { if m₁ { true } else { … } }` — short-circuit in source
            // order, and a member is only read when every earlier one answered null.
            let mut acc: Option<Value> = None;
            for (i, elem_tp) in elems.iter().enumerate().rev() {
                // RECURSE rather than calling the generic `convert(elem_tp, Boolean)`: the
                // heap-DbRef branch below exists precisely because that generic path has no
                // registered `OpConv*FromX -> Boolean` for a collection and hands back the
                // bare Var, which the interpreter then tests as raw bytes.  Asking it here
                // puts a `vector` member through exactly that hole: `v[0] ?? fb` then
                // answers the FALLBACK for a PRESENT element, losing the scalar half with
                // it, on `--interpret` only.  A `Reference` member hides it: that one does
                // have a generic path.  Recursion is also what keeps the answers from
                // drifting, which is the same reason `data::is_scalar` is one list.
                //
                // A member that is ITSELF a tuple cannot be reached by recursing on the
                // value: `TupleGet` addresses a VAR and an index, so `x.0.0` has no
                // spelling, and the recursion hands `TupleGet` back into this function
                // where the `Value::Var` guard rejects it.  The question then fell through
                // to the generic path, which returns the operand unconverted — `if __ncc_1.0`
                // with a TUPLE where a boolean belongs, which native refuses and the
                // interpreter reads as raw bytes.  Bind the inner tuple and ask
                // the same question of THAT, so the sentinel is found however deep it is.
                //
                // PEELED, and that is load-bearing: the arms below match some types in their
                // BARE spelling only (`matches!(tp, Type::Boolean)`), because the top-level
                // caller peels `Optional` before it ever gets here.  A member type arrives
                // UNPEELED, so a `boolean?` member missed its arm and fell to the generic
                // truthiness convert — where `false` reads as absent.  Measured: a tuple
                // `(integer?, boolean?) = (null, false)` took the DEFAULT while the same tuple
                // with a bare `boolean` member kept its value, and a direct `b: boolean? =
                // false; b ?? true` was right all along, because that path peels.
                let elem_tp = elem_tp.base();
                let member = if matches!(elem_tp, Type::Tuple(_)) {
                    let inner = self.create_unique("ncc_inner", elem_tp);
                    self.vars.defined(inner);
                    // Read for the test alone: the member stays the tuple's (`@FR-O-Borrow`).
                    self.vars.set_skip_free(inner);
                    prelude.push(v_set(
                        inner,
                        Value::TupleGet(*v, u16::try_from(i).unwrap_or(0)),
                    ));
                    self.coalesce_not_null(&Value::Var(inner), elem_tp)
                } else {
                    self.coalesce_not_null(
                        &Value::TupleGet(*v, u16::try_from(i).unwrap_or(0)),
                        elem_tp,
                    )
                };
                acc = Some(match acc {
                    None => member,
                    Some(rest) => v_if(member, Value::Boolean(true), rest),
                });
            }
            let cond = acc.unwrap_or(Value::Boolean(true));
            if prelude.is_empty() {
                cond
            } else {
                prelude.push(cond);
                v_block(prelude, Type::Boolean, "ncc tuple members")
            }
        } else if let Some(d_nr) = Self::record_tuple_def(&self.data, tp.base())
            && let Some(elems) = self.tuple_elems(tp)
            && !elems.is_empty()
        {
            // @FR-T-Absent — the RECORD home of the tuple the arm above answers for.  A
            // heap-carrying tuple is boxed into the synthetic `__tuple<…>` struct, and the
            // rule is stated on the TYPE rather than on where the value happens to live:
            // absent is "every member null" in whichever home it lives in.
            //
            // The arm above cannot serve it.  `Value::TupleGet` addresses a STACK tuple by
            // var and index and has no spelling for a record's field, so the members are
            // read at the synthetic struct's own offsets instead — the same offsets and the
            // same `get_val` that `.0` already reads them through (`tuples.md` D-tup-10).
            //
            // Without this arm the boxed spelling fell to the reference arm below and
            // answered by the RECORD's presence: a return buffer that exists holding two
            // nulls read as PRESENT, so `q == null` was `false` with every member null while
            // the stack spelling beside it answered `true` — on both backends, silently.
            //
            // The presence test comes FIRST and short-circuits, because a record that is not
            // there has no members to read: the absent spelling of this type — a generic
            // `T?` whose callee returned `null` — carries `rec == 0`, which is the test the
            // reference dispatch below calls total over every value a read answers.
            let offsets = crate::data::stored_tuple_offsets_for_def(
                &self.data,
                &self.database,
                d_nr,
                elems.len(),
            );
            let mut prelude = Vec::new();
            let mut acc: Option<Value> = None;
            // Folded from the LAST member back, so the emitted form short-circuits in source
            // order exactly as the stack arm's does.
            for (i, elem_tp) in elems.iter().enumerate().rev() {
                let off = offsets.as_ref().map_or_else(
                    || crate::data::element_stack_offsets(&elems)[i] as u32,
                    |v| u32::from(v[i]),
                );
                // PEELED for the reason the stack arm peels: the arms below match some types
                // in their bare spelling only, so a `boolean?` member would miss its arm and
                // fall to the generic truthiness convert, where `false` reads as absent.
                let nullable = matches!(elem_tp, Type::Optional(_));
                let linked = self.out_of_line_tuple_member(d_nr, i, elem_tp, off, src);
                let elem_tp = elem_tp.base();
                let member = match linked {
                    Some(read) => read,
                    None => self.get_val(elem_tp, nullable, off, src.clone(), u32::MAX),
                };
                // A member that is itself a tuple is bound first, for the reason the stack
                // arm binds one: the tuple arms address members through a VAR, and a member
                // read is a call.
                let not_null = if matches!(elem_tp, Type::Tuple(_)) {
                    let inner = self.create_unique("ncc_rec_inner", elem_tp);
                    self.vars.defined(inner);
                    // Read for the test alone: the member stays the record's (`@FR-O-Borrow`).
                    self.vars.set_skip_free(inner);
                    prelude.push(v_set(inner, member));
                    self.coalesce_not_null(&Value::Var(inner), elem_tp)
                } else {
                    self.coalesce_not_null(&member, elem_tp)
                };
                acc = Some(match acc {
                    None => not_null,
                    Some(rest) => v_if(not_null, Value::Boolean(true), rest),
                });
            }
            let any_member_present = acc.unwrap_or(Value::Boolean(true));
            let rec_present = self.cl("OpConvBoolFromRef", std::slice::from_ref(src));
            let cond = v_if(rec_present, any_member_present, Value::Boolean(false));
            if prelude.is_empty() {
                cond
            } else {
                prelude.push(cond);
                v_block(prelude, Type::Boolean, "ncc record tuple members")
            }
        } else if let Type::Enum(syn, true, _) = tp
            && self.data.def(*syn).name.starts_with("__nullable<")
        {
            // @PLN25 E2 — a synthetic `__nullable<S>` enum backs an INLINE
            // field / vector element (no DbRef slot), so null is discriminant 0
            // — NOT the `.rec`/store_nr sentinel that `OpConvBoolFromRef` below
            // tests (it would misread the inline value).  The builder produces
            // "is NOT null" (v_if true → keep lhs), so test discriminant != 0.
            // Mirrors the E2a.4 `== null` lowering (`enum_null`).
            let get_enum = self.cl("OpGetEnum", &[src.clone(), Value::Int(0)]);
            let disc = self.cl("OpConvIntFromEnum", &[get_enum]);
            let is_null = self.cl("OpEqInt", &[disc, Value::Int(0)]);
            self.cl("OpNot", &[is_null])
        } else if Self::is_collection_type(tp.base()) {
            // A collection answers through [`collection_is_null`](Parser::collection_is_null),
            // the same lowering `== null` uses, because they are one question.  Reading the
            // `rec` of a heap DbRef — what the arm below does — is right only for a value
            // that IS the collection; a field, an element and a parameter given either are
            // addresses of the SLOT holding it, and their `rec` belongs to the holder.
            //
            // `is_collection_type` also covers `spatial` (`Radix`) and `trie`, which the
            // hand-written variant list below never named: they fell through to the generic
            // `convert`, which has no `OpConv*FromX -> Boolean` for a collection and hands
            // back the bare handle — so the interpreter tested twelve pointer bytes as a
            // boolean and `--native` would not compile the `if` at all.
            let is_null = self.collection_is_null(src);
            self.cl("OpNot", &[is_null])
        } else if matches!(tp, Type::Reference(_, _) | Type::Enum(_, true, _)) {
            // value-block-borrow-cleanup cluster IV: a heap-DbRef type registers no
            // `OpConv*FromX → Boolean`, so the generic `convert(Reference, Boolean)` hands
            // back the bare Var and the interpreter's `GotoFalseWord` tests the FIRST BYTE
            // of a twelve-byte pointer.  `OpConvBoolFromRef` asks `rec != 0` instead.
            //
            // Right for a bare reference and a struct-enum, whose value IS the record it
            // points at — a missing one has no record.  A COLLECTION is the case above:
            // there the DbRef addresses the slot HOLDING the collection, so `rec` names
            // the holder and says nothing about what the slot contains.
            // loft#1529 — a nullable struct-enum SLOT (a field or an element read) is a
            // sub-reference whose `rec` is the holder's, so `rec != 0` called every absent slot
            // present.  Its tag says, through the one null test that already reads it.
            //
            // Every struct-enum asks `null_test` now, not only a slot view: an `E` slot holds
            // the null `(N-Store)` lets into it, and a local bound from one is a sub-reference
            // the `rec` test calls present — `x = s.e; x ?? d` never took its default.
            let as_optional = Type::Optional(Box::new(tp.clone()));
            if matches!(tp.base(), Type::Enum(_, true, _))
                && let Some(not_null) = self.null_test(src.clone(), &as_optional, true)
            {
                not_null
            } else {
                let conv_nr = self.data.def_nr("OpConvBoolFromRef");
                Value::Call(conv_nr, vec![src.clone()])
            }
        } else if matches!(tp, Type::Boolean) {
            // @PLN17 — the null-check is "is NOT null" (v_if true → keep lhs).
            // For a boolean that is `src != null` (raw `!= 255`), NOT the
            // value's truthiness — so `false ?? x` keeps `false`.
            let null_b = self.cl("OpConvBoolFromNull", &[]);
            self.cl("OpNeBool", &[src.clone(), null_b])
        } else if matches!(tp.base(), Type::Function(..)) {
            // `@FR-T-Absent` — a function value is its number and its closure half, and it is
            // there when the number is.  No `OpConv*FromX → Boolean` takes one, so the generic
            // arm below handed the whole value back and its number was read as a boolean's byte.
            // One read off a record is asked for its number alone: the pair is wider than the
            // operator takes, and the stack kept the rest.
            let number = match src.unspan() {
                Value::Block(b) if b.name == "fn_ref_field_read" => b.operators.first(),
                _ => None,
            };
            let number = number.unwrap_or(src).clone();
            self.cl("OpConvBoolFromInt", &[number])
        } else {
            let mut nc = src.clone();
            // @FR-N-Store admits a null TEST: this reads whether the value is absent, it
            // does not store it anywhere, so the nullable→non-null store face must not
            // ask.  Plain `convert` asked it and reported *"a nullable `integer?` is
            // stored into a slot of the non-null type `boolean`"* — a warning naming a
            // `boolean` slot the author never wrote, at the site of their own `??`, whose
            // whole job is to discharge that null.  `null_test` reaches the same question
            // through `convert_admitting` for the same reason; the two are one question
            // (@FR-T-Absent says so for a tuple explicitly) and now admit alike.
            //
            // A tuple made it loud rather than new: the members are tested one by one, so
            // the count of warnings became the ARITY of the tuple.
            self.convert_admitting(&mut nc, tp, &Type::Boolean);
            nc
        }
    }

    /// `lhs ?? return ret_expr` — emit the block that returns early when `lhs`
    /// is null and otherwise evaluates to `lhs`.
    ///
    /// The return is the statement `return ret_expr` (`@FR-C-Never`): [`Self::parse_return`]
    /// parses it, so the value is typed against the function's return type and delivered as
    /// every return is — `[]` built and copied into the caller's buffer, a record into its
    /// return buffer, a bare `return` the type's null.  A copy of the parse that stopped at
    /// the typing handed a `-> vector` function's caller a buffer nothing had written, which
    /// read the previous call's vector (loft#2551).
    /// A bare `?? return` in a function with a value answers the return type's null — the one
    /// spelling the statement `return;` refuses there, kept for it.
    fn build_null_coalesce_return(&mut self, code: &mut Value, ctp: &mut Type, lhs_type: &Type) {
        self.value_left(None);
        let mut ret_stmt = Value::Null;
        let r_type = self.data.def(self.context).returned().clone();
        if self.control_value_follows() && r_type == Type::Void {
            // In a function with no value, `x ?? return f()` runs the void call and leaves —
            // the one place a `return` is followed by an expression there, which published
            // libraries write (`dev = open(..) ?? return assert(false, "no device")`).  The
            // statement's parse refuses any expression after `return` in such a function.
            let ret_pos = *self.lexer.peek_pos();
            let mut ret_val = Value::Null;
            let t = self.expression(&mut ret_val);
            if t != Type::Void && !self.first_pass {
                self.validate_convert("return", &t, &r_type, &ret_pos);
            }
            ret_stmt = Value::Return(Box::new(ret_val));
        } else if self.control_value_follows() {
            self.parse_return(&mut ret_stmt);
        } else {
            let ret_val = if r_type != Type::Void && !self.first_pass {
                self.null_value(&r_type)
            } else {
                Value::Null
            };
            ret_stmt = Value::Return(Box::new(ret_val));
        }
        self.null_coalesce_exit(code, ctp, lhs_type, ret_stmt);
    }

    /// `lhs ?? <exit>` — the block that leaves by `exit` (a `return`, `break` or `continue`)
    /// when `lhs` is null and otherwise evaluates to `lhs`.  The exit is a `Never`, so the
    /// block's type is `lhs`'s present type whatever the exit is (@FR-C-Never, @FR-N-Coal).
    fn null_coalesce_exit(
        &mut self,
        code: &mut Value,
        ctp: &mut Type,
        lhs_type: &Type,
        exit: Value,
    ) {
        let ret_stmt = exit;
        // `@FR-N-Coal` (loft#3253): a collection literal is present, so the exit never runs, and
        // so is a record that an inner `!` has asked about (`(ident(V { … })!)!`): asked again, its
        // store went through a second temporary, and the buffer behind the first released it too.
        if Self::is_collection_literal(code, lhs_type)
            || (matches!(
                lhs_type.base(),
                Type::Reference(..) | Type::Enum(_, true, _)
            ) && Self::is_asked_about(code))
        {
            let unused = self.create_unique("ncr", lhs_type.peel_rewritten());
            self.vars.set_skip_free(unused);
            *ctp = lhs_type.clone();
            return;
        }
        // A tuple read off a place is discharged at its RECORD, and its members are read after:
        // `v[i]!.0 += [9]` writes the element, as `v[i].0 += [9]` does (`@FR-T-Record`).  Held as
        // the tuple of its members, the write reached the temporary alone, and an append put the
        // list in twice (loft#3379).
        if let Value::Block(b) = code.unspan_mut()
            && b.name == "tuple_unbox"
            && matches!(lhs_type.base(), Type::Tuple(_))
            && let Some(Value::Set(cursor, place)) = b.operators.first().map(Value::unspan)
            && !self.vars.tp(*cursor).depend().is_empty()
        {
            let (cursor, mut record) = (*cursor, (**place).clone());
            let record_tp = self.vars.tp(cursor).clone();
            let mut held_tp = record_tp.clone();
            self.null_coalesce_exit(&mut record, &mut held_tp, &record_tp, ret_stmt);
            if let Value::Block(b) = code.unspan_mut() {
                b.operators[0] = v_set(cursor, record);
            }
            *ctp = lhs_type.clone();
            return;
        }
        // { tmp = lhs; if (tmp == null) { <exit>; }; tmp }
        //
        // loft#2298 — a plain VARIABLE is tested and answered as itself: reading it twice has
        // no effect to repeat.  Bound to a temp, a record local was COPIED (`@FR-B-Copy`: the
        // temp, typed with no dep, read as an owner), and a discharge consumed in place —
        // `show(x!)`, `(x ?? panic(…)) == y` — leaked that copy, one record per discharge.
        if let Value::Var(x) = code.unspan() {
            let x = *x;
            let not_null = self.coalesce_not_null(&Value::Var(x), lhs_type);
            let is_null = self.cl("OpNot", &[not_null]);
            *code = v_block(
                vec![v_if(is_null, ret_stmt, Value::Null), Value::Var(x)],
                lhs_type.clone(),
                "ncr",
            );
            *ctp = lhs_type.clone();
            return;
        }
        // `@FR-H-FreeAll` — a call answering a KEYED collection is handed no buffer, so its
        // store has no holder but this temp: it is bound as an inline container is
        // (`bind_inline_container`), a work-ref the frame releases, and the block's type names
        // it, so what binds, returns or indexes the value copies out of it or views it.  A
        // plain temp was the block's answer and released by nobody, and released ahead of the
        // read in a `match` around two such arms.  A record's or a vector's call has its buffer.
        // `LOFT_NO_KEYED_DISCHARGE_OWNER=1` binds a plain temp.
        let owner = crate::data::is_keyed(lhs_type)
            && matches!(code.unspan(), Value::Call(d, _)
                if !self.data.def(*d).returned_ref
                    // A callee that may answer its argument leaves the caller's store here.
                    && !self.data.def(*d).returns_borrowed_view()
                    && (self.data.loft_defined(*d) || *d == self.context))
            && !crate::env_once!(std::env::var_os("LOFT_NO_KEYED_DISCHARGE_OWNER").is_some());
        let tmp = if owner {
            let w = self
                .vars
                .work_refs_p2(&lhs_type.without_deps(), &mut self.lexer);
            self.vars.mark_inline_ref(w);
            w
        } else {
            self.create_unique("ncr", lhs_type)
        };
        let set_tmp = v_set(tmp, code.clone());
        // `@FR-N-Coal` — "is it present" has ONE home, the one the value-default `??` asks:
        // a struct-enum by its discriminant, a record by its reference, a tuple by its
        // members, a boolean by its 255 sentinel (`false ?? return` keeps `false`), a type
        // variable deferred to the monomorph.  A boolean conversion of its own here read a
        // struct-enum's record reference as a plain enum's byte: the absent side taken for
        // a present value on the interpreter, uncompilable code on native.
        let not_null = self.coalesce_not_null(&Value::Var(tmp), lhs_type);
        let is_null = self.cl("OpNot", &[not_null]);
        let if_ret = v_if(is_null, ret_stmt, Value::Null);
        // A user call's record answer is the temporary's own (its bind copies or adopts it), so
        // the block hands on an OWNED value: typed with the call's borrows, `t = schema(b, k)!`
        // read as a view of `b`, the temporary's scope ended without freeing what it held, and
        // the copy leaked once per discharge (the self-hosted elaborator's `default_image`;
        // main, both backends).  `LOFT_NO_NCR_CALL_OWNS=1` keeps the call's borrows.
        // The verdict must be the same on both passes, since pass 2 does not re-type a local
        // whose type differs only in deps.  A RECURSIVE call names the function being parsed,
        // which has no code until its first pass ends while its return borrows are already
        // inferred from the arms above the call: asked `is_loft_defined` alone, pass 1 kept
        // the borrows, the local stayed a view and the owned answer leaked once per discharge.
        let block_tp = if owner {
            lhs_type.without_deps().depending(tmp)
        } else if matches!(
            lhs_type.base(),
            Type::Reference(_, _) | Type::Enum(_, true, _)
        ) && matches!(code.unspan(), Value::Call(d, _)
                if !self.data.def(*d).name().starts_with("Op")
                    && !self.data.def(*d).returned_ref
                    && (self.data.loft_defined(*d) || *d == self.context))
            && !crate::env_once!(std::env::var_os("LOFT_NO_NCR_CALL_OWNS").is_some())
        {
            lhs_type.without_deps()
        } else {
            lhs_type.clone()
        };
        *code = v_block(
            vec![set_tmp, if_ret, Value::Var(tmp)],
            block_tp.clone(),
            "ncr",
        );
        *ctp = block_tp;
    }

    /// `lhs ?? default` — emit the `if` (or temp + `if` for non-trivial lhs)
    /// that selects the default when `lhs` is null.
    /// @PLN25 — wrap a DENSE `S` default in a `__nullable<S>::Some` so both arms of a `??`
    /// have the same shape.
    ///
    /// The coalesce over a nullable STRUCT keeps its `__nullable<S>` result on purpose — the
    /// E2 gap-2 note in [`build_null_coalesce_default`](Self::build_null_coalesce_default)
    /// records why, and every use site coerces from there.  So the `if` it builds projects the
    /// payload out of its result, and an arm that is a bare `S` record is read at the
    /// payload's OFFSET instead: `s = o.f ?? dflt` answered the default's SECOND field.
    ///
    /// A LITERAL default never needs this — it is parsed against the join's shape and
    /// `parse_object` builds the `Some` directly.  A value that already exists (a variable, a
    /// call result, a field read) cannot be re-parsed, which is the whole difference.
    ///
    /// A no-op unless the result really is the synth for the default's own struct, so a
    /// nullable default (`S? ?? S?`) and every non-struct coalesce are untouched.
    fn wrap_dense_default_as_some(&mut self, result_type: &Type, rhs_type: &Type, rhs: &mut Value) {
        if self.first_pass {
            return;
        }
        let (Type::Enum(syn, true, _), Type::Reference(struct_d, _)) =
            (result_type.base(), rhs_type.base())
        else {
            return;
        };
        if !self.data.is_nullable_synth_of(*syn, *struct_d) {
            return;
        }
        let syn = *syn;
        let some_d = self.data.variant_of(syn, "Some");
        let kt = self.data.def(syn).known_type();
        if some_d == u32::MAX || kt == u16::MAX {
            return;
        }
        let w = self.vars.work_refs(
            &Type::Enum(syn, true, crate::data::Deps::none()),
            &mut self.lexer,
        );
        if w == u16::MAX {
            return;
        }
        let src = std::mem::replace(rhs, Value::Null);
        let mut ops = vec![
            v_set(w, Value::Null),
            self.cl("OpDatabase", &[Value::Var(w), Value::Int(i32::from(kt))]),
        ];
        ops.extend(self.build_some_present(some_d, Value::Var(w), src));
        ops.push(Value::Var(w));
        *rhs = v_block(
            ops,
            Type::Enum(syn, true, crate::data::Deps::frame1(w)),
            "NullableSome",
        );
    }

    /// Build the null-check both `a ?? d` and the postfix `a?` lower to, and record
    /// WHICH of the two this was in [`Parser::last_place_discharge`].
    ///
    /// The two spellings are one mechanism and produce one shape, so nothing downstream
    /// can tell them apart by reading the IR — and on an assignment place they do not
    /// mean the same thing (`@FR-E-Asgn-Discharge`).  The postfix form is the one carrying a pending
    /// default: the caller supplies it from the type rather than from the source text.
    ///
    /// The flag is set on the way OUT, so a `?` nested inside the default (`v[i?] ?? 0`)
    /// leaves the OUTER spelling's answer standing rather than its own.
    fn build_null_coalesce_default(
        &mut self,
        var_tp: &Type,
        code: &mut Value,
        precedence: usize,
        ctp: &mut Type,
        lhs_type: &Type,
    ) {
        let is_postfix = self.pending_default_src.is_some() || self.pending_default_rhs.is_some();
        self.build_null_coalesce_default_inner(var_tp, code, precedence, ctp, lhs_type);
        self.last_place_discharge = is_postfix;
        self.last_place_halt = None;
    }

    #[allow(clippy::too_many_arguments)] // the wrapper's list, unchanged from before the split
    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn build_null_coalesce_default_inner(
        &mut self,
        var_tp: &Type,
        code: &mut Value,
        precedence: usize,
        ctp: &mut Type,
        lhs_type: &Type,
    ) {
        // loft#2577 — a subject read through a nullable slot off a call's answer is a VIEW of
        // the local the slot read binds that answer to (`emit_nullable_slot_read`), and its
        // block says so; the declared type, which names no owner, read it as a fresh record.
        // Every type this `??` derives — its temp's, its join's — starts from the view.
        let viewed;
        let lhs_type = match code.unspan() {
            Value::Block(bl)
                if bl.name == "nullable_slot_read" && !bl.result.depend().is_empty() =>
            {
                viewed = lhs_type.with_deps_of(&bl.result);
                &viewed
            }
            _ => lhs_type,
        };
        // `@FR-N-Coal` — `e ?? d` discharges a `τ?`, and a TEST is never null: a comparison,
        // `&&` or `||` answers `true` or `false`.  So a `??` whose left side is one has nothing
        // to discharge and its default never runs — and it is nearly always the precedence
        // trap, `??` binding looser than all three: `y > 0.0 && x / l ?? 0.0 > 9.0` reads
        // `(y > 0.0 && x / l) ?? (0.0 > 9.0)`, a test that is true for `x / l` = 1.5 (loft#2754).
        // A warning, not a refusal (Goal F: the program has one meaning — a dead default — and
        // shipped code compiles on); it gates under `LOFT_DENY_WARNINGS`, since ignoring it can
        // leave a wrong answer.  A default of another type is still the mismatch error below.
        // A PARENTHESISED test (`(a && b) ?? d`) is written on purpose and stays a dead default.
        let test_coalesced = std::mem::take(&mut self.coalesce_lhs_is_test)
            && self.pending_default_src.is_none()
            && self.pending_default_rhs.is_none()
            && matches!(lhs_type.base(), Type::Boolean);
        if test_coalesced && !self.first_pass {
            diagnostic!(
                self.lexer,
                Level::Warning,
                code = "coalesce-of-a-test",
                "the left side of this `??` is a whole test — a comparison, `&&` or `||` — which \
                 is never null, so its default never runs; `??` binds looser than all three, so \
                 parenthesise the coalesce where its default belongs: `a && (b ?? d) > c`",
            );
            // No `edit`: which operand the default belongs to is the author's to say.
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: "parenthesise the coalesce around the operand it gives a default to"
                    .to_string(),
                condition: Some(
                    "the default is meant for the last operand of the test — if the whole test \
                     was meant, the `?? <default>` can never run and is deleted instead"
                        .to_string(),
                ),
                edit: None,
                concept: "null coalescing",
                concept_ref: "@F2",
            });
        }
        let mut rhs = Value::Null;
        let rhs_pos = *self.lexer.peek_pos();
        // Thread the LHS BASE type as the default's hint when the context gives
        // none (`var_tp` unknown/null — e.g. a RETURN-TAIL `v[i] ?? []`, where
        // parse_return's `[`-led vector hint cannot fire).  Without it an EMPTY
        // vector default types Unknown and collapses to `null` (the P365 family),
        // which downstream classifies the ncc `if` as a null-arm shape — the
        // return delivery then skips materialisation and native emits `()`.
        // A POSTFIX `x?` supplies its own default, and `@FR-N-Default` says exactly
        // which one: `construct_default(τ)` for the SUBJECT's τ.  `var_tp` is the type the
        // enclosing context wants from the whole postfix CHAIN — `integer` in `e = v?[0]`,
        // because `?` binds tighter than `[]` and the chain continues after it
        // (@FR-G-Post-Default).  That is a different expression, so it is never the hint for
        // this default.  Preferring it parsed the collection default `[]` against `integer`
        // and then reported the disagreement it had just created: *"`??` default of type
        // `integer` is not assignable to `vector<integer>`"* — naming a `??` the program does
        // not contain.  The parenthesised `(v?)[0]` escaped only because a sub-expression
        // parse enters with no expected type, which falls through to the same `lhs_type.base()`
        // this now takes directly.
        let default_at = *self.lexer.peek_pos();
        let postfix_default = self.pending_default_src.is_some();
        let rhs_hint = if postfix_default || matches!(var_tp, Type::Unknown(_) | Type::Null) {
            lhs_type.base()
        } else if let (Type::Enum(syn, true, _), Type::Reference(struct_d, _)) =
            (lhs_type.base(), var_tp.base())
            && self.data.is_nullable_synth_of(*syn, *struct_d)
        {
            // @PLN25 — the target is the DENSE `S` while the subject is the synthetic
            // `__nullable<S>`: one notion, two spellings, and the hint has to answer for the
            // JOIN, not for the destination.  The two arms of the `if` this builds must have
            // the SAME shape, and reaching the dense target is a separate step the assignment
            // site already does (`read_through_tag`, then the `(N-Store)` store).
            //
            // Hinted with the dense `S`, `?? S { … }` built a bare `S` record beside a
            // `__nullable<S>` one, and the payload projection over the join then read the
            // literal at the payload's OFFSET: `s = o.f ?? P { x: 6, y: 5 }` answered `s.x ==
            // 5` and `s.y` past the end of the record, silently, on both backends.  The same
            // expression used directly — with no target to hint from — was always right.
            lhs_type.base()
        } else {
            var_tp
        };
        // @PLN116 `x?` — the postfix default-fallback supplies its right operand here
        // instead of the source (there is no `?? <expr>` in the text).  Two forms, both
        // emitting the exact same null-check `if`/block a hand-written `x ?? <default>`
        // would: a SOURCE (an empty collection `[]`, parsed HERE so its ownership
        // view-model matches the in-context `?? []`), or a PRE-BUILT value (scalars,
        // text, enum, record).
        // loft#2567, `@FR-N-Default` — the default is an expression of its OWN, not a step of
        // the subject's chain, so it parses under the parent a fresh expression has (`Null`).
        // `parent_tp` is the chain's: after `r.nums()` it is the RECEIVER's type, and a `[…]`
        // literal parsed under it took the receiver's deps (`Deps::frame(parent.depend())`),
        // so it minted no store of its own — one function-wide `_vec_N` stood in for every
        // evaluation.  A loop pass then appended to the previous pass's default
        // (`for i in 0..3 { v = o.v?; v += [i] }` answered `[0][0,1][0,1,2]`), and an owned
        // subject's `skip_free` below left it a null sentinel no append reached
        // (`v = r.nums()?; v += [3]` answered `null`), both backends.
        let mut rhs_parent = Type::Null;
        let rhs_type = if let Some(src) = self.pending_default_src.take() {
            let saved = std::mem::take(&mut self.lexer);
            self.lexer.parse_string(&format!("{src}\n"), "<x?-default>");
            let t = self.parse_operators(rhs_hint, &mut rhs, &mut rhs_parent, precedence + 1);
            self.lexer = saved;
            t
        } else if let Some((pending, pending_tp)) = self.pending_default_rhs.take() {
            rhs = pending;
            pending_tp
        } else {
            // `@FR-G-Assoc` — `??` is RIGHT-associative, so its RHS parses at its
            // OWN level and a following `?? d` is consumed there.  `??` is associative as a
            // VALUE (either grouping answers the first present operand, in the same order,
            // short-circuiting the same way), so this changes no program's meaning; what it
            // changes is the SHAPE.  Left-associated, `x ?? y ?? d` is `(x ?? y) ?? d`, whose
            // subject is not a variable, so it is hoisted into a `__ncc_N` temp — and that
            // temp VIEWS the operand it chose, which the destination then binds.  Right-
            // associated, every operand is an ARM of a plain `if`, and an arm's bind is the
            // one `(B-Copy)` describes: the two-operand spelling has always been right for
            // exactly this reason, and this gives the longer chains the same lowering.
            let rhs_precedence = if crate::keys::coalesce_left_assoc() {
                precedence + 1
            } else {
                precedence
            };
            self.parse_operators(rhs_hint, &mut rhs, &mut rhs_parent, rhs_precedence)
        };
        // A default that never returns — `?? exit(1)`, `?? panic("…")` — is the absent case
        // stopping the program, the way `?? return` leaves the function and `?? break` the
        // loop (`(C-Never)`, @FR-N-Coal's `d ⇐ τ`): the value is the subject's, and there is
        // no default type to match (@PLN179 finding 019).  The halting builtins by name, as
        // `sandbox::ABORT_OPS` lists them; `assert` returns and is not one.
        if crate::parser::control::is_halt_call(&self.data, &rhs) {
            let halt = std::mem::replace(&mut rhs, Value::Null);
            self.null_coalesce_exit(code, ctp, lhs_type, halt);
            return;
        }
        // `@FR-L-Null-Which` (loft#3232) — a default that is a tagged slot (`v[0] ?? v[1]` over a
        // `vector<S?>`, an `S?` field) is read through its tag, as the subject is above: read as
        // the record alone, an absent one was a present record of zeroes.
        let mut rhs_type = rhs_type;
        if !crate::env_once!(std::env::var_os("LOFT_NO_COALESCE_DEFAULT_TAG").is_some()) {
            self.read_through_tag(&mut rhs, &mut rhs_type);
        }
        // loft#1003 — the default's END, for the `redundant-coalesce` deletion span.
        // Taken HERE and not at the caller's tail: by then the cursor has moved past the
        // statement terminator, and a span that swallows the `;` is a rewrite that
        // introduces a syntax error — which the fix verifier duly REJECTED.
        // `peek_pos()`, not `at()`: positions here are the cursor AFTER a token and the
        // lexer peeks one ahead, so `at()` is already past the statement terminator.  The
        // START of the following token is the default's exclusive end.
        self.ncc_default_end = Some({
            let p = self.lexer.peek_pos();
            (p.line, p.pos)
        });
        self.known_var_or_type(&rhs, &rhs_pos);

        // @PLN102 gate-2 `?? null` soundness — `a ?? b` yields `a` when non-null else `b`, so it
        // can STILL be null exactly when the FALLBACK `b` is nullable (a bare `null` literal, or a
        // `τ?`-typed expression). In that case the result type must stay `τ?`, not peel to the
        // non-null base — else `y: integer = x ?? null` accepts a null into a non-null slot. The
        // code below builds with the non-null base (the null sentinel is representable in the
        // base's storage: `i64::MIN`, a null DbRef, …); only the REPORTED `*ctp` is re-wrapped, so
        // the N-Store check at the consuming slot rejects. Gated `LOFT_NO_QQ_NULL` (default on).
        // `@FR-N-Coal` is UNCONDITIONAL — `e ?? d ⇒ τ`, non-null — and the one shape that
        // re-marks the result nullable is a fallback that can itself be null (@PLN102 gate-2,
        // `?? null`).  That question is decided by the fallback's TYPE, not by its IR shape: a
        // call to a function declared BELOW this line parses to `Value::Null` on pass 1, because
        // its callee is not resolved yet, and reading the shape alone counted that as a null
        // fallback.  `change_var_type` keeps the FIRST answer, so `sub = st ?? no_type()` was
        // `TypeInfo?` for the rest of the function whenever `no_type` was written further down
        // — invisible until something read the result's nullability, and then a `for` over
        // `sub.fields` was refused in a program that had already discharged.
        //
        // A genuine `?? null` types `Null`; the unresolved call types `Unknown`.  Asking for
        // `Type::Null` keeps gate-2 exactly and makes the answer pass-independent.
        let fallback_nullable = crate::keys::qq_null_typing_enabled()
            && ((matches!(rhs.unspan(), Value::Null) && matches!(rhs_type, Type::Null))
                || matches!(rhs_type, Type::Optional(_)));

        // The default may be a vector literal (`?? []`, `?? [99]`) that builds into its OWN
        // work-ref `_vec_N`, the last operator of the emitted `"Vector"` block.
        //
        // A BACKED one views the `__vdb_N` record it reads out of (`_vec_N = OpGetField(__vdb_N,
        // 0)`), and stays that view, as in a branch arm and in `?? { [99] }`: the record is the
        // store's one owner (`@FR-O-Owner`), runs its elements' hooks and frees it.  Made an owner
        // here, `_vec_N` freed the store and nobody ran the hooks (loft#3133).
        //
        // One that owns its store has its only `Set` in the else-branch block the slot scan does
        // not walk (the #319 gap), so its slot is registered and its dep cleared: the
        // function-entry preamble then makes it the owned vector it is.  Asked on the second pass
        // alone: the first writes no backing, and the flags set here outlive it.
        if !self.first_pass
            && let Value::Block(bl) = rhs.unspan()
            && bl.name == "Vector"
            && let Some(Value::Var(w)) = bl.operators.last().map(Value::unspan)
            && !bl.operators.iter().any(|op| {
                matches!(op.unspan(), Value::Set(sv, val)
                    if sv == w && self.inline_slot_word(val).is_some())
            })
        {
            let w = *w;
            self.vars.register_work_ref(w);
            if let Type::Vector(elm, dep) = self.vars.tp(w).clone()
                && !dep.is_empty()
            {
                // `set_type` overwrites the dep, where `change_var_type` only ever adds one.
                self.vars
                    .set_type(w, Type::Vector(elm, crate::data::Deps::none()));
            }
            if matches!(lhs_type, Type::Vector(_, dep) if dep.is_empty()) {
                self.vars.set_skip_free(w);
            }
        }

        if matches!(lhs_type, Type::Null) {
            // LHS is an untyped null literal: always use the RHS.
            *code = rhs;
            *ctp = rhs_type;
            return;
        }

        // @P316 — pick the coalesce result type.  When the value and default are
        // integers of DIFFERENT specs (e.g. a narrow `u8` element + an
        // `integer`/`i64` default), native can't unify the `if` branches
        // (`convert` leniently accepts any Integer→Integer without actually
        // re-typing, so the branches keep their own native widths).  Widen BOTH
        // branches to `i64` so they share a native
        // type; the result is `i64` (matching the surrounding integer arithmetic).
        // Matching-width integers and non-integer types keep the original
        // behaviour (bring the default to the value's type; result = value's type).
        let widen_ints = matches!(lhs_type, Type::Integer(_))
            && matches!(rhs_type, Type::Integer(_))
            && *lhs_type != rhs_type
            // A CONSTANT integer default that provably fits the value's narrow type
            // coerces to that type instead of widening: a literal emits at the
            // target width, so the `if` branches still share a native type and the
            // type mismatch a wider-width *variable* default would cause cannot
            // arise.  Keeping the result narrow lets `vec_of_u8[i] ?? 0` stay `u8`
            // — no `as u8` cast and no spurious narrowing error at a later
            // `out += [x]`.  A non-const or non-fitting default still widens.
            && !self.int_shape_fits(&rhs, lhs_type);
        // NB (@PLN25 E2 gap 2): do NOT coalesce a `__nullable<S> ?? dense_S` to dense
        // here.  It is tempting (it would make `chosen = v[i] ?? mk()` infer dense
        // `S` and dodge the return-boundary unwrap), but it BREAKS the common
        // `out += [chosen]` shape — a dense `chosen` then needs a dense→Some WRAP on
        // every append, which fails in loop/if contexts.  Keep the conservative
        // `__nullable<S>` result and let each USE site coerce (dense-assign routing,
        // the ref_return return-boundary unwrap) — that keeps appends nullable→nullable.
        // A checked narrowing cast discharged here (`e as N ?? d` / `e as N? ?? d`):
        // the `??` removes the null, so the surviving value is provably in N's range.
        // Type the RESULT as the narrow `N` — the cast BLOCK stayed `integer` to hold
        // its null sentinel, but past the discharge a `u8` field / return / local can
        // accept it with no second cast — provided the default also fits `N`.
        let checked_narrow = self
            .dn4_checked_narrow
            .take()
            .filter(|nt| self.int_shape_fits(&rhs, nt));
        let result_type = if let Some(Type::Integer(nspec)) = &checked_narrow {
            // The discharged value is provably in N's range, but both `??` branches are
            // full 8-byte integers (the cast block keeps its i64 null sentinel). So type
            // the result as a FULL-WIDTH integer (`forced_size: None`) carrying N's RANGE:
            // the range makes a later `u8` field / return / local accept it without a cast
            // (is_narrowing_int = false, exactly like an `integer limit(0,255)` value),
            // while the full width keeps the branches the same native type.
            Type::Integer(IntegerSpec {
                forced_size: None,
                ..*nspec
            })
        } else if widen_ints {
            // @PLN217 — under the 32-bit regime two integers that are both 32-bit by
            // declaration (an `i32` element and an `i32` field: two spellings, one width)
            // share the native `int32_t`, so the branches meet at `i32`, not `i64` — which
            // would carry 64-bit work into a 32-bit body and refuse its narrowing.
            let both32 = self.data.width32()
                && matches!((lhs_type.base(), rhs_type.base()),
                    (Type::Integer(a), Type::Integer(b)) if a.is_width32() && b.is_width32());
            // The value's own `i32` (its forced 4-byte width), not the `signed32` template,
            // which a declared `i32` destination would still read as a narrowing.
            if both32 {
                lhs_type.clone()
            } else {
                crate::data::I64.clone()
            }
        } else if self.unboxes_stored_tuple(lhs_type, &rhs_type) {
            // A tuple is one loft type written two ways, and the coalesce is a place the two
            // MEET: the value arrives boxed (`Reference(__tuple<…>)` — what a generic `-> T?`
            // at a tuple returns, and what a vector element read delivers) while the default
            // is written on the page as a literal `(7, 7)`, which is the stack spelling.
            // Typing the result as the value's boxed spelling asks the default to convert into
            // a DbRef, which is not a conversion the language has — so `first(v) ?? (7, 7)`
            // was refused for a pair of types that are the same tuple (loft#1451).
            //
            // Take the STACK spelling: the default already has it, and the value unboxes
            // through the path `unboxes_stored_tuple` names.  That is also the type the
            // non-generic `v[i] ?? (7, 7)` produces for the same element type, so the two
            // spellings of the read answer alike.
            rhs_type.clone()
        } else if let Some(members) = self.boxed_tuple_members_modulo_null(lhs_type, &rhs_type) {
            // The same MEET as the arm above, for the spelling that arm cannot take: a boxed
            // tuple whose MEMBERS are nullable.  `__tuple<integer?,text?>` is what a declared
            // `-> (integer?, text?)` return carries, and against the stack default `(0, "d")`
            // the unbox gate's element-wise equality declines — so `??` was refused for a pair
            // of types that are the same tuple, one `?` per member apart (`D-tup-10`).
            //
            // At THIS position the member nullability is not a mismatch: it is exactly what
            // `@FR-N-Coal` discharges.  The result therefore takes the record's own members as
            // a STACK tuple — `(integer?, text?)` — which is the type the stack home already
            // produces for the same notion (`w: (integer?, integer?) = v[i]; w ?? d` answers
            // `(integer?, integer?)`), so the two homes AGREE rather than one inventing an
            // answer of its own.  That agreement is the whole content of `@FR-T-Absent`.
            //
            // Taking `rhs_type` here instead — the non-null stack spelling — would be unsound,
            // and loudly so: the subject's own conversion below would then have to unbox
            // NULLABLE members into NON-NULL elements, which is the store direction
            // `@FR-N-Store` exists to refuse.  Keeping the members makes that conversion the
            // unbox the arm above already names, whose equality now holds on both sides.
            Type::Tuple(members)
        } else if let Some(joined) = self
            .variant_parent_enum(lhs_type.base())
            .filter(|e| self.joins_to_enum(e, lhs_type.base(), &rhs_type.unrewritten()))
        {
            // @FR-C-Var — a default that is ANOTHER variant of the value's enum, or the enum
            // itself, joins the two to the enum, as `if`/`else` joins them: `mc(i) ??
            // Shape::Square {…}` is a `Shape`.  Typed as the value's own variant, the default
            // was asked to convert between two siblings, which nothing licenses, and a
            // correct discharge was refused.
            // `unrewritten`: a struct-literal default carries the built-in-place marker on
            // pass 1, and both passes must pick the same type.
            joined
        } else {
            lhs_type.clone()
        };
        // Bring the default to the result type (widen narrow→i64, or the original
        // default→value-type convert); report a genuine mismatch (e.g. `text ?? 0`).
        // The default meets the coalesce's RESULT type — `(N-Coal)`'s `d ⇐ τ` is the
        // coalesce's own typing (`?? null` keeps the value nullable, a nullable default
        // widens it), not a store into a slot: @FR-N-Store admits it here and is asked
        // wherever the coalesced value lands.
        // A value typed `never` is the poison of an error already reported — an
        // unknown function, an undefined type — so there is no value type for the default to
        // miss, and a report here is that one error said again for every `??` downstream of
        // it (a library's one unresolved name gave sixteen).
        if !self.convert_joined(
            &mut rhs,
            &rhs_type,
            &result_type,
            "the default of `??`",
            Some(&default_at),
        ) && !self.first_pass
            && !matches!(result_type.unrewritten(), Type::Never)
        {
            // @PLN102 arc-E — `convert` FAILED: the default `d` is not assignable to the
            // coalesce type, i.e. `τ? ?? d` with `d` not usable where a `τ` is expected.
            // Left unreported (the old dead `can_convert` call), this built a MISMATCHED
            // coalesce that the interpreter reinterprets one representation as the other:
            // SIGSEGV (`ref? ?? int` — int used as a DbRef pointer) or silent corruption
            // (`int? ?? float` — float bits read as int; `int? ?? text` — pointer as int);
            // `--native` rejected it, a backend divergence. Rejecting it
            // here in the parser closes ALL of that on BOTH backends. Falsified over the
            // whole corpus/scripts/libs: zero valid `??` fires this (widen-int, `float?`←int
            // widening, `?? null`, `?? []`, checked-narrow all `convert` cleanly above).
            let (given, wanted) = (
                rhs_type.source_name(&self.data),
                result_type.source_name(&self.data),
            );
            // A `boolean` default for a value that is not one is, nearly always, precedence:
            // `x ?? -1 == 3` reads `-1 == 3` as the default, because `??` binds looser than a
            // comparison, `&&` and `||`.  The mismatch alone names the symptom, not that.
            let precedence = matches!(rhs_type.base(), Type::Boolean)
                && !matches!(result_type.base(), Type::Boolean)
                && self.is_comparison_or_logic(&rhs);
            let why = if precedence {
                " — `??` binds looser than a comparison, `&&` and `||`, so the default here is \
                 the whole test after it; parenthesise the coalesce: `(x ?? d) == y`"
            } else {
                " — a default must be usable where the value's type is expected"
            };
            diagnostic!(
                self.lexer,
                Level::Error,
                code = "coalesce-default-type-mismatch",
                "`??` default of type `{given}` is not assignable to `{wanted}`{why}",
            );
            // @PLN131 — ONE fix, and no `edit`.  The obvious rewrite (`… as {wanted}`) is
            // not sound to spell: `"x" as integer` is a text parse that can fail, so
            // synthesising it here would answer one error with another.  Which SIDE is
            // wrong is the author's to say, and that is what the condition asks.
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: format!("give the default a value of type `{wanted}`"),
                condition: Some(format!(
                    "the `??` is meant to produce `{wanted}` — if it should produce \
                     `{given}`, the VALUE's type is what to change instead"
                )),
                edit: None,
                concept: "null coalescing",
                concept_ref: "@F2",
            });
            if precedence {
                // Read as it was meant, a test: its reader has nothing more to report.
                *code = Value::Boolean(false);
                *ctp = Type::Boolean;
                return;
            }
        }
        // `convert(value → result_type)` widens the value branch when widen_ints,
        // and is a no-op otherwise (result_type == lhs_type).
        let null_check_builder =
            |this: &mut Self, src: &Value| -> Value { this.coalesce_not_null(src, lhs_type) };
        // loft#1013 — a CALL default needs an owner when the RESULT is a BORROW.
        //
        // `x = v[i] ?? mk()` types the result from the SUBJECT, which names the vector
        // (`ref(S)["v"]`), so the consumer reads `x` as a borrow and frees nothing while
        // the MISS path hands back a store `mk()` freshly allocated.  A struct LITERAL
        // default was always clean for the opposite reason — `parse_object` allocates it
        // into a work-ref this frame already frees — and the compiler's refusal of a
        // constant it cannot pre-build PRESCRIBES the call spelling, so the leaking form is
        // the one it tells you to write.  [`Self::materialise_owned_call`] has the model; the
        // same join shape written as an `if` or a `match` is loft#1019.
        // loft#1506 — the RECORD view-model below makes the join's result a borrow too,
        // so the default arm needs its own owner for the same reason.  Decided here
        // rather than at the branch that applies it: `rhs` is folded into the `if` before
        // that point, and a default left owner-less on the absent path leaks its store.
        let record_view = self.owned_record_subject(lhs_type, code)
            && Self::frame_view_of(&result_type, 0).is_some();
        // A struct-`Enum` result is the same heap record (`own_joined_call_arms` says why), and
        // a KEYED collection's call answers a fresh store with no caller buffer, as a record's
        // does: `for p in h.ws[9].items ?? mk()` over a `sorted` left it with no owner.
        if !self.first_pass
            && (record_view
                || (Self::joined_heap_value(&result_type) && !result_type.depend().is_empty()))
            && let Some(owned) = self.materialise_owned_call(&rhs, &result_type)
        {
            rhs = owned;
        } else if crate::data::is_keyed(&result_type) {
            self.hand_over_discharged(&mut rhs, !result_type.depend().is_empty());
        }
        if let Value::Var(_) = code {
            // Simple variable: reading twice is side-effect-free.
            let mut lhs = code.clone();
            let null_check = null_check_builder(self, code);
            self.convert(&mut lhs, lhs_type, &result_type);
            self.record_coalesce_default(&rhs, &rhs_type);
            *code = v_if(null_check, lhs, rhs);
        } else {
            // Non-trivial expression: materialise into a temp to avoid double
            // evaluation (L6 fix).
            //
            // value-block-borrow-cleanup cluster I: name `__ncc_N`
            // (double-underscore, matching loft's hoisted-temp convention)
            // and mark `skip_free` for text.  The skip_free flag suppresses
            // `OpFreeText(_ncc_N)` at block-scope exit (interpret side, see
            // `src/scopes.rs::get_free_vars`), so the present-path Str's
            // backing String outlives the block.
            let tmp = self.create_unique("_ncc", lhs_type.peel_rewritten());
            // `@FR-N-Coal` (loft#3248): a record, a keyed collection or a vector that is present by
            // its form is the value, and its default is never run.  Held in the temporary beside
            // its own buffer, a record had two owners, and the bind released it twice; a vector
            // literal built straight into the name it is bound to left the temporary no value
            // (loft#3253).
            if ((matches!(
                lhs_type.peel_rewritten().base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            ) || crate::data::is_keyed(lhs_type.peel_rewritten()))
                && Self::is_never_absent(code))
                || Self::is_collection_literal(code, lhs_type)
            {
                self.vars.set_skip_free(tmp);
                self.convert(code, lhs_type, &result_type);
                *ctp = result_type;
                return;
            }
            // value-block-borrow-cleanup cluster IV: extend
            // skip_free from Text to ALL heap-DbRef LHS types.  Same
            // mechanism: the scope-exit free op (`OpFreeText` for text,
            // `OpFreeRef` for heap-DbRef per `src/scopes.rs::get_free_vars`
            // heap-Free branch at line ~1274 which ALREADY honors
            // `is_skip_free`) is suppressed for `__ncc_N` temps so the
            // present-path value's backing storage outlives the block.
            // Closes Set E interpret (probes 21, 22, 23, 36, 41, 50).
            // @PLN102 `??` heap-ownership: distinguish an OWNED Vector subject (a
            // call result / comprehension — the value the `??` block must free) from
            // a BORROWED one (`vv[i]`, `s.field` — deps name the source; freeing it
            // is a use-after-free).  Only the OWNED case migrates to the view-model
            // below; a BORROWED Vector keeps the original skip_free hand-off (its
            // store is owned elsewhere and must NOT be freed here).
            //
            // loft's core convention is `dep.is_empty()` == owned, and that is a
            // PROXY: what "owned" means here is that no one else's store is reached
            // through this value.  A dep naming THIS FRAME's own hidden return buffer
            // satisfies that — the buffer is the caller's, minted for this very call
            // — so emptiness is too strong a test.  Once `mkv()`'s nullable result
            // correctly names the
            // `__ref_N` it is delivered into, `dep.is_empty()` flipped false, the
            // subject was misread as borrowed, and the `??` handed its store off to
            // nobody — `return mkv() ?? [1]` answered length 0 on `--native`
            // (`562-ncc-owned-subject-consumers.loft`, native-only, both switches on).
            //
            // Ask the question the proxy stood for: every dep is one of our own
            // caller-minted buffers.  Same predicate `is_struct_returning_call` uses,
            // and the same hidden-vs-visible rule as
            // `Definition::returns_borrowed_view` — a hidden attr is not a borrow.
            // A PROJECTION subject (`pick(5).d ?? [9]`, `t.0`) is not owned whatever its deps
            // name: the vector lies in the record it is read from, whose own owner (the call's
            // lift) releases it, so the temp freeing it too freed that store twice (@PLN236
            // P2-D4).  `LOFT_NO_NCC_PROJECTION_VIEW=1` reads the deps alone.
            let owned_vector = matches!(lhs_type, Type::Vector(_, dep)
                if dep.iter().all(|&d| self.vars.is_caller_hidden_buf(d)))
                && (!self.subject_is_a_projection(code)
                    || crate::env_once!(std::env::var_os("LOFT_NO_NCC_PROJECTION_VIEW").is_some()));
            // A RECORD subject that is a CALL is what a plain bind would leave the local
            // OWNING — a fresh mint is adopted, a borrowed or `Join` return is deep-copied by
            // codegen (`Definition::return_adopts_fresh_store` is the split), and a fn-ref
            // call's is the store minted for that call or `OpBindOrCopy`'s answer — so the
            // temp that binds it owns a store on every arm too (`@FR-O-Complete`: the fact
            // per binding, per path).  Marked never-free, the arm that minted was owned by
            // nobody: `r = g(none) ?? d` held one record per call to frame exit, and
            // `r = mk(i) ?? d` was clean only while `r` freed on the mint arm a store it
            // merely borrowed on the other.  A projection subject (`o.inner ?? d`) stays the
            // view it is (`@FR-B-View`), and a bare variable is never hoisted at all.
            let owned_record = self.owned_record_subject(lhs_type, code);
            // Every KEYED kind takes the hand-off, asked through the one kind list (`is_keyed`):
            // its consumer (`OpReplaceKeyed`'s source free) releases the store, and a temp freed
            // at the block's exit is freed before that consumer reads it (`@FR-H-FreeAll`).
            if matches!(lhs_type, Type::Text(_))
                || crate::parser::vectors::is_keyed(lhs_type)
                || (matches!(lhs_type, Type::Reference(_, _) | Type::Enum(_, true, _))
                    && !owned_record)
                || (matches!(lhs_type, Type::Vector(_, _)) && !owned_vector)
            {
                self.vars.set_skip_free(tmp);
            } else {
                // The hoist is the same variable on both passes, and pass 1 may not have
                // resolved the subject yet — a closure call reads as `Null` there — so the
                // never-free mark it left would outlive the call that is owned.  The pass that
                // sees the subject decides: one record per `??` was held to frame exit.
                self.vars.clear_skip_free(tmp);
            }
            // An OWNED Vector subject OWNS the value `code` produced (typically
            // `mkv()`'s returned store) and MUST be freed at scope exit —
            // `skip_free` would suppress that and every transient consumer
            // (return/append/method/discard) would leak the present-path store.
            // Mark `inline_ref` instead: the de-conflated "borrow the slot, don't
            // ALLOCATE in the preamble" bit (`gen_set_first_vector_null` emits a
            // null sentinel, NOT an empty-vector `OpDatabase` that `code` would
            // immediately orphan), while `get_free_vars` still emits
            // `OpFreeRef(__ncc_N)` (inline_ref is not skip_free).  Exactly the
            // `__lift_N` owns-an-inline-call pattern (`scopes.rs::new_lift_var`).
            // Consumers borrow via the block's view dep (added below), so the
            // adopting assign does not double-free.
            if owned_vector {
                self.vars.mark_inline_ref(tmp);
            }
            // An owned record's temp is nulled at the function's head (the work-ref preamble).
            // One that VIEWS a store of another is a local of the `??` block: nulled at the head
            // it kept the record it views to the function's end, out of the loop that builds it,
            // and each pass wrote over the last with no hook run (`@FR-H-Drop`, loft#3141).
            // Pass 1 may have read the subject as owned, so the mark is taken back too.
            if owned_record {
                self.vars.register_work_ref(tmp);
            } else if self.vars.is_skip_free(tmp) {
                self.vars.unregister_work_ref(tmp);
            }
            let set_tmp = v_set(tmp, code.clone());
            let null_check = null_check_builder(self, &Value::Var(tmp));
            let mut true_branch = Value::Var(tmp);
            self.convert(&mut true_branch, lhs_type, &result_type);
            self.wrap_dense_default_as_some(&result_type, &rhs_type, &mut rhs);
            self.record_coalesce_default(&rhs, &rhs_type);
            // `@FR-O-Complete` — the join below views the subject's temp, so a default that
            // answers a list of its own (a generic's call, which takes no buffer) has a home too.
            let mut default_stores = rhs_type.depend();
            if owned_vector && let Some(owned) = self.materialise_owned_call(&rhs, &result_type) {
                default_stores.extend(Self::home_of(&owned));
                rhs = owned;
            }
            // Read before the default is folded into the join (`default_is_owned`).
            let owned_default = owned_record && self.default_is_owned(&rhs);
            let if_expr = v_if(null_check, true_branch, rhs);
            // @PLN102 `??` Vector view-model (OWNED subject only): the subject
            // `__ncc_N` is a function-scope OWNER freed by `get_free_vars` (see
            // `inline_ref` above), exactly like the `if`/`match` view-model's
            // `__vdb_N`.  So the block RESULT is a dep-backed VIEW naming
            // `__ncc_N` (`vector<T>["__ncc_N"]`), NOT the bare owner: a consuming
            // assign `x = e ?? d` then makes `x` a BORROW (no second `OpFreeRef`
            // → no double-free), while every transient consumer borrows and never
            // frees.  The default arm keeps its own `__vdb_N` owner (freed
            // independently); the result names the present arm's owner, mirroring
            // `if`'s `["__vdb_1"]`.  A BORROWED Vector subject and every non-Vector
            // heap subject keep the skip_free hand-off, so their result stays the
            // bare owner.
            if owned_vector && let Type::Vector(elm, _) = &result_type {
                // loft#1721 — the result is whichever arm ran, so a closure that captures it
                // may hold the DEFAULT arm's store, not `__ncc_N`'s: recorded as the temp's join
                // owners, which the capture analysis reads (`scopes::capture_join_candidates`).
                // Not in the view's deps: naming the default's store there made store
                // confinement free it at its own block's exit while a plain bind still held it.
                let view = Type::Vector(elm.clone(), crate::data::Deps::frame(vec![tmp]));
                if !self.first_pass {
                    self.vars.add_join_owners(tmp, &default_stores);
                }
                *code = v_block(vec![set_tmp, if_expr], view.clone(), "ncc");
                *ctp = Self::wrap_if_fallback_nullable(view, fallback_nullable);
                return;
            }
            // loft#1506 / `formal/heap-history.md` D-heap-3 — the same view-model for an OWNED
            // RECORD subject, and for the same reason.  The join's value is `if __ncc_N
            // { __ncc_N } else { <default> }`: both arms are vars THIS FRAME owns and
            // frees, so a result typed as a bare owner hands a second owner to whoever
            // consumes it — a lift, or the binding of `r = mk() ?? d`.  Two owners of one
            // store release its resources twice and the later one reads a freed record
            // (`LOFT_POISON` shows the pattern arriving in the author's `OpDrop`).
            // Naming the present arm's owner makes the consumer a BORROW, which is what
            // the value is.
            if owned_record && let Some(view) = Self::frame_view_of(&result_type, tmp) {
                self.vars.set_owned_join(tmp, owned_default);
                *code = v_block(vec![set_tmp, if_expr], view.clone(), "ncc");
                *ctp = Self::wrap_if_fallback_nullable(view, fallback_nullable);
                return;
            }
            *code = v_block(vec![set_tmp, if_expr], result_type.clone(), "ncc");
        }
        *ctp = Self::wrap_if_fallback_nullable(result_type, fallback_nullable);
    }

    /// `@FR-H-Move` (loft#3252) — `f(2)!` as an arm of a `??` that borrows nothing is `f(2)`'s
    /// answer, checked: a keyed collection of its own, which the `??` hands to whatever takes
    /// its value.  The owner the `!` holds it in (`build_null_coalesce_return`) then releases
    /// nothing; owned by both, the collection was released twice.
    /// In a `??` that is a `view` of something, an owner stays one; a `!` of a call that answers
    /// its argument is no owner in either.
    /// `LOFT_NO_KEYED_DISCHARGE_MOVE=1` leaves it owned by both.
    fn hand_over_discharged(&mut self, arm: &mut Value, view: bool) {
        if crate::env_once!(std::env::var_os("LOFT_NO_KEYED_DISCHARGE_MOVE").is_some()) {
            return;
        }
        match arm.unspan_mut() {
            Value::If(_, t, e) => {
                self.hand_over_discharged(t, view);
                self.hand_over_discharged(e, view);
            }
            Value::Block(bl) => {
                let held = match bl.operators.first().map(Value::unspan) {
                    Some(Value::Set(w, _)) => Some(*w),
                    _ => None,
                };
                let Some(last) = bl.operators.last_mut() else {
                    return;
                };
                if !view
                    && bl.name == Self::JOIN_ARM_OWNER
                    && let Value::Var(w) = last.unspan()
                    && held == Some(*w)
                {
                    // The buffer `g(3)` got because the `!` beside it had an owner
                    // (`if c { f(2)! } else { g(3) }`): none has one now.
                    self.vars.set_skip_free(*w);
                    let Some(Value::Set(_, val)) = bl.operators.first_mut().map(Value::unspan_mut)
                    else {
                        return;
                    };
                    let val = std::mem::replace(val.as_mut(), Value::Null);
                    *arm = val;
                    return;
                }
                if bl.name != "ncr" {
                    self.hand_over_discharged(last, view);
                } else if let Value::Var(w) = last.unspan()
                    && held == Some(*w)
                    && !(view && bl.result.depend().iter().all(|d| d == w))
                {
                    // A local of the block, never the frame's owner: whoever takes the value
                    // releases it, and its null start mints no collection.
                    let from = *w;
                    let mut tmp = from;
                    if bl.result.depend() == [from] {
                        tmp = self.create_unique("ncr", &bl.result.without_deps());
                        for op in &mut bl.operators {
                            super::collections::rename_var(op, from, tmp);
                        }
                    }
                    self.vars.set_skip_free(tmp);
                    self.vars.mark_inline_ref(tmp);
                }
                if !view {
                    bl.result = bl.result.without_deps();
                }
            }
            _ => {}
        }
    }

    /// Remember a `??`'s default arm with its synthesised type (see `coalesce_defaults`).
    fn record_coalesce_default(&mut self, rhs: &Value, rhs_type: &Type) {
        if self.first_pass {
            return;
        }
        if self.coalesce_defaults.len() >= 16 {
            self.coalesce_defaults.remove(0);
        }
        self.coalesce_defaults.push((rhs.clone(), rhs_type.clone()));
    }

    /// Is a `??` default a store this frame mints — a record or enum literal (its own buffer),
    /// a call default given its owner (`JOIN_ARM_OWNER`), an owned call, a nested `??` whose
    /// join has no borrowed arm, or `null`?  A local, a parameter or a projection is borrowed.
    /// With such a default the join borrows nothing, so a local bound to it owns what it holds
    /// and a return of it moves (`@FR-H-Move`, loft#2737).
    fn default_is_owned(&self, rhs: &Value) -> bool {
        match rhs.unspan() {
            // The first pass spells a literal without its buffer: a unit variant is its
            // constant, a record literal the `Insert` `parse_object` writes with no
            // destination.  Pass 1 chooses the return's delivery (the signature), so it must
            // answer as pass 2 does.
            Value::Null | Value::Enum(..) => true,
            Value::Insert(_) if self.first_pass => true,
            // `null` at a record's place is the sentinel's call (`f() ?? null`).
            Value::Call(d, _) if self.data.def(*d).name() == "OpNullRefSentinel" => true,
            Value::Block(bl)
                if bl.name == "Object"
                    || bl.name == "EnumUnitLit"
                    || bl.name == Self::JOIN_ARM_OWNER =>
            {
                true
            }
            Value::Block(bl) if bl.name == "ncc" => {
                let deps = bl.result.depend();
                !deps.is_empty() && deps.iter().all(|&d| self.vars.is_owned_join(d))
            }
            // loft#3295 — a checked call (`b()!`): its holder has the call's own store.  A check
            // of a name (`p!`) binds no holder, and borrows.
            Value::Block(bl) if bl.name == "ncr" => {
                matches!(bl.operators.first().map(Value::unspan), Some(Value::Set(_, made))
                    if self.every_tail_is_an_owned_call(made))
            }
            other => {
                self.every_tail_is_an_owned_call(other) || self.branch_mints_on_every_arm(other)
            }
        }
    }

    /// Is the value `code` answers a PROJECTION — a read out of a record, an element or a
    /// tuple member (both spellings: an `OpGet…` call and `Value::TupleGet`) — through the
    /// tail of a block?  Anything else answers no: a call, a literal or a comprehension makes
    /// a value of its own, and a branch is asked by its caller arm by arm if at all, so a no
    /// keeps the dep-based judgement that stood before this question was asked.
    fn subject_is_a_projection(&self, code: &Value) -> bool {
        match code.unspan() {
            Value::Call(d, _) => crate::use_analysis::is_projection_op(&self.data, *d),
            Value::TupleGet(..) => true,
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|l| self.subject_is_a_projection(l)),
            Value::Insert(ops) => ops.last().is_some_and(|l| self.subject_is_a_projection(l)),
            _ => false,
        }
    }

    /// Is the value `code` answers present by its form: a literal, or a value a `!`, a
    /// `?? return`, a `?? break` or a `?? panic(…)` has already asked about (the "ncr" block)?
    /// Anything else answers no, which keeps the test and the default.
    fn is_never_absent(code: &Value) -> bool {
        match code.unspan() {
            Value::Block(bl) => matches!(bl.name, "ncr" | "Object" | "EnumUnitLit"),
            _ => false,
        }
    }

    /// Has a `!` or a `?? return` asked about `code` already: its "ncr" block, or a `??` whose
    /// default is one (`f() ?? g()!`)?
    fn is_asked_about(code: &Value) -> bool {
        match code.unspan() {
            Value::Block(bl) if bl.name == "ncc" => {
                matches!(bl.operators.last().map(Value::unspan),
                    Some(Value::If(_, _, default)) if Self::is_asked_about(default))
            }
            Value::Block(bl) => bl.name == "ncr",
            _ => false,
        }
    }

    /// `@FR-N-Coal` (loft#3253) — is this `??` or `!` subject a vector or a keyed collection
    /// that is present by its form: a literal, a comprehension, or one a discharge has already
    /// asked about?  A literal bound to a name is built straight into that name (an `Insert`)
    /// and answers no value a temporary could hold.  Any other form keeps the test.
    fn is_collection_literal(code: &Value, tp: &Type) -> bool {
        let tp = tp.peel_rewritten().base();
        if !crate::data::is_collection(tp) {
            return false;
        }
        match code.unspan() {
            // A keyed discharge has an owner of its own, which the `??` must still name.
            Value::Block(bl) if bl.name == "ncr" => matches!(tp, Type::Vector(_, _)),
            Value::Block(bl) => matches!(bl.name, "Vector" | "Vector comprehension"),
            Value::Insert(_) => true,
            _ => false,
        }
    }

    /// Does this `??` subject deliver a RECORD store the frame must own?
    ///
    /// A plain bind of a record-returning CALL leaves the local OWNING — a fresh mint is
    /// adopted, a borrowed or `Join` return is deep-copied by codegen, and a fn-ref
    /// call's is the store minted for that call — so the `__ncc_N` temp that holds it
    /// owns a store on every arm (`@FR-O-Complete`: the fact per binding, per path).  A
    /// projection subject (`o.inner ?? d`) stays the view it is (`@FR-B-View`), and a
    /// bare variable is never hoisted at all.
    fn owned_record_subject(&self, lhs_type: &Type, code: &Value) -> bool {
        // `.base()` — "is this a heap RECORD" is a SHAPE question, and `@FR-N-Shape` says a
        // shape question answers alike for `τ` and `τ?`.  A `-> S?` callee delivers the same
        // record a `-> S` one does (`@FR-L-Null`: same layout, same store), so a bare
        // `matches!` here would answer NO for exactly the subjects `?` is written on.
        // A branch of literals wears the first pass's marker around that shape, and the return's
        // delivery is chosen in that pass.
        matches!(
            lhs_type.peel_rewritten().base(),
            Type::Reference(_, _) | Type::Enum(_, true, _)
        ) && (self.every_tail_is_an_owned_call(code) || self.branch_mints_on_every_arm(code))
    }

    /// Is every value `code` can answer a loft call's (or a fn-ref call's) result?  A value
    /// BRANCH whose every arm is one (`(if c { f() } else { g() }) ?? d`) mints on every path
    /// as a bare call does (`@FR-O-Complete`); left out, the subject temp freed nothing, and
    /// a tuple subject's unboxed members and its unbox work-ref both freed the box (attic
    /// 1451's neighbour).  `LOFT_NO_NCC_BRANCH_SUBJECT=1` reads only a bare call.
    fn every_tail_is_an_owned_call(&self, code: &Value) -> bool {
        match code.unspan() {
            // `@FR-G-Own` — an advance's result is the consumer's, fresh on every cursor kind
            // (a bound `x = next(it)` frees it), so it is an owned subject as a call is.  Not
            // one, the `??` lifted an inline read and its lift released a default the frame
            // does not own (loft#2738, loft#2739).  `LOFT_NO_NCC_ADVANCE_SUBJECT=1` lifts it.
            Value::Call(d, _)
                if self.data.def(*d).name() == "OpCoroutineNext"
                    && !crate::env_once!(
                        std::env::var_os("LOFT_NO_NCC_ADVANCE_SUBJECT").is_some()
                    ) =>
            {
                true
            }
            // A `-> &T` or `-> const &T` callee answers a PLACE (`@FR-B-RefType-Return`): the
            // record lies in a store the caller already holds, and the holder binds it with no
            // copy, so it owns nothing (`@FR-O-Complete`).  Read as owned, a bind moved the view
            // into its local (`@FR-H-Move`), whose release freed the caller's store again.
            // `LOFT_NO_NCC_PLACE_SUBJECT=1` reads it as owned.
            Value::Call(d, _) => {
                self.data.loft_defined(*d)
                    && (!self.data.def(*d).returned_ref
                        || crate::env_once!(
                            std::env::var_os("LOFT_NO_NCC_PLACE_SUBJECT").is_some()
                        ))
            }
            Value::CallRef(_, _) => true,
            Value::If(_, a, b)
                if !crate::env_once!(std::env::var_os("LOFT_NO_NCC_BRANCH_SUBJECT").is_some()) =>
            {
                self.every_tail_is_an_owned_call(a) && self.every_tail_is_an_owned_call(b)
            }
            Value::Block(bl)
                if !crate::env_once!(std::env::var_os("LOFT_NO_NCC_BRANCH_SUBJECT").is_some()) =>
            {
                bl.operators
                    .last()
                    .is_some_and(|t| self.every_tail_is_an_owned_call(t))
            }
            _ => false,
        }
    }

    /// Is `code` a branch that mints on every path, an arm being a literal this frame builds?
    /// `(if c { R { … } } else { g() }) ?? d` holds a store of its own as a branch of calls does
    /// (`@FR-O-Complete`); left out, the holder viewed two stores and each was released again
    /// beside it (loft#3177).
    fn branch_mints_on_every_arm(&self, code: &Value) -> bool {
        match code.unspan() {
            Value::If(_, a, b) => self.arm_mints(a) && self.arm_mints(b),
            Value::Block(bl) if bl.name != "ncc" => bl
                .operators
                .last()
                .is_some_and(|t| self.branch_mints_on_every_arm(t)),
            _ => false,
        }
    }

    /// Does the arm `code` of a branch hand on a store this frame mints — a literal, an owned
    /// call, or a branch of them — or none at all (`null`)?  The fallback is `false`: a local or
    /// a place is not minted.
    fn arm_mints(&self, code: &Value) -> bool {
        match code.unspan() {
            Value::Null | Value::Enum(..) => true,
            Value::Call(d, _) if self.data.def(*d).name() == "OpNullRefSentinel" => true,
            Value::Block(bl) if bl.name == "Object" || bl.name == "EnumUnitLit" => true,
            // The first pass writes a literal with no buffer (`default_is_owned`), one of a single
            // field as the write of that field into nothing.
            Value::Insert(_) if self.first_pass => true,
            Value::Call(d, args)
                if self.first_pass
                    && matches!(args.first(), Some(Value::Null))
                    && crate::parser::op_writes_first_arg(self.data.def(*d).name()) =>
            {
                true
            }
            // A call which may hand back its argument, held in a temp and copied out
            // (`Parser::lift_borrowing_call_value`); the first pass reads it as the call it is.
            Value::Insert(ops) => {
                matches!(ops.first().map(Value::unspan), Some(Value::Set(h, call))
                if self.vars.name(*h).starts_with("___arm_call")
                    && self.every_tail_is_an_owned_call(call))
            }
            Value::If(_, a, b) => self.arm_mints(a) && self.arm_mints(b),
            // (A literal that names no field, `W { }`, is nothing at all in the first pass.)
            Value::Block(bl) if bl.name != "ncc" => bl
                .operators
                .last()
                .map_or(self.first_pass, |t| self.arm_mints(t)),
            other => self.every_tail_is_an_owned_call(other),
        }
    }

    /// The same record type, re-typed as a VIEW of frame variable `tmp`.
    ///
    /// `Optional` is peeled and re-wrapped so a `-> S?` join keeps its nullability: the
    /// dep belongs on the reference, and a `Type::Optional` carries none of its own.
    /// Returns `None` for anything that is not a record — the caller keeps the bare
    /// owner there.
    fn frame_view_of(tp: &Type, tmp: u16) -> Option<Type> {
        match tp {
            Type::Reference(d, _) => Some(Type::Reference(*d, crate::data::Deps::frame(vec![tmp]))),
            Type::Enum(d, true, _) => {
                Some(Type::Enum(*d, true, crate::data::Deps::frame(vec![tmp])))
            }
            Type::Optional(inner) => {
                Self::frame_view_of(inner, tmp).map(|v| Type::Optional(Box::new(v)))
            }
            Type::Rewritten(inner) => Self::frame_view_of(inner, tmp),
            // A tuple subject arrives boxed in `__ncc_N` and is unboxed into member reads of
            // that store: each heap member views it as a record result does (attic 1451 — typed
            // owning, the binding freed `t.0`, a field of the box, and `__ncc_N` freed the box).
            // `LOFT_NO_NCC_TUPLE_VIEW=1` leaves the members owning.
            Type::Tuple(elems)
                if elems.iter().any(|e| e.heap_dep().is_some())
                    && !crate::env_once!(std::env::var_os("LOFT_NO_NCC_TUPLE_VIEW").is_some()) =>
            {
                Some(Type::Tuple(
                    elems
                        .iter()
                        .map(|e| {
                            if e.heap_dep().is_some() {
                                e.with_deps(&crate::data::Deps::frame(vec![tmp]))
                            } else {
                                e.clone()
                            }
                        })
                        .collect(),
                ))
            }
            _ => None,
        }
    }

    /// @PLN102 gate-2 `?? null` — re-mark a coalesce RESULT nullable when its fallback can be null
    /// (see `build_null_coalesce_default`). Idempotent: never double-wraps an already-`Optional`.
    fn wrap_if_fallback_nullable(t: Type, fallback_nullable: bool) -> Type {
        if fallback_nullable && !matches!(t, Type::Optional(_)) {
            Type::optional(t)
        } else {
            t
        }
    }

    /// @PLN116 — the postfix default-fallback operator `x?`.  `x? : T` discharges a
    /// nullable `x: T?` to `T` by falling back to `T`'s default when `x` is null — pure
    /// sugar for `x ?? construct_default(T)`, reusing the whole `??` emission path.
    ///
    /// On a non-null operand the default is dead, so it is an identity plus a
    /// redundant-`?` warning (mirrors the redundant-`??` lint).  When `T` has no
    /// well-defined default (a bare reference, or a record with an un-defaulted
    /// non-null field) it is a COMPILE error — a static well-definedness check, fully
    /// consistent with "no runtime errors ever" (@C80).
    pub(crate) fn handle_default_fallback(
        &mut self,
        var_tp: &Type,
        code: &mut Value,
        ctp: &mut Type,
    ) {
        // The subject of a postfix `?` is read through its tag first, as a `??` subject is:
        // the default is then built for the pointer's base `S`, the shape the present arm
        // has.
        self.read_through_tag(code, ctp);
        // Same C54.G-hybrid swap `??` does: if the operand is an immediate trapping
        // arithmetic / index op (`(a / b)?`, `v[i]?`), swap it to the Nullable peer so
        // it yields the sentinel silently instead of raising, then the fallback below
        // discharges it — making `x?` a true synonym for `x ?? <default>`.
        if !self.first_pass {
            Self::silence_guarded(code, &self.data);
        }
        // `@FR-T-Absent` — `?` discharges an ABSENCE, and only the in-flight `(τ₁, …, τₙ)?` an
        // out-of-range read produces has one.  Every tuple a program writes down EXISTS, so
        // there is nothing to discharge and no defensible answer to pick: on a member-nullable
        // tuple `?` could mean the tuple's own default or each member's, and the two disagree
        // on a PARTLY PRESENT one, where `??` keeps the present member and a whole-value
        // default would drop it.  Refusing is the owner's 2026-09-16 ruling (`tuples.md`
        // D-tup-10) — the alternative was to pick a meaning the rules do not settle.
        if Self::is_existing_tuple(&self.data, ctp) && Self::tuple_subject_is_held(&self.data, code)
        {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`?` has nothing to discharge — `{}` is a tuple that EXISTS, and only a \
                     tuple read out of range is absent.  Read the member you mean (`t.0`), or \
                     discharge that member with `?`",
                    ctp.source_name(&self.data)
                );
            }
            self.expr_not_null = false;
            let base = ctp.base().clone();
            *ctp = base;
            return;
        }
        // @FR-B-Ref-Uniform — a `&τ?` parameter discharges like its `τ?` twin, so the default
        // is the REFERENT's: through `peel_link`, as `??` peels the link.  Asked through
        // `base()`, `c?` on a `&vector<T>?` was refused with "`&vector<T>?` has no default".
        let base = ctp.peel_link().clone();
        // The single well-definedness check (the home `S{}` shares): a bare reference,
        // or a record with an un-defaulted non-null field whose type has no default, has none.  `x?` needing one there is a COMPILE error —
        // a static check, consistent with "no runtime errors ever" (@C80).  `x?` is new
        // syntax (no program relies on it), so this always fires when the base lacks a
        // default; the message names the culprit and the remedy.
        if let Err(reason) = self.data.has_default(&base) {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`?` needs a default here, but {reason} — discharge with `?? <default>` \
                     instead, or keep the value nullable"
                );
            }
            self.expr_not_null = false;
            *ctp = base;
            return;
        }
        // Redundant-`?` warning — the SAME authority as the redundant-`??` lint: a
        // provably not-null operand (`expr_not_null`) whose type is not `Optional` and is
        // not a declared-nullable call.  A @C80-nullable index / field read has
        // `expr_not_null == false`, so it is correctly NOT flagged — its default is live
        // (an out-of-bounds / missing read yields null).  Like `??`, the coalesce is
        // still emitted even when redundant (the default is simply never taken).
        if self.expr_not_null
            && !self.first_pass
            && !matches!(ctp, Type::Optional(_))
            && !self.call_declares_nullable(code)
        {
            diagnostic!(
                self.lexer,
                Level::Warning,
                code = "redundant-default-fallback",
                "Redundant `?` — '{}' is 'not null', so the type default is never used",
                self.expr_not_null_name,
            );
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Mechanical,
                title: "delete the `?`".to_string(),
                condition: None,
                edit: None,
                concept: "default fallback",
                concept_ref: "@F96",
            });
        }
        self.expr_not_null = false;
        // `a.b?` defends the `b` read (the default handles a null), so the not-null
        // field hint must not fire on it — mirrors `p.field ?? d`.
        if let Some(key) = self.last_field_read_site.take() {
            self.defended_field_reads.insert(key);
        }
        // A collection defaults to a REAL empty collection.  Its `[]` construction must
        // be parsed IN the coalesce's right-operand context (its ownership view-model
        // depends on that context — a standalone `[]` leaks), so route it as a SOURCE
        // that `build_null_coalesce_default` parses at its own parse site.
        if crate::parser::vectors::is_collection(&base) {
            *ctp = base;
            let lhs_type = ctp.clone();
            self.pending_default_src = Some("[]".to_string());
            self.build_null_coalesce_default(var_tp, code, OPERATORS.len(), ctp, &lhs_type);
            return;
        }
        let Some((default, default_tp)) = self.build_default(&base) else {
            // `has_default` admitted the type and the builder cannot form its value — the two
            // disagree, which is a compiler defect, but the SILENT recovery it used to take is
            // the worse half: it typed the value as the non-null base and left the absent value
            // in it, so `v[j]?` answered `null` from a slot typed `(integer, integer)`, where
            // `@FR-N-Default` types `e?` non-null.  Report instead, and name the discharge that
            // always works.
            if !self.first_pass {
                let spelled = base.source_name(&self.data);
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`?` cannot build a default for `{spelled}` — discharge with \
                     `?? <default>` instead"
                );
            }
            *ctp = base;
            return;
        };
        // Peel `Optional` → the non-null base, exactly as `handle_null_coalesce` does,
        // then hand the pre-built default to `build_null_coalesce_default` (it consumes
        // `pending_default_rhs` instead of parsing a right operand).
        *ctp = base;
        let lhs_type = ctp.clone();
        self.pending_default_rhs = Some((default, default_tp));
        // The precedence is irrelevant — the right operand is pre-built, never parsed.
        self.build_null_coalesce_default(var_tp, code, OPERATORS.len(), ctp, &lhs_type);
    }

    /// `@FR-N-Present`, @C160 — the postfix discharge with no default, `e!`: the value of a present
    /// `e`, or a halt naming it.  Exactly `e ?? panic("<e> is null")`, the message written from
    /// the source text of `e` and the halt carrying the `!`'s position, so it reuses the whole
    /// `??` lowering; unlike `x?` it needs no default, so it reaches a reference and a bare enum.
    /// On an operand that cannot be null it changes nothing, and says so.
    pub(crate) fn handle_present(
        &mut self,
        var_tp: &Type,
        code: &mut Value,
        ctp: &mut Type,
        shown: &str,
        at: &crate::lexer::Position,
    ) {
        self.read_through_tag(code, ctp);
        if !self.first_pass {
            Self::silence_guarded(code, &self.data);
        }
        if self.expr_not_null
            && !self.first_pass
            && !matches!(ctp, Type::Optional(_))
            && !self.call_declares_nullable(code)
        {
            diagnostic!(
                self.lexer,
                Level::Warning,
                code = "redundant-present",
                "Redundant `!` — '{}' is 'not null', so it is never absent",
                self.expr_not_null_name,
            );
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Mechanical,
                title: "delete the `!`".to_string(),
                condition: None,
                edit: None,
                concept: "present discharge",
                concept_ref: "@F96",
            });
        }
        self.expr_not_null = false;
        if let Some(key) = self.last_field_read_site.take() {
            self.defended_field_reads.insert(key);
        }
        let halt = Value::Call(
            self.data.def_nr("n_panic"),
            vec![
                Value::str(&format!("{shown} is null")),
                self.site_file(at.file.as_str()),
                Value::Int(at.line as i32),
            ],
        );
        // `@FR-B-Ref-Lvalue` — the `!` closing a `&` bind's operand (`x = &v[i]!`) keeps the
        // PLACE, which a link needs and `E ?? halt` is not; the bind checks presence after
        // linking (`amp_present`).  A record is checked even where its type says present: an
        // index past the end still names no record.  Any other `!` inside the operand
        // (`&v[i!]`, `&a!.b`) is followed by more of it and discharges as usual.  So does the one
        // closing a `&` a field stores: there is no bound name to check afterwards, and the
        // reference stored is the value the discharge answers.
        let stored =
            self.amp_stored != super::AmpStored::No && Self::is_amp_place(code, &self.data);
        if self.amp_pending
            && self.amp_stored == super::AmpStored::No
            && (self.lexer.peek_token(";") || self.lexer.peek_token("}"))
            && Self::is_amp_place(code, &self.data)
        {
            if matches!(ctp, Type::Optional(_)) || matches!(ctp.base(), Type::Reference(..)) {
                self.amp_present = Some(halt);
            }
            return;
        }
        let base = ctp.peel_link().clone();
        *ctp = base;
        let lhs_type = ctp.clone();
        self.pending_default_rhs = Some((halt.clone(), Type::Void));
        self.build_null_coalesce_default(var_tp, code, OPERATORS.len(), ctp, &lhs_type);
        self.last_place_halt = Some(halt);
        if stored {
            self.amp_stored = super::AmpStored::Asserted(code.clone());
        }
    }

    /// The discriminant of `target` when `src as target` casts a struct-enum value to one of
    /// its own variants (`@C131`), else `None`.
    fn variant_cast_disc(&self, src: &Type, target: &Type) -> Option<i32> {
        let Type::Reference(v_nr, _) = target.base() else {
            return None;
        };
        if self.data.def_type(*v_nr) != crate::data::DefType::EnumValue {
            return None;
        }
        let Type::Enum(e_nr, true, _) = src.peel_link().base() else {
            return None;
        };
        if self.data.def(*v_nr).parent() != *e_nr {
            return None;
        }
        match self.data.def(*v_nr).attributes().first().map(|a| &a.value) {
            Some(Value::Enum(nr, _)) => Some(i32::from(*nr)),
            _ => None,
        }
    }

    /// @PLN116 — build type `tp`'s default VALUE (the single source both `x?` and, in
    /// time, `S{}` consult).  `None` means `tp` has no well-defined default (the caller
    /// raises the compile error).  `tp` is the already-peeled non-null base.
    pub(crate) fn build_default(&mut self, tp: &Type) -> Option<(Value, Type)> {
        match tp {
            Type::Integer(_) | Type::Float | Type::Single | Type::Boolean => {
                Some((to_default(tp, &self.data), tp.clone()))
            }
            // `character`'s default `'\0'` is codepoint 0 wrapped in the char-typed
            // conversion (`OpConvCharacterFromInt`) — a bare `Int(0)` is a plain `i32`
            // that native rejects in the distinct `character` slot.  This is
            // exactly the value the `'\0'` literal emits.
            Type::Character => Some((
                self.cl("OpConvCharacterFromInt", &[Value::Int(0)]),
                tp.clone(),
            )),
            Type::Text(_) => Some((Value::Text(String::new()), tp.clone())),
            // A TUPLE defaults member-wise — the value a written `(0, "")` literal builds, which
            // is what the `??` spelling of the same discharge hands over.
            //
            // Enforces @FR-N-Default for a tuple.  The rule is stated on the TYPE and not on
            // where the value lives, so this arm and the `Reference(__tuple<…>)` one below are
            // one answer in two homes; an arm that instead matched whatever the SIBLING spelling
            // happened to return would anchor on a value that moves, and that one has moved.
            //
            // `has_default` has
            // recursed over the members already; a member IT admits and this cannot build (a
            // collection, which the caller parses in its own context) makes the whole tuple
            // unbuildable, and the caller reports that rather than proceeding.  Without this arm
            // the tuple fell to `_ => None` and the caller's "should not happen" recovery typed
            // the ABSENT value as the non-null base: `v[j]?` on an out-of-range index answered
            // `null` from a slot typed `(integer, integer)`, where the struct twin `s[j]?.a`
            // answers its `0` (both backends).
            Type::Tuple(elems) => {
                let mut values = Vec::with_capacity(elems.len());
                for e in elems.clone() {
                    let (v, _) = self.build_default(&e)?;
                    values.push(v);
                }
                Some((Value::Tuple(values), tp.clone()))
            }
            // The STORED spelling of the same tuple — `Reference(__tuple<…>)`, the boxed
            // monomorph return a generic `-> T?` at a tuple delivers (loft#1451).  `@FR-N-Default`
            // is stated on the TYPE, not on where it happens to live, so it defaults member-wise
            // exactly as the stack form above does; the two are one notion, one spelling apart,
            // and the coalesce already unboxes a stack default against a stored left-hand side.
            //
            // Without this arm the stored form fell to `_ => None` and the caller reported
            // *"`?` cannot build a default for `__tuple<integer,integer>`"* — correct as far as
            // it went, since the caller reports there rather than recovering silently, but the
            // answer is that this tuple has a default rather than that it has none.
            //
            // It cannot reach the record arm below instead: `def_type` sees a struct, but
            // `__tuple<integer,integer>` is not a name any loft source can spell, so the
            // `S {}` sub-parse builds nothing and hands back a value typed as neither — which
            // surfaced as a default *"of type `boolean`"* for a program containing no boolean.
            // Member-wise here is the answer `@FR-N-Default` gives, and it is the RULE that
            // picks it, not agreement with the sibling spelling: an arm anchored on what the
            // other spelling happens to answer moves when that one does.
            Type::Reference(_, _) if Self::record_tuple_def(&self.data, tp).is_some() => {
                let elems: Vec<Type> = self
                    .data
                    .def(Self::record_tuple_def(&self.data, tp)?)
                    .attributes()
                    .iter()
                    .map(|a| a.typedef.clone())
                    .collect();
                let mut values = Vec::with_capacity(elems.len());
                for e in &elems {
                    let (v, _) = self.build_default(e)?;
                    values.push(v);
                }
                Some((Value::Tuple(values), Type::Tuple(elems)))
            }
            // Collections are handled by the caller via `pending_default_src` (parsed
            // in-context), never here — see `handle_default_fallback`.
            // @FR-D-Enum — `emit_variant_value` handles both a unit enum (the discriminant)
            // and a struct-enum (an allocated variant record with its own fields defaulted).
            Type::Enum(enum_nr, _, _) => {
                let variant = self.data.default_variant(*enum_nr)?;
                let name = self.data.attr_name(*enum_nr, variant);
                let mut v = Value::Null;
                let t = self.emit_variant_value(*enum_nr, &name, &mut v);
                Some((v, t))
            }
            // A TYPE VARIABLE has no default of its own.  `construct_default` is a
            // function of the CONCRETE type (`@FR-D-Scalar` … `@FR-D-Rec`), and
            // inside a template `T` is an attribute-less placeholder STRUCT — which the
            // record arm below defaults, perfectly happily, to an empty record of the
            // placeholder's own store type.  That is what shipped: `g<T>(v, a: T? = null)
            // { a? }` allocated a `__typevar_T` record, leaked it, and read it back as
            // whatever the instantiation's type is — `34359738369` for `integer`, a
            // denormal for `float`, a SIGSEGV for `text`.
            //
            // So mark the site instead and leave it to the monomorph, where `T` is
            // concrete and `has_default` is decidable
            // ([`Parser::rewrite_generic_type_defaults`]).  The placeholder record is
            // still built underneath, because a template's IR is type-checked and
            // slot-allocated even though it never runs (loft#1016).
            Type::Reference(d_nr, _) if self.data.is_type_var_placeholder(*d_nr) => {
                // The sub-parse is SOURCE text, so it needs the spelling the header wrote —
                // a second header binding the same letter holds a placeholder minted as
                // `T#2`, which no source can name.  Pinning the enclosing header's binding
                // over the sub-parse is what makes the spelling resolve back to THIS
                // placeholder rather than to whichever one the letter names elsewhere.
                let d_nr = *d_nr;
                let name =
                    crate::data::Data::type_var_spelling(self.data.def(d_nr).name()).to_string();
                let saved = std::mem::replace(&mut self.cur_type_vars, vec![(name.clone(), d_nr)]);
                let (v, t) = self.subparse_default(&format!("{name} {{}}"), tp);
                self.cur_type_vars = saved;
                // The marker's `result` is the type the default is FOR, which substitution
                // turns into the concrete type the monomorph answers — the sub-parse's own
                // type is not that on pass 1, where a template declared below its caller
                // is first instantiated from (loft#1023).
                Some((v_block(vec![v], tp.clone(), Self::TV_DEFAULT_BLOCK), t))
            }
            // A record defaults to `S{}` — every field defaulted, exactly the value a
            // bare `S{}` literal builds (`has_default` has already verified each field
            // has a default).  Parsed from the synthetic `S {}` source so it reuses
            // `parse_object`'s construction AND its work-ref ownership / freeing (a
            // hand-rolled `OpDatabase` + `object_init` mismanages the store free — #306).
            //
            // The sub-parse is SOURCE text read in the CALLING file, where the bare name may
            // name nothing (a record declared in another module) or another module's record of
            // the same name.  So the spelling is pinned to THIS definition for the sub-parse, as
            // the type-variable arm above pins a placeholder.  A sub-parse that still builds
            // something else is no default of this record: `None`, which the caller reports,
            // never a default typed as the record (it ran on a lexer whose diagnostics are
            // dropped, so a failure there would otherwise be silent — loft#2209).
            Type::Reference(d_nr, _)
                if self.data.def_type(*d_nr) == crate::data::DefType::Struct =>
            {
                let d_nr = *d_nr;
                // An instance of a generic record (`Bx<integer>`) has no name that is one word.
                let name = match self.data.def(d_nr).name() {
                    n if n.contains('<') => "Record".to_string(),
                    n => n.to_string(),
                };
                let saved = std::mem::replace(&mut self.cur_type_vars, vec![(name.clone(), d_nr)]);
                let (v, t) = self.subparse_default(&format!("{name} {{}}"), tp);
                self.cur_type_vars = saved;
                if !self.first_pass && !matches!(t.base(), Type::Reference(r, _) if *r == d_nr) {
                    return None;
                }
                // `Bx<T>` in a template: its fields' defaults are the instance's to build, as the
                // type variable's own is above.
                if self.data.mentions_type_var(tp) {
                    return Some((v_block(vec![v], tp.clone(), Self::TV_DEFAULT_BLOCK), t));
                }
                Some((v, t))
            }
            // A struct-enum VARIANT defaults like a record (`@FR-D-Rec`): the variant with every
            // field defaulted, the value `emit_variant_value` builds for an enum's first variant.
            Type::Reference(d_nr, _)
                if self.data.def_type(*d_nr) == crate::data::DefType::EnumValue =>
            {
                let parent = self.data.def(*d_nr).parent();
                let name = self.data.def(*d_nr).name().to_string();
                let mut v = Value::Null;
                self.emit_variant_value(parent, &name, &mut v);
                Some((v, tp.clone()))
            }
            _ => None,
        }
    }

    /// @PLN116 — parse a synthetic default-value SOURCE (e.g. `Point {}`) as if it
    /// were a `??` right operand, then restore the main token stream.  Used for the
    /// record default: a struct construction is token-driven (`parse_object` reads
    /// `{ … }`), so it cannot be hand-built as a bare `Value`; sub-parsing `S {}`
    /// reuses `parse_object`'s construction AND its work-ref ownership / freeing.
    /// The parse runs in the SAME function context (only the lexer is swapped), so
    /// its work-refs, types and pass state are all correct; `hint` types the parse.
    pub(crate) fn subparse_default(&mut self, src: &str, hint: &Type) -> (Value, Type) {
        let saved = std::mem::take(&mut self.lexer);
        self.lexer.parse_string(&format!("{src}\n"), "<x?-default>");
        let mut rhs = Value::Null;
        let mut parent = Type::Unknown(0);
        let rhs_type = self.parse_operators(hint, &mut rhs, &mut parent, 0);
        self.lexer = saved;
        (rhs, rhs_type)
    }

    /// The checked half of @FR-N-Cast (`N-Cast?` in `types.md`): the value if it fits,
    /// else the type's null — never a fault, never a wrapped value.
    /// @PLN25 DN4 `(N-Cast?)` — lower `e as τ?` (narrowing, not provably-fit) to a
    /// range guard: bind `e` once, yield it if it lies in τ's range, else the
    /// integer null. Pure parse-time desugar over existing ops (`OpLeInt`,
    /// `OpConvIntFromNull`, `if`) — no new runtime op, no runtime error. `src_tp`
    /// is `e`'s type (the temp's slot); the result type is the nullable `τ`.
    pub(crate) fn dn4_checked_cast(&mut self, code: &mut Value, tp: &Type, src_tp: &Type) -> Type {
        let Type::Integer(spec) = tp else {
            return tp.clone();
        };
        // `spec.max` is a u32 and the bound is compared at `integer` (i64) width, so it
        // must be widened, never truncated: `u32`'s max is 4_294_967_295, and `as i32`
        // wrapped that to -1.  The emitted guard became `v <= -2`, which no legal value
        // satisfies, so EVERY `x as u32?` on a runtime operand returned null — silently,
        // because the idiomatic `?? 0` then supplied a plausible zero.  A constant operand
        // hid it by const-folding before this runs.  u8/u16/i8/i16/i32 were unaffected:
        // their maxima are the only ones that fit i32.
        let min = spec.min;
        let max = spec.max;
        // Result type is `Optional(τ)` — the narrow target τ, marked nullable. As a Rust
        // VALUE this is carried full-width (`rust_type(Optional(Integer))` is `i64`, so the
        // else-branch's integer null sentinel fits and the value is not truncated); the
        // narrow width is a domain fact used at the store/field seam, which packs it. This
        // preserves τ so the checked cast composes downstream — e.g. `e as u8?` returned into
        // a `u8?` slot is an exact type match, not an implicit narrow of a bare integer.
        // (Earlier this dropped to the full source integer to dodge a native `as u8` on the
        // tail that turned `i64::MIN` into 0 and destroyed the null; that hazard is now fixed
        // at the `rust_type` seam, so the narrow τ is preserved.)
        let res_tp = Type::optional(tp.clone());
        // A CONSTANT has its answer now — itself when it fits, the null when it does not —
        // so it takes no temporary.  The temporary is what made a parameter default meeting a
        // `u8?` look unreplayable in pass 2 only (`fn g(a: u8? = 5)` stopped parsing).
        if let Some(n) = self.const_int(code) {
            if n < i64::from(min) || n > max {
                *code = self.cl("OpConvIntFromNull", &[]);
            }
            return res_tp;
        }
        // The integer null is already the answer a miss gives (a range guard folds an
        // out-of-range constant to it).
        if matches!(code.unspan(), Value::Call(d, a) if a.is_empty() && self.data.def(*d).name() == "OpConvIntFromNull")
        {
            return res_tp;
        }
        let tmp = self.create_unique("_dn4", src_tp);
        let set = v_set(tmp, code.clone());
        let cond_lo = self.cl("OpLeInt", &[Value::Int(min), Value::Var(tmp)]);
        let cond_hi = self.cl("OpLeInt", &[Value::Var(tmp), int_literal(max)]);
        let null_lo = self.cl("OpConvIntFromNull", &[]);
        let null_hi = self.cl("OpConvIntFromNull", &[]);
        let inner = v_if(cond_hi, Value::Var(tmp), null_hi);
        let outer = v_if(cond_lo, inner, null_lo);
        *code = v_block(vec![set, outer], res_tp.clone(), "dn4cast");
        res_tp
    }

    /// The constant integer value of `code`, if it is one (literal or const-foldable).
    pub(crate) fn const_int(&self, code: &Value) -> Option<i64> {
        match code.unspan() {
            Value::Int(n) => Some(i64::from(*n)),
            Value::Long(n) => Some(*n),
            other => match crate::const_eval::const_eval(other, &self.data) {
                Some(Value::Int(n)) => Some(i64::from(n)),
                Some(Value::Long(n)) => Some(n),
                _ => None,
            },
        }
    }

    #[allow(clippy::too_many_arguments)]
    /// @PLN25 DN3 — is a division/mod DIVISOR provably non-zero (so `a / v` cannot fault)?
    /// True for a constant non-zero literal, a var proven non-zero by an enclosing `if v != 0`
    /// guard (`divisor_nonzero`), or (@PLN102) any expression that const-folds to a non-zero number
    /// — a named constant like `SFX_RATE`, or a cast of one like `RATE as single` (both inline to a
    /// literal that `const_eval` reduces). This closes the gap where a direct `x / 600.0` was
    /// non-null but `x / NAMED_CONST` spuriously typed `τ?`. Anything else can be zero → `τ?`.
    /// ⚠ **One question, three decoders.**  `@FR-N-Domain` promises a SINGLE elision —
    /// "provably in-domain (constant / range / guard)" — over three families of partial
    /// operation, and it is answered here, in `Parser::divisor_provably_nonzero` /
    /// `divisor_proof_from_condition` for `÷0`, and in `Parser::math_arg_provably_in_domain`
    /// for the domain-partial float functions.  Each carries its own set of admissible
    /// spellings, and none reads the others.
    ///
    /// That is why the same gap has to be fixed three times: the guard-clause spelling
    /// (`if bad { return } …`) was added to the index and the divisor on 2026-09-08 and is
    /// still absent from the math family.  Before widening what THIS site accepts, check
    /// whether the other two accept it — a licence added here alone is the fourth family's
    /// bug waiting to be filed.  `formal/types-history.md` § D-Domain-Guard.
    fn divisor_provably_nonzero(&self, divisor: &Value) -> bool {
        match divisor.unspan() {
            Value::Int(n) => *n != 0,
            Value::Long(n) => *n != 0,
            // @PLN102 Phase 3 — a constant non-zero float / single divisor is provably safe too
            // (`1.0 / 2.0` stays non-null). Only consulted for float `/` under LOFT_NULLFLOW; for
            // integer division these arms never match, so the default path is unchanged.
            Value::Float(f) => *f != 0.0,
            Value::Single(f) => *f != 0.0,
            Value::Var(v) => self.divisor_nonzero.contains(v),
            other => match crate::const_eval::const_eval(other, &self.data) {
                Some(Value::Int(n)) => n != 0,
                Some(Value::Long(n)) => n != 0,
                Some(Value::Float(f)) => f != 0.0,
                Some(Value::Single(f)) => f != 0.0,
                _ => false,
            },
        }
    }

    /// `@FR-W-Lit` — under the 32-bit regime a binary operator's right operand is expected at
    /// its left operand's width when that type reaches past i32 (a `u32`, an `i64`), so a
    /// literal there checks at that width: `c | 0xFF000000` and `c == 0xFF0000FF` on a `u32`
    /// colour.  `None` leaves the expected type as it is — always outside the regime, where
    /// every literal already fits `integer`.  A literal LEFT operand is read before the right
    /// one's type is known and keeps its `l` suffix.
    fn wide_operand_expected(&self, left: &Type) -> Option<Type> {
        if !self.data.width32() {
            return None;
        }
        // Past i32: a `u32` or `i64` (`is_wide`), or the full 64-bit `integer` an operation on
        // one answers (`is_full_integer` — the regime's own `integer` is the 4-byte `i32`).
        // The literal is expected at the plain 64-bit width either way, so it checks as the
        // 64-bit value it is compared or combined with.
        match left.base() {
            Type::Integer(spec) if spec.is_wide() || spec.is_full_integer() => {
                Some(Type::Integer(crate::data::IntegerSpec::wide()))
            }
            _ => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn handle_operator(
        &mut self,
        var_tp: &Type,
        code: &mut Value,
        parent_tp: &mut Type,
        precedence: usize,
        ctp: &mut Type,
        operator: &str,
        op_pos: &Position,
    ) -> Option<Type> {
        // The checked-narrow target is only for a `??` that DIRECTLY discharges the
        // cast (`e as N ?? d`).  Any other operator between the cast and a later `??`
        // invalidates it — clear so a stale target can't mis-narrow an unrelated `??`.
        if operator != "??" {
            self.dn4_checked_narrow = None;
        }
        // @F2 — ?? null-coalescing operator (incl. `?? return`)
        if operator == "??" {
            self.handle_null_coalesce(var_tp, code, precedence, ctp, op_pos);
        // @F5 — type conversions: explicit `as` cast (+ implicit / format-only OpConv*)
        } else if operator == "as" {
            self.expr_not_null = false;
            if let Some(tps) = self.lexer.has_identifier() {
                // Parse the target WITHOUT the postfix-`?` consumer, then detect the
                // `?` here — `as τ` and `as τ?` are otherwise indistinguishable (the
                // narrow aliases all carry `not_null:false`).
                let Some(mut tp) = self.parse_type_inner(u32::MAX, &tps, false) else {
                    diagnostic!(self.lexer, Level::Error, "Expect type");
                    return Some(Type::Null);
                };
                // @PLN131 step 4 — where a `?` would go to make this cast checked, captured
                // HERE because it is the only moment the parser knows it: the lookahead has
                // not moved past the type yet, and by the time either cast diagnostic fires
                // the cursor has drifted beyond the statement terminator. Both fixes spell
                // `as τ?`, and an edit that cannot be placed must not be spelled at all.
                let type_end = {
                    let p = self.lexer.peek_pos();
                    (p.line, p.pos)
                };
                let nullable_cast = self.lexer.has_token("?");
                let mut cast_subject: Option<u16> = None;
                let mut cast_literal: Option<String> = None;
                let mut cast_operand = Value::Null;
                // A cast refused because its target has no type of its own: the result is `Never`, so
                // the refusal is the one report (a `..` base, a bind) and nothing cascades from it.
                let mut cast_has_no_target = false;
                // @PLN25 DN4/DN5 — a scalar cast target has a DOMAIN: its integer value
                // RANGE, and (when it is a plain non-null scalar) that domain EXCLUDES null.
                // A value fits `as τ` (no `?`) only if it lies in the domain on BOTH
                // dimensions.  `null` is simply the reserved out-of-domain element — not a
                // special case — so the range fit (DN4) and the nullness fit (DN5) are ONE
                // containment test.  Peel `Optional` first so the RANGE check sees the
                // underlying integer: a nullable source otherwise slips past
                // `is_narrowing_int` entirely, laundering BOTH dimensions
                // (`integer? as u8` skipped the range check AND the null check).
                //
                // An explicit `as <narrow-int>` is the sanctioned way to narrow
                // `integer` → `i32`/`u8`/…, so the implicit-narrowing diagnostic in `convert`
                // does NOT fire on an explicit cast.  `as τ?` is the single CHECKED form: it
                // lowers to a range guard yielding the value or the null sentinel, and (below)
                // types as `Optional<τ>` so the laundering stays closed downstream.
                // `@FR-Op-Conv` with `@FR-I-Narrow` (C26) — a narrowed integer has no `to_` name,
                // so `x as σ` of a user type into a narrowed integer σ (a regime file's
                // `integer`, an `i32`, a `u8`, a `limit`) is its conversion to the 64-bit
                // integer, narrowed as any 64-bit integer is: `as σ` is refused where the value
                // may not fit, and `as σ?` and `as σ ?? v` are the checked forms.  The receiver
                // is this file's integer, so a 64-bit callee's plain `integer` answer crosses at
                // this file's width first (`@FR-W-Call`), as any call's does.
                // `LOFT_NO_CONVERSION_NARROW=1` leaves the cast without a conversion.
                if matches!(tp.base(), Type::Integer(_))
                    && self.data.conversion_name(tp.base()).is_none()
                    && matches!(ctp.base(), Type::Reference(..) | Type::Enum(..))
                    && !crate::keys::conversion_narrow_off()
                    && {
                        // An explicit cast, as the conversion below is: not an implicit store.
                        let outer_cast = self.in_explicit_cast;
                        self.in_explicit_cast = true;
                        let made = self.operator_conversion(code, ctp, &crate::data::I64);
                        self.in_explicit_cast = outer_cast;
                        made == Some(true)
                    }
                {
                    let answer = self
                        .conv_owned_result
                        .take()
                        .unwrap_or_else(|| crate::data::I64.clone());
                    *ctp = self.width32_call_result(code, answer);
                }
                let src_base = ctp.base().clone();
                let src_may_be_null = matches!(ctp, Type::Optional(_) | Type::Null);
                // `@FR-I-Narrow-Opt` — the CHECKED forms (`as τ?`, `as τ ?? v`) ask the storage
                // width too, the one pair range containment cannot see: `integer` → `i32`
                // (`is_narrowing_int_store`), so `5000000000 as i32?` is null.  A bare `as i32`
                // keeps the range test alone: it is the spellable cure other diagnostics name.
                // `LOFT_NO_CHECKED_I32_CAST=1` checks the range alone in every form.
                let checked_form = nullable_cast || self.lexer.peek_token("??");
                let narrowing = Self::is_narrowing_int(&src_base, &tp)
                    || (checked_form
                        && !crate::keys::checked_i32_cast_off()
                        && Self::is_narrowing_int_store(&src_base, &tp));
                // `@FR-Op-Conv` — `x as text` of a non-text value FORMATS it, as `"{x}"` does,
                // and a formatted text is never null (an absent value renders `null`), so the
                // nullness refusal below has nothing to guard there.
                let formats_as_text =
                    matches!(tp.base(), Type::Text(_)) && !matches!(src_base, Type::Text(_));
                if !self.first_pass
                    && crate::keys::pln25_dn1_enabled()
                    && src_may_be_null
                    && !nullable_cast
                    && !formats_as_text
                    && Self::is_non_null_scalar(&tp)
                {
                    // DN5 — the nullness dimension: a possibly-null value cast to a non-null
                    // scalar.  (Heap targets stay nullable, so `null as SomeStruct` is legal
                    // and never reaches here — `is_non_null_scalar` is scalar-only.)
                    if matches!(ctp, Type::Null) {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "cannot cast `null` to the non-null `{tps}` — cast to `{tps}?` \
                             (a typed null), or use a real value",
                        );
                    } else {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "cannot cast a possibly-null `{}` to the non-null `{tps}` — it may \
                             be null; use `as {tps}?` for a checked cast (value or null), or \
                             discharge first with `?` (the type's default) or `?? <default>`",
                            ctp.source_name(&self.data),
                        );
                    }
                    // Keep `tp` (the non-null target) as the result to bound the cascade.
                } else if narrowing {
                    // @PLN25 DN4 (F5 cutover — UNCONDITIONAL, no opt-out): a narrowing cast
                    // whose value is NOT provably in range is a fit violation, exactly like
                    // DN5's nullness dimension (its sibling, also unconditional). The old
                    // `LOFT_NO_DN4` escape reverted to a SILENT 8-byte width-tag
                    // (`400 as u8 == 400`) — the very truncation the model eliminates — so it
                    // is retired. `as τ` errors (use `as τ?`); `as τ?` is the checked cast.
                    // `@FR-I-Narrow-U32` — `as u32` is the same guarded narrowing as the
                    // implicit one: 0 where the value does not fit.
                    if !self.first_pass
                        && !nullable_cast
                        && !self.lexer.peek_token("??")
                        && !self.int_value_fits(code, &tp)
                        && self.narrow_into_u32_with_default(code, &tp)
                    {
                    } else if !self.first_pass && !self.int_value_fits(code, &tp) {
                        // A bare `e as N` immediately left of `??` is a CHECKED cast: the
                        // `??` supplies the out-of-range fallback, so treat it like `e as N?`
                        // rather than rejecting it (the diagnostic already advertised `?? d`).
                        let coalesced = !nullable_cast && self.lexer.peek_token("??");
                        if nullable_cast || coalesced {
                            // Remember the narrow target so the discharging `??` types its
                            // result as `N` (build_null_coalesce_default); the cast BLOCK
                            // itself stays `integer` to keep the null sentinel at full width.
                            //
                            // Armed only when that `??` is the very next token: a cast that
                            // ends its operand (`D { w: n as u8?, v: n ?? 7 }`, or the end of
                            // a statement) has no discharge, and a target left armed was taken
                            // by the next unrelated `??`, which then refused its own store
                            // with the `?? <value>` cure it was written with (loft#1791).
                            self.dn4_checked_narrow =
                                self.lexer.peek_token("??").then(|| tp.clone());
                            tp = self.dn4_checked_cast(code, &tp, &src_base);
                        } else {
                            // Each cure has to compile where the cast stands (loft#1804): the
                            // `??` directly after the cast is what arms the fallback, so it
                            // is spelled `as τ ?? <value>`; loft does not narrow after an
                            // `if` test, so none is offered; and a mask is named only when
                            // one fits the range.
                            // The target is rendered, not echoed: `tps` is the one identifier
                            // the author typed, which for `as integer limit(0, 10)` is
                            // `integer`, and `integer?` is no cure for that cast.
                            let dst = self.int_type_name(&tp);
                            let mask = Self::narrowing_mask(&tp, self.data.width32())
                                .map_or(String::new(), |m| {
                                    format!(", or mask it first, `(<value> & {m}) as {dst}`")
                                });
                            diagnostic!(
                                self.lexer,
                                Level::Error,
                                "narrowing cast from {} to {dst} may not fit at runtime; \
                                 use `{dst}?` for a checked cast (value or null), give it a \
                                 fallback with `as {dst} ?? <value>`{mask}",
                                self.int_type_name(&src_base),
                            );
                        }
                    }
                    // else: in range, or DN4 off — accept as a width-tag (value
                    // stays in the 8-byte slot), the pre-DN4 behaviour.
                } else {
                    // @PLN102 arc-E E2 (B) — a float→integer cast of a STATICALLY
                    // out-of-range constant is a compile error, mirroring the
                    // narrowing-int DN4 rule above. The bare cast ASSERTS the value
                    // fits; a constant the developer can see does not fit is a bug,
                    // not a null. The checked forms (`as τ?`, `?? d`) stay the
                    // sanctioned escape — they yield the null sentinel / fallback —
                    // so gate on neither being present. Dynamic floats stay @C80-null
                    // at runtime, unchanged. The range mirrors `cast_int_from_single`
                    // /`cast_int_from_float` in fill.rs: NaN or outside [-2^63, 2^63).
                    if !self.first_pass
                        && !nullable_cast
                        && matches!(tp.base(), Type::Integer(_))
                        && !self.lexer.peek_token("??")
                    {
                        let cf = match crate::const_eval::const_eval(code.unspan(), &self.data) {
                            Some(Value::Float(f)) => Some(f),
                            Some(Value::Single(f)) => Some(f64::from(f)),
                            _ => None,
                        };
                        if let Some(f) = cf
                            && (f.is_nan()
                                || !(-9_223_372_036_854_775_808.0_f64
                                    ..9_223_372_036_854_775_808.0_f64)
                                    .contains(&f))
                        {
                            diagnostic!(
                                self.lexer,
                                Level::Error,
                                code = "cast-constant-out-of-range",
                                "the constant {f} is out of range for `{tps}` — a bare cast \
                                 asserts the value fits",
                            );
                            // @PLN131 — the ALWAYS-sound fix leads, and the better idiom does
                            // not. `as τ?` makes the expression nullable, which a target
                            // declared non-null rejects — and the parser cannot see that
                            // target, because applying the fix changes what pass 1 INFERS,
                            // so only a re-parse knows. Ranking is on soundness first and
                            // teaching only as a tiebreak between fixes that both hold.
                            self.lexer.fix_last(crate::diagnostics::Fix {
                                kind: crate::diagnostics::FixKind::Conditional,
                                title: "give the cast a fallback: `?? <default>`".to_string(),
                                condition: Some(format!(
                                    "`<default>` is the right value when {f} does not fit \
                                     `{tps}`"
                                )),
                                edit: None,
                                concept: "null coalescing",
                                concept_ref: "@F2",
                            });
                            self.lexer.fix_last(crate::diagnostics::Fix {
                                kind: crate::diagnostics::FixKind::Conditional,
                                title: "make the cast checked".to_string(),
                                condition: Some(
                                    "the result may be nullable here — if the target is \
                                     declared non-null (`x: \u{3c4}`), widen it or take the \
                                     fix above instead"
                                        .to_string(),
                                ),
                                edit: Some(crate::diagnostics::Edit {
                                    line: type_end.0,
                                    col: type_end.1,
                                    len: 0,
                                    text: "?".to_string(),
                                }),
                                concept: "checked cast",
                                concept_ref: "@F5",
                            });
                        }
                    }
                    // @PLN99 Arc C — clear the owned-conversion signal, then let `convert`
                    // set it iff it dispatches an allocating user conversion (`fn OpConvTFromS`).
                    self.conv_owned_result = None;
                    // @PLN102 — a nullable SCALAR source (`float?`/`single?`/`integer?`) casts by its
                    // BASE: the null rides in-band (NaN is the float null, @C90; the reserved sentinel
                    // for integers) and the cast op propagates it (`NaN as integer` = null), so the
                    // per-type `OpCast` is keyed on the base, not the `Optional`. Peel it here so the
                    // checked `float? as integer?` resolves instead of reporting "Unknown cast"; the
                    // result re-wraps `τ?` below (nullable_cast). A BARE `float? as integer` never
                    // reaches this arm — DN5 rejects it above — so this only enables the checked form.
                    let cast_src: &Type = if src_may_be_null && Self::is_non_null_scalar(&src_base)
                    {
                        &src_base
                    } else {
                        ctp
                    };
                    // An explicit cast is not an implicit store: `convert` serves both, and
                    // the widened `integer` -> `i32` test (loft#931) must not fire on the
                    // cast this diagnostic prescribes as its own cure.
                    let outer_cast = self.in_explicit_cast;
                    self.in_explicit_cast = true;
                    cast_operand = code.unspan().clone();
                    cast_subject = match code.unspan() {
                        Value::Var(v) => Some(*v),
                        _ => None,
                    };
                    cast_literal = match code.unspan() {
                        Value::Text(s) => Some(s.clone()),
                        _ => None,
                    };
                    // `@FR-Op-Conv` — `x as text` is `"{x}"` for every value that is not
                    // already a text (owner, @PLN236 C6); a text casts as itself below.
                    let as_text = matches!(tp.base(), Type::Text(_))
                        && !matches!(ctp.base(), Type::Text(_))
                        && !ctp.is_unknown()
                        && !matches!(ctp.base(), Type::Never | Type::Null);
                    // `@FR-I-Cursor` (L4) — `x as iterator<T>`: a cursor over what a `for` walks.
                    let cursor = self.cursor_cast(code, cast_src, &mut tp);
                    let by_operator = if cursor.is_some() {
                        // Made, or refused with its own message: nothing more to say.
                        Some(true)
                    } else if as_text {
                        let formatted = self.format_as_text(code, ctp);
                        self.conv_owned_result = Some(formatted);
                        Some(true)
                    } else {
                        self.operator_conversion(code, cast_src, &tp)
                    };
                    let asked = std::mem::replace(&mut self.enum_number_asked, true);
                    let converted = by_operator == Some(true)
                        || self.convert(code, cast_src, &tp)
                        || self.cast(code, cast_src, &tp, checked_form);
                    self.enum_number_asked = asked;
                    if !converted && by_operator == Some(false) && !self.first_pass {
                        let t = tp.base().source_name(&self.data);
                        let f = cast_src.base().source_name(&self.data);
                        let name = self.data.conversion_name(tp.base()).unwrap_or_default();
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "`{f}` has a method `to_{name}`, but `as {t}` reaches only one written \
                             with `operator`: declare it `operator to_{name}(self: {f}) -> {t}`"
                        );
                    }
                    self.in_explicit_cast = outer_cast;
                    if !converted {
                        // `@C131` — two variants of one enum: the value is known to be the first,
                        // so the cast provably misses.
                        let variant_parent = |tp: &Type| match tp.peel_link().base() {
                            Type::Reference(d, _)
                                if self.data.def_type(*d) == crate::data::DefType::EnumValue =>
                            {
                                Some(self.data.def(*d).parent())
                            }
                            _ => None,
                        };
                        // A GENERIC enum's variant has no type of its own (LOFT_DATA.md § record
                        // update): `as P` names the template's variant, which no instance's value
                        // is, so the cast can never be written — the cure is the `match`.
                        let generic_variant = match tp.peel_link().base() {
                            Type::Reference(d, _)
                                if self.data.def_type(*d) == crate::data::DefType::EnumValue
                                    && self.data.is_template_part(*d) =>
                            {
                                Some(self.data.def(self.data.def(*d).parent()).name().to_string())
                            }
                            _ => None,
                        };
                        if let Some(enum_name) = generic_variant {
                            cast_has_no_target = true;
                            diagnostic!(
                                self.lexer,
                                Level::Error,
                                "`{tps}` is a variant of the generic enum `{enum_name}`, which has no \
                                 type of its own, so `as {tps}` cannot name it — `match` on the value \
                                 and use the variant's fields (`{tps} {{ … }} => …`)"
                            );
                        } else if let (Some(a), Some(b)) =
                            (variant_parent(ctp), variant_parent(&tp))
                            && a == b
                        {
                            diagnostic!(
                                self.lexer,
                                Level::Error,
                                "a `{}` is never a `{tps}` — this value is known to be the other \
                                 variant, so the cast cannot succeed",
                                &ctp.source_name(&self.data),
                            );
                        } else if by_operator != Some(false) {
                            // An unmarked `to_<t>` was named above (`@FR-Op-Mark`); this is the
                            // refusal for a type with nothing to convert by.
                            diagnostic!(
                                self.lexer,
                                Level::Error,
                                "Unknown cast from {} to {}",
                                &ctp.source_name(&self.data),
                                // The parsed type, arguments included (`iterator<text>`), where
                                // `tps` is only its first identifier.
                                &tp.source_name(&self.data),
                            );
                        }
                    }
                }
                // Post-2c: remember the cast target alias so `f += x as i32`
                // can narrow the file-serialisation width.  Only stored when
                // the alias carries a `size(N)` annotation; otherwise
                // `u32::MAX` = "no alias info".
                let alias_nr = self.data.def_nr(&tps);
                if alias_nr != u32::MAX && self.data.forced_size(alias_nr).is_some() {
                    self.last_cast_alias = alias_nr;
                }
                let mut rt = if cast_has_no_target { Type::Never } else { tp };
                // @PLN25 — `as τ?` yields `Optional<τ>`: the checked form's domain includes
                // null, so downstream sees a nullable and `(N-Store)` keeps the hole closed
                // (a later `z: τ = (e as τ?)` still requires a discharge).  `base()` guards
                // against a double-wrap from `dn4_checked_cast`.
                if (nullable_cast || self.dn4_checked_narrow.is_some())
                    && crate::keys::pln25_dn1_enabled()
                    && Self::is_non_null_scalar(rt.base())
                {
                    rt = Type::optional(rt.base().clone());
                }
                // A text→numeric PARSE is fit-failing: unparseable input yields the null sentinel
                // at runtime (@C80, no trap). Two regimes:
                //  · @PLN25 DN3 (default / OFF): the result auto-TYPES `τ?` (`s as integer` is
                //    `integer?`; discharge with `?? d` or a `τ?` slot).
                //  · @FR-N-Cast — a bare `as τ` ASSERTS the value fits; a parse cannot be
                //    asserted, which is @FR-N-Parse folded in: `text as τ` is refused bare and
                //    written `as τ?`, the checked form (N-Cast?, lowered by `implicit_checked_narrow`'s
                //    explicit twin below).
                //  · @PLN102 Phase 4 (N-Cast, LOFT_NULLFLOW): a cast `as τ` is an ASSERTION, and a
                //    parse can't be proven, so a BARE `text as τ` is a compile error directing to
                //    the checked `as τ?` (value or null) or the assert-or-default `as τ ?? d`. A
                //    `?? d` immediately after IS that form — allowed, and typed `τ?` so the `??`
                //    discharges it (mirrors the DN4 narrowing `coalesced` rule above).
                // `@FR-D-Enum` — `text as T` asserts the parse produces a T; a field it can leave
                // without a value (an enum with no default) makes that unprovable, so the
                // asserting cast is refused and the checked `as T?` named — it answers null.
                if !self.first_pass
                    && !nullable_cast
                    && !self.lexer.peek_token("??")
                    && matches!(ctp.base(), Type::Text(_))
                    && matches!(
                        rt.base(),
                        Type::Reference(_, _) | Type::Enum(_, true, _) | Type::Vector(_, _)
                    )
                    && let Some(reason) = self.data.parse_unfillable(&rt)
                {
                    let t = rt.base().source_name(&self.data);
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        code = "text-parse-may-leave-a-field-unfilled",
                        "`as {t}` asserts the text fills every field, and it cannot: {reason}; \
                         or cast with `as {t}?`, which answers null when the text leaves such a \
                         field out"
                    );
                    self.lexer.fix_last(crate::diagnostics::Fix {
                        kind: crate::diagnostics::FixKind::Conditional,
                        title: "make the cast checked".to_string(),
                        condition: Some(
                            "a text that leaves the field out is an expected input — the result \
                             is then nullable, so a non-null target needs a discharge"
                                .to_string(),
                        ),
                        edit: Some(crate::diagnostics::Edit {
                            line: type_end.0,
                            col: type_end.1,
                            len: 0,
                            text: "?".to_string(),
                        }),
                        concept: "checked cast",
                        concept_ref: "@F5",
                    });
                }
                if !nullable_cast
                    && crate::keys::pln25_dn1_enabled()
                    && matches!(ctp, Type::Text(_))
                    && matches!(rt.base(), Type::Integer(_) | Type::Float | Type::Single)
                {
                    if crate::keys::ncast_asserts() && !self.lexer.peek_token("??") {
                        if !self.first_pass {
                            diagnostic!(
                                self.lexer,
                                Level::Error,
                                code = "text-parse-may-fail",
                                "a text parse `as {tps}` may fail, and a bare cast asserts \
                                 it cannot",
                            );
                            // @PLN131 — three ways out, ranked on SOUNDNESS first. The two
                            // discharging forms hold wherever this diagnostic fires,
                            // measured in both shapes; the checked cast does not, because
                            // `as τ?` makes the expression nullable and a target declared
                            // non-null rejects that. The parser cannot see the target —
                            // applying the fix changes what pass 1 INFERS, so only a
                            // re-parse knows — which is why it ships as a condition the
                            // author can check in a second rather than as a rewrite that
                            // works three times in four.
                            self.lexer.fix_last(crate::diagnostics::Fix {
                                kind: crate::diagnostics::FixKind::Conditional,
                                title: "give the parse a fallback: `?? <default>`".to_string(),
                                condition: Some(
                                    "`<default>` is the right value when the text does not \
                                     parse"
                                        .to_string(),
                                ),
                                edit: None,
                                concept: "null coalescing",
                                concept_ref: "@F2",
                            });
                            self.lexer.fix_last(crate::diagnostics::Fix {
                                kind: crate::diagnostics::FixKind::Conditional,
                                title: format!("fall back to the type's default: `(… as {tps}?)?`"),
                                condition: Some(format!(
                                    "an unparseable text becoming the `{tps}` default is the \
                                     result you want"
                                )),
                                edit: None,
                                concept: "default fallback",
                                concept_ref: "@F96",
                            });
                            self.lexer.fix_last(crate::diagnostics::Fix {
                                kind: crate::diagnostics::FixKind::Conditional,
                                title: "make the cast checked".to_string(),
                                condition: Some(
                                    "the result may be nullable here — if the target is \
                                     declared non-null (`x: \u{3c4}`), widen it or take one of \
                                     the fixes above instead"
                                        .to_string(),
                                ),
                                edit: Some(crate::diagnostics::Edit {
                                    line: type_end.0,
                                    col: type_end.1,
                                    len: 0,
                                    text: "?".to_string(),
                                }),
                                concept: "checked cast",
                                concept_ref: "@F5",
                            });
                        }
                        // Keep `rt` non-null (the asserted target) to bound the cascade.
                    } else {
                        rt = Type::optional(rt.base().clone());
                    }
                }
                if let Some(owned) = self.conv_owned_result.take() {
                    // @PLN99 Arc C — an allocating user conversion produced a FRESH owned
                    // store.  Use the conversion fn's real return type (Owned deps) and do
                    // NOT graft the source's deps: the result is not a view of the source, so
                    // grafting would mark it a borrow and leak the new store at scope end.
                    rt = owned;
                } else {
                    for d in ctp.depend() {
                        rt = rt.depending(d);
                    }
                }
                // @C131, the text half — a text parsed `as E` for a plain enum.  A literal that
                // names no variant is a provable miss and is refused; otherwise a text that names
                // none answers E's DEFAULT, its first-declared variant (`@FR-D-Enum`), never null,
                // and the cast WARNS unless it is checked: `as E?` (null on a miss) or a `??`
                // straight after it, which discharges the checked form.
                if let Type::Enum(e_nr, false, _) = rt.base().clone()
                    && matches!(ctp.peel_link().base(), Type::Text(_))
                    && !nullable_cast
                {
                    let en = rt.source_name(&self.data);
                    if let Some(lit) = &cast_literal {
                        if self.data.variant_attr(e_nr, lit.as_str()).is_none() && !self.first_pass
                        {
                            diagnostic!(
                                self.lexer,
                                Level::Error,
                                "\"{lit}\" names no variant of `{en}` — the cast cannot succeed",
                            );
                        }
                    } else if !self.lexer.peek_token("??") {
                        if !self.first_pass {
                            let first = self.data.attr_name(e_nr, 0);
                            diagnostic!(
                                self.lexer,
                                Level::Warning,
                                code = "enum-parse-default",
                                "`as {en}` answers `{first}`, the first variant, when the text \
                                 names no variant of `{en}`",
                            );
                            self.lexer.fix_last(crate::diagnostics::Fix {
                                kind: crate::diagnostics::FixKind::Conditional,
                                title: "give the parse a fallback: `?? <variant>`".to_string(),
                                condition: Some(format!(
                                    "another variant than `{first}` is the right answer for a text \
                                     that names none"
                                )),
                                edit: None,
                                concept: "null coalescing",
                                concept_ref: "@F2",
                            });
                            self.lexer.fix_last(crate::diagnostics::Fix {
                                kind: crate::diagnostics::FixKind::Conditional,
                                title: "make the cast checked".to_string(),
                                condition: Some(
                                    "the result is then null on a miss, and every use of it must \
                                     handle that"
                                        .to_string(),
                                ),
                                edit: Some(crate::diagnostics::Edit {
                                    line: type_end.0,
                                    col: type_end.1,
                                    len: 0,
                                    text: "?".to_string(),
                                }),
                                concept: "checked cast",
                                concept_ref: "@F5",
                            });
                        }
                        let mut defaulted = Type::optional(rt.clone());
                        self.expr_not_null = false;
                        self.handle_default_fallback(var_tp, code, &mut defaulted);
                        rt = defaulted;
                    }
                }
                // @C131 — `as V?` is the CHECKED variant cast: null on a miss, so its type is
                // `V?`, and a non-null destination needs a discharge — typed `V`, a non-null `V`
                // would hold null and a record update would take it as a present base.
                if nullable_cast
                    && !matches!(rt, Type::Optional(_))
                    && self.variant_cast_disc(ctp, &rt).is_some()
                {
                    rt = Type::optional(rt.clone());
                }
                // @C131 — an enum value cast to one of its variants (`s as Circle`).  Where the
                // miss is provable the cast is refused (a known `Rect` has no `as Circle`, above);
                // where it is not, a miss answers the variant with every field at its default
                // (`@FR-D-Rec`) — never null, so the result stays non-null — and the cast WARNS,
                // as a division by a constant zero does, unless it is checked directly: inside
                // `if s is Circle { … }`, or spelled `as Circle?` for null on a miss.
                if !nullable_cast && let Some(disc) = self.variant_cast_disc(ctp, &rt) {
                    let proven = self.variant_proven.iter().any(|(s, discs)| {
                        discs.as_slice() == [disc]
                            && crate::data::same_read_place(&self.data, s, &cast_operand)
                    });
                    let no_default = if proven {
                        None
                    } else {
                        self.data.has_default(&rt).err()
                    };
                    if let Some(reason) = no_default {
                        // No default to answer a miss with: the cast cannot keep its promise, so
                        // it is refused and the two spellings that need no default are named.
                        if !self.first_pass {
                            let vn = rt.source_name(&self.data);
                            diagnostic!(
                                self.lexer,
                                Level::Error,
                                "`as {vn}` needs a default `{vn}` for a value holding another \
                                 variant, but {reason} — check the variant first (`if … is {vn} \
                                 {{ … }}`), or write `as {vn}?` for null on a miss",
                            );
                        }
                    } else if !proven {
                        if !self.first_pass {
                            let vn = rt.source_name(&self.data);
                            let subject = cast_subject.map_or_else(
                                || "the value".to_string(),
                                |v| self.vars.name(v).to_string(),
                            );
                            diagnostic!(
                                self.lexer,
                                Level::Warning,
                                code = "variant-cast-default",
                                "`as {vn}` answers a `{vn}` with every field at its default when {subject} \
                                 holds another variant",
                            );
                            self.lexer.fix_last(crate::diagnostics::Fix {
                                kind: crate::diagnostics::FixKind::Conditional,
                                title: format!("check the variant first: `if {subject} is {vn} {{ … }}`"),
                                condition: Some(format!(
                                    "the other variants need a path of their own rather than a default `{vn}`"
                                )),
                                edit: None,
                                concept: "is variant check",
                                concept_ref: "@F30",
                            });
                            self.lexer.fix_last(crate::diagnostics::Fix {
                                kind: crate::diagnostics::FixKind::Conditional,
                                title: "make the cast checked".to_string(),
                                condition: Some(
                                    "the result is then null on a miss, and every use of it must \
                                     handle that"
                                        .to_string(),
                                ),
                                edit: Some(crate::diagnostics::Edit {
                                    line: type_end.0,
                                    col: type_end.1,
                                    len: 0,
                                    text: "?".to_string(),
                                }),
                                concept: "checked cast",
                                concept_ref: "@F5",
                            });
                        }
                        // A VARIABLE subject lowers to `if s is V { s as V } else { (s as V?)? }`:
                        // the hit is a plain bind of the proven cast, which COPIES the local
                        // (`@FR-B-Copy`), and only a miss builds the default.  Through the `?`
                        // discharge alone the subject is hoisted into a temp that VIEWS it, so
                        // `bl = e as Block; bl.n = 9` wrote through to `e`.  A projection subject
                        // (`v[i] as V`) keeps that path: a struct projection IS a view
                        // (`@FR-B-View`), and writing through it reaches the element.
                        let spelled = cast_subject.and_then(|v| {
                            let n = self.vars.name(v).to_string();
                            (self
                                .vars
                                .var(crate::variables::VarName::new(&n, self.vars.name_kind(v)))
                                == v)
                                .then_some(n)
                        });
                        if let Some(n) = spelled {
                            let vn = rt.source_name(&self.data);
                            let (lowered, lowered_tp) = self.subparse_default(
                                &format!(
                                    "if {n} is {vn} {{ {n} as {vn} }} else {{ ({n} as {vn}?)? }}"
                                ),
                                &rt,
                            );
                            *code = lowered;
                            rt = lowered_tp;
                        } else {
                            let mut defaulted = Type::optional(rt.clone());
                            self.expr_not_null = false;
                            self.handle_default_fallback(var_tp, code, &mut defaulted);
                            rt = defaulted;
                        }
                    }
                }
                // #254: set the current type and fall through to `None` rather
                // than returning — `as` sits at the top precedence level, so
                // letting the Pratt loop continue lets a chained cast
                // (`x as integer as float`) parse left-associatively instead of
                // stranding the second `as` against an expected `;`.
                *ctp = rt;
            } else if self.lexer.peek_token("(") {
                self.parse_tuple_cast(code, ctp);
            } else {
                diagnostic!(self.lexer, Level::Error, "Expect type after as");
            }
        } else if operator == "or" || operator == "||" {
            self.expr_not_null = false;
            self.boolean_operator(code, ctp, precedence, true);
            *ctp = Type::Boolean;
        } else if operator == "and" || operator == "&&" {
            self.expr_not_null = false;
            self.boolean_operator(code, ctp, precedence, false);
            *ctp = Type::Boolean;
        } else if operator == "=="
            || operator == "!="
            || operator == "<"
            || operator == "<="
            || operator == ">"
            || operator == ">="
        {
            let lhs_not_null = self.expr_not_null;
            let lhs_not_null_name = self.expr_not_null_name.clone();
            // Same @PLN102 case-E soundness gate as the `??` lint: the operand type is
            // the authority.  An `Optional` LHS can be null (a fault op nulled a
            // not-null input), so the `== null` check is NOT always-constant.
            let lhs_nullable = matches!(ctp, Type::Optional(_));
            self.expr_not_null = false;
            let mut second_code = Value::Null;
            let tp = parent_tp.clone();
            // The right operand is a VALUE of its own, never a destination inside the left
            // one: a vector literal given the left operand's deps as its parent built its
            // elements into a store it never created (`a == [1, 2]`, an ICE).
            *parent_tp = match ctp.base() {
                Type::Vector(elem, _) => Type::Vector(elem.clone(), crate::data::Deps::none()),
                _ => ctp.clone(),
            };
            let second_pos = *self.lexer.peek_pos();
            let is_eq = operator == "==" || operator == "!=";
            let left_amp = self.eq_amp_left.take();
            let outer_rhs = std::mem::replace(
                &mut self.eq_rhs_at,
                is_eq.then_some((second_pos.line, second_pos.pos)),
            );
            let wide = self.wide_operand_expected(ctp);
            let outer_expected = wide.map(|w| std::mem::replace(&mut self.expected, w));
            let rhs_bracket = self.lexer.peek_token("[");
            let around = self.stands_in(IN_JOIN);
            let mut second_type =
                self.parse_operators(var_tp, &mut second_code, parent_tp, precedence + 1);
            self.stands_again(around);
            if let Some(e) = outer_expected {
                self.expected = e;
            }
            // `@FR-E-Eq` — `v == []`: an empty literal names no element type, so it takes the
            // vector it is compared with, as an empty `if` arm takes its sibling's (loft#2407).
            if is_eq
                && rhs_bracket
                && matches!(ctp.base(), Type::Vector(..))
                && match second_code.unspan() {
                    Value::Null => true,
                    Value::Insert(items) => matches!(items.as_slice(), [Value::Null]),
                    _ => false,
                }
            {
                second_code = self.empty_vector_value(ctp);
                second_type = ctp.without_deps();
            }
            self.eq_rhs_at = outer_rhs;
            self.known_var_or_type(&second_code, &second_pos);
            self.warn_ordering_of_a_nullable(operator, ctp, &second_type, op_pos);
            self.note_compared_twice(code, &second_code, &second_pos);
            let right_amp = self.amp_identity.take().and_then(|amp| {
                let end = self.lexer.peek_pos();
                if amp.start == (second_pos.line, second_pos.pos) && amp.end == (end.line, end.pos)
                {
                    Some(amp)
                } else {
                    self.refuse_amp_operand();
                    None
                }
            });
            if is_eq && (left_amp.is_some() || right_amp.is_some()) {
                self.identity_compare(
                    code,
                    operator,
                    second_code,
                    [ctp, &second_type],
                    [left_amp, right_amp],
                );
                *ctp = Type::Boolean;
                *parent_tp = tp;
                return None;
            }
            if !self.first_pass && (operator == "==" || operator == "!=") {
                if second_type == Type::Null
                    && lhs_not_null
                    && !lhs_nullable
                    && !self.call_declares_nullable(code)
                {
                    let always = if operator == "==" { "false" } else { "true" };
                    diagnostic!(
                        self.lexer,
                        Level::Warning,
                        code = "redundant-null-check",
                        "Redundant null check — '{lhs_not_null_name}' is 'not null', so this is {always} unless a null reached the slot anyway (an overflow, a NaN, or an out-of-range read)",
                    );
                    // CONDITIONAL, not mechanical.  A non-null slot CAN observably hold null:
                    // @C85 writes the reserved sentinel there on an integer
                    // overflow (and names a `float` holding `NaN` as the parallel), and @C80
                    // answers an out-of-range read with null while the index expression stays
                    // typed non-null.  So `s.a == null` on a non-null `integer` field is TRUE
                    // after `s.a = big * big`, and deleting it removes the one test that
                    // catches that (loft#1297).
                    self.lexer.fix_last(crate::diagnostics::Fix {
                        kind: crate::diagnostics::FixKind::Conditional,
                        title: "delete the check".to_string(),
                        condition: Some(
                            "no overflow, NaN or out-of-range read can have reached this slot"
                                .to_string(),
                        ),
                        edit: None,
                        concept: "nullable values",
                        concept_ref: "@F1",
                    });
                    self.lexer.fix_last(crate::diagnostics::Fix {
                        kind: crate::diagnostics::FixKind::Conditional,
                        title: "compare the VALUE instead (`x == 0`)".to_string(),
                        condition: Some(
                            "you meant to test what the value IS, not whether it is present"
                                .to_string(),
                        ),
                        edit: None,
                        concept: "nullable values",
                        concept_ref: "@F1",
                    });
                } else if *ctp == Type::Null
                    && self.expr_not_null
                    && !matches!(second_type, Type::Optional(_))
                    && !self.call_declares_nullable(&second_code)
                {
                    let always = if operator == "==" { "false" } else { "true" };
                    diagnostic!(
                        self.lexer,
                        Level::Warning,
                        code = "redundant-null-check",
                        "Redundant null check — '{}' is 'not null', so this is {always} unless a null reached the slot anyway (an overflow, a NaN, or an out-of-range read)",
                        self.expr_not_null_name,
                    );
                    // Conditional for the reason the mirrored arm above gives (loft#1297).
                    self.lexer.fix_last(crate::diagnostics::Fix {
                        kind: crate::diagnostics::FixKind::Conditional,
                        title: "delete the check".to_string(),
                        condition: Some(
                            "no overflow, NaN or out-of-range read can have reached this slot"
                                .to_string(),
                        ),
                        edit: None,
                        concept: "nullable values",
                        concept_ref: "@F1",
                    });
                    self.lexer.fix_last(crate::diagnostics::Fix {
                        kind: crate::diagnostics::FixKind::Conditional,
                        title: "compare the VALUE instead (`x == 0`)".to_string(),
                        condition: Some(
                            "you meant to test what the value IS, not whether it is present"
                                .to_string(),
                        ),
                        edit: None,
                        concept: "nullable values",
                        concept_ref: "@F1",
                    });
                }
            }
            self.expr_not_null = false;
            // Match on the BASE type so a nullable vector (`vector<u8>? == null`, e.g.
            // a `read_bytes`/`list_dir` result — @PLN102 H4) is caught, not only a bare
            // `Type::Vector` — the same @PLN99 A5 gap the ref/enum null cases fixed.
            // loft#917 — every COLLECTION kind, not just `vector`.  A keyed field is the
            // same 4-byte slot and now carries the same absent marker, but `hash<K[k]>? ==
            // null` fell past this test to `OpEqRef` — a DbRef comparison against
            // `DbRef::NULL`, which a slot POINTER can never equal, so it answered false
            // however the field was written.  `is_collection_type` is the shared list.
            // @FR-B-Ref-Uniform — every null-kind gate below reads the operands' SHAPE: a `&τ?`
            // asks the question its `τ?` asks, so the link is peeled once here.  Unpeeled, a
            // `&S?` missed `ref_null` and fell to the generic `==` this block exists to keep it
            // from (@PLN99 A5's always-false compare, through the link), and a `&Shape?` was
            // refused outright.  `Type::Null` is never wrapped, so the null side
            // reads the same either way.
            // Borrowed, not cloned: this runs for every `==` the parser sees.
            fn unlink(tp: &Type) -> &Type {
                let mut t = tp;
                while let Type::RefVar(inner) = t.base() {
                    t = inner;
                }
                t
            }
            let lsh = unlink(ctp);
            let rsh = unlink(&second_type);
            let vec_null = (operator == "==" || operator == "!=")
                && ((Self::is_collection_type(lsh.base()) && *rsh == Type::Null)
                    || (*lsh == Type::Null && Self::is_collection_type(rsh.base())));
            // A float/single null is the NaN sentinel, and NaN compares unequal to
            // everything (including itself), so `f == null` can't go through OpEq —
            // it would always be false.  Test validity instead: convert(float, bool)
            // is `!is_nan` (= non-null), so `== null` is its negation.
            // @PLN25: peel `Optional(τ)` — a `float?`/`single?` shares its base's NaN-sentinel
            // null. Without the peel `float? == null` skipped this validity test and fell to
            // OpEqFloat on the NaN sentinel (NaN != everything) → ALWAYS false (a null read as
            // "present"). `Type::Null` itself is never wrapped, so the Null sides stay bare.
            let float_null = (operator == "==" || operator == "!=")
                && ((matches!(lsh.base(), Type::Float | Type::Single) && *rsh == Type::Null)
                    || (*lsh == Type::Null && matches!(rsh.base(), Type::Float | Type::Single)));
            // A nullable enum variable holds the reference null sentinel
            // (`store_nr==u16::MAX`), exactly like a struct reference.  Its `== null`
            // must test that sentinel via OpEqRef — the default path reads the
            // discriminant (`OpGetEnum`), which derefs the absent record and OOB-crashes.
            // `Optional(<value enum>)` is admitted beside the bare spelling: it is how a
            // nullable enum FIELD and a nullable enum PARAMETER arrive, and leaving it to
            // the generic `==` lowering is what let a field never set — discriminant 0,
            // which the renderer shows as `null` — answer `false` to `== null`.  Widened
            // only for the value enum, because `null_test` answers every shape that
            // passes this gate and returns `None` for the others, and a `None` here
            // leaves the operand in place while retyping it boolean.
            let enum_null = (operator == "==" || operator == "!=")
                && (((matches!(lsh, Type::Enum(_, _, _)) || self.is_value_enum(lsh))
                    && *rsh == Type::Null)
                    || (*lsh == Type::Null
                        && (matches!(rsh, Type::Enum(_, _, _)) || self.is_value_enum(rsh))));
            // @PLN99 A5 — a nullable STRUCT-reference VARIABLE (`s: DT? = null`,
            // typed `Optional(Reference)`) holds the reference null sentinel
            // (`store_nr==u16::MAX`, from OpNullRefSentinel), like a nullable enum variable.
            // Its `== null` must test that sentinel via OpRefIsNull.  Without this case it fell
            // to the generic `==`, which lowered to
            // `OpEqBool(OpConvBoolFromRef(s), OpConvBoolFromNull())` — but OpConvBoolFromRef is
            // `rec != 0` (is-NON-null, 0/1) while OpConvBoolFromNull is the 255 bool sentinel,
            // so the two NEVER compare equal → `s == null` was ALWAYS false (a live `main`
            // bug: `??` and `{s}` saw null but `== null` disagreed).
            // Gate on `Optional`, NOT bare `Reference`: a hash/collection LOOKUP result is a
            // bare `Type::Reference` whose miss is `rec==0` (not the store_nr sentinel) and is
            // handled correctly by the existing path — OpRefIsNull would misread it (p285).
            // INLINE nullable struct fields are `Type::Enum(__nullable<…>)` (enum_null path).
            let opt_ref_l =
                matches!(lsh, Type::Optional(_)) && matches!(lsh.base(), Type::Reference(_, _));
            let opt_ref_r =
                matches!(rsh, Type::Optional(_)) && matches!(rsh.base(), Type::Reference(_, _));
            let ref_null = (operator == "==" || operator == "!=")
                && ((opt_ref_l && *rsh == Type::Null) || (*lsh == Type::Null && opt_ref_r));
            // loft#1065 — a nullable STRUCT-enum (`Shape?`) is the third shape that
            // reaches here, and it was the one with no arm: `s == null` was refused
            // outright ("No matching operator") while the bare `Shape` beside it worked.
            // It is carried as a `DbRef` and holds the same reference sentinel a nullable
            // struct reference does, so it wants the same test.  The `enum_null` comment
            // above sets the precondition for widening a gate here — that `null_test`
            // actually answers the shape — and it now does: its enum arm reads through
            // `base()`, so `Shape?` asks what `Shape` asks.
            //
            // loft#1071 — an INLINE operand (a field, a vector element) is admitted too.
            // It was excluded while its WRITE still emitted a record copy into a
            // four-byte slot, because answering then would have traded a refusal for a
            // silent wrong answer; with the write storing pointer `0` and `null_test`
            // reading `rec == 0` for such a slot, the answer is right and the exclusion
            // would only keep a working shape refused.
            let opt_senum = |tp: &Type| {
                matches!(tp, Type::Optional(_)) && matches!(tp.base(), Type::Enum(_, true, _))
            };
            let opt_senum_l = opt_senum(lsh);
            let opt_senum_r = opt_senum(rsh);
            let senum_null = (operator == "==" || operator == "!=")
                && ((opt_senum_l && *rsh == Type::Null) || (*lsh == Type::Null && opt_senum_r));
            // @FR-T-Absent — a tuple has no `Optional` spelling and no sentinel of its own;
            // its absence IS "every member null", and the rule names `t == null` and `t ?? d`
            // as ONE question answered from one home.  Only `??` had an answer: `t == null`
            // fell past every gate here and was refused outright (*"No matching operator '=='
            // on '(integer?, integer?)' and 'null'"*) for a type whose `??` beside it worked.
            // Matched on `base()`, so the in-flight `(integer, integer)?` an index miss
            // produces asks what the member-nullable spelling asks.
            // Asked through `is_tuple_shape`, so the BOXED spelling is a tuple question too.
            // Named bare, this matched the stack tuple alone: a heap-carrying tuple returned
            // through the `__tuple<…>` record fell past every gate here to the generic `==`,
            // which compared the reference against the null sentinel and so answered by the
            // RECORD's presence — `false` for a buffer that exists holding nothing but nulls,
            // while the stack spelling beside it answered `true` (`tuples.md` D-tup-10).
            let tuple_null = (operator == "==" || operator == "!=")
                && ((Self::is_tuple_shape(&self.data, lsh) && *rsh == Type::Null)
                    || (*lsh == Type::Null && Self::is_tuple_shape(&self.data, rsh)));
            // @PLN102 pre-freeze — a boolean and an integer are NOT comparable with `==`/`!=`.
            // The old path coerced the integer to boolean by "is non-null", so `true == 0` was
            // TRUE and `true == 2` was TRUE (nonsense) — while `bool < int` already errored.
            // Reject `==`/`!=` too, so the whole comparison family is consistent.  (`null` is
            // Type::Null, not Integer, so `bool == null` / `bool? == null` are unaffected.)
            if !self.first_pass
                && matches!(operator, "==" | "!=")
                && ((matches!(ctp.base(), Type::Boolean)
                    && matches!(second_type.base(), Type::Integer(_)))
                    || (matches!(ctp.base(), Type::Integer(_))
                        && matches!(second_type.base(), Type::Boolean)))
            {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "cannot compare a boolean and an integer with `{operator}` — a boolean is \
                     true/false/null, not 0/1; they are different types (convert one explicitly \
                     if that is really what you mean)"
                );
            }
            // `@FR-G-Mono` — the operand is still a TYPE VARIABLE, so which null test it
            // wants is not decidable here.  Inside a template `T?` is
            // `Optional(Reference(<type var>))` and the placeholder is a STRUCT, so
            // `ref_null` below would win and the monomorph would keep `OpRefIsNull` over
            // whatever `T` became — a 12-byte DbRef read out of an 8-byte `integer` slot
            // (an interpreter panic, a native program that does not compile).
            //
            // Stamp the site instead and let `rewrite_generic_type_defaults` re-ask
            // `null_test` once `T` is real, exactly as loft#1016 does for the DEFAULT of
            // the same declaration.  The block's `result` is the operand's type, which
            // substitution rewrites to the concrete one; a nested generic re-marks and
            // stays deferred.
            let tv_null = (operator == "==" || operator == "!=")
                && ((self.is_type_var_operand(ctp) && second_type == Type::Null)
                    || (*ctp == Type::Null && self.is_type_var_operand(&second_type)));
            if tv_null {
                // Marked on BOTH passes, unlike every branch below — they emit ops, which
                // is what needs a resolved second pass, while this only WRAPS the operand.
                //
                // loft#1023: the second pass re-parses in source order, so a call
                // instantiates a generic declared BELOW it before that template's own
                // pass-2 body exists, and the monomorph keeps whatever pass 1 left.  A
                // marker emitted on pass 2 alone was therefore absent from exactly those
                // monomorphs, and the body handed back the raw operand where a boolean
                // belonged: `--native` refused the program and the interpreter read the
                // slot as whatever it held.  Marking on pass 1 too makes the template's
                // body carry the site whichever pass a monomorph is derived from.
                let (n_code, n_tp) = if *ctp == Type::Null {
                    (second_code, second_type.clone())
                } else {
                    (code.clone(), ctp.clone())
                };
                *code = v_block(
                    vec![n_code],
                    n_tp,
                    if operator == "==" {
                        Self::TV_NULLTEST_EQ
                    } else {
                        Self::TV_NULLTEST_NE
                    },
                );
                *ctp = Type::Boolean;
            } else if vec_null || float_null || enum_null || ref_null || senum_null || tuple_null {
                let (n_code, n_tp) = if *ctp == Type::Null {
                    (second_code, second_type.clone())
                } else {
                    (code.clone(), ctp.clone())
                };
                if self.first_pass {
                    // `@FR-N-Guard` reads its proof off the condition on BOTH passes, and pass 1
                    // keeps the type of an inferred local.  The operand alone is the truthy
                    // `if v` to `narrowing_from_condition` — present on the THEN side — which
                    // is `!= null`'s polarity and the opposite of `== null`'s.  Left bare, a
                    // guard `if e == null { return … }` proved nothing after it (a struct-enum
                    // `e == Owned` was refused there) and its null branch proved `e` PRESENT
                    // (`y = f` there typed `y` non-null, then warned on the store).
                    // The negation states the polarity in the shape the negation arm reads.
                    *code = if operator == "==" {
                        self.cl("OpNot", &[n_code])
                    } else {
                        n_code
                    };
                } else if let Some(mut test) = self.null_test(n_code, &n_tp, operator == "!=") {
                    // `@FR-E-Report` — the test owns the null of the place it asks about.
                    Self::silence_tag_test(&mut test, &self.data);
                    *code = test;
                }
                *ctp = Type::Boolean;
            } else if matches!(operator, "<" | "<=" | ">" | ">=")
                && let Some(cmp) =
                    self.operator_compare(&[ctp.clone(), second_type.clone()], operator)
            {
                // `@FR-Op-Order` — before the swap below: `a > b` is `a.compare(b) == Greater`,
                // the LEFT operand's method with both operands in source order (`@FR-Op-Left`),
                // never `b.compare(a)`.
                *ctp = self.order_through_compare(
                    code,
                    operator,
                    cmp,
                    second_code,
                    second_type,
                    ctp.clone(),
                );
            } else if operator == ">" {
                // loft#1151 — the SWAP is a resolution detail; the refusal must still name the
                // operator the author wrote.
                *ctp = self.call_op_as(
                    code,
                    "<",
                    ">",
                    &[second_code, code.clone()],
                    &[second_type, ctp.clone()],
                );
            } else if operator == ">=" {
                *ctp = self.call_op_as(
                    code,
                    "<=",
                    ">=",
                    &[second_code, code.clone()],
                    &[second_type, ctp.clone()],
                );
            } else {
                *ctp = self.call_op(
                    code,
                    operator,
                    &[code.clone(), second_code],
                    &[ctp.clone(), second_type],
                );
                // `@FR-E-Report` — `v[i] == null` owns the null of the read it asks about, wherever
                // the comparison stands: an `if`, a value-`if`, a boolean kept in a local.
                if !self.first_pass && matches!(operator, "==" | "!=") {
                    Self::rewrite_direct_null_test(code, &self.data);
                }
            }
            *parent_tp = tp;
        } else {
            self.expr_not_null = false;
            let mut second_code = Value::Null;
            let second_pos = *self.lexer.peek_pos();
            // Enforces @FR-G-Assoc — this is the ONE place associativity is decided, since
            // the level table (`parser/mod.rs::OPERATORS`) carries precedence only.
            //
            // `**` is RIGHT-associative — `2 ** 3 ** 2` is `2 ** (3 ** 2)` = 512, matching
            // maths and most languages, so the maker never carries a surprise here.  Its RHS
            // therefore parses at the SAME precedence (it recurses into a following `**`),
            // where every other binary operator is left-associative (RHS at `precedence + 1`).
            let rhs_precedence = if operator == "**" {
                precedence
            } else {
                precedence + 1
            };
            let wide = self.wide_operand_expected(ctp);
            let outer_expected = wide.map(|w| std::mem::replace(&mut self.expected, w));
            // `@FR-Op-Order` — the `Ordering` `<=>` answers is no type of its operands: a bare
            // variant starting its right operand is read as its own enum's, and `@FR-Op-EnumNum`
            // judges the pair (a variant of another enum is refused there, naming both).
            let rhs_at = *self.lexer.peek_pos();
            let outer_cmp =
                (operator == "<=>").then(|| self.cmp_rhs_at.replace((rhs_at.line, rhs_at.pos)));
            let around = self.stands_in(IN_JOIN);
            let second_type =
                self.parse_operators(var_tp, &mut second_code, parent_tp, rhs_precedence);
            self.stands_again(around);
            if let Some(o) = outer_cmp {
                self.cmp_rhs_at = o;
            }
            if let Some(e) = outer_expected {
                self.expected = e;
            }
            self.known_var_or_type(&second_code, &second_pos);
            if !self.first_pass
                && (operator == "/" || operator == "%")
                && (matches!(second_code, Value::Int(0)) || matches!(second_code, Value::Long(0)))
            {
                diagnostic!(
                    self.lexer,
                    Level::Warning,
                    code = "divide-by-constant-zero",
                    "{} by constant zero — result is always null",
                    if operator == "/" {
                        "Division"
                    } else {
                        "Modulo"
                    }
                );
                self.lexer.fix_last(crate::diagnostics::Fix {
                    kind: crate::diagnostics::FixKind::Conditional,
                    title: "divide by a value that can be non-zero".to_string(),
                    condition: Some(
                        "the zero is a mistake — a deliberate null is better written as `null`"
                            .to_string(),
                    ),
                    edit: None,
                    concept: "arithmetic safety",
                    concept_ref: "@F38",
                });
            }
            // @FR-N-Arith — non-null integer operands give a non-null result; only a nullable
            // operand (@FR-N-Prop) or a partial op (@FR-N-Div) makes the result nullable.
            // @PLN25 DN3: integer `/` and `%` PRODUCE null at runtime on a zero divisor (the @C80
            // sentinel), so the RESULT types `τ?` UNLESS the divisor is provably non-zero — a
            // constant non-zero literal (`a / 2`) or a var proven non-zero by an `if v != 0` guard
            // (the `divisor_nonzero` narrowing stack). Captured HERE, before `call_op` consumes
            // `second_code`; the `τ?` wrap is applied after the range-narrowing below. DN1-gated.
            // Makes the type carry the null so `(N-Store)` forces `?? d` / a `τ?` slot at the store.
            // @PLN102 Phase 3 (N-Domain) — float / single `/` and `%` also fault on a zero
            // divisor, so they type `τ?` too (like integer `/`). Gated on LOFT_NULLFLOW; the
            // `divisor_provably_nonzero` elision keeps `x / 2.0` non-null. Integer stays default-on.
            // @FR-N-Div and its float twin @FR-N-Domain: `/` and `%` type `τ?` because a zero
            // divisor yields the reserved null; a divisor provably non-zero keeps `τ`.
            let div_nullable = self.div_is_nullable(operator, ctp, &second_code);
            // @PLN102 (N-Prop) Phase 2 — capture operand nullability BEFORE `call_op` consumes
            // the operand types. A nullable operand PROPAGATES through a value-preserving scalar
            // op: the runtime already carries the null sentinel / NaN through (`n+5`, `5-n`,
            // `abs(n)` on a null n all stay null). Gated on LOFT_NULLFLOW; the result is wrapped
            // `τ?` below (beside the div wrap). @C85 stays the complement — non-null operands are
            // untouched here, so overflow of two non-null values still types non-null.
            // @FR-N-Prop: a nullable operand makes the result nullable — null PROPAGATES
            // through a value-preserving scalar op rather than being laundered by it.
            // `@FR-Op-Back` — on a user type, `a ⊕ b` is the left operand's `operator` method
            // (`@FR-Op-Left`), and the form's type is the method's own (`@FR-Op-Result`): no
            // propagation wrap is added to it.
            let user_member = Self::arith_form(operator)
                .and_then(|form| self.operator_member(form, &[ctp.clone(), second_type.clone()]));
            let operand_nullable = user_member.is_none()
                && crate::keys::nprop_enabled()
                && (matches!(*ctp, Type::Optional(_)) || matches!(second_type, Type::Optional(_)));
            // Under the 32-bit regime an integer operation on two 32-bit operands is
            // a 32-bit operation: its result is an `i32`, and a value leaving that range reads
            // null (`OpNarrow32`).  An `i64` operand (or a plain `integer` from a 64-bit file)
            // keeps the operation 64-bit.  Enforces `@FR-W-Op`.
            let regime32 = user_member.is_none()
                && self.data.width32()
                && matches!(
                    operator,
                    "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" | "<<" | ">>"
                )
                && Self::width32_int(ctp)
                && Self::width32_int(&second_type);
            *ctp = if let Some(m) = user_member {
                let form = Self::arith_form(operator).unwrap_or_default();
                self.arith_through_operator(code, form, m, second_code, second_type, ctp.clone())
            } else if operator == "<=>" {
                self.three_way_compare(code, second_code, second_type, ctp.clone())
            } else {
                self.call_op(
                    code,
                    operator,
                    &[code.clone(), second_code],
                    &[ctp.clone(), second_type],
                )
            };
            // `@FR-N-Arith` — the result is the operator's own type: a range the operands prove
            // (`x & 255`, `u8 + u8`) is asked by the narrowing store that needs it
            // (`int_range`), never written into the type, so it does not reach inference.
            let result_spec = match ctp.base() {
                Type::Integer(spec) => Some(*spec),
                _ => None,
            };
            if regime32 && let Some(spec) = result_spec {
                // `& | ^` of two 32-bit values cannot leave the range; the rest can.
                if !matches!(operator, "&" | "|" | "^") {
                    let inner = std::mem::replace(code, Value::Null);
                    *code = self.cl("OpNarrow32", &[inner]);
                }
                let narrow = Type::Integer(crate::narrow::IntegerSpec {
                    not_null: spec.not_null,
                    ..crate::narrow::IntegerSpec::i32()
                });
                *ctp = if matches!(ctp, Type::Optional(_)) {
                    Type::optional(narrow)
                } else {
                    narrow
                };
            }
            *ctp = Self::nullable_result(operator, div_nullable, operand_nullable, ctp.clone());
            // Plan-07 phase 1, step 1.B.1 — wrap binary fault-prone
            // arithmetic ops in `Value::Span` so runtime errors
            // (div-by-zero, narrow overflow, signed-overflow panic
            // from `checked_long!`) can be reported with the
            // operator's source position.  Covers `+ - * / %` plus
            // shifts; comparisons and boolean ops never panic, so
            // they stay unwrapped (saves IR size).
            //
            // Walker discipline: every IR walker that pattern-matches
            // `Value::Call(...)` either calls `unspan()` first or
            // carries a `Value::Span(b)` arm (scopes.rs, intervals.rs,
            // slots.rs, slots_v2.rs, validate.rs, codegen.rs,
            // parser/mod.rs::substitute_type_in_value).
            // @PLN102 arc-E E2 (B) — a shift by a STATICALLY-KNOWN amount
            // outside [0,63] is a compile error.  A runtime null is the
            // FALLBACK for a *dynamic* out-of-range shift (@C80); it is not a
            // cover for a constant the developer can see is wrong.  Dynamic
            // shift amounts still read null at runtime, unchanged.
            // A bare `<<`/`>>` with a statically-out-of-range amount ASSERTS a
            // defined result; there is none, so it is a compile error. The `?? d`
            // fallback (there is no checked-shift form) stays the sanctioned escape
            // — mirroring the cast rule below — so skip the check when a `??`
            // follows. A *dynamic* out-of-range amount still reads null (@C80/@C85).
            if !self.first_pass && matches!(operator, "<<" | ">>") && !self.lexer.peek_token("??") {
                // Fold the shift amount: `const_int` catches `-1` (a `neg(1)`
                // node), `2+3`, a named constant — not just a bare `Int` literal.
                let amt = if let Value::Call(_, args) = code.unspan() {
                    args.get(1).and_then(|a| self.const_int(a))
                } else {
                    None
                };
                if let Some(amt) = amt
                    && !(0..=63).contains(&amt)
                {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        code = "shift-amount-out-of-range",
                        "shift by {amt} is out of the valid range 0..=63 — a constant \
                         out-of-range shift has no defined result",
                    );
                    // @PLN131 — the in-range amount leads, and the teaching rule does NOT
                    // promote `??` over it here: the two are not equally sound.  A constant
                    // out-of-range shift is nearly always a wrong amount, so offering the
                    // escape first would teach an idiom by papering over a bug.
                    self.lexer.fix_last(crate::diagnostics::Fix {
                        kind: crate::diagnostics::FixKind::Conditional,
                        title: "shift by an amount inside `0..=63`".to_string(),
                        condition: Some(format!("{amt} is not the amount you meant")),
                        edit: None,
                        concept: "shift operators",
                        concept_ref: "@F37",
                    });
                    self.lexer.fix_last(crate::diagnostics::Fix {
                        kind: crate::diagnostics::FixKind::Conditional,
                        title: "give the shift a fallback: `?? <default>`".to_string(),
                        condition: Some(format!(
                            "shifting by {amt} is deliberate and `<default>` is the right \
                             result when it has none"
                        )),
                        edit: None,
                        concept: "null coalescing",
                        concept_ref: "@F2",
                    });
                }
            }
            if !self.first_pass && matches!(operator, "+" | "-" | "*" | "/" | "%" | "<<" | ">>") {
                let inner = std::mem::replace(code, Value::Null);
                *code = Value::with_span(*op_pos, inner);
            }
            // The result of a binary arithmetic op is a *computed value*, not
            // a `not null` field read — `/` and `%` can yield null on
            // divide-by-zero, and parsing the RHS just above re-set
            // `expr_not_null` to reflect the RHS operand's field-nullness
            // (e.g. `len(v) / set.stride` where `stride` is `not null`).
            // Clear it so `a / b ?? default` is NOT flagged "Redundant null
            // coalescing" — companion to the vector-index clear in
            // `fields.rs` (a `??` after a fault-prone op is a real defense).
            self.expr_not_null = false;
            self.expr_not_null_name.clear();
        }
        None
    }

    /// Is `tp` an integer that fits 32 bits by its declaration
    /// ([`crate::narrow::IntegerSpec::is_width32`]), nullable or not?
    pub(crate) fn width32_int(tp: &Type) -> bool {
        matches!(tp.base(), Type::Integer(spec) if spec.is_width32())
    }

    /// A `&<operand>` recorded as a possible side of `&a == &b` that turned out to be part of
    /// a wider operand (`x + &a == y`, `&a + 1 == y`): the sub-expression `&` the binding rule
    /// refuses.
    pub(crate) fn refuse_amp_operand(&mut self) {
        if !self.first_pass {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`&` is not a general operator — it binds a reference only as the whole \
                 right-hand side of an assignment (`a = &b`), and asks identity only as a whole \
                 side of `&a == &b`; do not use `&` in an argument or sub-expression"
            );
        }
    }

    /// `&a == &b` / `&a != &b` — `@FR-E-Eq`, @C91: whether both names are ONE record, which
    /// `==` never asks (it compares content).  Both sides must be `&<place>` of one heap type;
    /// `&` on one side only asks nothing and is refused with both spellings.
    fn identity_compare(
        &mut self,
        code: &mut Value,
        operator: &str,
        second_code: Value,
        types: [&Type; 2],
        amps: [Option<super::AmpIdentity>; 2],
    ) {
        let lowered = self.cl(
            if operator == "==" {
                "OpEqRef"
            } else {
                "OpNeRef"
            },
            &[code.clone(), second_code],
        );
        *code = lowered;
        if self.first_pass {
            return;
        }
        let [Some(left), Some(right)] = amps else {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`&` on one side of `{operator}` asks nothing — `&a {operator} &b` asks whether \
                 two names are one record, `a {operator} b` compares what they hold; write `&` \
                 on both sides or on neither"
            );
            return;
        };
        if !left.place || !right.place {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`&a {operator} &b` compares two places — a variable, struct field or vector \
                 element — and a temporary (a literal, computed value or call result) is no \
                 record anything else can name; compare its content with `a {operator} b`"
            );
            return;
        }
        // A link to a heap value (`c = &a`) holds the same record handle as its target, so
        // the `&` of the TYPE is peeled and the handle compared as it is.
        let heap = |t: &Type| {
            matches!(
                t.peel_link(),
                Type::Reference(..)
                    | Type::Vector(..)
                    | Type::Hash(..)
                    | Type::Sorted(..)
                    | Type::Index(..)
                    | Type::Radix(..)
                    | Type::Trie(..)
                    | Type::Enum(_, true, _)
            )
        };
        let (l, r) = (types[0].peel_link(), types[1].peel_link());
        if !heap(l) || !heap(r) {
            let scalar = if heap(l) { r } else { l };
            diagnostic!(
                self.lexer,
                Level::Error,
                "`&a {operator} &b` asks whether two names are one record, and `{}` is a value \
                 held in place, not a record — compare the values with `a {operator} b`",
                scalar.source_name(&self.data)
            );
        } else if !l.is_equal(r) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`&a {operator} &b` compares two places of one type, not a `{}` and a `{}`",
                l.source_name(&self.data),
                r.source_name(&self.data)
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Plan-07 phase 4e.2 — undefended fault-site compile-time warning
// ---------------------------------------------------------------------------
//
// Walks a parsed function body and emits `Level::Warning` at each
// fault-prone op call (OpDivInt / OpRemInt / OpGetVector / OpVectorRef /
// OpTextCharacter) that survived the 4d.1 / 4d.2 / 4e.1 swap passes —
// i.e., sites with no recognised defense.  The four canonical safe
// patterns from `04-runtime-error-kinds.md § Easy-proof skip list` are
// recognised here and quietly suppressed; without the skip list the
// warning would fire on most well-written loft code and developers
// would silence it within a session, defeating its purpose.
//
// Skip patterns implemented (per the design):
//   1. Constant non-zero literal divisor for OpDivInt / OpRemInt.
//   2. Constant non-negative literal index for OpGetVector / OpVectorRef
//      / OpTextCharacter (the developer typed a literal — trust it; if
//      it overruns at runtime the runtime fault still fires).
//   3. Index is the iteration variable of an enclosing for-loop
//      (`for i in <range> { … v[i] … }` — the loop's bound is the
//      developer's contract).
//   4. (Implicitly) sites inside `if x != null` / `if x` / format-string
//      interpolations — those were already swapped to Nullable peers by
//      4d.2 / 4e.1 BEFORE this walker runs, so the raising form is
//      gone from the IR there.

#[derive(Default)]
struct WarnCtx {
    /// Variable slots currently active as for-loop iteration variables.
    /// When a fault op uses `Var(v)` as its index AND `v` ∈ this set, we
    /// skip the warning (skip pattern 3).
    iter_vars: std::collections::HashSet<u16>,
    /// `(idx_var, vec)` pairs proven safe by an enclosing
    /// `if idx_var < len(vec) { ... }` guard, where `vec` is a `VecKey`
    /// (a bare var OR a struct field read).  Pushed on entry to the
    /// `then` block, popped on exit.  Skip pattern 5.
    guarded_pairs: Vec<(u16, VecKey)>,
    /// Map from local-var slot → vec `VecKey` when the local was bound
    /// via `n = len(vec)`.  Skip pattern 5 with `if i < n { v[i] }` then
    /// becomes equivalent to `if i < len(v) { v[i] }` via the lookup.
    /// Populated when walking `Value::Set(local, Call(len, [vec]))`.
    len_captures: std::collections::HashMap<u16, VecKey>,
    /// Position of the innermost enclosing `Value::Span` — used as the
    /// fault site's source location when we emit a warning.
    last_pos: Option<Position>,
    /// @PLN46 W2 — true while walking an argument that is passed DIRECTLY to a
    /// `#null_safe` function: a fault-prone op that IS this argument tolerates
    /// null by the callee's contract, so it is not flagged.  Reset (to the called
    /// function's own null-safety) on entry to each nested call, so the
    /// suppression never reaches a fault op buried inside a non-null-safe callee.
    arg_to_null_safe_param: bool,
}

#[derive(Copy, Clone)]
enum FaultKind {
    Div,
    Rem,
    VectorIndex,
    TextIndex,
}

/// `VecKey` of an expression used as a vector — the indexing's first arg
/// or a `len(...)` arg.  `Some` for a bare `Var` or an
/// `OpGetField(Var(base), Int(off), Int(tp))`; `None` otherwise.
pub(crate) fn vec_key(v: &Value, data: &Data) -> Option<VecKey> {
    match v.unspan() {
        Value::Var(n) => Some(VecKey::Var(*n)),
        Value::Call(def_nr, args) => {
            if data.def(*def_nr).original_name() != "GetField" || args.len() != 3 {
                return None;
            }
            let Value::Var(base) = args[0].unspan() else {
                return None;
            };
            let (Value::Int(off), Value::Int(tp)) = (args[1].unspan(), args[2].unspan()) else {
                return None;
            };
            Some(VecKey::Field(*base, *off, *tp))
        }
        Value::Block(bl) if bl.name == crate::parser::Parser::TV_FIELD => {
            let [Value::Int(open), Value::Int(f_nr), receiver] = &bl.operators[..] else {
                return None;
            };
            let Value::Var(base) = receiver.unspan() else {
                return None;
            };
            Some(VecKey::OpenField(*base, *open, *f_nr))
        }
        _ => None,
    }
}

impl Parser {
    /// Plan-07 phase 4e.2 — entry point.  Called from `parse_function`
    /// AFTER `parse_code` (the body parse) AND after `vars.test_used` /
    /// `warn_upper_case_locals` (so the diagnostic ordering matches
    /// existing per-function passes).  Second-pass only — the first
    /// pass doesn't have the swap-pass results in place.
    ///
    /// Silenceable via `LOFT_NO_WARN_RUNTIME=1` env var.  Stdlib
    /// (`default/*.loft`) is exempt — its functions are
    /// language-internal trusted code (they implement the very
    /// fault-handling primitives the warning is meant to nudge users
    /// toward) and warning on them is noise.
    pub(crate) fn warn_undefended_fault_sites(&mut self) {
        if self.default {
            return;
        }
        // Under the dense null model every kind the walk can find is retired in
        // `emit_undefended_warning`, so the walk would report nothing — and it cost 1.6 % of
        // a compile to find it (@PLN166).  A `FaultKind` that is NOT retired there must drop
        // this return; `fault_warnings_are_all_retired` fails when the two disagree.
        if fault_warnings_retired() {
            return;
        }
        if crate::env_once!(
            std::env::var("LOFT_NO_WARN_RUNTIME").is_ok_and(|v| v == "1" || v == "true")
        ) {
            return;
        }
        let mut ctx = WarnCtx::default();
        // Initialise `last_pos` to the function's own source position so
        // any fault inside the body that lacks a finer-grained
        // `Value::Span` wrapper attributes to the function (the
        // legitimate fallback) instead of leaking to the lexer's
        // current cursor — which is *past* the just-parsed body and
        // would otherwise point at the next function's start.
        let fn_pos = self.data.definitions[self.context as usize].position;
        ctx.last_pos = Some(fn_pos);
        let body = &self.data.bodies[self.context as usize].code;
        Self::walk_for_warnings(&self.data, &mut self.lexer, body, &mut ctx);
    }

    /// @PLN87 P3 (W4) — flag a `&` on a HEAP struct parameter that the body never
    /// REASSIGNS.  For a heap param, field mutation (`o.x = 9`) already propagates
    /// to the caller (reference-default); `&` only changes a WHOLE-BINDING
    /// reassignment (`o = X`) into a write-back.  So a `&Obj` that is only
    /// field-mutated or read gains nothing from the `&` — and it is not free: a
    /// `&`-reference is a DOUBLE-INDIRECT `RefVar` (every access dereferences twice),
    /// materially slower than a plain heap binding that aliases directly.  So the
    /// redundant `&` is a silent efficiency footgun, not just a style nit — hence ON
    /// by default.  Scalar `&` (always load-bearing) and never-read params (already
    /// covered by `test_used`) are not flagged.  Stdlib exempt; silenceable via
    /// `LOFT_NO_WARN_RUNTIME`.
    #[expect(
        clippy::too_many_lines,
        reason = "one pass over the `&` parameters, each use that keeps the `&` ruled out in turn"
    )]
    pub(crate) fn warn_redundant_amp(&mut self) {
        if self.default || self.context == u32::MAX {
            return;
        }
        // ON by default (P3.2): the redundant `&` costs real runtime (double-indirect
        // RefVar access), so users need to see it.  Silenceable with the runtime-warning
        // family switch when a `&` is kept deliberately (e.g. a codegen regression test
        // that exercises the RefVar path).
        if crate::env_once!(
            std::env::var("LOFT_NO_WARN_RUNTIME").is_ok_and(|v| v == "1" || v == "true")
        ) {
            return;
        }
        let attrs = self.data.def(self.context).attributes().to_vec();
        for (a_nr, a) in attrs.iter().enumerate() {
            // `self` is the method-receiver convention — `&self` is idiomatic and
            // not the "&Object to mutate" misconception this lint targets, so it is
            // never flagged even when only field-mutated.  Hidden synthetic params
            // (return buffers) are not user `&` either.
            if a.hidden
                || a.name == "self"
                || (self.data.def(self.context).returned_ref
                    && self.data.def(self.context).returned_ref_param == a_nr as u16)
            {
                continue;
            }
            let var = self.vars.var(a.var_name());
            let collection = self.vp_amp_collection(var); // @PLN236 census: counted only
            if var == u16::MAX
                || self.vars.uses(var) == 0
                || !(collection
                    || matches!(self.vars.tp(var), Type::RefVar(inner) if matches!(**inner, Type::Reference(_, _))))
                || (self.data.def(self.context).returned_ref
                    && (self.data.def(self.context).returned_ref_param == var
                        || self.data.def_type(self.context) == crate::data::DefType::Generic))
            {
                continue;
            }
            // A `&(…)` with a heap element is a reference to a `__tuple<…>` record, and the
            // advice's premise does not hold for it: a by-value TUPLE parameter is a copy whose
            // writes stay in the callee, so the `&` is what makes them land (tuples.md T-Ref).
            // A value struct likewise (`@FR-F-ParamValue`, @C198): a plain parameter is the argument's
            // value, so its field writes stay in the callee and the `&` is what makes them land.
            if let Type::RefVar(inner) = self.vars.tp(var)
                && let Type::Reference(d, _) = **inner
                && (self.data.def(d).name().starts_with("__tuple<")
                    || self.data.is_type_var_placeholder(d)
                    || self.data.is_value_struct(d))
            {
                continue;
            }
            // A reassignment of the whole binding is what `&` is FOR, and it need not be
            // written here: a FORWARDER (`fn forward(b: &B) { replace_ref(b); }`) never
            // reassigns — its callee does — so the one shape where the `&` is carrying
            // someone else's write-back is exactly the shape a body-local walk reads as
            // redundant.  Taking the advice there silently LOSES the write-back, which makes
            // it the worst kind of false positive: it fired only on the correct spelling and
            // said nothing about the broken one (`@FR-F-ParamRef`: a forwarder needs its `&`).
            //
            // `callee_param_reassigns` is the interprocedural half, and it asks about
            // REASSIGNMENT rather than about writes — its sibling `callee_param_writes` would
            // also answer yes to a FIELD write, which is precisely the case this advice
            // exists to flag.
            //
            // A record written INTO the place (`OpCopyRecord(src, p, kt)`, @C185) is the same
            // whole write, so `callee_param_whole_writes` — not `callee_param_reassigns`, which
            // asks what a callee displaces — answers for the callees.
            let mut reassigned = false;
            let mut cache = crate::parser::ParamWalk::default();
            let body = &self.data.bodies[self.context as usize].code;
            let data = &self.data;
            body.walk(&mut |node| {
                if crate::parser::closures::writes_whole(node, data, var) {
                    reassigned = true;
                }
            });
            // A whole write through a local link to the parameter (`cur = &l; cur#remove`)
            // is the parameter's own whole write.
            if !reassigned {
                let links = crate::parser::closures::whole_var_links(body, data, var);
                if !links.is_empty() {
                    body.walk(&mut |node| {
                        if crate::parser::closures::writes_whole_through(node, data, &links) {
                            reassigned = true;
                        }
                    });
                }
            }
            if !reassigned {
                body.walk(&mut |node| {
                    if let Value::Call(fn_nr, args) = node.unspan()
                        && !data.is_native_callee(*fn_nr)
                    {
                        let callee = crate::parser::closures::callee_param_whole_writes(
                            *fn_nr, data, &mut cache,
                        );
                        for (i, arg) in args.iter().enumerate() {
                            if i < callee.len()
                                && callee[i]
                                && matches!(arg.unspan(), Value::Var(v) if *v == var)
                            {
                                reassigned = true;
                            }
                        }
                    }
                });
            }
            // `@FR-B-Ref-Source` — a parameter linked whole or handed on to a `&` parameter
            // keeps its `&`: dropped, the link or the hand-off is refused.
            if !reassigned {
                reassigned = !crate::parser::closures::whole_var_links(body, data, var).is_empty();
            }
            if !reassigned {
                body.walk(&mut |node| {
                    if let Value::Call(fn_nr, args) = node.unspan() {
                        let params = data.def(*fn_nr).attributes();
                        for (i, arg) in args.iter().enumerate() {
                            if matches!(arg.unspan(), Value::Var(v) if *v == var)
                                && params
                                    .get(i)
                                    .is_some_and(|a| matches!(a.typedef.base(), Type::RefVar(_)))
                            {
                                reassigned = true;
                            }
                        }
                    }
                });
            }
            if reassigned {
                continue;
            }
            self.lexer.to(self.vars.var_source(var));
            if self.vp_amp_same(var, collection) {
                continue;
            }
            diagnostic!(
                self.lexer,
                Level::Advice,
                code = "slow-reference-parameter",
                "`&` on parameter `{}` only slows it down here — a `&`-reference is \
                 double-indirect on every access, and field mutation already propagates \
                 to the caller without it",
                a.name,
            );
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: "drop the `&`".to_string(),
                condition: Some("you never REASSIGN the whole binding (`x = …`), which is the one thing `&` is for".to_string()),
                edit: None,
                concept: "reference",
                concept_ref: "@F21",
            });
        }
    }

    /// The fault-site walk reads the definitions and writes only diagnostics, so it takes
    /// those two and not the parser: its caller borrows the body out of `data` in place.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn walk_for_warnings(
        data: &Data,
        lexer: &mut crate::lexer::Lexer,
        code: &Value,
        ctx: &mut WarnCtx,
    ) {
        match code {
            Value::Span(boxed) => {
                let saved = ctx.last_pos;
                ctx.last_pos = Some(boxed.0);
                Self::walk_for_warnings(data, lexer, &boxed.1, ctx);
                ctx.last_pos = saved;
            }
            Value::Call(def_nr, args) => {
                let name = data.def(*def_nr).original_name();
                let kind: Option<FaultKind> = match name.as_str() {
                    "DivInt" | "DivFloat" | "DivSingle" => Some(FaultKind::Div),
                    "RemInt" | "RemFloat" | "RemSingle" => Some(FaultKind::Rem),
                    "GetVector" | "VectorRef" => Some(FaultKind::VectorIndex),
                    "TextCharacter" => Some(FaultKind::TextIndex),
                    _ => None,
                };
                if let Some(kind) = kind
                    && !is_easy_proof(kind, args, ctx, data)
                {
                    Self::emit_undefended_warning(lexer, kind, ctx);
                }
                // @PLN46 W2 — arguments to a `#null_safe` function tolerate null;
                // a fault op that IS such an argument is suppressed.  Override the
                // flag to THIS callee's null-safety so a nested non-null-safe call
                // resets it (the suppression is direct-argument only).
                let saved = ctx.arg_to_null_safe_param;
                ctx.arg_to_null_safe_param = data.def(*def_nr).null_safe();
                for arg in args {
                    Self::walk_for_warnings(data, lexer, arg, ctx);
                }
                ctx.arg_to_null_safe_param = saved;
            }
            Value::CallRef(_, args) => {
                for arg in args {
                    Self::walk_for_warnings(data, lexer, arg, ctx);
                }
            }
            Value::Iter(_, init, step, body) => {
                // The Iter's `u16` is the iterator's INTERNAL var
                // (e.g., `i#index` / `range`), NOT the user-visible
                // loop var.  The user-visible loop var is set OUTSIDE
                // the Iter via `Loop { Set(loop_var, Iter(…)); body }`
                // — handled by the `Loop` arm's lookahead below.
                Self::walk_for_warnings(data, lexer, init, ctx);
                Self::walk_for_warnings(data, lexer, step, ctx);
                Self::walk_for_warnings(data, lexer, body, ctx);
            }
            Value::Block(b) => {
                for child in &b.operators {
                    Self::walk_for_warnings(data, lexer, child, ctx);
                }
            }
            Value::Loop(b) => {
                // Recognise the canonical for-loop shape that the
                // parser emits:
                //   Loop {
                //     Set(loop_var, Block { name: "Iter range" / "Iter …",
                //                           operators: [increment, break-check, yield] });
                //     Block { user body using loop_var };
                //   }
                // Marking `loop_var` as iter-bound for the whole
                // Loop's operators makes skip-pattern 3 fire on
                // `v[loop_var]` reads inside the body.
                //
                // We accept either:
                //  (a) the RHS Block is named with an "Iter " prefix
                //      (today: "Iter range" / "Iter " variants), or
                //  (b) the RHS subtree contains a `Value::Break` (the
                //      iter step signals end-of-iteration via break).
                // Both are robust to parser-name changes — (b) is the
                // semantic check, (a) is the fast-path.
                fn contains_break(v: &Value) -> bool {
                    v.any_node(&mut |n| matches!(n, Value::Break(_)))
                }
                let mut loop_vars_added: Vec<u16> = Vec::new();
                for child in &b.operators {
                    if let Value::Set(loop_var, src) = child.unspan() {
                        let is_iter_step = match src.unspan() {
                            Value::Iter(..) => true,
                            Value::Block(blk) => {
                                blk.name.starts_with("Iter ")
                                    || blk.operators.iter().any(contains_break)
                            }
                            _ => false,
                        };
                        if is_iter_step && ctx.iter_vars.insert(*loop_var) {
                            loop_vars_added.push(*loop_var);
                        }
                    }
                }
                for child in &b.operators {
                    Self::walk_for_warnings(data, lexer, child, ctx);
                }
                for v in loop_vars_added {
                    ctx.iter_vars.remove(&v);
                }
            }
            Value::If(cond, then_b, else_b) => {
                Self::walk_for_warnings(data, lexer, cond, ctx);
                // Skip pattern 5 — recognise `if idx < len(vec) { ... }` and
                // `if idx < n { ... }` (where `n` is a captured `len(vec)`),
                // and push (idx_var, vec_var) onto the guarded-pairs stack so
                // indexing inside `then_b` is treated as safe.  Also walks
                // AND-conjuncted conditions (`if a<len(u) and b<len(v) { ... }`)
                // and pushes each qualifying conjunct.
                let pushed = collect_guard_pairs(cond.unspan(), data, &ctx.len_captures);
                for pair in &pushed {
                    ctx.guarded_pairs.push(*pair);
                }
                Self::walk_for_warnings(data, lexer, then_b, ctx);
                for _ in &pushed {
                    ctx.guarded_pairs.pop();
                }
                Self::walk_for_warnings(data, lexer, else_b, ctx);
            }
            Value::Set(local_var, src) => {
                // Skip-pattern 5 capture — `n = len(vec)` registers `n` as
                // "the length of vec" for later `if i < n { v[i] }` proofs.
                if let Some(vec_var) = len_capture_target(src.unspan(), data) {
                    ctx.len_captures.insert(*local_var, vec_var);
                }
                Self::walk_for_warnings(data, lexer, src, ctx);
            }
            Value::Return(src)
            | Value::Drop(src)
            | Value::Yield(src)
            | Value::TuplePut(_, _, src) => {
                Self::walk_for_warnings(data, lexer, src, ctx);
            }
            Value::Tuple(items) | Value::Insert(items) | Value::Parallel(items) => {
                for child in items {
                    Self::walk_for_warnings(data, lexer, child, ctx);
                }
            }
            // Other Value variants (Int / Long / Text / Var / FnRef /
            // Keys / Boolean / etc.) carry no nested fault-prone calls.
            _ => {}
        }
    }

    fn emit_undefended_warning(lexer: &mut crate::lexer::Lexer, kind: FaultKind, ctx: &WarnCtx) {
        // @PLN25 DN3: the fault ops now TYPE `τ?` — the type carries the null and `(N-Store)`
        // forces discharge, so the runtime-null warning is redundant under DN1 (and fired
        // inconsistently vs the `if b != 0` / `if i < len` narrowing). Division/mod flipped
        // first; the index ops (`v[i]`/`s[i]`) are now flipped too (F1a landed), so retire all four.
        if fault_warning_retired(kind) {
            return;
        }
        let msg = match kind {
            // Not "integer division": the same `/` warning covers float and single
            // division too.
            FaultKind::Div => {
                "division may produce null on divide-by-zero with no defensive check; \
                 consider `a / b ?? 0` or wrap in `if b != 0 { ... }`"
            }
            FaultKind::Rem => {
                "modulus may produce null on divide-by-zero with no defensive check; \
                 consider `a % b ?? 0` or wrap in `if b != 0 { ... }`"
            }
            FaultKind::VectorIndex => {
                "`v[i]` may produce null on out-of-bounds with no defensive check; \
                 consider `v[i] ?? <fallback>`, `if i < len(v) { v[i] }`, \
                 or `x = v[i]; if x != null { ... }`"
            }
            FaultKind::TextIndex => {
                "`s[i]` may produce null on out-of-bounds with no defensive check; \
                 consider `s[i] ?? <fallback>`, `if i < len(s) { s[i] }`, \
                 or `x = s[i]; if x != null { ... }`"
            }
        };
        if let Some(pos) = &ctx.last_pos {
            lexer.pos_diagnostic(Level::Warning, pos, msg);
        } else {
            lexer.diagnostic(Level::Warning, msg);
        }
    }

    /// @PLN46 W3 — auto-set `#null_safe` (function-wide) when EVERY parameter is
    /// entry-guarded by a leading `if p == null { return … }`.  SOUND: an
    /// unguarded parameter leaves the flag unset, so its null is never silently
    /// suppressed at call sites — the plan's "explicit assertion only" rule, here
    /// the explicit guard.  Only SETS the flag, so a `#null_safe` annotation (W2)
    /// is preserved.  Runs on pass 2 after the body, so a forward-defined callee's
    /// flag is set before a caller's warning walk.
    pub(crate) fn infer_function_null_safe(&mut self) {
        if self.first_pass || self.data.def(self.context).null_safe() {
            return;
        }
        let params = self.vars.arguments();
        if params.is_empty() {
            return;
        }
        let body = &self.data.bodies[self.context as usize].code;
        let guarded = leading_null_guards(&self.data, body);
        if params.iter().all(|p| guarded.contains(p)) {
            self.data.definitions[self.context as usize].null_safe = true;
        }
    }
}

/// @PLN46 W3 — the parameter slots guarded by LEADING `if p == null { return … }`
/// statements (line markers skipped; the first real non-guard ends the entry
/// region, so a recognised guard always precedes any use of its parameter).
fn leading_null_guards(data: &Data, body: &Value) -> std::collections::HashSet<u16> {
    let mut guarded = std::collections::HashSet::new();
    let Value::Block(b) = body.unspan() else {
        return guarded;
    };
    for stmt in &b.operators {
        if let Some(p) = null_guard_param(data, stmt) {
            guarded.insert(p);
        } else if !matches!(stmt.unspan(), Value::Line(_) | Value::Null) {
            break; // first real non-guard ends the entry region (markers are skipped)
        }
    }
    guarded
}

/// The parameter an entry guard `if p == null { return … }` protects, if `stmt`
/// is exactly that shape: an `OpEq*` of `Var(p)` against `null` (either operand
/// order), whose `then` branch returns.
fn null_guard_param(data: &Data, stmt: &Value) -> Option<u16> {
    let Value::If(cond, then, _) = stmt.unspan() else {
        return None;
    };
    if !contains_return(then) {
        return None;
    }
    let Value::Call(op, args) = cond.unspan() else {
        return None;
    };
    if args.len() != 2 || !data.def(*op).name().starts_with("OpEq") {
        return None;
    }
    // A comparison may convert the operand first — e.g. a `character` is compared
    // as int: `OpConvIntFromCharacter(Var(c))`.  Look through one `OpConv*` layer.
    let var_of = |v: &Value| -> Option<u16> {
        match v.unspan() {
            Value::Var(p) => Some(*p),
            Value::Call(c, a) if a.len() == 1 && data.def(*c).name().starts_with("OpConv") => {
                match a[0].unspan() {
                    Value::Var(p) => Some(*p),
                    _ => None,
                }
            }
            _ => None,
        }
    };
    if let Some(p) = var_of(&args[0])
        && is_null_literal(data, &args[1])
    {
        return Some(p);
    }
    if let Some(p) = var_of(&args[1])
        && is_null_literal(data, &args[0])
    {
        return Some(p);
    }
    None
}

/// `null` as it appears in a comparison: a bare `Null`, or a `…FromNull()` cast
/// (the parser converts `null` to the compared type, e.g. `OpConvTextFromNull()`).
fn is_null_literal(data: &Data, v: &Value) -> bool {
    match v.unspan() {
        Value::Null => true,
        Value::Call(op, args) if args.is_empty() => data.def(*op).name().ends_with("FromNull"),
        _ => false,
    }
}

/// Does `v` contain a `return`?  The guard must EXIT on null, not fall through to
/// a use of the (still-possibly-null) parameter.
fn contains_return(v: &Value) -> bool {
    let mut found = false;
    v.walk(&mut |n| {
        if matches!(n, Value::Return(_)) {
            found = true;
        }
    });
    found
}

/// Evaluate the easy-proof skip list against a fault-prone call's args.
/// Returns `true` when a skip pattern matches and the warning should
/// NOT fire.
fn is_easy_proof(kind: FaultKind, args: &[Value], ctx: &WarnCtx, data: &Data) -> bool {
    // @PLN46 W2 — this fault op is a direct argument to a `#null_safe` function,
    // which contracts to handle the possible null.  Skip pattern 6.
    if ctx.arg_to_null_safe_param {
        return true;
    }
    fn lit_int(v: &Value) -> Option<i64> {
        match v.unspan() {
            Value::Int(n) => Some(i64::from(*n)),
            Value::Long(n) => Some(*n),
            _ => None,
        }
    }
    // A literal divisor is statically known; only a *non-zero* literal
    // makes divide-by-zero impossible.  Covers float / single literals too
    // (`x / 2.0`, `x / 0.75`), which `lit_int` misses — so the divide-by-zero
    // warning does not fire on a statically-safe float division.
    //
    // When the dividend is float / single and the divisor
    // is an integer literal (`x / 3` with `x: float`), the parser wraps the
    // literal in an `OpConvFloatFromInt` / `OpConvSingleFromInt` cast so the
    // types match.  Without seeing through that cast, `lit_nonzero` on the
    // outer Call returns None and the warning fires spuriously.  Add a
    // recursive look-through for the two widening casts that wrap integer
    // literals on the divisor path; OpConvFloatFromSingle (single→float)
    // doesn't apply because no single literal can wrap an integer literal.
    fn lit_nonzero(v: &Value, data: &Data) -> Option<bool> {
        match v.unspan() {
            Value::Int(n) => Some(*n != 0),
            Value::Long(n) => Some(*n != 0),
            Value::Float(f) => Some(*f != 0.0),
            Value::Single(f) => Some(*f != 0.0),
            Value::Call(def_nr, call_args) => {
                // `original_name()` strips the "Op" prefix, so the
                // names here are without it.
                let name = data.def(*def_nr).original_name();
                if (name == "ConvFloatFromInt" || name == "ConvSingleFromInt")
                    && call_args.len() == 1
                {
                    lit_nonzero(&call_args[0], data)
                } else {
                    None
                }
            }
            _ => None,
        }
    }
    match kind {
        FaultKind::Div | FaultKind::Rem => {
            // Skip pattern 1 — divisor is a non-zero literal (int or float).
            args.get(1)
                .and_then(|v| lit_nonzero(v, data))
                .unwrap_or(false)
        }
        FaultKind::VectorIndex | FaultKind::TextIndex => {
            // Index is the LAST arg in both `OpGetVector(coll, size, idx)`
            // and `OpVectorRef(coll, idx)` and `OpTextCharacter(text, idx)`.
            let Some(idx) = args.last() else {
                return false;
            };
            // Skip pattern 2 — non-negative literal index.
            if lit_int(idx).is_some_and(|n| n >= 0) {
                return true;
            }
            // Skip pattern 3 — index is an active for-loop iteration var.
            if let Value::Var(v) = idx.unspan()
                && ctx.iter_vars.contains(v)
            {
                return true;
            }
            // Skip pattern 4 — index is *loop-bounded arithmetic*: an
            // expression built only from active loop-iteration variables
            // and integer literals (e.g. `mul_k * 4 + mul_row`, `i / 4`,
            // `row * width + col` where every variable is a loop counter).
            // This generalises pattern 3 (a bare loop var) to the integer
            // arithmetic the counters participate in — the developer is
            // iterating within the loop's bounds, so the computed index is
            // as trustworthy as the bare counter.  An index that mixes in a
            // struct field, a parameter, or a call result is NOT bounded
            // here and still warns (the genuine "could be OOB from data"
            // case).
            if index_loop_bounded(idx, ctx, data) {
                return true;
            }
            // Skip pattern 5 — `if idx_var < len(vec_var) { ... v[idx_var] ... }`.
            // When an enclosing If's condition proves `idx < len(vec)`, the
            // walker has pushed `(idx_var, vec_var)` onto `guarded_pairs`.
            // Match the indexing's vec arg (first arg) + idx arg (last arg)
            // against any pushed pair; if both are bare `Var(_)` references
            // to a guarded pair, the index is safe.
            // Skip pattern 5 — `if idx_var < len(vec_var)` proves any
            // indexing `vec_var[expr]` where `expr` is loop/literal/guarded-var
            // arithmetic over the guard's idx_var.  Strip casts on the idx.
            if let Some(first) = args.first()
                && let Some(vk) = vec_key(first, data)
            {
                let unwrapped = unwrap_cond(idx, data);
                if let Value::Var(idx_var) = unwrapped
                    && ctx
                        .guarded_pairs
                        .iter()
                        .any(|(i, v)| i == idx_var && *v == vk)
                {
                    return true;
                }
            }
            false
        }
    }
}

/// Recognise `idx_var < len(vec_var)` (canonical bounds check).
/// Returns `Some((idx_var, vec_var))` on a match, `None` otherwise.
/// Skip pattern 5 in `is_easy_proof` consults the resulting pair via
/// `WarnCtx::guarded_pairs`.
/// Recognise `if idx_var < len(vec_var) { ... }` (or
/// `if idx_var < n { ... }` where `n` was captured by `n = len(vec_var)`),
/// returning `(idx_var, vec_var)` on a match.  Skip pattern 5's entry
/// point for the If walker — pushed onto `WarnCtx::guarded_pairs` for
/// the duration of the then-block.
/// Every `(idx_var, vec)` pair a GUARD-CLAUSE condition proves in-bounds on its FALL-THROUGH.
///
/// `@FR-N-Domain` elides its `τ?` when the index is "PROVABLY in-domain (constant / range /
/// GUARD)", and [`collect_guard_pairs`] reads the guard written one way — `if idx < len(v) { … }`,
/// where the proof holds inside the THEN branch.  The other canonical spelling states the BAD
/// case and leaves:
///
/// ```loft
/// if idx < 0 or idx >= len(v) { return 0; }
/// x = v[idx];                 // in-bounds, and it was reported nullable
/// ```
///
/// Two spellings of one guard, and only one was recognised — so the elision the rule promises
/// depended on which way the author wrote the test.  Published `stage` 0.18.1 writes the second
/// (`frame_of`), and nothing observed it until `(N-Chain)` carried the `?` out of the index and
/// into a cast.
///
/// This answers the ELSE side, so it collects from the DISJUNCTS: `not (a or b)` is `not a and
/// not b`, so every disjunct contributes and a disjunct that proves nothing simply adds nothing.
/// That is why an OR is the right recursion here where [`collect_guard_pairs`] recurses into an
/// AND — the two sides of one De Morgan step.
///
/// Conservative in the same way its twin is: the leaf must be `idx >= len(v)` over a bare index
/// var, with `len` naming the collection actually indexed.  A `>` , a swapped operand order, or
/// a length captured in a local is not recognised and merely keeps the read `τ?`.
pub(crate) fn collect_guard_pairs_negated(
    cond: &Value,
    data: &Data,
    captures: &std::collections::HashMap<u16, VecKey>,
) -> Vec<(u16, VecKey)> {
    let mut out = Vec::new();
    collect_negated_into(cond, data, captures, &mut out);
    out
}

fn collect_negated_into(
    cond: &Value,
    data: &Data,
    captures: &std::collections::HashMap<u16, VecKey>,
    out: &mut Vec<(u16, VecKey)>,
) {
    let inner = unwrap_cond(cond, data);
    // `a or b` lowers to `if a then true else b` — recurse into both, mirroring the AND arm in
    // `collect_guard_pairs_into`.
    if let Value::If(left, right, else_v) = inner
        && matches!(right.unspan(), Value::Boolean(true))
    {
        collect_negated_into(left, data, captures, out);
        collect_negated_into(else_v, data, captures, out);
        return;
    }
    if let Value::Call(def_nr, args) = inner {
        let raw = data.def(*def_nr).original_name();
        let name = raw.strip_suffix("Nullable").unwrap_or(raw.as_str());
        if matches!(name, "OrBool" | "Or" | "LorInt") && args.len() == 2 {
            collect_negated_into(&args[0], data, captures, out);
            collect_negated_into(&args[1], data, captures, out);
            return;
        }
        // `!(idx < len(v))` is the same fact spelled with a negation.
        if name == "Not" && args.len() == 1 {
            if let Some(pair) = guard_pair_with_ctx(&args[0], data, Some(captures)) {
                out.push(pair);
            }
            return;
        }
    }
    if let Some(pair) = ge_guard_pair(inner, data, captures) {
        out.push(pair);
    }
}

/// `idx >= len(vec)` — the bad-case leaf, whose NEGATION is the in-bounds proof.
///
/// Shares `guard_pair_with_ctx`'s reading of the right-hand side (an inline `len(<vec>)` or a
/// local captured from one) so the two spellings cannot drift in what counts as "the length of
/// the collection being indexed".
fn ge_guard_pair(
    v: &Value,
    data: &Data,
    captures: &std::collections::HashMap<u16, VecKey>,
) -> Option<(u16, VecKey)> {
    let inner = unwrap_cond(v, data);
    let Value::Call(def_nr, args) = inner else {
        return None;
    };
    let raw = data.def(*def_nr).original_name();
    let name = raw.strip_suffix("Nullable").unwrap_or(raw.as_str());
    if args.len() != 2 {
        return None;
    }
    // `idx >= len(v)` is NOT emitted as a `Ge` — the parser normalises it by swapping the
    // operands, so it arrives as `LeInt(len(v), idx)`.  Read off the IR rather than assumed:
    // matching `GeInt(idx, len(v))` alone found nothing at all.  Both spellings are accepted
    // because the normalisation is the parser's choice and not a promise.
    let (idx_side, len_side) = match name {
        "LeInt" | "LeLong" => (&args[1], &args[0]),
        "GeInt" | "GeLong" => (&args[0], &args[1]),
        _ => return None,
    };
    let Value::Var(idx_var) = idx_side.unspan() else {
        return None;
    };
    let vec = len_arg_vec_key(len_side, data, captures)?;
    Some((*idx_var, vec))
}

/// The `len(<vec>)` / captured-length right-hand side both guard readings share.
fn len_arg_vec_key(
    rhs: &Value,
    data: &Data,
    captures: &std::collections::HashMap<u16, VecKey>,
) -> Option<VecKey> {
    match rhs.unspan() {
        Value::Call(len_def, len_args) => {
            let len_raw = data.def(*len_def).original_name();
            let len_name = len_raw.strip_suffix("Nullable").unwrap_or(len_raw.as_str());
            if !matches!(len_name, "len" | "LengthVector") || len_args.len() != 1 {
                return None;
            }
            vec_key(&len_args[0], data)
        }
        Value::Var(n) => captures.get(n).copied(),
        _ => None,
    }
}

fn guard_pair_with_ctx(
    v: &Value,
    data: &Data,
    captures: Option<&std::collections::HashMap<u16, VecKey>>,
) -> Option<(u16, VecKey)> {
    let inner = unwrap_cond(v, data);
    let Value::Call(def_nr, args) = inner else {
        return None;
    };
    let raw = data.def(*def_nr).original_name();
    let name = raw.strip_suffix("Nullable").unwrap_or(raw.as_str());
    if name != "LtInt" || args.len() != 2 {
        return None;
    }
    let Value::Var(idx_var) = args[0].unspan() else {
        return None;
    };
    // RHS can be either `len(<vec>)` inline (where `<vec>` is a bare var or
    // a struct field read) OR a bare Var captured earlier as
    // `<local> = len(<vec>)`.
    let rhs = args[1].unspan();
    let vec = match rhs {
        Value::Call(len_def, len_args) => {
            let len_raw = data.def(*len_def).original_name();
            let len_name = len_raw.strip_suffix("Nullable").unwrap_or(len_raw.as_str());
            if !matches!(len_name, "len" | "LengthVector") || len_args.len() != 1 {
                return None;
            }
            vec_key(&len_args[0], data)?
        }
        Value::Var(n) => {
            let caps = captures?;
            *caps.get(n)?
        }
        _ => return None,
    };
    Some((*idx_var, vec))
}

/// Collect every `(idx_var, vec_var)` pair that `cond` proves safe.
/// Handles both a single comparison and AND-conjuncted comparisons
/// like `if a < len(u) and b < len(v) { ... }`.  Caller pushes each
/// returned pair onto `ctx.guarded_pairs` for the duration of the
/// then-block, then pops them.
pub(crate) fn collect_guard_pairs(
    cond: &Value,
    data: &Data,
    captures: &std::collections::HashMap<u16, VecKey>,
) -> Vec<(u16, VecKey)> {
    let mut out = Vec::new();
    collect_guard_pairs_into(cond, data, captures, &mut out);
    out
}

fn collect_guard_pairs_into(
    cond: &Value,
    data: &Data,
    captures: &std::collections::HashMap<u16, VecKey>,
    out: &mut Vec<(u16, VecKey)>,
) {
    // Strip Conv* casts (handled by unwrap_cond).
    let inner = unwrap_cond(cond, data);
    // Loft's short-circuit `a and b` lowers to `if a then b else false`
    // — recurse into both arms so each conjunct contributes.  Match on
    // shape `If(left, right, Boolean(false))`.
    if let Value::If(left, right, else_v) = inner
        && matches!(else_v.unspan(), Value::Boolean(false))
    {
        collect_guard_pairs_into(left, data, captures, out);
        collect_guard_pairs_into(right, data, captures, out);
        return;
    }
    // Also recurse into explicit AND-call forms in case the lowering
    // changes / for `int & int`-style bool checks built on LandInt.
    if let Value::Call(def_nr, args) = inner {
        let raw = data.def(*def_nr).original_name();
        let name = raw.strip_suffix("Nullable").unwrap_or(raw.as_str());
        if matches!(name, "AndBool" | "And" | "LandInt") && args.len() == 2 {
            collect_guard_pairs_into(&args[0], data, captures, out);
            collect_guard_pairs_into(&args[1], data, captures, out);
            return;
        }
    }
    if let Some(pair) = guard_pair_with_ctx(inner, data, Some(captures)) {
        out.push(pair);
    }
}

/// True when `src` is a `len(<Var>)` call — used to recognise the
/// `<local> = len(<vec>)` capture pattern.  Returns the vec var-id.
fn len_capture_target(src: &Value, data: &Data) -> Option<VecKey> {
    let Value::Call(def_nr, args) = src.unspan() else {
        return None;
    };
    let raw = data.def(*def_nr).original_name();
    let name = raw.strip_suffix("Nullable").unwrap_or(raw.as_str());
    if !matches!(name, "len" | "LengthVector") || args.len() != 1 {
        return None;
    }
    vec_key(&args[0], data)
}

/// Strip `ConvBoolFromInt` / `ConvIntFromInt` casts from a condition
/// expression so the underlying comparison call is reachable.
fn unwrap_cond<'a>(v: &'a Value, data: &Data) -> &'a Value {
    let mut cur = v.unspan();
    loop {
        let Value::Call(def_nr, args) = cur else {
            return cur;
        };
        if args.len() != 1 {
            return cur;
        }
        let raw = data.def(*def_nr).original_name();
        if !raw.starts_with("Conv") {
            return cur;
        }
        cur = args[0].unspan();
    }
}

/// True when `v` is an index expression composed solely of active
/// loop-iteration variables (`ctx.iter_vars`), integer literals, and
/// integer arithmetic over them — i.e. the index is bounded by the same
/// loops that produce it.  See `is_easy_proof` skip-pattern 4.
fn index_loop_bounded(v: &Value, ctx: &WarnCtx, data: &Data) -> bool {
    match v.unspan() {
        Value::Int(_) | Value::Long(_) => true,
        Value::Var(n) => ctx.iter_vars.contains(n),
        Value::Call(def_nr, call_args) => {
            // `original_name()` strips the "Op" prefix; arithmetic also
            // appears in `*Nullable` form when an operand is nullable.
            let raw = data.def(*def_nr).original_name();
            let name = raw.strip_suffix("Nullable").unwrap_or(raw.as_str());
            // Integer arithmetic / bitwise ops ("MinInt" is subtraction —
            // loft spells minus "Min").  A result built from bounded
            // operands stays bounded.
            const ARITH: &[&str] = &[
                "AddInt",
                "MinInt",
                "MulInt",
                "DivInt",
                "RemInt",
                "AbsInt",
                "EorInt",
                "LandInt",
                "LorInt",
                "SLeftInt",
                "SRightInt",
            ];
            ARITH.contains(&name) && call_args.iter().all(|a| index_loop_bounded(a, ctx, data))
        }
        _ => false,
    }
}

/// Whether the runtime-null warning for `kind` is retired: under the dense null model
/// (@PLN25 DN3) the fault ops TYPE `τ?`, so the type carries the null and `(N-Store)` forces
/// its discharge, and a warning beside it is redundant.
fn fault_warning_retired(kind: FaultKind) -> bool {
    crate::keys::pln25_dn1_enabled()
        && matches!(
            kind,
            FaultKind::Div | FaultKind::Rem | FaultKind::VectorIndex | FaultKind::TextIndex
        )
}

/// Every kind the fault-site walk can find is retired, so the walk has nothing to report.
fn fault_warnings_retired() -> bool {
    [
        FaultKind::Div,
        FaultKind::Rem,
        FaultKind::VectorIndex,
        FaultKind::TextIndex,
    ]
    .into_iter()
    .all(fault_warning_retired)
}

#[cfg(test)]
mod fault_warning_tests {
    use super::{FaultKind, fault_warning_retired};

    /// The walk's early return lists the kinds by hand; a kind added to `FaultKind` must be
    /// added there too, or the walk would skip a warning that is still live.  The `match`
    /// is exhaustive, so a new variant fails to compile here until it is decided.
    #[test]
    fn fault_warnings_are_all_retired() {
        for kind in [
            FaultKind::Div,
            FaultKind::Rem,
            FaultKind::VectorIndex,
            FaultKind::TextIndex,
        ] {
            match kind {
                FaultKind::Div | FaultKind::Rem | FaultKind::VectorIndex | FaultKind::TextIndex => {
                    assert!(fault_warning_retired(kind));
                }
            }
        }
    }
}
