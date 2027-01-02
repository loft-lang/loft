// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! The type a branch's arms join to: what each `if`/`match` arm contributes to the join (the
//! deps it borrows, its numeric width or integer range, the enum a variant widens to, a tuple
//! joined member by member), the `null` arm that makes the join `τ?` (`@FR-N-Join`), and the
//! tagged-slot reads an arm's leaves need.  A part of control flow split out of `control.rs`;
//! the others are listed there.

use super::control::{FORWARD_CALL, arm_body_is_null, behind_a_halt, is_block_divergent};
use super::match_arms::{EnumArm, match_arm_types_unify};
use super::{DefType, Level, Parser, Position, Type, Value, diagnostic_format};
use super::{v_block, v_set};
use crate::data::Deps;

/// `LOFT_NO_CAPTURE_ARM_COPY=1` ([`Parser::copy_captured_record`]).
fn arm_copy_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_CAPTURE_ARM_COPY").is_some())
}

impl Parser {
    /// `@FR-B-Copy` — the copy a plain bind makes of a CAPTURED record its value hands over whole,
    /// answering the bound type, which then views the copy.  The value is the capture itself
    /// (`x = d`), or a branch, a `match` or a `??` with an arm that is (`x = if c { d } else …`).
    ///
    /// A `&` bind copies nothing (`@FR-B-Ref-Alias`): `l = &o` names the captured record itself.
    ///
    /// The copy is a work-ref's, which this frame frees; one serves every arm, since one arm
    /// runs.  Any other arm keeps what it has: a projection is a view (`@FR-B-View`), and a
    /// literal or a call owns.  `LOFT_NO_CAPTURE_ARM_COPY=1` copies the bare capture alone,
    /// and names no copy a construction, so a binding rebound from one leaks what it held.
    pub(crate) fn copy_captured_record(&mut self, code: &mut Value, tp: Type) -> Type {
        let (td, an_enum) = match tp.base() {
            Type::Reference(td, _) => (*td, false),
            Type::Enum(td, true, _) => (*td, true),
            _ => return tp,
        };
        let bare = self.reads_a_capture_whole(code);
        if self.assign_rhs_link
            || !bare
                && (self.nullable_payload_struct(td).is_some()
                    || !self.hands_over_a_capture(code)
                    || arm_copy_off())
        {
            return tp;
        }
        let shaped = |deps: Deps| {
            if an_enum {
                Type::Enum(td, true, deps)
            } else {
                Type::Reference(td, deps)
            }
        };
        // Pass 1 may see fewer arms than pass 2 (an arm calling a function declared further
        // down), so a branch draws its work-ref from pass 2's own sequence.
        if !bare && self.first_pass {
            return tp;
        }
        let w = if bare {
            self.vars.work_refs(&shaped(Deps::none()), &mut self.lexer)
        } else {
            self.vars
                .work_refs_p2(&shaped(Deps::none()), &mut self.lexer)
        };
        let copied = shaped(Deps::frame1(w));
        // The names a cell's read gave its slot, which nothing reads once its payload is copied.
        let mut named: Vec<u16> = Vec::new();
        self.copy_capture_tails(code, w, &copied, &mut named);
        if bare {
            return if matches!(tp, Type::Optional(_)) {
                Type::optional(copied)
            } else {
                copied
            };
        }
        self.views_the_copy(&tp, w, code, &named)
    }

    /// `@FR-L-CapHeap` — on pass 1, does `v` stand for a captured record?  Pass 2 reads it out of
    /// the closure (`Parser::reads_a_capture_whole`).
    pub(super) fn is_captured_record(&self, v: u16) -> bool {
        self.first_pass
            && matches!(
                self.vars.tp(v).base(),
                Type::Reference(..) | Type::Enum(_, true, _)
            )
            && self
                .captured_names
                .iter()
                .any(|(n, _)| n == self.vars.name(v))
    }

    /// Does a path of `code` hand over a captured record whole?  Every tail not named here has a
    /// store of its own or views a place, and neither is copied by a bind.
    fn hands_over_a_capture(&self, code: &Value) -> bool {
        match code.unspan() {
            Value::If(_, t, f) => self.hands_over_a_capture(t) || self.hands_over_a_capture(f),
            Value::Block(bl) if self.reads_a_captured_cell(bl) => true,
            Value::Block(bl) if !matches!(bl.result.base(), Type::Void | Type::Null) => {
                self.list_hands_over_a_capture(&bl.operators)
            }
            Value::Insert(ops) => self.list_hands_over_a_capture(ops),
            leaf => self.reads_a_capture_whole(leaf) || self.reads_a_cell_field(leaf),
        }
    }

    /// Is this block the read of a captured `S?` or `E?` that a closure WRITES?  Such a capture
    /// is a `__cell_` record holding the tagged slot (`@FR-L-CapWrite`), so the read of the whole
    /// variable is a tagged read of the cell's one field: `S?`'s names the field, `E?`'s the cell.
    fn reads_a_captured_cell(&self, bl: &crate::data::Block) -> bool {
        let Some(Value::Set(_, slot)) = bl.operators.first().map(Value::unspan) else {
            return false;
        };
        match bl.name {
            "nullable_slot_read" => self.reads_a_cell_field(slot),
            "enum_slot_read_named" => self.is_a_captured_cell(slot),
            _ => false,
        }
    }

    /// Is `v` the one field of a captured `__cell_` record?
    fn reads_a_cell_field(&self, v: &Value) -> bool {
        matches!(v.unspan(), Value::Call(d, args)
            if self.data.def(*d).name() == "OpGetField"
                && matches!(args.as_slice(), [cell, Value::Int(0), _]
                    if self.is_a_captured_cell(cell)))
    }

    /// Is `cell` a capture read whole whose slot holds a `__cell_` record?
    fn is_a_captured_cell(&self, cell: &Value) -> bool {
        if !self.reads_a_capture_whole(cell) {
            return false;
        }
        let Value::Call(_, read) = cell.unspan() else {
            return false;
        };
        let [Value::Var(c), Value::Int(at)] = read.as_slice() else {
            return false;
        };
        let Some(record) = self.vars.tp(*c).base().heap_def_nr() else {
            return false;
        };
        let kt = self.data.def(record).known_type();
        (0..self.data.attributes(record))
            .find(|&a| {
                i32::from(self.database.position(kt, &self.data.attr_name(record, a))) == *at
            })
            .and_then(|a| self.data.attr_type(record, a).base().heap_def_nr())
            .is_some_and(|held| self.data.def(held).label().starts_with("__cell_"))
    }

    /// [`Self::hands_over_a_capture`] of a statement list: its tail, or the bind of a `??` hoist
    /// the tail hands back.
    fn list_hands_over_a_capture(&self, ops: &[Value]) -> bool {
        let Some((tail, before)) = ops.split_last() else {
            return false;
        };
        self.hands_over_a_capture(tail)
            || before.iter().any(|op| {
                matches!(op.unspan(), Value::Set(v, rhs)
                    if self.hoist_is_handed_back(*v, tail) && self.hands_over_a_capture(rhs))
            })
    }

    /// Is `v` the temp a `??` binds its subject to, handed back by a path of `tail`?
    fn hoist_is_handed_back(&self, v: u16, tail: &Value) -> bool {
        v < self.vars.count()
            && crate::variables::is_discharge_hoist_name(self.vars.label(v))
            && Self::a_tail_is_var(tail, v)
    }

    fn a_tail_is_var(node: &Value, v: u16) -> bool {
        match node.unspan() {
            Value::Var(x) => *x == v,
            Value::If(_, t, f) => Self::a_tail_is_var(t, v) || Self::a_tail_is_var(f, v),
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|l| Self::a_tail_is_var(l, v)),
            Value::Insert(ops) => ops.last().is_some_and(|l| Self::a_tail_is_var(l, v)),
            _ => false,
        }
    }

    /// The walk behind [`Self::copy_captured_record`]: every tail that is a captured record read
    /// whole becomes its copy in `w`, and every block above one is typed as viewing it.
    fn copy_capture_tails(
        &mut self,
        code: &mut Value,
        w: u16,
        copied: &Type,
        named: &mut Vec<u16>,
    ) {
        if !self.hands_over_a_capture(code) {
            return;
        }
        match code {
            Value::Span(b) => self.copy_capture_tails(&mut b.1, w, copied, named),
            Value::If(_, t, f) => {
                self.copy_capture_tails(t, w, copied, named);
                self.copy_capture_tails(f, w, copied, named);
            }
            Value::Block(bl) if self.reads_a_captured_cell(bl) => {
                // The arm of the tag test that reads the payload; the other is the null sentinel.
                if let Some(Value::If(_, yes, no)) = bl.operators.last_mut().map(Value::unspan_mut)
                {
                    let present = if bl.name == "nullable_slot_read" {
                        yes
                    } else {
                        no
                    };
                    self.copy_into(present, w, copied);
                }
                if let Some(Value::Set(slot, _)) = bl.operators.first().map(Value::unspan) {
                    named.push(*slot);
                }
                bl.result = self.views_the_copy(&bl.result, w, &Value::Var(w), named);
            }
            Value::Block(bl) => {
                self.copy_list_capture_tails(&mut bl.operators, w, copied, named);
                if let Some(last) = bl.operators.last() {
                    bl.result = self.views_the_copy(&bl.result, w, last, named);
                }
            }
            Value::Insert(ops) => self.copy_list_capture_tails(ops, w, copied, named),
            leaf => self.copy_into(leaf, w, copied),
        }
    }

    /// Replace the record read `leaf` by its copy in `w`, an absent record staying absent.  The
    /// copy is a construction in a work-ref of its own, as `S { ..d }` is, and is named as one.
    fn copy_into(&mut self, leaf: &mut Value, w: u16, copied: &Type) {
        let kt = Value::Int(i32::from(
            self.data
                .def(copied.heap_def_nr().unwrap_or(u32::MAX))
                .known_type(),
        ));
        let src = std::mem::replace(leaf, Value::Null);
        let test = self.cl("OpRefIsNull", std::slice::from_ref(&src));
        let sentinel = self.cl("OpNullRefSentinel", &[]);
        let copy = crate::data::v_block(
            vec![
                crate::data::v_set(w, Value::Null),
                self.cl("OpDatabase", &[Value::Var(w), kt.clone()]),
                self.cl("OpCopyRecord", &[src, Value::Var(w), kt]),
                Value::Var(w),
            ],
            copied.clone(),
            if arm_copy_off() {
                "materialized_capture_bind"
            } else {
                "Object"
            },
        );
        *leaf = crate::data::v_if(test, sentinel, copy);
    }

    fn copy_list_capture_tails(
        &mut self,
        ops: &mut [Value],
        w: u16,
        copied: &Type,
        named: &mut Vec<u16>,
    ) {
        let Some((tail, before)) = ops.split_last_mut() else {
            return;
        };
        for op in before {
            if let Value::Set(v, rhs) = op.unspan_mut()
                && self.hoist_is_handed_back(*v, tail)
                && self.hands_over_a_capture(rhs)
            {
                self.copy_capture_tails(rhs, w, copied, named);
                let viewing = self.views_the_copy(self.vars.tp(*v), w, rhs, named);
                self.vars.set_type(*v, viewing);
            }
        }
        self.copy_capture_tails(tail, w, copied, named);
    }

    /// `tp` as the type of `value`, whose captured arms are now copies in `w`: it views `w`, and
    /// the closure record only where a tail of `value` still reads through it.
    fn views_the_copy(&self, tp: &Type, w: u16, value: &Value, named: &[u16]) -> Type {
        let mut deps = tp.depend();
        deps.retain(|d| !named.contains(d));
        if !self.a_tail_reads_the_closure(value) {
            deps.retain(|&d| self.vars.label(d) != "__closure");
        }
        if !deps.contains(&w) {
            deps.push(w);
        }
        tp.with_deps(&Deps::frame(deps))
    }

    fn a_tail_reads_the_closure(&self, value: &Value) -> bool {
        match value.unspan() {
            Value::If(_, t, f) => {
                self.a_tail_reads_the_closure(t) || self.a_tail_reads_the_closure(f)
            }
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|l| self.a_tail_reads_the_closure(l)),
            Value::Insert(ops) => ops.last().is_some_and(|l| self.a_tail_reads_the_closure(l)),
            Value::Var(v) => {
                *v < self.vars.count()
                    && self
                        .vars
                        .tp(*v)
                        .depend()
                        .iter()
                        .any(|&d| self.vars.label(d) == "__closure")
            }
            Value::Call(_, args) => args.iter().any(|a| {
                matches!(a.unspan(), Value::Var(v) if *v < self.vars.count()
                    && self.vars.label(*v) == "__closure")
                    || self.a_tail_reads_the_closure(a)
            }),
            _ => false,
        }
    }

    /// @PLN25 DN1 — does this branch value YIELD null at its tail? A bare `Value::Null`, or the
    /// typed-null sentinel a bare `null` lowers to when coerced to a scalar (`OpConv*FromNull`).
    /// Descends `Block`/`Insert`/`Span` to the tail. Used so an `if`/`match` whose branch is a
    /// bare null widens the result to `Optional(τ)` under DN1 (the absorbed-branch-null fix).
    ///
    /// A `Return`/`Drop` wrapper is deliberately NOT descended: the question is what this
    /// value hands to the JOIN, and a `return` hands it nothing — it leaves the function.
    /// The `scopes`-side siblings (`is_null_terminal`, `return_has_null_arm`) ask the same
    /// null question about a return EXPRESSION, where that wrapper is the subject rather
    /// than an escape, and pass through it.
    /// A lowered scalar `null` literal, `OpConv<τ>FromNull()`.  Deliberately NOT a reference's
    /// `OpNullRefSentinel()` or an enum's `OpConvEnumFromNull(<type>)`: those also appear inside
    /// LOWERED constructs (a comprehension's loop), and the walkers that ask this descend into
    /// lowered code, so a `[for …]` arm read as a null arm.  The heap case asks the arm's TYPE
    /// instead (`Type::Null` — only a literal `null` arm has it).
    fn is_null_literal_call(&self, d: u32, args: &[Value]) -> bool {
        if !args.is_empty() || (d as usize) >= self.data.definitions.len() {
            return false;
        }
        let n = self.data.def(d).name();
        n.starts_with("OpConv") && n.ends_with("FromNull")
    }

    /// Are the next tokens exactly `{ null }`?  Asked before an `if` arm is parsed, because
    /// after it the arm is its sibling's typed null and no longer SAYS null — and on the first
    /// pass a comprehension arm is a placeholder of the same shape, so no reading of the lowered
    /// code separates the two.  The source does.
    pub(super) fn branch_yields_null(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::Null => !self.first_pass,
            Value::Block(bl) if bl.name == FORWARD_CALL => false,
            // `@FR-C-Never` — a value behind a halt (`give_halt_a_value`) is never answered.
            Value::Block(bl) if behind_a_halt(&self.data, &bl.operators) => false,
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|o| self.branch_yields_null(o)),
            Value::Insert(ops) => ops.last().is_some_and(|o| self.branch_yields_null(o)),
            // A nested `if`/`else if` (and `match`, which lowers to nested `if`) yields null when
            // ANY arm does — descend both so `else if c { 6 } else { null }` widens the outer if.
            Value::If(_, then_b, else_b) => {
                self.branch_yields_null(then_b) || self.branch_yields_null(else_b)
            }
            Value::Call(d, args) => self.is_null_literal_call(*d, args),
            _ => false,
        }
    }

    /// `@FR-N-Join` on pass 1 — does an arm the SOURCE wrote as `null` make the join `τ?`?
    ///
    /// On pass 1 a bare `Value::Null` is two things: the `null` literal, and the placeholder of
    /// an expression pass 1 cannot type yet — a call to a function declared below the caller,
    /// which leaves no IR until pass 2.  [`Self::branch_yields_null`] and
    /// [`Self::arm_yields_direct_null`] therefore do not count a bare `Value::Null` on pass 1,
    /// and the arm's own record of what was written (`block_tail_null_literal`, a `null`-typed
    /// arm, `null_literal_arms`) answers instead.  Counting the placeholder joined `later(x)`
    /// with `false` to `boolean?`, and pass 1 keeps the type of an inferred local: `ok = if c
    /// { later(x) } else { false }` stayed `boolean?` and warned when returned as `boolean`
    /// (loft#2305).
    pub(super) fn first_pass_null_arm(first_pass: bool, written_null: bool) -> bool {
        first_pass && written_null
    }

    /// A `match` arm whose body is a bare `Value::Null` it was not WRITTEN as: on pass 1 the arm
    /// of a call pass 1 cannot type yet (`first_pass_null_arm`), typed `Unknown` where a written
    /// `null` arm is typed `Null`.  Taking the result type's null would make it a `null` arm.
    pub(super) fn is_placeholder_arm(first_pass: bool, tp: &Type) -> bool {
        first_pass && matches!(tp.base(), Type::Unknown(_))
    }

    /// A `match` arm that answers `null`: its body is the null and it is no placeholder.
    pub(super) fn is_null_arm(first_pass: bool, code: &Value, tp: &Type) -> bool {
        arm_body_is_null(code) && !Self::is_placeholder_arm(first_pass, tp)
    }

    /// @PLN25 DN1 — like [`Self::branch_yields_null`] but does NOT descend into a nested
    /// `Value::If` (a lowered `match`/`if`). Used by the enum-`match` arm-widening: an arm
    /// whose value is a DIRECT bare null (`=> null`, lowered to `OpConv*FromNull`, or a block
    /// ending in one) must widen the match; but an arm whose value is a NESTED match carries
    /// its own nullability in `a.tp` (folded into `result_type` by the arm-join), and
    /// descending into its lowered chain would hit its synthesised unreachable
    /// `OpConv*FromNull` default and falsely widen (p54).
    ///
    /// A `Return`/`Drop` wrapper is deliberately NOT descended: the question is what this
    /// value hands to the JOIN, and a `return` hands it nothing — it leaves the function.
    /// The `scopes`-side siblings (`is_null_terminal`, `return_has_null_arm`) ask the same
    /// null question about a return EXPRESSION, where that wrapper is the subject rather
    /// than an escape, and pass through it.
    pub(super) fn arm_yields_direct_null(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::Null => !self.first_pass,
            Value::Block(bl) if bl.name == FORWARD_CALL => false,
            Value::Block(bl) if behind_a_halt(&self.data, &bl.operators) => false,
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|o| self.arm_yields_direct_null(o)),
            Value::Insert(ops) => ops.last().is_some_and(|o| self.arm_yields_direct_null(o)),
            Value::Call(d, args) => self.is_null_literal_call(*d, args),
            _ => false,
        }
    }

    /// `@FR-N-Join` for a `null` arm: does joining `null` with a value of type `tp` make the
    /// result `tp?`?  The one home for the question, asked by every construct that can join a
    /// `null` arm — an `if`, and a `match` over an enum, a scalar, a tuple or a vector.
    ///
    /// Every type with a `τ?` (`data::has_null`, `(N-Opt)`) — a scalar, a struct, a collection,
    /// an enum.  It was the scalars only, on the premise *"heap types stay nullable"*: that a
    /// struct or a collection already holds null without a `?`.  `(N-Opt)` says the opposite, and
    /// the cost was concrete — `a = if c { null } else { [..] }` typed `a` non-null, so
    /// `(Col-Insert-Absent)` did not apply and `a += [x]` was lost (loft#1714, `D-types-5`).
    /// Measured before the change over the corpus, the libraries, the consumers and the
    /// registry: the programs it reaches are functions declared `-> T` whose branch returns
    /// `null`, which now warn as `(N-Store)` says.
    pub(crate) fn null_arm_widens(tp: &Type) -> bool {
        Self::is_non_null_scalar(tp)
            || (crate::data::has_null(tp)
                && !matches!(
                    tp,
                    Type::Optional(_)
                        | Type::Void
                        | Type::Null
                        | Type::Never
                        | Type::Unknown(_)
                        | Type::RefVar(_)
                ))
    }

    /// @PLN25 DN1 — widen a value's result type to `Optional(τ)` when its lowered `code` yields a
    /// bare null and `tp` is a non-null scalar. Safe ONLY where there is no SYNTHESISED unreachable
    /// `OpConv*FromNull` default (a scalar `match` whose `_` arm is user-written, an `if`); an enum
    /// `match` must instead inspect its USER `arms` (its exhaustive default is a false positive).
    pub(super) fn dn1_widen_branch_null(&self, tp: Type, code: &Value) -> Type {
        if crate::keys::pln25_dn1_enabled()
            && Self::is_non_null_scalar(&tp)
            && self.branch_yields_null(code)
        {
            Type::optional(tp)
        } else {
            tp
        }
    }

    /// `@FR-L-Null-Which` — an arm whose value is a tagged nullable slot, read through its tag at
    /// its LEAVES (`read_through_tag`): a block's last operator, both arms of a nested `if` (an
    /// `else if` chain), so a condition is never evaluated twice and only places are re-read.  A
    /// leaf already in the pointer's spelling (a `null`, a pointer) is left alone.  `tp` becomes
    /// the pointer type where any leaf moved.
    pub(super) fn read_arm_through_tag(&mut self, arm: &mut Value, tp: &mut Type) {
        let slot = tp.clone();
        let Some((_, pointer)) = self.tagged_pointer_type(&slot) else {
            return;
        };
        self.read_leaves_through_tag(arm, &slot);
        *tp = pointer;
    }

    fn read_leaves_through_tag(&mut self, v: &mut Value, slot: &Type) {
        match v.unspan_mut() {
            Value::Block(bl) if bl.name != "NullableSome" => {
                if let Some(last) = bl.operators.last_mut() {
                    self.read_leaves_through_tag(last, slot);
                }
                if let Some((_, pointer)) = self.tagged_pointer_type(&bl.result) {
                    bl.result = pointer;
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    self.read_leaves_through_tag(last, slot);
                }
            }
            Value::If(_, then_v, else_v) => {
                self.read_leaves_through_tag(then_v, slot);
                self.read_leaves_through_tag(else_v, slot);
            }
            // A leaf that leaves the function answers nothing here.
            Value::Null | Value::Return(_) => {}
            Value::Call(d, _) if self.data.def(*d).name() == "OpNullRefSentinel" => {}
            other => {
                let mut t = slot.clone();
                self.read_through_tag(other, &mut t);
            }
        }
    }

    /// Do the two arm types of a join spell one `S?` two ways — a tagged slot beside the pointer,
    /// a plain `S` (`{ f = made(); f }`) or a `null`?  Then the slot arm is read through its tag (`read_arm_through_tag`).
    pub(super) fn mixed_null_spellings(
        &self,
        slot: &Type,
        other: &Type,
        other_is_null: bool,
    ) -> bool {
        let Some((_, pointer)) = self.tagged_pointer_type(slot) else {
            return false;
        };
        other_is_null
            || matches!(other.base(), Type::Null)
            || (self.tagged_pointer_type(other).is_none()
                && other.base().without_deps() == pointer.base().without_deps())
    }

    /// Is `slot` a tagged `__nullable<S>` and the sibling arm's type the plain `S`?
    pub(super) fn slot_beside_dense(&self, slot: &Type, sibling: &Type) -> bool {
        self.tagged_pointer_type(sibling).is_none()
            && !matches!(sibling, Type::Optional(_))
            && self
                .tagged_pointer_type(slot)
                .is_some_and(|(_, p)| p.base().without_deps() == sibling.without_deps())
    }

    /// `@FR-L-Null-Which` — is `arm` a record or the pointer `S?` beside a `match` whose arms so
    /// far answer the tagged slot of that `S`?  The join is the pointer: the arm stands as it is
    /// and the slot arms are read through their tag ([`Self::arm_takes_join`]).  Held to the
    /// slot's spelling, the record was read a tag's width past its start.  In a `-> &τ?` place
    /// return every arm is a slot, so none is.
    pub(super) fn slot_match_pointer(&self, so_far: &Type, arm: &Type) -> Option<Type> {
        let (_, pointer) = self.tagged_pointer_type(so_far)?;
        let returned = if self.context == u32::MAX {
            Type::Unknown(0)
        } else {
            self.data.def(self.context).returned().clone()
        };
        (self.tagged_pointer_type(arm).is_none()
            && arm.base().without_deps() == pointer.base().without_deps()
            && self.return_leaves_its_slot(&returned))
        .then_some(pointer)
    }

    /// What an `if`/`match` arm contributes to its branch JOIN: the deps it borrows from
    /// OUTSIDE itself (loft#978).
    ///
    /// A dep naming a store the arm's own body MINTS is that arm's ownership marker, not
    /// a borrow: `[]` lowers to `OpDatabase(__vdb_N, …)` and the value types as a dep on
    /// `__vdb_N`, which is how it says *I own this store*. Joining that into a sibling's
    /// type publishes it as something the joined value VIEWS, and the return machinery
    /// then reads the result as a view of a local — a different delivery question, and
    /// one with no answer here (`deliver`'s return went from `["__retbuf", "e"]` to an
    /// unresolvable `["??"]`).
    ///
    /// Only the CONTRIBUTED side is filtered. The arm the result type is taken from
    /// keeps its own marker, because that is what says which store the result owns.
    /// Enforces @FR-O-Complete for the arm side: what an arm CONTRIBUTES to the
    /// join's borrow set.  The join's own owned-vs-borrowed reconciliation lives in
    /// [`Type::joined_deps`], which cites the same rule.
    pub(super) fn arm_join_type(&self, arm: &Value, tp: &Type) -> Type {
        let Some(deps) = tp.borrow_deps() else {
            return tp.clone();
        };
        if deps.is_empty() {
            return tp.clone();
        }
        let minted = crate::use_analysis::minted_vars(&self.data, arm);
        if minted.is_empty() {
            return tp.clone();
        }
        let mut kept = deps.clone();
        // A lambda arm mints its CLOSURE RECORD, and a fn-ref's dep on that record is not a
        // borrow the join's owner takes over: it names the record the fn-ref holds, which the
        // scope sweep reads to release the fn-ref and its record once (`fnref_stand_down`).
        // Dropped here, a `match` of lambdas carried only its FIRST arm's record (that arm
        // settles the type unfiltered), while the `if` twin, which filters nothing, carried
        // both; the second arm's record was then released by its own variable and again
        // through the fn-ref (`@FR-H-FreeTwice`, attic 1469 `both_local`).
        // `LOFT_NO_MATCH_ARM_RECORD_DEP=1` drops it again.
        let fn_ref = matches!(tp.base(), Type::Function(..))
            && !crate::env_once!(std::env::var_os("LOFT_NO_MATCH_ARM_RECORD_DEP").is_some());
        // A TEMPLATE arm's record is its builder's, `__fmt_N`, which the frame releases: the arm
        // lends it (`@FR-F-Target-Pos`), where a literal's `__ref_p2_N` hands its record over.
        // Dropped here, `match n { 0 => Cmd { … }, _ => "b{n}" }` typed the join an owner, and
        // the binding and the builder each released the record (`@FR-H-FreeTwice`).
        // `LOFT_NO_MATCH_ARM_TEMPLATE_DEP=1` drops it again.
        let template =
            !crate::env_once!(std::env::var_os("LOFT_NO_MATCH_ARM_TEMPLATE_DEP").is_some());
        // An arm that answers a PART of a record it mints (`_ => { ey(k).e.tp }`, whose inner
        // record is copied out into `__ref_N`) lends that record: the frame keeps and releases it
        // (`@FR-O-Borrow`).  Dropped here, a join whose first arm owns its answer read as the owner
        // of the part too, and the record was released twice (`@FR-H-FreeTwice`, loft#3429).
        // `LOFT_NO_MATCH_ARM_PART_DEP=1` drops it again.
        let part = !crate::env_once!(std::env::var_os("LOFT_NO_MATCH_ARM_PART_DEP").is_some());
        kept.retain(|v| {
            !minted.contains(v)
                || (fn_ref && self.vars.label(*v).starts_with("___clos_"))
                || (template && self.vars.label(*v).starts_with("__fmt_"))
                || (part && Self::hands_up_a_part_of(&self.data, arm, *v))
        });
        if kept.len() == deps.len() {
            return tp.clone();
        }
        tp.rewrap_deps(&kept)
    }

    /// Does `arm`, or a branch of it, answer a place inside the store `v` holds?  An arm that
    /// answers a list literal whole hands its store over, so the literal counts as `v` only where
    /// a place is read out of it.
    fn hands_up_a_part_of(data: &crate::data::Data, arm: &Value, v: u16) -> bool {
        // A block's last value, or what the local it names was set to in the block (`_ncr_1`).
        fn tail<'a>(ops: &'a [Value], asks: &dyn Fn(&'a Value) -> bool) -> bool {
            ops.split_last().is_some_and(|(last, before)| {
                asks(last)
                    || matches!(last.unspan(), Value::Var(held) if before.iter().any(|op| {
                        matches!(op.unspan(), Value::Set(w, read) if w == held && asks(read))
                    }))
            })
        }
        let part = |value: &Value| Self::hands_up_a_part_of(data, value, v);
        match arm.unspan() {
            Value::Block(bl) => bl.name != "Vector" && tail(&bl.operators, &part),
            Value::Insert(ops) => tail(ops, &part),
            Value::If(_, t, f) => part(t) || part(f),
            Value::Call(d, args) if crate::use_analysis::names_a_place(data, *d) => {
                args.first().is_some_and(|base| match base.unspan() {
                    Value::Var(held) => *held == v,
                    Value::Block(bl) => tail(&bl.operators, &|value| {
                        matches!(value.unspan(), Value::Var(held) if *held == v) || part(value)
                    }),
                    _ => part(base),
                })
            }
            _ => false,
        }
    }

    /// Fold one `match`/`if` arm into the branch JOIN — the deps it contributes
    /// ([`arm_join_type`](Self::arm_join_type)) and its NULLABILITY.
    ///
    /// `joined_deps` keeps the shape of the type it is called on, which is the FIRST arm's, and
    /// merges only the borrow set. That is right for the shape and wrong for the `?`:
    /// `(N-Join)` says a join has type `⨆ᵢ τᵢ`, *made OPTIONAL iff some `τᵢ` is optional*, and
    /// a later arm's `Optional` was being dropped rather than joined. `x: integer = match k
    /// { 9 => { 1 }, _ => { maybe(k) } }` typed the join `integer`, so the destination's
    /// `(N-Store)` teeth had nothing to bite and a declared non-null slot held null with no
    /// diagnostic on either backend (loft#1103, `types.md` D-Null-Join).
    ///
    /// A `null` LITERAL in the same arm was always caught, by the DN1 walkers that match the
    /// `OpConv*FromNull` node it lowers to. A nullable-TYPED value produces no null-shaped node
    /// at all, so nothing asked about it. Asking the TYPE is the spelling-free form of that
    /// question, which is why it belongs here rather than beside another walker.
    ///
    /// One home for the fact because there are SIX arm sites — the ordinary arm, the wildcard,
    /// the struct and enum arms, the vector-match arm — and a per-site fix would answer the
    /// same question six times and drift at the first one anybody forgets. `Void` / `Null` arms
    /// are left alone: they carry no type of their own to contribute, and the DN1 walkers own
    /// the bare-`null` arm.
    /// Do a `match`'s settled result type and one arm's type agree?
    ///
    /// [`match_arm_types_unify`] modulo ownership, plus the one case the JOIN creates:
    /// once an arm has widened the result to an enum ([`Self::join_arm_into`]), a later
    /// arm naming one of that enum's VARIANTS agrees with it — `@FR-C-Var` licenses
    /// `Reference(S) ⤳ Enum(E)` exactly there.  The arm keeps its own variant type on
    /// purpose (`arm_joins_to_enum` returns before converting it, so the join can still
    /// see the two differ), which is why the gate cannot read the arm's type alone.
    /// Both sides are peeled (`@FR-N-Shape`): an optional enum result (`E?`) meets its
    /// variant as `E` does, and whether the join is optional is `join_arm_into`'s question
    /// (loft#2315).
    pub(super) fn match_arms_unify(&self, result: &Type, arm: &Type) -> bool {
        match_arm_types_unify(result, arm)
            // `@FR-N-Join`: an optional result meets a present arm of its base — a block arm
            // whose value is a local, which no expected type converted (loft#2493).
            || (matches!(result, Type::Optional(_))
                && !matches!(arm, Type::Optional(_))
                && match_arm_types_unify(result.base(), arm))
            || matches!(
                (self.variant_parent_enum(arm), result.base()),
                (Some(Type::Enum(a, _, _)), Type::Enum(b, _, _)) if a == *b
            )
    }

    /// Does this ARM join to an enum rather than convert to what its siblings have
    /// settled on so far?
    ///
    /// @FR-C-Var licenses `Reference(S) ⤳ Enum(E)` for each variant and nothing between
    /// two of them, so wherever the siblings have settled on ONE variant, "does this arm
    /// convert to that?" is the wrong question for two kinds of arm: another variant of
    /// the same enum, and the ENUM itself.  Both join to the enum, which is wider than the
    /// expected type, so `convert` is asked in the direction the rules do not license and
    /// answers *"expected Circle, got Sh"* for a join that is admissible (loft#1117 for the
    /// variant, loft#1390 for the enum — `match e { Circle{r} => Circle{r: r + 1}, _ => e }`,
    /// where `_ => e` is the binding this very statement assigns).
    ///
    /// One home with the site that DECIDES the join ([`Self::joins_to_enum`], read by
    /// `parse_if` and by [`Self::join_arm_into`]): an arm accepted here must be an arm the
    /// join widens for, or a slot declared as one variant ends up holding another.
    /// The SAME variant twice is not such a pair — that conversion is reflexive and takes
    /// the ordinary path.
    pub(super) fn arm_joins_to_enum(&self, arm: &Type, expected: &Type) -> bool {
        self.variant_parent_enum(expected)
            .is_some_and(|e| self.joins_to_enum(&e, expected, arm))
    }

    /// `@FR-I-Widen` / `(C-Num)` — the numeric JOIN of two arms when `narrow` widens to
    /// `wide`: `integer ⊔ float = float`, `integer ⊔ single = single`, `single ⊔ float =
    /// float`, optional when either arm is (`@FR-N-Join`).  `None` when nothing widens — the
    /// same type, a pair `(C-Num)` does not relate, or `wide` the narrower of the two.
    ///
    /// The join is the least type containing both arms, so it cannot depend on which arm was
    /// written first: `if c { 2.5 } else { 1 }` was `float` while `if c { 1 } else { 2.5 }`
    /// was refused *"expected integer, got float on else"*, because only the else arm was
    /// converted to its sibling and `float ⤳ integer` is no conversion (loft#1793).  The
    /// sites that decide a join — `parse_if`, `join_arm_into` — ask this, and the arm tail
    /// that meets a sibling keeps its own type where this answers (`block_result`).
    pub(super) fn numeric_join(narrow: &Type, wide: &Type) -> Option<Type> {
        let widens = matches!(
            (narrow.base(), wide.base()),
            (Type::Integer(_), Type::Float | Type::Single) | (Type::Single, Type::Float)
        );
        if !widens {
            return None;
        }
        let joined = wide.base().clone();
        Some(
            if matches!(narrow, Type::Optional(_)) || matches!(wide, Type::Optional(_)) {
                Type::optional(joined)
            } else {
                joined
            },
        )
    }

    /// `@FR-I-Join` — the type an arm is parsed EXPECTING, given the type its siblings answered
    /// in.  An integer sibling's RANGE is that sibling's, not the construct's: an arithmetic
    /// arm (`@FR-N-Arith`) answers a range narrower than its siblings, and expecting it of the
    /// next arm refused `-1` beside `a * 100 + z`.  The arms join ([`Self::integer_arm_union`])
    /// and the destination checks the joined range, so an integer expectation is the full
    /// `integer`; every other type is expected as it is.
    ///
    /// A NAMED width (`u8`, `i16` — a `forced_size`) is the SIBLING's own declaration, not
    /// the construct's: `if t { a } else { b }` over `a: u8`, `b: i8` joins to their union
    /// (loft#2066).  It expects nothing of the next arm, so that arm keeps its own type — the
    /// full `integer` would convert it at its tail and two `u8` arms would join to `integer`.
    /// A destination that names a width checks the join at its own store, so
    /// `c: u8 = if … { a } else { a + b }` is still refused there.
    /// `@FR-L-Null-Which` — [`Self::arm_expectation`], with a tagged `__nullable<S>` sibling
    /// expecting the POINTER: a join is a value, not a slot, so an arm built to the sibling's
    /// type (`T { … }`) is a record of its own, and the slot arm is read through its tag at the
    /// join (`mixed_null_spellings`).  Built to the slot's spelling, the literal became a slot
    /// record of the function's own; a return handed out its tag byte as the record, then a
    /// view into a record the function freed.  Two slot arms keep the slot's spelling.  In
    /// a `-> &τ?` place return every arm is a slot the caller writes through, so the slot's
    /// spelling is the expectation there (`Parser::return_leaves_its_slot`).
    pub(super) fn sibling_arm_expectation(&self, sibling: &Type) -> Type {
        let returned = if self.context == u32::MAX {
            Type::Unknown(0)
        } else {
            self.data.def(self.context).returned().clone()
        };
        match self.tagged_pointer_type(sibling) {
            Some((_, pointer)) if self.return_leaves_its_slot(&returned) => pointer,
            _ => self.arm_expectation(sibling),
        }
    }

    pub(super) fn arm_expectation(&self, sibling: &Type) -> Type {
        match sibling.base() {
            Type::Function(..) => self.sibling_function(sibling),
            Type::Integer(_) if matches!(sibling, Type::Optional(_)) => {
                Type::optional(crate::data::I64.clone())
            }
            // A NAMED width is the sibling's own declaration: the next arm answers in its own
            // type and the two join (loft#2066).
            Type::Integer(sp) if sp.forced_size.is_some() => Type::Unknown(0),
            Type::Integer(_) => crate::data::I64.clone(),
            _ => sibling.clone(),
        }
    }

    /// loft#2066, `@FR-I-Lit` with `@FR-I-Join` — an arm beside a NAMED-width sibling answers in
    /// that width when every value it can take fits it (`int_range`: a constant, a narrower
    /// width, a mask), as it did when the sibling was its expectation: `if t { a } else { 0 }`
    /// over `a: u8` is a `u8`.  `None` for any other arm, which joins (`integer_arm_union`).
    pub(super) fn arm_fits_named_width(
        &self,
        sibling: &Type,
        arm: &Value,
        arm_tp: &Type,
    ) -> Option<Type> {
        if matches!(sibling, Type::Optional(_)) || matches!(arm_tp, Type::Optional(_)) {
            return None;
        }
        let (Type::Integer(sp), Type::Integer(_)) = (sibling.base(), arm_tp.base()) else {
            return None;
        };
        sp.forced_size?;
        if arm_tp == sibling {
            return None;
        }
        let (lo, hi) = self.int_range(arm)?;
        (lo >= i64::from(sp.min) && hi <= sp.max).then(|| sibling.clone())
    }

    /// `@FR-I-Join` — an arm that is no number beside one of a NAMED width.  The sibling asks
    /// nothing of it ([`Self::arm_expectation`]), so it is asked here: `if c { a } else { "t" }`
    /// over `a: i32` read the text as a number.
    pub(super) fn misfits_named_width(sibling: &Type, arm: &Type) -> bool {
        matches!(sibling.base(), Type::Integer(sp) if sp.forced_size.is_some())
            && !matches!(
                arm.peel_link().base(),
                Type::Integer(_)
                    | Type::Float
                    | Type::Single
                    | Type::Character
                    | Type::Null
                    | Type::Never
                    | Type::Void
                    | Type::Unknown(_)
            )
    }

    pub(super) fn refuse_misfit(
        &mut self,
        context: &str,
        arm: &Type,
        sibling: &Type,
        at: &Position,
    ) {
        if !self.first_pass {
            self.refuse_convert(context, arm, sibling, at);
            self.arm_convert_reported = true;
        }
    }

    /// `@FR-I-Join` — two integer arms join to the UNION of their ranges, optional when either
    /// is (`@FR-N-Join`); `None` when either arm is not an integer, or the ranges are one.
    pub(super) fn integer_arm_union(&self, a: &Type, b: &Type) -> Option<Type> {
        let (Type::Integer(x), Type::Integer(y)) = (a.base(), b.base()) else {
            return None;
        };
        if x == y {
            return None;
        }
        // @PLN204 — under the 32-bit regime two 32-bit arms join to a 32-bit value: the
        // union of their ranges without a forced width would read as the plain (64-bit)
        // `integer` whenever it spans the whole `i32` range.  Only while that union stays
        // inside i32 (`@FR-W-Op`'s "32-bit"): an `i32` arm and a `u32` arm are both four
        // bytes, but their union needs 33 bits, and forced to four the C backend held it in
        // an `int32_t` that cut the `u32` arm's value.
        let (min, max) = (x.min.min(y.min), x.max.max(y.max));
        let forced_size = if self.data.width32()
            && x.is_width32()
            && y.is_width32()
            && max <= i64::from(i32::MAX)
        {
            std::num::NonZeroU8::new(4)
        } else {
            None
        };
        let base = Type::Integer(crate::data::IntegerSpec {
            min,
            max,
            forced_size,
            ..*x
        });
        Some(
            if matches!(a, Type::Optional(_)) || matches!(b, Type::Optional(_)) {
                Type::optional(base)
            } else {
                base
            },
        )
    }

    /// Do a then-arm and an else-arm join to `enum_tp` rather than to the then-arm's own
    /// variant?
    ///
    /// True when the else arm is a DIFFERENT variant of the same enum, or the enum itself.
    /// False for the same variant (nothing widened), and false for a `Void` / `Never` /
    /// `Null` else arm — a diverging or valueless arm states no type to join with, and an
    /// `else if` chain deliberately keeps its shape out of `false_type` (loft#936).
    pub(super) fn joins_to_enum(
        &self,
        enum_tp: &Type,
        true_type: &Type,
        false_type: &Type,
    ) -> bool {
        let Type::Enum(e, _, _) = enum_tp else {
            return false;
        };
        // Through `Rewritten`, as `variant_parent_enum` reads it, and through `?`
        // (`@FR-N-Shape`).
        let (then_tp, else_tp) = (true_type.unrewritten(), false_type.unrewritten());
        match (then_tp.base(), else_tp.base()) {
            // A sibling variant, and only a sibling: the arm's def must belong to THIS
            // enum.  The acceptance sites read this predicate too (`arm_joins_to_enum`),
            // so an unrelated struct reaching it would be waved past the conversion it
            // has to fail rather than widened.
            (Type::Reference(a, _), Type::Reference(b, _)) => {
                a != b
                    && matches!(self.data.def_type(*b), DefType::EnumValue)
                    && self.data.def(*b).parent == *e
            }
            (_, Type::Enum(f, _, _)) => f == e,
            _ => false,
        }
    }

    /// Does `tp` name one VARIANT of a struct-enum?  [`Self::variant_parent_enum`]'s
    /// question without building the answer, for the predicates asked of every arm.
    fn names_variant(&self, tp: &Type) -> bool {
        let mut tp = tp.base();
        while let Type::Rewritten(inner) = tp {
            tp = inner;
        }
        matches!(tp, Type::Reference(d, _)
            if matches!(self.data.def_type(*d), DefType::EnumValue)
                && self.data.def(*d).parent != u32::MAX)
    }

    /// The ENUM a variant type belongs to — `Some(Enum(E))` for a `Reference(S)` whose def
    /// is one of `E`'s variants, `None` for anything else.
    ///
    /// @FR-C-Var is the rule: `Reference(S) ⤳ Enum(E)` when `S ∈ variants(E)`, and there is
    /// no conversion between two SIBLING variants.  So wherever one variant's type would be
    /// handed to a position that another variant may also fill, this is the type to hand
    /// down instead.  The deps travel with it: which store the value borrows is not changed
    /// by naming its type more widely.
    ///
    /// `Definition::parent` makes this O(1) — a variant records its enum — so it is cheap
    /// enough to ask on every `if` that yields a record.
    ///
    /// Through `Rewritten`: the marker says a value is built in place (loft#943) and what it
    /// IS stays the variant.  Pass 1 marks a variant literal this way and pass 2 does not, so
    /// stopping at the marker made the two passes join `if c { Circle {…} } else { Sq {…} }`
    /// differently — pass 1 accepted `Sq` AS a `Circle` (`@FR-T-Syn`, D-types-24).  A `τ?` is
    /// NOT peeled here: whether the slot may be absent is the caller's to carry.
    pub(super) fn variant_parent_enum(&self, tp: &Type) -> Option<Type> {
        Self::enum_of_variant(&self.data, tp)
    }

    /// [`Self::variant_parent_enum`] of `data`'s definitions.
    pub(super) fn enum_of_variant(data: &crate::data::Data, tp: &Type) -> Option<Type> {
        let mut tp = tp;
        while let Type::Rewritten(inner) = tp {
            tp = inner;
        }
        // `.base()` — `Sq?` is a variant of `Shape` as `Sq` is (`@FR-N-Shape`); whether the
        // joined value may be absent is the join's own question, answered from its arms.
        let Type::Reference(d, deps) = tp.base() else {
            return None;
        };
        let def = data.def(*d);
        if !matches!(data.def_type(*d), DefType::EnumValue) || def.parent == u32::MAX {
            return None;
        }
        Some(Type::Enum(def.parent, true, deps.clone()))
    }

    /// A tuple type with every member that names a VARIANT widened to that variant's enum,
    /// nested tuples included — `None` when no member does.  A vector ELEMENT is a record of
    /// the enum whichever variant it holds (`[Circle {…}]` is a `vector<Shape>`), so an
    /// inferred literal's tuple element takes the same type for its variant members
    /// (`@FR-C-Var` through `@FR-C-Tuple`), and a later element or append naming another
    /// variant then lands in the slot it would have as a bare element.
    pub(super) fn widen_variant_members(&self, tp: &Type) -> Option<Type> {
        let Type::Tuple(elems) = tp.base() else {
            return None;
        };
        // Asked of every tuple element of every inferred literal, so answer "nothing to widen"
        // without building anything.
        if !elems
            .iter()
            .any(|e| self.names_variant(e.base()) || matches!(e.base(), Type::Tuple(_)))
        {
            return None;
        }
        let mut widened = false;
        let out: Vec<Type> = elems
            .iter()
            .map(|e| {
                if let Some(en) = self.variant_parent_enum(e.base()) {
                    widened = true;
                    if matches!(e, Type::Optional(_)) {
                        Type::optional(en)
                    } else {
                        en
                    }
                } else if let Some(inner) = self.widen_variant_members(e) {
                    widened = true;
                    inner
                } else {
                    e.clone()
                }
            })
            .collect();
        widened.then_some(Type::Tuple(out))
    }

    /// Is a tuple arm type still OPEN to its siblings, so the first arm does not pin it?
    ///
    /// Two members leave it open.  A `null` member (loft#1682): `(null, integer)` is what a
    /// tuple literal with a `null` element synthesises, and nothing converts a concrete member
    /// to `null` — a bare `null` arm has long taken the carve-out that lets the sibling decide
    /// (`parse_if`, `match_arm_expected`), and this is the same fact one level down, so
    /// `if z { (null, 3) } else { (4, 5) }` joins to `(integer?, integer)` (`@FR-T-Chk`,
    /// `@FR-I-Join`) exactly as the reversed order always has.  And a member naming one
    /// VARIANT of an enum: a sibling naming another variant widens it to the enum
    /// (`@FR-C-Var`), which converts nothing between two variants, so checking the sibling
    /// against the first arm refused `if c { (Circle {…}, 1) } else { (Square {…}, 2) }` even
    /// into a declared `(Shape, integer)`.  Either way the arms meet in `join_tuple_arms`.
    pub(super) fn tuple_join_open(&self, tp: &Type) -> bool {
        matches!(tp.base(), Type::Tuple(elems) if elems.iter().any(|e| {
            matches!(e.base(), Type::Null) || self.names_variant(e.base()) || self.tuple_join_open(e)
        }))
    }

    /// loft#1682 — the ELEMENT-WISE join of two tuple arm types: `null ⊔ τ = τ?`
    /// (`@FR-I-Join`'s `?` rides the join), two nulls stay `null` for the destination to
    /// settle, equal members keep their type, and two sibling variants join to their enum
    /// (`@FR-C-Var`, as `parse_if` does for a whole arm).  `None` where the shapes differ
    /// or a member pair joins to nothing, which keeps the refusal the caller would have made.
    pub(super) fn join_tuple_arms(&self, a: &Type, b: &Type) -> Option<Type> {
        let (Type::Tuple(ea), Type::Tuple(eb)) = (a.base(), b.base()) else {
            return None;
        };
        if ea.len() != eb.len() {
            return None;
        }
        let mut out = Vec::with_capacity(ea.len());
        for (x, y) in ea.iter().zip(eb.iter()) {
            // The null tests peel (`@FR-N-Shape`); the arms below keep the members as written,
            // so a join answers with the spelling the arm gave it.
            let j = match (x.base(), y.base()) {
                (Type::Null, Type::Null) => Type::Null,
                (Type::Null, _) => Type::optional(y.clone()),
                (_, Type::Null) => Type::optional(x.clone()),
                _ => match (x, y) {
                    // The member test is `is_equal`, not `==`: a payload binding's `integer`
                    // and a literal's carry different specs and are one type to the join,
                    // which keeps the first arm's spelling as the whole-arm join does.  Not
                    // the arms' `match_arm_types_unify` either — that is `is_same`, a KIND
                    // test to which any two records are one type, so `(Circle, 1)` joined
                    // `(Tri, 2)` or `(P, 2)` and the second arm was read at the first's offsets.
                    (x, y) if x == y || x.is_equal(y) => x.clone(),
                    // A nested tuple joins by the same rule, member by member.
                    (x, y) if matches!((x.base(), y.base()), (Type::Tuple(_), Type::Tuple(_))) => {
                        self.join_tuple_arms(x, y)?
                    }
                    // Through the `?` (`@FR-N-Shape`): a member a sibling left optional joins
                    // by its base, and the join stays optional (`@FR-N-Join`).
                    (x, y)
                        if x.base().is_equal(y.base())
                            && (matches!(x, Type::Optional(_))
                                || matches!(y, Type::Optional(_))) =>
                    {
                        Type::optional(x.base().clone())
                    }
                    // The member is the enum already and the arm names one of its variants:
                    // the enum is the join, unchanged (`@FR-C-Var`).
                    (x, y)
                        if matches!(
                            (x.base(), self.variant_parent_enum(y.base())),
                            (Type::Enum(a, true, _), Some(Type::Enum(b, _, _))) if *a == b
                        ) =>
                    {
                        if matches!(y, Type::Optional(_)) && !matches!(x, Type::Optional(_)) {
                            Type::optional(x.clone())
                        } else {
                            x.clone()
                        }
                    }
                    (x, y) => match self.variant_parent_enum(x.base()) {
                        Some(enum_tp) if self.joins_to_enum(&enum_tp, x.base(), y.base()) => {
                            if matches!(x, Type::Optional(_)) || matches!(y, Type::Optional(_)) {
                                Type::optional(enum_tp)
                            } else {
                                enum_tp
                            }
                        }
                        _ => return None,
                    },
                },
            };
            out.push(j);
        }
        Some(Type::Tuple(out))
    }

    /// loft#1682 — convert an arm's TAIL value from the type it synthesised to the join the
    /// arms settled on, the way a bare-`null` then arm is replaced by the join's null.  A
    /// block converts its last statement (a divergent block has no tail) and records the
    /// join as its result; a bare expression arm converts itself.
    ///
    /// Answers the type the arm has now: the join, with the work-ref the arm was built into where the
    /// join is a tuple's record (`box_sibling_tuple`).
    pub(super) fn convert_arm_tail(&mut self, code: &mut Value, from: &Type, to: &Type) -> Type {
        if self.slot_match_pointer(from, to).is_some() {
            let mut t = from.clone();
            self.read_arm_through_tag(code, &mut t);
            return to.clone();
        }
        if let Value::Block(bl) = code.unspan_mut() {
            let mut now = to.clone();
            if let Some(p) = bl.operators.len().checked_sub(1)
                && !is_block_divergent(&bl.operators)
            {
                let mut tail = std::mem::replace(&mut bl.operators[p], Value::Null);
                now = self.convert_arm_tail(&mut tail, from, to);
                bl.operators[p] = tail;
            }
            bl.result = now.clone();
            return now;
        }
        if let Some(w) = self.box_sibling_tuple(from, to, code) {
            return to.with_deps(&Deps::frame1(w));
        }
        self.convert(code, from, to);
        to.clone()
    }

    /// `@FR-T-Record`, `@FR-M-Total` — an arm that answers a tuple on the stack beside a sibling
    /// that answers the same tuple as its record (a call's, loft#1350) is built into a record of
    /// its own, so every arm hands on one kind of value.  A member that goes into its sibling's
    /// whole is converted on the way, as a returned tuple's is (`@FR-C-Tuple`).  Asked by an arm in
    /// braces (`block_result`) and by one without (`parse_match_arm_body`).  Answers the work-ref
    /// that holds the record; `None` leaves the arm as it is, a tuple of another shape above all,
    /// which the caller refuses.
    pub(super) fn box_sibling_tuple(
        &mut self,
        tp: &Type,
        sibling: &Type,
        arm: &mut Value,
    ) -> Option<u16> {
        let read = self.read_other_record(tp, sibling, arm);
        let tp = read.as_ref().unwrap_or(tp);
        let (Type::Tuple(elems), Type::Reference(record, _)) = (tp.base(), sibling.base()) else {
            return None;
        };
        // (Neither is a tuple that may be absent: that one has no record to build.)
        if self.first_pass
            || matches!(tp, Type::Optional(_))
            || Self::record_tuple_def(&self.data, sibling).is_none()
            || !super::control::tail_has_tuple_leaf(arm.unspan(), &self.vars)
        {
            return None;
        }
        if self.data.tuple_key(elems) != self.data.def(*record).name() {
            let whole = self
                .tuple_hint_type(sibling)
                .is_some_and(|hint| match hint.base() {
                    Type::Tuple(members) => self.members_go_whole(elems, members),
                    _ => false,
                });
            if !whole || self.tuple_misfit(sibling, tp) {
                return None;
            }
            self.store_returned_members(arm, tp, sibling);
        }
        let w = self
            .vars
            .work_refs(&Type::Reference(*record, Deps::none()), &mut self.lexer);
        let known_type = self.data.def(*record).known_type();
        self.rewrite_tail_tuple_with_work_ref(*record, known_type, w, arm);
        Some(w)
    }

    /// An arm that answers ANOTHER tuple's record than `sibling`'s (`(L, integer)` beside `(L?,
    /// integer)`), whose members go into it whole: read into a tuple local, which is written into
    /// the sibling's record member by member.  Answers the type of the local.
    fn read_other_record(&mut self, tp: &Type, sibling: &Type, arm: &mut Value) -> Option<Type> {
        let own = Self::record_tuple_def(&self.data, tp)?;
        let other = Self::record_tuple_def(&self.data, sibling)?;
        let (have, want) = (
            self.declared_tuple_elements(tp),
            self.declared_tuple_elements(sibling),
        );
        if self.first_pass || own == other || !self.members_go_whole(&have, &want) {
            return None;
        }
        let read = self.unbox_tuple_from_dbref(arm.clone(), &have);
        let local = Type::Tuple(Self::unboxed_member_types(&read, &have));
        let tmp = self.create_unique("_tret", &local);
        self.vars.defined(tmp);
        *arm = v_block(
            vec![v_set(tmp, read), Value::Var(tmp)],
            local.clone(),
            "tuple_return_unbox",
        );
        Some(local)
    }

    /// `@FR-T-Record`, `@FR-N-Join` (loft#3480) — an arm that answers a tuple as its record (a
    /// call's) beside arms that left a member open (`(null, 5)`): the join is the record of the
    /// joined members, which the arms before it are built into (`convert_arm_tail`), and so is this
    /// one where its own members are narrower.  `None` where the arm is no such record or the
    /// members do not join.
    pub(super) fn join_record_beside_open(
        &mut self,
        open: &Type,
        arm: &mut Value,
        tp: &mut Type,
    ) -> Option<Type> {
        let own = Self::record_tuple_def(&self.data, tp)?;
        let members = self.tuple_hint_type(tp)?;
        let (Type::Tuple(left), Type::Tuple(have)) = (open.base(), members.base()) else {
            return None;
        };
        if self.members_go_whole(left, have) && !self.tuple_misfit(tp, open) {
            return Some(tp.clone());
        }
        let declared = Type::Tuple(self.declared_tuple_elements(tp));
        let members = self.join_tuple_arms(open, &declared)?;
        let Type::Tuple(elems) = members.base() else {
            return None;
        };
        let record = self.data.tuple_def(&mut self.lexer, elems);
        if record == u32::MAX || record == own {
            return Some(tp.clone());
        }
        let joined = Type::Reference(record, Deps::none());
        let from = tp.clone();
        *tp = self.convert_arm_tail(arm, &from, &joined);
        Some(tp.clone())
    }

    /// `@FR-T-Record`, `@FR-N-Join` (loft#3486) — the other order of `join_record_beside_open`: the
    /// arms so far answer a tuple as its record (a call's), and the arm `tp`, a written tuple or
    /// another tuple's record, holds a member that has no room there: a `null`, or a value that
    /// may be absent.  Answers the members the two join to, which is the one rule for both orders;
    /// `None` where the arm goes whole into the record as it is, or the members do not join.
    fn members_beside_record(&self, so_far: &Type, tp: &Type) -> Option<Vec<Type>> {
        let own = Self::record_tuple_def(&self.data, so_far)?;
        let other = Self::record_tuple_def(&self.data, tp);
        if other == Some(own) {
            return None;
        }
        let want = self.declared_tuple_elements(so_far);
        let have = match other {
            Some(_) => self.declared_tuple_elements(tp),
            None => match tp.base() {
                Type::Tuple(elems) => elems.clone(),
                _ => return None,
            },
        };
        if self.members_go_whole(&have, &want) {
            return None;
        }
        let joined = self.join_tuple_arms(&Type::Tuple(want), &Type::Tuple(have))?;
        match joined.base() {
            Type::Tuple(elems) if self.data.tuple_key(elems) != self.data.def(own).name() => {
                Some(elems.clone())
            }
            _ => None,
        }
    }

    /// Does the arm `tp` move the join of the arms so far to a wider tuple's record?  Such an arm
    /// keeps its own type where it ends, and the site that owns the join converts every arm
    /// (`join_wider_record`).
    pub(super) fn widens_record(&self, so_far: &Type, tp: &Type) -> bool {
        self.members_beside_record(so_far, tp).is_some()
    }

    /// The record `members_beside_record` answers the members of, with this arm built into it.  The
    /// arms before it follow (`reconvert_arm`).
    pub(super) fn join_wider_record(
        &mut self,
        so_far: &Type,
        arm: &mut Value,
        tp: &mut Type,
    ) -> Option<Type> {
        let elems = self.members_beside_record(so_far, tp)?;
        let record = self.data.tuple_def(&mut self.lexer, &elems);
        if record == u32::MAX {
            return None;
        }
        let joined = Type::Reference(record, Deps::none());
        let from = tp.clone();
        *tp = self.convert_arm_tail(arm, &from, &joined);
        Some(tp.clone())
    }

    /// Does every member of `have` go into its member of `want` with nothing lost?  An absent value
    /// into a plain member, or a number into a narrower one, is a store with a check of its own, and
    /// the two arms join to neither.
    fn members_go_whole(&self, have: &[Type], want: &[Type]) -> bool {
        let slot = |tp: &Type| matches!(tp.base(), Type::Enum(d, true, _) if self.nullable_payload_struct(*d).is_some());
        have.len() == want.len()
            && have.iter().zip(want).all(|(h, w)| {
                let absent =
                    matches!(h, Type::Optional(_)) || matches!(h.base(), Type::Null) || slot(h);
                if absent && !matches!(w, Type::Optional(_)) && !slot(w) {
                    return false;
                }
                match (h.base(), w.base()) {
                    (Type::Integer(a), Type::Integer(b)) => a.min >= b.min && a.max <= b.max,
                    (Type::Tuple(h), _) => {
                        self.tuple_hint_type(w).is_some_and(|w| match w.base() {
                            Type::Tuple(w) => self.members_go_whole(h, w),
                            _ => false,
                        })
                    }
                    _ => true,
                }
            })
    }

    /// loft#1682 — one match/if arm meeting a result the arms so far left UN-PINNED (a tuple
    /// with a `null` member): the element-wise join, with this arm's tail converted to it.
    /// `None` where the result is pinned already or the shapes do not join, and the caller
    /// keeps its ordinary path.  Every match site asks this, and every site then reconverts
    /// the arms it already assembled (`reconvert_null_tuple_arms`, or the inline loop over
    /// its own arm structure): an earlier arm's `null` member is NOT lowered to the join's
    /// sentinel by the delivery — measured, the first arm of `match z { 1 => (null, 3), _ =>
    /// (4, 5) }` read `1` for its null member on the interpreter, silently, when only the
    /// TYPE was joined.  Six sites parse a match arm against `match_arm_expected`; the
    /// weakening there is what lets the sibling be parsed at all, and this is the other half.
    pub(super) fn join_null_tuple_arm(
        &mut self,
        result_type: &Type,
        arm_body: &mut Value,
        arm_type: &mut Type,
    ) -> Option<Type> {
        // loft#1793 — the other OPEN join: an arm wider than the result so far (`match k { 1 =>
        // 1, _ => 2.5 }`) makes the join its own type, and the arms already assembled convert
        // to it exactly as they do for a tuple member (`arm_takes_join`).
        if let Some(joined) = Self::numeric_join(result_type, arm_type) {
            if !arm_type.is_equal(&joined) {
                let orig = arm_type.clone();
                self.convert_arm_tail(arm_body, &orig, &joined);
            }
            *arm_type = joined.clone();
            return Some(joined);
        }
        if let Some(pointer) = self.slot_match_pointer(result_type, arm_type) {
            *arm_type = pointer.clone();
            return Some(pointer);
        }
        if let Some(record) = self.join_wider_record(result_type, arm_body, arm_type) {
            return Some(record);
        }
        if Self::misfits_named_width(result_type, arm_type) {
            if !self.arm_convert_reported {
                let at = arm_body
                    .span_pos()
                    .copied()
                    .unwrap_or_else(|| *self.lexer.pos());
                self.refuse_misfit("match_arm", &arm_type.clone(), result_type, &at);
            }
            return None;
        }
        if !self.tuple_join_open(result_type) {
            return None;
        }
        if let Some(record) = self.join_record_beside_open(result_type, arm_body, arm_type) {
            return Some(record);
        }
        // An OPEN result hands its arms no expected type (`match_arm_expected`), so the arm's
        // own conversion never ran and cannot refuse it: an arm that does not join is refused
        // HERE, the one place every match site asks.  Left to the sites, the scalar match has
        // no second check at all and answered `(Tri {…}, 2)` at `(Circle, integer)`'s offsets;
        // a text member corrupted the store.  The flag keeps a site's own gate quiet.
        let Some(joined) = self.join_tuple_arms(result_type, arm_type) else {
            if !self.first_pass
                && !self.arm_convert_reported
                && !matches!(
                    arm_type.base(),
                    Type::Void | Type::Never | Type::Null | Type::Unknown(_)
                )
            {
                let want = result_type.source_name(&self.data);
                let have = arm_type.source_name(&self.data);
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "expected {want}, got {have} on a match arm"
                );
                self.arm_convert_reported = true;
            }
            return None;
        };
        let orig = arm_type.clone();
        self.convert_arm_tail(arm_body, &orig, &joined);
        *arm_type = joined.clone();
        Some(joined)
    }

    /// loft#1682 — the `EnumArm` half of the reconversion `join_null_tuple_arm` documents.
    pub(super) fn reconvert_null_tuple_arms(&mut self, arms: &mut [EnumArm], joined: Type) -> Type {
        let mut result = joined;
        for prev in arms.iter_mut() {
            result = self.reconvert_arm(&mut prev.code, &mut prev.tp, &result);
        }
        result
    }

    /// One arm assembled before the join `joined` was known, converted to it where it still has to
    /// be.  Answers the join, which borrows what the arm was built into as well.
    pub(super) fn reconvert_arm(&mut self, code: &mut Value, tp: &mut Type, joined: &Type) -> Type {
        if !self.arm_takes_join(tp, joined) {
            return joined.clone();
        }
        let from = tp.clone();
        *tp = self.convert_arm_tail(code, &from, joined);
        joined.joined_deps(&self.arm_join_type(code, tp))
    }

    /// Does an arm assembled before the join was known still have to convert to it?  An arm
    /// that left a tuple member open (loft#1682), or one narrower than a numeric join a later
    /// arm widened to (loft#1793, `numeric_join`).
    pub(super) fn arm_takes_join(&self, arm_tp: &Type, joined: &Type) -> bool {
        self.tuple_join_open(arm_tp)
            || Self::numeric_join(arm_tp, joined).is_some()
            || self.arm_held_below(arm_tp, joined)
            || self.slot_match_pointer(arm_tp, joined).is_some()
            || matches!(
                (
                    Self::record_tuple_def(&self.data, arm_tp),
                    Self::record_tuple_def(&self.data, joined),
                ),
                (Some(own), Some(other)) if own != other
            )
    }

    /// `@FR-I-Join` under `@FR-W-Op` — does an integer arm whose range lies inside i32 have to
    /// convert to a join that reaches past it?  Under the 32-bit regime such an arm is a 32-bit
    /// value (the C backend holds it in an `int32_t`), so an `i32` literal arm beside a `u32`
    /// arm (`if t { 0 } else { px }`) cut the `u32` arm's value to fit the first arm's width.
    /// Converted, every arm carries the join's width.  Outside the regime every integer is
    /// 64-bit and no arm is narrower than its join.
    pub(super) fn arm_held_below(&self, arm_tp: &Type, joined: &Type) -> bool {
        if !self.data.width32() {
            return false;
        }
        let (Type::Integer(a), Type::Integer(j)) = (arm_tp.base(), joined.base()) else {
            return false;
        };
        let inside = |lo: i64, hi: i64| lo > i64::from(i32::MIN) && hi <= i64::from(i32::MAX);
        inside(i64::from(a.min), a.max) && !inside(i64::from(j.min), j.max)
    }

    pub(super) fn join_arm_into(&self, so_far: &Type, arm: &Value, tp: &Type) -> Type {
        let fitted = self.arm_fits_named_width(so_far, arm, tp);
        let tp = fitted.as_ref().unwrap_or(tp);
        // `@FR-H-FreeTwice` — a tuple an arm reads out of a call's record borrows that record,
        // which the frame releases; a braced arm's type says so already (`block_result`), a bare
        // one's does not.
        let unboxed = match tp.base() {
            Type::Tuple(elems) => {
                let held = Type::Tuple(Self::unboxed_member_types(arm, elems));
                Some(tp.with_member_deps_of(&held))
            }
            _ => None,
        };
        let tp = unboxed.as_ref().unwrap_or(tp);
        // `@FR-H-FreeTwice` — beside an arm that answers a list of its own (a generic's call), a
        // literal's list keeps its marker: its buffer releases it, so the join is a view and the
        // first arm takes a home (`own_joined_call_arms`).  Dropped, the join read as the owner
        // of both lists and released the literal's a second time.
        // @FR-O-Proxy asks alloc: a vector with no deps is a list its arm made.
        let owner_so_far = matches!(so_far.base(), Type::Vector(_, d) if d.is_empty());
        let joined = if owner_so_far {
            so_far.joined_deps(tp)
        } else {
            so_far.joined_deps(&self.arm_join_type(arm, tp))
        };
        // `@FR-I-Join` — two integer arms join to the UNION of their ranges: `joined_deps`
        // keeps the first arm's, which an arithmetic arm (`@FR-N-Arith`) makes narrower.
        let joined = self.integer_arm_union(&joined, tp).unwrap_or(joined);
        // loft#1540 — two functions join to the parameters BOTH declare `const` (see `parse_if`).
        let joined = match (joined.function_consts(), tp.function_consts()) {
            (Some(jc), Some(ac)) if jc.common(ac) != jc => {
                joined.with_function_consts(jc.common(ac))
            }
            _ => joined,
        };
        // @FR-C-Var — when an arm joins to an ENUM the join is that enum, not the variant
        // the earlier arms happened to name.  `parse_if` decides this for its two arms;
        // every `match` arm site reaches it here, which is the one place both the settled
        // type and the new arm are in hand.  Without it the result kept the FIRST arm's
        // variant while later arms were accepted into it, so `v: Circle = match e {
        // Circle{r} => …, Square{s} => Square{…} }` was admitted and read a `Square`'s
        // bytes at `Circle`'s offsets — loft#980's class, which the `if` twin refuses.
        // The deps are the joined ones: naming the type more widely does not change which
        // store the value borrows.
        let joined = match self.variant_parent_enum(so_far) {
            Some(enum_tp) if self.joins_to_enum(&enum_tp, so_far, tp) => {
                enum_tp.with_deps_of(&joined)
            }
            _ => joined,
        };
        // `@FR-L-Null-Which` — a slot already says `?`: beside the pointer `S?` it stays the slot
        // here, and `join_null_tuple_arm` moves the join to the pointer.
        if self.slot_match_pointer(so_far, tp).is_some() {
            return joined;
        }
        if crate::keys::pln25_dn1_enabled()
            && matches!(tp, Type::Optional(_))
            && !matches!(joined, Type::Optional(_))
            && !matches!(
                joined,
                Type::Void | Type::Null | Type::Never | Type::Unknown(_)
            )
        {
            return Type::optional(joined);
        }
        joined
    }
}
