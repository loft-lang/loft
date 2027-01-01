// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! What a block answers: its tail checked against the type the block must give, and the copy, the
//! conversion or the refusal that check asks for.

use super::control::{definitely_returns, ends_in_halt, give_halt_a_value, tail_has_tuple_leaf};
use super::return_delivery::{Delivery, RefDelivery};
use super::return_promotion::RetSite;
use super::{DefType, Level, Parser, Position, Type, Value, diagnostic_format};
use crate::data::Deps;

/// A tuple literal as it is written: of each member, whether that is a tuple literal too.  The code of
/// one is a list of values, as that of a tuple read from a record is; there the members are places on
/// one path, and the members beside the one that is read are not run.
pub(crate) struct WrittenTuple(pub(super) Vec<Option<WrittenTuple>>);

impl WrittenTuple {
    pub(super) fn member(mut self, idx: usize) -> Option<WrittenTuple> {
        self.0.get_mut(idx).and_then(Option::take)
    }
}

impl Parser {
    /// `@FR-T-Cons` — the members of a tuple literal are made left to right, and then member `idx`
    /// is read: `(f(), b, g()).1` is the block `{ f(); m = b; g(); m }` a programmer would write.
    /// A member before or after it that only reads is left out, which nothing can see, and where
    /// none behind it runs, `b` is the block's tail itself.  `t` is the member's type, and is
    /// answered as the local's where one holds it.
    pub(super) fn member_after_others(
        &mut self,
        members: Vec<Value>,
        elems: &[Type],
        idx: usize,
        t: &mut Type,
    ) -> Value {
        let mut statements = Vec::new();
        let mut asked = Value::Null;
        let last_run = members
            .iter()
            .enumerate()
            .rposition(|(i, m)| i != idx && !Self::reads_only_value(&self.data, m));
        for (i, member) in members.into_iter().enumerate() {
            let (member, member_tp) = Self::out_of_the_tuple(member, &elems[i]);
            if i != idx {
                if !Self::reads_only_value(&self.data, &member) {
                    self.push_discarded(&mut statements, member, &member_tp);
                }
                continue;
            }
            if matches!(member_tp.base(), Type::Function(..)) {
                *t = member_tp;
            }
            if last_run.is_some_and(|last| last > idx) {
                let held_tp = if matches!(member.unspan(), Value::Block(bl) if bl.name == "Object")
                {
                    t.without_deps()
                } else {
                    t.clone()
                };
                let held = self.create_unique("member", &held_tp);
                self.vars.mark_user_named(held);
                statements.push(crate::data::v_set(held, member));
                *t = held_tp.depending(held);
                asked = Value::Var(held);
            } else {
                asked = member;
            }
        }
        statements.push(asked);
        crate::data::v_block(statements, t.clone(), "block")
    }

    /// `@FR-L-CapOwn` — the statements that bind the function value `callee` to the temporary `tmp`
    /// it is called through.  Of a block that only runs something beside the value, the value is
    /// bound itself: `{ g(); m = mk(); h(); m }(3)` is `g(); tmp = mk(); h(); tmp(3)`, so the
    /// closure has one name, which releases it.  The bind and what runs ahead of it are one list.
    /// A block that binds another local is kept whole: that local ends before the call.
    pub(super) fn bound_callee(tmp: u16, callee: Value) -> Vec<Value> {
        let whole = |callee| vec![crate::data::v_set(tmp, callee)];
        let Value::Block(b) = callee.unspan() else {
            return whole(callee);
        };
        let Some((tail, ahead)) = b.operators.split_last() else {
            return whole(callee);
        };
        let held = match tail.unspan() {
            _ if b.name != "block" => return whole(callee),
            Value::Var(m) => ahead
                .iter()
                .position(|op| matches!(op.unspan(), Value::Set(v, _) if v == m))
                .map(|at| (*m, at)),
            Value::Call(..) => None,
            _ => return whole(callee),
        };
        let runs_only = |op: &Value| match op.unspan() {
            Value::Drop(_) | Value::Line(_) => true,
            Value::Block(d) => d.name == "discard",
            _ => false,
        };
        let names = |op: &Value| {
            op.any_node(&mut |n| {
                crate::ir_shape::names_var(n, tmp)
                    || held.is_some_and(|(m, _)| crate::ir_shape::names_var(n, m))
            })
        };
        if matches!(tail.unspan(), Value::Var(_)) != held.is_some()
            || ahead
                .iter()
                .enumerate()
                .any(|(i, op)| held.is_none_or(|(_, at)| i != at) && (!runs_only(op) || names(op)))
        {
            return whole(callee);
        }
        let (at, value) = match held.map(|(_, at)| (at, ahead[at].unspan())) {
            Some((at, Value::Set(_, made))) => (at, (**made).clone()),
            _ => (ahead.len(), tail.clone()),
        };
        let mut first = ahead[..at].to_vec();
        first.push(crate::data::v_set(tmp, value));
        let behind = ahead.get(at + 1..).unwrap_or_default();
        let mut ops = vec![Value::Insert(first)];
        ops.extend(behind.iter().cloned());
        ops
    }

    /// `f = { m = mk(); g(); m }` as `f = mk(); g()`, for a function value: the closure has one name
    /// ([`Self::bound_callee`]).  With two, each release of either would compare the two at run time.
    pub(super) fn closure_bound_once(&self, statement: &Value) -> Option<Vec<Value>> {
        let Value::Set(f, value) = statement.unspan() else {
            return None;
        };
        if self.first_pass
            || !matches!(self.vars.tp(*f).base(), Type::Function(..))
            || !matches!(value.unspan(), Value::Block(_))
        {
            return None;
        }
        let mut ops = Self::bound_callee(*f, (**value).clone());
        let Value::Insert(first) = ops[0].unspan() else {
            return None;
        };
        let first = first.clone();
        ops.splice(0..1, first);
        Some(ops)
    }

    /// A tuple's member as it is without the tuple.  A closure a call answers is bound to a local
    /// of its own for the tuple (`tuple_member_fn_local`): the call alone is the value.
    pub(super) fn out_of_the_tuple(member: Value, tp: &Type) -> (Value, Type) {
        if matches!(tp.base(), Type::Function(..))
            && let Value::Block(bl) = member.unspan()
            && bl.name == "tuple_member_copy"
            && let [bind, _] = bl.operators.as_slice()
            && let Value::Set(_, made) = bind.unspan()
            && matches!(made.unspan(), Value::Call(..))
        {
            return ((**made).clone(), tp.without_deps());
        }
        (member, tp.clone())
    }

    /// Is this block's tail a value BRANCH handing back TWO OR MORE different parameters
    /// (loft#1368)?
    ///
    /// The shape no caller can witness: with one nameable source the caller's guarded bind
    /// copies correctly, and with two it can name only the first, so the arm that borrowed the
    /// other is adopted and the write lands on the caller's argument.
    ///
    /// Asked of the ARMS, not of the declared return deps.  A MONOMORPH's return type carries
    /// no deps at all — `t_4Node_pickg` returns a bare `ref(Node)?` where its concrete twin
    /// returns `Node["p", "q"]?` — so a deps test sees the generic instance as borrowing
    /// nothing and leaves exactly the shape a generic makes easiest to write unguarded.
    pub(super) fn tail_is_borrowing_branch(&self, l: &[Value]) -> bool {
        let Some(tail) = l.last() else {
            return false;
        };
        self.is_borrowing_branch(tail)
    }

    /// [`Self::tail_is_borrowing_branch`] asked of one value.
    /// Is `x` the local pass 1 renamed onto this function's hidden return buffer?  It is an
    /// argument by pass 2, but it holds what this frame put there, not a caller's value.
    pub(super) fn is_promoted_buffer(&self, x: u16) -> bool {
        if self.context == u32::MAX || !self.vars.is_argument(x) {
            return false;
        }
        let name = self.vars.name(x);
        let def = self.data.def(self.context);
        self.vars.label(x) != "__retbuf"
            && def
                .attr_names
                .get(name)
                .is_some_and(|&a| def.attributes()[a].hidden)
    }

    pub(super) fn is_borrowing_branch(&self, tail: &Value) -> bool {
        fn arm_params(v: &Value, vars: &crate::variables::Function, out: &mut Vec<u16>) -> bool {
            match v.unspan() {
                Value::If(_, t, f) => {
                    let _ = arm_params(t, vars, out);
                    let _ = arm_params(f, vars, out);
                    true
                }
                Value::Block(bl) => bl
                    .operators
                    .last()
                    .is_some_and(|x| arm_params(x, vars, out)),
                Value::Var(x) => {
                    if vars.is_argument(*x) && !out.contains(x) {
                        out.push(*x);
                    }
                    false
                }
                _ => false,
            }
        }
        let mut params = Vec::new();
        arm_params(tail, &self.vars, &mut params) && params.len() > 1
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the steps a tail goes through are ordered, each reading the tail and type the one before left"
    )]
    pub(crate) fn block_result(
        &mut self,
        context: &str,
        result: &Type,
        t: &Type,
        l: &mut [Value],
        tail_pos: &Position,
    ) -> Type {
        // loft#945 — a short lambda whose return type nothing named takes it from its own
        // body, HERE: the tail's type is known for the first time, and the delivery
        // machinery below has not run yet.  Both halves matter.  Reading the type after
        // the body parsed instead would set it on pass 1 only after pass 1's body had
        // already been lowered as if it returned nothing, so the hidden text buffer
        // appeared on pass 2 alone — the H5 two-pass contract violation that turned an
        // honest `xs.map(|s| { "{s}!" })` into an internal compiler error.  Pass 2 finds
        // `returned` already set from pass 1, so the adoption is a pass-1-only event and
        // the two passes lower the same signature.
        if context == "return from block" {
            self.note_lambda_answer(t);
        }
        let adopted;
        let result = if context == "return from block"
            && self.context != u32::MAX
            && self.infer_ret_defs.contains(&self.context)
            && matches!(self.data.def(self.context).returned(), Type::Void)
            && !t.is_unknown()
            && !matches!(t, Type::Void | Type::Never)
        {
            // `unrewritten` as well as `without_deps`: a struct-literal tail carries the
            // `Rewritten` marker that says it was built in place, and a marker is a fact
            // about the EXPRESSION, not a type a signature can name (loft#943).
            // A lifetime-bearing tuple is boxed as a declared one is (`boxed_tuple_return`,
            // loft#1349): handed up bare, its text member is a `__ret_text_N` the callee cannot
            // free and the caller only copies from.
            // `@FR-L-Null` — a tail read out of a `vector<S?>` element is typed as the slot it
            // is stored in; what the lambda answers is the `S?` its author wrote (loft#3229).
            // `LOFT_NO_LAMBDA_ANSWERS_VALUE=1` answers the slot again.
            let answer = t.unrewritten().without_deps();
            let answer = self.data.slot_value_type(&answer).unwrap_or(answer);
            // `@FR-C-Var` — no function answers one variant, declared or inferred.
            let answer = Self::whole_element(&self.data, answer);
            adopted = self.boxed_tuple_return(answer);
            self.data.definitions[self.context as usize].returned = adopted.clone();
            // Remembered past the body, where `infer_ret_defs` is cleared: the late
            // buffer reservation between the passes admits a lambda only if its return
            // came from here (see `Parser::adopted_ret_defs`).
            self.adopted_ret_defs.insert(self.context);
            &adopted
        } else {
            if self.first_pass
                && context == "return from block"
                && self.context != u32::MAX
                && self.infer_ret_defs.contains(&self.context)
                && matches!(self.data.def(self.context).returned().base(), Type::Void)
                && t.is_unknown()
                && let Some(callee) = self.last_forward_call.take()
            {
                self.late_lambda_returns.push((self.context, callee, false));
            }
            result
        };
        // `@FR-C-Never` — a halt (`exit`, `panic`) never returns, so it fits wherever a value is
        // wanted, as `?? panic(…)` already reads it.  The tail keeps the halt as a statement and
        // answers the expected type's null after it, which no run reaches: every arm then has
        // a value of the joined type, and every emitter types the block (loft#2260).
        if matches!(t.base(), Type::Void | Type::Never)
            && !matches!(result.base(), Type::Void | Type::Never | Type::Unknown(_))
            && let Some(last) = l.len().checked_sub(1)
            && ends_in_halt(&self.data, &l[last])
        {
            let value = self.null_value(result);
            give_halt_a_value(&mut l[last], value, result);
            let typed = result.clone();
            return self.block_result(context, &typed, &typed, l, tail_pos);
        }
        let mut tp = t.clone();
        // @FR-F-Ret — a block VALUE whose tail is a call that may hand back an argument is
        // copied at the bind that takes it.
        if context != "return from block"
            && let Some(last) = l.len().checked_sub(1)
            && let Some(lifted) = self.lift_borrowing_call_value(t, &mut l[last])
        {
            return lifted;
        }
        // @PLN85 move-on-block-return (block-return-move.md): a block used as a
        // VALUE — NOT a function return (those flow through the delivery
        // classifier below) — whose tail views a struct LOCAL that is DEFINED
        // INSIDE this block must not escape as a borrow. Borrowing leaks the
        // local's store (the escaping return var is freed by nobody) and, via
        // slot reuse with the still-live consumer, corrupts (`a={z=P{1,2};z};
        // b={z=P{3,4};z}` → a reads b's values). Copy the view into an owned
        // work-ref (the proven #306 `materialize_view_return` path) so the
        // consumer ADOPTS its own store; the original local is then freed by the
        // normal block-scope sweep (it is no longer the escaping return var). A
        // tail that views an OUTER local (`a = { base }`, `base` defined before
        // the block) is a genuine borrow the consumer keeps — the block does not
        // define it, so `block_defines_var` is false and it is left alone.
        if context != "return from block"
            && let Type::Reference(td, ls) = t.base()
            && ls.iter().any(|&v| Self::block_defines_var(l, v))
        {
            let td = *td;
            // `@FR-N-Join` — the copy is of a value that may be absent: `{ v = f(); v }` over an
            // `S?` answers `S?`.
            let answered = |owned: Type| {
                if t.peel_optional().1 {
                    Type::optional(owned)
                } else {
                    owned
                }
            };
            // loft#2188 — pass 1 reports what pass 2 lowers this to: an owned copy, not a borrow
            // of the block's local.  The binding takes its type from pass 1, and a branch
            // `r = if s == 0 { mk(q) } else { t = mk(w); t }` read as a borrow of `t` there,
            // so `r` was never freed and the other arm's fresh store leaked on every run that
            // took it — on both backends.
            if self.first_pass {
                return answered(Type::Reference(td, Deps::none()));
            }
            let last = l.len() - 1;
            let w = self.materialize_view_value(td, &mut l[last]);
            return answered(self.vars.tp(w).clone());
        }
        // loft#1494 — the COLLECTION half of the arm above, and the same rule: a block used
        // as a VALUE whose tail reads a collection OUT OF a local defined inside it
        // (`{ b = BoxF { … }; b.items }`) hands the consumer a reference into `b`'s store,
        // which the block frees on the way out.  The consumer then copies from a released
        // store — the right answer for as long as the bytes survive, `0xDEADBEEF` under
        // `LOFT_POISON=1`.
        //
        // The arm above cannot serve it: a collection is not a `Reference`, and
        // `OpCopyRecord` is not how a collection is copied.  Cure it the same way through the
        // collection's own copy — bind the tail to a fresh local, which gives it a buffer of
        // its own (`@FR-B-Copy`) — after which `b` is no longer what the block yields and
        // takes the ordinary block-scope sweep.
        //
        // Both halves belong to the BLOCK rather than to a consumer.  Five consumers read
        // such a block by wrapping it from OUTSIDE — a return delivery, a call argument, a
        // struct-literal field, an operator, a field write — so a delivery sunk per consumer
        // would have to be written five times and would still miss the sixth; the two that
        // were already right (a plain bind, a `for`) are the ones that sink it.
        //
        // A tail reading an OUTER local is left alone, exactly as above: the block does not
        // define it, so it outlives the block and the view is a borrow the consumer keeps.
        if context != "return from block"
            && crate::parser::vectors::is_collection(&tp)
            && let Some(tail) = l.last()
            && let Some((root, path)) = self.field_place(tail)
            // A bare `Var` tail is the whole local, not a projection out of it: that is the
            // ownership question `@FR-O-Move` answers, and copying it here would leave the
            // local's own store to nobody.
            && !path.is_empty()
            && !self.vars.is_argument(root)
            && Self::block_defines_var(&l[..l.len() - 1], root)
        {
            let last = l.len() - 1;
            let w = self.materialize_collection_value(&mut l[last], &tp);
            if w != u16::MAX {
                return self.vars.tp(w).clone();
            }
        }
        // The TUPLE half: `{ w = (L { … }, 5); w }` hands on a copy of a local the block ends
        // (`@FR-B-Copy`), or the list, the record or the tuple that takes it releases the
        // member beside the work-ref it was built in.  A member that must not be copied stays.
        if context != "return from block"
            && !self.first_pass
            && !crate::keys::tuple_choice_shared()
            && matches!(t.base(), Type::Tuple(_))
            // A sibling's record is filled from the local below, which copies the members itself.
            && Self::record_tuple_def(&self.data, result).is_none()
            && let Some(Value::Var(w)) = l.last().map(Value::unspan)
            && !self.vars.is_argument(*w)
            && Self::block_defines_var(&l[..l.len() - 1], *w)
            && !self.data.type_owns_droppable_anywhere(t)
        {
            let last = l.len() - 1;
            if let Some(owned) = self.tuple_member_bound_copy(&mut l[last], t) {
                // Bound as a statement, so that the local's release comes after the read.
                let copied = self.create_unique("tupcopied", &owned);
                self.vars.defined(copied);
                let value = std::mem::replace(&mut l[last], Value::Null);
                l[last] = crate::data::v_block(
                    vec![crate::data::v_set(copied, value), Value::Var(copied)],
                    owned.clone(),
                    "tuple_member_copy",
                );
                return owned;
            }
        }
        // #416 — set when the vector match/if tail below was materialised into the
        // return buffer; gates the type-keyed vector arm (which is reached only in
        // the IMPLICIT-tail `t = Vector` case) so it doesn't re-process / re-promote
        // an arm buffer the materialise already delivered.
        let mut vec_arm_handled = false;
        // The tuple a stored tuple's tail was read into (`unbox_stored_tuple_tail`), once it is
        // rewritten into the declared record: the type the delivery below reads.
        let mut converted_tuple: Option<Type> = None;
        if *result != Type::Void && !matches!(*result, Type::Unknown(_)) {
            // An empty block (e.g. an empty comprehension body `[for i in r {}]`) has no
            // tail to convert/deliver; without this guard `l.len() - 1` underflows to
            // usize::MAX and the index below panics.  Leave the empty block to downstream
            // type-checking (which reports the real "expected <T>, produced nothing").
            if l.is_empty() {
                return tp;
            }
            let last = l.len() - 1;
            // CO1.3c: generator bodies return void (values come from yield), so the
            // void-vs-iterator mismatch is not an error.
            //
            // But "its tail is not the return value" is not the same as "do not look at its
            // tail", and this used to be written as the second.  A generator body whose tail
            // IS a value — `fn make() -> iterator<integer> { counting(1) }` — then sailed
            // through: the value was dropped, `--interpret` answered an EMPTY sequence with
            // no diagnostic, and `--native` panicked inside `alloc_coroutine`.  That is the
            // tail-expression spelling of the `return <expr>` this file refuses in
            // `parse_return`; refusing one and not the other would leave @FR-G-Return asked at
            // one of its two construction sites.
            //
            // Only a generator's BODY is that: an `if` or `match` arm used as a value whose
            // tail IS a handle (`h = if c { steps(1) } else { steps(2) }`) is expected to be
            // an `iterator` too, and it delivers the handle like any other value — refused as
            // a generator body, a program with no generator in it failed to compile.  A
            // generator body ending in such an `if` is still refused, at the body's own tail.
            let delivers_handle =
                context != "return from block" && matches!(t.base(), Type::Iterator(..));
            let is_generator = matches!(result, Type::Iterator(..)) && !delivers_handle;
            if is_generator && !self.first_pass && !matches!(*t, Type::Void | Type::Never) {
                let msg = "a generator's body produces values only through `yield`, so this \
                           tail value is discarded — `for v in <generator>() { yield v; }` \
                           forwards another generator's values, and a bare statement ends \
                           the body";
                // The tail is what the message is about, and a call already carries its own
                // span (wrapped at the `(` on pass 2).  Prefer it: the block-tail check can
                // only run once the block is closed, so the default lands on the `}`.
                if let Some(tail) = l[last].span_pos().copied() {
                    self.lexer.pos_diagnostic(Level::Error, &tail, msg);
                } else {
                    diagnostic!(self.lexer, Level::Error, "{msg}");
                }
            }
            let ignore = is_generator
                || (matches!(*t, Type::Void | Type::Never)
                    && (matches!(l[last], Value::Return(_)) || definitely_returns(&l[last])));
            // Plan-14 phase 07 (P234 runtime): when the function's expected
            // return type is `Reference(__tuple<…>)` (rewritten in
            // `parse_function` for any tuple whose elements have lifetime
            // concerns) AND the body's tail expression is a literal
            // `Value::Tuple(elements)`, transform the tail into synthetic-
            // struct construction so the existing struct-return machinery
            // applies.  Without this rewrite, `convert` would fail
            // (Tuple is not assignable to Reference(__tuple<…>)) and the
            // user would see a confusing "expected __tuple<…>, got tuple([…])"
            // diagnostic.
            // A7.1: gate broadened to also fire for `If` / `Block` /
            // `Insert` tails — the recursive helper descends through
            // these wrappers and rewrites every leaf `Value::Tuple` that
            // lives at a tail position with a synthetic-struct
            // construction sharing one work-ref.  Without this, function
            // bodies whose final expression is `if cond { (a, b) } else
            // { (c, d) }` left two tuple leaves and convert would then
            // fail with Tuple → Reference(__tuple<…>).
            //
            // loft#1350 — the same boxing for an `else` ARM.  The else arm is parsed against
            // the then arm's type, and a then arm that CALLS a function returning a lifetime
            // tuple yields the synthetic struct; a literal or a tuple local on the other arm
            // is a stack tuple, and `convert` has no route from one spelling to the other —
            // "expected __tuple<vector<integer>,text>, got (vector<integer>, text) on else",
            // for a program that reads as one type to its author.  Box the arm into its own
            // work-ref, exactly as a function tail is, and let `parse_if` join two records.
            // Only a tuple whose element types spell the SAME synthetic name is boxed; a
            // different shape keeps the refusal, which is then about the elements.
            // The work-ref an `else` arm was boxed into (loft#1350) — the arm's own
            // ownership fact, read where the arm's type is settled below.
            let mut boxed_arm_w: Option<u16> = None;
            // A block handed a SIBLING EXPRESSION's type as its expected type: the `else`
            // arm (`parse_if` passes the then arm's), and the then arm of an `else if`
            // CHAIN (`parse_if_expecting` passes the enclosing then arm's; a top-level `if`
            // expects `Unknown`).  Every other caller's expected type is a DECLARED one.
            // The three carve-outs below are about the sibling, not about the keyword, so
            // they read this and not `context == "else"` (@FR-I-Narrow: an `else if` arm is
            // checked against the slot as a plain `else` is).
            // A `match` ARM is an else arm too: the destination checks the
            // whole construct, so each arm converts to the type its siblings answer in, with
            // the same carve-outs — the sibling-variant join, the statement-position discard,
            // the honest nullability.  Gated on a KNOWN expected type exactly as `if` is: the
            // first concrete arm has nothing to agree with and names the type instead.
            let read_tail;
            let t = if context == "return from block" && self.return_leaves_its_slot(result) {
                let mut tt = t.clone();
                if self.read_through_tag(&mut l[last], &mut tt) {
                    read_tail = tt;
                    &read_tail
                } else {
                    t
                }
            } else if (context == "else"
                || ((context == "if" || context == "match_arm") && !result.is_unknown()))
                && self.slot_beside_dense(t, result)
            {
                // `@FR-L-Null-Which` — the sibling arm is a dense `S`: this arm's slot is read
                // through its tag before it is held to that type.  Converted as it stood, the
                // payload was taken past a tag nothing tested, and an absent slot answered a
                // record of defaults.
                let mut tt = t.clone();
                self.read_arm_through_tag(&mut l[last], &mut tt);
                read_tail = tt;
                &read_tail
            } else {
                t
            };
            let unboxed_tail;
            let t = if context == "return from block"
                && self.context != u32::MAX
                && self.data.def(self.context).returned_ref
                && let Some(tt) = self.prepare_place_return_expr(&mut l[last], t, result)
            {
                unboxed_tail = tt;
                &unboxed_tail
            } else if context == "return from block"
                && let Some(tt) = self.unbox_stored_tuple_tail(t, result, &mut l[last])
            {
                converted_tuple = Some(tt.clone());
                unboxed_tail = tt;
                &unboxed_tail
            } else {
                t
            };
            let arm_of_sibling = context == "else"
                || ((context == "if" || context == "match_arm") && !result.is_unknown());
            let place_ret_tail = context == "return from block"
                && self.context != u32::MAX
                && self.data.def(self.context).returned_ref;
            let tuple_rewritten = !self.first_pass
                && !place_ret_tail
                && (context == "return from block" || arm_of_sibling)
                // `@FR-N-Shape` through `base()`: "is this tail a tuple?" is a SHAPE question and
                // answers alike for `(τ…)` and the in-flight `(τ…)?` an absent read carries
                // (`@FR-T-Absent`).  Asked bare, a `return v[i]` by a VARIABLE index skipped the
                // boxing below and then failed `convert` — *"expected `__tuple<integer,text>`,
                // got `(integer, text)?` on return"* — for a value the same function returns
                // happily from a constant index (`D-tup-10`).
                && matches!(t.base(), Type::Tuple(_))
                && tail_has_tuple_leaf(l[last].unspan(), &self.vars)
                && matches!(result, Type::Reference(d, _) if self.data.def(*d).name().starts_with("__tuple<"))
                && {
                    let synthetic_d_nr = if let Type::Reference(d, _) = result {
                        *d
                    } else {
                        unreachable!()
                    };
                    if arm_of_sibling {
                        boxed_arm_w = self.box_sibling_tuple(t, result, &mut l[last]);
                        boxed_arm_w.is_some()
                    } else {
                        if !self.returned_tuple_misfit(t, result, context, tail_pos) {
                            self.lexer.to((tail_pos.line, tail_pos.pos));
                            self.store_returned_members(&mut l[last], t, result);
                            self.lexer.end_seek();
                            self.rewrite_tail_tuple_to_synthetic_struct(
                                synthetic_d_nr,
                                &mut l[last],
                            );
                        }
                        true
                    }
                };
            // P236: when the body's tail is a `Value::If(...)` (or
            // `match`, which lowers to nested `If`) and the function
            // returns a heap-owned reference, unify the branches'
            // work-refs so all paths share one return slot (see
            // `unify_if_branches_work_refs`), and wrap the tail in
            // `Value::Return(...)` so it returns the chosen branch's value.
            // `base`, because the question is whether the RETURN is heap-shaped, and a
            // nullable one is: `S?` holds the same record as `S` (@FR-L-Null, layout(τ) =
            // layout(τ?)).  Asked bare, every `τ?` tail kept a work-ref per arm plus a
            // separate result slot where its non-null twin shares one.
            let if_unified = !self.first_pass
                && context == "return from block"
                && !self.data.def(self.context).returned_ref
                && crate::data::is_dbref(result.base())
                && !self.answers_beside(t, result)
                && matches!(l[last].unspan(), Value::If(_, _, _))
                && self.unify_if_branches_work_refs(&mut l[last]).is_some();
            if if_unified {
                let inner = std::mem::replace(&mut l[last], Value::Null);
                l[last] = Value::Return(Box::new(inner));
            }
            let vec_match_candidate = !tuple_rewritten
                && !if_unified
                && !self.first_pass
                && context == "return from block"
                && !self.data.def(self.context).returned_ref
                && matches!(result.ret_promo_base(), Type::Vector(_, _))
                && matches!(
                    t.ret_promo_base(),
                    Type::Never | Type::Void | Type::Vector(_, _)
                )
                && Self::tail_terminal_is_branch(&l[last])
                // A DIRECT `null` arm was excluded outright (64bd0984, 2026-06-21) because
                // materialising set `returned = Vector[__retbuf]` on a path that yields
                // null; @PLN25 then let a DECLARED-nullable return through
                // (`ret_promo_peels`, which keeps the `?` around the buffer-dep'd base).
                // The remaining exclusion also suppressed the DELIVERY (@FR-F-Ret: every
                // arm is a delivery site): at most ONE arm can BE the buffer (the promotion renames it),
                // so with TWO OR MORE non-null arms the rest are stores nobody delivers —
                // the callee's `OpFreeRefIfDistinct` sees the returned store and keeps it,
                // the caller's binding is typed as a borrow of ITS buffer and frees that
                // instead, and one store orphans per call. Measured over `-1 => null`
                // tails: one non-null arm is clean (the rename covers it), and two, three
                // or a local-plus-literal pair each leaked one per call.
                && (result.ret_promo_peels()
                    || !self.tail_if_has_null_arm(&l[last])
                    || self.tail_nonnull_arm_count(&l[last]) >= 2);
            if crate::env_once!(std::env::var_os("LOFT_DBG_VMC").is_some())
                && matches!(result, Type::Vector(_, _))
            {
                eprintln!(
                    "[vmc] fn={} !tup={} !ifu={} !p1={} ctx={context:?} resV={} tOk={} \
                     branch={} !null={} peels={} nonnull={} => {vec_match_candidate}",
                    self.vars.name,
                    !tuple_rewritten,
                    !if_unified,
                    !self.first_pass,
                    matches!(result, Type::Vector(_, _)),
                    matches!(t, Type::Never | Type::Void | Type::Vector(_, _)),
                    Self::tail_terminal_is_branch(&l[last]),
                    !self.tail_if_has_null_arm(&l[last]),
                    result.ret_promo_peels(),
                    self.tail_nonnull_arm_count(&l[last]),
                );
            }
            if vec_match_candidate && let Type::Vector(elm, _) = result.ret_promo_base() {
                // #416 — a match/if branch tail materialises each arm into __retbuf.
                // Routed through the ONE vector dispatch (Delivery::Materialize); it
                // gates convert via vec_arm_handled on whether a rewritable arm was
                // found (no buffer / no terminal → false, convert runs as before).
                let elm_ty = (**elm).clone();
                vec_arm_handled = self.dispatch_vector_delivery(Delivery::Materialize, &elm_ty, l);
            }
            // (#448, the early-`return <call>` + tail-`return [literal]` shape, was a
            // SECOND upper materialise block here. It is now a CELL of the tail-return
            // handling below — `Delivery::Materialize` when the buffer is already
            // TAKEN by a sibling return — so it shares one fresh-owned-vector classifier
            // (`fresh_owned_vector_deps`) and one dispatch with the buffer-free #437/c5
            // rename. See the `tail_ret_owned` block.)
            // @PLN25 (N-Store): the IMPLICIT function-tail is a STORE into the
            // caller's non-null return slot, exactly like an explicit `return`.
            // Only at the genuine function tail (`context == "return from block"`),
            // not an `if`/`match` arm (whose `result` may legitimately be nullable).
            // A scalar `τ?` tail hits none of the vector/tuple special cases above,
            // and `convert` below peels `Optional`, so no double-diagnose.
            // A tail conversion is checked once the block is CLOSED, so `report_pos`
            // would attribute anything it raises to the `}`.  `tail_pos` is the tail
            // statement's own first token (captured per statement by the block loop), and
            // a bare-var tail carries no span of its own — measured: `fn f(n: integer) ->
            // i32 { n }` reported the narrowing on the closing brace while the same
            // narrowing in an assignment, an argument and a struct-literal field all
            // named their own line.  Seek for the duration and restore.
            // @FR-C-Var — an `else` arm that is a SIBLING variant of the then arm's is not
            // a conversion question at all.  `Reference(S) ⤳ Enum(E)` is licensed for each
            // of them and nothing is licensed BETWEEN them, so asking `convert` produced
            // *"expected A, got B on else"* for a join `match` accepts.  The
            // arm keeps its own type and `parse_if` joins the two to their enum.
            let sibling_variant = arm_of_sibling && self.arm_joins_to_enum(t, result);
            // @FR-I-Widen — an arm WIDER than its sibling (`if c { 1 } else { 2.5 }`) is not a
            // conversion question either: `float ⤳ integer` is licensed by nothing, and the join
            // is the float (`numeric_join`).  The arm keeps its own type, and the site that owns
            // the join converts the narrower siblings to it — `parse_if` its then arm, a `match`
            // the arms it already assembled (`join_open_arm`).
            let numeric_widen = arm_of_sibling
                && (Self::numeric_join(result, t).is_some()
                    // `@FR-L-Null-Which` — a record beside a `match`'s slot arms keeps its type
                    // the same way: the join moves to the pointer (`join_null_tuple_arm`).
                    || self.slot_match_pointer(result, t).is_some()
                    // `@FR-T-Record` — a tuple with a `null` beside a call's record moves the join
                    // to the record that has room for it (`join_wider_record`).
                    || self.widens_record(result, t));
            // @FR-F-Block — the arms of a construct in STATEMENT position yield nothing
            // anybody reads, so their types need not agree.  Only one ORDER used to compile:
            // a void THEN arm makes the expected type `void`, which accepts any else arm,
            // while a void ELSE arm arrived as a conversion `void ⤳ integer` that nothing
            // licenses — `{ println } else { 5 };` was accepted and its mirror refused
            // (loft#1382), on both backends, where `match` accepted both.
            //
            // Gated on POSITION, not on the arms' types alone: `Type::Void` on an arm is not
            // one fact — it is also what a block reports when its value travels through a
            // BUFFER — so keying on it dropped the retbuf delivery of twenty other tests.
            //
            // And only where one arm yields NOTHING.  The corpus pins
            // `if c { 2 } else { "a" };` as a refusal: two VALUES of different types is a
            // mistake worth reporting wherever it sits, and widening that is not what
            // loft#1382 asks.  A void arm beside a value arm is not a type mistake at all —
            // there is no value for the two to disagree about.
            let stmt_arm = arm_of_sibling
                && self.arms_of_statement_construct
                && (matches!(t, Type::Void) || matches!(result, Type::Void));
            // A generator's tail delivers nothing, and one that is a slice was reported above.
            let discarded_slice = is_generator && Self::slice_shaped(&l[last]);
            let needs_convert = !tuple_rewritten
                && !discarded_slice
                && !if_unified
                && !vec_match_candidate
                && !vec_arm_handled
                && !sibling_variant
                && !numeric_widen;
            // @FR-N-Store — the tail is a STORE into the return slot.  The store face asks
            // where the tail converts; a tail that does not convert (a rewritten tuple, a
            // unified `if`, a vector match, a sibling variant) is asked here.  Anchored to
            // the tail's OWN span, because this runs at block FINALIZATION with `self.lexer`
            // on the `}` — reporting the NEXT function otherwise (nstore-position-fix.md);
            // a tail with no span of its own (a local read, an `if` the parser built) is
            // anchored on its first token, which is the value the cure rewrites.
            let is_return = context == "return from block";
            let ret_at = if is_return {
                l[last].span_pos().copied().or(Some(*tail_pos))
            } else {
                None
            };
            if is_return && !needs_convert && !self.returns_a_place_that_may_be_missing(&l[last]) {
                self.n_store_violation(t, result, "the return value", ret_at.as_ref());
            }
            let converted = if needs_convert {
                self.lexer.to((tail_pos.line, tail_pos.pos));
                let done = if is_return {
                    // A `-> &τ` place that may be missing converts without the report (binding.md).
                    let missing = self.returns_a_place_that_may_be_missing(&l[last]);
                    self.admit_unwrap += u32::from(missing);
                    let done = self.convert_store(
                        &mut l[last],
                        t,
                        result,
                        "the return value",
                        ret_at.as_ref(),
                    );
                    self.admit_unwrap -= u32::from(missing);
                    done
                } else {
                    // An arm meeting its sibling's type is the JOIN (`(N-Join)`: the `if` is
                    // `τ?` when an arm is), not a store — wherever the joined value lands is
                    // asked there.
                    self.convert_joined(&mut l[last], t, result, "this arm", ret_at.as_ref())
                };
                // `end_seek`, not a second `to`: the diagnostics raised just below are
                // block-tail checks too, and a seek left standing switches `report_pos`
                // off for them.
                self.lexer.end_seek();
                done
            } else {
                true
            };
            if needs_convert && !converted && !ignore {
                // for function bodies with `not null` return, downgrade to a warning.
                if context == "return from block"
                    && self.context != u32::MAX
                    && self.data.definitions[self.context as usize].returned_not_null
                {
                    if !self.first_pass {
                        let fn_name = self.data.definitions[self.context as usize].original_name();
                        diagnostic!(
                            self.lexer,
                            Level::Warning,
                            code = "missing-return-path",
                            "Not all code paths return a value — function '{fn_name}' may return null",
                        );
                        self.lexer.fix_last(crate::diagnostics::Fix {
                            kind: crate::diagnostics::FixKind::Conditional,
                            title: "return a value on every path".to_string(),
                            condition: Some("if returning null there is intended, declare the return type `T?` instead".to_string()),
                            edit: None,
                            concept: "functions",
                            concept_ref: "@F16",
                        });
                    }
                } else if stmt_arm {
                    // Deferred: the construct BEGAN its statement, but a function TAIL does
                    // that too and there the arms must still agree.  `parse_block`'s loop
                    // drops this when a `;` follows and reports it otherwise.  Recording the
                    // TYPES rather than a rendered string keeps `validate_convert`'s
                    // same-name-two-defs case (loft#1094) intact.
                    self.pending_arm_mismatch = Some(crate::parser::ArmMismatch {
                        test: t.clone(),
                        should: result.clone(),
                        context: context.to_string(),
                        at: *tail_pos,
                    });
                } else {
                    self.validate_convert(context, t, result, tail_pos);
                }
            }
            // loft#978 — an `else` arm (and a chain's then arm, `arm_of_sibling`) is a block
            // handed a SIBLING EXPRESSION as its expected type, and an expected type
            // cannot say what the value in hand borrows: it was written before that value
            // existed.  Taking it whole republished the then-arm's dep list as the else
            // arm's, so a fresh-record then-arm erased the container view the else arm
            // actually delivered, the local read as owned, and scope exit freed the
            // container's record.  Every OTHER caller's expected type is a DECLARED one
            // (`return from block`, a `for` body), whose deps are attribute indices in a
            // different space entirely — grafting frame vars onto those would read across
            // the two spaces, so the shape alone is taken there.
            tp = if arm_of_sibling {
                // The SHAPE comes from the expected type, but the arm's own
                // NULLABILITY does not: @FR-N-Join says a join is optional iff some arm is,
                // and this is the arm whose answer was being dropped.  `x: integer = if c
                // { 1 } else { maybe(k) }` took the then-arm's `integer` whole, so the join
                // typed non-null, the destination's `(N-Store)` teeth had nothing to bite,
                // and a declared `integer` held null with no diagnostic on either backend.
                //
                // The `null` LITERAL in the same position was always caught — by the DN1
                // walkers in `parse_if`, which match the `OpConv*FromNull` spelling.  One
                // notion with two spellings and only one of them asked about; this is the
                // other spelling, asked about here where the arm's own type is still in hand.
                // A sibling variant keeps its OWN shape: the expected type names the
                // then arm's variant, and taking it whole would report this arm as that
                // one — which is also what lets `parse_if` see that the two differ.
                let honest = if stmt_arm {
                    // loft#1382 — in STATEMENT position the arm keeps its OWN type.  Taking
                    // the then arm's would tell the native emitter both arms are non-void,
                    // and its @FR-F-Block discard gate keys on exactly one arm
                    // being void — so the mirror would parse here and then hand rustc a raw type
                    // mismatch.  The `if`'s own join is decided in `parse_if` from the THEN
                    // arm and is unaffected.
                    t.clone()
                } else if sibling_variant || numeric_widen {
                    t.clone()
                } else if let Some(w) = boxed_arm_w {
                    // The arm was boxed into `w` (loft#1350): its value is that work-ref,
                    // and naming it is the same mint marker a struct-literal arm carries.
                    result.with_deps(&Deps::frame1(w))
                } else {
                    // A tuple read out of a record names the record's owner.
                    match (result.base(), l[last].unspan()) {
                        (Type::Tuple(elems), Value::Block(b)) if b.name == "tuple_unbox" => {
                            Type::Tuple(Self::unboxed_member_types(&l[last], elems))
                        }
                        _ => result.with_member_deps_of(t),
                    }
                };
                // loft#1540 — and its own `const` parameters: the sibling's were set aside for
                // the conversion (see the top of this function), and the join is what BOTH arms
                // declare, so an arm reporting the sibling's would decide the join for it.
                let honest = match t.function_consts() {
                    Some(own) if honest.function_consts().is_some() => {
                        honest.with_function_consts(own)
                    }
                    _ => honest,
                };
                if crate::keys::pln25_dn1_enabled()
                    && matches!(t, Type::Optional(_))
                    && !matches!(honest, Type::Optional(_))
                {
                    Type::optional(honest)
                } else {
                    honest
                }
            } else if context != "return from block" && matches!(t.base(), Type::Tuple(_)) {
                // A tuple's members say each what they borrow, which the declared type cannot:
                // without it the bind of `{ x = 1; (L { n: x }, 5) }` owned the record beside the
                // work-ref it was built in, and both released it.
                result.with_member_deps_of(t)
            } else {
                result.clone()
            };
        }
        // I9-var: skip ref_return/text_return for generic templates.
        // The return type T = Reference(tv_nr) triggers ref_return which promotes local
        // variables to hidden parameters.  After specialization to a value type (Integer,
        // Float), those hidden params are wrong.  Specialized copies inherit the template's
        // body and variable table; struct-returning specializations work correctly because
        // they return arguments (not locals), so ref_return would be a no-op anyway.
        //
        // a7: this block PROMOTES a body-tail local to the function's hidden return
        // buffer (`ref_return` renames `__retbuf` to the local; `text_return` likewise).
        // That is only sound at the GENUINE function tail — `parse_code` parses it with
        // context "return from block". An `if`/`match` ARM (context "if"/"else"/
        // "match_arm") is NOT the function tail: promoting an arm's own `__vdb_N` makes
        // that arm both build into AND free the shared return buffer, so its value is lost
        // (interp reads the sibling arm, native reads empty — the two backends diverge).
        // The fn-body tail then delivers every arm into `__retbuf` (the `match` path,
        // `materialize_vector_arms_into`), so gating the promotion to the real return
        // context lets the `if` arms behave exactly like `match` arms already do.
        // @PLN85 generic-tuple-return-fix.md — this promotion is skipped for generic
        // templates because a `-> T` return promotes the wrong locals once T is a
        // value type.  NARROW exception: a generic template returning the synthetic
        // `__tuple<…>` struct (a concrete lifetime-tuple already rewritten at
        // definitions.rs) IS safe to promote here so the monomorph inherits the
        // synthetic-struct body.  Kept to `__tuple` only — enabling the general
        // text_return/ref_return path for ALL concrete generic returns panics on a
        // template whose var table isn't promotion-ready (`plan17_b`, `-> text`).
        // `@FR-F-Ret` — a tail converted member by member (`p = plain(s); p` under a wider declared
        // tuple) is built in the declared record already, as a tuple literal's is.  Read as the
        // stored tuple it was, it was copied once more as THAT type, whose members lie elsewhere.
        let t = converted_tuple.as_ref().unwrap_or(t);
        // `@FR-O-Buffer` — a template takes none of the promotions below, so a call it handed up
        // filled a buffer of the template's own, which the exit released under the answer.  Every
        // exit delivers into the caller's buffer instead.  `LOFT_NO_TEMPLATE_DELIVERY=1` hands the
        // call up as it stands again.
        if context == "return from block"
            && !self.first_pass
            && self.context != u32::MAX
            && self.data.def_type(self.context) == DefType::Generic
            && !self.data.def(self.context).returned_ref
            && let Type::Vector(elm, _) = result.ret_promo_base()
            && (vec_arm_handled || self.hands_on_a_filled_buffer(l))
            && let Some((buf_attr, buf_var)) = self.return_buffer()
            && !crate::env_once!(std::env::var_os("LOFT_NO_TEMPLATE_DELIVERY").is_some())
        {
            let elm_ty = (**elm).clone();
            self.deliver_mid_vector_returns(&elm_ty, l, buf_var);
            if !vec_arm_handled {
                self.dispatch_vector_delivery(Delivery::Materialize, &elm_ty, l);
                self.set_delivered_vector_return(elm_ty, buf_attr);
            }
        }
        let generic_promote_ok = self.data.def_type(self.context) != DefType::Generic
            || matches!(self.data.def(self.context).returned(),
                Type::Reference(d, _) if self.data.def(*d).name().starts_with("__tuple<"));
        if context == "return from block"
            && self.context != u32::MAX
            && self.data.def(self.context).returned_ref
            && self.data.def_type(self.context) != DefType::Generic
        {
            self.finalize_place_return_body(l, t, tail_pos);
        } else if generic_promote_ok && context == "return from block" {
            // loft#918 — pass 1 cannot type a local bound to a call whose callee is
            // declared LOWER in the file: the call has nothing to resolve against there,
            // so the local reads `Unknown` and the text work-buffer promotion below never
            // fires.  Pass 2 types it `text` and promotes, which grows the signature after
            // callers were lowered — the H5 cross-pass divergence, and with the caller
            // declared above the callee a genuine arity mismatch.
            //
            // Record the tail here; `promote_late_text_buffers` settles it between the
            // passes, where every declaration exists.  Same treatment #675 gave the heap
            // return buffer in `reserve_late_return_buffers`.
            if self.first_pass
                && matches!(self.data.def(self.context).returned().base(), Type::Text(_))
                && let Some(v) = Self::tail_bare_var(l)
                && self.vars.tp(v).is_unknown()
                && !self.vars.is_argument(v)
            {
                self.late_text_tails.push((self.context, v));
            }
            // @PLN25 single-payload: the tail was just coerced `__nullable<S>` → dense `S`
            // via a payload sub-ref (`OpGetField`), so `t` is still the Enum tail type and
            // the type-keyed branches below (which match `t`) all miss it — the default
            // epilogue then demotes the unwrap to a discarded statement + `return null`
            // (native returns the null sentinel).  Key off the dense return type `result`
            // instead: materialise the unwrap tail into an owned work-ref (copy the viewed
            // `S`) and promote that — the #306 view-return shape.  Gate-off-inert.
            // #437 + c5/#448 residual — a TAIL explicit `return <fresh-owned vector>`
            // is semantically identical to the implicit tail `<expr>`, but
            // `parse_return` left it as a Never-typed `Value::Return(<expr>)`, so the
            // implicit-tail vector arm below (gated on `t == Vector`) never delivered
            // it: the signature stayed a BARE vector. A direct caller copes (it owns
            // the result), but an NRVO caller that CHAINS this return into its buffer
            // (`return wrap()` → `__retbuf = wrap(__retbuf)`) orphans the fresh store
            // wrap never wrote into __retbuf (#448 c5). `<expr>` is either a named
            // non-arg local (#437) OR a fresh literal / comprehension whose block owns
            // a `__vdb` store (the c5 residual). Strip the `return` → implicit tail and
            // route through the SAME ref_return + NRVO (renames its store onto
            // __retbuf, no copy); ref_return then delivers any sibling mid-body returns
            // via deliver_mid_vector_returns. A mid-body `if { return e }` is in
            // "if"/"match_arm" context, never "return from block", so it is untouched.
            // `!vec_arm_handled` — when the upper match/if (#416) or #448 path
            // already materialised this tail into __retbuf, its delivered block's
            // RESULT TYPE still reads the original `["__vdb"]` (the inner build),
            // so without this gate `fresh_owned_vector_deps` is fooled and delivers
            // it a SECOND time (appending __retbuf into itself → doubled length).
            // loft#938 — `ret_promo_base` so a NULLABLE collection return reaches this
            // arm too: `fn a1(i) -> vector<T>? { if … { return null } return [ … ]; }`
            // otherwise kept building into its own `__vdb` store and handed back a view,
            // leaking one store per call beside the buffer the caller had allocated.
            // Identity while `LOFT_NULLABLE_RETBUF` is off.
            let tail_ret_owned: Option<Vec<u16>> = if !self.first_pass
                && !vec_arm_handled
                && matches!(result.ret_promo_base(), Type::Vector(_, _))
                && let Some(Value::Return(inner)) = l.last().map(Value::unspan)
            {
                // loft#1101 — a viewing local is not fresh-owned, but it still has to be
                // DELIVERED; `tail_ret_view_local` supplies the candidate that copies.  Asked
                // FIRST: a local defined as a field of an inline call's result has deps naming
                // the call's ARGUMENTS (`own = def(e, h).bounds` is `["e"]`), which the owner
                // test reads as a borrow of `e` to record — but it views the lifted copy the
                // frame frees, so it is copied (loft#2443).  A view of an argument itself
                // (`e = v[i]; return e`) is no such local and keeps its borrow (O-Move).
                //
                // `@FR-F-Ret` — a local rebound inside a loop or a branch from a call handed a
                // buffer of its own (`var_call_rebound_nested`) answers ITSELF, as its bare tail
                // does, so it is copied in: its deps name that call's buffer, which the scope
                // pass rotates with a partner where the bind reads the local, and a rotated
                // buffer renamed onto the result is the caller's store rotated away (loft#2990).
                let nested = match inner.unspan() {
                    Value::Var(o) if self.var_call_rebound_nested(l, *o) => Some(vec![*o]),
                    _ => None,
                };
                self.tail_ret_view_local(l, inner)
                    .or(nested)
                    .or_else(|| self.fresh_owned_vector_deps(inner))
            } else {
                None
            };
            if let Some(ls) = tail_ret_owned {
                let last = l.len() - 1;
                // #448 (now a CELL, not a separate upper block) — when the buffer is
                // already TAKEN by a sibling return that delivers __retbuf (an early
                // `return <call>` NRVO-adopted it), RENAMING this fresh-owned tail onto
                // __retbuf would double-own the buffer, so COPY it in via the ONE vector
                // dispatch (Delivery::Materialize: clear + append + free the local; the
                // `returned` re-set to {__retbuf} is idempotent — returned_uses_buffer
                // checked it is already there). The buffer-FREE case RENAMES (#437/c5).
                // One fresh-owned-vector classifier (`fresh_owned_vector_deps`), the deps
                // fact deciding rename-vs-copy.
                let mut delivered = false;
                if !Self::tail_terminal_is_branch(&l[last])
                    && let Type::Vector(elm, _) = result.ret_promo_base()
                    && let Some((buf_attr, buf_var)) = self.return_buffer()
                    && self.returned_uses_buffer(buf_attr)
                    && Self::body_has_buffer_return(&l[..last], buf_var)
                {
                    let elm_ty = (**elm).clone();
                    delivered = self.dispatch_vector_delivery(Delivery::Materialize, &elm_ty, l);
                }
                if !delivered {
                    // buffer FREE (or the copy did not fire) → strip the `return` →
                    // implicit tail (peel any Span, then the Return, keeping the owned
                    // expr — a bare Var #437 or the literal block) and RENAME its store
                    // onto __retbuf via ref_return + NRVO.
                    let mut taken = std::mem::replace(&mut l[last], Value::Null);
                    loop {
                        taken = match taken {
                            Value::Span(b) => b.1,
                            Value::Return(inner) => {
                                l[last] = *inner;
                                break;
                            }
                            other => {
                                l[last] = other;
                                break;
                            }
                        };
                    }
                    self.ref_return(&ls, l, RetSite::BlockTail);
                    self.nrvo_collapse_tail_set(l, &ls);
                }
            } else if let Type::Reference(td, _) = result
                && !l.is_empty()
                && self.tail_is_nullable_unwrap(&l[l.len() - 1])
            {
                // @PLN85 D-own-1 — the nullable-unwrap arm keeps its own entry
                // (it keys on the DECLARED result + the unwrap tail shape, which
                // the `t == Reference` arm below cannot see), but its MECHANISM
                // is the selector's `MaterializeView` cell — one dispatch emits,
                // like the #416/#448 fold on the vector side.
                self.dispatch_reference_delivery(RefDelivery::MaterializeView, *td, l);
            } else if !self.first_pass
                && !vec_arm_handled
                && matches!(result, Type::Optional(_))
                && let Type::Vector(elm, _) = result.ret_promo_base()
                && (matches!(t.base(), Type::Null)
                    || l.last().is_some_and(|x| self.is_null_exit(x)))
                && let Some((buf_attr, buf_var)) = self.return_buffer()
                && !crate::env_once!(std::env::var_os("LOFT_NO_NULL_TAIL_DELIVERY").is_some())
            {
                // `@FR-N-Road` — a `-> vector<T>?` whose tail is `null` delivers its mid-body
                // returns into the buffer as every other vector return does
                // (`if c { return [k]; } null`).  None of the branches above reads a `null`
                // tail, so the early `return [lit]` handed back a store of its own and the
                // signature published no buffer: a caller declared ABOVE it (which sees the
                // pass-1 signature, into the buffer) and one declared below (fresh) lowered
                // the same call two ways, and a caller forwarding its buffer into it answered
                // that store, which nobody freed (@PLN236 P2-D5).
                // `LOFT_NO_NULL_TAIL_DELIVERY=1` returns the frame's own store again.
                // The whole body, its tail included: a tail typed `null` may be a branch whose
                // arms hold the early returns (`match … { C { args } => { if … { return [for …]; }
                // null }, _ => null }`), and an undelivered one would answer a store the caller,
                // reading the buffer in the signature, never frees.
                let elm_ty = (**elm).clone();
                self.deliver_mid_vector_returns(&elm_ty, l, buf_var);
                let delivered = Type::Vector(elm.clone(), Deps::attrs(vec![buf_attr]));
                self.data.definitions[self.context as usize].returned = Type::optional(delivered);
            } else if !self.first_pass
                && !vec_arm_handled
                && context == "return from block"
                && let Type::Vector(elm, _) = result.ret_promo_base()
                && l.last().is_some_and(|x| {
                    Self::is_built_apart(x)
                        && (matches!(t.base(), Type::Iterator(..))
                            || matches!(x.unspan(), Value::Return(_)))
                })
                && let Some((_, buf_var)) = self.return_buffer()
                && !super::return_delivery::slice_tail_delivery_off()
            {
                // `@FR-O-Buffer` — a tail that is one slice was a cursor until the conversion
                // above made it a vector of its own, and a trailing `return` of a file read is
                // typed as one that never ends, so neither type matches an arm here.  It is
                // delivered into the buffer as a slice in an arm is, and so is every early
                // `return`: handed back as it stood, a caller that forwarded its buffer, or
                // called through a function value, released the buffer and nobody the slice
                // (loft#2998).  `LOFT_NO_SLICE_TAIL_DELIVERY=1` hands the slice's store back.
                let elm_ty = (**elm).clone();
                let tail_at = l.len() - 1;
                self.deliver_mid_vector_returns(&elm_ty, &mut l[..tail_at], buf_var);
                self.dispatch_vector_delivery(Delivery::Materialize, &elm_ty, l);
            } else if !self.first_pass
                && !vec_arm_handled
                && context == "return from block"
                && self.in_lambda_body()
                && let Type::Vector(elm, _) = result.ret_promo_base()
                && l.last().is_some_and(|x| match x.unspan() {
                    Value::Return(x) => match x.unspan() {
                        // @FR-O-Proxy asks copy: a local's own list is copied into the buffer;
                        // nothing is freed here.
                        Value::Var(v) => {
                            !self.vars.is_argument(*v) && self.vars.tp(*v).depend().is_empty()
                        }
                        x => self.answers_apart(x),
                    },
                    _ => false,
                })
                && let Some((buf_attr, buf_var)) = self.return_buffer()
                && !crate::env_once!(std::env::var_os("LOFT_NO_MID_FORWARD_DELIVERY").is_some())
            {
                // `@FR-O-Buffer` — a lambda answers its buffer on every exit, and a body that
                // closes with `return h(n);` is typed as one that never ends, so no arm here
                // read that exit.  The call's list went out in a store of its own beside the
                // buffer, and nobody released it (loft#3554).
                let elm_ty = (**elm).clone();
                self.deliver_mid_vector_returns(&elm_ty, l, buf_var);
                self.set_delivered_vector_return(elm_ty, buf_attr);
            } else if let Type::Text(ls) = t.base() {
                // @PLN25 slice (c): `.base()` — a `-> text?` return dispatches to the same
                // work-buffer conversion as `-> text` (text_return re-applies the `?`).
                self.text_return(ls);
                // @PLN104 — restore `a == v` for a late-promoted retbuf (the third-pass
                // `do_tret_bind` mints it AFTER the inherited `__work_1`, so its variable
                // index exceeds its attribute index; the returned dep, resolved in BOTH
                // spaces, then orphans the owned text @FR-F-Ret hands the caller).  Shared with the targeted
                // promotion's Phase A (`av_renumber_retbuf`).  Gated on `force_tret`, so the
                // 2-pass flow is untouched.
                if self.force_tret.contains(&self.context) && ls.len() == 1 {
                    tp = self.av_renumber_retbuf(l, ls[0]);
                }
            } else if !vec_arm_handled && let Type::Vector(elm, ls) = t.ret_promo_base() {
                // @PLN85 / D-own-1 — classify ONCE from the deps fact + tail shape,
                // then emit. The three old inline branches (recover-hidden-refs /
                // arg-borrow-copy / multi-arm-rename) are now cells of one selector.
                //
                // loft#938 gate 6 of 6 — `ret_promo_base` peels `Optional(Vector)`, the
                // same peel the Text arm above and the Reference arm below already do
                // with `.base()`.  A nullable collection tail missed this arm entirely,
                // so it never reached `ref_return` and `classify_ret_promotion` was
                // never called for it — `LOFT_TRACE_RETPROMO` printed nothing at all.
                // Identity while `LOFT_NULLABLE_RETBUF` is off.
                let delivery = self.classify_vector_delivery(ls, l, context);
                let elm_ty = (**elm).clone();
                if matches!(delivery, Delivery::Materialize)
                    && let Some((_, buf_var)) = self.return_buffer()
                {
                    let tail_at = l.len() - 1;
                    self.deliver_mid_vector_returns(&elm_ty, &mut l[..tail_at], buf_var);
                }
                self.dispatch_vector_delivery(delivery, &elm_ty, l);
            } else if let Some(td) = t.base().heap_def_nr() {
                // @PLN85 D-own-1 — Reference return sub-thicket: classify ONCE from
                // the deps fact + tail shape, then dispatch to the ONE mechanism
                // (rename via ref_return, or materialise-copy a borrowed-local view).
                // Mirrors the vector `classify_vector_delivery` collapse.
                // `.base()` peel (@PLN85 poison-green): a `-> Item?` return is
                // `Optional(Reference)` and takes the SAME delivery — without
                // the peel it fell through EVERY arm, so an escaping borrowed
                // view (`xs = g.c; e = xs[i]; e`) was returned raw while its
                // block-local copy store was freed (the elision-borrower UAF;
                // silently stale without LOFT_POISON).
                //
                // The arm asks `heap_def_nr`, the one home for *"which record definition
                // does this type name"*, rather than spelling `Type::Reference` itself.
                // A record enum is the SECOND spelling of a struct-like heap store — the
                // whole promotion pass below it was built for both (`ref_return` rebuilds
                // `Type::Enum(td, true, dep)` beside `Type::Reference(td, dep)`) — and a
                // hand-written pattern here could only see the first, so a record-enum
                // return reached no arm at all and no delivery was ever classified for
                // it.  That is `is_keyed`'s story one former over: with no delivery there
                // is no return dep, and an empty dep list is what `returns_borrowed_view`
                // reads as OWNED, so a lambda handing back a captured enum had the caller
                // free the capture — @FR-L-CapHeap, whose *"a captured heap value is
                // SHARED"* this arm is what enforces for a record return.
                let delivery = self.classify_reference_delivery(&t.base().depend(), l, context);
                self.state_route_delivery(&delivery);
                self.dispatch_reference_delivery(delivery, td, l);
                if context == "return from block" {
                    self.literal_exits_into_buffer(l);
                }
            } else if crate::parser::vectors::is_keyed(t) {
                // Enforces @FR-O-Move's second clause for the keyed kinds — *if the return
                // borrows a parameter, the return type records it*.
                //
                // loft#1140 — the five KEYED kinds reached no arm above, so no delivery was
                // classified for them and `ref_return` never ran.  Nothing recorded that a
                // returned keyed collection BORROWS a parameter, and an empty return-dep
                // list is what `Def::returns_borrowed_view` reads as *owned*: the caller
                // then set `OpCopyRecord`'s source-free bit on a store it still held, so
                // `fn id(x: hash<T[k]>) -> hash<T[k]> { x }` freed the caller's collection
                // and every call after the first read it empty, on both backends.
                //
                // A keyed collection needs the BORROW FACT and nothing else — it already
                // carries its own delivery, returning its store directly rather than
                // through a `__retbuf` the way a vector does.  `ref_return` treats it as
                // `signature_only` for exactly that reason, so this records the dep and
                // makes no placement decision; the runtime bracket then refuses the
                // free for a store belonging to a protected argument, which is the
                // borrow-vs-owned split `use_analysis::protectable_ref_args` describes, keyed
                // arguments included.
                //
                // `is_keyed` is the one home for the kind list (@FR-Col-Hash · -Sorted ·
                // -Index · -Spatial · -Trie), so a sixth keyed kind arrives here already
                // handled instead of joining the four hand-spelled `Type::Vector` lists
                // this arm sits beside.
                let last = l.len() - 1;
                let ls = self
                    .keyed_local_field_copy_out(&mut l[last], t)
                    .unwrap_or_else(|| t.base().depend());
                self.ref_return(&ls, l, RetSite::BlockTail);
            } else if let Type::Vector(elm, _) = result.ret_promo_base()
                && let Some((buf_attr, buf_var)) = self.return_buffer()
                && self.returned_uses_buffer(buf_attr)
            {
                // #448 mirror — the fn is buffer-bound but NONE of the cells above
                // handled this tail: it became buffer-bound via a tail `return <call>`
                // chain (parse_return sets that up as a MidReturn, which — unlike a tail
                // rename — never triggers deliver_mid_vector_returns). A mid-body
                // fresh-owned return (an early `return [literal]`) was deferred by
                // parse_return and would orphan its store on that path. Deliver every
                // mid-body return into __retbuf now that the binding is final. Cells
                // that DID handle the tail short-circuit this arm (their ref_return
                // already delivered the mid-body), so this never double-delivers.
                let elm_ty = (**elm).clone();
                self.deliver_mid_vector_returns(&elm_ty, l, buf_var);
            } else if crate::keys::rebind_place_enabled()
                && l.last().is_some_and(Self::leaves_on_every_path)
                && self
                    .data
                    .def(self.context)
                    .returned()
                    .base()
                    .heap_def_nr()
                    .is_some()
            {
                // `@FR-R-Rebind`, `@FR-R-Place`'s callee clause — a body whose LAST statement
                // is an explicit `return`, or a branch each arm of which ends in one, reached no
                // tail delivery at all (the block's value is the return's, never a tail
                // expression), so every `return S { … }` in it
                // minted a store of its own and the caller copied it over: the shape the
                // libraries write (`return Doc { buf: d.buf, pieces: np };`).  Such a body
                // takes the same pass a bare tail's mid-body exits take.
                self.literal_exits_into_buffer(l);
            }
        }
        tp
    }
}
