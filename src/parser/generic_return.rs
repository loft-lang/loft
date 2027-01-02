// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! The return of a generic function's instance: its tuple, vector, record or text promoted once the
//! type is known, and which returned leaves still view a parameter.

use super::control::view_return_copy_off;
use super::return_delivery::RefDelivery;
use super::text_return::{BorrowVia, OwnedVia, TextReturn};
use super::{Parser, Type, Value};
use crate::data::{Data, Deps};

impl Parser {
    /// `parse_block`'s `do_if_acc` gate, asked about a MONOMORPH.
    ///
    /// Both halves matter and both come from the parse-time site.  The tail must be a
    /// value-yielding `if`/`match` over text (`if_tail_yields_text` — a guard arm that
    /// `return`s or yields `null` is excluded, so the missing-return diagnostic still
    /// fires).  And the nullability test reads the DECLARED RETURN, not the tail:
    /// performing the per-arm store for a nullable tail into a non-null
    /// return is the nullable-into-non-null store `@FR-N-Store` exists to report, so it
    /// must stay unpromoted and be reported rather than silently written.
    fn monomorph_if_acc_ok(&self, d_nr: u32, l: &[Value], block_result: &Type) -> bool {
        let returned = self.data.def(d_nr).returned();
        matches!(returned.base(), Type::Text(_))
            && (matches!(returned, Type::Optional(_)) || !matches!(block_result, Type::Optional(_)))
            && l.last().is_some_and(Self::if_tail_yields_text)
    }

    /// The tuple twin of [`Self::promote_monomorph_text_return`] (@FR-F-Ret).
    ///
    /// A declaration whose tuple return SHAPE depends on `T` defers its boxing to
    /// instantiation; `tuple_return_rewrite` boxes the instance's signature to the synthetic
    /// `__tuple<…>` record, and this rewrites every tuple TAIL and every `return (…)` of the
    /// body into that record — the same `synthetic_tuple_return` block a concrete declaration
    /// gets from `block_result`, with the member copies `set_field_no_check` performs.  Signature
    /// without body was the mismatch @PLN85's generic-tuple-return-fix.md measured (a `__tuple`
    /// signature over a bare-tuple body: garbage on the interpreter, a type mismatch on native), which
    /// is why this runs where the signature is rewritten and not elsewhere.
    ///
    /// Runs in the MONOMORPH's frame (the same swap the text twin makes): the work-ref belongs
    /// to the function the code lands in.  A body that yields no stack tuple — a concrete-shaped
    /// template boxed at its declaration, whose body `block_result` already rewrote — is left
    /// untouched, so the work-ref is minted only where a tail is rewritten.
    pub(crate) fn promote_monomorph_tuple_return(&mut self, d_nr: u32) {
        let Type::Reference(synth, _) = self.data.def(d_nr).returned().base().clone() else {
            return;
        };
        if !self.data.def(synth).name().starts_with("__tuple<") {
            return;
        }
        let saved_ctx = self.context;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        self.context = d_nr;
        let mut code = std::mem::replace(&mut self.data.bodies[d_nr as usize].code, Value::Null);
        if let Value::Block(bl) = &mut code
            && bl
                .operators
                .iter()
                .any(|op| Self::yields_stack_tuple(op, &self.data, &self.vars, true))
        {
            let synth_ref = Type::Reference(synth, Deps::none());
            let w = self.vars.work_refs(&synth_ref, &mut self.lexer);
            let kt = self.data.def(synth).known_type();
            for op in &mut bl.operators {
                self.rewrite_tuple_returns_with_work_ref(synth, kt, w, op);
            }
            if let Some(last) = bl.operators.last_mut() {
                self.rewrite_tail_tuple_with_work_ref(synth, kt, w, last);
            }
            bl.result = synth_ref;
        }
        self.data.bodies[d_nr as usize].code = code;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        self.context = saved_ctx;
    }

    /// Does `v` yield a STACK tuple — a tuple literal, a local of tuple type, or a
    /// branch/block whose tail does — where `tail` says the value is in tail position (so a
    /// bare leaf counts) rather than a statement (where only a `return` counts)?
    pub(crate) fn yields_stack_tuple(
        v: &Value,
        data: &Data,
        vars: &crate::variables::Function,
        tail: bool,
    ) -> bool {
        match v.unspan() {
            Value::Return(inner) => Self::yields_stack_tuple(inner, data, vars, true),
            Value::Tuple(_) => tail,
            // A local of tuple type, and a CALL answering a stack tuple — a callback
            // `f: fn(T) -> U` at a pure-value tuple keeps the bare tuple ABI, so `-> U { f(x) }`
            // hands one up where the instance returns the record.
            Value::Var(_) | Value::TupleGet(..) | Value::Call(..) | Value::CallRef(..) => {
                tail && Self::stack_tuple_leaf_in(v, data, vars).is_some()
            }
            Value::If(_, t, e) => {
                Self::yields_stack_tuple(t, data, vars, tail)
                    || Self::yields_stack_tuple(e, data, vars, tail)
            }
            Value::Block(b) | Value::Loop(b) => {
                let n = b.operators.len();
                b.operators
                    .iter()
                    .enumerate()
                    .any(|(i, op)| Self::yields_stack_tuple(op, data, vars, tail && i + 1 == n))
            }
            Value::Insert(ops) => {
                let n = ops.len();
                ops.iter()
                    .enumerate()
                    .any(|(i, op)| Self::yields_stack_tuple(op, data, vars, tail && i + 1 == n))
            }
            _ => false,
        }
    }

    /// The member types of a LEAF that is a stack tuple without being written as one: a local
    /// of tuple type, a tuple member of one, or a call whose function answers a stack tuple, by
    /// its name or through a function value.  `None` for
    /// anything else, a tuple literal included (the literal path writes it member by member).
    pub(super) fn stack_tuple_leaf_in(
        v: &Value,
        data: &Data,
        vars: &crate::variables::Function,
    ) -> Option<Vec<Type>> {
        let tp = match v.unspan() {
            Value::Var(x) if (*x as usize) < vars.count() as usize => vars.tp(*x).clone(),
            Value::CallRef(f, _) if (*f as usize) < vars.count() as usize => {
                match vars.tp(*f).base() {
                    Type::Function(_, ret, ..) => (**ret).clone(),
                    _ => return None,
                }
            }
            Value::Call(d, _) => data.def(*d).returned().clone(),
            Value::TupleGet(x, i) if (*x as usize) < vars.count() as usize => {
                match vars.tp(*x).base() {
                    Type::Tuple(members) => members.get(*i as usize)?.clone(),
                    _ => return None,
                }
            }
            _ => return None,
        };
        match tp.base() {
            Type::Tuple(elems) => Some(elems.clone()),
            _ => None,
        }
    }

    /// `@FR-F-Ret`, `@FR-G-Mono` (loft#3169) — a nested generic call read as the stack tuple its
    /// template answers, whose instance answers the `__tuple<…>` record (`pair(x, x)` at `text`):
    /// unboxed where the body reads the tuple, as a call through a boxed callback is.  One a
    /// statement discards stays the bare call, and so does one that is instance `d_nr`'s own
    /// result.  `remap` names each template the calls were aimed away from.
    pub(super) fn unbox_record_answers(
        &mut self,
        code: &mut Value,
        remap: &std::collections::HashMap<u32, u32>,
        d_nr: u32,
    ) {
        let boxed: Vec<u32> = remap
            .iter()
            .filter(|(from, to)| {
                // Its template answers a tuple, or a type variable this instance binds to one.
                (match self.data.def(**from).returned().base() {
                    Type::Tuple(_) => true,
                    Type::Reference(t, _) => self.data.is_type_var_placeholder(*t),
                    _ => false,
                }) && self
                    .tuple_record_of(self.data.def(**to).returned())
                    .is_some()
            })
            .map(|(_, to)| *to)
            .collect();
        if boxed.is_empty() {
            return;
        }
        let own = self.tuple_record_of(self.data.def(d_nr).returned());
        let before = self.vars.work_references();
        self.unbox_answers_in(code, &boxed, own, true);
        // The record each unbox reads is held by a work ref declared at the body's top, so it
        // outlives the member reads that borrow from it.
        if let Value::Block(body) = code.unspan_mut() {
            for w in self.vars.work_references() {
                if !before.contains(&w) {
                    body.operators.insert(0, crate::data::v_set(w, Value::Null));
                }
            }
        }
    }

    fn tuple_record_of(&self, tp: &Type) -> Option<u32> {
        match tp.base() {
            Type::Reference(d, _) if self.data.def(*d).name().starts_with("__tuple<") => Some(*d),
            _ => None,
        }
    }

    /// The walk of [`Self::unbox_record_answers`]; `tail` says whether `code` stands where the
    /// body's result does, and `own` is the record that result is.
    fn unbox_answers_in(&mut self, code: &mut Value, boxed: &[u32], own: Option<u32>, tail: bool) {
        match code {
            Value::Span(sp) => self.unbox_answers_in(&mut sp.1, boxed, own, tail),
            Value::Return(inner) => self.unbox_answers_in(inner, boxed, own, true),
            Value::If(cond, then, other) => {
                self.unbox_answers_in(cond, boxed, own, false);
                self.unbox_answers_in(then, boxed, own, tail);
                self.unbox_answers_in(other, boxed, own, tail);
            }
            Value::Block(b) => {
                let valued = !matches!(b.result.base(), Type::Void);
                let count = b.operators.len();
                for (i, op) in b.operators.iter_mut().enumerate() {
                    if valued && i + 1 == count {
                        self.unbox_answers_in(op, boxed, own, tail);
                        // The instance's own result, handed up as the record it is.
                        if let Value::Call(d, _) = op.unspan()
                            && tail
                            && own.is_some()
                            && matches!(b.result.base(), Type::Tuple(_))
                            && self.tuple_record_of(self.data.def(*d).returned()) == own
                        {
                            b.result = self.data.def(*d).returned().without_deps();
                        }
                    } else {
                        self.unbox_statement(op, boxed, own);
                    }
                }
            }
            Value::Insert(ops) => {
                let count = ops.len();
                for (i, op) in ops.iter_mut().enumerate() {
                    if i + 1 == count {
                        self.unbox_answers_in(op, boxed, own, tail);
                    } else {
                        self.unbox_statement(op, boxed, own);
                    }
                }
            }
            Value::Set(v, rhs) => {
                let v = *v;
                self.unbox_answers_in(rhs, boxed, own, false);
                let mut read = rhs.unspan();
                while let Value::Block(b) = read
                    && b.name == "tuple_tmp"
                    && let Some(last) = b.operators.last()
                {
                    read = last.unspan();
                }
                if let Type::Tuple(elems) = self.vars.tp(v).base().clone() {
                    let held = if let Value::TupleGet(t, i) = read
                        && let Type::Tuple(members) = self.vars.tp(*t).base()
                        && let Some(member) = members.get(*i as usize)
                        && let Type::Tuple(inner) = member.base()
                    {
                        // The tuple in a tuple (`n.1` of `(integer, (integer, T))`).
                        inner.clone()
                    } else {
                        Self::unboxed_member_types(rhs, &elems)
                    };
                    if held != elems {
                        self.vars.set_type(v, Type::Tuple(held));
                    }
                } else if let Value::TupleGet(t, i) = read
                    && self.vars.tp(v).heap_dep().is_some()
                    // @FR-O-Proxy asks copy
                    && self.vars.tp(v).depend().is_empty()
                    && let Type::Tuple(members) = self.vars.tp(*t).base()
                    && let Some(member) = members.get(*i as usize)
                    && !member.depend().is_empty()
                {
                    // `(a, b) = pair(x, y)`: each name reads the record the unbox keeps.
                    let view = self.vars.tp(v).with_deps_of(member);
                    self.vars.set_type(v, view);
                }
            }
            Value::Call(d, args) => {
                let d = *d;
                for a in args {
                    self.unbox_answers_in(a, boxed, own, false);
                }
                let record = self.tuple_record_of(self.data.def(d).returned());
                if boxed.contains(&d)
                    && !(tail && record == own)
                    && let Some(rec) = record
                {
                    let elems: Vec<Type> = self
                        .data
                        .def(rec)
                        .attributes()
                        .iter()
                        .map(|a| self.source_spelling(&a.typedef))
                        .collect();
                    let call = std::mem::replace(code, Value::Null);
                    *code = self.unbox_tuple_from_dbref(call, &elems);
                }
            }
            other => {
                other.for_each_child_mut(&mut |c| self.unbox_answers_in(c, boxed, own, false));
            }
        }
    }

    /// A statement: a call whose answer it discards is left as it is.
    fn unbox_statement(&mut self, op: &mut Value, boxed: &[u32], own: Option<u32>) {
        let call = match op.unspan_mut() {
            Value::Drop(inner) => inner.unspan_mut(),
            other => other,
        };
        if let Value::Call(d, args) = call
            && boxed.contains(d)
        {
            for a in args {
                self.unbox_answers_in(a, boxed, own, false);
            }
        } else {
            self.unbox_answers_in(op, boxed, own, false);
        }
    }

    /// Rewrite every `return <tuple>` reachable from `node` into the synthetic record `w`
    /// — the early-return half of [`Self::promote_monomorph_tuple_return`]; the tail is the
    /// caller's own `rewrite_tail_tuple_with_work_ref`.
    fn rewrite_tuple_returns_with_work_ref(
        &mut self,
        synth: u32,
        kt: u16,
        w: u16,
        node: &mut Value,
    ) {
        match node {
            Value::Span(b) => self.rewrite_tuple_returns_with_work_ref(synth, kt, w, &mut b.1),
            Value::Return(inner) => self.rewrite_tail_tuple_with_work_ref(synth, kt, w, inner),
            Value::Block(b) | Value::Loop(b) => {
                for op in &mut b.operators {
                    self.rewrite_tuple_returns_with_work_ref(synth, kt, w, op);
                }
            }
            Value::Insert(ops) => {
                for op in ops.iter_mut() {
                    self.rewrite_tuple_returns_with_work_ref(synth, kt, w, op);
                }
            }
            Value::If(_, t, e) => {
                self.rewrite_tuple_returns_with_work_ref(synth, kt, w, t);
                self.rewrite_tuple_returns_with_work_ref(synth, kt, w, e);
            }
            _ => {}
        }
    }

    /// The vector twin of [`Self::promote_monomorph_text_return`] (@FR-F-Ret / @FR-B-Copy).
    ///
    /// A template binds `T` as a record, so a whole-value bind `s = x` and a returned `x` are
    /// lowered for a RECORD: the bind copies at codegen and the return hands the argument up
    /// raw, which the caller copies off the declared `["x"]` dep.  Substituting a VECTOR for
    /// `T` changes neither lowering, and a vector's are different: a vector bind copies at the
    /// parse (`OpClearVector` + `OpAppendVector` into the local's own store) and a vector
    /// return copies in the CALLEE (`borrow_tail_copy`), because a caller never copies a
    /// vector it is handed.  So the instance aliased on both counts — `s = x` bound the
    /// argument's store and the frame then FREED it, `{ x }` handed the argument's store up
    /// and a write through the result wrote the argument, on both backends.
    ///
    /// Two rewrites, both on the substituted body: a `Set(v, Var(u))` whose target the TEMPLATE
    /// typed as the type variable and both sides now type as vectors becomes
    /// `OpReplaceVector(v, u)` — the copy into the store the vector local's null-init allocates
    /// (@FR-B-Copy); and where the return's own summary says the body hands a PARAMETER up
    /// (@FR-O-Oracle, a pure borrow), every such leaf is copied into one fresh local the frame
    /// then returns, so the caller adopts a mint as it does for the concrete twin.  Runs in the
    /// MONOMORPH's frame, like the other two.
    /// `@FR-F-Ret` — give a MONOMORPH's return tail the per-arm copy the
    /// non-generic path takes (loft#1368).
    ///
    /// A return whose tail is a value BRANCH over two or more PARAMETERS hands back each
    /// arm's own borrow, and a caller can witness only one of them, so the other arm is
    /// adopted and a write through the result reaches the caller's argument.  `parse_block`
    /// binds such a tail to a local — the bind copies each arm through its own temp
    /// (`@FR-B-Copy`) — but that is SKIPPED inside a generic TEMPLATE: a local minted in a
    /// body that is then CLONED into every monomorph reaches codegen in the clone with no
    /// slot.  The monomorph does not re-parse its block either, so it took neither, and the
    /// shape a generic makes easiest to write was the one left aliasing.
    ///
    /// Runs in the MONOMORPH's frame like the other post-substitution rewrites: the local
    /// belongs to the function the code lands in, and minting it here gives it that
    /// function's own slot.
    pub(crate) fn bind_monomorph_join_return(&mut self, d_nr: u32) {
        self.state_route("bind_monomorph_join_return");
        let ret = self.data.def(d_nr).returned().clone();
        if !matches!(ret.base(), Type::Reference(_, _) | Type::Enum(_, true, _)) {
            return;
        }
        let saved_ctx = self.context;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        self.context = d_nr;
        let mut code = std::mem::replace(&mut self.data.bodies[d_nr as usize].code, Value::Null);
        if let Value::Block(bl) = &mut code
            && let Some(last) = bl.operators.len().checked_sub(1)
        {
            // The tail arrives either already wrapped in a `Return` or as the bare branch —
            // a monomorph's body is the substituted TEMPLATE's, whose delivery has not run.
            let branch_is_tail = match bl.operators[last].unspan() {
                Value::Return(inner) => {
                    self.is_borrowing_branch(inner) || self.is_borrowed_and_minted_branch(inner)
                }
                other => {
                    self.is_borrowing_branch(other) || self.is_borrowed_and_minted_branch(other)
                }
            };
            if branch_is_tail {
                let tmp = self.create_unique("__ret_join", &ret);
                self.vars.defined(tmp);
                let wrapped = matches!(bl.operators[last].unspan(), Value::Return(_));
                let branch = match bl.operators[last].unspan_mut() {
                    Value::Return(inner) => std::mem::replace(&mut **inner, Value::Var(tmp)),
                    other => std::mem::replace(other, Value::Var(tmp)),
                };
                bl.operators[last] = crate::data::v_set(tmp, branch);
                bl.operators.push(if wrapped {
                    Value::Return(Box::new(Value::Var(tmp)))
                } else {
                    Value::Var(tmp)
                });
            }
        }
        self.data.bodies[d_nr as usize].code = code;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        self.context = saved_ctx;
    }

    /// loft#2188, `@FR-F-Ret` — a branch arm's VALUE that is a CALL which may hand back one of
    /// its arguments (`r = if c { h(q, w, k) } else { … }`, `h` declaring `-> P["a", …]`).
    ///
    /// A branch binds its arm's answer as it is, so the binding read as a borrow of `q` and freed
    /// nothing — yet on every run such a callee answers a store it made (its buffer, or its copy of
    /// `a`), and that store leaked, one per call, on both backends.  A DIRECT bind of the same
    /// call decides copy-or-adopt per run (`OpBindOrCopy`, the native join guard), so the call is
    /// bound into a local of its own first and that local is copied out as an owned work-ref,
    /// like any local a block value defines: the spelling `{ t = h(…); t }`, which was already
    /// right.  Answers the arm's new type, or `None` where `code` is not such a call.
    ///
    /// On pass 1 the arm only REPORTS that type, deps-free, and is lowered on pass 2: the binding
    /// takes its type from pass 1, and read as a borrow of `q` there it stayed one — never freed
    /// — whichever arm ran, so a sibling arm's fresh store leaked instead.  A `-> T?` result is
    /// left alone, by its marker: a nullable delivery has its own lowering.
    pub(crate) fn lift_borrowing_call_value(&mut self, t: &Type, code: &mut Value) -> Option<Type> {
        let (shape, nullable) = t.peel_optional();
        if nullable {
            return None;
        }
        let Type::Reference(td, _) = shape.base() else {
            return None;
        };
        let Value::Call(fn_nr, _) = code.unspan() else {
            return None;
        };
        // A SELF call is `@FR-R-TailSelf`'s to judge — a jump, or the @C155 refusal — and bound
        // into a local it would no longer stand in tail position for either.  And only a branch
        // being BOUND: a function's own return branch is delivered per arm by `ref_return`.
        if *fn_nr == self.context || !self.in_bind_rhs {
            return None;
        }
        let callee = self.data.def(*fn_nr);
        if !self.data.loft_defined(*fn_nr) || !callee.returns_borrowed_view() {
            return None;
        }
        // `@FR-B-RefType-Return` — a call that answers a place makes no store: its arm is the arm
        // of that place, a view (loft#3185).
        if callee.returned_ref && crate::keys::lent_answer_copy() {
            return None;
        }
        let td = *td;
        if self.first_pass {
            return Some(Type::Reference(td, Deps::none()));
        }
        let tmp = self.create_unique("__arm_call", &Type::Reference(td, Deps::none()));
        self.vars.defined(tmp);
        let call = std::mem::replace(code, Value::Null);
        let mut copied = Value::Var(tmp);
        let w = self.materialize_view_value(td, &mut copied);
        *code = Value::Insert(vec![crate::data::v_set(tmp, call), copied]);
        Some(self.vars.tp(w).clone())
    }

    /// loft#2179, `@FR-F-Ret` — an instance whose record return DECLARES no dep hands back a
    /// store it owns on every path, so a path that returns a PARAMETER copies it first.
    ///
    /// A caller reads an empty return dep as *fresh* and adopts the result as its own store.
    /// The concrete twin keeps that true by copying each borrowed path into its return buffer
    /// (`ref_return`); an instance has no buffer, and where its return is a JOIN — a parameter
    /// on one path, a store it minted on another (`if n == 0 { return a; } y: T = b; y`) —
    /// [`Self::derive_monomorph_return_deps`] can name no dep, so the parameter path handed the
    /// caller its own record as if it were new, and a write through the result wrote the
    /// argument, on both backends.  [`Self::bind_monomorph_join_return`] closes this for a
    /// value BRANCH in tail position; this closes every other place a parameter is returned —
    /// an early `return a`, a bare `a` tail — by binding it into a local of its own
    /// (`@FR-B-Copy`: the bind copies a record), so the declaration holds on every path.
    ///
    /// Runs after the deps are derived, and only where none were: a return that borrows on
    /// every path declares it and is copied by the caller instead.
    pub(crate) fn copy_param_returns_of_fresh_instance(&mut self, d_nr: u32) {
        let ret = self.data.def(d_nr).returned().clone();
        let list =
            matches!(ret.base(), Type::Vector(_, _)) || crate::parser::vectors::is_keyed(&ret);
        if !(list || matches!(ret.base(), Type::Reference(_, _) | Type::Enum(_, true, _)))
            || !ret.depend().is_empty()
        {
            return;
        }
        let saved_ctx = self.context;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        self.context = d_nr;
        let mut code = std::mem::replace(&mut self.data.bodies[d_nr as usize].code, Value::Null);
        if let Value::Block(bl) = &mut code {
            if list {
                let rebound = self.rebound_names(&bl.operators);
                for op in &mut bl.operators {
                    self.bind_handed_views(op, &rebound);
                }
                // A view only the nested calls made one: a local taken out of a tuple this frame
                // keeps (`(a, b) = pair(x, y); b`).
                let n = bl.operators.len();
                let mut yielded = Vec::new();
                for (i, op) in bl.operators.iter().enumerate() {
                    self.returned_params(op, i + 1 == n, &mut yielded);
                }
                // And of two names that each own a store, the one a path does not answer is
                // nobody's.
                let several = (0..self.vars.count())
                    .filter(|&y| {
                        !self.vars.is_argument(y)
                            && crate::parser::vectors::is_collection(self.vars.tp(y).base())
                            && Self::yields_var(&bl.operators, y)
                    })
                    .count()
                    > 1;
                if several
                    || !yielded.is_empty()
                    || (0..n).any(|i| self.has_view_leaf(&bl.operators[i], i + 1 == n))
                {
                    let owned = ret.without_deps();
                    for op in &bl.operators {
                        self.view_lent_arm_owners(op);
                    }
                    self.fill_return_copy(&mut bl.operators, &mut bl.result, owned, &yielded, true);
                }
            } else {
                let n = bl.operators.len();
                let mut held = None;
                for op in &mut bl.operators {
                    self.drop_arm_owners_of_views(op);
                }
                let rebound = self.rebound_names(&bl.operators);
                let mut sets: Vec<(u16, &Value)> = Vec::new();
                for op in &bl.operators {
                    ViewWalk::collect_sets(op, &mut sets);
                }
                // A name a loop binds anew to what a block hands up holds one of two stores at
                // the return, and only the caller's copy is its own.
                let apart: Vec<u16> = sets
                    .iter()
                    .filter(|(v, rhs)| rebound.contains(v) && view_copy_yielded(rhs).is_some())
                    .map(|(v, _)| *v)
                    .collect();
                for v in apart {
                    for (i, op) in bl.operators.iter_mut().enumerate() {
                        self.copy_returned_name(op, &ret, i + 1 == n, v, &mut held);
                    }
                }
                for (i, op) in bl.operators.iter_mut().enumerate() {
                    self.copy_returned_params(op, &ret, i + 1 == n, &mut held);
                }
                // Declared at the body's top: an arm's scope would release it on the way out.
                if let Some(w) = held {
                    bl.operators.insert(0, crate::data::v_set(w, Value::Null));
                }
            }
        }
        self.data.bodies[d_nr as usize].code = code;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        self.context = saved_ctx;
    }

    /// The owner a value branch names for a call in its arm (`join-arm-owner`) is right where the
    /// callee mints; a call that hands back a part of a store this frame keeps is a view, and is
    /// copied as one.
    fn drop_arm_owners_of_views(&mut self, node: &mut Value) {
        match node {
            Value::Span(b) => self.drop_arm_owners_of_views(&mut b.1),
            Value::Return(inner) | Value::Set(_, inner) => self.drop_arm_owners_of_views(inner),
            Value::If(_, t, e) => {
                self.drop_arm_owners_of_views(t);
                self.drop_arm_owners_of_views(e);
            }
            Value::Block(b) if b.name == "join-arm-owner" => {
                if let [Value::Set(v, call), Value::Var(w)] = b.operators.as_mut_slice()
                    && v == w
                    && self.views_kept_store(call)
                {
                    *node = std::mem::replace(&mut **call, Value::Null);
                }
            }
            Value::Block(b) | Value::Loop(b) => {
                for op in &mut b.operators {
                    self.drop_arm_owners_of_views(op);
                }
            }
            Value::Insert(ops) => {
                for op in ops {
                    self.drop_arm_owners_of_views(op);
                }
            }
            _ => {}
        }
    }

    /// A collection bound to a call that hands back a part of a store this frame keeps
    /// (`m = take(b)`) views that store, as `m = b.d` does; a name bound elsewhere too owns one
    /// store, which the part is copied into.
    fn bind_handed_views(&mut self, node: &mut Value, rebound: &[u16]) {
        match node {
            Value::Span(b) => self.bind_handed_views(&mut b.1, rebound),
            Value::Set(v, rhs) => {
                let v = *v;
                let tp = self.vars.tp(v);
                if !self.vars.is_argument(v)
                    && tp.depend().is_empty()
                    && (matches!(tp.base(), Type::Vector(_, _))
                        || crate::parser::vectors::is_keyed(tp))
                    && self.views_kept_store(rhs)
                {
                    if !rebound.contains(&v) {
                        for root in self.handed_views(rhs) {
                            self.vars.depend(v, root);
                        }
                    } else if let Some(replace) = self.part_copy(v, rhs) {
                        *node = replace;
                    }
                } else {
                    self.bind_handed_views(rhs, rebound);
                }
            }
            Value::Block(b) | Value::Loop(b) => {
                for op in &mut b.operators {
                    self.bind_handed_views(op, rebound);
                }
            }
            Value::Insert(ops) => {
                for op in ops {
                    self.bind_handed_views(op, rebound);
                }
            }
            Value::If(_, t, e) => {
                self.bind_handed_views(t, rebound);
                self.bind_handed_views(e, rebound);
            }
            _ => {}
        }
    }

    /// The returned record local `v` as a copy into `held`, the one buffer of this instance's
    /// returned copies.
    fn copy_returned_name(
        &mut self,
        node: &mut Value,
        ret: &Type,
        tail: bool,
        v: u16,
        held: &mut Option<u16>,
    ) {
        let Some(td) = ret.heap_def_nr() else {
            return;
        };
        match node {
            Value::Span(b) => self.copy_returned_name(&mut b.1, ret, tail, v, held),
            Value::Return(inner) => self.copy_returned_name(inner, ret, true, v, held),
            Value::Var(x) if tail && *x == v => {
                let w = self.held_copy(td, held);
                self.materialize_return_into(td, node, w);
            }
            Value::If(cond, t, e) => {
                self.copy_returned_name(cond, ret, false, v, held);
                self.copy_returned_name(t, ret, tail, v, held);
                self.copy_returned_name(e, ret, tail, v, held);
            }
            Value::Block(b) => {
                let n = b.operators.len();
                for (i, op) in b.operators.iter_mut().enumerate() {
                    self.copy_returned_name(op, ret, tail && i + 1 == n, v, held);
                }
            }
            Value::Loop(b) => {
                for op in &mut b.operators {
                    self.copy_returned_name(op, ret, false, v, held);
                }
            }
            Value::Insert(ops) => {
                let n = ops.len();
                for (i, op) in ops.iter_mut().enumerate() {
                    self.copy_returned_name(op, ret, tail && i + 1 == n, v, held);
                }
            }
            // A `return` inside a value (`z = if c { return b; } else { a }`) is an exit too.
            _ => node.for_each_child_mut(&mut |c| self.copy_returned_name(c, ret, false, v, held)),
        }
    }

    /// The buffer an instance's returned copies share, made at the first of them.
    fn held_copy(&mut self, td: u32, held: &mut Option<u16>) -> u16 {
        *held.get_or_insert_with(|| {
            let record = Type::Reference(td, Deps::none());
            self.vars.work_refs_p2(&record, &mut self.lexer)
        })
    }

    /// The walk of [`Self::copy_param_returns_of_fresh_instance`]: each record PARAMETER in
    /// return position — under a `return`, or as the tail when `tail` — becomes a copy into a
    /// fresh local, which is then what the site returns.
    fn copy_returned_params(
        &mut self,
        node: &mut Value,
        ret: &Type,
        tail: bool,
        held: &mut Option<u16>,
    ) {
        // `@FR-N-Shape` — a NULLABLE parameter is left alone, by its marker: under a presence
        // guard `return a?` lowers to the bare `a` of a `T?`, whose discharge delivers it.
        let is_param = |p: &Self, v: &Value| match v.unspan() {
            Value::Var(x) => {
                let (shape, nullable) = p.vars.tp(*x).peel_optional();
                // …except that the discharge did NOT deliver it: `if a { return a?; }` handed
                // `a` back raw, the caller adopted its own argument's store as fresh, and both
                // freed it (`@FR-H-FreeTwice`, 1026's `guard1026`).  A nullable parameter in
                // return position stands under its presence guard (the return type is dense),
                // so it is copied like a dense one.  `LOFT_NO_NULLABLE_PARAM_RETURN_COPY=1`.
                p.vars.is_argument(*x)
                    && !p.vars.label(*x).starts_with("__")
                    && (!nullable
                        || !crate::env_once!(
                            std::env::var_os("LOFT_NO_NULLABLE_PARAM_RETURN_COPY").is_some()
                        ))
                    && matches!(shape.base(), Type::Reference(_, _) | Type::Enum(_, true, _))
            }
            _ => false,
        };
        // One buffer for the view and the parameter: two owners, each kept for the return, were
        // each freed by the block the other arm stood in, before it was handed up.
        if tail
            && (self.is_view_leaf(node) || is_param(self, node))
            && let Some(td) = ret.base().heap_def_nr()
        {
            let w = self.held_copy(td, held);
            self.materialize_return_into(td, node, w);
            return;
        }
        match node {
            Value::Span(b) => self.copy_returned_params(&mut b.1, ret, tail, held),
            Value::Return(inner) => self.copy_returned_params(inner, ret, true, held),
            Value::If(cond, t, e) => {
                self.copy_returned_params(cond, ret, false, held);
                self.copy_returned_params(t, ret, tail, held);
                self.copy_returned_params(e, ret, tail, held);
            }
            Value::Block(b) => {
                let n = b.operators.len();
                for (i, op) in b.operators.iter_mut().enumerate() {
                    self.copy_returned_params(op, ret, tail && i + 1 == n, held);
                }
            }
            // A loop's last statement is not the function's value; only a `return` in it is.
            Value::Loop(b) => {
                for op in &mut b.operators {
                    self.copy_returned_params(op, ret, false, held);
                }
            }
            Value::Insert(ops) => {
                let n = ops.len();
                for (i, op) in ops.iter_mut().enumerate() {
                    self.copy_returned_params(op, ret, tail && i + 1 == n, held);
                }
            }
            // A `return` inside a value (`z = if c { return b; } else { a }`) is an exit too.
            _ => node.for_each_child_mut(&mut |c| self.copy_returned_params(c, ret, false, held)),
        }
    }

    /// `@FR-F-Ret`, `@FR-B-View` (loft#3169, loft#3195) — is `leaf` read out of a store this frame
    /// keeps by the deps of a local: `t.1` of `t = pair(x, y)`, the same read of a call or of an
    /// element, or a name bound to a part (`m = b.d`, a destructured name)?  The store ends
    /// with the frame, so such a leaf is copied.
    fn views_kept_store(&self, leaf: &Value) -> bool {
        let kept = |v: u16| {
            v < self.vars.count()
                && !self.vars.is_argument(v)
                // @FR-O-Proxy asks copy
                && (self.vars.tp(v).depend().is_empty() || self.return_views_local(&[v]))
        };
        match leaf.unspan() {
            Value::TupleGet(t, i) if *t < self.vars.count() => match self.vars.tp(*t).base() {
                Type::Tuple(members) => members
                    .get(*i as usize)
                    .is_some_and(|m| m.depend().iter().any(|&d| kept(d))),
                _ => false,
            },
            Value::Var(v) if *v < self.vars.count() && !self.vars.is_argument(*v) => {
                self.vars.tp(*v).depend().iter().any(|&d| {
                    // A work ref the lowering made is the local's own store; a tuple's record,
                    // read by an unbox, is not.
                    let part = d != *v && !self.vars.is_compiler_generated(d);
                    kept(d)
                        && (part
                            || self.tuple_record_of(self.vars.tp(d)).is_some()
                            || matches!(self.vars.tp(d).base(), Type::Tuple(_)))
                })
            }
            Value::Block(b) if b.name == "tuple_tmp" => {
                b.operators.last().is_some_and(|l| self.views_kept_store(l))
            }
            Value::Call(_, _) => self.handed_views(leaf).into_iter().any(kept),
            Value::Block(b) if b.name == "tuple_unbox" => {
                matches!(b.operators.first().map(Value::unspan), Some(Value::Set(w, _)) if kept(*w))
            }
            _ => false,
        }
    }

    /// The variables whose stores the call `v` hands back a view of: the roots of the arguments
    /// its callee's return names (`look(t)`, where `look` answers a member of its parameter).
    fn handed_views(&self, v: &Value) -> Vec<u16> {
        let mut roots = Vec::new();
        if let Value::Call(d, args) = v.unspan()
            && self.data.loft_defined(*d)
        {
            let def = self.data.def(*d);
            for i in def.returned().depend() {
                if def.attributes().get(i as usize).is_some_and(|a| !a.hidden)
                    && let Some(arg) = args.get(i as usize)
                {
                    self.argument_roots(arg, &mut roots);
                }
            }
        }
        roots
    }

    /// The variables an argument's value lies in: a place's root, through a link to it, and what
    /// a block or a branch written in the argument hands over.
    fn argument_roots(&self, arg: &Value, out: &mut Vec<u16>) {
        match arg.unspan() {
            Value::Call(link, place)
                if self.data.def(*link).name() == "OpCreateStack" && !place.is_empty() =>
            {
                self.argument_roots(&place[0], out);
            }
            Value::If(_, t, e) => {
                self.argument_roots(t, out);
                self.argument_roots(e, out);
            }
            Value::Block(bl) if bl.name != crate::data::TV_FIELD => {
                if let Some(last) = bl.operators.last() {
                    self.argument_roots(last, out);
                }
            }
            place => out.extend(crate::use_analysis::place_root(place, &self.data)),
        }
    }

    /// The names of this body bound to more than one value.
    fn rebound_names(&self, ops: &[Value]) -> Vec<u16> {
        let mut sets: Vec<(u16, &Value)> = Vec::new();
        for op in ops {
            ViewWalk::collect_sets(op, &mut sets);
        }
        sets.retain(|(_, rhs)| !matches!(rhs.unspan(), Value::Null));
        (0..self.vars.count())
            .filter(|v| sets.iter().filter(|(x, _)| x == v).count() > 1)
            .collect()
    }

    /// loft#1872, `@FR-F-Ret` — a value branch whose leaves hand back a PARAMETER on one arm
    /// and a CALL's result on another: a recursive or delegating instance's Join.  Bound whole
    /// into one owned local, the parameter arm is copied at that bind (both backends guard a
    /// parameter's store there), and the result is a store the instance owns — so its caller
    /// lifts it and frees it like the twin's.
    fn is_borrowed_and_minted_branch(&self, tail: &Value) -> bool {
        #[derive(Default)]
        struct Leaves {
            borrowed: bool,
            minted: bool,
            view: bool,
        }
        fn hoisted(node: &Value, x: u16) -> Option<&Value> {
            match node.unspan() {
                Value::Set(v, subject) if *v == x => Some(subject),
                Value::Block(bl) => bl.operators.iter().find_map(|op| hoisted(op, x)),
                Value::Insert(ops) => ops.iter().find_map(|op| hoisted(op, x)),
                Value::If(_, t, f) => hoisted(t, x).or_else(|| hoisted(f, x)),
                _ => None,
            }
        }
        fn walk(
            node: &Value,
            tail: &Value,
            data: &crate::data::Data,
            vars: &crate::variables::Function,
            seen: &mut Leaves,
        ) {
            match node.unspan() {
                Value::If(_, then, els) => {
                    walk(then, tail, data, vars, seen);
                    walk(els, tail, data, vars, seen);
                }
                Value::Block(bl) => {
                    if let Some(last) = bl.operators.last() {
                        walk(last, tail, data, vars, seen);
                    }
                }
                Value::Var(x) if vars.is_argument(*x) => seen.borrowed = true,
                // A local in a leaf owns what it holds: the join's arm owner
                // (`{ __ref = call; __ref }`) holds a call's result.  A temp the branch itself
                // hoists its subject into (`v[0] ?? d`, `v[0]!`) is that subject.
                Value::Var(x) => match hoisted(tail, *x) {
                    Some(subject) if !matches!(subject.unspan(), Value::Var(y) if y == x) => {
                        walk(subject, tail, data, vars, seen);
                    }
                    _ => seen.minted = true,
                },
                // A VIEW into a parameter (`v[0]`) is neither: binding it into the owned local
                // aliases it on native, where only a return buffer's copy would make it fresh
                // (loft#1880).
                Value::Call(d, _) if data.def(*d).name().starts_with("Op") => seen.view = true,
                Value::Call(_, _) => seen.minted = true,
                _ => {}
            }
        }
        let mut top = tail.unspan();
        while let Value::Block(bl) = top
            && let Some(last) = bl.operators.last()
        {
            top = last.unspan();
        }
        if !matches!(top, Value::If(..)) {
            return false;
        }
        let mut seen = Leaves::default();
        walk(tail, tail, &self.data, &self.vars, &mut seen);
        seen.borrowed && seen.minted && !seen.view
    }

    pub(crate) fn promote_monomorph_vector_return(
        &mut self,
        d_nr: u32,
        g_nr: u32,
        tmpl_vars: &crate::variables::Function,
        holders: &[u32],
    ) {
        // The borrowed-parameter verdict is read while the body is still in place — the
        // oracle classifies `def.code`, which the swap below moves out.
        let borrowed_param: Option<u16> =
            if matches!(self.data.def(d_nr).returned().base(), Type::Vector(_, _)) {
                match crate::use_analysis::return_ownership(&self.data, d_nr) {
                    crate::use_analysis::Own::Borrowed { base }
                        if (base as usize) < self.data.def(d_nr).attributes().len()
                            && !self.data.def(d_nr).attributes()[base as usize].hidden =>
                    {
                        Some(base)
                    }
                    _ => None,
                }
            } else {
                None
            };
        let saved_ctx = self.context;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        self.context = d_nr;
        let mut code = std::mem::replace(&mut self.data.bodies[d_nr as usize].code, Value::Null);
        // Which locals did the template type as the type variable?  Those are the binds the
        // record lowering was written for; a local the template already typed as a collection
        // got that lowering at the parse and is left alone.  Vector OR keyed: `acc = init` in
        // `fold<T, U>` is the same `@FR-B-Copy` whole-value bind at a `hash`, and left aliasing
        // the argument the caller freed its own collection through the result.
        let tv_typed = |v: u16, vars: &crate::variables::Function| -> bool {
            (v as usize) < tmpl_vars.count() as usize
                && matches!(tmpl_vars.tp(v).base(), Type::Reference(h, _) if holders.contains(h))
                && (v as usize) < vars.count() as usize
                && (matches!(vars.tp(v).base(), Type::Vector(_, _))
                    || crate::parser::vectors::is_keyed(vars.tp(v)))
        };
        if let Value::Block(bl) = &mut code {
            // B-Copy: the whole-value vector binds.
            let rebound = self.rebound_names(&bl.operators);
            let mut declared: Vec<u16> = Vec::new();
            for op in &mut bl.operators {
                self.rewrite_generic_vector_binds(op, &tv_typed, &rebound, &mut declared);
            }
            // F-Ret: a returned parameter is copied.  Every visible vector parameter a return
            // leaf yields, not only the one a pure borrow names: a JOIN — the argument on one
            // arm, a recursive call on the other (loft#1872) — handed the caller's own vector
            // up on its borrow arm, and the call site's lift then freed the argument through
            // the result.  The concrete twin copies that arm into its return buffer; this is
            // the same copy, into one fresh local every such arm fills.
            let n_attrs = self.data.def(d_nr).attributes().len();
            let views = self.owned_return_views(d_nr, g_nr, &bl.operators);
            let mut yielded: Vec<u16> = (0..n_attrs)
                .filter(|&a| !self.data.def(d_nr).attributes()[a].hidden)
                .filter_map(|a| u16::try_from(a).ok())
                .filter(|&a| {
                    (a as usize) < self.vars.count() as usize
                        && self.vars.is_argument(a)
                        // A keyed parameter beside a view of this frame's own store: the return
                        // is owned, so every leaf is.
                        && (matches!(self.vars.tp(a).base(), Type::Vector(_, _))
                            || (views && crate::parser::vectors::is_keyed(self.vars.tp(a))))
                        && Self::yields_var(&bl.operators, a)
                })
                .collect();
            if let Some(param) = borrowed_param
                && !yielded.contains(&param)
                && (param as usize) < self.vars.count() as usize
                && matches!(self.vars.tp(param).base(), Type::Vector(_, _))
                && Self::yields_var(&bl.operators, param)
            {
                yielded.push(param);
            }
            let rebound = self.locals_returned_from_another_store(&bl.operators);
            let first_elm =
                yielded
                    .first()
                    .or(rebound.first())
                    .and_then(|&f| match self.vars.tp(f).base() {
                        Type::Vector(elm, _) => Some(elm.clone()),
                        _ => None,
                    });
            if let Some(owned) = first_elm
                .as_ref()
                .map(|elm| Type::Vector(elm.clone(), Deps::none()))
                .or_else(|| views.then(|| self.data.def(d_nr).returned().without_deps()))
            {
                self.fill_return_copy(&mut bl.operators, &mut bl.result, owned, &yielded, views);
            }
        }
        self.data.bodies[d_nr as usize].code = code;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        self.context = saved_ctx;
    }

    /// `@FR-B-Copy`, `@FR-T-Cons` — a value that a nested instance hands back out of its argument
    /// (`y = id(x)`, `t = (id(x), 2)`) is copied where this instance keeps it, as a named function
    /// copies it.  The template took each such call as one that makes its answer, for a call over
    /// a type variable says nothing about whose store it answers.
    ///
    /// Runs once the nested calls name their instances, whose returns say what they lend.  (A
    /// record a name is bound to is copied by the bind itself.)
    pub(super) fn own_handed_values(&mut self, d_nr: u32) {
        let mut lends = false;
        self.data.body(d_nr).code.walk(&mut |v| {
            lends |= self.lends_its_answer(v)
                || Self::whole_tuple_bind(v, &self.data.body(d_nr).variables).is_some()
                || matches!(v, Value::Set(_, rhs) if matches!(rhs.unspan(), Value::TupleGet(..)))
                || matches!(v, Value::Block(b) if b.name == "tuple_member_copy");
        });
        let vars = &self.data.body(d_nr).variables;
        lends |=
            (0..vars.count()).any(|v| crate::parser::vectors::is_collection(vars.tp(v).base()));
        if !lends || crate::env_once!(std::env::var_os("LOFT_NO_HANDED_COPY").is_some()) {
            return;
        }
        let saved_ctx = std::mem::replace(&mut self.context, d_nr);
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        let mut code = std::mem::replace(&mut self.data.bodies[d_nr as usize].code, Value::Null);
        let mut backings = Vec::new();
        let again = self.rewritten_names(&code, true);
        let refs_before = self.vars.work_references();
        code.map_nodes(&mut |v| match v {
            // `y = x` of a whole tuple: the template bound one record, here each member of its
            // own is copied (loft#3750).
            Value::Set(t, rhs) if Self::whole_tuple_value(*t, rhs, &self.vars).is_some() => {
                if let Some((_, elems)) = Self::whole_tuple_value(*t, rhs, &self.vars) {
                    self.own_tuple_tails(rhs, &mut Type::Tuple(elems));
                }
            }
            Value::Set(t, rhs) if matches!(self.vars.tp(*t).base(), Type::Tuple(_)) => {
                let tp = self.vars.tp(*t).clone();
                self.own_handed_members(rhs, &tp, &again, &mut backings);
            }
            // An absence test of a value that is another's needs no holder that releases it.
            Value::Block(b) if b.name == "vec-null-workref" => {
                if let [Value::Set(w, rhs), test] = b.operators.as_mut_slice()
                    && self.lends_its_answer(rhs)
                    && let Value::Call(_, args) = test.unspan_mut()
                    && matches!(args.as_slice(), [Value::Var(x)] if x == w)
                {
                    args[0] = std::mem::replace(&mut **rhs, Value::Null);
                    *v = std::mem::replace(test, Value::Null);
                }
            }
            _ => {}
        });
        for w in self.vars.work_references() {
            if !refs_before.contains(&w) && self.work_ref_takes_preamble(w) {
                backings.push(w);
            }
        }
        self.name_member_owners(&code);
        self.name_handed_parts(&code, &backings);
        let rebound = self.rewritten_names(&code, false);
        // An answer that is lent on is copied by the caller, once: the owner an arm names for it
        // stays as it is.
        let lent_on: Vec<u16> = match &code {
            Value::Block(b) if !self.data.def(d_nr).returned().depend().is_empty() => {
                (0..self.vars.count())
                    .filter(|&w| Self::yields_var(&b.operators, w))
                    .collect()
            }
            _ => Vec::new(),
        };
        let owning = self.names_to_own(&code, &rebound);
        let mut declared = Vec::new();
        self.own_handed_binds(
            &mut code,
            (&rebound, &lent_on, &owning),
            &mut declared,
            &mut backings,
        );
        if let Value::Block(bl) = &mut code {
            for w in backings {
                bl.operators.insert(0, crate::data::v_set(w, Value::Null));
            }
        }
        self.data.bodies[d_nr as usize].code = code;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        self.context = saved_ctx;
    }

    /// The tuple local a bind `y = x` takes whole, with its member types, where a member is more
    /// than a number: `v` is that bind.
    fn whole_tuple_bind(v: &Value, vars: &crate::variables::Function) -> Option<(u16, Vec<Type>)> {
        match v {
            Value::Set(t, rhs) => Self::whole_tuple_value(*t, rhs, vars),
            _ => None,
        }
    }

    /// [`Self::whole_tuple_bind`], asked of the name and the value bound.  A name the compiler
    /// made (`_tuphold_1 = m`) only reads what it holds.
    fn whole_tuple_value(
        name: u16,
        rhs: &Value,
        vars: &crate::variables::Function,
    ) -> Option<(u16, Vec<Type>)> {
        let Value::Var(x) = rhs.unspan() else {
            return None;
        };
        if *x >= vars.count() || matches!(vars.name_kind(name), crate::variables::NameKind::Made) {
            return None;
        }
        match vars.tp(*x).base() {
            Type::Tuple(elems) if elems.iter().any(|e| !crate::data::is_scalar(e.base())) => {
                Some((*x, elems.clone()))
            }
            _ => None,
        }
    }

    /// Is `v` a call that answers a store of one of its arguments?
    fn lends_its_answer(&self, v: &Value) -> bool {
        let Value::Call(d, _) = v.unspan() else {
            return false;
        };
        if !self.data.loft_defined(*d) {
            return false;
        }
        let def = self.data.def(*d);
        !def.returned_ref
            && crate::data::has_lifetime_concern(def.returned())
            && !matches!(def.returned().base(), Type::Text(_) | Type::Tuple(_))
            && def
                .returned()
                .depend()
                .iter()
                .any(|&i| def.attributes().get(i as usize).is_some_and(|a| !a.hidden))
    }

    /// Each member of the tuple that `v` ends in which a call lends, or which names a list or a text
    /// that is written `again`, becomes a copy in a backing of this frame.  A copy that the template
    /// made names its backing here too.
    fn own_handed_members(
        &mut self,
        v: &mut Value,
        tp: &Type,
        again: &[u16],
        backings: &mut Vec<u16>,
    ) {
        match v {
            Value::Span(b) => self.own_handed_members(&mut b.1, tp, again, backings),
            Value::If(_, t, e) => {
                self.own_handed_members(t, tp, again, backings);
                self.own_handed_members(e, tp, again, backings);
            }
            Value::Block(b) if b.name != "tuple_unbox" => {
                if let Some(last) = b.operators.last_mut() {
                    self.own_handed_members(last, tp, again, backings);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    self.own_handed_members(last, tp, again, backings);
                }
            }
            Value::Tuple(members) => {
                let Type::Tuple(types) = tp.base() else {
                    return;
                };
                for (m, mt) in members.iter_mut().zip(types) {
                    if matches!(mt.base(), Type::Tuple(_)) {
                        self.own_handed_members(m, mt, again, backings);
                        // A tuple read off a place is that place's own (`t = (v[0], 1)`).
                        let taken = match m.unspan() {
                            Value::Var(x) => {
                                *x < self.vars.count()
                                    && !matches!(
                                        self.vars.name_kind(*x),
                                        crate::variables::NameKind::Made
                                    )
                            }
                            Value::Tuple(_) => false,
                            _ => true,
                        };
                        if taken {
                            self.own_tuple_tails(m, &mut mt.clone());
                        }
                    } else if let Some(w) = Self::member_copy_owner(m) {
                        if let Value::Block(b) = m
                            && b.result.depend().is_empty()
                        {
                            b.result = b.result.clone().depending(w);
                        }
                    } else if self.lends_its_answer(m)
                        || self.reads_a_list_place(m, mt)
                        || matches!(m.unspan(), Value::Var(x) if again.contains(x)
                            && (matches!(mt.base(), Type::Text(_))
                                || crate::parser::vectors::is_collection(mt.base())))
                    {
                        let owned = mt.without_deps();
                        let w = self.create_unique("handed", &owned);
                        self.vars.defined(w);
                        let call = std::mem::replace(m, Value::Null);
                        let fill = if crate::parser::vectors::is_collection(owned.base()) {
                            self.part_copy(w, &call)
                        } else {
                            None
                        }
                        .unwrap_or_else(|| crate::data::v_set(w, call));
                        *m = crate::data::v_block(
                            vec![fill, Value::Var(w)],
                            owned.depending(w),
                            "tuple_member_copy",
                        );
                        backings.push(w);
                    }
                }
            }
            _ => {}
        }
    }

    /// Is `m` a list read off a place (`v[0]`, `v[0]!`)?  The template copied the member as a record,
    /// and that copy went where the instance binds a list.
    fn reads_a_list_place(&self, m: &Value, tp: &Type) -> bool {
        if !crate::parser::vectors::is_collection(tp.base()) {
            return false;
        }
        match m.unspan() {
            Value::Call(d, _) => self.data.def(*d).name().starts_with("OpGet"),
            Value::Block(b) => match b.operators.last().map(Value::unspan) {
                Some(Value::Var(x)) => b.operators.iter().any(|o| {
                    matches!(o.unspan(), Value::Set(t, rhs)
                        if t == x && self.reads_a_list_place(rhs, tp))
                }),
                Some(last) => self.reads_a_list_place(last, tp),
                None => false,
            },
            Value::If(_, t, e) => self.reads_a_list_place(t, tp) || self.reads_a_list_place(e, tp),
            _ => false,
        }
    }

    /// The backing a tuple's member is copied into, where it is a copy.
    fn member_copy_owner(m: &Value) -> Option<u16> {
        match m.unspan() {
            Value::Block(b) if matches!(b.name, "tuple_member_copy" | "tuple_member_move") => {
                match b.operators.last().map(Value::unspan) {
                    Some(Value::Var(w)) => Some(*w),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The tuples written where `v` ends, one per branch; `false` where a branch ends in
    /// something else.
    fn tuples_written<'a>(v: &'a Value, out: &mut Vec<&'a [Value]>) -> bool {
        match v.unspan() {
            Value::Tuple(members) => {
                out.push(members);
                true
            }
            Value::If(_, t, e) => {
                let then = Self::tuples_written(t, out);
                Self::tuples_written(e, out) && then
            }
            Value::Block(b) => b
                .operators
                .last()
                .is_some_and(|l| Self::tuples_written(l, out)),
            Value::Insert(ops) => ops.last().is_some_and(|l| Self::tuples_written(l, out)),
            _ => false,
        }
    }

    /// `@FR-T-Cons` — each member of a tuple local that is written as a copy depends on that
    /// copy's backing.  The template gave every member the owners of the last one.
    fn name_member_owners(&mut self, code: &Value) {
        let mut sets = Vec::new();
        ViewWalk::collect_sets(code, &mut sets);
        let mut named: Vec<u16> = Vec::new();
        for (t, _) in &sets {
            if named.contains(t) || !matches!(self.vars.tp(*t).base(), Type::Tuple(_)) {
                continue;
            }
            named.push(*t);
            let mut written = Vec::new();
            let mut whole = true;
            for (_, rhs) in sets.iter().filter(|(v, _)| v == t) {
                whole &=
                    matches!(rhs.unspan(), Value::Null) || Self::tuples_written(rhs, &mut written);
            }
            let mut tp = self.vars.tp(*t).clone();
            if Self::take_member_owners(&mut tp, &written, whole) {
                self.vars.set_type(*t, tp);
            }
        }
    }

    /// Give each member of `tp` the backings of its copies in the tuples `written`, in place of
    /// the owners it names where every tuple it can hold is `whole`ly known; whether any took one.
    fn take_member_owners(tp: &mut Type, written: &[&[Value]], whole: bool) -> bool {
        let types = match tp {
            Type::Tuple(types) => types,
            Type::Optional(inner) => return Self::take_member_owners(inner, written, whole),
            _ => return false,
        };
        let mut taken = false;
        for (i, mt) in types.iter_mut().enumerate() {
            let members = || written.iter().filter_map(|m| m.get(i));
            if matches!(mt.base(), Type::Tuple(_)) {
                let mut inner = Vec::new();
                let known = members().fold(whole, |k, m| Self::tuples_written(m, &mut inner) && k);
                taken |= Self::take_member_owners(mt, &inner, known);
                continue;
            }
            let owners: Vec<u16> = members().filter_map(Self::member_copy_owner).collect();
            if owners.is_empty() {
                continue;
            }
            if whole && owners.len() == written.len() {
                *mt = mt.without_deps();
            }
            // Beside the owners it keeps: `acc = init; acc = f(acc, x)` holds the copy at the first
            // bind and lies in the call's buffer after it, and the buffer's rebind frees what the
            // call still reads unless `acc` names it (`@FR-O-Detach`).
            // `LOFT_NO_KEPT_MEMBER_OWNERS=1` names the last copy alone.
            let alone = crate::env_once!(std::env::var_os("LOFT_NO_KEPT_MEMBER_OWNERS").is_some());
            let mut deps = if alone { Vec::new() } else { mt.depend() };
            for w in owners {
                if !deps.contains(&w) {
                    deps.push(w);
                }
            }
            *mt = mt.with_deps(&crate::data::Deps::frame(deps));
            taken = true;
        }
        taken
    }

    /// A name taken out of a tuple views what holds the member, as the names of a named function's
    /// tuple do, and is no store of its own to release: one of `backings`, or the tuple itself
    /// where a call made the member for it.
    fn name_handed_parts(&mut self, code: &Value, backings: &[u16]) {
        let mut sets = Vec::new();
        ViewWalk::collect_sets(code, &mut sets);
        loop {
            let mut changed = false;
            for (v, rhs) in &sets {
                let mut tp = self.vars.tp(*v).clone();
                let part = match rhs.unspan() {
                    Value::Var(t) => self.vars.tp(*t).clone(),
                    Value::TupleGet(t, i) => match self.vars.tp(*t).base() {
                        Type::Tuple(members) => match members.get(*i as usize) {
                            Some(m) if self.held_by_its_tuple(*v, &tp, m) => {
                                tp = tp.depending(*t);
                                self.vars.set_type(*v, tp);
                                changed = true;
                                continue;
                            }
                            Some(m) => m.clone(),
                            None => continue,
                        },
                        _ => continue,
                    },
                    _ => continue,
                };
                if Self::take_backings(&mut tp, &part, backings) {
                    self.vars.set_type(*v, tp);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }

    /// Is the name `v`, of type `tp` and with no owner named, a list out of a tuple whose member `m`
    /// names none either?  The tuple releases it then.
    fn held_by_its_tuple(&self, v: u16, tp: &Type, m: &Type) -> bool {
        !self.vars.is_argument(v)
            && tp.depend().is_empty()
            && m.depend().is_empty()
            && crate::parser::vectors::is_collection(tp.base())
            && crate::parser::vectors::is_collection(m.base())
    }

    /// Give each part of `tp` that names no owner the owner its twin in `part` has among
    /// `backings`; whether any took one.
    fn take_backings(tp: &mut Type, part: &Type, backings: &[u16]) -> bool {
        if let (Type::Tuple(to), Type::Tuple(from)) = (&mut *tp, part.base()) {
            let mut taken = false;
            for (t, f) in to.iter_mut().zip(from) {
                taken |= Self::take_backings(t, f, backings);
            }
            return taken;
        }
        if !tp.depend().is_empty() || !crate::data::has_lifetime_concern(tp) {
            return false;
        }
        let Some(w) = part.depend().into_iter().find(|d| backings.contains(d)) else {
            return false;
        };
        *tp = tp.clone().depending(w);
        true
    }

    /// The owner an arm names for its call (`join-arm-owner`) views what a call lends: the branch it
    /// stands in is copied whole, and the lender keeps the store.
    fn view_lent_arm_owners(&mut self, node: &Value) {
        let mut lent = Vec::new();
        node.walk(&mut |v| {
            if let Value::Block(b) = v
                && b.name == "join-arm-owner"
                && let Some(Value::Set(w, call)) = b.operators.first().map(Value::unspan)
                && crate::parser::vectors::is_collection(self.vars.tp(*w).base())
                && self.lends_its_answer(call)
            {
                lent.extend(self.handed_views(call).into_iter().map(|root| (*w, root)));
            }
        });
        for (w, root) in lent {
            self.vars.depend(w, root);
        }
    }

    /// The bind of the list `v` to `lent`, copied into a backing made for it: `v` may be absent, and
    /// has a store then only where one is made.
    fn backed_copy(&mut self, v: u16, lent: &Value) -> Option<Value> {
        let Type::Vector(elm, _) = self.vars.tp(v).base().clone() else {
            return None;
        };
        let known = self.vars.count();
        let mut ops = self.vector_db(&elm, v);
        for w in known..self.vars.count() {
            ops.insert(0, crate::data::v_set(w, Value::Null));
        }
        ops.push(self.part_copy(v, lent)?);
        Some(Value::Insert(ops))
    }

    /// Does the list `v` name only a backing the lowering made for it?
    fn has_own_backing(&self, v: u16) -> bool {
        let deps = self.vars.tp(v).depend();
        !deps.is_empty()
            && deps
                .iter()
                .all(|&d| self.vars.label(d).starts_with("__vdb_"))
    }

    /// What a block hands up: its last value.
    fn handed_up(v: &Value) -> &Value {
        match v.unspan() {
            Value::Block(b) if !b.operators.is_empty() => {
                Self::handed_up(&b.operators[b.operators.len() - 1])
            }
            Value::Insert(ops) if !ops.is_empty() => Self::handed_up(&ops[ops.len() - 1]),
            v => v,
        }
    }

    /// Is every value the branches of `v` end in a name, or a member of a named tuple?  They go
    /// into `out`.  Any other value may be a store that a copy would leave behind; a branch that
    /// leaves hands up none.
    fn names_stores(&self, v: &Value, out: &mut Vec<u16>) -> bool {
        let halts = [self.data.def_nr("n_exit"), self.data.def_nr("n_panic")];
        if crate::scopes::leaves(v, &halts) {
            return true;
        }
        match Self::handed_up(v) {
            Value::If(_, t, e) => self.names_stores(t, out) && self.names_stores(e, out),
            Value::Var(x) | Value::TupleGet(x, _) => {
                out.push(*x);
                true
            }
            _ => false,
        }
    }

    /// The names that `code` writes more than once: by a bind, by a copy into the name's store, or
    /// through a link to it.  With `per_pass` a write in a loop counts as more than one.
    fn rewritten_names(&self, code: &Value, per_pass: bool) -> Vec<u16> {
        let mut writes = vec![0u32; self.vars.count() as usize];
        let mut count = |v: &Value| {
            if let Value::Var(x) = v.unspan()
                && let Some(n) = writes.get_mut(*x as usize)
            {
                *n += 1;
            }
        };
        let mut write = |v: &Value| match v {
            Value::Set(x, rhs) if !matches!(rhs.unspan(), Value::Null) => count(&Value::Var(*x)),
            Value::Call(d, args) => match (self.data.def(*d).name(), args.as_slice()) {
                ("OpReplaceVector", [to, ..]) | ("OpReplaceKeyed", [_, to, ..]) => count(to),
                ("OpCreateStack", [place]) => count(place),
                _ => {}
            },
            _ => {}
        };
        code.walk(&mut |v| {
            write(v);
            if per_pass && matches!(v, Value::Loop(_)) {
                v.walk(&mut write);
            }
        });
        (0..self.vars.count())
            .filter(|&x| writes[x as usize] > 1)
            .collect()
    }

    /// The lists written more than once that some bind gives a store of their own, because a branch
    /// or a call hands them another's: a name that owns one store takes a copy at every bind.
    fn names_to_own(&self, code: &Value, rebound: &[u16]) -> Vec<u16> {
        let mut sets = Vec::new();
        ViewWalk::collect_sets(code, &mut sets);
        let mut out = Vec::new();
        for (v, rhs) in sets {
            if rebound.contains(&v)
                && !out.contains(&v)
                && !self.vars.is_argument(v)
                && !self.vars.is_inline_ref(v)
                && crate::parser::vectors::is_collection(self.vars.tp(v).base())
                && !self.has_own_backing(v)
                && (self.lends_its_answer(rhs)
                    || matches!(Self::handed_up(rhs), Value::If(..))
                        && self.names_stores(rhs, &mut Vec::new()))
            {
                out.push(v);
            }
        }
        out
    }

    /// Each bind of a collection to a call that lends it becomes a copy into the name's own store.
    fn own_handed_binds(
        &mut self,
        node: &mut Value,
        (rebound, lent_on, owning): (&[u16], &[u16], &[u16]),
        declared: &mut Vec<u16>,
        backings: &mut Vec<u16>,
    ) {
        if let Value::Set(v, rhs) = node {
            let v = *v;
            let first = !declared.contains(&v);
            declared.push(v);
            // A branch that names one of several stores: the name takes a copy where it, or what a
            // branch names, is written again.
            let mut named = Vec::new();
            if !self.vars.is_argument(v)
                && crate::parser::vectors::is_collection(self.vars.tp(v).base())
                && (owning.contains(&v) || matches!(Self::handed_up(rhs), Value::If(..)))
                && self.names_stores(rhs, &mut named)
                && (owning.contains(&v)
                    || self.vars.tp(v).depend().iter().all(|d| named.contains(d)))
                && (rebound.contains(&v) || named.iter().any(|n| rebound.contains(n)))
                && let Some(replace) = self.part_copy(v, rhs)
            {
                self.view_lent_arm_owners(rhs);
                *node = self.owning_bind(v, replace, first);
                return;
            }
            if !self.vars.is_argument(v)
                && crate::parser::vectors::is_collection(self.vars.tp(v).base())
                && self.lends_its_answer(rhs)
            {
                if self.vars.is_inline_ref(v) {
                    // The owner an arm names has no store before the call: what is lent is a view.
                    if !lent_on.contains(&v) {
                        for root in self.handed_views(rhs) {
                            self.vars.depend(v, root);
                        }
                    }
                    return;
                }
                let backed = self.has_own_backing(v);
                // @FR-O-Proxy asks copy — an owner takes a copy into its own store, a view stays one.
                let bare = self.vars.tp(v).depend().is_empty();
                if (backed || bare && matches!(self.vars.tp(v), Type::Optional(_)))
                    && let Some(copy) = self.backed_copy(v, rhs)
                {
                    *node = copy;
                    return;
                }
                if bare && let Some(replace) = self.part_copy(v, rhs) {
                    *node = self.owning_bind(v, replace, first);
                    return;
                }
            }
        }
        // @FR-O-Proxy asks copy — a name that owns its store takes a copy of the element an unwrap answers
        // (`x = v[1]!; …; x = d`): bound to the element itself it wrote into the list and released it.
        if let Value::Set(v, rhs) = node
            && rebound.contains(v)
            && !self.vars.is_argument(*v)
            && self.vars.tp(*v).depend().is_empty()
            && matches!(rhs.unspan(), Value::Block(_))
            && self.reads_a_list_place(rhs, self.vars.tp(*v))
        {
            let (v, first) = (*v, declared.iter().filter(|d| *d == v).count() == 1);
            if let Some(replace) = self.part_copy(v, rhs) {
                *node = self.owning_bind(v, replace, first);
                return;
            }
        }
        // The owner that an arm of a branch names for its call.
        if let Value::Block(b) = node
            && b.name == "join-arm-owner"
            && let [Value::Set(w, call), Value::Var(x)] = b.operators.as_mut_slice()
            && w == x
            && !lent_on.contains(w)
            && crate::parser::vectors::is_collection(self.vars.tp(*w).base())
            && self.lends_its_answer(call)
        {
            let owned = self.vars.tp(*w).without_deps();
            let held = self.create_unique("handed", &owned);
            self.vars.defined(held);
            if let Some(copy) = self.part_copy(held, call) {
                b.operators[0] = copy;
                b.operators[1] = Value::Var(held);
                backings.push(held);
                return;
            }
        }
        node.for_each_child_mut(&mut |c| {
            self.own_handed_binds(c, (rebound, lent_on, owning), declared, backings)
        });
    }

    /// The bind half of [`Self::promote_monomorph_vector_return`]: every `Set(v, Var(u))` with
    /// `v` type-variable-typed in the template and both sides vectors now becomes the copy.
    /// The FIRST assignment of a local is also its declaration — the null-init that allocates
    /// an owned vector local's store on both backends — so a first bind keeps a `Set(v, null)`
    /// in front of the copy; a rebind copies into the store the local already has.
    /// The whole-value copy `@FR-B-Copy` asks of `d = v` at this INSTANCE's collection type:
    /// `OpReplaceVector` for a vector, `OpReplaceKeyed` for a keyed kind — the ops the
    /// concrete spelling of the same bind emits.  `None` where the source is neither, which
    /// leaves the bind alone.
    ///
    /// The keyed half is what `fold(v, [], add)`'s `acc = init` needed: the template lowered
    /// it while `U` was a record placeholder, so no keyed copy was emitted and the instance
    /// ALIASED the caller's collection — the caller then freed it through the result and
    /// still held it in the argument's own work-ref, and the NEXT call over a recycled store
    /// read records that were no longer there (a second fold beside it made the first one's
    /// answer shrink).  Its concrete twin copies.
    fn generic_collection_copy(&mut self, v: u16, u: u16) -> Option<Value> {
        let src = self.vars.tp(u).peel_link().base().clone();
        if let Type::Vector(elm, _) = &src {
            let rec_tp = self.append_elem_tp(elm);
            return Some(self.cl(
                "OpReplaceVector",
                &[Value::Var(v), Value::Var(u), Value::Int(rec_tp)],
            ));
        }
        if crate::parser::vectors::is_keyed(&src)
            && let Some(kt) = self.keyed_known_type(&src)
        {
            // Source first, destination second — `OpReplaceKeyed(src, dest, tp)`, as the
            // keyed local's own assignment site spells it.
            return Some(self.cl(
                "OpReplaceKeyed",
                &[Value::Var(u), Value::Var(v), Value::Int(i32::from(kt))],
            ));
        }
        None
    }

    /// The copy of the part `rhs` reads into the collection local `v`.
    fn part_copy(&mut self, v: u16, rhs: &Value) -> Option<Value> {
        let owned = self.vars.tp(v).without_deps();
        let rec_tp = match owned.base() {
            Type::Vector(elm, _) => self.append_elem_tp(elm),
            _ => 0,
        };
        self.collection_copy_into(v, rhs.clone(), &owned, rec_tp)
    }

    /// The bind of `v` to a store of its own that `replace` fills; its `first` one declares it.
    /// (A list declared so is bare: a `τ?` local starts without the store `replace` writes into.)
    fn owning_bind(&mut self, v: u16, replace: Value, first: bool) -> Value {
        for d in self.vars.tp(v).depend() {
            self.vars.make_independent(v, d);
        }
        if first {
            if let list @ Type::Vector(_, _) = self.vars.tp(v).base() {
                let list = list.clone();
                self.vars.set_type(v, list);
            }
            Value::Insert(vec![crate::data::v_set(v, Value::Null), replace])
        } else {
            replace
        }
    }

    fn rewrite_generic_vector_binds(
        &mut self,
        node: &mut Value,
        tv_typed: &dyn Fn(u16, &crate::variables::Function) -> bool,
        rebound: &[u16],
        declared: &mut Vec<u16>,
    ) {
        match node {
            Value::Span(b) => {
                self.rewrite_generic_vector_binds(&mut b.1, tv_typed, rebound, declared)
            }
            Value::Set(v, rhs) => {
                let first = !declared.contains(v);
                declared.push(*v);
                if let Value::Var(u) = rhs.unspan()
                    && *u != *v
                    && tv_typed(*v, &self.vars)
                    && (*u as usize) < self.vars.count() as usize
                    && !self.vars.is_argument(*v)
                    // A target DECLARED a borrow of its source is a view bind (`@FR-B-View`),
                    // not the whole-value copy `@FR-B-Copy` asks of a plain `s = x`: the
                    // comprehension's slot for a `filter` body is one (`_comp` depends on the
                    // loop element).  Copied, it went into a vector local no store had been
                    // made for — `filter(vv, f)` inside a generic panicked at
                    // `vector<vector<integer>>` — where the concrete twin aliases.
                    && !self.vars.tp(*v).depend().contains(u)
                    && let Some(replace) = self.generic_collection_copy(*v, *u)
                {
                    let v = *v;
                    *node = self.owning_bind(v, replace, first);
                } else if rebound.contains(v)
                    && tv_typed(*v, &self.vars)
                    && !self.vars.is_argument(*v)
                    && (crate::use_analysis::projection_container_var(&self.data, rhs).is_some()
                        || !matches!(rhs.unspan(), Value::Var(_))
                            && crate::use_analysis::projected_source(&self.data, rhs, true)
                                .is_some()
                        || self.answers_no_list(rhs, self.vars.tp(*v)))
                    && let Some(replace) = self.part_copy(*v, rhs)
                {
                    // A name bound in more than one place owns one store, and a part read into it
                    // (`m = x; for … { b = D { … }; m = b.d; }`) is copied there (loft#3195), out of
                    // a record no variable names (`mo(x)!.xs`) too, as is the `null` of a
                    // `r: T? = null`, which marks the store absent.
                    let v = *v;
                    *node = self.owning_bind(v, replace, first);
                } else if rebound.contains(v)
                    && tv_typed(*v, &self.vars)
                    && !self.vars.is_argument(*v)
                    && let Some(w) = view_copy_yielded(rhs)
                    && let Some(replace) = self.generic_collection_copy(*v, w)
                {
                    // The same bind of what a block hands up: the block runs, and the copy it
                    // made is copied on into the name's one store.
                    let v = *v;
                    let block = std::mem::replace(&mut **rhs, Value::Null);
                    let held = self.create_unique("__part", &self.vars.tp(w).depending(w));
                    self.vars.defined(held);
                    let bind = self.owning_bind(v, replace, first);
                    *node = Value::Insert(vec![crate::data::v_set(held, block), bind]);
                } else {
                    // The copy a block hands up is the bound name's store.
                    if tv_typed(*v, &self.vars)
                        && let Some(w) = view_copy_yielded(rhs)
                        && !self.vars.tp(*v).depend().contains(&w)
                    {
                        self.vars.depend(*v, w);
                    }
                    self.rewrite_generic_vector_binds(rhs, tv_typed, rebound, declared);
                }
            }
            Value::Block(b) | Value::Loop(b) => {
                for op in &mut b.operators {
                    self.rewrite_generic_vector_binds(op, tv_typed, rebound, declared);
                }
            }
            Value::Insert(ops) => {
                for op in ops.iter_mut() {
                    self.rewrite_generic_vector_binds(op, tv_typed, rebound, declared);
                }
            }
            Value::If(_, t, e) => {
                self.rewrite_generic_vector_binds(t, tv_typed, rebound, declared);
                self.rewrite_generic_vector_binds(e, tv_typed, rebound, declared);
            }
            _ => {}
        }
    }

    /// loft#1484, `@FR-F-Ret` — does EVERY return leaf of the body hand back a value that
    /// still VIEWS one of the parameters `xs`?
    ///
    /// Every return leaf is asked: the tail, each `return`, and each arm of a branch in either
    /// position.  A body with no leaf at all answers no.
    ///
    /// The RULES decide each leaf rather than a walk of the emitter: `(B-View)` says a
    /// struct-typed PROJECTION (`p[0]`, `o.inner`) aliases without `&`, and `(B-Copy)` says a
    /// plain bind of a WHOLE heap RECORD does not.  So a leaf borrows when it is a parameter
    /// itself, a projection ROOTED at one, or a local every one of whose definitions is such a
    /// projection.  A local bound from a whole record parameter (`y: T = x; y`) is the copy
    /// D-call-13 narrowed this test to exclude, and it still answers no — declaring THAT a
    /// borrow made the caller decline its lift and free nothing.  A COLLECTION's whole bind
    /// shares the store, so with `whole_bind_views` (a collection return) `s = x; s` views `x`,
    /// as the concrete twin declares (`-> hash["x"]`).
    ///
    /// A self call counts where, in each position of `xs`, it is handed a view of one of them —
    /// so a recursion that SWAPS two arguments (`sw(b, a, i - 1)`) still hands back a view of
    /// `a` or of `b`, the borrow its twin declares as `-> T["a", "b"]` (loft#1880).
    ///
    /// Any leaf this cannot read answers no — the gate is a POSITIVE proof and an
    /// under-approximation, because answering yes wrongly makes a caller copy where the value
    /// was owned and orphan the store it was handed.
    pub(crate) fn every_return_leaf_views_one_of_as(
        data: &crate::data::Data,
        ops: &[Value],
        xs: &[u16],
        self_d: u32,
        whole_bind_views: bool,
        vars: &crate::variables::Function,
    ) -> bool {
        let mut sets: Vec<(u16, &Value)> = Vec::new();
        for op in ops {
            ViewWalk::collect_sets(op, &mut sets);
        }
        let rebound = ViewWalk::amp_rebound_vars(ops, data);
        let kept_xs: Vec<u16> = xs
            .iter()
            .copied()
            .filter(|x| {
                !rebound.contains(x)
                    && !sets
                        .iter()
                        .any(|(v, rhs)| v == x && !matches!(rhs.unspan(), Value::Null))
            })
            .collect();
        if kept_xs.is_empty() {
            return false;
        }
        let w = ViewWalk {
            data,
            sets: &sets,
            xs: &kept_xs,
            self_d,
            assumed: &[],
            whole_bind_views,
            vars,
        };
        // (found, all) over the leaves reached: a body with no leaf answers no, and one
        // leaf that does not view `xs` refuses the whole body.
        let mut acc = (false, true);
        let n = ops.len();
        for (i, op) in ops.iter().enumerate() {
            w.walk(op, i + 1 == n, &mut acc);
        }
        acc.0 && acc.1
    }

    /// `@FR-H-Read` — an instance hands the caller the store its returned local's
    /// dependencies name, and frees every other.  A local bound in more than one store
    /// holds, at the return, the store of whichever bind ran last on the path taken
    /// (`r = []; for x in v { r = [x] + r; } r` holds the first bind's store when the
    /// loop ran no round), and a rebind can leave its dependencies naming no store at
    /// all (`r = v; while … { r = r + v; } r` appends in place and depends on itself).
    /// Either way the dependencies are not the store the value is in, so the return
    /// delivers a copy, and every store the local held is freed as any local's is.  The
    /// concrete twin writes each bind into its return buffer instead.
    fn locals_returned_from_another_store(&self, ops: &[Value]) -> Vec<u16> {
        (0..self.vars.count())
            .filter(|&y| {
                !self.vars.is_argument(y)
                    && matches!(self.vars.tp(y).base(), Type::Vector(_, _))
                    && Self::yields_var(ops, y)
                    && {
                        let stores = self.bound_stores(ops, y);
                        let mut deps = self.vars.tp(y).depend();
                        deps.sort_unstable();
                        deps.dedup();
                        (!stores.is_empty() && deps != stores)
                            || self.bound_to_a_part(ops, y)
                            || (!choice_return_copy_off()
                                && (Self::chosen_again(ops, y)
                                    || self.built_stores(ops, y).iter().any(|s| !deps.contains(s))))
                    }
            })
            .collect()
    }

    /// The stores the body binds `x` in, sorted: the `s` of each `Set(x, OpGetField(s, …))` a
    /// whole write of a vector local lowers to.  A bind of any other shape (a call's result) is
    /// not counted, so an empty answer means "not known here" and leaves the return alone.
    fn bound_stores(&self, ops: &[Value], x: u16) -> Vec<u16> {
        let get_field = self.data.def_nr("OpGetField");
        let mut stores = Vec::new();
        for op in ops {
            op.walk(&mut |v| {
                if let Value::Set(y, rhs) = v
                    && *y == x
                    && let Value::Call(d, args) = rhs.unspan()
                    && *d == get_field
                    && let Some(Value::Var(s)) = args.first().map(Value::unspan)
                {
                    stores.push(*s);
                }
            });
        }
        stores.sort_unstable();
        stores.dedup();
        stores
    }

    /// Does `x` take one of several values (`v = if c { [a, a] } else { [a] }`) in a bind that runs
    /// again, or beside another bind?  Each arm fills a store of its own, so a later bind leaves the
    /// store of an earlier one behind, and which of them the return hands up is a fact of the run
    /// (loft#3271).  A choice made once fills one store, and that one is handed up.
    fn chosen_again(ops: &[Value], x: u16) -> bool {
        fn choice(v: &Value) -> bool {
            match v.unspan() {
                Value::If(..) => true,
                Value::Block(b) => b.operators.last().is_some_and(choice),
                Value::Insert(ops) => ops.last().is_some_and(choice),
                _ => false,
            }
        }
        // (the binds of a value, one of them a choice, one of those in a loop)
        fn note(n: &Value, x: u16, looped: bool, seen: &mut (usize, bool, bool)) {
            if let Value::Set(y, rhs) = n
                && *y == x
                && !matches!(rhs.unspan(), Value::Null)
            {
                seen.0 += 1;
                if choice(rhs) {
                    seen.1 = true;
                    seen.2 |= looped;
                }
            }
            let looped = looped || matches!(n, Value::Loop(_));
            n.for_each_child(&mut |c| note(c, x, looped, seen));
        }
        let mut seen = (0, false, false);
        for op in ops {
            note(op, x, false, &mut seen);
        }
        seen.1 && (seen.2 || seen.0 > 1)
    }

    /// The stores of the lists the body builds in a bind of `x`: `v = o ?? [a, a]` copies `o` into
    /// a store of `v`'s own, and takes the literal where it was built.
    fn built_stores(&self, ops: &[Value], x: u16) -> Vec<u16> {
        fn leaves(v: &Value, out: &mut Vec<u16>) {
            match v.unspan() {
                Value::Var(t) => out.push(*t),
                Value::If(_, t, e) => {
                    leaves(t, out);
                    leaves(e, out);
                }
                Value::Block(b) => {
                    if let Some(o) = b.operators.last() {
                        leaves(o, out);
                    }
                }
                Value::Insert(ops) => {
                    if let Some(o) = ops.last() {
                        leaves(o, out);
                    }
                }
                _ => {}
            }
        }
        let mut built = Vec::new();
        for op in ops {
            op.walk(&mut |v| {
                if let Value::Set(y, rhs) = v
                    && *y == x
                    && !matches!(rhs.unspan(), Value::Var(_))
                {
                    leaves(rhs, &mut built);
                }
            });
        }
        built.sort_unstable();
        built.dedup();
        built
            .iter()
            .filter(|&&t| t != x && !self.vars.is_argument(t))
            .flat_map(|&t| self.bound_stores(ops, t))
            .collect()
    }

    /// Does a bind give `x` a part of what no variable names (`if c { w = r[0]!.xs }`)?  It lies in
    /// a record the frame does not know as `x`'s store.
    fn bound_to_a_part(&self, ops: &[Value], x: u16) -> bool {
        let mut part = false;
        for op in ops {
            op.walk(&mut |v| {
                part |= matches!(v, Value::Set(y, rhs) if *y == x
                    && crate::use_analysis::projected_source(&self.data, rhs, true)
                        .is_some_and(|source| !matches!(source, Value::Var(_))));
            });
        }
        part
    }

    /// Does the body hand `x` up — as the tail or through a `return`?
    fn yields_var(ops: &[Value], x: u16) -> bool {
        fn leaf(v: &Value, x: u16, tail: bool) -> bool {
            match v.unspan() {
                Value::Return(inner) => leaf(inner, x, true),
                Value::Var(y) => tail && *y == x,
                Value::If(cond, t, e) => {
                    leaf(cond, x, false) || leaf(t, x, tail) || leaf(e, x, tail)
                }
                Value::Block(b) | Value::Loop(b) => {
                    let n = b.operators.len();
                    b.operators
                        .iter()
                        .enumerate()
                        .any(|(i, op)| leaf(op, x, tail && i + 1 == n))
                }
                Value::Insert(ops) => {
                    let n = ops.len();
                    ops.iter()
                        .enumerate()
                        .any(|(i, op)| leaf(op, x, tail && i + 1 == n))
                }
                // A `return` inside a value (`z = if c { return b; } else { a }`) is an exit too.
                inner => {
                    let mut found = false;
                    inner.for_each_child(&mut |c| found |= leaf(c, x, false));
                    found
                }
            }
        }
        let n = ops.len();
        ops.iter()
            .enumerate()
            .any(|(i, op)| leaf(op, x, i + 1 == n))
    }

    /// The one return copy of [`Self::promote_monomorph_vector_return`], `owned`-typed: every
    /// yielded parameter, every other returned local and, where `views`, every leaf that views
    /// a store fills it, so each path hands up the one store the frame minted.
    fn fill_return_copy(
        &mut self,
        ops: &mut Vec<Value>,
        result: &mut Type,
        owned: Type,
        yielded: &[u16],
        views: bool,
    ) {
        // (A list's copy is bare: `OpReplaceVector` writes into a store the copy has, absent
        // included, and a `τ?` local starts without one.)
        let filled = match owned.base() {
            list @ Type::Vector(_, _) => list.clone(),
            _ => owned.clone(),
        };
        let copy = self.create_unique("__ret_copy", &filled);
        if copy == u16::MAX {
            return;
        }
        self.vars.defined(copy);
        let rec_tp = match owned.base() {
            Type::Vector(elm, _) => self.append_elem_tp(elm),
            _ => 0,
        };
        for &param in yielded {
            for op in ops.iter_mut() {
                self.copy_returned_var_into(op, param, copy, rec_tp, false);
            }
            if let Some(last) = ops.last_mut() {
                self.copy_returned_var_into(last, param, copy, rec_tp, true);
            }
        }
        // A Join's other leaves — a local holding the recursive call's result (the join's arm
        // owner) — fill the same copy, so the return has ONE source.  Two sources are each
        // exempt from the frees on both paths, and the one the path did not return was
        // nobody's (loft#1872).
        for op in ops.iter_mut() {
            self.copy_other_returned_locals(op, yielded, copy, rec_tp, false);
        }
        if let Some(last) = ops.last_mut() {
            self.copy_other_returned_locals(last, yielded, copy, rec_tp, true);
        }
        // `@FR-F-Ret` (P4-D25) — and every leaf that VIEWS a store, a field of the instance's
        // own record or of a parameter, fills it too.
        let n = ops.len();
        for (i, op) in ops.iter_mut().enumerate() {
            self.copy_returned_views_into(op, copy, &filled, rec_tp, views, i + 1 == n);
        }
        ops.insert(0, crate::data::v_set(copy, Value::Null));
        *result = owned;
    }

    /// `@FR-F-Ret` (P4-D25) — does this instance's COLLECTION return hand a VIEW up where its
    /// return is owned?  The instance declares a borrow only where every return leaf views a
    /// parameter ([`Self::derive_monomorph_return_deps`] asks the same walk); anywhere else
    /// its return is owned, and a leaf that projects a store — `q.a` of the instance's own
    /// record, which its scope end frees, or `g.a` on a path beside a minted one — is copied
    /// into the one return copy, as the concrete twin copies it into its return buffer.
    /// Without it the caller read a freed store, or freed its own argument's.
    fn owned_return_views(&self, d_nr: u32, g_nr: u32, ops: &[Value]) -> bool {
        let ret = self.data.def(d_nr).returned();
        if crate::parser::control::view_return_copy_off()
            || !(matches!(ret.base(), Type::Vector(_, _)) || crate::parser::vectors::is_keyed(ret))
            || !ops
                .iter()
                .enumerate()
                .any(|(i, op)| self.has_view_leaf(op, i + 1 == ops.len()))
        {
            return false;
        }
        let params: Vec<u16> = self
            .data
            .def(d_nr)
            .attributes()
            .iter()
            .enumerate()
            .filter(|(_, a)| !a.hidden && crate::data::has_lifetime_concern(&a.typedef))
            .filter_map(|(i, _)| u16::try_from(i).ok())
            .collect();
        // A list is the caller's own whatever it was read out of, as the concrete twin's is.
        Self::lists_answered_whole(ret)
            || !Self::every_return_leaf_views_one_of_as(
                &self.data,
                ops,
                &params,
                g_nr,
                crate::parser::closures::collection_return_views_whole_binds(ret),
                &self.vars,
            )
    }

    /// `@FR-F-Ret` — does an instance answering a `ret` copy the part of an argument it answers?
    /// A list's bind takes the store it is handed, so a borrowed one would be the caller's own
    /// list under a second name; a record's bind copies a borrowed answer.
    /// `LOFT_NO_LIST_PART_ANSWER_COPY=1` publishes the borrow.
    pub(super) fn lists_answered_whole(ret: &Type) -> bool {
        matches!(ret.base(), Type::Vector(_, _))
            && !crate::env_once!(std::env::var_os("LOFT_NO_LIST_PART_ANSWER_COPY").is_some())
    }

    /// Is `v`, in return position, a projection of a store, or a read of one this frame keeps
    /// ([`Self::views_kept_store`])?  What it is read out of does not matter: a variable, a call's
    /// answer, which the frame holds and frees (`mk(x).xs`), an unwrapped element (`r[0]!.xs`) or
    /// a choice.  Any other bare variable is the copies' above to take.
    fn is_view_leaf(&self, v: &Value) -> bool {
        self.views_kept_store(v)
            || self.views_argument(v)
            // (A tuple's member is a part of a variable to the first of the two alone.)
            || (!matches!(v.unspan(), Value::Var(_))
                && (crate::use_analysis::projection_container_var(&self.data, v).is_some()
                    || crate::use_analysis::projected_source(&self.data, v, true).is_some()))
    }

    /// `@FR-F-Ret`, `@FR-B-View` — is `v` a local that views a store of the caller's: the element
    /// of a loop over a parameter (`for e in v { return e; }`)?  A `T?` parameter is read whole.
    fn views_argument(&self, v: &Value) -> bool {
        let Value::Var(x) = v.unspan() else {
            return false;
        };
        if *x >= self.vars.count() || self.vars.is_argument(*x) {
            return false;
        }
        let mut seen = vec![*x];
        let mut at = 0;
        while let Some(&y) = seen.get(at) {
            at += 1;
            for d in self.vars.tp(y).depend() {
                if d >= self.vars.count() || seen.contains(&d) {
                    continue;
                }
                if self.vars.is_argument(d) {
                    if !self.vars.label(d).starts_with("__") {
                        return true;
                    }
                } else {
                    seen.push(d);
                }
            }
        }
        false
    }

    /// The visible parameters `node` answers as they are, each once: the leaves
    /// [`Self::has_view_leaf`] walks.
    fn returned_params(&self, node: &Value, tail: bool, out: &mut Vec<u16>) {
        match node.unspan() {
            Value::Return(inner) => self.returned_params(inner, true, out),
            Value::If(cond, t, e) => {
                self.returned_params(cond, false, out);
                self.returned_params(t, tail, out);
                self.returned_params(e, tail, out);
            }
            Value::Block(b) | Value::Loop(b) => {
                let last = match node.unspan() {
                    Value::Block(_) => b.operators.len().wrapping_sub(1),
                    _ => usize::MAX,
                };
                for (i, op) in b.operators.iter().enumerate() {
                    self.returned_params(op, tail && i == last, out);
                }
            }
            Value::Insert(ops) => {
                for (i, op) in ops.iter().enumerate() {
                    self.returned_params(op, tail && i + 1 == ops.len(), out);
                }
            }
            Value::Var(x)
                if tail
                    && self.vars.is_argument(*x)
                    && !self.vars.label(*x).starts_with("__")
                    && !out.contains(x) =>
            {
                out.push(*x);
            }
            // A `return` inside a value (`z = if c { return b; } else { a }`) is an exit too.
            inner => inner.for_each_child(&mut |c| self.returned_params(c, false, out)),
        }
    }

    /// Does `node` hold a return leaf [`Self::is_view_leaf`] takes?  The tail when `tail`, and
    /// a `return` anywhere; a loop's last statement is not the function's value.
    fn has_view_leaf(&self, node: &Value, tail: bool) -> bool {
        match node.unspan() {
            Value::Return(inner) => self.has_view_leaf(inner, true),
            Value::If(cond, t, e) => {
                self.has_view_leaf(cond, false)
                    || self.has_view_leaf(t, tail)
                    || self.has_view_leaf(e, tail)
            }
            Value::Block(b) => {
                let n = b.operators.len();
                b.operators
                    .iter()
                    .enumerate()
                    .any(|(i, op)| self.has_view_leaf(op, tail && i + 1 == n))
            }
            Value::Loop(b) => b.operators.iter().any(|op| self.has_view_leaf(op, false)),
            Value::Insert(ops) => {
                let n = ops.len();
                ops.iter()
                    .enumerate()
                    .any(|(i, op)| self.has_view_leaf(op, tail && i + 1 == n))
            }
            v if tail && self.is_view_leaf(v) => true,
            // A `return` inside a value (`z = if c { return q.a; } else { a }`) is an exit too.
            v => {
                let mut found = false;
                v.for_each_child(&mut |c| found |= self.has_view_leaf(c, false));
                found
            }
        }
    }

    /// The copy of [`Self::owned_return_views`]: each view leaf becomes a whole copy into
    /// `copy` — `OpReplaceVector` for a vector, `OpReplaceKeyed` for a keyed kind, the ops the
    /// concrete spelling of the same bind emits — followed by `copy`.  Without `views` only
    /// the `null` of a `-> vector<T>?` is written there ([`Self::answers_no_list`]).
    fn copy_returned_views_into(
        &mut self,
        node: &mut Value,
        copy: u16,
        owned: &Type,
        rec_tp: i32,
        views: bool,
        tail: bool,
    ) {
        let replace = |p: &mut Self, leaf: Value| {
            if !matches!(leaf.unspan(), Value::Call(d, _) if p.data.loft_defined(*d)) {
                return p.collection_copy_into(copy, leaf, owned, rec_tp);
            }
            // A call runs its arguments first, so its answer is read into a name.
            let mut tp = owned.clone();
            for root in p.handed_views(&leaf) {
                tp = tp.depending(root);
            }
            let held = p.create_unique("__part", &tp);
            p.vars.defined(held);
            let fill = p.collection_copy_into(copy, Value::Var(held), owned, rec_tp)?;
            Some(Value::Insert(vec![crate::data::v_set(held, leaf), fill]))
        };
        if tail && (views && self.is_view_leaf(node) || self.answers_no_list(node, owned)) {
            let leaf = std::mem::replace(node, Value::Null);
            match replace(self, leaf.clone()) {
                Some(r) => *node = Value::Insert(vec![r, Value::Var(copy)]),
                None => *node = leaf,
            }
            return;
        }
        match node {
            Value::Span(b) => {
                self.copy_returned_views_into(&mut b.1, copy, owned, rec_tp, views, tail)
            }
            Value::Return(inner) => {
                if views && self.is_view_leaf(inner) || self.answers_no_list(inner, owned) {
                    let leaf = std::mem::replace(&mut **inner, Value::Null);
                    match replace(self, leaf.clone()) {
                        Some(r) => {
                            *node =
                                Value::Insert(vec![r, Value::Return(Box::new(Value::Var(copy)))]);
                        }
                        None => **inner = leaf,
                    }
                } else {
                    self.copy_returned_views_into(inner, copy, owned, rec_tp, views, true);
                }
            }
            Value::If(cond, t, e) => {
                self.copy_returned_views_into(cond, copy, owned, rec_tp, views, false);
                self.copy_returned_views_into(t, copy, owned, rec_tp, views, tail);
                self.copy_returned_views_into(e, copy, owned, rec_tp, views, tail);
            }
            Value::Block(b) => {
                let n = b.operators.len();
                for (i, op) in b.operators.iter_mut().enumerate() {
                    self.copy_returned_views_into(
                        op,
                        copy,
                        owned,
                        rec_tp,
                        views,
                        tail && i + 1 == n,
                    );
                }
                if tail && views {
                    b.result = owned.clone();
                }
            }
            Value::Loop(b) => {
                for op in &mut b.operators {
                    self.copy_returned_views_into(op, copy, owned, rec_tp, views, false);
                }
            }
            Value::Insert(ops) => {
                let n = ops.len();
                for (i, op) in ops.iter_mut().enumerate() {
                    self.copy_returned_views_into(
                        op,
                        copy,
                        owned,
                        rec_tp,
                        views,
                        tail && i + 1 == n,
                    );
                }
            }
            // A `return` inside a value (`z = if c { return b; } else { a }`) is an exit too.
            _ => node.for_each_child_mut(&mut |c| {
                self.copy_returned_views_into(c, copy, owned, rec_tp, views, false)
            }),
        }
    }

    /// Is the leaf `v` the `null` of a `vector<T>?`?  The local that owns the list is written absent
    /// there, as the concrete twin writes its buffer: the frame made its store on every path.
    fn answers_no_list(&self, v: &Value, owned: &Type) -> bool {
        matches!(owned.base(), Type::Vector(_, _))
            && matches!(v.unspan(), Value::Call(d, _) if self.data.def(*d).name() == "OpNullRefSentinel")
    }

    /// The copy of the collection `leaf` into `copy`, a local of type `owned`: the op a bind of
    /// that type emits.  `None` for a type that is no collection.
    pub(super) fn collection_copy_into(
        &mut self,
        copy: u16,
        leaf: Value,
        owned: &Type,
        rec_tp: i32,
    ) -> Option<Value> {
        if matches!(owned.base(), Type::Vector(_, _)) {
            return Some(self.cl(
                "OpReplaceVector",
                &[Value::Var(copy), leaf, Value::Int(rec_tp)],
            ));
        }
        let kt = self.keyed_known_type(owned)?;
        Some(self.cl(
            "OpReplaceKeyed",
            &[leaf, Value::Var(copy), Value::Int(i32::from(kt))],
        ))
    }

    /// The copy of the whole local `x` into `copy`, of `copy`'s type.
    fn whole_copy(&mut self, copy: u16, x: u16, rec_tp: i32) -> Option<Value> {
        let owned = self.vars.tp(copy).without_deps();
        self.collection_copy_into(copy, Value::Var(x), &owned, rec_tp)
    }

    /// The return half of [`Self::promote_monomorph_vector_return`]: every leaf `x` in return
    /// position — the tail when `tail`, a `return x` anywhere — becomes a copy into `copy`
    /// followed by `copy`, so what leaves the frame is a store the frame minted.
    fn copy_returned_var_into(
        &mut self,
        node: &mut Value,
        x: u16,
        copy: u16,
        rec_tp: i32,
        tail: bool,
    ) {
        match node {
            Value::Span(b) => self.copy_returned_var_into(&mut b.1, x, copy, rec_tp, tail),
            Value::Return(inner) => {
                if matches!(inner.unspan(), Value::Var(y) if *y == x) {
                    let Some(replace) = self.whole_copy(copy, x, rec_tp) else {
                        return;
                    };
                    *node = Value::Insert(vec![replace, Value::Return(Box::new(Value::Var(copy)))]);
                } else {
                    self.copy_returned_var_into(inner, x, copy, rec_tp, true);
                }
            }
            Value::Var(y) if tail && *y == x => {
                let Some(replace) = self.whole_copy(copy, x, rec_tp) else {
                    return;
                };
                *node = Value::Insert(vec![replace, Value::Var(copy)]);
            }
            Value::If(cond, t, e) => {
                self.copy_returned_var_into(cond, x, copy, rec_tp, false);
                self.copy_returned_var_into(t, x, copy, rec_tp, tail);
                self.copy_returned_var_into(e, x, copy, rec_tp, tail);
            }
            Value::Block(b) | Value::Loop(b) => {
                let n = b.operators.len();
                for (i, op) in b.operators.iter_mut().enumerate() {
                    self.copy_returned_var_into(op, x, copy, rec_tp, tail && i + 1 == n);
                }
                if tail {
                    b.result = self.vars.tp(copy).without_deps();
                }
            }
            Value::Insert(ops) => {
                let n = ops.len();
                for (i, op) in ops.iter_mut().enumerate() {
                    self.copy_returned_var_into(op, x, copy, rec_tp, tail && i + 1 == n);
                }
            }
            // A `return` inside a value (`z = if c { return b; } else { a }`) is an exit too.
            _ => node.for_each_child_mut(&mut |c| {
                self.copy_returned_var_into(c, x, copy, rec_tp, false)
            }),
        }
    }

    /// The other half of a copied return: a return leaf that is a LOCAL other than a copied
    /// parameter (and other than `copy` itself) is copied into `copy` too, so every leaf hands
    /// up the one store.  The local stays its own owner and is released at its scope's end.
    fn copy_other_returned_locals(
        &mut self,
        node: &mut Value,
        params: &[u16],
        copy: u16,
        rec_tp: i32,
        tail: bool,
    ) {
        let other = |y: u16, this: &Self| {
            y != copy
                && !params.contains(&y)
                && !this.vars.is_argument(y)
                && crate::parser::vectors::is_collection(this.vars.tp(y).base())
        };
        match node {
            Value::Span(b) => self.copy_other_returned_locals(&mut b.1, params, copy, rec_tp, tail),
            Value::Return(inner) => {
                if let Value::Var(y) = inner.unspan()
                    && other(*y, self)
                {
                    let y = *y;
                    let Some(replace) = self.whole_copy(copy, y, rec_tp) else {
                        return;
                    };
                    *node = Value::Insert(vec![replace, Value::Return(Box::new(Value::Var(copy)))]);
                } else {
                    self.copy_other_returned_locals(inner, params, copy, rec_tp, true);
                }
            }
            Value::Var(y) if tail && other(*y, self) => {
                let y = *y;
                let Some(replace) = self.whole_copy(copy, y, rec_tp) else {
                    return;
                };
                *node = Value::Insert(vec![replace, Value::Var(copy)]);
            }
            Value::If(cond, t, e) => {
                self.copy_other_returned_locals(cond, params, copy, rec_tp, false);
                self.copy_other_returned_locals(t, params, copy, rec_tp, tail);
                self.copy_other_returned_locals(e, params, copy, rec_tp, tail);
            }
            Value::Block(b) | Value::Loop(b) => {
                let n = b.operators.len();
                for (i, op) in b.operators.iter_mut().enumerate() {
                    self.copy_other_returned_locals(op, params, copy, rec_tp, tail && i + 1 == n);
                }
            }
            Value::Insert(ops) => {
                let n = ops.len();
                for (i, op) in ops.iter_mut().enumerate() {
                    self.copy_other_returned_locals(op, params, copy, rec_tp, tail && i + 1 == n);
                }
            }
            // A `return` inside a value (`z = if c { return b; } else { a }`) is an exit too.
            _ => node.for_each_child_mut(&mut |c| {
                self.copy_other_returned_locals(c, params, copy, rec_tp, false)
            }),
        }
    }

    /// @PLN165 D5 — a template returning an OPEN instance (`-> Box<T>`) declares the
    /// `__retbuf` its twin has (a record whatever `T` becomes), but its literal tail was a
    /// deferred `TV_OBJECT` the template's own parse could not deliver.  Lowered, it is the
    /// `"Object"` block the twin's tail is, so the delivery the twin's parse chose runs here
    /// on the instance — the literal builds into the caller's buffer (`BuildIntoBuffer`),
    /// and so do its literal mid-body exits.  `from_open` is the instance the return's open
    /// instance became; only such a return is touched.
    pub(crate) fn promote_monomorph_record_return(&mut self, d_nr: u32, from_open: bool) {
        let ret = self.data.definitions[d_nr as usize].returned.clone();
        let Some(td) = ret.base().heap_def_nr() else {
            return;
        };
        if !from_open {
            return;
        }
        let saved_ctx = self.context;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        self.context = d_nr;
        let mut code = std::mem::replace(&mut self.data.bodies[d_nr as usize].code, Value::Null);
        if let Value::Block(bl) = &mut code
            && !bl.operators.is_empty()
        {
            let l = &mut bl.operators;
            let delivery =
                self.classify_reference_delivery(&ret.base().depend(), l, "return from block");
            self.state_route_delivery(&delivery);
            if matches!(delivery, RefDelivery::BuildIntoBuffer { .. }) {
                self.dispatch_reference_delivery(delivery, td, l);
            }
            self.literal_exits_into_buffer(l);
        }
        self.data.bodies[d_nr as usize].code = code;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        self.context = saved_ctx;
    }

    pub(crate) fn promote_monomorph_text_return(&mut self, d_nr: u32) {
        // Only plain `text` / `text?` returns (tuple-of-text is a separate arc).
        if !matches!(
            self.data.definitions[d_nr as usize].returned.base(),
            Type::Text(_)
        ) {
            return;
        }
        // Swap parse context onto the monomorph: `create_unique` mutates
        // `self.vars`; `text_return` mutates `self.data.def(self.context)` +
        // `self.vars`.  `code` is moved OUT of `self.data` first so we can hold
        // `&mut code` while calling `&mut self` methods (code is a local, not
        // borrowed from self).
        let saved_ctx = self.context;
        // Swap the monomorph's variable table into `self.vars` (the old table is
        // parked in `def.variables` and swapped back below — `Function` has no
        // `Default`, so a swap, not a take).
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        self.context = d_nr;
        let mut code = std::mem::replace(&mut self.data.bodies[d_nr as usize].code, Value::Null);
        if let Value::Block(bl) = &mut code {
            let l = &mut bl.operators;
            // Same gate as parse_block's `do_tret_bind`: a promotable text tail.
            // ALSO promote a `BuiltLocal` tail (accumulator / concat / interpolation):
            // for a non-generic, `text_return` promotes those directly, but that path
            // is skipped for the generic template (control.rs I9-var guard), so a
            // generic monomorph's built-up text return would otherwise orphan — the
            // `run() -> text { label(42) }` / `label<T> -> text { x.to_text() + "!" }`
            // case (plan17_b).  The `__tret` bind + `text_return` below delivers it
            // through the hidden `&text` buffer exactly as the non-generic would.
            // @PLN85 forward-ref class.
            // @PLN85 corpus (p205 / 86) — ALSO promote a FORWARD-BORROW call tail
            // (`lab<T>(x) -> text { x.tolab() }`, where `tolab -> text["self"]`).
            // A non-generic forwards the borrow as a `text["x"]` view (the caller
            // frees the arg it borrows — leak-free), but a monomorph is built by IR
            // substitution and keeps the BARE declared `text` return: the arg-dep is
            // never derived, so the borrowed view is copied into an owned String and
            // orphaned on the interpreter (native RAII-drops it).  Deliver it through
            // the hidden `&text` buffer exactly as the manual rebind (`y = x.tolab();
            // y`) already does — a `Borrow::ForwardArg` verdict is only ever a call.
            let tail_promotable = l.last().is_some_and(|tail| {
                self.tret_bind_ok(tail, l)
                    || matches!(
                        self.classify_text_return(tail, l),
                        TextReturn::Owned(OwnedVia::BuiltLocal)
                            | TextReturn::Borrow(BorrowVia::ForwardArg)
                    )
            });
            // @PLN85 corpus (86 / if_describe) — an EARLY `return` (not the tail)
            // can be the orphaning path: `describe<T>(x) { if x.ok() { return
            // x.tolab() } ; "invalid" }` returns a forward-borrow through the guard
            // but a literal at the tail.  Promote on either signal, then deliver
            // EVERY return — tail and early — into the one `&text` buffer.
            let tail_ix = l.len().saturating_sub(1);
            let early_promotable = l[..tail_ix]
                .iter()
                .any(|op| self.early_text_return_orphans(op, l));
            // `LOFT_DBG_ACC=1` — the monomorph twin of `parse_block`'s gate line: every term
            // of the decision, one line per monomorph.
            if crate::env_once!(std::env::var_os("LOFT_DBG_ACC").is_some()) {
                eprintln!(
                    "[acc-mono] fn={} pass1={} tail_promotable={tail_promotable}                      early_promotable={early_promotable} if_acc={} tail={:?}",
                    self.data.def(d_nr).name(),
                    self.first_pass,
                    self.monomorph_if_acc_ok(d_nr, l, &bl.result),
                    l.last().map(|t| self.classify_text_return(t, l)),
                );
            }
            if tail_promotable || early_promotable {
                let tv = self.create_unique("__tret", &Type::Text(Deps::none()));
                if tv != u16::MAX {
                    // Route every EARLY `return <e>` through the buffer:
                    // `return <e>` → `{ Set(__tret, <e>); return __tret }`.
                    let last = l.len() - 1;
                    for op in &mut l[..last] {
                        Self::rewrite_text_returns_into(op, tv);
                    }
                    if matches!(l[last].unspan(), Value::Return(_)) {
                        let ret = std::mem::replace(
                            &mut l[last],
                            Value::Return(Box::new(Value::Var(tv))),
                        );
                        l.insert(last, crate::data::v_set(tv, Self::peel_to_inner_call(ret)));
                    } else {
                        let call = std::mem::replace(&mut l[last], Value::Var(tv));
                        l.insert(last, crate::data::v_set(tv, call));
                    }
                    // `text_return([tv])` stamps the hidden `&text` buffer attr on
                    // the monomorph def and rewrites its returned type — the same
                    // call `block_result` makes for a non-generic text tail.
                    self.text_return(&[tv]);
                }
            } else if self.monomorph_if_acc_ok(d_nr, l, &bl.result) {
                // The `do_if_acc` half of `parse_block`.  A value-yielding `if`/`match`
                // text tail is not a `__tret` bind — binding the whole branch as one
                // value is what native rejects — so each ARM writes an accumulator
                // instead, and `text_return` promotes that accumulator to the caller's
                // hidden `&text` buffer.  Identical rewrite, identical gate.
                //
                // Without it a monomorph kept the owned-by-value tail its non-generic
                // twin never has: the scope pass materialised it into a `skipfree`
                // `__ret_N` the callee hands out and nobody frees — one orphaned String
                // per call, where @FR-F-Ret owes each instance its twin's delivery.  An
                // `a?` discharge is an `If`, which is why a `-> T` generic reaches this and not the bind above.
                let acc_type = if matches!(self.data.def(d_nr).returned(), Type::Optional(_)) {
                    Type::Optional(Box::new(Type::Text(Deps::none())))
                } else {
                    Type::Text(Deps::none())
                };
                let av = self.create_unique("__acc", &acc_type);
                if av != u16::MAX {
                    let last = l.len() - 1;
                    let mut tail = std::mem::replace(&mut l[last], Value::Null);
                    let is_ret = matches!(tail.unspan(), Value::Return(_));
                    if let Value::Return(inner) = tail {
                        tail = *inner;
                    }
                    Self::push_text_arms_into(&mut tail, av, &self.data);
                    l[last] = tail;
                    // Load-bearing, exactly as at the parse-time site: the per-arm `Set`s
                    // live INSIDE the branch, so nothing else introduces `av` here.
                    l.insert(last, crate::data::v_set(av, Value::Text(String::new())));
                    l.push(if is_ret {
                        Value::Return(Box::new(Value::Var(av)))
                    } else {
                        Value::Var(av)
                    });
                    self.text_return(&[av]);
                    bl.result = Type::Text(Deps::frame1(av));
                }
            }
        }
        // Restore: move code back, swap the (now-promoted) monomorph vars back
        // into `def.variables`, reset context.
        self.data.bodies[d_nr as usize].code = code;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        self.context = saved_ctx;
    }
}

/// The walk [`Parser::every_return_leaf_views_one_of_as`] makes: which locals, through projections
/// and self calls alone, still view one of the parameters `xs`.
struct ViewWalk<'a> {
    data: &'a crate::data::Data,
    /// Every definition of every local, so a leaf naming one is resolved to the right-hand
    /// sides it was bound from.
    sets: &'a [(u16, &'a Value)],
    xs: &'a [u16],
    self_d: u32,
    /// Generic templates assumed to hand back a view of their arguments — the ones whose own
    /// bodies this check is inside, read by co-induction (`template_call_views`).
    assumed: &'a [u32],
    /// A whole-variable bind (`s = x`) is a VIEW of `x`: true for a collection return, where
    /// the bind shares the store, false for a record, where it copies (`@FR-B-Copy`).
    whole_bind_views: bool,
    /// The variable table of the body walked, so a whole bind is judged by what it binds.
    vars: &'a crate::variables::Function,
}

impl<'a> ViewWalk<'a> {
    /// Is local `y` a RECORD, which a whole bind copies (`@FR-B-Copy`)?  No for a collection,
    /// for a type variable's placeholder, and for a number outside the table.
    fn binds_record(&self, y: u16) -> bool {
        !view_return_copy_off()
            && (y as usize) < self.vars.count() as usize
            && match self.vars.tp(y).base() {
                Type::Reference(td, _) => !self.data.is_type_var_placeholder(*td),
                Type::Enum(_, true, _) => true,
                _ => false,
            }
    }

    fn collect_sets(v: &'a Value, out: &mut Vec<(u16, &'a Value)>) {
        match v.unspan() {
            Value::Set(y, rhs) => {
                out.push((*y, rhs));
                Self::collect_sets(rhs, out);
            }
            Value::Return(inner) | Value::Drop(inner) => Self::collect_sets(inner, out),
            Value::If(c, t, e) => {
                Self::collect_sets(c, out);
                Self::collect_sets(t, out);
                Self::collect_sets(e, out);
            }
            Value::Block(b) | Value::Loop(b) => {
                for op in &b.operators {
                    Self::collect_sets(op, out);
                }
            }
            Value::Insert(o) | Value::Parallel(o) => {
                for op in o {
                    Self::collect_sets(op, out);
                }
            }
            Value::Call(_, args) => {
                for a in args {
                    Self::collect_sets(a, out);
                }
            }
            _ => {}
        }
    }

    /// Variables passed via `OpCreateStack(Var(v))` to a `&` callee that rebinds that parameter
    /// to an owned store (`@FR-F-ParamRef`): such a parameter does not view its entry store
    /// on every path.
    fn amp_rebound_vars(ops: &[Value], data: &crate::data::Data) -> Vec<u16> {
        fn walk(
            n: &Value,
            data: &crate::data::Data,
            cs: u32,
            cache: &mut crate::parser::ParamWalk,
            out: &mut Vec<u16>,
        ) {
            if let Value::Call(callee, args) = n.unspan()
                && (*callee as usize) < data.definitions.len()
            {
                for (i, a) in args.iter().enumerate() {
                    if let Value::Call(op, cargs) = a.unspan()
                        && *op == cs
                        && let Some(Value::Var(v)) = cargs.first().map(Value::unspan)
                        && !out.contains(v)
                        && data
                            .def(*callee)
                            .attributes
                            .get(i)
                            .is_some_and(|at| at.typedef.is_amp_rebindable_heap())
                        && crate::parser::callee_param_rebinds_owned(*callee, data, cache)
                            .get(i)
                            .copied()
                            .unwrap_or(false)
                    {
                        out.push(*v);
                    }
                }
            }
            n.for_each_child(&mut |c| walk(c, data, cs, cache, out));
        }
        let cs = data.def_nr("OpCreateStack");
        let mut cache = crate::parser::ParamWalk::default();
        let mut out = Vec::new();
        for op in ops {
            walk(op, data, cs, &mut cache, &mut out);
        }
        out
    }

    /// Does local `y`, through projections and self calls alone, still view one of `xs`?
    /// `seen` is the cycle guard a work-list over user code needs; a local reached twice
    /// answers no rather than looping.
    fn local_views(&self, y: u16, seen: &mut Vec<u16>) -> bool {
        if self.xs.contains(&y) {
            return true;
        }
        if seen.contains(&y) {
            return false;
        }
        seen.push(y);
        let mut any = false;
        for (_, rhs) in self.sets.iter().filter(|(v, _)| *v == y) {
            // A null declaration (`Set(y, Null)`, the work-ref's entry init) names no store:
            // it neither views `xs` nor refuses the local.
            if matches!(rhs.unspan(), Value::Null) {
                continue;
            }
            // loft#1880 — a SELF call handed views of `xs` in their own positions answers what
            // this body answers, by the induction this walk is.
            if self.self_call_views(rhs, seen) || self.forwarded_call_views(rhs, seen) {
                any = true;
                continue;
            }
            // A collection local bound whole from another (`s = x`) shares its store.
            if self.whole_bind_views
                && let Value::Var(z) = rhs.unspan()
            {
                // …and a RECORD local bound whole is a copy (`@FR-B-Copy`), whatever the body
                // returns: `q = g; q.a` hands back a field of the instance's own record, which
                // its scope end frees, so it views no parameter.  Judged by the bound local's
                // type, not the return's.  A type variable's placeholder is no record yet, and
                // keeps the collection answer.  `LOFT_NO_VIEW_RETURN_COPY=1` reads it as a view.
                if self.binds_record(y) {
                    return false;
                }
                if !self.local_views(*z, seen) {
                    return false;
                }
                any = true;
                continue;
            }
            // The one home for *which container did this view come out of* — it peels the
            // whole chain, both projection spellings and a struct-enum payload base.
            let Some(base) = crate::use_analysis::projection_container_var(self.data, rhs) else {
                return false;
            };
            if !self.local_views(base, seen) {
                return false;
            }
            any = true;
        }
        any
    }

    /// A call to ANOTHER function whose return borrows its arguments hands back a view of
    /// what it was handed (`@FR-F-Ret`'s borrow, read off the callee's return deps): it views
    /// `xs` when every argument position the return borrows is handed a view of `xs`.  A
    /// callee with no return dep owns what it returns, and a hidden dep is its own buffer —
    /// neither views anything here, which is the answer the walk gave every call before.
    /// loft#1934 found it: `fn via<T: P>(x: T) -> T { x.pick() }` over `pick(self) -> S {
    /// self }` read as owned, so the caller adopted its own argument's record.
    fn forwarded_call_views(&self, rhs: &Value, seen: &[u16]) -> bool {
        let Value::Call(d, args) = rhs.unspan() else {
            return false;
        };
        if *d == self.self_d || *d as usize >= self.data.definitions() as usize {
            return false;
        }
        let callee = self.data.def(*d);
        let borrowed = callee.returned.depend();
        if borrowed.is_empty() {
            return self.template_call_views(*d, args, seen);
        }
        borrowed.iter().all(|&i| {
            callee.attributes.get(i as usize).is_some_and(|a| !a.hidden)
                && match args.get(i as usize).map(Value::unspan) {
                    Some(Value::Var(y)) => self.local_views(*y, &mut seen.to_vec()),
                    Some(arg) => self.leaf_views(arg),
                    None => false,
                }
        })
    }

    /// loft#1872 — a call to a GENERIC template, which declares no return dep (its `-> T` is
    /// resolved per instance), in a recursion that runs through it (`pick` → `pick_again` →
    /// `pick`).  It hands back a view of its arguments when every return leaf of its own body
    /// views its own heap parameters, where a call back into a template already being checked
    /// counts as such a view (the co-induction a mutual recursion is); and then this call views
    /// `xs` when every heap argument it is handed does.  Anything else answers no, the answer
    /// before.  `LOFT_NO_TEMPLATE_CALL_VIEW=1` keeps that answer everywhere.
    fn template_call_views(&self, d: u32, args: &[Value], seen: &[u16]) -> bool {
        if crate::env_once!(std::env::var_os("LOFT_NO_TEMPLATE_CALL_VIEW").is_some()) {
            return false;
        }
        let callee = self.data.def(d);
        let callee_body = self.data.body(d);
        let heap: Vec<u16> = callee
            .attributes
            .iter()
            .enumerate()
            .filter(|(_, a)| !a.hidden && crate::data::has_lifetime_concern(&a.typedef))
            .filter_map(|(i, _)| u16::try_from(i).ok())
            .collect();
        let generic_param = |i: usize| {
            callee.attributes.get(i).is_some_and(|a| {
                !a.hidden && matches!(a.typedef.base(), crate::data::Type::Unknown(_))
            })
        };
        let args_view = || {
            args.iter().enumerate().all(|(i, a)| {
                if !(heap.contains(&(i as u16)) || generic_param(i)) {
                    return true;
                }
                match a.unspan() {
                    Value::Var(y) => self.local_views(*y, &mut seen.to_vec()),
                    other => self.leaf_views(other),
                }
            })
        };
        if self.assumed.contains(&d) || d == self.self_d {
            return args_view();
        }
        if callee.def_type != crate::data::DefType::Generic {
            return false;
        }
        let Value::Block(bl) = &callee_body.code else {
            return false;
        };
        let params: Vec<u16> = (0..callee.attributes.len())
            .filter(|&i| heap.contains(&(i as u16)) || generic_param(i))
            .filter_map(|i| u16::try_from(i).ok())
            .collect();
        if params.is_empty() {
            return false;
        }
        let mut assumed: Vec<u32> = self.assumed.to_vec();
        assumed.push(self.self_d);
        let mut sets: Vec<(u16, &Value)> = Vec::new();
        for op in &bl.operators {
            ViewWalk::collect_sets(op, &mut sets);
        }
        let inner = ViewWalk {
            data: self.data,
            sets: &sets,
            xs: &params,
            self_d: d,
            assumed: &assumed,
            whole_bind_views: self.whole_bind_views,
            vars: &callee_body.variables,
        };
        let mut acc = (false, true);
        let n = bl.operators.len();
        for (i, op) in bl.operators.iter().enumerate() {
            inner.walk(op, i + 1 == n, &mut acc);
        }
        acc.0 && acc.1 && args_view()
    }

    fn self_call_views(&self, rhs: &Value, seen: &[u16]) -> bool {
        let Value::Call(d, args) = rhs.unspan() else {
            return false;
        };
        if *d != self.self_d {
            return false;
        }
        self.xs
            .iter()
            .all(|&x| match args.get(x as usize).map(Value::unspan) {
                Some(Value::Var(y)) => self.local_views(*y, &mut seen.to_vec()),
                Some(arg) => crate::use_analysis::projection_container_var(self.data, arg)
                    .is_some_and(|base| self.local_views(base, &mut seen.to_vec())),
                None => false,
            })
    }

    fn leaf_views(&self, leaf: &Value) -> bool {
        if let Value::Var(y) = leaf.unspan() {
            return self.local_views(*y, &mut Vec::new());
        }
        if self.self_call_views(leaf, &[]) || self.forwarded_call_views(leaf, &[]) {
            return true;
        }
        match crate::use_analysis::projection_container_var(self.data, leaf) {
            Some(base) => self.local_views(base, &mut Vec::new()),
            None => false,
        }
    }

    pub(super) fn walk(&self, v: &Value, tail: bool, acc: &mut (bool, bool)) {
        match v.unspan() {
            Value::Return(inner) => self.walk(inner, true, acc),
            Value::If(_, t, e) => {
                self.walk(t, tail, acc);
                self.walk(e, tail, acc);
            }
            Value::Block(b) | Value::Loop(b) => {
                let n = b.operators.len();
                for (i, op) in b.operators.iter().enumerate() {
                    self.walk(op, tail && i + 1 == n, acc);
                }
            }
            Value::Insert(ops) => {
                let n = ops.len();
                for (i, op) in ops.iter().enumerate() {
                    self.walk(op, tail && i + 1 == n, acc);
                }
            }
            Value::Null if tail => {}
            other if tail => {
                acc.0 = true;
                if !self.leaf_views(other) {
                    acc.1 = false;
                }
            }
            _ => {}
        }
    }
}

/// The local a block's view copy (`materialized_view_return`) fills, where `v` is a block that
/// hands that copy up.
fn view_copy_yielded(v: &Value) -> Option<u16> {
    let Value::Block(bl) = v.unspan() else {
        return None;
    };
    match bl.operators.last()?.unspan() {
        Value::Var(w) if bl.name == "materialized_view_return" => Some(*w),
        // (The absent arm of a record's presence test.)
        Value::If(_, _, present) => view_copy_yielded(present),
        last => view_copy_yielded(last),
    }
}

/// `LOFT_NO_CHOICE_RETURN_COPY=1`: a generic hands up a list local that a choice, or a list built in
/// place, gave its value as it stands (loft#3271).
fn choice_return_copy_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_CHOICE_RETURN_COPY").is_some())
}
