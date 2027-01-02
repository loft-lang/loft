// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! The `return` statement and what a function's returned local becomes: a hidden return buffer, a
//! borrow of a parameter, or a store of its own.

use super::control::tail_has_tuple_leaf;
use super::{DefType, Level, Parser, Type, Value, diagnostic_format};
use crate::data::Attribute;
use crate::data::Deps;
use crate::data::IntegerSpec;
use crate::variables::VarName;
use std::collections::HashMap;

/// Which kind of return site `ref_return` is processing: a BODY-TAIL
/// site may NRVO-rename a local into the buffer attr (the local IS the
/// buffer for the whole fn), while a MID-BODY `return` is one site
/// among several — its named locals must never become arguments (the
/// 01b breakage), and its bare-call value needs the explicit
/// `Set + Var` shape or native loses it to the `Return(Null)`
/// fall-through (#356).
#[derive(Debug, PartialEq, Clone, Copy)]
pub(crate) enum RetSite {
    BlockTail,
    MidReturn,
}

/// @PLN85 D-own-1 slice 3 — the per-var verdict of `ref_return`'s NRVO /
/// promotion ladder (see `classify_ret_promotion`).  One variant per rule; the
/// apply loop in `ref_return` carries only the emission mechanics.
#[derive(Debug)]
enum RetPromotion {
    /// Already DELIVERED into a separate `__retbuf` by the jo_arm pre-pass
    /// (@PLN85 match_return) — a local now, not the return; promoting it would
    /// re-alias the buffer onto the binding var.
    SkipDelivered,
    /// Plan-57 reassigned local, and the #355 named-local fall-through does not
    /// apply — never NRVO-promoted (each fresh literal would build INTO the
    /// buffer; the second would append, not replace).
    SkipReassigned,
    /// Name already an attribute — merge its index into the return deps.
    /// `chain_site` = the #356 mid-body bare-call site must have its value made
    /// explicit each pass (native loses it to the Return(Null) fall-through
    /// once argument lifting decomposes the call).
    MergeAttr { a: u16, chain_site: bool },
    /// Transitively-reached (#306) — dep merge only, never promote: hidden-ref
    /// promotion would change the call ABI for locals the NRVO machinery
    /// cannot host (e.g. a call-result vector).
    MergeOnly,
    /// loft#1182 — a CAPTURED closure variable, read out of the closure record: never
    /// promoted, which is what [`TextDep::SkipCaptured`] has said about the text half all
    /// along.  There is no store to place — the capture belongs to the frame that made it —
    /// so growing a buffer for it declares a delivery the body then ignores, and
    /// `--native`'s dispatch keeps that buffer because the candidate's return deps name it.
    SkipCaptured,
    /// An inner work ref that is not — and is not ADOPTED by (cluster I-d) —
    /// the site's value: stays a plain local; the outer call deep-copies its
    /// record into the destination before scope exit frees it.  Sentinel sweep
    /// 2026-07-03: 0 firings suite-wide (a non-site-value work ref only ever
    /// arrives transitively) — unreachable-suspected, kept as the guard.
    SkipInnerRef,
    /// @PLAN59/H1 NRVO — rename the signature-time `__retbuf` ATTR to this
    /// local's name (the attr↔var coupling is by name, probe C3) and retire
    /// the placeholder argument var (same last frame slot by var-number order,
    /// probe C6).  `chain_site` as in `MergeAttr` (#356).
    Rename { buf_attr: usize, chain_site: bool },
    /// ONE-BUFFER invariant (stability roadmap #1): a plain fn's arity is
    /// FIXED at signature parse — the site BINDS to the one existing buffer.
    /// `substitute` — a parser-minted work ref (referenced only at its own
    /// return site) is substituted BY the buffer var so the call writes
    /// directly into the caller's buffer (return paths are mutually
    /// exclusive); a named local (readable by sibling return sites —
    /// substitution could alias the buffer into another site's argument list)
    /// keeps its own store and is deep-copied into the buffer at the return.
    Bind {
        buf_attr: u16,
        buf_var: u16,
        substitute: bool,
    },
    /// loft#1078 — this candidate is one arm of a runtime JOIN whose OTHER arm was
    /// already renamed onto the return buffer, so the tail READS the buffer.  `Bind`'s
    /// copy leg would emit `OpDatabase(buf); OpCopyRecord(<tail reading buf>, buf)` —
    /// the re-mint destroys the very store the copy is about to read, and the renamed
    /// arm answers a zeroed record (`if c { u } else { w }` gave `0` for `u` on both
    /// backends, and a three-arm `match` broke only its first arm).  Stay a plain
    /// local instead: the join delivers one store, and the multi-source
    /// `OpFreeRefIfDistinct` leg in `scopes::free_vars` frees the losers — the same
    /// lowering the single-named-local shape already uses and which loft#1078's own
    /// leak fix proved out.
    SkipJoinArm,
    /// `@FR-F-Ret` — a lambda's tail names a local that may not be the buffer (a nullable one,
    /// `@FR-N-Shape`, or one of another shape than the result) while the lambda has no buffer yet:
    /// growing would make that local the buffer argument.  Nothing is emitted; the
    /// between-passes sweep reserves `__retbuf` and pass 2 BINDS the local into it.
    AwaitReservedBuffer,
    /// Vector / struct-Enum returns on LAMBDAS still grow the arity in place:
    /// a lambda is defined at its literal site and invoked via CallRef, so no
    /// earlier caller can hold a short arg list.  PASS-1 growth on a plain fn
    /// is sound (pass 2 re-parses every caller against the final arity);
    /// PASS-2 growth on a plain fn must never happen (asserted at the apply).
    Grow,
}

/// Shared per-return-site context for `classify_ret_promotion`.
struct RetPromoCtx<'a> {
    site: RetSite,
    ret: &'a Type,
    /// The ref carrying THE SITE'S VALUE (a tail call's buffer arg / a plain
    /// Var tail).  Only this ref may bind to the fn's one return buffer; an
    /// INNER call's work ref (`return wrap(mk(x))` carries two) must stay a
    /// plain local — binding both would alias the outer call's destination
    /// with its own argument.
    site_value: Option<u16>,
    /// The buffers the body hands to a call whose callee the body sweep has not read
    /// (`Parser::body_unread`): none is renamed onto the return buffer on pass 1.
    unread_call_buffers: &'a std::collections::HashSet<u16>,
    is_plain_fn: bool,
    newrecord_nr: u32,
    jo_arm_skip: &'a std::collections::HashSet<u16>,
}

impl Parser {
    /// The fn's ONE hidden return buffer: the first hidden heap-typed
    /// attribute of the current context, as `(attr index, bound var)`.
    /// After the first promotion the attr carries the promoted local's
    /// name (the attr↔var coupling is by name), so the var is looked up
    /// through the attr's CURRENT name.  Returns None when the context
    /// has no hidden heap attr or its var is not in this fn's table, and outside any function: a
    /// parameter's default is read before the function it belongs to is recorded.
    pub(crate) fn return_buffer(&self) -> Option<(u16, u16)> {
        if self.context == u32::MAX {
            return None;
        }
        let def = self.data.def(self.context);
        let a_idx = def.hidden_return_buffer_attr()?;
        let a = &def.attributes()[a_idx];
        let v = self.vars.var(a.var_name());
        if v == u16::MAX {
            return None;
        }
        #[allow(clippy::cast_possible_truncation)]
        Some((a_idx as u16, v))
    }

    /// Plan-57: the count of DISTINCT element-temps (`Set(_elm_k,
    /// OpNewRecord(v, …))`) allocated as CHILDREN of `v`.  Visible on the FIRST
    /// pass (where promotion happens), unlike the later `OpPreAllocVector` form.
    ///
    /// Read it as what it measures — child allocations — not as "how often `v`
    /// was reassigned".  A rebind (`r = S{…}; r = S{…}`) lowers to
    /// `OpDatabase(r, …)` and is invisible here; what the count actually sees is
    /// a fresh vector literal (one temp per element) AND an ordinary append
    /// (`v.items += [x]`), which is why `classify_ret_promotion` reads ≥2 as
    /// "reassigned" only for a LOCAL still awaiting a placement decision, and
    /// carves out the vector body-tail that legitimately appends twice.
    fn child_allocs(body: &[Value], v: u16, nr: u32) -> usize {
        fn collect(node: &Value, v: u16, nr: u32, temps: &mut std::collections::HashSet<u16>) {
            if let Value::Set(w, val) = node
                && let Value::Call(op, args) = val.unspan()
                && *op == nr
                && matches!(args.first().map(Value::unspan), Some(Value::Var(s)) if *s == v)
            {
                temps.insert(*w);
            }
            match node {
                Value::Set(_, val) => collect(val, v, nr, temps),
                Value::Call(_, args)
                | Value::Insert(args)
                | Value::Tuple(args)
                | Value::Parallel(args) => {
                    for a in args {
                        collect(a, v, nr, temps);
                    }
                }
                Value::Block(bl) | Value::Loop(bl) => {
                    for o in &bl.operators {
                        collect(o, v, nr, temps);
                    }
                }
                Value::If(c, t, e) => {
                    collect(c, v, nr, temps);
                    collect(t, v, nr, temps);
                    collect(e, v, nr, temps);
                }
                Value::Iter(_, c, n, e) => {
                    collect(c, v, nr, temps);
                    collect(n, v, nr, temps);
                    collect(e, v, nr, temps);
                }
                Value::Return(x) | Value::Drop(x) | Value::Yield(x) => {
                    collect(x, v, nr, temps);
                }
                Value::Span(b) => collect(&b.1, v, nr, temps),
                _ => {}
            }
        }
        let mut temps = std::collections::HashSet::new();
        for o in body {
            collect(o, v, nr, &mut temps);
        }
        temps.len()
    }

    /// A1b (@PLN90 W1) — the return tail is a buffer-ABI CALL that borrows a
    /// TEMPORARY subject the fn constructs: `g(Filled{..})` where `g` returns a
    /// vector via a hidden buffer, and a VISIBLE heap param's arg is an inline
    /// construct (NOT a bare `Var` — a struct/enum/vector literal, a local freed at
    /// scope exit). Renamed onto `__retbuf` the borrowed view dangles once the temp
    /// is freed (`cell-escape-temp` UAF). Robust across both parse passes: the
    /// construct is a pre-lowered expression in pass 1 and an `Object` block in pass
    /// 2 — neither a `Var`, whereas the safe `g(c)` param arg IS a `Var` in both.
    fn tail_call_borrows_temp_subject(&self, body: &[Value]) -> bool {
        let Some(last) = body.last() else {
            return false;
        };
        if Self::collect_hidden_ref_args(last, &self.data).is_empty() {
            return false;
        }
        let mut node = last.unspan();
        loop {
            match node {
                Value::Block(bl) => match bl.operators.last() {
                    Some(x) => node = x.unspan(),
                    None => return false,
                },
                Value::Insert(ops) => match ops.last() {
                    Some(x) => node = x.unspan(),
                    None => return false,
                },
                Value::Return(inner) => node = inner.unspan(),
                _ => break,
            }
        }
        let Value::Call(d_nr, args) = node else {
            return false;
        };
        let callee = self.data.def(*d_nr);
        if !matches!(callee.returned(), Type::Vector(_, _)) {
            return false;
        }
        let attrs = callee.attributes();
        args.iter().enumerate().any(|(i, a)| {
            attrs.get(i).is_some_and(|at| {
                !at.hidden
                    && matches!(
                        at.typedef,
                        Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
                    )
            }) && !matches!(a.unspan(), Value::Var(_))
        })
    }

    /// @PLN85 D-own-1 slice 3 — the per-var verdict of `ref_return`'s
    /// promotion loop as a PURE selector (the classify/apply split
    /// `classify_text_dep` / `classify_vector_delivery` use, applied to the
    /// NRVO/promotion ladder).  Rule rationale lives on the `RetPromotion`
    /// variants; ORDER of the rungs is load-bearing (e.g. `MergeOnly` guards
    /// `SkipInnerRef` — a transitive work ref must merge, not skip).
    ///
    /// `dep` is the return-dep list AS ACCUMULATED so far — a later
    /// candidate's `Rename` is suppressed once ANY earlier site chained into
    /// the placeholder (`bound_already`), so classification is per-var
    /// in-loop, not a pre-pass.
    /// Trace wrapper around [`classify_ret_promotion_inner`](Self::classify_ret_promotion_inner)
    /// — it prints the candidate AND the VERDICT, because those are two different questions.
    /// No line at all for a function means a gate UPSTREAM of the classifier; a line whose
    /// verdict is a `Skip*` means the classifier was asked and said no.
    ///
    /// It also prints the FACTS the verdict is read from — the parser pass, the candidate's
    /// dep NAMES, and the two borrow answers as `vl=<deps>/<statement>` — so a wrong verdict
    /// can be attributed without a second run.  Read the two passes in PAIRS: pass 1 is where
    /// a rename is decided and pass 2 normally answers `MergeAttr` for the same candidate
    /// (it IS the attribute by then).  A fact that differs between the pair is the bug to
    /// chase, because this verdict decides whether the function takes a hidden buffer
    /// argument — the deps alone do differ, since a mint dep is added on pass 2 only, which
    /// is why the borrow answers and not the raw list are what the rungs read.
    fn classify_ret_promotion(
        &self,
        v: u16,
        transitive: bool,
        body: &[Value],
        dep: &[u16],
        ctx: &RetPromoCtx,
    ) -> RetPromotion {
        let verdict = self.classify_ret_promotion_inner(v, transitive, body, dep, ctx);
        if self.state_trace_on() {
            self.state_route(&format!("classify_ret_promotion={verdict:?}"));
        }
        if crate::keys::trace_ret_promotion() {
            eprintln!(
                "[retpromo] fn={} v={} name={} pass={} vl={}/{} deps={:?} site={:?} ret={:?} plain={} buf={:?} => {verdict:?}",
                self.data.def(self.context).name(),
                v,
                self.vars.name(v),
                if self.first_pass { 1 } else { 2 },
                self.var_views_local(v),
                self.var_defined_by_projection(body, v),
                self.vars
                    .tp(v)
                    .depend()
                    .iter()
                    .map(|&d| self.vars.name(d).to_string())
                    .collect::<Vec<_>>(),
                ctx.site,
                ctx.ret,
                ctx.is_plain_fn,
                self.return_buffer(),
            );
        }
        verdict
    }

    /// `@FR-O-Witness` with `@FR-O-Buffer` — give the return buffer its name back where pass 1
    /// renamed a local onto it at a mid-body `return` and the body binds that local from a
    /// store it does not own: a `??` (an `ncc` block: its subject temp holds the store the local
    /// may take), or a view of another store (`x = v[i]!`, `x = s.r`, `x = t.0`), which the
    /// local's dep list names once the body is whole.  Such a local's binds mix ownership, so
    /// it is witnessed and every copy into it lands in a fresh store, while the renamed buffer
    /// is written in place.  The rename is decided at the `return`, before pass 1 parses the
    /// binds after it, so it is taken back here, once the body is whole, and pass 2 refuses it
    /// by (function, name): the return copies the local into the buffer.  A local kept renamed
    /// leaked what the `??` displaced, and on a run that took the subject temp's store freed it
    /// through both; one rebound to a view freed the viewed store through the buffer as well
    /// (loft#2965).
    /// `LOFT_NO_MIXED_MID_RETURN_UNRENAME=1` keeps the rename.
    pub(crate) fn unrename_mixed_mid_return_locals(&mut self, ctx: u32) {
        let Some(renames) = self.mid_return_renames.remove(&ctx) else {
            return;
        };
        if crate::env_once!(std::env::var_os("LOFT_NO_MIXED_MID_RETURN_UNRENAME").is_some()) {
            return;
        }
        let mut block_locals = Vec::new();
        for r in renames {
            let views_another = self.vars.tp(r.local).depend().iter().any(|d| *d != r.local);
            if views_another
                || binds_from_coalesce(&self.data.body(ctx).code, r.local)
                || self.var_bound_to_unnamed_part(
                    std::slice::from_ref(&self.data.body(ctx).code),
                    r.local,
                )
                || self.nullable_record_views_a_temp(
                    std::slice::from_ref(&self.data.body(ctx).code),
                    r.local,
                )
            {
                let def = &mut self.data.definitions[ctx as usize];
                if let Some(name) =
                    take_back_rename(&mut def.attributes, &mut def.attr_names, &mut self.vars, &r)
                {
                    self.mixed_mid_return_locals.insert((ctx, name));
                }
            } else if dies_in_an_inner_block(&self.data.body(ctx).code, r.local) {
                block_locals.push(r);
            }
        }
        // Whether such a local's type runs a hook is known once every declaration is read.
        if !block_locals.is_empty() {
            self.mid_return_renames.insert(ctx, block_locals);
        }
    }

    /// `@FR-H-Drop`'s scope-end clause with `@FR-O-Buffer`, between the passes: a local of an
    /// inner block, renamed onto the return buffer at a `return` in it, that the block may also
    /// end without returning.  The buffer lives to the function's end, the local to its block's
    /// (`@FR-B-Scope`), so where its type runs a hook the buffer gets its name back: the local
    /// keeps a store of its own, released at the block's end, and the return copies it into the
    /// buffer (loft#2979).  `LOFT_NO_BLOCK_LOCAL_UNRENAME=1` keeps the rename.
    pub(crate) fn unrename_block_locals(&mut self) {
        let renames = std::mem::take(&mut self.mid_return_renames);
        if !crate::keys::block_local_unrename() {
            return;
        }
        for (ctx, locals) in renames {
            for r in locals {
                let hooked = match self.data.body(ctx).variables.tp(r.local).base() {
                    Type::Reference(t, _) | Type::Enum(t, true, _) => self.data.owns_droppable(*t),
                    _ => false,
                };
                if !hooked {
                    continue;
                }
                let def = &mut self.data.definitions[ctx as usize];
                let def_body = &mut self.data.bodies[ctx as usize];
                if let Some(name) = take_back_rename(
                    &mut def.attributes,
                    &mut def.attr_names,
                    &mut def_body.variables,
                    &r,
                ) {
                    self.mixed_mid_return_locals.insert((ctx, name));
                }
            }
        }
    }

    /// Does a closure built in the function being parsed capture the local named `n`?  Read
    /// off the closure records of its lambdas (`fn_lambdas`), which both passes fill in parse
    /// order: the variables' own capture mark is the second pass's alone.
    fn local_captured_by_closure_here(&self, n: &str) -> bool {
        self.fn_lambdas.get(&self.context).is_some_and(|lams| {
            lams.iter().any(|&lam| {
                let rec = self.data.def(lam).closure_record();
                rec != u32::MAX
                    && (0..self.data.attributes(rec)).any(|a| {
                        !self.data.def(rec).attributes[a].hidden && self.data.attr_name(rec, a) == n
                    })
            })
        })
    }

    #[expect(
        clippy::too_many_lines,
        reason = "an ordered ladder of rungs; the first that holds decides the promotion"
    )]
    fn classify_ret_promotion_inner(
        &self,
        v: u16,
        transitive: bool,
        body: &[Value],
        dep: &[u16],
        ctx: &RetPromoCtx,
    ) -> RetPromotion {
        if ctx.jo_arm_skip.contains(&v) {
            return RetPromotion::SkipDelivered;
        }
        // `@FR-F-Ret` — a record of ANOTHER type is never the return's buffer (see
        // `work_ref_of_another_record`).  The reference delivery already copies such a tail
        // (`ls_can_be_record_buffer`); this rung keeps the candidate an inner work-ref for every
        // other site that asks.
        if self.work_ref_of_another_record(v, ctx.ret) {
            return RetPromotion::SkipInnerRef;
        }
        let n = self.vars.name(v);
        let label = self.vars.label(v);
        // loft#1936 — a CONSTANT's anchor (`_const_view_N`, minted at the constant's use site):
        // the value is a view of the write-locked constant store, never assigned to the
        // anchor, so the return must deliver a COPY into the buffer.  Renamed into the buffer
        // it would hand the constant itself to the caller, whose first write reaches the lock.
        if label.starts_with("_const_view_")
            && let Some((buf_attr, buf_var)) = self.return_buffer()
        {
            return RetPromotion::Bind {
                buf_attr,
                buf_var,
                substitute: false,
            };
        }
        let is_work_ref = label.starts_with("__ref_") || label.starts_with("__rref_");
        // A1b (@PLN90 W1, gated) — the tail borrows a temporary subject the fn
        // constructs. For the SITE-VALUE work-ref (g's buffer) suppress the Rename
        // and materialise into `__retbuf` (an owned copy); for the SUBJECT work-ref
        // (an inner ref the site adopts) SKIP promotion so it keeps its own store,
        // freed after the copy — the three stores stay distinct (no collapse UAF).
        let a1b =
            crate::keys::a1b_materialise_enabled() && self.tail_call_borrows_temp_subject(body);
        let a1b_site = a1b && ctx.site_value == Some(v);
        // A var that is ALREADY an attribute outranks every promotion rung below.
        // Those rungs decide where a LOCAL lives (rename it onto `__retbuf`, bind
        // it, promote it to a param); an attribute has nothing left to place, so
        // the only thing left to say about it is which attr the return borrows.
        // That is a FACT about the signature, not a placement choice — a promotion
        // rule that pre-empts it does not avoid a bad promotion, it deletes the
        // borrow @FR-O-Move says the return type records (`fn add(o: Outer, …) -> Outer {
        // o.tags += […]; o.items += […]; o }` scored two child allocations under `o`, tripped the
        // reassignment skip below, and lost the `["o"]` dep — callers then read
        // the returned borrow as owned and freed the CALLER's store).
        if let Some(a) = self.data.def(self.context).attr_names.get(n) {
            let a = *a as u16;
            // `@FR-O-Borrow-Final` — a return that borrows a parameter here was decided reading a
            // return nobody had settled (a call to this function, or to one declared below): pass
            // 2 may decide otherwise, after a caller lowered above read this one.  A copy into
            // the buffer is sound whatever the callee answers, so both passes deliver that.
            if let Some((buf_attr, buf_var)) = self.return_buffer()
                && a != buf_attr
                && !self.data.def(self.context).attributes()[a as usize].hidden
                && self.ret_site_unsettled
            {
                return RetPromotion::Bind {
                    buf_attr,
                    buf_var,
                    substitute: false,
                };
            }
            // #356: pass 2 re-finds a pass-1-promoted site work ref by name
            // here — the site STILL needs its value made explicit each pass.
            let chain_site = ctx.site == RetSite::MidReturn
                && is_work_ref
                && !transitive
                && self.data.def(self.context).attributes()[a as usize].hidden;
            return RetPromotion::MergeAttr { a, chain_site };
        }
        // A CAPTURE has nothing to place either, and for the same reason the attribute rung
        // above gives: the store belongs to the frame that made it, and the body reads it out
        // of the closure record.  `classify_text_dep` has answered this exact question with
        // `TextDep::SkipCaptured` since @PLN85 — one notion, and the ref ladder could not see
        // it, so `{ q.xs }` grew a hidden `q` buffer that the body then ignores.  The
        // interpreter hid that: `State::fn_return` releases any buffer the callee did not hand
        // back, a runtime check that does not care what the deps claim.  `--native`
        // reads the deps instead — `arm_frees_buf` frees an unfilled `__vc_hbuf` only when the
        // candidate's return deps do NOT name a hidden heap attr, and they do, because the
        // buffer exists — so it leaked one store per call (loft#1182).
        if self.captured_names.iter().any(|(name, _)| name == n) {
            return RetPromotion::SkipCaptured;
        }
        // `@FR-L-CapHeap` with `@FR-O-Buffer` — a record local a closure built HERE captures is
        // not the return buffer: the rename rests on every bind building into the buffer in
        // place, and a rebind after a capture is built apart (the closure keeps the store it
        // shares), so the store the frame minted for the buffer was displaced with nothing to
        // release it.  It keeps its own store and owner witness, and the return copies it into
        // the buffer.  Whether the local is bound again cannot be asked here: a `return`
        // statement sees only its own expression.  `LOFT_NO_CAPTURED_RETURN_COPY=1` renames it.
        if !matches!(ctx.ret.ret_promo_base(), Type::Vector(_, _))
            && !crate::keys::captured_return_copy_off()
            && self.local_captured_by_closure_here(n)
            && let Some((buf_attr, buf_var)) = self.return_buffer()
        {
            return RetPromotion::Bind {
                buf_attr,
                buf_var,
                substitute: false,
            };
        }
        // `@FR-O-Move` with `@FR-R-CopyView`'s walk clause — a tail local that WALKS one
        // parameter (`at = n; while at is Span { … at = inner } at`) answers a view rooted at
        // it, so the return borrows that parameter: no buffer, no copy, the caller's bind
        // decides (`@FR-F-Ret`, `@FR-B-View`).  The walk clause later makes the local the view
        // this promises, on the same verdict (`copy_view::walk_view_of_argument`).  A return
        // nobody has settled yet is copied, as the attribute rung above copies it.
        if !transitive
            && ctx.site == RetSite::BlockTail
            && !is_work_ref
            && !self.ret_site_unsettled
            && matches!(
                ctx.ret.ret_promo_base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
            && let Some(p) =
                crate::copy_view::walk_view_of_argument(body, &self.vars, &self.data, v)
            && let Some(a) = self
                .data
                .def(self.context)
                .attr_names
                .get(self.vars.name(p))
        {
            return RetPromotion::MergeAttr {
                a: *a as u16,
                chain_site: false,
            };
        }
        // A reassigned returned LOCAL must NOT be NRVO-promoted — but a NAMED
        // local at a vector fn's body tail still DELIVERS: it falls through to
        // the `Bind` copy leg (reassignment is irrelevant to a single
        // copy-at-exit).  Skipping it entirely leaves the fn value-returning
        // while callers — who can only consult the signature (a forward caller
        // parses before this body) — assume buffer delivery and free the
        // buffer alone: the returned store leaks (#355 fallout, the 93-vsort
        // suite leak).  `child_allocs` counts appends, so that vector carve-out
        // is the same false positive #677 hit on the attribute path above.
        // A local whose one bind copies a by-value parameter (`param_copy_bind`) is bound once
        // by proof, so its child allocations are appends to its fields, not rebinds.
        let copied = if ctx.site == RetSite::BlockTail {
            self.param_copy_bind(v, body)
        } else {
            None
        };
        if let Some(p) = copied {
            self.param_copy_binds.borrow_mut().insert((self.context, p));
        }
        let copy_bind = copied.is_some();
        // `@FR-H-FreeAll` — a RECORD is rebound by an `OpDatabase`, which the count does not
        // see: its child allocations are appends to its fields (`t.items += [x]`).  Skipped for
        // them, it was copied into the temporary an `if` at the tail answers through, and its
        // own store was left to nobody (loft#3500).
        // `LOFT_NO_APPENDED_RECORD_BUFFER=1` skips it.
        let appended_record =
            matches!(
                ctx.ret.ret_promo_base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            ) && !crate::env_once!(std::env::var_os("LOFT_NO_APPENDED_RECORD_BUFFER").is_some());
        let reassigned =
            Self::child_allocs(body, v, ctx.newrecord_nr) >= 2 && !copy_bind && !appended_record;
        // `@FR-F-Ret` — once an earlier exit answered through the buffer (`dep` names it), the
        // signature tells every caller that the answer is in it, so a named RECORD at the tail
        // is copied in as a vector is; skipped, it left in a store nobody frees (loft#3072).
        // `LOFT_NO_RECORD_TAIL_DELIVERY=1` skips it.
        let published = self.return_buffer().is_some_and(|(a, _)| dep.contains(&a))
            && !crate::env_once!(std::env::var_os("LOFT_NO_RECORD_TAIL_DELIVERY").is_some());
        if reassigned
            && !(!is_work_ref
                && ctx.is_plain_fn
                && ctx.site == RetSite::BlockTail
                && (published || matches!(ctx.ret.ret_promo_base(), Type::Vector(_, _))))
        {
            return RetPromotion::SkipReassigned;
        }
        if transitive {
            return RetPromotion::MergeOnly;
        }
        // Cluster I-d (@PLN85 cluster V) EXCEPTION — the site value ADOPTS this
        // work ref: `buf = head(.., __ref_1); …; return buf`, where `buf`'s dep
        // is `__ref_1` (buf aliases head's returned store).  Here `buf ==
        // __ref_1` at runtime, so promoting `__ref_1` to `__retbuf` makes
        // `buf == __retbuf` (true NRVO) — the same end-state the `buf = []`
        // literal path reaches directly.  Left un-promoted the fn returns a
        // FRESH adopt store while a `["??"]` caller (e.g. a `match` wrapper)
        // frees the unused buffer and the adopted store LEAKS (the I-c
        // face-flip).  Only skip when the site value does NOT adopt `v`.
        let site_adopts_v = ctx
            .site_value
            .is_some_and(|sv| self.vars.tp(sv).depend().contains(&v));
        if is_work_ref
            && ctx.site_value.is_some()
            && ctx.site_value != Some(v)
            && (!site_adopts_v || a1b)
        {
            // A1b — `a1b` overrides `site_adopts_v`: the site borrows this subject
            // ref, but it must be COPIED (materialised), not aliased, so keep the
            // subject a distinct local instead of substituting it into the buffer.
            return RetPromotion::SkipInnerRef;
        }
        // A MID-BODY vector return never renames: the rename makes the site's
        // local the fn-wide buffer, which is only sound at the body tail (the
        // 01b breakage) — vector mid-returns bind through `Bind` instead.  And
        // once ANY earlier site chained into the placeholder (`dep` already
        // names the buffer attr), renaming would retire the placeholder var
        // those sites reference — the later candidate must copy instead.
        //
        // A RECORD mid-return still renames, and loft#688 is what that costs when
        // a sibling path returns a different store: the renamed local is minted by
        // this function but lives in scope 0, which never frees.  Refusing the
        // rename here fixes the leak but is too wide — an explicit `return out;`
        // is a `MidReturn` even when it is the function's ONLY exit, where the
        // rename is both sound and load-bearing (the sandbox admission walk reads
        // the promotion to know the write escapes).  So the leak is repaired where
        // the ownership invariant lives, in `scopes::free_vars`, and the promotion
        // ladder is left alone.
        let bound_already = self.return_buffer().is_some_and(|(a, _)| dep.contains(&a));
        // #425 — the return value is a struct/enum FIELD projection of THIS
        // candidate (`return d.value`, where `d` is the container local).
        // Renaming `d` to the return buffer is wrong: `d` holds the WHOLE
        // record while the fn returns its inner field, so the promoted buffer
        // would be the container, the field sub-ref dropped, and `d` freed at
        // scope exit — the returned value dangles (native re-encodes to 0
        // bytes).  Suppress the rename so the candidate falls through to the
        // `Bind` copy leg (`materialize_return_into` deep-copies `d.value`
        // into the separate `__retbuf`).  A field-of-ARGUMENT never reaches
        // here (a true parameter hits the earlier `MergeAttr`), and a
        // local-bind (`v = d.value; return v`) returns `v` itself (not a
        // projection), so this is field-projection-of-a-local only.
        let returns_own_field =
            self.return_field_base_var(body.last().unwrap_or(&Value::Null)) == Some(v);
        // A vector local bound to a branch join is REBOUND, not built into, so it cannot
        // carry the rename — `var_bound_to_branch` states the rule.  Vector only: a record
        // return re-mints its destination through `materialize_return_into`, so the rebind
        // has nothing to abandon there.
        let bound_to_vector_join = matches!(ctx.ret.ret_promo_base(), Type::Vector(_, _))
            && (Self::var_bound_to_branch(body, v)
                || self.var_call_rebound_nested(body, v)
                || self.var_bound_from_fresh_call(body, v)
                || self.var_rebound_reading_itself(body, v)
                || self
                    .branch_sunk_vectors
                    .contains(&(self.context, n.to_string())));
        // loft#1101 — the candidate is a VIEW of another local (`e = vv[0]; e`), the
        // binding twin of the tail projection `returns_own_field` above suppresses.
        // That rung reads the tail SHAPE, so it only sees a projection written at the
        // return; once the projection happens at a binding the tail is a bare `Var` and
        // the fact lives in that binding's DEPS instead.  `var_views_local` reads it
        // there (@FR-O-Move / @FR-O-Borrow).  Vector only: the record return reaches
        // its own view repair earlier, through `classify_reference_delivery`'s
        // `return_views_local` leg (#306).
        let views_local = matches!(ctx.ret.ret_promo_base(), Type::Vector(_, _))
            && (self.var_views_local(v) || self.var_defined_by_projection(body, v));
        // loft#1482, `@FR-F-Ret` — the candidate views an ARGUMENT.  The rung above is the
        // LOCAL half of one question, and it stops at the frame boundary on purpose: a
        // local's store dies with the frame, so the rename would dangle.  A parameter's
        // store does not die, and that is why nothing here read as a defect for so long —
        // the rename produces a perfectly live record.  It is the CALLER'S record.  The
        // promotion says *the result is the buffer you handed me*, so the caller adopts a
        // view of its own argument, and `bump(f(q))` was measured landing on `q`.
        //
        // Suppressing the rename drops the candidate to the `Bind` rung below, which
        // deep-copies a named local into the separate `__retbuf` — the delivery
        // `p[0]` already gets from `MergeAttr` publishing the borrow, and the one a
        // parameter handed straight back (loft#1368) gets from the caller's own copy.
        //
        // Decided on the SAME fact on both passes, which is what `classify_reference_delivery`
        // could not do from where it stands: by the time it runs on pass 2 the rename has
        // already made the tail's local an argument, so its `return_views_an_argument` reads
        // a fact the delivery itself created.  Refusing the rename is what stops that fact
        // from existing.
        //
        // SUBORDINATE to the `LOFT_JOIN_OWN` pre-pass, which answers this same question for a
        // marked vector borrow — a `_mv_` match-field binding — by copying each arm into a
        // buffer of its own.  With that pre-pass ON those candidates are in `jo_arm_skip` and
        // never reach here; with `LOFT_NO_JOIN_OWN` the caller has asked for the PRE-pre-pass
        // emission, and a second leg stripping the same borrow would leave that switch unable
        // to show it — a bisect control that cannot fire.  `is_marked_vector_borrow` is the one
        // home for which bindings are the pre-pass's.
        // …and asked of every bind of the pass, not only of the type the last one left: a
        // conditional rebind to a fresh call (`code = if c { body } else { … }; if d { code = fresh(code) }`) types
        // the local with no dep while the path that skips it still answers the argument
        // (`Function::has_viewed_argument`).
        // A local whose one bind COPIES a by-value parameter (`r = self`, `@FR-B-Copy`) views
        // nothing once that copy is made in the buffer (`param_copy_bind`).
        let views_argument = (self.var_views_an_argument(v)
            || (self.vars.has_viewed_argument(v) && !self.vars.is_argument(v)))
            && !self.vars.is_marked_vector_borrow(v)
            && !copy_bind;
        // loft#1493 — a candidate may BE the return buffer only if it has the return's own
        // SHAPE.  `ls` is a BORROW list: it names the locals the tail's value is reached
        // THROUGH, and for a projection arm (`b.items`) that is the CONTAINER — a record.
        // Renaming it makes the caller's `vector<u8>` buffer BE the arm's `BoxF` local, so the
        // arm builds the record into the buffer and the delivery then clears that same store
        // and appends a field of what it just cleared: the caller reads an EMPTY collection,
        // on both backends, with no diagnostic of any kind.
        //
        // `ls_can_be_record_buffer` is this same guard one former over (loft#877, where a
        // vector was renamed onto a record buffer and `make` cleared the caller's record as a
        // vector).  The `returns_own_field` rung above asks the same question of the TAIL
        // SHAPE and so cannot see through a branch's arms — `return d.value` is caught,
        // `match s { … => { d = …; d.value } }` is not.  The candidate's own TYPE answers it
        // wherever the tail sits, which is why this rung is structural and not another walker.
        // …and "the return's shape" means the RETURN'S OWN TYPE, not merely *a* vector: a
        // `vector<BoxF>` local renamed onto a `vector<u8>` buffer is the same defect one
        // element type over, which `w[0].items` reaches.  An UNKNOWN candidate is admitted
        // because `is_equal` answers TRUE for it, so refusing on that would refuse a generic's
        // still-unresolved local; deps and the `?` are peeled on both sides, since neither
        // says anything about what the buffer must HOLD (`@FR-N-Shape`).
        //
        // ⚠ A LITERAL BACKING is exempt, and it is the case this rung was first written too
        // wide for.  `[i, i + 1]` mints a `__vdb_N` typed `Reference(main_vector<integer>)` —
        // a record type by every structural test, and the very store the vector lives in, so
        // it IS the right candidate for a vector buffer.  Refusing it left
        // `fn mk(i: integer) -> vector<integer>? { [i, i + 1] }` minting one store per call
        // that nobody owned: ten calls, ten records, caught by `1200-a-nullable-record-local-\
        // frees-what-it-displaces`.  `owns_literal_backing_store` is the one home for which
        // names those are.
        let is_literal_backing = crate::variables::owns_literal_backing_store(self.vars.label(v));
        // loft#1515 shape 2 — the rule this rung cites carries no VECTOR qualifier, and the
        // condition opened on one.  A RECORD return reaches it identically: `fn f(c) -> CfH
        // { src = mk_two(); return if c { src.h } else { … } }` renamed the `Two` local onto
        // the `CfH` buffer, so `is_argument(src)` became true and `(H-Drop)`'s parameter
        // clause — *the caller owns* — declined its scope-end cascade on EVERY path.  Both
        // its members' hooks were lost, silently, on both backends.  `returns_own_field`
        // above is the same question asked of the TAIL, and a branch's arms are not the
        // tail, which is why the record half needed the structural rung rather than a wider
        // walker.
        let wrong_shape_for_buffer = matches!(
            ctx.ret.ret_promo_base(),
            Type::Vector(_, _) | Type::Reference(_, _) | Type::Enum(_, true, _)
        ) && !is_literal_backing
            && !self.vars.tp(v).base().is_unknown()
            && !self.vars.tp(v).base().is_equal(ctx.ret.ret_promo_base());
        // A local DECLARED in a loop body is a new structure on every pass, and each pass's
        // record dies at that pass's end (`(H-Drop)`, its scope-end clause) — except on the
        // one path that returns it.  Renamed onto the return buffer it is a parameter by slot,
        // which the scope end never releases, and every pass refills the same buffer: a search
        // loop that returned on its third pass, or never, lost every other pass's record, on
        // both backends.  Unrenamed it is an ordinary loop-body local, released at each pass's
        // end, and its `return` takes the `Bind` rung below, which copies it into the buffer.
        // A local declared BEFORE the loop and rebound in it keeps the rename: its rebinds
        // release what they displace.  A work-ref's lifetime is the buffer pool's to decide,
        // so only a local the program declared is asked.
        let declared_in_loop = !is_work_ref && self.vars.created_in_loop(v) != u16::MAX;
        // `@FR-N-Shape` — a NULLABLE vector local cannot BE the buffer.  Renamed, it is the
        // caller's handle, so its `null` lowers to `OpNullRefSentinel()` over that handle and
        // every write after it lands in no store: `v: vector<integer>? = null; v = [k]; v`
        // answered null, on both backends.  Unrenamed it keeps a store of its own and the
        // `Bind` rung below copies it — or its null — into the buffer at the exit.  A record
        // return re-mints its destination on delivery and a text local has no handle to lose,
        // so both were measured right and stay out of the rung.
        //
        // A `??` subject temp (`__ncc_N`) is such a local whatever its type says: it holds the
        // subject's answer, which may be null, though the `??` lowering types it by the bare
        // vector.  Renamed onto the buffer, `f(s) ?? d` as a function tail bound
        // `__ncc_N = f(s, __ref_N)` into the caller's handle, so `w` answered the store it
        // minted for `f` (one leak per call), and on a null answer the default arm wrote into
        // the sentinel: `f(s) ?? [7, 8]` answered `[]`, or panicked on the interpreter
        // (loft#2233).  Unrenamed it takes the same `Bind` copy as `r = f(s); r ?? d`.
        let nullable_vector_local = !is_work_ref
            && matches!(ctx.ret.ret_promo_base(), Type::Vector(_, _))
            && (self.vars.tp(v).peel_optional().1 || label.starts_with("__ncc_"));
        // A local renamed onto the buffer on PASS 2 for the first time, whose value lives in a
        // `__vdb` backing of its own (loft#2623: `w = v; w` in a function declared above the
        // struct its result names, so pass 1 could not resolve the return and never got here).
        // On pass 1 such a local has no backing yet — `vector_db` mints on pass 2 — and the
        // rename that pass 1 makes leaves the body nothing to mint.  Renamed on pass 2, the
        // body has already re-pointed the local at its backing's fresh store: that store is
        // what the caller gets while its own buffer is dropped, and nothing frees it.  The
        // BACKING itself may still be renamed on pass 2 — its `OpDatabase` then mints into the
        // caller's buffer (`a-vector-delivered-into-its-own-buffer-is-not-copied`) — so only a
        // local that VIEWS one takes the `Bind` rung below, which copies it into the buffer.
        // `@FR-O-Borrow-Final` — a local pass 1 bound to a value it could not lower (a `match`
        // over a call declared below): pass 1's body shows no join and no rebind, so the rename
        // would rest on a body pass 2 does not keep.  Pass 2 bound it from a branch whose arms
        // answer stores of their own, the renamed local was re-pointed at them, and the
        // caller's buffer answered a store the frame then released (loft#2912).  Not renamed
        // on pass 1, pass 2 decides it on the body it lowers.
        // The same holds for the buffer of a tail call to a function the body sweep has not
        // read: on the single walk that call was one to a function declared below, which
        // carried no buffer to rename.
        let unresolved_bind = self.first_pass
            && (self.pass1_unresolved_binds.contains(&(self.context, v))
                || ctx.unread_call_buffers.contains(&v));
        let renamed_too_late = !self.first_pass
            && !self.vars.is_argument(v)
            && self
                .vars
                .tp(v)
                .depend()
                .iter()
                .any(|&d| d < self.vars.count() && self.vars.label(d).starts_with("__vdb_"));
        // `@FR-O-Witness` — pass 1 found this local renamed at a mid-body `return` and bound
        // from a `??` later: its binds mix ownership, so it is witnessed and copied into the
        // buffer at each return, never renamed onto it (`unrename_mixed_mid_return_locals`).
        let mixed_mid_return = self
            .mixed_mid_return_locals
            .contains(&(self.context, n.to_string()));
        // `@FR-O-Witness` — the same mix, met whole at the tail.
        let views_a_temp = !is_work_ref && self.nullable_record_views_a_temp(body, v);
        let allow_rename = !(bound_already
            || mixed_mid_return
            || views_a_temp
            || unresolved_bind
            || renamed_too_late
            || nullable_vector_local
            || wrong_shape_for_buffer
            || reassigned
            || declared_in_loop
            || returns_own_field
            || bound_to_vector_join
            || views_local
            || views_argument
            // A1b — the site-value (g's buffer) must NOT rename onto __retbuf (that
            // aliases the borrowed subject into the return); fall through to Bind so
            // the return materialises an owned copy into a distinct __retbuf.
            || a1b_site
            || (ctx.site == RetSite::MidReturn
                && matches!(ctx.ret.ret_promo_base(), Type::Vector(_, _))));
        // loft#1188 — a LAMBDA whose buffer was RESERVED between the passes BINDS to it instead
        // of renaming onto it.  The placeholder is minted before pass 2 appends the `__closure`
        // argument, and the work-ref this tail mints comes after BOTH; the rename retires the
        // placeholder and makes that later var the argument, which puts the callee's argument
        // slots out of the attribute order the CALL SITE lowers against.  Measured on both
        // legs: `CallRef` wrote the closure into the buffer's slot, so a record return answered
        // a zeroed record, and a CAPTURE inside a comprehension-tailed collection lambda read
        // its integer as 0 — silently, and only on the interpreter, because `--native` derives
        // its argument list from the attributes alone.  Binding keeps the reserved var, so the
        // geometry is the one a lambda whose types all resolved in pass 1 already has.
        let lambda_binds_reserved_buffer = !ctx.is_plain_fn
            && matches!(
                ctx.ret.ret_promo_base(),
                Type::Reference(_, _) | Type::Enum(_, true, _) | Type::Vector(_, _)
            )
            && self
                .data
                .def(self.context)
                .attr_names
                .contains_key("__retbuf")
            && self.vars.var(VarName::made("__retbuf")) != u16::MAX;
        // `LOFT_TRACE_RR`: which of the conditions above kept the local off the buffer.
        if crate::env_once!(std::env::var("LOFT_TRACE_RR").is_ok()) && !allow_rename {
            let held: Vec<&str> = [
                ("bound_already", bound_already),
                ("mixed_mid_return", mixed_mid_return),
                ("views_a_temp", views_a_temp),
                ("unresolved_bind", unresolved_bind),
                ("renamed_too_late", renamed_too_late),
                ("nullable_vector_local", nullable_vector_local),
                ("wrong_shape_for_buffer", wrong_shape_for_buffer),
                ("reassigned", reassigned),
                ("declared_in_loop", declared_in_loop),
                ("returns_own_field", returns_own_field),
                ("bound_to_vector_join", bound_to_vector_join),
                ("views_local", views_local),
                ("views_argument", views_argument),
                ("a1b_site", a1b_site),
            ]
            .iter()
            .filter(|(_, b)| *b)
            .map(|(n, _)| *n)
            .collect();
            let why = if held.is_empty() {
                "a mid-body return of a vector".to_string()
            } else {
                held.join(", ")
            };
            eprintln!(
                "[rr]   fn={} v={n} kept off the buffer: {why}",
                self.data.def(self.context).name()
            );
        }
        if allow_rename
            && !lambda_binds_reserved_buffer
            && let Some(&buf_attr) = self.data.def(self.context).attr_names.get("__retbuf")
        {
            return RetPromotion::Rename {
                buf_attr,
                chain_site: ctx.site == RetSite::MidReturn && is_work_ref,
            };
        }
        // loft#1078 — the buffer a named local would be COPIED into is READ by the tail.
        // A RECORD return only: `materialize_return_into` re-mints the destination with
        // `OpDatabase` before the copy evaluates its source, so a destination the source
        // reads is destroyed first.  The collection and text returns carry their own
        // aliasing-aware delivery (`OpReplaceVector` is a documented no-op when the
        // source still aliases the buffer, and the B5-L3 text hoist copies first), and
        // both were measured clean on this shape — narrowing here keeps the guard on the
        // path that actually re-mints.
        // loft#2292 — a parser-minted WORK REF is the same hazard by substitution: its
        // `materialized_view_return` copies a source into it, and `Bind { substitute }`
        // makes the buffer var the destination.  When pass 1 renamed the returned local
        // onto the buffer (a callee further down was not typed yet) and pass 2 finds that
        // local may be a view, the source IS the buffer var — `OpDatabase(class);
        // OpCopyRecord(class, class)` — and the answer is a zeroed record (`@FR-H-CopySelf`
        // holds only for the copy, not for the re-mint in front of it).  The work ref then
        // keeps its own store and is handed back, the callee-minted delivery `(O-Buffer)`
        // admits.
        // Asked of the tail's DELIVERED leaves — what `materialize_return_into` copies — not of
        // the whole last statement: a match arm that assigns the buffer local and returns it
        // early (`deeper = f(…); if deeper != null { return deeper; }`) before a tail that
        // never reads it was declined here, and the tail's view was answered raw (loft#2525).
        let tail_reads_buffer = matches!(
            ctx.ret.ret_promo_base(),
            Type::Reference(_, _) | Type::Enum(_, true, _)
        ) && self.return_buffer().is_some_and(|(_, buf_var)| {
            buf_var != v
                && body.last().is_some_and(|t| {
                    if crate::keys::tail_reads_whole_statement() {
                        t.reads_var(buf_var)
                    } else {
                        Self::delivered_leaf_reads(t, buf_var, self.data.def_nr("OpDatabase"))
                    }
                })
        });
        if tail_reads_buffer || !returns_own_field && self.refers_into_its_own_store(v, ctx.ret) {
            return RetPromotion::SkipJoinArm;
        }
        // loft#938 gate 5 of 5 — the classification that EMITS the delivery into `__retbuf`.
        // A lambda's too, reserved or grown: a call hands in one buffer, so a second local of the
        // tail (`if c { x } else { y }`) is copied into the first one's, never grown beside it.
        if matches!(
            ctx.ret.ret_promo_base(),
            Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
        ) && let Some((buf_attr, buf_var)) = self.return_buffer()
            && buf_var != v
        {
            let record_beside_a_vector =
                wrong_shape_for_buffer && matches!(ctx.ret.ret_promo_base(), Type::Vector(_, _));
            return RetPromotion::Bind {
                buf_attr,
                buf_var,
                // A1b — the site-value ref materialises (copies) its borrowed result
                // into __retbuf rather than substituting the buffer var in place
                // (which would re-alias the freed subject).  `@FR-O-Buffer` — nor where the
                // call this ref is the buffer of also READS the buffer var as an argument
                // (`x` renamed onto the buffer, tail `w(x)`): substituted, the callee is handed
                // one store as its input and its output, and a callee that answers its
                // argument clears the buffer before copying it in, so it answers `[]`
                // (loft#2690).  Copied instead, the call fills its own buffer first.
                // Nor a ref the return reads a FIELD of (`mk(i)!.w`), at the tail or in an arm of
                // it: it holds the whole record, which a vector's buffer cannot.
                substitute: is_work_ref
                    && !a1b_site
                    && !returns_own_field
                    && !record_beside_a_vector
                    && !Self::buffer_call_reads(body, v, buf_var),
            };
        }
        // `@FR-F-Ret` — in a lambda with no buffer yet, `Grow` makes the local itself the buffer
        // argument: the rename, under another name.  A local that may not be renamed (a nullable
        // one, loft#2233; `b`, a `Box`, where an arm answers its list `b.v`) waits for the
        // reserved buffer and is copied into it.  `LOFT_NO_LAMBDA_AWAITS_BUFFER=1` lets every
        // local but a nullable one grow.
        let may_not_grow = nullable_vector_local
            || !allow_rename
                && !crate::env_once!(std::env::var_os("LOFT_NO_LAMBDA_AWAITS_BUFFER").is_some());
        if may_not_grow && !ctx.is_plain_fn && self.return_buffer().is_none() {
            return RetPromotion::AwaitReservedBuffer;
        }
        RetPromotion::Grow
    }

    /// `@FR-H-RefHome`, `@FR-F-Ret` — does local `v`, whose own record a return of `ret` answers
    /// beside an earlier one that took the buffer, hold a reference that may name a part of that
    /// record (`a = made(1); b = made(2); if c { return a; } b`, a `Bag { doc: reference<Doc> }`)?
    /// A copy in the buffer would name the original, which ends here: `v` is handed back in the
    /// store it has.  A view is copied, and the scope pass judges what it refers to.
    fn refers_into_its_own_store(&self, v: u16, ret: &Type) -> bool {
        matches!(ret.base(), Type::Reference(_, _) | Type::Enum(_, true, _))
            && self.return_buffer().is_some_and(|(_, buf)| buf != v)
            && self
                .vars
                .tp(v)
                .depend()
                .iter()
                .all(|&d| self.vars.is_compiler_generated(d) && !self.vars.is_argument(d))
            && crate::data::type_holds_stored_ref(&self.data, ret)
    }

    /// `@FR-O-Witness` with `@FR-O-Buffer` — is `v` a nullable record local that some bind in
    /// `code` hands a call which may answer an argument, where that argument lives in a temporary
    /// of the statement (`t = pick(t, mk(3).code)`)?  The temporary has no variable yet, so no
    /// borrow list names it.  Such a local takes the answer's own record, a view of a store the
    /// statement releases, which only a witnessed local copies out of; renamed onto the buffer it
    /// went on reading the released store.  A local that is never absent is written in place by
    /// the bind and needs nothing.  A callee whose body is not read yet may answer any argument.
    /// `LOFT_NO_TEMP_VIEW_UNRENAME=1` answers no.
    fn nullable_record_views_a_temp(&self, code: &[Value], v: u16) -> bool {
        let (inner, nullable) = self.vars.tp(v).peel_optional();
        if !nullable
            || !matches!(inner.base(), Type::Reference(_, _) | Type::Enum(_, true, _))
            || crate::env_once!(std::env::var_os("LOFT_NO_TEMP_VIEW_UNRENAME").is_some())
        {
            return false;
        }
        code.iter().any(|op| {
            op.any_node(&mut |n| {
                let Value::Set(t, val) = n else {
                    return false;
                };
                let Value::Call(d, args) = val.unspan() else {
                    return false;
                };
                if *t != v || self.data.def(*d).name().starts_with("Op") {
                    return false;
                }
                let unread = self.body_unread(*d);
                let answers = self.data.def(*d).returned.depend();
                args.iter().enumerate().any(|(i, a)| {
                    (unread || answers.contains(&(i as u16))) && self.lives_in_a_temp(a)
                })
            })
        })
    }

    /// Is `arg` the answer of a call, or a field or element read out of one?
    fn lives_in_a_temp(&self, arg: &Value) -> bool {
        match arg.unspan() {
            Value::Call(d, args) if crate::use_analysis::names_a_place(&self.data, *d) => {
                args.first().is_some_and(|a| self.lives_in_a_temp(a))
            }
            Value::Call(d, _) => !self.data.def(*d).name().starts_with("Op"),
            Value::CallRef(_, _) => true,
            _ => false,
        }
    }

    /// Does a value `materialize_return_into` would copy out of `tail` read `var`?  It descends
    /// through CONTROL — the arms of an `if` (not its condition), a block's or an insert's last
    /// operator, a span's value — and asks each leaf; a control statement before a leaf runs
    /// before the buffer is re-minted, so it is not the copy's source.  A block that RE-MINTS a
    /// record (an `OpDatabase` among its operators: a literal, a delivery already materialised
    /// into a work ref) is a delivery itself and is asked whole — under `Bind { substitute }`
    /// its re-mint becomes the buffer's own, and a read after it reads the wiped buffer
    /// (loft#2292: `OpDatabase(class); OpCopyRecord(class, class)`).  Any other leaf, a
    /// `return` included, is asked whole.
    fn delivered_leaf_reads(tail: &Value, var: u16, remint: u32) -> bool {
        match tail.unspan() {
            Value::If(_, t, f) => {
                Self::delivered_leaf_reads(t, var, remint)
                    || Self::delivered_leaf_reads(f, var, remint)
            }
            // A `return_source` block reads its source into a handle first and copies from the
            // handle (`bind_return_source`): what the bind reads is the copy's source.
            Value::Block(bl)
                if bl.name == "return_source"
                    && !bound_source_read_off()
                    && bl.operators.iter().any(|o| {
                        matches!(o.unspan(), Value::Set(_, source)
                            if Self::delivered_leaf_reads(source, var, remint))
                    }) =>
            {
                true
            }
            Value::Block(bl)
                if bl.name != "Object"
                    && !bl
                        .operators
                        .iter()
                        .any(|o| matches!(o.unspan(), Value::Call(d, _) if *d == remint)) =>
            {
                bl.operators
                    .last()
                    .is_some_and(|l| Self::delivered_leaf_reads(l, var, remint))
            }
            Value::Insert(ops) => ops
                .last()
                .is_some_and(|l| Self::delivered_leaf_reads(l, var, remint)),
            other => other.reads_var(var),
        }
    }

    /// Does any `return` in `body` READ `var` — directly, OR through a LOCAL
    /// that holds a VIEW of `var`?  A param a mid-body `return` genuinely
    /// BORROWS must not be pruned from the return dep as a stale copy-return
    /// artifact: the tail-source `expanded` set is built from the TAIL return
    /// sources only, so it misses a param a mid-body `return` borrows — either
    /// DIRECTLY (`if c { return t[i] ?? d; }` — 150-i306) or INDIRECTLY through
    /// a view local (`m = table[i]; return m as M;` — #496: the return names
    /// `m`, not `table`, yet `m: Reference(M, [table])` is a live view of the
    /// param; wrongly pruning `table` made the caller free the borrowed vector).
    ///
    /// A struct-COPY local (`r = x; return r`) carries EMPTY deps after the
    /// pass-2 copy-strip, so it is not a view of `x` and a stale copy-return
    /// dep still prunes — the D-own-2 behaviour this guard was added to keep.
    fn body_return_borrows(&self, body: &[Value], var: u16) -> bool {
        // Frame vars that ARE `var` or transitively hold a view of it (their
        // type deps reach `var`).  Fixpoint so a chain `a = t[i]; b = a; return b`
        // still counts `t` as borrowed.
        let mut borrowers: std::collections::HashSet<u16> = std::collections::HashSet::new();
        borrowers.insert(var);
        let mut changed = true;
        while changed {
            changed = false;
            for w in 0..self.vars.count() {
                if borrowers.contains(&w) {
                    continue;
                }
                if self
                    .vars
                    .tp(w)
                    .depend()
                    .iter()
                    .any(|d| borrowers.contains(d))
                {
                    borrowers.insert(w);
                    changed = true;
                }
            }
        }
        fn walk(op: &Value, borrowers: &std::collections::HashSet<u16>) -> bool {
            match op {
                Value::Return(inner) => borrowers.iter().any(|&w| inner.reads_var(w)),
                Value::Span(b) => walk(&b.1, borrowers),
                Value::Insert(ops) | Value::Parallel(ops) => ops.iter().any(|o| walk(o, borrowers)),
                Value::Block(bl) | Value::Loop(bl) => {
                    bl.operators.iter().any(|o| walk(o, borrowers))
                }
                Value::If(c, t, e) => {
                    walk(c, borrowers) || walk(t, borrowers) || walk(e, borrowers)
                }
                Value::Iter(_, c, n, e) => {
                    walk(c, borrowers) || walk(n, borrowers) || walk(e, borrowers)
                }
                _ => false,
            }
        }
        body.iter().any(|s| walk(s, &borrowers))
    }

    /// The user PARAMETERS a returned value borrows, or `None` where it borrows none.
    ///
    /// `(O-Move)`'s record clause is about a parameter and only a parameter — *"if the return
    /// borrows a parameter, the return type records it (`{Attr(param)}`), and the caller
    /// COPIES to obtain its own store"*.  A dep naming a LOCAL is the other half of the same
    /// rule, the one that says the value must be DELIVERED into the buffer, and the two want
    /// opposite things: recording a borrow tells the caller not to free, and a local's store
    /// is exactly what the caller must be handed.  Reading the list without this split leaked
    /// the delivered store in every shape `nullable_ret_buffer` measures.
    ///
    /// Compiler names are out by construction: a hidden buffer (`__ref_N`, `__retbuf`) is an
    /// argument too, and those are the list the caller of this already filtered into its own
    /// branch.
    fn borrowed_param_deps(&self, ls: &[u16]) -> Option<Vec<u16>> {
        let params: Vec<u16> = ls
            .iter()
            .copied()
            .filter(|&w| {
                w < self.vars.count()
                    && self.vars.is_argument(w)
                    && !self.vars.label(w).starts_with("__")
            })
            .collect();
        (params.len() == ls.len() && !params.is_empty()).then_some(params)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "classifies each returned local and applies the verdict to one shared list of promotions"
    )]
    pub(crate) fn ref_return(&mut self, ls: &[u16], body: &mut [Value], site: RetSite) {
        // loft#938 — an ENTRY line, not just a verdict line.  `LOFT_TRACE_RETPROMO`
        // documented "no line for a function means a gate UPSTREAM of the classifier",
        // which is true and was not actionable: the pass has two upstream gates, and
        // silence could not tell "`ref_return` ran and classified nothing" from
        // "`ref_return` was never called".  Those are different bugs in different files,
        // and the second one is what gate 7 turned out to be.
        if crate::keys::trace_ret_promotion() {
            eprintln!(
                "[retpromo] ENTER fn={} site={site:?} ls={:?}",
                self.data.def(self.context).name(),
                ls.iter()
                    .map(|v| self.vars.name(*v).to_string())
                    .collect::<Vec<_>>(),
            );
        }
        let newrecord_nr = self.data.def_nr("OpNewRecord");
        let null_sentinel_nr = self.data.def_nr("OpNullRefSentinel");
        let ret = self.data.definitions[self.context as usize]
            .returned
            .clone();
        if crate::env_once!(std::env::var("LOFT_TRACE_RR").is_ok()) {
            let fn_name = self.data.def(self.context).name();
            let ls_named: Vec<String> = ls
                .iter()
                .map(|v| format!("{}={:?}", self.vars.name(*v), self.vars.tp(*v)))
                .collect();
            eprintln!(
                "[rr] fn={fn_name} pass1={} ls={ls:?} ls_tps={ls_named:?} ret={ret:?}",
                self.first_pass
            );
        }
        // @PLN85 match_return (LOFT_JOIN_OWN): a borrowed-view match-field binding
        // (`_mv_items_1 = OpGetField(e,…)`, skip_free, deps `[e]`) returned directly must
        // NOT be NRVO-promoted to BE the retbuf — that aliases the caller's buffer onto
        // `e` (the over-free) or, materialised in place, reuses the binding var as the
        // buffer (a `["_mv_items_1"]`-typed store the lifetime analysis never tracks as
        // the owned return → churn UAF). Instead recover the PROVEN `deliver3` structure:
        // a SEPARATE canonical `__retbuf` buffer, the binding stays a local, and each arm
        // COPIES the binding into `__retbuf` via the proven per-arm machinery
        // (`materialize_vector_arms_into`, no-free for the borrowed binding). Then skip
        // promoting the binding below (it is now a delivered local, not the return).
        let mut jo_arm_skip: std::collections::HashSet<u16> = std::collections::HashSet::new();
        if crate::keys::join_own_enabled()
            && let Type::Vector(ret_elm, _) = &ret
            && let Some((buf_attr, buf_var)) = self.return_buffer()
        {
            let elm_ty = (**ret_elm).clone();
            let borrowed: Vec<u16> = ls
                .iter()
                .copied()
                .filter(|&v| {
                    v < self.vars.count()
                        && v != buf_var
                        // One notion, one home ([`Function::is_marked_vector_borrow`]).
                        && self.vars.is_marked_vector_borrow(v)
                })
                .collect();
            if !borrowed.is_empty()
                && let Some(last) = body.last_mut()
            {
                self.materialize_vector_arms_into(&elm_ty, last, buf_var);
                jo_arm_skip.extend(borrowed);
                // Finalise the return dep to `{__retbuf}` — EXACTLY as the proven
                // `Delivery::Materialize` path does (`dispatch_vector_delivery`): the
                // arms now deliver an owned copy into `__retbuf`, so the return is that
                // buffer. Skipping the promotion dropped this, leaving an empty dep — the
                // caller then neither adopts nor frees, leaking `cell`+`inner`.
                self.data.definitions[self.context as usize].returned =
                    Type::Vector(Box::new(elm_ty.clone()), Deps::attrs(vec![buf_attr]));
            }
        }
        // @PLN85 L3 — re-read `ret` AFTER the jo pre-pass: the finalization
        // below rebuilds `returned` from this clone's deps, and the stale
        // pre-pass-less clone CLOBBERED the `{__retbuf}` dep the pre-pass just
        // finalised (every promotion candidate is jo_arm_skip'd, so the loop
        // re-adds nothing).  With empty returned deps the caller typed the
        // result OWNED: it double-freed the delivered buffer (result + buffer
        // var, same store) and — when a `??`-discharge read made scan_set's
        // dep-prefix null-init the result var at entry — the entry-allocated
        // store was orphaned by the call assignment (the corpus L3 leak).
        let ret = self.data.definitions[self.context as usize]
            .returned
            .clone();
        // B2-runtime / B3 / B7 unification (2026-04-13): struct-enums
        // (Type::Enum with struct-enum discriminator `true`) live as
        // heap-allocated records just like Reference and Vector do, so
        // their return-slot must also be promoted to a hidden caller
        // argument.  Without this arm the callee allocates its own
        // DbRef locally; the caller never reserves matching stack space;
        // OpReturn's value-width mismatches the reserved slot and the
        // interpreter loops on Return(ret=0, value=16) at PC=0.
        // loft#938 gate 2 of 5, and the one that hid the rest: this guards the WHOLE
        // promotion pass, so a nullable return matched no arm and `classify_ret_promotion`
        // was never called for it — no output from `LOFT_TRACE_RETPROMO` at all.
        //
        // It is `ret_dep_shape`, not `ret_promo_base`, because two different
        // questions were being asked with one selector.  A nullable STRUCT return
        // (`-> Item?` reading `b.items[k]`) still owes its caller the SIGNATURE fact that
        // the result borrows `b` (@FR-O-Move); what it must NOT get is a second delivery.  Peeling it
        // here with `signature_only` set records the borrow and makes no placement
        // decision — widening the DELIVERY peel instead was measured, and it re-typed the
        // return non-nullable and diverged the backends on a missing key.
        let (dep_base, peel) = ret.ret_dep_shape();
        // loft#1140 — a KEYED collection return takes the borrow fact and no placement
        // decision, which is what `RetPeel::SignatureOnly` already means.  It cannot be
        // said through `peel`, because that answers two questions at once: *was a `?`
        // peeled* (which `rewrap` below reads, to put the `?` back) and *is this
        // signature-only*.  Those coincide for `Optional(Reference)` and come apart here —
        // a bare `hash<T[k]>` needs the second and must NOT be re-wrapped — so the
        // signature-only question gets its own answer and `rewrap` keeps reading `peel`.
        let signature_only = peel == crate::data::RetPeel::SignatureOnly
            || crate::parser::vectors::is_keyed(dep_base);
        // The NULLABLE spelling takes the same borrow fact as the dense one.
        // `hash<T[k]>?` arrives as `Optional(Hash)`, and `ret_dep_shape` peels it to
        // `SignatureOnly` for the same reason @FR-L-Null gives everywhere else: `layout(τ) =
        // layout(τ?)`, so a `?` around a keyed collection changes what the slot may HOLD and
        // not what it borrows.  Recording the borrow is only half — the caller must also own
        // the store it copies into, which is the dep-strip in `expressions.rs`'s keyed
        // assignment; without that half the peel alone routes the copy through the u16::MAX
        // null sentinel.
        if let Type::Vector(_, cur)
        | Type::Reference(_, cur)
        | Type::Enum(_, true, cur)
        | Type::Hash(_, _, cur)
        | Type::Sorted(_, _, cur)
        | Type::Index(_, _, cur)
        | Type::Radix(_, _, cur)
        | Type::Trie(_, _, cur) = dep_base
        {
            let mut dep = cur.clone();
            // Set where a `Bind` copies this site's WHOLE record tail into the buffer: every path
            // of it then answers the buffer (or null), so none of its candidates is a return
            // source any longer — the loft#1482 sentence, for the candidates the copy reaches
            // without being the one bound (loft#2467).
            let mut tail_copied = false;
            // #306: a returned local can itself hold a view — its TYPE deps name
            // the vars it borrows from (`chosen = table[idx]; chosen` gives
            // `chosen: Reference(M, [table])`).  Walk deps transitively and merge
            // every PARAMETER the returned value may alias into the declared
            // return deps; otherwise the call site treats the value as owned and
            // frees the caller's store at scope exit.  Transitively-reached vars
            // are merge-only: promoting them to hidden ref args (as direct `ls`
            // entries are) would change the call ABI for locals the NRVO
            // machinery cannot host (e.g. a call-result vector), breaking callers.
            let mut expanded: Vec<u16> = ls.to_vec();
            let direct_count = expanded.len();
            // loft#1482 — a candidate the ladder is about to COPY into `__retbuf` is no
            // longer the return either, so its deps must not be walked in.  The copy
            // SEVERS the borrow: what comes back is the buffer, which aliases nothing the
            // caller passed.  Walking them anyway republishes an alias the value does not
            // have, and the caller reads that as *this result is a view of my own store* —
            // it then binds the fresh record as a borrow and frees nobody's, one leaked
            // record per call (`496-borrowed-view-return-dep-prune`, measured).  The
            // `jo_arm_skip` skip below says the same sentence for the vector arm pre-pass;
            // this is the record twin, and only a DIRECT candidate can be delivered — a
            // transitively-reached one is `MergeOnly` by construction.
            let copies_into_buffer: std::collections::HashSet<u16> = if signature_only {
                std::collections::HashSet::new()
            } else {
                ls.iter()
                    .copied()
                    .filter(|&v| {
                        self.var_views_an_argument(v)
                            && !self.vars.is_marked_vector_borrow(v)
                            && self.return_buffer().is_some_and(|(_, buf)| buf != v)
                    })
                    .collect()
            };
            let mut seen: std::collections::HashSet<u16> = expanded.iter().copied().collect();
            let mut i = 0;
            while i < expanded.len() {
                let v = expanded[i];
                i += 1;
                if v >= self.vars.count() {
                    continue; // foreign dep (e.g. closure work var) — not ours
                }
                // @PLN85 match_return: a binding delivered into `__retbuf` above is no
                // longer the return — do NOT walk its deps into the return type, else
                // the owned copy's return re-acquires the `["e"]` borrow (the caller then
                // skips freeing `e`'s owner → leak).
                if jo_arm_skip.contains(&v) || copies_into_buffer.contains(&v) {
                    continue;
                }
                for d in self.vars.tp(v).depend() {
                    if d < self.vars.count() && seen.insert(d) {
                        expanded.push(d);
                    }
                }
            }
            // The ref carrying THE SITE'S VALUE (a tail call's buffer arg /
            // a plain Var tail).  Only this ref may bind to the fn's one
            // return buffer; an INNER call's work ref (`return wrap(mk(x))`
            // carries two) must stay a plain local — binding both would
            // alias the outer call's destination with its own argument.
            let site_value = body.last().and_then(|t| self.site_value_ref(t));
            let unread_call_buffers = self.unread_call_buffers(body);
            // (`@FR-F-Ret` — the function a default became reserves its buffer between the passes,
            // as a lambda does, so a local that may not be renamed waits for it: grown into the
            // buffer, a local bound to a branch dropped the caller's list for the arm's.
            // `LOFT_NO_DEFAULT_AWAITS_BUFFER=1` lets it grow.)
            let def = self.data.def(self.context);
            let is_plain_fn = !def.name().contains("__lambda")
                && (!def.label().contains("___dflt_")
                    || crate::env_once!(
                        std::env::var_os("LOFT_NO_DEFAULT_AWAITS_BUFFER").is_some()
                    ))
                && self.data.def_type(self.context) == crate::data::DefType::Function;
            // @PLN85 D-own-1 slice 3 — the per-var verdict sentinel (trace only):
            // one line per promotion verdict so the corpus's coverage of every
            // ladder rung is PROVEN before the classify_ret_promotion cut.
            let rr = crate::env_once!(std::env::var("LOFT_TRACE_RR").is_ok());
            // @PLN85 D-own-1 slice 3 — classify ONCE per var (the pure
            // selector), then apply the one mechanism per verdict.  The rule
            // rationale lives on the `RetPromotion` variants; the arms carry
            // only emission mechanics.
            let ctx = RetPromoCtx {
                site,
                ret: &ret,
                site_value,
                unread_call_buffers: &unread_call_buffers,
                is_plain_fn,
                newrecord_nr,
                jo_arm_skip: &jo_arm_skip,
            };
            // The parameters a walking tail local's view justifies (the walk rung of
            // `classify_ret_promotion`): its own deps may not name them, since its binds were
            // typed as copies, so the stale-dep prune below reads them here.
            let mut walk_borrowed: Vec<u16> = Vec::new();
            for (e_idx, v) in expanded.iter().enumerate() {
                let verdict =
                    self.classify_ret_promotion(*v, e_idx >= direct_count, body, &dep, &ctx);
                if let RetPromotion::MergeAttr { a, .. } = verdict
                    && !self.vars.is_argument(*v)
                    && self
                        .data
                        .def(self.context)
                        .attributes()
                        .get(a as usize)
                        .is_some_and(|at| at.name != self.vars.name(*v))
                {
                    walk_borrowed.push(a);
                }
                if rr {
                    eprintln!(
                        "[rr]   fn={} pass={} v={} verdict={verdict:?}",
                        self.data.def(self.context).name(),
                        if self.first_pass { 1 } else { 2 },
                        self.vars.name(*v)
                    );
                }
                match verdict {
                    RetPromotion::SkipDelivered
                    | RetPromotion::SkipReassigned
                    | RetPromotion::MergeOnly
                    | RetPromotion::SkipInnerRef
                    | RetPromotion::SkipCaptured
                    | RetPromotion::SkipJoinArm
                    | RetPromotion::AwaitReservedBuffer => {}
                    // @FR-O-Move — a shape that carries its own delivery takes the borrow
                    // fact and nothing else: no buffer rename, no bind, no arity growth.
                    // Every leg below rewrites where the value LIVES, and this return
                    // already has somewhere to live.
                    RetPromotion::Rename { .. } | RetPromotion::Bind { .. } if signature_only => {}
                    RetPromotion::Grow if signature_only => {}
                    RetPromotion::MergeAttr { a, chain_site } => {
                        if !dep.contains(&a) {
                            dep.push(a);
                        }
                        if site == RetSite::MidReturn {
                            self.mid_return_param_deps
                                .insert((self.context, self.first_pass, a));
                        }
                        if chain_site
                            && !signature_only
                            && let Some(tail) = body.last_mut()
                        {
                            Self::chain_site_set_shape(&ret, tail, *v, &self.data);
                        }
                    }
                    RetPromotion::Rename {
                        buf_attr,
                        chain_site,
                    } => {
                        let before = if self.first_pass && site == RetSite::MidReturn {
                            let placeholder = self.vars.var(VarName::made("__retbuf"));
                            Some(super::MidReturnRename {
                                local: *v,
                                attr: buf_attr,
                                placeholder,
                                defined: self.vars.is_defined(*v),
                                stack_allocated: self.vars.is_stack_allocated(*v),
                                placeholder_skip_free: placeholder != u16::MAX
                                    && self.vars.is_skip_free(placeholder),
                            })
                        } else {
                            None
                        };
                        let n = self.vars.name(*v);
                        let made = self.vars.made(*v);
                        let def = &mut self.data.definitions[self.context as usize];
                        def.attributes[buf_attr].name = n.to_string();
                        def.attributes[buf_attr].name_made = made;
                        def.attr_names.remove("__retbuf");
                        def.attr_names.insert(n.to_string(), buf_attr);
                        let placeholder = self.vars.var(VarName::made("__retbuf"));
                        if placeholder != u16::MAX {
                            self.vars.retire_argument(placeholder);
                            // loft#1651 — a retired placeholder OWNS NOTHING from here on.
                            // The buffer role has just moved to `*v`, so whatever any later
                            // site emits for this variable must release nothing: it holds no
                            // store of its own, and the argument prologue that used to
                            // reserve its slot no longer covers it, so a release would read
                            // an unreserved slot.  An unreserved ref slot reads as store 0 —
                            // the EVALUATION STACK — and the free is refused as `BUG (#306)`,
                            // with only the allocator's guard between that and a whole-store
                            // free of every live frame.
                            self.vars.set_skip_free(placeholder);
                        }
                        self.vars.become_argument(*v);
                        if let Some(r) = before {
                            self.mid_return_renames
                                .entry(self.context)
                                .or_default()
                                .push(r);
                        }
                        dep.push(buf_attr as u16);
                        // #356: give the freshly bound mid-body site the
                        // explicit `Set + Var` shape.  Body-tail sites keep
                        // their NRVO / unify wiring untouched (wrapping there
                        // broke if-arm emission).
                        if chain_site && let Some(tail) = body.last_mut() {
                            Self::chain_site_set_shape(&ret, tail, *v, &self.data);
                        }
                    }
                    RetPromotion::Bind {
                        buf_attr,
                        buf_var,
                        substitute,
                    } => {
                        // loft#2673 — pass 1 renamed the buffer onto a local the body still
                        // assigns (a `??` temp): a copy into it may read the buffer itself.
                        let assigned = self.vars.label(buf_var) != "__retbuf"
                            && body.iter().any(|op| assigns_var(op, buf_var));
                        if substitute {
                            for op in body.iter_mut() {
                                Self::substitute_work_ref(op, *v, buf_var);
                            }
                            // The substituted-out ref must not get a null-init
                            // preamble or a scope-exit free (see
                            // `unregister_work_ref`).
                            self.vars.unregister_work_ref(*v);
                            // A bare-call site tail needs its value made
                            // explicit (see `chain_site_set_shape`).
                            if let Some(tail) = body.last_mut() {
                                Self::chain_site_set_shape(&ret, tail, buf_var, &self.data);
                            }
                        } else if let Some(tail) = body.last_mut() {
                            // Named local: keep its own store; deliver a COPY
                            // in the buffer at the return.  #425 — a
                            // struct-enum (heap `Type::Enum`) field-of-local
                            // return copies the same way as a Reference:
                            // `materialize_return_into` emits
                            // `OpCopyRecord(d.field → buf)` (the record copy
                            // works for any heap record, enum or struct).
                            // loft#938 — deliberately NOT `ret_promo_base` here.  This leg
                            // COPIES the tail into the buffer and answers the buffer, which
                            // for a nullable collection return would turn a `null` answer
                            // into an empty collection.  A nullable return that reaches
                            // this leg keeps its own store instead.
                            match ret.clone() {
                                Type::Reference(td, _) | Type::Enum(td, true, _)
                                    if !tail_copied =>
                                {
                                    let outer =
                                        std::mem::replace(&mut self.ret_copy_may_alias, assigned);
                                    self.materialize_return_into(td, tail, buf_var);
                                    self.ret_copy_may_alias = outer;
                                    tail_copied = true;
                                }
                                // The CONDITIONAL delivery the note above names as what
                                // would close it.  A tail that is a branch with a `null` arm
                                // must not be copied WHOLE into the buffer: the wrap is
                                // `OpClearVector(buf); OpAppendVector(buf, <join>)`, which
                                // answers the buffer on EVERY path and evaluates the join
                                // AFTER the clear.  Three faults at once, all of them silent
                                // — the null arm delivered an EMPTY vector instead of the
                                // sentinel; an arm naming the buffer answered the buffer the
                                // clear had just emptied (`a = [1,2]; if k<0 { null } else if
                                // k==0 { a } else { [k] }` gave `[]`); and an arm that had
                                // already delivered into the buffer was appended to itself
                                // and came back DOUBLED (`[3,4,5,3,4,5]`).
                                // `materialize_vector_arms_into` delivers ONE ARM AT A TIME
                                // and leaves the buffer var and its views alone, so all
                                // three answer correctly.  It is the same per-arm machinery
                                // the join pre-pass above already uses.
                                //
                                // Found by loft#1096's boundary probes; loft#1097 with the
                                // matching half in `scopes::free_vars`, which keeps the
                                // sentinel reachable when frees force the tail into
                                // statement position.  Per-arm DELIVERY here, conditional
                                // RETURN there — two changes, one shape.
                                Type::Vector(elm, _)
                                    if crate::scopes::return_has_null_arm(
                                        tail,
                                        null_sentinel_nr,
                                    ) =>
                                {
                                    // No fall-back to the whole-tail copy: with a null arm
                                    // present it is wrong on every path, and "no arm to
                                    // deliver" here means every arm ALREADY answers the
                                    // buffer (each was delivered into it by its own leg) or
                                    // is the sentinel — both of which want nothing added.
                                    // Wrapping those was the doubling: a four-arm chain
                                    // answered `[3,4,5,3,4,5]` because the outer append put
                                    // the buffer into itself.
                                    self.materialize_vector_arms_into(&elm, tail, buf_var);
                                }
                                Type::Vector(elm, _) => {
                                    // `@FR-O-Buffer`, loft#2690 — a tail call that fills `v`
                                    // and READS the buffer var (`w(x)` with `x` renamed onto
                                    // the buffer) runs before the copy's clear: cleared first,
                                    // its argument came in empty.  The callee delivers only
                                    // through its hidden buffer, so its answer is `v`'s store.
                                    let fills_and_reads =
                                        Self::tail_call_of(tail).is_some_and(|c| {
                                            let Value::Call(d, args) = c else {
                                                return false;
                                            };
                                            let def = self.data.def(*d);
                                            let attrs = def.attributes();
                                            args.iter().any(
                                                |a| matches!(a.unspan(), Value::Var(x) if x == v),
                                            ) && c.reads_var(buf_var)
                                                && !def.returned().depend().is_empty()
                                                && def.returned().depend().iter().all(|&a| {
                                                    (a as usize) < attrs.len()
                                                        && attrs[a as usize].hidden
                                                })
                                        });
                                    if fills_and_reads {
                                        let call = Self::take_tail_call(tail, *v);
                                        self.materialize_vector_return_into(&elm, tail, buf_var);
                                        if let Value::Block(bl) = tail {
                                            bl.operators.insert(0, Value::Drop(Box::new(call)));
                                        }
                                        // The buffer var's own defining call fills the buffer,
                                        // as the Rename and Materialize deliveries fold it
                                        // (loft#2672): left on its own `__ref_N`, it displaced
                                        // the caller's store.
                                        let collapsed =
                                            self.nrvo_collapse_defining_call(body, buf_var);
                                        self.suppress_collapsed_workrefs(body, collapsed);
                                    } else {
                                        self.materialize_vector_return_into(&elm, tail, buf_var);
                                    }
                                }
                                // A NULLABLE vector local at the tail — the local the rename
                                // rung declines for `@FR-N-Shape`.  Delivered by the same
                                // per-arm leg as a branch with a null arm, on the branch its
                                // own null test spells: the null path answers the sentinel,
                                // the other copies the local into the buffer and frees its
                                // backing.  Without it the local's store was the answer —
                                // one store per call that no caller frees.
                                Type::Optional(inner) => {
                                    // (`{ { …; v } }`, a block the program wrote around it, is
                                    // answered by its last value: left raw, one store per call.)
                                    let tail = Self::nullable_block_tail(tail);
                                    if let Type::Vector(elm, _) = inner.base()
                                        && Self::split_nullable_vector_tail(
                                            tail,
                                            self.data.def_nr("OpVectorIsNull"),
                                            null_sentinel_nr,
                                        )
                                    {
                                        let elm = (**elm).clone();
                                        self.materialize_vector_arms_into(&elm, tail, buf_var);
                                    } else if let Type::Vector(elm, _) = inner.base()
                                        && self.tail_cannot_be_null(tail)
                                    {
                                        // A tail that cannot be null (`[9]`, a dense local)
                                        // under a `?` result whose signature names the
                                        // buffer: copied whole, as the dense twin's is.
                                        // Left raw, its own store was the answer and the
                                        // caller, freeing only its buffer, leaked it.
                                        let elm = (**elm).clone();
                                        self.materialize_vector_return_into(&elm, tail, buf_var);
                                    } else if let Type::Vector(elm, _) = inner.base()
                                        && let Some(root) = self
                                            .vector_view_tail_root(tail)
                                            .or_else(|| Self::tail_call_filling(tail, *v))
                                    {
                                        // A tail that is an element of a local's vector
                                        // (`vv[0]` of a `vector<vector<T>>`) under a `?` result:
                                        // bound first, as `e = vv[0]; e` binds it, so the
                                        // per-arm leg copies it into the buffer where present.
                                        // Left raw, the answer was a view into the local's
                                        // store, which the frame frees before the caller reads
                                        // it (loft#2644).  `LOFT_NO_VIEW_TAIL_BIND=1` leaves it.
                                        // A call that filled a buffer of this frame (`zip(tar(n))`,
                                        // whose argument holds the other) is such a view too: its
                                        // dense twin is copied whole above.
                                        let elm = (**elm).clone();
                                        let tp =
                                            Type::Vector(Box::new(elm.clone()), Deps::frame1(root));
                                        let tmp = self.create_unique("__vtail", &tp);
                                        // The work-ref that holds a temporary's record
                                        // (`boxed(i)!.w`) may name a call's buffer: the scope
                                        // pass releases the two, once (`@FR-H-FreeTwice`), so
                                        // the arm that copies releases nothing.
                                        if self.held_record_root(tail).is_some() {
                                            self.vars.set_skip_free(tmp);
                                        }
                                        let orig = Self::take_tail_value(tail);
                                        let is_null = self.data.def_nr("OpVectorIsNull");
                                        *tail = Value::Insert(vec![
                                            crate::data::v_set(tmp, orig),
                                            Value::If(
                                                Box::new(Value::Call(
                                                    is_null,
                                                    vec![Value::Var(tmp)],
                                                )),
                                                Box::new(Value::Call(null_sentinel_nr, Vec::new())),
                                                Box::new(Value::Var(tmp)),
                                            ),
                                        ]);
                                        self.materialize_vector_arms_into(&elm, tail, buf_var);
                                    } else if let Type::Reference(td, _) | Type::Enum(td, true, _) =
                                        inner.base()
                                        && inner.takes_ret_buffer()
                                        && !tail_copied
                                    {
                                        // loft#1934 — a nullable RECORD takes the buffer as its
                                        // dense twin does, so it is delivered as the twin is:
                                        // `materialize_return_into` copies per arm where a
                                        // branch has a `null` arm, and copies a nullable local
                                        // only where it is present, answering the sentinel
                                        // otherwise (both loft#1337).  Left undelivered, the
                                        // local's own store was answered while the buffer the
                                        // rename gave another local was freed undropped.
                                        let outer = std::mem::replace(
                                            &mut self.ret_copy_may_alias,
                                            assigned,
                                        );
                                        self.materialize_return_into(*td, tail, buf_var);
                                        self.ret_copy_may_alias = outer;
                                        tail_copied = true;
                                    }
                                }
                                _ => {}
                            }
                        } else {
                            // No body tail to rewrite (defensive) — keep the
                            // local unpromoted; the return-copy path handles
                            // it.
                        }
                        if !dep.contains(&buf_attr) {
                            dep.push(buf_attr);
                        }
                    }
                    RetPromotion::Grow => {
                        debug_assert!(
                            self.first_pass
                                || self.data.def(self.context).name().contains("__lambda")
                                || self.data.def_type(self.context)
                                    != crate::data::DefType::Function,
                            "@PLAN59: arity grew in PASS 2 on plain fn '{}'",
                            self.data.def(self.context).name()
                        );
                        let n = self.vars.name(*v);
                        // The buffer's type is the BASE, as the signature-time reservation's
                        // is: a grown `S?` attribute was no buffer to `return_buffer` or to the
                        // between-passes sweep, which then reserved a SECOND one (loft#1934).
                        let a = self.data.add_attribute(
                            &mut self.lexer,
                            self.context,
                            n,
                            ret.ret_promo_base().clone(),
                        );
                        // mark as hidden return-mechanism parameter
                        self.data.definitions[self.context as usize].attributes[a].hidden = true;
                        self.data.definitions[self.context as usize].attributes[a].name_made =
                            self.vars.made(*v);
                        self.vars.become_argument(*v);
                        dep.push(a as u16);
                        // Growth here is lambda-only (asserted in the classify
                        // rationale): a lambda is defined at its literal site
                        // and invoked via CallRef (fn-ref dispatch, never an
                        // arity-filled Call), so no earlier caller can hold a
                        // short arg list — the #339 retro-patch this branch
                        // once needed is deleted (@PLAN59 phase 2).
                    }
                }
            }
            // A buffer-bound vector fn must deliver at EVERY return site —
            // callers (a forward caller in particular) can only consult the
            // signature, so they free the buffer alone and read the value
            // from it.  Mid-body `return <named local>` sites parsed BEFORE
            // the tail's promotion ran could not know the fn would bind
            // (vsort's base case: the legacy `__ref_1` injection missed its
            // `__ref_3`-named buffer and the leaf vectors leaked, #355
            // fallout) — rewrite them here, where the binding decision is
            // final and the full body is in hand.
            // `@FR-N-Shape` — a `vector<T>?` result is the same buffer one `?` down: its mid-body
            // `return r` is delivered too.  Asked of the dense type alone, an early `return r`
            // beside a nullable tail handed back r's own store and the caller's buffer leaked.
            // Its tail is delivered per arm (`split_nullable_vector_tail`), which clears the
            // buffer on each path, so the dense-only steps below stay dense-only.
            if site == RetSite::BlockTail
                && let Type::Optional(inner) = &ret
                && let Type::Vector(elm, _) = inner.base()
                && let Some((buf_attr, buf_var)) = self.return_buffer()
                && dep.contains(&buf_attr)
            {
                let elm = (**elm).clone();
                self.deliver_mid_vector_returns(&elm, body, buf_var);
            }
            if site == RetSite::BlockTail
                && let Type::Vector(elm, _) = &ret
                && let Some((buf_attr, buf_var)) = self.return_buffer()
                && dep.contains(&buf_attr)
            {
                let elm = (**elm).clone();
                self.deliver_mid_vector_returns(&elm, body, buf_var);
                // #457 — deliver the IMPLICIT tail too. `deliver_mid_vector_returns`
                // rewrites `Return(Var(cv))` sites, but a body ending in an implicit
                // `cv` (no `return` keyword) leaves a bare `Var(cv)` tail it does not
                // touch. When `cv` was reassigned to a call-ADOPT in an arm
                // (`cv = recurse(.., __ref_N)`), `cv` holds a store distinct from
                // `buf_var`; returning it as-is was the #457 adopt (the callee then
                // freed the buffer it returned, fixed previously by a per-site
                // free thicket). Deliver `cv` into `buf_var` via the aliasing-safe
                // `OpReplaceVector` (a NO-OP when `cv` still aliases the buffer, so a
                // single-arm / non-reassigned tail is untouched — this is why it no
                // longer self-copies), so the fn ALWAYS returns its buffer and the
                // dep is accurate: no adopt, no per-site free derivation.
                let tail_cv = body.last().and_then(Self::tail_var);
                if let Some(cv) = tail_cv
                    && cv != buf_var
                    && matches!(self.vars.tp(cv), Type::Vector(_, _))
                    && Self::body_reassigns_var_to_call(body, cv)
                {
                    let rec_tp = self.append_elem_tp(&elm);
                    let replace = self.cl(
                        "OpReplaceVector",
                        &[Value::Var(buf_var), Value::Var(cv), Value::Int(rec_tp)],
                    );
                    if let Some(last) = body.last_mut() {
                        *last = Value::Insert(vec![replace, Value::Var(buf_var)]);
                    }
                }
                // Clear the buffer ON ENTRY: a caller's loop re-passes the
                // same fn-scoped buffer every iteration, and the NRVO
                // literal build (unlike the copy/injection sites) appends
                // without resetting — without this, each iteration's
                // result piles on top of the previous one (silent wrong
                // results, not just leaks).
                if let Some(first) = body.first_mut() {
                    let clear = self.cl("OpClearVector", &[Value::Var(buf_var)]);
                    let old = std::mem::replace(first, Value::Null);
                    *first = Value::Insert(vec![clear, old]);
                }
            }
            // @PLN85 D-own-2 — prune a STALE visible-param return dep that no pass-2
            // return source justifies.  `r = x` on a struct is a @C86 COPY (`r` owns
            // its store), but the copy dep-strip is pass-2-only, so PASS 1 records the
            // source param `x` in the return dep and PASS 2 carries it via
            // `cur.clone()` above — into a pass where `r` is owned and `x` is NOT in
            // `expanded` (the pass-2 transitive return-source set).  A VISIBLE attr the
            // caller reads through `returns_borrowed_view()` MUST name a real pass-2
            // borrow source; a stale one makes the caller treat an owned copy return as
            // a borrow and never free it (the struct-copy-return native leak, interp
            // clean).  `expanded` already includes transitive deps, so a GENUINE borrow
            // (`fn id(x) -> Box { x }`, or a returned view of `x`) keeps `x`; only the
            // unreachable stale entry drops.  Hidden buffer attrs are never pruned.
            let stale_visible: Vec<u16> = {
                let attrs = self.data.def(self.context).attributes();
                dep.iter()
                    .copied()
                    .filter_map(|a| {
                        attrs
                            .get(a as usize)
                            .filter(|at| !at.hidden)
                            .map(|at| (a, at.name.clone(), at.name_kind()))
                    })
                    .collect::<Vec<_>>()
            }
            .into_iter()
            .filter(|(_, name, kind)| {
                let var = self.vars.var(crate::variables::VarName::new(name, *kind));
                // NOT in the tail-source `expanded` set — which justifies nothing once the
                // tail was copied whole into the buffer (`tail_copied`): `fn base(t) -> T {
                // match t { Opt { inner } => inner, _ => t } }` binds `inner`, and the copy
                // takes the `t` arm with it, so a declared `t` read every answer as a view and
                // a caller's branch of two such calls owned neither (loft#2467) — AND not
                // borrowed by a MID-BODY `return` either.  `expanded` is built from the TAIL
                // return sources, so it misses a param a mid-body `return` borrows
                // (`fn f(t) -> M { if c { return t[i] ?? d; } d }` — the `t` view is
                // genuine, not a stale copy-return artifact; 150-i306 native
                // corruption when it was wrongly pruned).
                (tail_copied || !expanded.contains(&var)) && !self.body_return_borrows(body, var)
            })
            .filter(|(a, _, _)| tail_copied || !walk_borrowed.contains(a))
            .map(|(a, _, _)| a)
            .collect();
            // `@FR-F-Ret` — a mid-body `return` sees its own value only, so a dep it does not
            // justify may be one a LATER `return` does (`match v { … => { return mk(..); } … _
            // => v }`).  Dropped here, the signature said "fresh" for the rest of the body, and
            // a recursive call parsed there freed the store of the argument it was handed back.
            // The site records what it justifies; the prune runs once every `return` has been
            // seen: at the tail, whose body is the whole function, or at the end of the body
            // (`finish_mid_return_prune`).  `LOFT_MID_RETURN_PRUNE=1` prunes here again.
            if site == RetSite::MidReturn && !crate::keys::mid_return_prune_now() {
                let attrs = self.data.def(self.context).attributes();
                for &d in &dep {
                    if attrs.get(d as usize).is_some_and(|at| !at.hidden)
                        && !stale_visible.contains(&d)
                    {
                        self.mid_return_justified
                            .insert((self.context, self.first_pass, d));
                    }
                }
                self.mid_return_prune_pending
                    .insert((self.context, self.first_pass));
            } else {
                dep.retain(|d| !stale_visible.contains(d));
                if site == RetSite::BlockTail {
                    self.mid_return_prune_pending
                        .remove(&(self.context, self.first_pass));
                }
            }
            // loft#2179 — where mid-body `return`s of this pass hand back TWO or more different
            // parameters, every one of them stays declared.  A mid-body site's `body` is its own
            // value only, so the prune above dropped the parameter an earlier `return` merged:
            // `if .. { return a; } if .. { return b; } …` declared `-> P["b"]`, the caller
            // guarded against `b` alone (the oracle can witness only one base), and the run that
            // answered `a` adopted the caller's store and wrote through it.  Declared, the pair
            // is `returns_one_of_several_args`, which every caller copies.  ONE such parameter
            // beside a store the function made keeps the shape loft#1888 settled — the buffer
            // alone declared, the oracle naming the parameter as the Join's witness.
            let mut merged: Vec<u16> = self
                .mid_return_param_deps
                .iter()
                .filter(|(c, pass, _)| *c == self.context && *pass == self.first_pass)
                .map(|(_, _, a)| *a)
                .collect();
            merged.sort_unstable();
            if merged.len() > 1 {
                for a in merged {
                    if !dep.contains(&a) {
                        dep.push(a);
                    }
                }
            }
            // H2: the rebuilt return-type deps are ATTRIBUTE indices —
            // tag them so `as_attr_indices` readers verify in debug builds.
            let dep = Deps::attrs(dep.to_vec());
            // loft#938 — rebuild the deps on the BASE and re-wrap, so a nullable return keeps
            // its `?`.  Matching `ret` directly refused `vector<T>?` outright once promotion
            // began reaching it: the deps belong to the storage and the `?` to the value, and
            // re-typing one must not drop the other.  Both calls are the identity when the
            // switch is off, so this arm reads as it always did.
            let rewrap = |t: Type| {
                if peel == crate::data::RetPeel::None {
                    t
                } else {
                    Type::optional(t)
                }
            };
            self.data.definitions[self.context as usize].returned = match dep_base.clone() {
                Type::Vector(it, _) => rewrap(Type::Vector(it, dep)),
                Type::Reference(td, _) => rewrap(Type::Reference(td, dep)),
                Type::Enum(td, true, _) => rewrap(Type::Enum(td, true, dep)),
                // loft#1140 — the five keyed kinds, rebuilt with their key lists intact.
                // Only the dep list is replaced; a keyed return is signature-only above, so
                // nothing here has moved the value.
                Type::Hash(td, k, _) => rewrap(Type::Hash(td, k, dep)),
                Type::Sorted(td, k, _) => rewrap(Type::Sorted(td, k, dep)),
                Type::Index(td, k, _) => rewrap(Type::Index(td, k, dep)),
                Type::Radix(td, k, _) => rewrap(Type::Radix(td, k, dep)),
                Type::Trie(td, k, _) => rewrap(Type::Trie(td, k, dep)),
                _ => {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Unexpected return type in ref_return: {}",
                        ret.source_name(&self.data)
                    );
                    return;
                }
            };
        }
    }

    // <return> ::= [ <expression> ]
    #[expect(
        clippy::too_many_lines,
        reason = "parses the value and settles its type, copy and buffer in the order each needs the one before"
    )]
    pub(crate) fn parse_return(&mut self, val: &mut Value) {
        self.value_left(None);
        // validate if there is a defined return value
        let mut v = Value::Null;
        let r_type = self.data.def(self.context).returned().clone();
        if self.control_value_follows() {
            // T1.7: save the position of the first token in the return expression,
            // used to report `not null` violations at the tuple literal site.
            let expr_start = self.lexer.peek().clone();
            let ret_at = *self.lexer.pos();
            let ret_mark = self.unsettled_calls;
            // @P365: a `return [ … ]` vector literal needs the function's return
            // type threaded in as the element-type hint — exactly as an assignment
            // threads its declared LHS type (parse_assign_op → parse_operators).
            // Without it an EMPTY `return []` types as Unknown, skips the
            // Vector-construction lowering below, and emits `return ()` (native,
            // mismatched) / a garbage DbRef (interpret).  Gated to a `[`-led literal
            // returned from a vector-typed fn so every other return keeps the
            // existing `expression` path verbatim (for a literal, `expression`
            // already reduces to `parse_operators(Unknown)` — only the hint differs).
            // loft#703 — a KEYED return type threads the same way: `return [K { … }]`
            // infers `vector<K>` on its own, so without the hint there is no way to
            // return a keyed collection built in place.
            let t = if crate::parser::vectors::is_collection(&r_type) && self.lexer.peek_token("[")
            {
                // Thread the element type but NOT the return type's dep: a
                // vector-returning fn carries `[__ref_1]` as its dep, and
                // inheriting that on the literal would fool the `Type::Vector`
                // arm below (`!dep.contains(ref1_var)`) into skipping the
                // OpAppendVector copy into __ref_1.  Element type only.
                let hint = r_type.without_deps();
                let mut parent_tp = Type::Null;
                self.parse_operators(&hint, &mut v, &mut parent_tp, 0)
            } else {
                self.expression(&mut v)
            };
            // A member read off a tuple literal is a block (`@FR-T-Cons`) behind its position: it is
            // returned as a written block is.  Taken for a value of its own, the exit dropped it,
            // put `return null` behind it and left its buffer unreleased.
            if let Value::Span(at) = &mut v
                && matches!(at.1, Value::Block(_))
            {
                v = std::mem::replace(&mut at.1, Value::Null);
            }
            self.ret_site_reads(ret_at, ret_mark);
            self.note_lambda_answer(&t);
            self.check_returned("return");
            if r_type == Type::Void {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Expect no expression after return"
                );
                *val = Value::Return(Box::new(Value::Null));
                return;
            }
            // Enforces @FR-G-Return — the VALUED spelling.  @FR-G-Call makes any function
            // returning `iterator<T>` a generator, and in that model values leave only
            // through `yield`; @FR-G-Done says reaching the end without a further yield
            // leaves the iterator done.  So a returned value has nothing it could mean, and
            // ending early is what `break` already does.
            //
            // ⚠ Accepting it is not a lenient option — the value is DISCARDED, and silently.
            // `fn make() -> iterator<integer> { return counting(1); }` (an author delegating
            // to another generator) then yields an EMPTY sequence on `--interpret` with no
            // diagnostic, and faults inside `alloc_coroutine` on `--native`.  Refusing is
            // what binding.md's B-Ref-Reshape prescribes for the same situation elsewhere:
            // where the language cannot honour what was written, it declines the program
            // rather than answering quietly.
            //
            // The message names `break` and NOT a bare `return;` because only `break` is a
            // working cure.
            if !self.first_pass && matches!(r_type, Type::Iterator(..)) {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "a generator has no `return` — it produces values only through `yield`, \
                     so this value would be discarded. Use `break` to end it early, or \
                     forward another generator's values with \
                     `for v in <generator>() {{ yield v; }}`"
                );
                *val = Value::Return(Box::new(Value::Null));
                return;
            }
            // T1.7: check for null assigned to `integer not null` tuple elements.
            if !self.first_pass
                && let (Value::Tuple(elems), Type::Tuple(expected)) = (&v, &r_type)
            {
                for (elem_val, elem_tp) in elems.iter().zip(expected.iter()) {
                    if matches!(elem_val, Value::Null)
                        && matches!(elem_tp, Type::Integer(IntegerSpec { not_null: true, .. }))
                    {
                        specific!(
                            &mut self.lexer,
                            &expr_start,
                            Level::Error,
                            "cannot assign null to 'integer not null' element"
                        );
                    }
                }
            }
            // Mirror block_result's tuple→synthetic-struct rewrite for an
            // explicit `return (a, b);` whose declared return type is a
            // `Reference(__tuple<…>)` (a tuple of types with lifetime concerns —
            // e.g. structs — which `parse_function` rewrites that way).  Without
            // it, `convert(Tuple, Reference(__tuple<…>))` fails and the user sees
            // "expected __tuple<…>, got (…)" even though the SAME tuple as a
            // function's final expression compiles.  parse_return is the statement
            // path; block_result is the tail path — they must agree.
            let mut t = t;
            if self.return_leaves_its_slot(&r_type) {
                self.read_through_tag(&mut v, &mut t);
            }
            let t = if self.context != u32::MAX
                && self.data.def(self.context).returned_ref
                && let Some(tt) = self.prepare_place_return_expr(&mut v, &t, &r_type)
            {
                tt
            } else {
                self.unbox_stored_tuple_tail(&t, &r_type, &mut v)
                    .unwrap_or(t)
            };
            let tuple_rewritten = !self.first_pass
                && !self.data.def(self.context).returned_ref
                // Through `base()`, exactly as `block_result`'s twin above: the statement path
                // and the tail path must agree about what a tuple is, and an absent tuple is one
                // (`@FR-N-Shape`, `@FR-T-Absent`, `D-tup-10`).
                && matches!(t.base(), Type::Tuple(_))
                && tail_has_tuple_leaf(v.unspan(), &self.vars)
                && matches!(&r_type, Type::Reference(d, _) if self.data.def(*d).name().starts_with("__tuple<"))
                && {
                    let synthetic_d_nr = if let Type::Reference(d, _) = &r_type {
                        *d
                    } else {
                        unreachable!()
                    };
                    if !self.returned_tuple_misfit(&t, &r_type, "return", &expr_start.position) {
                        self.store_returned_members(&mut v, &t, &r_type);
                        self.rewrite_tail_tuple_to_synthetic_struct(synthetic_d_nr, &mut v);
                    }
                    true
                };
            // @FR-N-Store: an explicit `return` is a STORE into the caller's non-null return
            // slot.  The store face asks where the value converts; the two lowerings that do
            // not convert — a bare `null` (the sentinel) and a tuple rewritten into its
            // synthetic struct — are asked at the site.
            let value_at = Some(&expr_start.position);
            if t == Type::Null || tuple_rewritten {
                self.n_store_violation(&t, &r_type, "the return value", value_at);
            }
            if t == Type::Null {
                v = self.null_value(&r_type);
            } else if !tuple_rewritten
                && !self.convert_store(&mut v, &t, &r_type, "the return value", value_at)
            {
                self.validate_convert("return", &t, &r_type, &expr_start.position);
            }
            // loft#822 — `convert` can UNBOX a stored tuple into its stack spelling, and
            // `t` still names the spelling the value had BEFORE that.  The delivery
            // classification below branches on `t`'s kind: left stale it sees a
            // `Reference` where the value is now a stack tuple, decides the return views
            // a local, and materialises it with `OpCopyRecord` — which reads the tuple's
            // own float bytes as a DbRef (`return p` from `for p in v` SIGSEGV'd).
            // The unbox already IS the copy the materialisation wanted: it loads each
            // element by value.  Only a tuple whose declared return stayed the STACK
            // spelling reaches here — a heap-carrying tuple is `Reference(__tuple<…>)` on
            // both sides (`tuple_return_rewrite`), so no conversion happens and its
            // owned-copy delivery is untouched.
            let t = if self.unboxes_stored_tuple(&t, &r_type) {
                r_type.clone()
            } else {
                t
            };
            // Phase 1b (inline-lift-safety): mirror block_result's ref/enum
            // merge for mid-body `return` statements.  Without this, a function
            // like `fn f(c) -> Inner { if ... return c.items[i]; Inner{} }` loses
            // the `[c]` dep from the mid-body return path (only the owned-fresh
            // tail reaches block_result), and codegen's 0x8000 gate misses at
            // the call site → caller store corruption.  Skip for generic
            // templates (same I9-var rationale as block_result line 340).
            // Vector arm deliberately not mirrored: mid-body Vector returns can
            // reference globals/locals which ref_return would promote to hidden
            // ref args, breaking callers (see 01b for full analysis).
            // #355: set when the new one-buffer vector arm below handled
            // this site — the legacy `__ref_1` OpAppendVector injection
            // further down must then NOT fire a second copy.
            let mut vector_bound = false;
            if self.data.def_type(self.context) != DefType::Generic
                && !self.data.def(self.context).returned_ref
            {
                // Explicit `return <expr>;`: the full body is not available
                // here, so pass the return expression itself as a one-element
                // body — `ref_return`'s one-buffer binding substitutes /
                // copy-rewrites inside it (the reassignment guard does not
                // apply: explicit return already copies the value).
                // H12 — a vector-element read types as `Optional(τ)` (`v[i]` is
                // `τ?`), and every delivery arm below matches a DENSE form.  So
                // `return b.cells[i]` from a `-> Cell` fn matched NO arm: nothing
                // bound the value to `__retbuf`, and the IR came out as the element
                // read evaluated for effect followed by `return null` — uniformly
                // null fields, which read as "absent" rather than "broken".  Peel
                // the marker for the delivery decision; `convert` above has already
                // discharged the nullability against the dense declared return.
                let t = match &t {
                    Type::Optional(inner) => (**inner).clone(),
                    // `return p` of a `&` parameter hands back the store the link reaches: the
                    // borrow is the parameter's, as the tail spelling `{ p }` records it.  Left
                    // a link, no arm below matched, the signature declared a FRESH return, and
                    // the caller adopted its own argument's store (`@FR-H-FreeTwice`).
                    // `LOFT_NO_RETURN_LINK_BORROW=1` keeps the link type.
                    Type::RefVar(inner)
                        if !crate::env_once!(
                            std::env::var_os("LOFT_NO_RETURN_LINK_BORROW").is_some()
                        ) && matches!(inner.base(), Type::Reference(..))
                            && matches!(v.unspan(), Value::Var(p) if self.vars.is_argument(*p)) =>
                    {
                        let Value::Var(p) = v.unspan() else {
                            unreachable!("matched as a variable above")
                        };
                        inner.base().depending(*p)
                    }
                    other => other.clone(),
                };
                if let Type::Reference(td, ls) = &t {
                    // ⚠ THREE disjuncts, and two of them arrived from different branches on
                    // the same line: the leasing-copy leg and the
                    // capture leg arrived each as `projects_into_local || <its own>`; taking either
                    // side of that merge whole would have silently dropped the other's fix,
                    // which is the join-only defect neither branch's gate could see.  They are
                    // independent reasons a mid-body `return` cannot hand its value back as it
                    // stands, so the condition is their union.
                    //
                    // `@FR-F-Ret` — a CAPTURE handed back by an explicit `return`
                    // is the closure's, not a fresh value: the tail selector's loft#1485 leg,
                    // which no mid-body exit reached.
                    //
                    // loft#1977 — and a stored `reference<T>` read, whose record no frame owns.
                    //
                    // A call through a fn-ref PARAMETER is none of them: it answers a store of
                    // its own, handed up as it stands, and the caller releases what it is
                    // handed (`@FR-O-Opaque`).
                    if self.return_projects_into_local(&v)
                        || self.return_copies_a_leasing_value(&v)
                        || self.return_views_a_capture(ls, std::slice::from_ref(&v))
                        || self.return_reads_a_stored_reference(&v)
                        || self.lends_on_a_circle(ls, std::slice::from_ref(&v))
                    {
                        // The returned expression points INTO something this
                        // function frees — a field of an inline call's temporary
                        // (#425 / H9), or an element of a local's vector (H12).
                        // Copy the record into an owned buffer first (the same
                        // owned-copy `return d.field` gets from `ref_return`'s
                        // named-local leg).
                        let w = self.materialize_view_return(*td, &mut v);
                        self.ref_return(&[w], std::slice::from_mut(&mut v), RetSite::MidReturn);
                    } else if ls.is_empty() {
                        let extra = Self::collect_hidden_ref_args(&v, &self.data);
                        if !extra.is_empty() {
                            let ls_own = extra.clone();
                            self.ref_return(
                                &ls_own,
                                std::slice::from_mut(&mut v),
                                RetSite::MidReturn,
                            );
                        }
                    } else if self.return_views_local(ls) || !self.ls_can_be_record_buffer(ls) {
                        // #306: mid-body `return <view of a local>` — copy it
                        // into an owned work-ref before it escapes (mirrors
                        // block_result's tail handling).  The shape guard mirrors
                        // it too: `return make(n)[0] ?? d;` leaves the indexed
                        // CONTAINER in `ls`, and a `vector<Cell>` cannot be the
                        // buffer for a `Cell` return (loft#877).
                        let w = self.materialize_view_return(*td, &mut v);
                        self.ref_return(&[w], std::slice::from_mut(&mut v), RetSite::MidReturn);
                    } else {
                        let ls_own: Vec<u16> = ls.to_vec();
                        self.ref_return(&ls_own, std::slice::from_mut(&mut v), RetSite::MidReturn);
                    }
                } else if let Type::Enum(e_d, true, ls) = &t {
                    // @PLN25 single-payload: a mid-body `return <nullable-element>` whose value is
                    // coerced to a dense `S` keeps `t` as the synth `__nullable<S>` Enum tail type,
                    // while the fn's DECLARED return is a dense `Reference(S)`.  The value is a VIEW
                    // into a local (the unwrapped payload) — left as a view it makes the fn
                    // VIEW-classified, so a SIBLING OWNED return on another path (a fallback `S{}`)
                    // is never freed by the caller (149: `map_get_hex` fallback `make_hex(0,0)` × N
                    // leaks).  Detect it from the TYPES (a `__nullable<S>` Enum tail + dense
                    // `Reference(S)` declared) — NOT the IR source, so a DIRECT `v[i]` unwrap
                    // qualifies too — and copy the view into an OWNED buffer so the fn is
                    // owned-classified.  No `nrvo_collapse_tail_set` (its work-ref→caller-buffer
                    // rename + re-OpDatabase was the documented direct-`v[i]` free-list-corruption
                    // hazard, now also defused by zero-on-claim; the plain copy here does not
                    // rename).  Gated on `__nullable<>` so a real user struct-enum return is
                    // untouched.
                    let declared_ret = self.data.def(self.context).returned().clone();
                    if let Type::Reference(rtd, _) = declared_ret
                        && self.data.def(*e_d).name().starts_with("__nullable<")
                    {
                        let w = self.materialize_view_return(rtd, &mut v);
                        self.ref_return(&[w], std::slice::from_mut(&mut v), RetSite::MidReturn);
                    } else if self.return_projects_into_local(&v)
                        || self.return_copies_a_leasing_value(&v)
                        || self.lends_on_a_circle(ls, std::slice::from_ref(&v))
                    {
                        // `(H-Copy-Lease)` — a parameter, a member or a view of one returned as a
                        // struct-enum of a type that declares `OpCopy` is a copy, materialised here
                        // exactly as the Reference arm above does, so it takes its lease.
                        //
                        // #425 sibling — `return mk().field` where `field` is a
                        // struct-enum (heap record): the inline-call base is freed
                        // at scope exit, so copy the field's record into an owned
                        // buffer first.  The Reference arm above does the same for
                        // a struct field; this is the struct-enum twin.
                        let ed = *e_d;
                        let w = self.materialize_view_return(ed, &mut v);
                        self.ref_return(&[w], std::slice::from_mut(&mut v), RetSite::MidReturn);
                    } else if self.return_views_local(ls) {
                        // #306's payload-enum twin.  The predicate above reads the
                        // returned EXPRESSION, so it sees `return e.value` but not
                        // `r = e.value; return r` — there the tail is a bare `Var`,
                        // and the fact that `r` points into the local `e` lives in
                        // its deps, which is what `return_views_local` reads.  The
                        // Reference arm has carried this leg since #306; without it
                        // here the payload-enum twin renamed `r` onto `__retbuf`,
                        // so the caller got a pointer into a store this function
                        // frees on the way out and read a corrupt record.
                        let ed = *e_d;
                        let w = self.materialize_view_return(ed, &mut v);
                        self.ref_return(&[w], std::slice::from_mut(&mut v), RetSite::MidReturn);
                    } else {
                        let ls_own: Vec<u16> = ls.to_vec();
                        self.ref_return(&ls_own, std::slice::from_mut(&mut v), RetSite::MidReturn);
                    }
                } else if crate::parser::vectors::is_keyed(&t) {
                    // @FR-O-Move, the same clause the tail arm records — this is the second
                    // entry point that has to record it.
                    //
                    // loft#1140, the EXPLICIT-return twin of the keyed arm in
                    // `block_result`.  `return h;` never reaches that one — the tail
                    // dispatch sees a bare `Var`, and an explicit return is routed here
                    // instead — so a function written `{ return h; }` kept an empty return
                    // dep list while `{ h }` recorded the borrow, and only the first
                    // spelling still freed the caller's collection.  `LOFT_TRACE_RETPROMO`
                    // printed no ENTER line at all for it, which is what named the second
                    // entry point.
                    //
                    // Same treatment as the tail: hand `ref_return` the returned value's
                    // deps so `MergeAttr` records any borrowed parameter, and let it make
                    // no placement decision (a keyed return is signature-only there).
                    let ls_own: Vec<u16> = self
                        .keyed_local_field_copy_out(&mut v, &t)
                        .unwrap_or_else(|| t.depend());
                    self.ref_return(&ls_own, std::slice::from_mut(&mut v), RetSite::MidReturn);
                } else if let Type::Vector(_, ls) = &t
                    && self.return_buffer().is_some()
                {
                    // #355: a mid-body VECTOR return whose value comes from
                    // a CALL (a site work ref backs it) binds to the one
                    // buffer; `RetSite::MidReturn` keeps `ref_return` from
                    // renaming a site local into the fn-wide buffer (the
                    // 01b hazard that kept this arm un-mirrored).  Literal /
                    // named-local returns keep the legacy `__ref_1` append
                    // path below — its element-copy handles nested rows,
                    // which a plain buffer append would shallow-copy.
                    // loft#938 — UNION the hidden buffer args with the deps rather than
                    // preferring the deps.  A nullable collection callee whose own return
                    // already names its `__retbuf` resolves to a dep here, so the
                    // `ls.is_empty()` branch was skipped and the site's own `__ref_N` never
                    // entered the list — the site then bound nothing, `unregister_work_ref`
                    // never ran, and the work-ref leaked one store per call on a
                    // `return <call>` forward.  Adding to the list can only widen what the
                    // filter below considers; it still keeps only `__ref_`/`__rref_` names.
                    let mut ls_own: Vec<u16> = ls.to_vec();
                    for w in Self::collect_hidden_ref_args(&v, &self.data) {
                        if !ls_own.contains(&w) {
                            ls_own.push(w);
                        }
                    }
                    let site_refs: Vec<u16> = ls_own
                        .iter()
                        .copied()
                        .filter(|w| {
                            let nm = self.vars.label(*w);
                            nm.starts_with("__ref_") || nm.starts_with("__rref_")
                        })
                        .collect();
                    if !site_refs.is_empty() {
                        vector_bound = true;
                        self.ref_return(
                            &site_refs,
                            std::slice::from_mut(&mut v),
                            RetSite::MidReturn,
                        );
                    } else if let Some(param_deps) = self.borrowed_param_deps(&ls_own) {
                        // loft#1625 — the VECTOR twin of the keyed arm above, which is
                        // loft#1140's defect one container kind over.  The filter above keeps only a call's work-ref, so a
                        // return that BORROWS a parameter (`return v[i]`) named no site ref
                        // and `ref_return` was never entered at all — `LOFT_TRACE_RETPROMO`
                        // printed no ENTER line for it, exactly as loft#1140's comment
                        // describes.  So @FR-O-Move's *"if the return borrows a parameter,
                        // the return type records it (`{Attr(param)}`)"* went unwritten,
                        // @FR-O-Opaque read the empty list as *"the callee minted this"* —
                        // the one reading that licenses a free — and the caller released an
                        // element of its OWN container.  The bare-tail spelling of the same
                        // body records the borrow and is correct, so one callee had two
                        // signatures.
                        //
                        // No placement is decided here and none can be: every var in this
                        // list is already an ATTRIBUTE, and the classifier answers such a
                        // var `MergeAttr` before any placement rung — *"an attribute has
                        // nothing left to place, so the only thing left to say about it is
                        // which attr the return borrows"*.  `vector_bound` therefore stays
                        // false and the delivery below is unmoved; what changes is the
                        // signature this spelling publishes.
                        self.ref_return(
                            &param_deps,
                            std::slice::from_mut(&mut v),
                            RetSite::MidReturn,
                        );
                    }
                }
            }
            if let Type::Text(ls) = &t {
                self.text_return(ls);
            } else if !self.first_pass {
                // When a function returns a vector and the caller provides an output
                // buffer (__ref_1 as a function argument), an explicit `return expr`
                // where `expr` is backed by a local __vdb_N store would return a
                // dangling DbRef: __vdb_N is freed before the return.
                //
                // Fix: if __ref_1 is a function argument and the returned expression
                // is NOT already backed by __ref_1 (dep does not contain ref1_var),
                // inject OpAppendVector to copy the elements into __ref_1 and return
                // __ref_1 instead.
                //
                // A `vector<T>?` is delivered here where it is a view of a parameter — the
                // parameter itself or a member of it (`return w`, `return t.xs`) — or a member read
                // through a local (`r = mk(); return r.ys`), whose record this frame frees before
                // the caller reads the answer (`@FR-F-Ret`).  Every other nullable value has its
                // own delivery at the end of the body (`deliver_mid_vector_returns`).
                //
                // A list behind a `&` parameter is the caller's in the same way, and its type
                // says `&` until it is read.
                let listed = match t.base() {
                    Type::RefVar(to) if self.reads_a_linked_list(&v) => to.base(),
                    own => own,
                };
                if let Type::Vector(elm_tp, dep) = listed
                    && (!matches!(t, Type::Optional(_))
                        || self.views_a_parameter(&v)
                        || (matches!(v.unspan(), Value::Call(..) | Value::TupleGet(..))
                            && self.return_projects_into_local(&v)))
                {
                    let ref1_var = self.vars.var(VarName::made("__ref_1"));
                    // `__ref_1` is the promoted-local name after ref_return renames
                    // the signature-time `__retbuf` placeholder.  When a function
                    // returns a PARAMETER directly (`return v`) without going through
                    // ref_return (because the parameter is not a work-ref), the
                    // buffer stays named `__retbuf` and vars.var("__ref_1") returns
                    // MAX.  Fall back to return_buffer() only when the returned value
                    // is backed by a PARAMETER variable — a fresh LOCAL vector
                    // (`return o`) is NOT delivered here: copying it into __retbuf
                    // would orphan the local on a MID-BODY return (it never reaches
                    // its scope-free).  A fresh-local TAIL return is instead promoted
                    // by `block_result`'s #437 tail-intercept (strip the `return`,
                    // route through the implicit-tail ref_return + NRVO — no copy).
                    // (a, _) keeps the buffer-attr index for the #437 dep finalize.
                    let (buf_attr, buf_var) =
                        if ref1_var != u16::MAX && self.vars.is_argument(ref1_var) {
                            (self.return_buffer().map_or(u16::MAX, |(a, _)| a), ref1_var)
                        } else if let Some((a, bv)) = self.return_buffer()
                            && (dep.iter().any(|&d| d != bv && self.vars.is_argument(d))
                                || self.reads_a_linked_list(&v)
                                // #488: a field VIEW rooted at a non-argument LOCAL
                                // (`return r.pts` — the struct local is freed at scope
                                // exit) needs the same element-copy into the caller's
                                // buffer as the field-of-param case; without it the value
                                // was emitted as a discarded statement and the fn returned
                                // null (empty on native — the interpreter masked it by
                                // reading top-of-stack, with a UAF read + a store leak).
                                // Shape-matched, NOT dep-matched: a `return match {…}` /
                                // fresh-local return also carries local deps but must keep
                                // its NRVO delivery (its construction block cannot sit in
                                // OpAppendVector's argument position).
                                //
                                // The predicate covers a projection rooted at an inline
                                // CALL's temporary too (`return mk().lines`), which #488's
                                // Var-only version missed — the third sibling of the same
                                // defect, after the struct (#425) and element (H12) forms.
                                // The lift temp is freed at scope exit, so the returned
                                // vector aliased a freed store: empty on native, and on the
                                // interpreter a live value that a LATER allocating call in
                                // the caller transiently clobbered to length 0.  Reported
                                // by the zero-trust consumer as a one-line accessor that
                                // silently corrupted its result.
                                || self.return_projects_into_local(&v)
                                // The same view held in a LOCAL: a `match` arm binds a
                                // vector field of its subject (`C { args } => … return args;`),
                                // so the returned variable views a record this frame frees —
                                // the subject, or the call result it was read from.  Returned
                                // raw, the caller's vector pointed into the freed store: an
                                // empty vector after its next call on the interpreter, a store
                                // freed twice on both backends (loft#2486).  A local that OWNS
                                // its vector depends on its own `__vdb_N` or work ref, never on
                                // a record local.
                                || matches!(v.unspan(), Value::Var(x)
                                    if self.vars.tp(*x).depend().iter().any(|&d| {
                                        // A vector's own backing (`__vdb_N`) and a
                                        // call's work ref are records too, and the local
                                        // that depends on one OWNS the vector.
                                        let own = self.vars.label(d);
                                        d != bv
                                            && !self.vars.is_argument(d)
                                            && !own.starts_with("__vdb_")
                                            && !own.starts_with("__ref_")
                                            && !own.starts_with("__rref_")
                                            && self.names_a_record(d)
                                    }))
                                // A vector LITERAL (`return []`, `return ["q"]`): its value is a
                                // view of the record the literal minted (`__vdb_N`), which the
                                // frame frees on this path, so it must reach the caller's buffer
                                // as elements.  Returned raw, the caller took the record's store
                                // for its answer while freeing only the buffer it handed in —
                                // one store per call on both backends.  Reached whenever the
                                // buffer is not renamed `__ref_1`, e.g. beside a native tail
                                // (`if c { return []; } s.split(',')`).
                                //
                                // Only where the function's result IS its buffer (the return
                                // type names it, as pass 1 left it): every return must agree
                                // with the signature the caller reads, and a function whose
                                // tail answers a fresh store (`… jv().keys()`, delivered
                                // through a tail temporary) has a fresh-store signature, under
                                // which the raw literal is right and the caller frees it.
                                || (!dep.is_empty()
                                    && dep.iter().all(|&d| self.vars.label(d).starts_with("__vdb_"))
                                    && r_type.deps_ref().is_some_and(|d| !d.is_empty()))
                                // A top-level CONSTANT's view (`return NUMS`): the write-locked
                                // constant store, which `(F-Ret)` must not hand out — a caller
                                // that wrote its result stopped on the lock (loft#2585).  The tail
                                // spelling `{ NUMS }` copies it into the buffer the same way.
                                || self.is_const_view(&v))
                        {
                            (a, bv)
                        } else {
                            (u16::MAX, u16::MAX)
                        };
                    if !vector_bound && buf_var != u16::MAX && !dep.contains(&buf_var) {
                        // Narrow-aware element type (see `append_elem_tp`).
                        let elm = (**elm_tp).clone();
                        // `@FR-F-Ret`, `@FR-H-DropOnce` — a value BUILT by the return
                        // (`return [d[0] + 40]`, `return if c { [x] } else { [y] }`) is built
                        // before the buffer is emptied, and its backing is freed as moved, by
                        // the walk an implicit tail takes.  Built as the append's argument it
                        // ran after the clear: a local that IS the buffer read empty there,
                        // and the backing's scope end ran the hooks of elements the caller
                        // now holds.  `LOFT_NO_BUILT_RETURN_FIRST=1` clears first again.
                        if matches!(
                            v.unspan(),
                            Value::Block(_) | Value::Insert(_) | Value::If(..)
                        ) && crate::keys::built_return_first()
                            && self.materialize_vector_arms_into(&elm, &mut v, buf_var)
                        {
                            *val = Value::Return(Box::new(v));
                            if buf_attr != u16::MAX {
                                self.set_delivered_vector_return(elm, buf_attr);
                            }
                            return;
                        }
                        // Clear first: delivery REPLACES the buffer content
                        // (a caller's loop reuses the same fn-scoped buffer;
                        // without the clear each iteration's elements pile
                        // on top of the previous ones).
                        let mut seq = self.copy_view_into(buf_var, v, &elm);
                        seq.push(Value::Return(Box::new(Value::Var(buf_var))));
                        *val = Value::Insert(seq);
                        // #437 — finalize the return-type dep to {__retbuf}, the step
                        // the implicit-tail path does (fwd_copy_409, ~825) and this
                        // explicit path omitted.  An arg / struct-field return
                        // (`return v` / `return b.v`) already element-copied its value
                        // INTO __retbuf above, but left the SIGNATURE a bare vector —
                        // so a caller (which consults only the signature) rebound its
                        // result var to a fresh empty store and the first in-place
                        // `+=` DROPPED the returned elements (#437).  Finalizing the
                        // dep makes the caller bind to the buffer it passed, so the
                        // result owns an appendable store and `+=` grows it in place.
                        // Through `set_delivered_vector_return`, which keeps a declared `?`:
                        // written as a bare vector, `-> vector<T>?` lost it on the pass that
                        // delivered, every other `return null` then answered the buffer, and
                        // the store checks told the author to declare the `?` it already had.
                        if buf_attr != u16::MAX {
                            self.set_delivered_vector_return(elm, buf_attr);
                        }
                        return;
                    }
                }
                // Reference parallel of the Vector
                // arm above.  A function returning a heap struct that
                // has been ref_return-promoted to a caller-side hidden
                // buffer (`__ref_1`) leaks ONE store per mid-body
                // `return borrowed_slice` when the returned DbRef is
                // NOT backed by `__ref_1`.  `OpReturn` then writes the
                // borrowed 12-byte DbRef into the caller's buffer slot
                // — orphaning the buffer's pre-allocated store.
                //
                // Pattern: `for x in vec { ... return x.field[i]; } default`.
                // probe 39's `map_get_hex` is the canonical case
                // (lib/moros_map's deep-slice borrow).
                //
                // Fix: deep-copy the borrowed slice into `__ref_1` via
                // OpCopyRecord, then return `__ref_1`.  Mirrors the
                // Vector arm's OpAppendVector treatment.
            }
        } else if !self.first_pass && matches!(r_type, Type::Iterator(..)) {
            // Enforces @FR-G-Return — the BARE spelling, which the rule names alongside the
            // valued one above, and which gets the same message.
            //
            // ⚠ It needs its own arm even though the generic path already rejects it.  That
            // path reports "Expect expression after return", because it reads "the declared
            // type is not Void" as "a value is required" — and a generator's declared type
            // is `iterator<T>`.  So the generic message sends the author to ADD a value,
            // which is the one thing this rule forbids.
            diagnostic!(
                self.lexer,
                Level::Error,
                "a generator has no `return` — use `break` to end it early, or forward \
                 another generator's values with `for v in <generator>() {{ yield v; }}`"
            );
        } else if !self.first_pass && r_type != Type::Void {
            diagnostic!(self.lexer, Level::Error, "Expect expression after return");
        }
        *val = Value::Return(Box::new(v));
    }
}

/// Give the buffer a `return` renamed onto local `r.local` its own name back, and the variable
/// table its flags: pass 2 starts from this pass's table, so the local is a local again and the
/// placeholder the buffer's argument.  Answers the local's name, or `None` where the attribute
/// carries another.
fn take_back_rename(
    attributes: &mut [Attribute],
    attr_names: &mut HashMap<String, usize>,
    vars: &mut crate::variables::Function,
    r: &super::MidReturnRename,
) -> Option<String> {
    let name = vars.name(r.local).to_string();
    if attr_names.get(&name) != Some(&r.attr) {
        return None;
    }
    attributes[r.attr].name = "__retbuf".to_string();
    attributes[r.attr].name_made = true;
    attr_names.remove(&name);
    attr_names.insert("__retbuf".to_string(), r.attr);
    vars.undo_become_argument(r.local, r.defined, r.stack_allocated);
    if r.placeholder != u16::MAX {
        vars.become_argument(r.placeholder);
        if !r.placeholder_skip_free {
            vars.clear_skip_free(r.placeholder);
        }
    }
    Some(name)
}

/// Is `v` a local of blocks inside `code` alone, one of which can end without leaving the
/// function?  A local's block is the one that binds it (`@FR-B-Scope`: no statement after the
/// block reads it); a block that always returns hands it out on every path.  `v` is already the
/// return buffer here, so a delivery's own writes to it (a `return`'s value, a tail's copy) are
/// the buffer's and say nothing about the local.
fn dies_in_an_inner_block(code: &Value, v: u16) -> bool {
    /// Whether `n` binds `v` outside any block of its own, and into `falls` whether a block in
    /// `n` that binds it can fall through.
    fn binds_here(n: &Value, v: u16, falls: &mut bool) -> bool {
        match n.unspan() {
            Value::Block(b)
                if b.name == "one_buffer_chain" || b.name == "materialized_view_return" =>
            {
                false
            }
            Value::Block(b) | Value::Loop(b) => {
                let mut home = false;
                for op in &b.operators {
                    home |= binds_here(op, v, falls);
                }
                *falls |= home && !matches!(b.result.base(), Type::Never);
                false
            }
            Value::Return(_) => false,
            Value::Set(x, _) if *x == v => true,
            other => {
                let mut home = false;
                other.for_each_child(&mut |c| home |= binds_here(c, v, falls));
                home
            }
        }
    }
    let Value::Block(body) = code.unspan() else {
        return false;
    };
    let mut falls = false;
    let mut outer = false;
    for op in &body.operators {
        outer |= binds_here(op, v, &mut falls);
    }
    falls && !outer
}

/// Does `code` bind `v` from a `??` whose subject is held by a temp (an `ncc` block), anywhere?
/// Any other bind answers no: it does not leave the local viewing a compiler temp's store, the
/// mix `Parser::unrename_mixed_mid_return_locals` asks about.
fn binds_from_coalesce(code: &Value, v: u16) -> bool {
    if let Value::Set(t, val) = code.unspan()
        && *t == v
        && matches!(val.unspan(), Value::Block(bl) if bl.name == "ncc")
    {
        return true;
    }
    let mut hit = false;
    code.unspan().for_each_child(&mut |c| {
        if !hit && binds_from_coalesce(c, v) {
            hit = true;
        }
    });
    hit
}

/// `LOFT_NO_BOUND_SOURCE_READ=1` — a return copy whose source is read into a handle first is
/// asked for the handle only, so the copy's work ref may take the buffer the source is in: the
/// buffer is cleared and then copied from itself (loft#3614).
fn bound_source_read_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_BOUND_SOURCE_READ").is_some())
}

/// Does `op` assign `v` anywhere inside it (loft#2673)?
fn assigns_var(op: &Value, v: u16) -> bool {
    let mut found = false;
    op.walk(&mut |n| {
        if matches!(n, Value::Set(x, _) if *x == v) {
            found = true;
        }
    });
    found
}
