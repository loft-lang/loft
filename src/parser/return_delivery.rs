// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! How a returned vector or record reaches the caller: which delivery a tail takes, and a literal or
//! a call built straight into the caller's return buffer.

use super::return_promotion::RetSite;
use super::{DefType, Parser, Type, Value, v_if, v_set};
use crate::data::Deps;
use crate::variables::VarName;
use std::collections::HashSet;

/// @PLN85 / D-own-1 — how an implicit-tail `t == Vector` return delivers its
/// value into the fn's one `__retbuf` buffer. The SELECTOR
/// (`classify_vector_delivery`) reads the deps fact + tail shape once and picks a
/// variant; the dispatch (`dispatch_vector_delivery`) emits the matching
/// mechanism. This collapses the per-branch shape re-handling the vector arm of
/// `block_result` used to inline (OWNERSHIP_MODEL.md: ownership read once, not
/// re-derived per tail-shape at the delivery site).
pub(super) enum Delivery {
    /// Promote the tail's work-ref(s) to BE `__retbuf` (no copy):
    /// `ref_return(ws) + nrvo_collapse_tail_set(ws)`. The owned-fresh / hidden-ref
    /// recovery (#120) / multi-arm (#437, cluster-V) case.
    Rename(Vec<u16>),
    /// The tail BORROWS a visible argument (the whole vector arg A.2, or a struct
    /// vector FIELD #415) — copy it into `__retbuf` for value semantics. `ls` is
    /// carried for the fallback rename if the copy's work-var allocation fails.
    CopyBorrow(Vec<u16>),
    /// A `#native`/`#rust` callee delivers its OWN store and never writes the
    /// `__retbuf` it was handed (#409) — mint a local, run the call into it, copy
    /// in. A no-op when there is no buffer or no work-var.
    ForwardCopy,
    /// Per-arm / fresh-local element COPY into `__retbuf` via
    /// `materialize_vector_arms_into`: a `match`/`if` branch tail (#416,
    /// cluster-II) OR a fresh-local tail whose buffer is already TAKEN by a sibling
    /// (#448). Finalises `returned` to `{__retbuf}` (idempotent when already set).
    Materialize,
    /// The tail already writes `__retbuf` (or there is no buffer / nothing to
    /// recover) — emit nothing here.
    AsIs,
}

pub(super) enum RefDelivery {
    /// Promote the tail's work-ref(s) to BE `__retbuf` — `ref_return(ws) +
    /// nrvo_collapse_tail_set(ws)`. Covers #120 hidden-ref recovery (`ls` empty,
    /// `ws` = recovered) AND the plain arg-borrow/owned rename (`ws` = `ls`).
    Rename(Vec<u16>),
    /// The tail borrows a LOCAL's store (#306) — copy it into an owned work-ref
    /// via `materialize_view_return` before it escapes, then rename that.
    MaterializeView,
    /// #409 — a `#native`/`#rust` callee delivers its OWN record and never writes
    /// the `__retbuf` it was handed: bind the forwarded store to a fresh `__fwd`
    /// local, copy the record into `__retbuf`, and let scope analysis free `__fwd`.
    /// The Reference twin of [`Delivery::ForwardCopy`].
    ForwardCopy,
    /// @PLN157 § V (Route R) — the tail is a fresh struct LITERAL, which builds into a
    /// work-ref of its own and leaves the caller's buffer untouched.  Substitute that
    /// work-ref BY the buffer variable so the literal's `OpDatabase` + field writes land
    /// in the caller's store: one buffer per call SITE instead of one store per CALL.
    ///
    /// Distinct from [`Self::Rename`], which promotes the `__retbuf` ATTR onto a local
    /// and so publishes a return dep — that makes the result a borrow, which the caller
    /// answers with a deep copy (`gen_set_first_ref_call_copy`).  Here the signature is
    /// untouched and the caller keeps its adopt-with-witness lowering.
    BuildIntoBuffer { work_ref: u16, buf_var: u16 },
    /// `ls` empty and no work-ref to recover — the tail already delivers; emit nothing.
    AsIs,
}

impl Parser {
    /// loft#2562 — a returned keyed collection that is a FIELD of a local record is copied
    /// out before the record is released; answers the deps the return then carries.
    ///
    /// A keyed return hands its store up, which is right for a collection built in a local
    /// of its own.  A field of a local record owns no store: the value is a place inside the
    /// record's, and the record is freed on the way out, so the caller copied from — and then
    /// released — a store already gone (`@FR-F-Ret`; the C backend counted the second
    /// release).  The copy is the one a block value takes for the same tail
    /// ([`Parser::materialize_collection_value`], loft#1494): a local that owns its store.
    ///
    /// A place rooted at a PARAMETER is left alone — it is a view of the caller's own
    /// collection, the borrow `ref_return` records.  Every other field read is copied: one
    /// rooted at a local, and one read out of a call's result, whose record the frame
    /// releases as well.  The walk is [`Self::materialize_view_arms`]'s, so an `if` arm that
    /// answers the field is reached, and each leaf is copied on the path that runs it.
    /// `LOFT_NO_KEYED_FIELD_RETURN_COPY=1` returns the field as it stands.
    pub(super) fn keyed_local_field_copy_out(
        &mut self,
        tail: &mut Value,
        t: &Type,
    ) -> Option<Vec<u16>> {
        if crate::env_once!(std::env::var_os("LOFT_NO_KEYED_FIELD_RETURN_COPY").is_some()) {
            return None;
        }
        let mut roots = Vec::new();
        self.keyed_field_leaves_copy_out(tail, &t.without_deps(), &mut roots, &mut Vec::new());
        if roots.is_empty() {
            return None;
        }
        let mut ls = t.base().depend();
        ls.retain(|d| !roots.contains(d));
        Some(ls)
    }

    fn keyed_field_leaves_copy_out(
        &mut self,
        tail: &mut Value,
        t: &Type,
        roots: &mut Vec<u16>,
        copies: &mut Vec<u16>,
    ) {
        match tail {
            Value::Return(inner) | Value::Drop(inner) => {
                self.keyed_field_leaves_copy_out(inner, t, roots, copies);
            }
            Value::Span(b) => self.keyed_field_leaves_copy_out(&mut b.1, t, roots, copies),
            Value::If(_, a, b) => {
                self.keyed_field_leaves_copy_out(a, t, roots, copies);
                self.keyed_field_leaves_copy_out(b, t, roots, copies);
            }
            Value::Block(bl) => {
                let (r0, c0) = (roots.len(), copies.len());
                if let Some(last) = bl.operators.last_mut() {
                    self.keyed_field_leaves_copy_out(last, t, roots, copies);
                }
                // A copy made inside the block is the block's value: the block names it in
                // place of the source it was copied out of, so the block hands the copy up to
                // the frame instead of releasing it on its way out (a `match` arm, a `??` arm;
                // `@FR-H-Free`).
                if copies.len() > c0
                    && !crate::env_once!(std::env::var_os("LOFT_NO_BLOCK_NAMES_COPY").is_some())
                {
                    let mut ds = bl.result.depend();
                    ds.retain(|d| !roots[r0..].contains(d));
                    ds.extend(copies[c0..].iter().copied());
                    bl.result = bl.result.with_deps(&Deps::frame(ds));
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    self.keyed_field_leaves_copy_out(last, t, roots, copies);
                }
            }
            leaf => {
                // A CAPTURE the lambda answers (`{ cap }` reads `OpGetDbRef(__closure, k)`, a
                // field of a captured record `OpGetField` over it, a local the read is bound
                // to, as a `??` binds its subject) is the closure's store, not the caller's
                // argument: copied, so a call through the value answers a store the caller
                // owns, as a record capture's `materialized_view_return` does.
                if let Some(root) = self.capture_read_root(leaf) {
                    let tmp = self.materialize_collection_value(leaf, t);
                    if tmp != u16::MAX {
                        roots.push(root);
                        copies.push(tmp);
                    }
                    return;
                }
                // A local bound to a member of a record no variable names (`w = made(i)!.s.h`)
                // views the work-ref that holds the record, which may be the call's buffer: the
                // frame releases it (`hold_member_of_temp`).
                if let Value::Var(x) = leaf
                    && !self.vars.is_argument(*x)
                    && let Some(held) = (self.vars.tp(*x).depend().into_iter())
                        .find(|d| self.vars.is_inline_ref(*d))
                {
                    let tmp = self.materialize_collection_value(leaf, t);
                    if tmp != u16::MAX {
                        roots.push(held);
                        copies.push(tmp);
                    }
                    return;
                }
                let get_field = self.data.def_nr("OpGetField");
                if !matches!(leaf, Value::Call(d, _) if *d == get_field) {
                    return;
                }
                let root = match self.field_place(leaf) {
                    Some((root, _)) if self.vars.is_argument(root) => return,
                    Some((root, _)) => root,
                    None => u16::MAX,
                };
                let tmp = self.materialize_collection_value(leaf, t);
                if tmp != u16::MAX {
                    roots.push(root);
                    copies.push(tmp);
                }
            }
        }
    }

    /// The closure variable, when `v` reads a capture of this lambda: `OpGetDbRef` or
    /// `OpGetField` steps down to `__closure`.  `LOFT_NO_KEYED_CAPTURE_COPY=1` answers none.
    fn capture_read_root(&self, v: &Value) -> Option<u16> {
        if self.closure_param == u16::MAX
            || crate::env_once!(std::env::var_os("LOFT_NO_KEYED_CAPTURE_COPY").is_some())
        {
            return None;
        }
        let mut at = v.unspan();
        let mut stepped = false;
        loop {
            match at {
                // A local bound to a capture read carries the closure in its deps (`??`
                // binds its subject to `__ncc_N` before testing it).
                Value::Var(x) if !stepped && *x != self.closure_param => {
                    let named = self.vars.tp(*x).depend().contains(&self.closure_param);
                    return named.then_some(self.closure_param);
                }
                Value::Var(x) => return (stepped && *x == self.closure_param).then_some(*x),
                Value::Call(d, args)
                    if matches!(self.data.def(*d).name(), "OpGetDbRef" | "OpGetField") =>
                {
                    stepped = true;
                    at = args.first()?.unspan();
                }
                _ => return None,
            }
        }
    }

    /// @PLN104 — restore the `a == v` invariant for a promoted text retbuf `tv` (its return
    /// dep is resolved in BOTH attribute- and variable-space, so the two indices must agree,
    /// else the owned text @FR-F-Ret hands the caller orphans on the interpreter).  Swap `tv` into the
    /// variable slot matching its attribute index (its position among `arguments()`), moving
    /// the body IR `l`, the typedef deps, and the variable table in tandem.  Returns the block
    /// type naming the retbuf's (post-swap) slot.  Shared by `block_result`'s third-pass swap
    /// and the targeted promotion's Phase A.  `self.vars` / `self.context` must already be the
    /// promoted def's (block_result is inside its parse; Phase A swaps them in first).
    pub(super) fn av_renumber_retbuf(&mut self, l: &mut [Value], tv: u16) -> Type {
        let Some(a) = self
            .vars
            .arguments()
            .iter()
            .position(|&x| x == tv)
            .map(|p| p as u16)
        else {
            return Type::Text(Deps::frame1(tv));
        };
        if a != tv {
            // 3-way swap `a <-> tv` of every frame reference; `tmp` is a fresh scratch index
            // (one past the live vars), fully undone below.
            let tmp = self.vars.count();
            for op in l.iter_mut() {
                Self::renumber_frame_var(op, a, tmp);
                Self::renumber_frame_var(op, tv, a);
                Self::renumber_frame_var(op, tmp, tv);
            }
            self.vars.renumber_frame_in_types(a, tmp);
            self.vars.renumber_frame_in_types(tv, a);
            self.vars.renumber_frame_in_types(tmp, tv);
            self.vars.swap_variables(a, tv);
        }
        Type::Text(Deps::frame1(a))
    }

    /// @PLN85 / D-own-1 — the SELECTOR for an implicit-tail `t == Vector` return:
    /// read the deps fact `ls` and the tail shape ONCE and pick a [`Delivery`].
    /// Pure (`&self`) so classification and emission stay separable. Replaces the
    /// three inline branches the vector arm of `block_result` used to carry.
    /// #409 — does this tail call hand back a store of its OWN, ignoring the
    /// `__retbuf` it was given?
    ///
    /// A `#native`/`#rust` declaration with a heap return does: its body is foreign
    /// code that allocates and returns, so leaving the forward in place returns that
    /// value with `__retbuf` still empty. The caller must copy the record/elements
    /// across instead (`Delivery::ForwardCopy` / `RefDelivery::ForwardCopy`).
    ///
    /// Such a callee is PASS-STABLE (`code == Null` plus a symbol, identical on both
    /// parse passes), so a local minted off this answer is safe. One home for the
    /// fact because both delivery selectors ask it, and must answer alike.
    fn tail_forwards_own_store(tail: &Value, data: &crate::data::Data) -> bool {
        Self::call_answers_own_store(tail, data, false)
    }

    /// `@FR-F-Ret` — the value a block written as the tail answers (`{ mk().xs }`), read past any
    /// number of them; any other tail is itself.  The record a call gave such a block ends with
    /// the block, so its list is copied out inside it.
    /// `LOFT_NO_WRITTEN_BLOCK_TAIL=1` reads the block as the value.
    pub(super) fn written_tail(tail: &Value) -> &Value {
        match tail.unspan() {
            Value::Block(bl) if Self::is_written_block(bl) => {
                bl.operators.last().map_or(tail, Self::written_tail)
            }
            _ => tail,
        }
    }

    pub(super) fn is_written_block(bl: &crate::data::Block) -> bool {
        bl.name == "block"
            && !crate::env_once!(std::env::var_os("LOFT_NO_WRITTEN_BLOCK_TAIL").is_some())
    }

    /// The question [`Self::tail_forwards_own_store`] asks, and with `exit` the one an EARLY
    /// exit of a vector function asks: a bodiless callee answering a VECTOR whose declared type
    /// names no argument, whatever its `?` (`list_dir` under its capability, `parse`).  A
    /// field or element read (`OpGetField` → `reference[v1]`) answers a view of its argument,
    /// never a store of its own.  The tail selector asks the wider question only of a tail
    /// whose deps are empty; the exit walk has no deps to ask, so the declaration answers.
    pub(super) fn call_answers_own_store(
        tail: &Value,
        data: &crate::data::Data,
        exit: bool,
    ) -> bool {
        matches!(tail.unspan(), Value::Call(d, _) if data.answers_unnamed_list(*d) || {
            let cd = data.def(*d);
            let cd_body = data.body(*d);
            *cd_body.code() == Value::Null
                && (!cd.native().is_empty() || !cd.rust().is_empty())
                && if exit {
                    let ret = cd.returned().ret_promo_base();
                    matches!(ret, Type::Vector(_, _)) && ret.depend().is_empty()
                } else {
                    matches!(
                        cd.returned(),
                        Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
                    )
                }
        })
    }

    /// Is `tail` a choice each arm of which answers a list in a store of its own
    /// (`match n { 1 => g(n), _ => gg(n) }` over generics, loft#3554)?  An arm that answers `null` or
    /// leaves the function answers no store.
    fn arms_answer_own_lists(tail: &Value, data: &crate::data::Data) -> bool {
        fn arm(n: &Value, data: &crate::data::Data, any: &mut bool) -> bool {
            match n.unspan() {
                Value::Return(_) => true,
                v if Parser::written_null(data, v) => true,
                Value::Call(d, _) if data.answers_unnamed_list(*d) => {
                    *any = true;
                    true
                }
                Value::If(_, t, f) => arm(t, data, any) && arm(f, data, any),
                Value::Block(bl) if matches!(bl.result.base(), Type::Never) => true,
                // (A tested value that borrows names no store of its own, and is itself here.)
                Value::Block(bl) if bl.name == "ncr" => {
                    bl.result.depend().is_empty() && arm(Parser::null_tested(n), data, any)
                }
                Value::Block(bl) => bl.operators.last().is_some_and(|l| arm(l, data, any)),
                _ => false,
            }
        }
        let mut any = false;
        !matches!(tail.unspan(), Value::Call(..)) && arm(tail, data, &mut any) && any
    }

    /// `@FR-O-Opaque`'s vector exception — does the tail call through a function value for a
    /// vector, its answer owned (the classifier asks this only of a tail whose deps are empty)?
    /// Such a call answers the buffer it hands its target (every function made a value answers
    /// there), never this function's own `__retbuf`, so the tail delivers a store of its own as
    /// a `#native` callee does and is copied in (`Delivery::ForwardCopy`).  Left as it was, the
    /// answer was a store outside the buffer that only the run-time hand-up released: a named
    /// function forwarding a parameter (`forward_it(f, v) { f(v) }`) and a lambda forwarding a
    /// capture (`fwd = fn(q) { inner(q) }`, `@PLN239` P4 S7 step 4a).
    /// What a call through a function value answers, as its slot's `fn(…) -> τ` declares it:
    /// `τ` for a `CallRef` (or the block a call through a capture is), `None` for anything
    /// else.
    pub(super) fn value_call_answer(&self, v: &Value) -> Option<&Type> {
        let v = match v.unspan() {
            Value::Block(bl) if bl.name == "captured_fn_ref_call" => bl.operators.last()?,
            other => other,
        };
        let Value::CallRef(f, _) = v.unspan() else {
            return None;
        };
        match Self::fn_slot_type(self.vars.tp(*f)) {
            Type::Function(_, ret, _, _) => Some(ret),
            _ => None,
        }
    }

    /// What a null test (`o(n)!`) reads, where its block names that value and borrows nothing; any
    /// other value is itself.
    fn null_tested(v: &Value) -> &Value {
        match v.unspan() {
            Value::Block(bl) if bl.name == "ncr" && bl.result.depend().is_empty() => {
                match bl.operators.first().map(Value::unspan) {
                    Some(Value::Set(_, call)) => call,
                    _ => &Value::Null,
                }
            }
            _ => v,
        }
    }

    /// Does `v` answer a list in a store of its own, that no buffer names: a call through a
    /// function value, a generic's or a `#native` one, also behind its null test (`o(n)!`), or a
    /// choice between a generic's lists?
    pub(super) fn answers_apart(&self, v: &Value) -> bool {
        let call = Self::null_tested(v);
        self.tail_calls_through_a_value(call)
            || self.calls_without_a_buffer(call)
            || Self::call_answers_own_store(call, &self.data, true)
            || Self::arms_answer_own_lists(v, &self.data)
    }

    pub(super) fn tail_calls_through_a_value(&self, tail: &Value) -> bool {
        // A call through a CAPTURE is a block that reads the value out of the closure record,
        // then calls it (`captured_fn_ref_call`).
        let tail = match tail.unspan() {
            Value::Block(bl) if bl.name == "captured_fn_ref_call" => {
                bl.operators.last().unwrap_or(tail)
            }
            other => other,
        };
        let Value::CallRef(v, _) = tail.unspan() else {
            return false;
        };
        !crate::parser::vector_value_body_off()
            && matches!(Self::fn_slot_type(self.vars.tp(*v)).base(), Type::Function(_, ret, _, consts)
                if matches!(ret.base(), Type::Vector(..)) && !consts.ret_ref())
    }

    pub(super) fn classify_vector_delivery(
        &self,
        ls: &[u16],
        l: &[Value],
        context: &str,
    ) -> Delivery {
        if context == "return from block"
            && self.return_views_a_capture(ls, l)
            && self
                .return_buffer()
                .is_some_and(|(_, buf_var)| !ls.contains(&buf_var))
        {
            // loft#1489, `@FR-F-Ret` — the tail reads out of the CLOSURE RECORD, so the value
            // belongs to the frame that built the closure and handing it back is a view where
            // the rule promises a FRESH, independent one: appending to one call's result grew
            // the captured collection.  `classify_reference_delivery` has carried this leg
            // since loft#1485 and the collection former had none, so `fn() -> vector<S> { q }`
            // published a return dep on `__closure` and every caller bound a view of it.
            //
            // `CopyBorrow` and not `Materialize`: the copy has to land somewhere the tail is
            // not, and `Materialize` copies each arm into `__retbuf` — which for a capturing
            // lambda can BE the tail's own local, so it copies a value into itself and reads
            // as a cure that did nothing.  The buffer guard is the same one the argument leg
            // below carries, and it is what keeps that case out.
            //
            // Asked ABOVE the empty-`ls` branch, because a bare capture tail publishes no dep
            // at all on pass 1 — the same ordering, and the same reason, as the reference
            // selector's.
            return Delivery::CopyBorrow(ls.to_vec());
        }
        if ls.is_empty() && !l.is_empty() {
            // Issue #120 mirror (see the Reference arm): when filter_hidden
            // stripped the deps, recover the tail call's work refs so the site
            // still binds to the one buffer.
            let last = &l[l.len() - 1];
            let extra = Self::collect_hidden_ref_args(last, &self.data);
            // Chain the wrapper into its callee's buffer — UNLESS the callee
            // forwards a foreign store and never writes that buffer
            // (`fn f() -> vector { stack_trace() }`): chaining a grand-caller's
            // buffer through such a forwarder orphans it (#355 follow-up leak,
            // 55-stack-trace). The forwarder test reads the callee's BODY shape,
            // which is pass-stable (unlike its `returned` deps).
            let callee_forwards = matches!(last.unspan(), Value::Call(d, _)
                if self.callee_forwards_foreign_store(*d));
            let native_forwarder =
                Self::tail_forwards_own_store(Self::written_tail(last), &self.data)
                    || self.tail_calls_through_a_value(last)
                    || Self::arms_answer_own_lists(last, &self.data)
                    || (self.in_lambda_body()
                        && matches!(last.unspan(), Value::Block(_))
                        && self.answers_apart(last));
            if !extra.is_empty() && !callee_forwards {
                Delivery::Rename(extra)
            } else if native_forwarder {
                Delivery::ForwardCopy
            } else if !self.first_pass
                && context == "return from block"
                && Self::is_built_apart(last)
                && !slice_tail_delivery_off()
            {
                Delivery::Materialize
            } else {
                Delivery::AsIs
            }
        } else if !self.first_pass
            && (ls.iter().any(|&d| self.vars.is_argument(d))
                || self.reads_a_linked_list(Self::written_tail(l.last().unwrap_or(&Value::Null))))
            && (self.tail_is_struct_field_read(l)
                // The whole-arg copy (a2) fires ONLY at the function-body tail: an
                // `if`/`match` ARM block also reaches block_result (context "if"/
                // "else"/"match_arm") with a `{ v }` tail, but the arm is already
                // delivered into the buffer by the outer if-unify / arm-materialise
                // path — copying it again here orphans the buffer (a11 leak).
                // `return from block` is the one funnelled return path (row 104).
                || (context == "return from block"
                    && self.tail_whole_arg_vector(l).is_some())
                // @PLN85 P14 — a borrowed match-arm binding (or local) returned
                // directly borrows a visible arg; copy it into __retbuf rather
                // than rename it onto (and alias) the caller's buffer.
                || (context == "return from block" && self.tail_borrows_arg(l))
                // loft#2443 — a field of an inline call whose result borrows an
                // argument (`def(e, h).bounds`): the deps name the argument, but the
                // value is a view of the scope pass's lifted copy (`(F-Ret)`), which
                // the frame frees.  The H9 projection test, as the explicit return asks.
                || (context == "return from block"
                    && l.last().is_some_and(|t| self.return_projects_into_local(t)))
                // An item a cursor keeps (`peek(c)`) is borrowed from the cursor's own store.
                || (context == "return from block"
                    && l.last()
                        .is_some_and(|t| self.return_reads_a_stored_reference(t)))
                // …and an EARLIER `return v` whose `v` views such a temporary
                // (`own = def(e, h).bounds; if … { return own; }`) beside a tail that
                // borrows an argument: published as a borrow of the argument, that exit
                // handed back a store the frame frees.  Buffer-bound, every exit copies.
                || (context == "return from block"
                    && self.mid_return_views_frame_temp(&l[..l.len().saturating_sub(1)], l)))
            && self
                .return_buffer()
                .is_some_and(|(_, buf_var)| !ls.contains(&buf_var))
        {
            // Row-104 — an implicit-tail return whose value BORROWS a visible
            // argument: a STRUCT vector FIELD of an arg (`fn getv(b: Box) ->
            // vector { b.v }`, #415) OR the whole vector arg itself
            // (`fn idv(v) -> vector { v }`, A.2/a2). Returning the tail as-is
            // ALIASES the caller's store, so copy it into `__retbuf` (value
            // semantics). The EXPLICIT `return v` / `return b.v` already does this
            // (parse_return), suite-proven. Narrowed by the two tail predicates to
            // whole-arg / struct-field tails: index / call tails stay on the rename
            // path, which already delivers them correctly. `ls` is carried for
            // the alloc-failure fallback rename.
            Delivery::CopyBorrow(ls.to_vec())
        } else {
            // #437/@PLN85 cluster V (O-Move): a multi-arm `match`/`if` vector tail
            // must deliver EVERY arm's buffer into the one return buffer. The
            // Vector type dep `ls` can be INCOMPLETE — it carries only the first
            // arm's `__ref_1`, while a later arm's `__ref_N` is allocated but
            // unregistered, so scope analysis frees it and the function returns a
            // dangling ref into a freed store. Union `ls` with every hidden
            // buffer-arg ref in the tail so ref_return renames each arm's buffer
            // onto the retbuf (the pre-#437 [__ref_1, __ref_2] shape).
            let mut full: Vec<u16> = ls.to_vec();
            if let Some(last) = l.last() {
                for w in Self::collect_hidden_ref_args(last, &self.data) {
                    if !full.contains(&w) {
                        full.push(w);
                    }
                }
            }
            Delivery::Rename(full)
        }
    }

    /// @PLN85 / D-own-1 — emit the mechanism the selector chose for a vector
    /// return. `elm` is the vector element type (for the element-copy ops); the
    /// tail of `l` is rewritten in place. Returns whether a `Materialize` actually
    /// delivered (the upper #416 / #448 callers gate `vec_arm_handled` / a fallback
    /// rename on it); the other variants always handle their tail.
    pub(super) fn dispatch_vector_delivery(
        &mut self,
        delivery: Delivery,
        elm: &Type,
        l: &mut [Value],
    ) -> bool {
        match delivery {
            Delivery::Rename(ws) => {
                self.ref_return(&ws, l, RetSite::BlockTail);
                // Collapse `cv = inner_call(...); cv` so the inner
                // call's hidden buffer arg points at cv directly.
                self.nrvo_collapse_tail_set(l, &ws);
                // NOTE: no arm reaching this delivery is a bare `null`: a `[]` arm is typed
                // by the sibling hint and builds a real vector, and a `null` arm is the
                // result type's typed null (`Parser::type_null_arms`).
                true
            }
            Delivery::CopyBorrow(ls) => {
                // The buffer's existence was verified by the selector; re-fetch it
                // for the copy (idempotent — nothing mutated in between). Fall back
                // to the rename path if the copy's work-var allocation fails.
                if let Some((buf_attr, buf_var)) = self.return_buffer() {
                    // A buffer-bound vector fn delivers EVERY return site into the
                    // buffer, not only its tail. `copy_borrow_tail_into_retbuf` is a
                    // tail-only funnel, so a mid-body `return <fresh local>` would
                    // otherwise hand back a store the caller never adopts and nothing
                    // frees. `Rename` gets this for free from `ref_return`; this arm
                    // asks for it directly. Idempotent — the walker rewrites only
                    // `Return(Var(v))` with `v != buf_var`, and its own rewrite
                    // yields `Return(Var(buf_var))` — so the fallback below, which
                    // delivers again via `ref_return`, cannot double-deliver.
                    self.deliver_mid_vector_returns(elm, l, buf_var);
                    if !self.copy_borrow_tail_into_retbuf(elm, l, buf_attr, buf_var) {
                        self.ref_return(&ls, l, RetSite::BlockTail);
                        self.nrvo_collapse_tail_set(l, &ls);
                    }
                }
                true
            }
            Delivery::ForwardCopy => {
                self.emit_forward_copy_409(elm, l);
                true
            }
            Delivery::Materialize => {
                // The per-arm / fresh-local element copy (#416 branch tails, #448
                // buffer-taken tails). Materialise each arm/tail into __retbuf and
                // finalise the return-type dep to {__retbuf} — the step #416 always
                // did and #448 relied on (returned already `["__retbuf"]`, so the
                // set is idempotent). Returns false when there is no buffer or the
                // materialiser found no rewritable terminal, so the caller can fall
                // back (#448) or leave convert to run (#416).
                let last = l.len() - 1;
                if let Some((buf_attr, buf_var)) = self.return_buffer()
                    && self.materialize_vector_arms_into(elm, &mut l[last], buf_var)
                {
                    // loft#938 — the deps belong to the STORAGE and the `?` to the value,
                    // so re-typing one must not drop the other: a nullable collection
                    // return keeps its `?` around the buffer-dep'd base.  Identity while
                    // the switch is off.
                    let delivered =
                        Type::Vector(Box::new(elm.clone()), Deps::attrs(vec![buf_attr]));
                    let declared = self.data.def(self.context).returned();
                    self.data.definitions[self.context as usize].returned =
                        if declared.ret_promo_peels() {
                            Type::optional(delivered)
                        } else {
                            delivered
                        };
                    // `@FR-O-Buffer`: the buffer is the CALLER's store.  A local renamed onto
                    // it and bound once from a buffer-filling call (`r = other(v)`, the tail a
                    // join of `r` and another value) must have that call fill the buffer, as
                    // the single-tail `Rename` delivery's collapse does; left on its own
                    // `__ref_N`, the call displaced the caller's store and nobody freed it —
                    // one store per call, both backends (loft#2672).  The arms materialised
                    // above clear and append, so `r`'s one assignment stays that call.
                    let collapsed = self.nrvo_collapse_defining_call(l, buf_var);
                    self.suppress_collapsed_workrefs(l, collapsed);
                    true
                } else {
                    false
                }
            }
            Delivery::AsIs => false,
        }
    }

    /// `LOFT_STATE_TRACE`'s `route` line for the selector's verdict at a record return site:
    /// `classify_reference_delivery=<verdict>`, a rename's work refs and a build's two
    /// variables by NAME — the step before `classify_ret_promotion`'s.
    pub(super) fn state_route_delivery(&self, d: &RefDelivery) {
        if !self.state_trace_on() {
            return;
        }
        let shown = match d {
            RefDelivery::Rename(ws) => {
                let names: Vec<&str> = ws.iter().map(|w| self.vars.name(*w)).collect();
                format!("Rename({})", names.join(","))
            }
            RefDelivery::MaterializeView => "MaterializeView".to_string(),
            RefDelivery::ForwardCopy => "ForwardCopy".to_string(),
            RefDelivery::BuildIntoBuffer { work_ref, buf_var } => format!(
                "BuildIntoBuffer({},{})",
                self.vars.name(*work_ref),
                self.vars.name(*buf_var)
            ),
            RefDelivery::AsIs => "AsIs".to_string(),
        };
        self.state_route(&format!("classify_reference_delivery={shown}"));
    }

    /// @PLN85 D-own-1 — the SELECTOR for a `Type::Reference` (struct) return: read
    /// the deps fact `ls` + the tail shape ONCE and pick a [`RefDelivery`]. Pure
    /// (`&self`). Replaces the three inline branches the Reference arm of
    /// `block_result` carried; mirrors `classify_vector_delivery`.
    pub(super) fn classify_reference_delivery(
        &self,
        ls: &[u16],
        l: &[Value],
        context: &str,
    ) -> RefDelivery {
        if l.last()
            .is_some_and(|tail| Self::tail_calls_a_fnref_parameter(tail, &self.vars))
        {
            // loft#1185 — the tail calls through a fn-ref PARAMETER, so what comes back may be
            // the capture of whatever closure the caller passed: a store this frame does not
            // own and its caller cannot name.
            //
            // The fact exists one frame UP, where the closure was named, and it cannot travel
            // down: this function's return type is computed ONCE for every caller, so no
            // per-argument dep reaches it.  Reading the result as a borrow instead is not
            // available either — the same parameter carries a closure that MINTS, and a borrow
            // there leaks the mint (`call_it(fresh, 1)`, measured clean today).
            //
            // So the value is COPIED before it escapes, which is what `MaterializeView` already
            // does for a tail that points into something the callee frees.  The caller then owns
            // an ordinary fresh record and the capture is untouched, at the cost of one record
            // copy on the forwarding path — the cost the closure rules already
            // named for closing this.
            return RefDelivery::MaterializeView;
        }
        if l.last().is_some_and(|tail| {
            self.return_projects_into_local(tail)
                || (context == "return from block" && self.return_copies_a_leasing_value(tail))
        }) {
            // The tail POINTS INTO something the callee frees, so it cannot be
            // renamed onto the caller's buffer — copy the record in first.
            //
            // #425 / H9 at the implicit tail: `fn get() -> Inner { mk().inn }`
            // projects a field of an inline-call temporary, lifted to `__lift_N`
            // and freed at scope exit, so returning it as-is hands the caller a ref
            // into a freed store — native discards it and returns null, the
            // interpreter reads the stale bytes and only looks right.
            //
            // moros H12 is the ELEMENT twin — `{ b = make_bag(); b.b_cells[i] }`.
            // It reached the `Rename` fallback below instead, which promoted the
            // local `b` (a `Bag`) onto a `Cell`-typed return buffer; `ls` is `[b]`
            // and `return_views_local` inspects each dep's own *further* deps, so
            // it cannot see that the tail merely projects into `b`.
            return RefDelivery::MaterializeView;
        }
        if l.last()
            .is_some_and(|tail| self.return_reads_a_stored_reference(tail))
        {
            // loft#1977, `@FR-F-Ret` — the tail reads a stored `reference<T>` (`h.link`): the
            // record it names lives in a store neither this frame nor any argument owns, so
            // the caller's argument bracket cannot witness it and a source-free copy released
            // it.  Copy the record in before it escapes; the caller adopts its own value.
            return RefDelivery::MaterializeView;
        }
        if context == "return from block" && self.return_views_a_capture(ls, l) {
            // loft#1485, `@FR-F-Ret` — the tail reads out of the CLOSURE RECORD, so the value
            // belongs to the frame that built the closure.  Asked above the empty-`ls` branch,
            // because a bare capture tail publishes no dep at all on pass 1.
            return RefDelivery::MaterializeView;
        }
        if ls.is_empty() {
            if l.last().is_some_and(|tail| {
                Self::return_tail_is_join(tail) && self.projects_into_local(tail, true)
            }) {
                // loft#2289, `@FR-F-Ret` — an ARM projects into a store this frame frees
                // (`if c { decode(n).value } else { … }`: a field of the inline call's
                // `__lift_N`).  A buffered join is copied arm by arm only through
                // `ref_return`'s copy leg, which runs for a non-empty dep list; this one is
                // empty — the lifted temporary publishes no dep — so without this leg the
                // tail went `AsIs` and the caller read the freed temporary.
                return RefDelivery::MaterializeView;
            }
            // Issue #120: deps stripped — recover the tail's hidden work-refs so the
            // site still binds to the one buffer. No work-ref to recover → AsIs.
            if let Some(last) = l.last() {
                let extra = Self::collect_hidden_ref_args(last, &self.data);
                if !extra.is_empty() {
                    return RefDelivery::Rename(extra);
                }
                // #409, the Reference twin of the vector selector's `native_forwarder`
                // leg: a `#native`/`#rust` callee with a heap return delivers a store
                // of its OWN and never writes the `__retbuf` it was handed. `AsIs`
                // claims the tail already wrote the buffer, so the call was emitted as
                // a bare statement and the untouched buffer returned — a null-filled
                // struct out of `text as Struct` on native.  @FR-O-Buffer: the callee may
                // hand back a store of its own.  Copy the forwarded record into the buffer.
                if Self::tail_forwards_own_store(last, &self.data) {
                    return RefDelivery::ForwardCopy;
                }
                // @PLN157 § V — the tail is a struct LITERAL.  `AsIs` claims the tail
                // already wrote `__retbuf`; a literal writes a work-ref of its own, so
                // the buffer the caller allocated stays empty and the record handed
                // back is a store minted per call.  Build into the buffer instead.
                // A buffer only chain exits renamed is the caller's too (@PLN164 B2).
                if crate::keys::trace_ret_promotion() {
                    eprintln!(
                        "[retpromo] classify fn={} ctx={context} tail_workref={:?} only_tail={:?} unpromoted={:?} last={}",
                        self.data.def(self.context).name(),
                        Self::tail_fresh_object_workref(last),
                        Self::tail_fresh_object_workref(last)
                            .map(|w| self.workref_is_only_the_tail(l, w)),
                        self.unpromoted_return_buffer_var(),
                        match last.unspan() {
                            Value::Return(_) => "Return",
                            Value::Block(b) => &b.name,
                            _ => "other",
                        }
                    );
                }
                if crate::keys::value_return_enabled()
                    && let Some(work_ref) = Self::tail_fresh_object_workref(last)
                    && self.workref_is_only_the_tail(l, work_ref)
                    && let Some(buf_var) = self.unpromoted_return_buffer_var().or_else(|| {
                        crate::keys::literal_exit_buffer_enabled()
                            .then(|| self.chain_return_buffer_var(l))
                            .flatten()
                    })
                    && self.record_is_fully_written_by_a_literal(buf_var)
                {
                    return RefDelivery::BuildIntoBuffer { work_ref, buf_var };
                }
            }
            RefDelivery::AsIs
        } else if self.return_views_local(ls)
            || (context == "return from block" && self.return_views_a_capture(ls, l))
            || !self.ls_can_be_record_buffer(ls)
            || Self::tail_bare_var(l)
                .is_some_and(|v| !self.vars.is_argument(v) && self.var_bound_to_unnamed_part(l, v))
        {
            // #306: the tail borrows a LOCAL's store — copy it before it escapes.
            RefDelivery::MaterializeView
        } else if self.lends_on_a_circle(ls, l) {
            // `@FR-F-Ret`, `@FR-O-Owner` — no caller on the circle can know whether the record is
            // the parameter's, as its class hangs on this answer: the copy is made here.
            RefDelivery::MaterializeView
        } else if !self.first_pass
            && self.return_buffer().is_none()
            && self.return_views_an_argument(ls)
        {
            // PASS 2 ONLY, and that is a soundness condition rather than an optimisation.
            // The dep list this reads is not pass-stable for every shape: a `??`-JOIN local
            // (`d = q ?? P { n: 0 }`, owned on the fallback arm and borrowing the argument on
            // the other) reads as borrowing on pass 1 and not on pass 2, so a delivery keyed
            // on it fired on ONE pass while the promotion ran on the other — the lambda then
            // grew a pass-2-only attribute and tripped the H5 two-pass contract
            // (`1179-a-fn-ref-return-buffer-has-an-owner`).  Deciding on pass 2 alone is
            // decided ONCE, which is what that contract asks; the argument-borrowing shape
            // below carries the same deps on both passes, so nothing it needs is lost.
            // `@FR-F-Ret` — the tail borrows an ARGUMENT's store, so handing it
            // back is a view where the rule promises a fresh, independent value.  The leg
            // above does not catch it because it does not DANGLE: the store is the caller's
            // and outlives the frame.  It aliases instead, and a write through the result
            // lands on the argument the caller passed.
            //
            // Only a BUFFER-LESS return arrives here, and that is a division of labour rather
            // than a claim that the other half is safe.  A dense return has a `__retbuf` and
            // keeps the promise there instead: `classify_ret_promotion` refuses to RENAME a
            // candidate that views an argument (`var_views_an_argument`, loft#1482) and the
            // copy leg then fills the caller's buffer.  Deciding it there is what makes it
            // decidable at all — by the time this selector runs on pass 2 the rename has
            // already made the tail's local an argument, so `return_views_an_argument` would
            // be reading a fact the delivery itself created.
            //
            // Both halves answer the same, which is what `@FR-N-Shape` asks: a shape question
            // answers alike for `τ` and `τ?`.
            //
            // ⚠ **And a pass-2-only delivery could not have closed it from here**, which
            // @PLN160 measured while this leg still carried the opposite claim: by pass 2 the
            // buffer var IS the tail's own local, so `MaterializeView` copies from its own
            // destination and answers an empty record while orphaning a store, and
            // `ForwardCopy` answers an empty record too.  Both measured.  That is why the
            // decision is made at the RENAME on pass 1 and not here — the same reading
            // loft#1489 arrived at from the collection side.
            RefDelivery::MaterializeView
        } else {
            // Owned / arg-borrow: rename the tail's work-ref(s) onto `__retbuf`.
            RefDelivery::Rename(ls.to_vec())
        }
    }

    /// Is this tail a call through a fn-typed PARAMETER?
    ///
    /// The one shape whose returned store the frame can say nothing about: a fn-ref LOCAL's
    /// type carries the closure it was built with, so a call through it publishes a dep the
    /// caller can map, while a PARAMETER's type is the declared `fn(…) -> τ` and carries
    /// nothing about any closure — which is exactly why loft#1185's fact has no route.
    ///
    /// Looks through the wrappers a tail can be sitting in, and asks only about the call
    /// itself: a tail that merely CONTAINS such a call somewhere is not this question.
    pub(super) fn tail_calls_a_fnref_parameter(
        tail: &Value,
        vars: &crate::variables::Function,
    ) -> bool {
        let mut node = tail.unspan();
        loop {
            match node {
                Value::Return(inner) => node = inner.unspan(),
                Value::Insert(steps) | Value::Parallel(steps) => match steps.last() {
                    Some(last) => node = last.unspan(),
                    None => return false,
                },
                Value::Block(bl) => match bl.operators.last() {
                    Some(last) => node = last.unspan(),
                    None => return false,
                },
                Value::CallRef(v, _) => {
                    return *v < vars.count()
                        && vars.is_argument(*v)
                        && matches!(vars.tp(*v).base(), Type::Function(..));
                }
                _ => return false,
            }
        }
    }

    /// Can every candidate in `ls` BE the record return buffer?
    ///
    /// The buffer is what the CALLER allocates and the callee fills, so a candidate
    /// renamed onto `__retbuf` must have the return's own shape — a record.  A tail
    /// that indexes a local CONTAINER leaves that container in `ls`
    /// (`make(n)[0] ?? d`: the `??` block's value depends on the vector, and the
    /// vector itself has no further deps, so `return_views_local` reads it as owned).
    /// Renaming it gave a `vector<Cell>` producer a `Cell`-shaped buffer to build
    /// into: `make` cleared the caller's record as a vector, the index then read
    /// absent and the `??` answered its fallback for every input — a wrong value on
    /// the interpreter, an out-of-bounds store index on native (loft#877).  It is the
    /// promotion `moros H12` hit through a field projection, reached here through an
    /// index instead, which is why the guard is the SHAPE and not another tail walker.
    ///
    /// Only a COLLECTION blocks the rename.  It is what a record return can be a view
    /// INTO, so it is the shape whose presence here means "the tail indexed something",
    /// and the narrowness matters: a candidate is not always a container the return
    /// borrows from, and materialising one that is merely a null-valued record turns
    /// `null` into a freshly allocated empty record — a `-> Dialect?` that answers a
    /// dialect for a connection that was never made.
    ///
    /// A PARAMETER is not a placement question — the return borrows it, and
    /// `classify_ret_promotion`'s `MergeAttr` rung already says so by merging the attr
    /// into the return deps — so an attribute never blocks the rename.
    ///
    /// A RECORD of another definition is the same question for a record container: the tail
    /// projects into it (`def(e, 0).ts[i] ?? TyV` reads an element of the call's `D`), so it is
    /// copied out and the container freed at exit.  Kept as a candidate, the return's deps named
    /// the container and nothing freed it once an arm answered another store (loft#2515's `??`
    /// cell: one `D` per call with the default arm taken).
    pub(super) fn ls_can_be_record_buffer(&self, ls: &[u16]) -> bool {
        let attr_names = &self.data.def(self.context).attr_names;
        let ret = self.data.def(self.context).returned().clone();
        ls.iter().all(|&v| {
            v >= self.vars.count()
                || attr_names.contains_key(self.vars.name(v))
                || (!crate::parser::vectors::is_collection(self.vars.tp(v))
                    && (crate::env_once!(std::env::var_os("LOFT_NO_RET_CONTAINER_COPY").is_some())
                        || !self.work_ref_of_another_record(v, &ret)))
        })
    }

    /// `@FR-F-Ret` — is local `v` holding a record of another definition than the return type
    /// `ret` names?  Such a record is never the return's buffer: the
    /// container a projection tail reads (`decode(n).items[0]` from a `-> In`, the `Dec` temp of
    /// the `inline_container`) renamed onto `__retbuf` had a `Dec` built in the caller's `In`
    /// buffer, and the displaced free released the caller's store.
    ///
    /// A named local is asked too: a pattern binding of a nullable element (`[a, ..] => a` in a
    /// `-> S?` lambda binds `a: __nullable<S>`) renamed onto the buffer made the caller's
    /// vector the record the lambda freed.  A parameter of another type is the attribute
    /// rung's (its dep still merges).  A variant is its enum's record, and a record ENUM result is the same heap
    /// record as a struct one (`heap_def_nr`): spelled for `Reference` alone, `-> T { def(e,
    /// 0).ts[0]! }` over a record enum `T` bound the call's `D` container as the buffer and
    /// freed the caller's store twice (loft#2515).  `LOFT_NO_RET_TYPE_MATCH=1` answers false.
    pub(super) fn work_ref_of_another_record(&self, v: u16, ret: &Type) -> bool {
        v < self.vars.count()
            && self.data.another_record(self.vars.tp(v), ret)
            && !self.vars.is_argument(v)
            && !crate::env_once!(std::env::var_os("LOFT_NO_RET_TYPE_MATCH").is_some())
    }

    /// @PLN157 § V — the work-ref a return-position struct LITERAL builds into, or `None`
    /// for any other tail.
    ///
    /// `parse_object`'s fresh-record arm mints a work-ref, emits `OpDatabase` + the field
    /// writes against it, and closes the block with `Var(w)` — so the block's last operator
    /// naming a variable IS the literal's destination.  The `"Object"` block name is what
    /// separates it from every other block that happens to end in a variable: only the
    /// literal owns a record nothing else has seen yet, which is the whole reason its
    /// destination may be swapped.
    ///
    /// A record enum's UNIT variant (`World`) is the same literal under another name: the
    /// `"EnumUnitLit"` block mints a work-ref, writes the discriminant and closes on `Var(w)`
    /// (`emit_variant_value`); a data variant is an `"Object"` block already.
    ///
    /// Peels only `Span` and `Return` on the way in.  A literal reached through an `if`
    /// arm or an inner block is NOT this shape — those tails have a join to deliver and
    /// the multi-arm machinery already owns them — and answering `None` there leaves them
    /// on the delivery path they have today.
    pub(crate) fn tail_fresh_object_workref(tail: &Value) -> Option<u16> {
        let mut node = tail.unspan();
        loop {
            match node {
                Value::Return(inner) => node = inner.unspan(),
                Value::Block(bl) if Self::is_record_literal(bl) => {
                    return match bl.operators.last().map(Value::unspan) {
                        Some(Value::Var(v)) => Some(*v),
                        _ => None,
                    };
                }
                _ => return None,
            }
        }
    }

    /// @PLN157 § V — is `w` the tail's own destination and nothing else?
    ///
    /// The substitution redirects every write to `w` into the caller's buffer, so a
    /// SECOND reader of `w` earlier in the body would read the buffer instead of the
    /// record it was written to.  A literal's work-ref is normally referenced exactly
    /// once — at the tail that built it — and this is what makes "normally" checkable
    /// rather than assumed.  A named local never reaches here (the selector only offers
    /// the `"Object"` block's own destination), so the guard is against a work-ref the
    /// parser reused, not against user code.
    fn workref_is_only_the_tail(&self, l: &[Value], w: u16) -> bool {
        w < self.vars.count()
            && self.vars.is_compiler_generated(w)
            && !Self::ir_var_has_live_use(&l[..l.len() - 1], w)
    }

    /// @PLN157 § V — this function's hidden return buffer, while it is still the
    /// signature-time placeholder.
    ///
    /// `None` once `ref_return` has promoted it: the attr then carries a local's name and
    /// the return type names the attr, which is a delivery decision already made.  Also
    /// `None` when the buffer's record type is not the one the tail builds — a mismatch
    /// means the tail is not this function's return value — and for a lambda or a generic
    /// template, whose ABI the promotion machinery deliberately leaves alone.
    fn unpromoted_return_buffer_var(&self) -> Option<u16> {
        if self.data.def_type(self.context) != DefType::Function
            || self.data.def(self.context).name().contains("__lambda")
        {
            return None;
        }
        let def = self.data.def(self.context);
        let a_idx = def.hidden_return_buffer_attr()?;
        if def.attributes()[a_idx].label() != "__retbuf" {
            return None;
        }
        let buf_def = def.attributes()[a_idx].typedef.heap_def_nr()?;
        if def.returned().base().heap_def_nr() != Some(buf_def) {
            return None;
        }
        let v = self.vars.var(VarName::made("__retbuf"));
        (v != u16::MAX && self.vars.is_argument(v)).then_some(v)
    }

    /// @PLN157 § V — does a literal of this record's type write EVERY stored field?
    ///
    /// It is what makes reusing a caller's record sound: with no `OpDatabase` in front of
    /// the writes, a field the literal leaves alone keeps the PREVIOUS call's value rather
    /// than its zero.  `object_init` emits a default for every field the literal omits, so
    /// the answer is normally yes — with one documented exception it names itself: a
    /// synthetic `__nullable<S>` field is SKIPPED there because "absent" is discriminant 0
    /// and it relies on the fresh record being zeroed.  Refuse those; the record form they
    /// have today is correct.
    ///
    /// A record enum's buffer is written by a literal of ONE variant, so it is asked of every
    /// variant's fields.  What a smaller variant leaves behind of a larger one is never read:
    /// every read of the record goes through the variant its discriminant names.
    pub(crate) fn record_is_fully_written_by_a_literal(&self, buf_var: u16) -> bool {
        let Some(td) = self.vars.tp(buf_var).base().heap_def_nr() else {
            return false;
        };
        // An INLINE tagged slot is left partly unwritten by a literal (`@FR-L-Null-Tag`); an
        // out-of-line one is a link the literal writes whole, a `null` included
        // (`@FR-B-OutOfLine`, `@C182`).
        let nullable_field = |d: u32| {
            self.data
                .def(d)
                .attributes()
                .iter()
                .enumerate()
                .any(|(i, a)| {
                    matches!(&a.typedef, Type::Enum(e, true, _)
                        if self.data.def(*e).name().starts_with("__nullable<"))
                        && !self.data.field_is_out_of_line(d, i)
                })
        };
        if self.data.def_type(td) == DefType::Enum {
            return !self
                .data
                .children_of(td)
                .filter(|&c| self.data.def_type(c) == DefType::EnumValue)
                .any(nullable_field);
        }
        !nullable_field(td)
    }

    /// Is `v` a struct-enum one of whose variants owns heap: text, a collection or a child record?
    pub(super) fn variants_own_heap(&self, v: u16) -> bool {
        self.vars.tp(v).base().heap_def_nr().is_some_and(|td| {
            let kt = self.data.def(td).known_type();
            self.data.def_type(td) == DefType::Enum && kt != u16::MAX && self.database.owns_heap(kt)
        })
    }

    /// loft#3076, `@FR-R-InPlaceLiteral` — what a literal of `variant` does before it is written
    /// over the value `buf` holds: a struct-enum holding ANOTHER variant (`x = V { … };
    /// x = I { … }; x`) is reset ([`crate::enum_place`]), or the writes would read the old
    /// variant's bytes as children, texts and vectors of their own.  The same variant keeps its
    /// slots, and a value that owns no heap has none: `None` for a type of that kind.
    pub(crate) fn held_variant_reset(&mut self, buf: u16, variant: i32) -> Option<Value> {
        let td = self.vars.tp(buf).base().heap_def_nr()?;
        let kt = self.data.def(td).known_type();
        if self.data.def_type(td) != DefType::Enum || kt == u16::MAX || !self.database.owns_heap(kt)
        {
            return None;
        }
        let row = self.database.types.get(usize::try_from(variant).ok()?)?;
        let crate::database::Parts::EnumValue(disc, _) = &row.parts else {
            return None;
        };
        let disc = i32::from(*disc);
        let reset = crate::data::v_block(
            crate::enum_place::reset(&self.data, &self.database, &Value::Var(buf), kt),
            Type::Void,
            "held_variant_reset",
        );
        let held = self.cl("OpGetEnum", &[Value::Var(buf), Value::Int(0)]);
        let held = self.cl("OpConvIntFromEnum", &[held]);
        let same = self.cl("OpEqInt", &[held, Value::Int(disc)]);
        Some(v_if(same, Value::Null, reset))
    }

    /// @PLN157 § V — redirect the literal's writes into the caller's buffer.
    ///
    /// The literal's `OpDatabase` becomes CONDITIONAL, and both halves are load-bearing:
    ///
    /// - the caller offered a record (`store_nr` not the sentinel AND `rec != 0`) — write
    ///   the fields straight into it.  `OpDatabase` must NOT run there: it clears the whole STORE and claims a
    ///   new record, which for an ordinary `__ref_N` buffer is merely wasted work and for
    ///   the placement wire's return ARENA destroys the record the other process is about
    ///   to read (`lib_placement::wire::run_bound` allocates the answer's record there and
    ///   marshals it back from the same address).
    /// - the caller offered nothing — `OpDatabase` mints a store into the buffer slot and
    ///   the answer is handed over exactly as it was before this pass existed.  Every call
    ///   site that supplies no buffer keeps today's behaviour, which is what makes the
    ///   rewrite safe without a per-site proof.
    ///
    /// Only the TAIL is rewritten, so the work-ref's own `Set(w, Null)` init stays on `w`
    /// and cannot null the buffer out from under the writes; any copy of it INSIDE the
    /// literal is dropped for the same reason.  `w` is left with no store of its own,
    /// which `skip_free` records.
    fn build_into_return_buffer(&mut self, l: &mut [Value], work_ref: u16, buf_var: u16) {
        let last = l.len() - 1;
        // "The caller offered a record" has to refuse BOTH spellings of absent: the null
        // store (`rec == 0`, `OpConvBoolFromRef`) and the freed slot (`store_nr == u16::MAX`,
        // `OpRefIsNull`).  A native free nulls only `store_nr` and leaves `rec` standing, so
        // a buffer variable freed and then handed on — `if … { return r }` followed by a
        // tail call — arrives as `{u16::MAX, rec != 0}`, and a `rec`-only test wrote into
        // store 65535.  `if is_null { false } else { has_rec }` is how `&&` lowers.
        let is_null = self.cl("OpRefIsNull", &[Value::Var(buf_var)]);
        let has_rec = self.cl("OpConvBoolFromRef", &[Value::Var(buf_var)]);
        let guard = v_if(is_null, Value::Boolean(false), has_rec);
        let db_nr = self.data.def_nr("OpDatabase");
        Self::guard_literal_alloc(&mut l[last], work_ref, guard, db_nr);
        Self::substitute_work_ref(&mut l[last], work_ref, buf_var);
        self.vars.set_skip_free(work_ref);
        // `@FR-R-Rebind` hands in a dense RECORD local only (`rebind_place`), never an enum.
        if crate::keys::rebind_place_enabled()
            && matches!(self.vars.tp(buf_var).base(), Type::Reference(_, _))
        {
            self.rebind_safe_literal(&mut l[last], buf_var);
        }
    }

    /// The by-value parameters whose record type is `td` — the ones a rebind site may hand
    /// in as this function's return buffer (`@FR-R-Rebind`).
    fn same_type_by_value_params(&self, td: u32) -> Vec<u16> {
        let def = self.data.def(self.context);
        def.attributes()
            .iter()
            .filter(|a| !a.hidden && a.typedef.base().heap_def_nr() == Some(td))
            .map(|a| self.vars.var(a.var_name()))
            // `@FR-F-ParamValue` — during the parse a value-struct parameter's name names its
            // shadow; the parameter is the one it stands for.
            .map(|v| match v {
                u16::MAX => v,
                v if self.vars.promoted_from(v) != u16::MAX => self.vars.promoted_from(v),
                v => v,
            })
            .filter(|&v| v != u16::MAX && self.vars.is_argument(v))
            .collect()
    }

    /// `@FR-R-Rebind`, `@FR-H-ClearRelease` — a vector field the literal leaves at its
    /// zeroing default (`log: []`, or `log: [1, 2]`, whose elements are pushed after it) is
    /// emptied with `OpClearVector` instead.  On a minted buffer the handle is still 0 and the
    /// clear does nothing; on an offered record, which a rebind site hands in, the old vector
    /// is released (the record is its store's root) and the field reads empty.  A zeroed
    /// handle would drop the old vector without releasing what its elements own.
    fn clear_vector_defaults(&mut self, bl: &mut crate::data::Block, buf_var: u16, td: u32) {
        let set_int4 = self.data.def_nr("OpSetInt4");
        let struct_tp = self.data.def(td).known_type();
        let fields: Vec<(i32, usize)> = (0..self.data.attributes(td))
            .filter(|&aid| matches!(self.data.attr_type(td, aid).base(), Type::Vector(_, _)))
            .map(|aid| {
                let name = self.data.attr_name(td, aid);
                (i32::from(self.database.position(struct_tp, &name)), aid)
            })
            .collect();
        for op in &mut bl.operators {
            let Value::Call(d, args) = op.unspan() else {
                continue;
            };
            if *d != set_int4
                || args.len() != 3
                || !matches!(args[0].unspan(), Value::Var(x) if *x == buf_var)
                || !matches!(args[2].unspan(), Value::Int(0))
            {
                continue;
            }
            let Value::Int(off) = args[1].unspan() else {
                continue;
            };
            let Some(&(_, aid)) = fields.iter().find(|(o, _)| o == off) else {
                continue;
            };
            let field = self.get_field(td, aid, Value::Var(buf_var));
            *op = self.cl("OpClearVector", &[field]);
        }
    }

    /// `@FR-R-Rebind` (U4, the extending literal) — a vector field written as the SAME field of
    /// a by-value parameter extended, `S { f: p.f + [e], … }`, is written as that field copied
    /// (`OpReplaceVector(buf.f, p.f)`) and then appended to (`OpAppendVector(buf.f, [e])` per
    /// part).  On a fresh buffer that is the concatenation it was, without the temporary
    /// vector; at a rebind site, where the buffer IS `p`'s record, the replace is the self-view
    /// replace (`@FR-H-CopySelf`) and the parts are appended in place, so `path += p` grows
    /// the path instead of copying it.  A part that reads the parameter is appended after the
    /// field is written, which the scope pass reads as a write that consults the parameter and
    /// declines at a rebind; on a fresh buffer the parameter is not written, so the part reads
    /// what it read before.  `LOFT_NO_PARAM_COPY_BUFFER=1` keeps the concatenation.
    fn split_extended_param_field(
        &self,
        bl: &mut crate::data::Block,
        buf_var: u16,
        params: &[u16],
        replace: u32,
        append: u32,
        get_field: u32,
    ) {
        if crate::keys::param_copy_buffer_off() {
            return;
        }
        let field_of = |v: &Value, var: u16| -> Option<(i32, Value)> {
            match v.unspan() {
                Value::Call(d, a)
                    if *d == get_field
                        && a.len() == 3
                        && matches!(a[0].unspan(), Value::Var(x) if *x == var) =>
                {
                    match a[1].unspan() {
                        Value::Int(off) => Some((*off, a[2].clone())),
                        _ => None,
                    }
                }
                _ => None,
            }
        };
        let mut out: Vec<Value> = Vec::with_capacity(bl.operators.len());
        for op in std::mem::take(&mut bl.operators) {
            let split = match op.unspan() {
                Value::Call(d, args) if *d == replace && args.len() == 3 => {
                    field_of(&args[0], buf_var).and_then(|(off, _)| {
                        let Value::Block(cat) = args[1].unspan() else {
                            return None;
                        };
                        let parts = Self::concat_parts(cat, append)?;
                        let (first, rest) = parts.split_first()?;
                        params
                            .iter()
                            .find(|&&p| field_of(first, p).is_some_and(|(o, _)| o == off))?;
                        let mut ops = vec![Value::Call(
                            replace,
                            vec![args[0].clone(), first.clone(), args[2].clone()],
                        )];
                        for part in rest {
                            // `[e, …]` of plain values is pushed onto the field, as `p.f += [e]`
                            // is: no store of its own to mint and free.
                            if let Some(pushes) = self.pushes_onto(part, &args[0]) {
                                ops.extend(pushes);
                                continue;
                            }
                            ops.push(Value::Call(
                                append,
                                vec![args[0].clone(), part.clone(), Value::Int(0)],
                            ));
                        }
                        Some(ops)
                    })
                }
                _ => None,
            };
            match split {
                Some(ops) => out.extend(ops),
                None => out.push(op),
            }
        }
        bl.operators = out;
    }

    /// The pushes of a vector literal of plain values (`fresh_pure_vector`), each made onto
    /// `dest` instead of the literal's own vector; `None` for any other value.
    fn pushes_onto(&self, part: &Value, dest: &Value) -> Option<Vec<Value>> {
        if !self.fresh_pure_vector(part) {
            return None;
        }
        let Value::Block(bl) = part.unspan() else {
            return None;
        };
        let mut out = Vec::new();
        for op in &bl.operators {
            if let Value::Call(d, a) = op.unspan()
                && self.data.def(*d).name().starts_with("OpPush")
                && !a.is_empty()
            {
                let mut a = a.clone();
                a[0] = dest.clone();
                out.push(Value::Call(*d, a));
            }
        }
        Some(out)
    }

    /// The parts of a concatenation block, `{ OpDatabase(w); c = w.0; OpSetInt4(w, 0, 0);
    /// OpAppendVector(c, part, 0)…; c }`, in order; `None` for any other block.
    fn concat_parts(cat: &crate::data::Block, append: u32) -> Option<Vec<Value>> {
        if cat.name != "Append Vector" {
            return None;
        }
        let ops = &cat.operators;
        let Some(Value::Var(c)) = ops.last().map(Value::unspan) else {
            return None;
        };
        let mut parts = Vec::new();
        for op in &ops[..ops.len() - 1] {
            match op.unspan() {
                Value::Call(d, a)
                    if *d == append
                        && a.len() == 3
                        && matches!(a[0].unspan(), Value::Var(x) if x == c)
                        && matches!(a[2].unspan(), Value::Int(0)) =>
                {
                    parts.push(a[1].clone());
                }
                Value::Set(x, _) if x == c => {}
                Value::Call(..) if parts.is_empty() => {}
                _ => return None,
            }
        }
        (parts.len() >= 2).then_some(parts)
    }

    /// `@FR-E-Record` — may the values of a literal built into a buffer be staged?  The rule
    /// reduces the base first, then each value in the order written; staging moves a value
    /// ahead of the base copy and of the values written before it.  Nothing can tell when
    /// every value is a plain computation (`same_read::pure_or_declared`, the guarded mint
    /// aside): a value with an effect would see, or be seen by, the reads it moved past —
    /// `St { tick: bump(s), ..s }` must copy `s` before `bump` writes it.  Otherwise nothing
    /// is staged, and the scope pass reads the unstaged read of the parameter as a write
    /// that consults it and declines the rebind site (`@FR-R-Rebind`).
    fn literal_values_are_pure(&self, bl: &crate::data::Block) -> bool {
        let is_guarded_mint = |v: &Value| {
            matches!(v.unspan(), Value::If(_, t, e)
                if matches!(t.unspan(), Value::Null) || matches!(e.unspan(), Value::Null))
        };
        bl.operators.iter().all(|op| match op.unspan() {
            Value::Var(_) => true,
            Value::Set(_, e) | Value::Return(e) => {
                crate::same_read::pure_or_declared(&self.data, e)
            }
            Value::Call(_, args) => args.iter().all(|a| {
                crate::same_read::pure_or_declared(&self.data, a) || self.fresh_pure_vector(a)
            }),
            v => is_guarded_mint(v),
        })
    }

    /// A vector literal of plain values, `[e, …]`: a store of its own, minted and filled by
    /// pushes of plain computations.  Moved past a read it cannot be seen by it, nor see it,
    /// so a literal holding one still stages (`literal_values_are_pure`).  Asked here and not
    /// in `same_read`, whose callers also merge two equal reads into one: two literals are two
    /// stores.
    fn fresh_pure_vector(&self, v: &Value) -> bool {
        let Value::Block(bl) = v.unspan() else {
            return false;
        };
        if bl.name != "Vector" {
            return false;
        }
        let Some((last, ops)) = bl.operators.split_last() else {
            return false;
        };
        matches!(last.unspan(), Value::Var(_))
            && ops.iter().all(|op| match op.unspan() {
                Value::Set(_, e) => crate::same_read::pure_or_declared(&self.data, e),
                Value::Call(d, args) => {
                    let name = self.data.def(*d).name();
                    (name == "OpDatabase"
                        || name == "OpSetInt4"
                        || name == "OpPreAllocVector"
                        || name.starts_with("OpPush"))
                        && args
                            .iter()
                            .all(|a| crate::same_read::pure_or_declared(&self.data, a))
                }
                _ => false,
            })
    }

    /// `@FR-R-Rebind` — make an exit literal built into an OFFERED buffer correct when that
    /// buffer IS a by-value parameter's record, which is what a rebind site hands in.
    ///
    /// The literal's writes then land on the record its own field expressions read, so two
    /// things change and nothing else: a vector field's `OpAppendVector` into the buffer's
    /// field becomes `OpReplaceVector`, whose runtime self-test makes `buf: d.buf` cost
    /// nothing when the two are one vector (`@FR-H-CopySelf`) and copies as the append did
    /// when they are not — and its zeroing default is dropped, because a zeroed handle is
    /// exactly what the self-test could no longer see; and a SCALAR field expression that
    /// reads such a parameter is staged into a temp before the first write, so `S { a: s.b,
    /// b: s.a }` reads both before it overwrites either (`@FR-R-InPlaceLiteral`'s staging
    /// clause, one site over).  On a fresh, a pooled or a placed buffer every rewritten op
    /// answers what it answered before.  A read the staging cannot take — a text, a
    /// reference, a vector read at ANOTHER field — is left as written, and the scope pass
    /// (`rebind_place`) reads it as a write that consults the parameter and declines the
    /// site: the parser makes the literal safe where it can, the scope pass admits only
    /// what it made safe.
    fn rebind_safe_literal(&mut self, tail: &mut Value, buf_var: u16) {
        let Some(td) = self.vars.tp(buf_var).base().heap_def_nr() else {
            return;
        };
        let params = self.same_type_by_value_params(td);
        if params.is_empty() {
            return;
        }
        let mut viewers: HashSet<u16> = HashSet::new();
        for &p in &params {
            viewers.extend(self.vars.param_record_readers(p));
        }
        let struct_tp = self.data.def(td).known_type();
        let vec_offs: HashSet<i32> = (0..self.data.attributes(td))
            .filter(|&aid| matches!(self.data.attr_type(td, aid).base(), Type::Vector(_, _)))
            .map(|aid| {
                i32::from(
                    self.database
                        .position(struct_tp, &self.data.attr_name(td, aid)),
                )
            })
            .collect();
        let append = self.data.def_nr("OpAppendVector");
        let replace = self.data.def_nr("OpReplaceVector");
        let get_field = self.data.def_nr("OpGetField");
        let set_int4 = self.data.def_nr("OpSetInt4");
        let mut node = tail;
        let bl = loop {
            match node {
                Value::Span(b) => node = &mut b.1,
                Value::Return(inner) => node = inner,
                Value::Block(bl) if bl.name == "Object" => break bl,
                _ => return,
            }
        };
        let field_off = |v: &Value| -> Option<i32> {
            match v.unspan() {
                Value::Call(d, a)
                    if *d == get_field
                        && a.len() == 3
                        && matches!(a[0].unspan(), Value::Var(x) if *x == buf_var) =>
                {
                    match a[1].unspan() {
                        Value::Int(off) => Some(*off),
                        _ => None,
                    }
                }
                _ => None,
            }
        };
        let mut replaced: HashSet<i32> = HashSet::new();
        for op in &mut bl.operators {
            if let Value::Call(d, args) = op
                && *d == append
                && args.len() == 3
                && let Some(off) = field_off(&args[0])
                && vec_offs.contains(&off)
            {
                *d = replace;
                replaced.insert(off);
            }
        }
        self.split_extended_param_field(bl, buf_var, &params, replace, append, get_field);
        bl.operators.retain(|op| {
            !matches!(op.unspan(), Value::Call(d, args) if *d == set_int4
                && args.len() == 3
                && matches!(args[0].unspan(), Value::Var(x) if *x == buf_var)
                && matches!(args[1].unspan(), Value::Int(off) if replaced.contains(off))
                && matches!(args[2].unspan(), Value::Int(0)))
        });
        self.clear_vector_defaults(bl, buf_var, td);
        if self.first_pass || !self.literal_values_are_pure(bl) {
            return;
        }
        self.stage_param_reads(&mut bl.operators, buf_var, &viewers);
    }

    /// `@FR-R-InPlaceLiteral`'s staging clause: each scalar field write of the literal whose
    /// value reads a by-value parameter of the literal's type (through one of `viewers`) gets
    /// its value staged into a temp ahead of the first write, so every field is read before any
    /// is overwritten.  A text, reference or enum field is left as written: the scope pass
    /// declines the site instead.
    fn stage_param_reads(&mut self, ops: &mut Vec<Value>, buf_var: u16, viewers: &HashSet<u16>) {
        let mut staged: Vec<Value> = Vec::new();
        for op in ops.iter_mut() {
            let Value::Call(d, args) = op else { continue };
            let name = self.data.def(*d).name();
            if !name.starts_with("OpSet")
                || matches!(name, "OpSetText" | "OpSetRef" | "OpSetDbRef" | "OpSetEnum")
                || args.len() < 3
                || !matches!(args[0].unspan(), Value::Var(x) if *x == buf_var)
            {
                continue;
            }
            let last = args.len() - 1;
            if !viewers.iter().any(|&v| args[last].reads_var(v)) {
                continue;
            }
            let tp = self.data.attr_type(*d, last);
            let n = self.vars.count();
            let stg = format!("__stg_p2_{n}");
            let tmp = self
                .vars
                .add_variable(VarName::made(&stg), &tp, &mut self.lexer);
            let val = std::mem::replace(&mut args[last], Value::Var(tmp));
            staged.push(v_set(tmp, val));
        }
        if !staged.is_empty() {
            staged.append(ops);
            *ops = staged;
        }
    }

    /// @PLN164 B2 (`@FR-R-Place`, the callee clause) — once the tail's delivery is
    /// decided: when the return buffer is still the unpromoted `__retbuf` — or a buffer only
    /// chains rename ([`Self::chain_return_buffer_var`]) — and EVERY mid-body exit is a fresh
    /// literal of its type or a chain over that buffer, each `return S { … }` builds into
    /// that buffer exactly as the tail literal does ([`Self::build_into_return_buffer`]),
    /// so the callee answers ONE store whichever exit it takes — the precondition
    /// `(R-Place)` states for handing a callee a record placed where its result will
    /// live.  Decided HERE and not at the `return`, because the tail's promotion is not
    /// known while a mid-body return is parsed: a promoted local (`o = P { … }; …; o`) IS
    /// the buffer, and a literal exit written into it beside that local handed the caller
    /// a stale ref to free (`164-adopt-first-bind` c3).  A function with any other mid-body
    /// exit keeps every per-exit store; the decline is always available.
    pub(super) fn literal_exits_into_buffer(&mut self, l: &mut [Value]) {
        if !crate::keys::value_return_enabled() || !crate::keys::literal_exit_buffer_enabled() {
            return;
        }
        let Some(buf_var) = self
            .unpromoted_return_buffer_var()
            .or_else(|| self.chain_return_buffer_var(l))
        else {
            return;
        };
        if !self.record_is_fully_written_by_a_literal(buf_var) {
            return;
        }
        let Some(td) = self.vars.tp(buf_var).base().heap_def_nr() else {
            return;
        };
        // `@FR-R-Rebind` — an exit answering a by-value parameter of the buffer's type
        // (`if b <= a { return d; }`) answers the buffer itself at a rebind site, where the
        // caller hands that parameter's record in AS the buffer, and a view of the argument
        // everywhere else, which the call site copies as it always has.  Such an exit writes
        // nothing, so it neither needs the buffer nor forbids the literal exits beside it.
        let params = self.same_type_by_value_params(td);
        let mut work_refs: Vec<u16> = Vec::new();
        let mut all_literal = true;
        // `@FR-F-Ret` — the bare tail is an exit as a `return` is: a branch tail whose every
        // arm answers a literal, a parameter or the buffer builds its literals into the buffer
        // as `if c { return s; } S { … }` does, so the three spellings of one exit answer one
        // store.  A tail of any other shape keeps the delivery it was given.
        let tail_arms = match l.last().map(Value::unspan) {
            Some(tail @ (Value::If(..) | Value::Block(_))) if !matches!(tail, Value::Block(bl) if Self::is_record_literal(bl)) =>
            {
                let mut arms = Vec::new();
                Self::exit_arms(tail, &params, buf_var, &mut arms).then_some(arms)
            }
            _ => None,
        };
        for w in tail_arms.iter().flatten() {
            if *w != buf_var
                && self.vars.is_compiler_generated(*w)
                && self.vars.tp(*w).base().heap_def_nr() == Some(td)
                && !work_refs.contains(w)
            {
                work_refs.push(*w);
            }
        }
        for op in l.iter() {
            op.walk(&mut |n| {
                if let Value::Return(inner) = n {
                    let mut arms = Vec::new();
                    if Self::exit_arms(inner, &params, buf_var, &mut arms) {
                        for w in arms {
                            if w == buf_var {
                                continue;
                            }
                            if self.vars.is_compiler_generated(w)
                                && self.vars.tp(w).base().heap_def_nr() == Some(td)
                            {
                                if !work_refs.contains(&w) {
                                    work_refs.push(w);
                                }
                            } else {
                                all_literal = false;
                            }
                        }
                        return;
                    }
                    all_literal = false;
                }
            });
        }
        if !all_literal || work_refs.is_empty() {
            if crate::keys::trace_ret_promotion() && !work_refs.is_empty() {
                eprintln!(
                    "[retpromo] literal-exits fn={} DECLINED: an exit is not a fresh literal",
                    self.data.def(self.context).name()
                );
            }
            return;
        }
        for op in l.iter_mut() {
            Self::for_each_return_mut(op, &mut |ret| {
                self.build_exit_arms(ret, &work_refs, buf_var);
            });
        }
        if tail_arms.is_some()
            && let Some(tail) = l.last_mut()
        {
            self.build_exit_arms(tail, &work_refs, buf_var);
        }
        if crate::keys::trace_ret_promotion() {
            eprintln!(
                "[retpromo] literal-exits fn={} {} mid-body exit(s) built into `{}`",
                self.data.def(self.context).name(),
                work_refs.len(),
                self.vars.name(buf_var)
            );
        }
    }

    /// The work refs of an exit's literal arms, when every arm answers one store the caller
    /// can be handed: a fresh literal of the buffer's type (`return if c { Add { … } } else {
    /// Mul { … } }`, each arm ONE literal, built into the buffer as a lone literal exit is), a
    /// chain over the buffer (it answers what its callee wrote there), or a by-value parameter of the buffer's type (`@FR-R-Rebind`: at a rebind site the caller
    /// hands that parameter's record in AS the buffer, elsewhere it is a view of the argument
    /// the call site copies; such an arm writes nothing, so it neither needs the buffer nor
    /// forbids the literal arms beside it).  An arm that leaves through a `return` of its own
    /// is that exit's to judge.  `false` when some arm answers anything else: a local, a
    /// call, a projection — each a store of its own, which the decline leaves where it is.
    fn exit_arms(inner: &Value, params: &[u16], buf_var: u16, out: &mut Vec<u16>) -> bool {
        if let Some(w) = Self::tail_fresh_object_workref(inner) {
            out.push(w);
            return true;
        }
        if Self::returns_through_chain(inner, buf_var) {
            return true;
        }
        match inner.unspan() {
            Value::Var(v) => crate::keys::rebind_place_enabled() && params.contains(v),
            Value::Return(r) => Self::exit_arms(r, params, buf_var, out),
            Value::If(_, t, e) => {
                Self::exit_arms(t, params, buf_var, out) && Self::exit_arms(e, params, buf_var, out)
            }
            Value::Block(bl) if !Self::is_record_literal(bl) => bl
                .operators
                .last()
                .is_some_and(|x| Self::exit_arms(x, params, buf_var, out)),
            _ => false,
        }
    }

    /// Build every literal arm of an admitted exit (`exit_arms`) into `buf_var`.
    fn build_exit_arms(&mut self, v: &mut Value, work_refs: &[u16], buf_var: u16) {
        if let Some(w) = Self::tail_fresh_object_workref(v) {
            if work_refs.contains(&w) {
                self.build_into_return_buffer(std::slice::from_mut(v), w, buf_var);
            }
            return;
        }
        match v.unspan_mut() {
            Value::Return(inner) => self.build_exit_arms(inner, work_refs, buf_var),
            Value::If(_, t, e) => {
                self.build_exit_arms(t, work_refs, buf_var);
                self.build_exit_arms(e, work_refs, buf_var);
            }
            Value::Block(bl) if !Self::is_record_literal(bl) => {
                if let Some(last) = bl.operators.last_mut() {
                    self.build_exit_arms(last, work_refs, buf_var);
                }
            }
            _ => {}
        }
    }

    /// @PLN164 B2 unit 1 over a CHAIN (`@FR-R-Place`'s callee clause) — the buffer a chain
    /// exit renamed.
    ///
    /// `return no_mk()` hands this function's buffer to `no_mk` and renames it after the
    /// chain's work ref (`__ref_N`), so [`Self::unpromoted_return_buffer_var`] finds no
    /// `__retbuf`; the variable is still the buffer the caller handed, and every chain exit
    /// answers what its callee wrote into it.  Accepted only when nothing but a chain block
    /// names the variable: a chain always returns, so a literal exit writing the buffer never
    /// follows a chain on any path and meets exactly what the caller handed.  A promoted
    /// named local is not compiler-generated and never reaches here, and an inline container
    /// (`__ref_p2_N`) is not a return buffer.
    fn chain_return_buffer_var(&self, l: &[Value]) -> Option<u16> {
        if self.data.def_type(self.context) != DefType::Function
            || self.data.def(self.context).name().contains("__lambda")
        {
            return None;
        }
        let def = self.data.def(self.context);
        let a_idx = def.hidden_return_buffer_attr()?;
        let name = def.attributes()[a_idx].label();
        if !name.starts_with("__ref_") || name.starts_with("__ref_p2_") {
            return None;
        }
        let buf_def = def.attributes()[a_idx].typedef.heap_def_nr()?;
        if def.returned().base().heap_def_nr() != Some(buf_def) {
            return None;
        }
        let v = self.vars.var(VarName::made(name));
        let (tail, body) = l.split_last()?;
        (v != u16::MAX
            && self.vars.is_argument(v)
            && self.vars.is_compiler_generated(v)
            && !body.iter().any(|op| Self::names_outside_a_chain(op, v))
            && (!Self::names_outside_a_chain(tail, v) || Self::tail_hands_on(tail, v)))
        .then_some(v)
    }

    /// Is the body's TAIL a call handed `v` as its buffer — the chain a tail keeps in its
    /// bare NRVO form (`fn outer2(…) -> Mk { if … { return Mk { … } } outer(…) }`), behind
    /// any argument lifts?  `v` is compiler-generated, so a bare `Var(v)` argument can only
    /// be the hidden buffer; every other argument must not name it.
    fn tail_hands_on(tail: &Value, v: u16) -> bool {
        match tail.unspan() {
            Value::Insert(ops) => ops.split_last().is_some_and(|(last, lifts)| {
                !lifts.iter().any(|o| Self::names_outside_a_chain(o, v))
                    && Self::tail_hands_on(last, v)
            }),
            Value::Call(_, args) => {
                let is_v = |a: &Value| matches!(a.unspan(), Value::Var(x) if *x == v);
                args.iter().any(is_v)
                    && args
                        .iter()
                        .all(|a| is_v(a) || !Self::names_outside_a_chain(a, v))
            }
            _ => false,
        }
    }

    /// Does `op` name `v` anywhere but inside a `one_buffer_chain` block?  Every variant that
    /// carries a variable NUMBER outside a `Var` node is asked by name — a missed one would
    /// answer "no" for a buffer something else writes — and the rest descend.
    fn names_outside_a_chain(op: &Value, v: u16) -> bool {
        match op {
            Value::Span(b) => Self::names_outside_a_chain(&b.1, v),
            Value::Block(bl) if bl.name == "one_buffer_chain" => false,
            Value::Var(x) | Value::TupleGet(x, _) | Value::CallRef(x, _) if *x == v => true,
            Value::Set(x, _) | Value::TuplePut(x, _, _) | Value::Iter(x, _, _, _) if *x == v => {
                true
            }
            _ => {
                let mut found = false;
                op.for_each_child(&mut |c| found = found || Self::names_outside_a_chain(c, v));
                found
            }
        }
    }

    /// Does `v` leave the function through a `return` on every path — a `return`, a branch
    /// both of whose arms leave (`if c { return s; } else { return S { … }; }`), or a block one
    /// of whose statements leaves (what follows it, the `null` an arm closes on, never runs)?
    /// A body whose last statement does is a body with no tail value: every exit is a `return`.
    pub(super) fn leaves_on_every_path(v: &Value) -> bool {
        match v.unspan() {
            Value::Return(_) => true,
            Value::If(_, t, e) => Self::leaves_on_every_path(t) && Self::leaves_on_every_path(e),
            Value::Block(bl) if !Self::is_record_literal(bl) => {
                bl.operators.iter().any(Self::leaves_on_every_path)
            }
            _ => false,
        }
    }

    /// Does this return hand back `v` through a chain — a `one_buffer_chain` block over it,
    /// possibly behind an `Insert` of argument lifts?
    fn returns_through_chain(inner: &Value, v: u16) -> bool {
        match inner.unspan() {
            Value::Block(bl) if bl.name == "one_buffer_chain" => {
                matches!(bl.operators.last().map(Value::unspan), Some(Value::Var(x)) if *x == v)
            }
            Value::Insert(ops) => ops
                .last()
                .is_some_and(|o| Self::returns_through_chain(o, v)),
            _ => false,
        }
    }

    /// Every `Return` node under `v`, outermost first; a return's own body is not
    /// descended (a literal exit has no return inside it).
    fn for_each_return_mut<F: FnMut(&mut Value)>(v: &mut Value, f: &mut F) {
        if matches!(v.unspan(), Value::Return(_)) {
            f(v);
            return;
        }
        v.for_each_child_mut(&mut |c| Self::for_each_return_mut(c, f));
    }

    /// A block a record literal built: a struct's or a data variant's `"Object"`, or a unit
    /// variant's `"EnumUnitLit"` — each mints its own work-ref and closes on it.
    fn is_record_literal(bl: &crate::data::Block) -> bool {
        bl.name == "Object" || bl.name == "EnumUnitLit"
    }

    /// @PLN157 § V — in the tail's literal block, drop the work-ref's null init and put
    /// its `OpDatabase` behind `guard` (true = the caller already supplied a record).
    fn guard_literal_alloc(tail: &mut Value, work_ref: u16, guard: Value, db_nr: u32) {
        let mut node = tail;
        loop {
            match node {
                Value::Span(b) => node = &mut b.1,
                Value::Return(inner) => node = inner,
                Value::Block(bl) if Self::is_record_literal(bl) => {
                    bl.operators.retain(
                        |op| !matches!(op, Value::Set(s, v) if *s == work_ref && **v == Value::Null),
                    );
                    for op in &mut bl.operators {
                        if matches!(op, Value::Call(d, args) if *d == db_nr
                            && matches!(args.first(), Some(Value::Var(v)) if *v == work_ref))
                        {
                            let alloc = std::mem::replace(op, Value::Null);
                            *op = v_if(guard, Value::Null, alloc);
                            return;
                        }
                    }
                    return;
                }
                _ => return,
            }
        }
    }

    /// @PLN85 D-own-1 — emit the mechanism the Reference selector chose. The tail of
    /// `l` is rewritten in place; mirrors `dispatch_vector_delivery`.
    pub(super) fn dispatch_reference_delivery(
        &mut self,
        delivery: RefDelivery,
        td: u32,
        l: &mut [Value],
    ) {
        match delivery {
            RefDelivery::Rename(ws) => {
                self.ref_return(&ws, l, RetSite::BlockTail);
                self.nrvo_collapse_tail_set(l, &ws);
            }
            RefDelivery::MaterializeView => {
                let last = l.len() - 1;
                let w = self.materialize_view_return(td, &mut l[last]);
                self.ref_return(&[w], l, RetSite::BlockTail);
                self.nrvo_collapse_tail_set(l, &[w]);
            }
            RefDelivery::ForwardCopy => self.emit_forward_copy_ref_409(td, l),
            RefDelivery::BuildIntoBuffer { work_ref, buf_var } => {
                self.build_into_return_buffer(l, work_ref, buf_var);
            }
            RefDelivery::AsIs => {}
        }
    }

    /// #409 — a `#native`/`#rust` callee delivers its OWN store and never writes
    /// the `__retbuf` it was handed; leaving the forward returns that foreign
    /// value with `__retbuf` empty, so the caller's later in-place `+=` rebuilds
    /// the empty buffer and drops the data. Mint a fresh `__fwd` local, run the
    /// call into it, then COPY into `__retbuf` (clear + element-append) — the
    /// shape a hand-written `r = native(); r` produces. Finalize the return-type
    /// dep to `{__retbuf}` so a caller binds its result var to the buffer it
    /// passed (else the signature stays bare-vector and `+=` drops data). A no-op
    /// #409 for a `Type::Reference` return — the record twin of
    /// [`Self::emit_forward_copy_409`].
    ///
    /// The tail forwards a store the callee allocated itself, so bind it to a fresh
    /// `__fwd` local and copy the RECORD into `__retbuf`; `__fwd` is an ordinary
    /// owned local, so the normal scope sweep frees the forwarded store rather than
    /// orphaning it. Finalise `returned` to `{__retbuf}` so a caller reads its result
    /// out of the buffer it passed.
    ///
    /// A no-op when there is no buffer, no work-var, or no tail — the caller's
    /// `AsIs` behaviour, which is what a fn with no heap-return ABI wants anyway.
    fn emit_forward_copy_ref_409(&mut self, td: u32, l: &mut [Value]) {
        let Some((buf_attr, buf_var)) = self.return_buffer() else {
            return;
        };
        let fwd = self.create_var(VarName::made("__fwd"), &Type::Reference(td, Deps::none()));
        if fwd == u16::MAX {
            return;
        }
        let Some(last) = l.last_mut() else {
            return;
        };
        let orig = std::mem::replace(last, Value::Null);
        // `materialize_return_into` emits the proven copy-into-a-destination shape
        // (`dest = null; OpDatabase(dest, kt); OpCopyRecord(src, dest, kt); dest`),
        // the same one `ref_return`'s copy leg uses to fill the buffer from a named
        // local. Here the source is the `__fwd` we just bound.
        let mut copy_tail = Value::Var(fwd);
        self.materialize_return_into(td, &mut copy_tail, buf_var);
        l[l.len() - 1] = crate::data::v_block(
            vec![crate::data::v_set(fwd, orig), copy_tail],
            Type::Reference(td, Deps::frame1(buf_var)),
            "fwd_copy_409_ref",
        );
        self.set_delivered_reference_return(td, buf_attr);
    }

    /// The signature of a function whose record answer is delivered through its return
    /// buffer on every path: the deps belong to the storage and the kind and the `?` to the
    /// value, so the result is the buffer and stays the struct-enum or the nullable the
    /// signature declared (`set_delivered_vector_return` says the same of a vector).
    fn set_delivered_reference_return(&mut self, td: u32, buf_attr: u16) {
        let dep = Deps::attrs(vec![buf_attr]);
        let declared = self.data.def(self.context).returned();
        let delivered = match declared.base() {
            Type::Enum(e, true, _) => Type::Enum(*e, true, dep),
            _ => Type::Reference(td, dep),
        };
        self.data.definitions[self.context as usize].returned = if declared.ret_promo_peels() {
            Type::optional(delivered)
        } else {
            delivered
        };
    }

    /// when there is no buffer, no work-var, or no tail.
    fn emit_forward_copy_409(&mut self, elm: &Type, l: &mut [Value]) {
        let elm_ty = elm.clone();
        let Some((buf_attr, buf_var)) = self.return_buffer() else {
            return;
        };
        if let Some(Value::Block(bl)) = l.last_mut().map(Value::unspan_mut)
            && Self::is_written_block(bl)
        {
            self.emit_forward_copy_409(elm, &mut bl.operators);
            bl.result = Type::Vector(Box::new(elm_ty.clone()), Deps::frame1(buf_var));
            let tail = l.len() - 1;
            self.deliver_mid_vector_returns(&elm_ty, &mut l[..tail], buf_var);
            return;
        }
        // An arm that leaves delivers through a `__fwd` of its own, inside this tail: the tail's then
        // takes another name, or that exit would leave the arm's list in it, unreleased.
        let fwd_tp = Type::Vector(Box::new(elm_ty.clone()), Deps::none());
        let leaves = l
            .last()
            .is_some_and(|t| t.any_node(&mut |n| matches!(n, Value::Return(_))));
        let fwd = if leaves {
            self.create_unique("__fwd", &fwd_tp)
        } else {
            self.create_var(VarName::made("__fwd"), &fwd_tp)
        };
        if fwd == u16::MAX {
            return;
        }
        // A buffer-bound function delivers at EVERY return (`returned_uses_buffer`): an
        // early `return own` beside this tail, `own` a view of a lifted call's record, was
        // handed back raw while the frame freed that record (loft#2443).  So does one in an arm of
        // the tail itself (`if c { return g(1); } else { g(2) }`, loft#3554).
        self.deliver_mid_vector_returns(&elm_ty, l, buf_var);
        let fill = self.fill_buffer_from(buf_var, fwd, &elm_ty);
        let Some(last) = l.last_mut() else {
            return;
        };
        let orig = std::mem::replace(last, Value::Null);
        let mut ops = vec![crate::data::v_set(fwd, orig)];
        ops.extend(fill);
        ops.push(Value::Var(buf_var));
        *last = crate::data::v_block(
            ops,
            Type::Vector(Box::new(elm_ty.clone()), Deps::frame1(buf_var)),
            "fwd_copy_409",
        );
        self.set_delivered_vector_return(elm_ty, buf_attr);
    }

    /// The ops that fill the vector return buffer `buf` from `fwd`, a store a forwarded call
    /// answered.  `@FR-N-Road` — a function answering `vector<T>?` keeps a null answer null:
    /// the buffer is REPLACED (`Stores::vector_replace`, which marks it absent for an absent
    /// source), never cleared and adopted, which reads an absent source as no elements.
    /// Every other buffer is cleared and adopts, which VIEWS a foreign answer and copies an
    /// owned one (@PLN174 F5).
    pub(super) fn fill_buffer_from(&mut self, buf: u16, fwd: u16, elm: &Type) -> Vec<Value> {
        let rec_tp = self.append_elem_tp(elm);
        let args = [Value::Var(buf), Value::Var(fwd), Value::Int(rec_tp)];
        if matches!(self.data.def(self.context).returned(), Type::Optional(_)) {
            return vec![self.cl("OpReplaceVector", &args)];
        }
        vec![
            self.cl("OpClearVector", &[Value::Var(buf)]),
            self.cl("OpAdoptVector", &args),
        ]
    }

    /// Does `Set(w, rhs)` bind the return buffer `buf` to a store the call MINTS?  Never a
    /// projection (`OpGet…` answers a view into a store that already exists) and never a native's
    /// value read out of the buffer itself, which clearing the buffer would empty before the adopt.
    ///
    /// A loft function mints it too where it forwards such a call, whatever buffer it is handed,
    /// and where it takes no buffer, as an instance of a generic does (loft#3360).  The first pass
    /// gave the local the buffer all the same where it could not see that: the callee is declared
    /// below, or is a generic.
    fn mints_into_buffer(&self, buf: u16, w: u16, rhs: &Value) -> bool {
        if w != buf {
            return false;
        }
        let Value::Call(d, _) = rhs.unspan() else {
            return false;
        };
        let def = self.data.def(*d);
        if self.data.loft_defined(*d) {
            let handed = def.hidden_return_buffer_attr();
            return matches!(def.returned().base(), Type::Vector(_, _))
                && !def.returns_borrowed_view()
                && (handed.is_none() || self.callee_forwards_foreign_store(*d));
        }
        Self::tail_forwards_own_store(rhs, &self.data)
            && !def.name().starts_with("OpGet")
            && !rhs.reads_var(buf)
    }

    /// `@FR-O-Buffer` — a vector return buffer BOUND to a call that delivers its own store
    /// (#409's forwarder, `o = text as vector<R>` with `o` promoted onto the buffer) is
    /// filled, not rebound: the call runs into a `__fwd` local and its elements are adopted
    /// into the buffer, the shape [`Self::emit_forward_copy_409`] gives the tail spelling of
    /// the same call.  Rebound, the buffer var named the forwarder's store, which the
    /// function returned while the caller released only the buffer it passed.
    pub(crate) fn fill_buffer_bound_to_forwarder(&mut self, body: &mut Value) {
        if self.first_pass {
            return;
        }
        let Some((_, buf_var)) = self.return_buffer() else {
            return;
        };
        let Type::Vector(elm, _) = self.vars.tp(buf_var).base().clone() else {
            return;
        };
        let bound = body.any_node(
            &mut |n| matches!(n, Value::Set(w, rhs) if self.mints_into_buffer(buf_var, *w, rhs)),
        );
        if !bound {
            return;
        }
        let fwd = self.create_var(
            VarName::made("__fwd"),
            &Type::Vector(elm.clone(), Deps::none()),
        );
        if fwd == u16::MAX {
            return;
        }
        let fill = self.fill_buffer_from(buf_var, fwd, &elm);
        body.map_nodes(&mut |n| {
            if let Value::Set(w, rhs) = n
                && self.mints_into_buffer(buf_var, *w, rhs)
            {
                let call = std::mem::replace(rhs.as_mut(), Value::Null);
                let mut ops = vec![crate::data::v_set(fwd, call)];
                ops.extend(fill.iter().cloned());
                *n = crate::data::v_block(ops, Type::Void, "fwd_bind_409");
            }
        });
    }

    /// `@FR-O-Buffer`, `@FR-F-Ret` — a function that is handed a return buffer answers it on
    /// every exit.  An exit that hands on a list of its own — a native's, one of a call that
    /// takes no buffer or of a function value, as the tail, behind `return`, behind `!` or in an
    /// arm — is bound to a local the scope frees and copied in.  Handed on as it stood, each
    /// place that takes the answer had to know that the buffer was left alone (loft#3540).
    /// `LOFT_NO_MID_FORWARD_DELIVERY=1` hands the call's list on.
    pub(crate) fn fill_buffer_at_exits(&mut self, body: &mut Value) {
        let Some((buf_attr, buf)) = self.return_buffer() else {
            return;
        };
        let def = self.data.def(self.context);
        let Type::Vector(elm, _) = def.returned().base().clone() else {
            return;
        };
        if def.def_type == crate::data::DefType::Generic
            || crate::env_once!(std::env::var_os("LOFT_NO_MID_FORWARD_DELIVERY").is_some())
        {
            return;
        }
        let mut filled = false;
        body.map_nodes(&mut |n| {
            if let Value::Return(inner) = n {
                filled |= self.fill_exit(inner, buf, &elm);
            }
        });
        if let Value::Block(bl) = body
            && let Some(last) = bl.operators.last_mut()
            && !matches!(last.unspan(), Value::Return(_))
            && self.fill_exit(last, buf, &elm)
        {
            filled = true;
            if !self.first_pass {
                bl.result = Self::answers_buffer_type(&bl.result, &elm, buf);
            }
        }
        let ret = self.data.def(self.context).returned();
        if filled && ret.depend().is_empty() {
            self.set_delivered_vector_return(*elm, buf_attr);
        }
    }

    fn list_of(elm: &Type, deps: Deps) -> Type {
        Type::Vector(Box::new(elm.clone()), deps)
    }

    fn answers_buffer_type(had: &Type, elm: &Type, buf: u16) -> Type {
        let own = Self::list_of(elm, Deps::frame1(buf));
        if had.peel_optional().1 {
            Type::optional(own)
        } else {
            own
        }
    }

    /// Does the call `v` answer a list of its own, which is not the buffer?
    fn answers_beside_buffer(&self, v: &Value) -> bool {
        if self.is_null_value(v) {
            return false;
        }
        // A native registered under its own name (`keys`) has no text that says so.
        let by_name = if let Value::Call(d, _) = v.unspan() {
            let def = self.data.def(*d);
            let def_body = self.data.body(*d);
            !def.name.starts_with("Op")
                && def.loft_named()
                && *def_body.code() == Value::Null
                && def.hidden_return_buffer_attr().is_none()
                && matches!(def.returned().base(), Type::Vector(_, deps) if deps.is_empty())
        } else {
            false
        };
        by_name
            || Self::call_answers_own_store(v, &self.data, true)
            || self.calls_without_a_buffer(v)
            || self.tail_calls_through_a_value(v)
    }

    /// The exit `v` answered into the buffer, through the arms and blocks it ends in.  Says
    /// whether there was one; the first pass, whose code is not kept, leaves `v` as it is.
    fn fill_exit(&mut self, v: &mut Value, buf: u16, elm: &Type) -> bool {
        if !matches!(v, Value::Span(_)) && self.answers_beside_buffer(v) {
            if !self.first_pass {
                let fwd = self.create_unique("__fwd", &Self::list_of(elm, Deps::none()));
                self.vars.defined(fwd);
                let call = std::mem::replace(v, Value::Null);
                let mut ops = vec![crate::data::v_set(fwd, call)];
                ops.extend(self.fill_buffer_from(buf, fwd, elm));
                ops.push(Value::Var(buf));
                let tp = Self::list_of(elm, Deps::frame1(buf));
                *v = crate::data::v_block(ops, tp, "fwd_copy_exit");
            }
            return true;
        }
        match v {
            Value::Span(b) => self.fill_exit(&mut b.1, buf, elm),
            Value::If(_, t, f) => {
                let then = self.fill_exit(t, buf, elm);
                self.fill_exit(f, buf, elm) || then
            }
            Value::Insert(ops) => ops
                .last_mut()
                .is_some_and(|last| self.fill_exit(last, buf, elm)),
            Value::Block(bl) => {
                // `read_bytes(p)!`: the name the test reads holds the call's list.
                let held = match bl.operators.last().map(Value::unspan) {
                    Some(Value::Var(h)) if bl.name == "ncr" && *h != buf => Some(*h),
                    _ => None,
                };
                let filled = if let Some(h) = held {
                    let own = bl.operators.iter().any(|o| {
                        matches!(o.unspan(), Value::Set(w, rhs)
                            if *w == h && self.answers_beside_buffer(rhs))
                    });
                    if own && !self.first_pass {
                        let mut ops = self.fill_buffer_from(buf, h, elm);
                        ops.push(Value::Var(buf));
                        if let Some(last) = bl.operators.last_mut() {
                            *last = Value::Insert(ops);
                        }
                    }
                    own
                } else {
                    bl.operators
                        .last_mut()
                        .is_some_and(|last| self.fill_exit(last, buf, elm))
                };
                if filled && !self.first_pass {
                    bl.result = Self::answers_buffer_type(&bl.result, elm, buf);
                }
                filled
            }
            _ => false,
        }
    }
}

/// `LOFT_NO_SLICE_TAIL_DELIVERY=1` (loft#2998): a tail that is a slice or a file read hands back
/// the store it built, and the function's return buffer goes unused.
pub(super) fn slice_tail_delivery_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_SLICE_TAIL_DELIVERY").is_some())
}
