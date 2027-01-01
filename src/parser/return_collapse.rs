// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! A named local that is the return buffer: collapsing the call that defines it into the buffer, and
//! one work reference for the arms of a branch.

use super::{Parser, Type, Value};

impl Parser {
    /// Plan-14 phase 07 (P234 runtime): rewrite a body-tail
    /// `Value::Tuple([elem_0, elem_1, …])` into the synthetic-struct
    /// construction sequence that an inline struct literal would
    /// produce — `(p, 5)` becomes
    ///
    /// ```text
    /// {
    ///     w = null;
    ///     OpDatabase(w, __tuple<…>_known_type);
    ///     w._0 = elem_0;     // OpSet* at field offset 0
    ///     w._1 = elem_1;     // OpSet* at field offset 16 (alignment-padded)
    ///     w
    /// }
    /// ```
    ///
    /// Mirrors `parse_object`'s allocation + per-field-init pattern.
    /// The work-ref `w` is created via `vars.work_refs(...)`; the
    /// resulting block carries `Reference(synthetic_d_nr, vec![w])`
    /// so scope analysis tracks `w`'s store as the source of the
    /// returned DbRef's lifetime — same machinery struct returns
    /// use today.
    /// P236: when a function body's tail is `Value::If(...)` (or `match`,
    /// which lowers to nested `If`) and each branch terminates with a
    /// fresh work-ref via Object/struct construction, the branches end
    /// up with DIFFERENT work-refs (`__ref_1`, `__ref_2`, …).  Native
    /// codegen then loses the if/else's value: each branch's local DbRef
    /// is dropped, both work-refs get freed, and the function returns the
    /// typed null sentinel.  Interp accidentally works because OpReturn
    /// reads from eval-stack top.
    ///
    /// Fix: pick the FIRST branch's terminal work-ref as the shared one
    /// and rewrite every other branch in place — substitute their
    /// work-ref `Var` references with the shared one, and rewrite Set
    /// LHS slots and Block.result deps so scope analysis tracks the
    /// shared work-ref as the unique source of the returned DbRef's
    /// lifetime.  After unification, `returned_var(If)` (extended in
    /// `scopes.rs::returned_var`) recognises the shared var and skips
    /// `OpFreeRef` on it; `ref_return` promotes it to a hidden caller
    /// arg as it would for a single-branch reference return.
    ///
    /// Returns `Some(shared_work_ref)` if the rewrite fired (so the
    /// caller can wrap the if/else in `Value::Return`), `None`
    /// otherwise (mixed shapes, no work-refs, or branches already
    /// share a var).
    pub(crate) fn unify_if_branches_work_refs(&mut self, tail: &mut Value) -> Option<u16> {
        let if_value = tail.unspan_mut();
        if !matches!(if_value, Value::If(_, _, _)) {
            return None;
        }
        // Collect EVERY arm's terminal var across the whole if-tree — an `else if`
        // chain nests the alternatives as `If(_, arm, If(_, arm, …))`, so a 3-arm
        // (or deeper) tail has three+ distinct terminals (`__ref_1`, `__ref_2`,
        // `__ref_3`). The 2-arm case is just N=2 of this. Without collecting the
        // whole chain the nested `If`'s terminals differ and the old pair-only
        // lookup bailed, leaving native to drop the value and return the typed
        // null sentinel for every arm (struct/ref 3-arm if returned the LAST arm
        // on native — the struct sibling of the vector a7 bug).
        let mut terms = Vec::new();
        Self::collect_branch_terminal_vars(if_value, &mut terms);
        // Need at least one terminal, and ALL must be parser-internal work-refs
        // (`__ref_N` / `__rref_N`). Renaming a user-named parameter (e.g.
        // `if c { gen_x } else { gen_y }`) would corrupt the result, so bail and
        // let the existing scope analysis handle the tail.
        let first = *terms.first()?;
        let all_work_refs = terms.iter().all(|&v| {
            let n = self.vars.label(v);
            n.starts_with("__ref_") || n.starts_with("__rref_")
        });
        if !all_work_refs {
            return None;
        }
        // Pick the FIRST arm's work-ref as the shared one; rewrite every OTHER arm
        // (Var references, Set LHS slots, Block.result deps) to it across the whole
        // tail, so all arms deliver through one return slot. Idempotent when the
        // arms already share `first`.
        for &other in terms.iter().skip(1) {
            if other != first {
                Self::substitute_work_ref(if_value, other, first);
            }
        }
        Some(first)
    }

    /// Collect the terminal `Value::Var` of EVERY arm reachable through an
    /// `if`/`else-if` chain — descends both branches of each nested `If` so an
    /// N-arm chain yields all N terminals. A non-`Var`-terminating arm
    /// contributes nothing, so a mixed tail (one arm not ending in a work-ref)
    /// is detected by the caller's `all_work_refs` check and left un-unified.
    fn collect_branch_terminal_vars(branch: &Value, out: &mut Vec<u16>) {
        match branch.unspan() {
            Value::Var(v) => {
                if !out.contains(v) {
                    out.push(*v);
                }
            }
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last() {
                    Self::collect_branch_terminal_vars(last, out);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last() {
                    Self::collect_branch_terminal_vars(last, out);
                }
            }
            Value::If(_, t, f) => {
                Self::collect_branch_terminal_vars(t, out);
                Self::collect_branch_terminal_vars(f, out);
            }
            _ => {}
        }
    }

    /// Replace every reference to work-ref `from` with `to` in `val` —
    /// extends `replace_var_in_ir` semantics to also rewrite `Set`
    /// LHS slots and `Block.result` dep entries.  Used by
    /// `unify_branch_to` so the parser-level dep tracking (which feeds
    /// scope analysis and `ref_return`) sees only the shared work-ref
    /// after unification.
    /// The call a tail answers, through `Span` and `Return` wrappers, if it is one.
    pub(super) fn tail_call_of(tail: &Value) -> Option<&Value> {
        match tail {
            Value::Span(b) => Self::tail_call_of(&b.1),
            Value::Return(inner) => Self::tail_call_of(inner),
            c @ Value::Call(_, _) => Some(c),
            _ => None,
        }
    }

    /// `filled`, where the call `tail` answers delivers into that work ref.
    pub(super) fn tail_call_filling(tail: &Value, filled: u16) -> Option<u16> {
        match Self::tail_call_of(tail) {
            Some(Value::Call(_, args))
                if args
                    .last()
                    .is_some_and(|a| matches!(a.unspan(), Value::Var(x) if *x == filled)) =>
            {
                Some(filled)
            }
            _ => None,
        }
    }

    /// Take the call [`Self::tail_call_of`] found out of `tail`, leaving `filled` — the work
    /// ref it delivers into — in its place.
    pub(super) fn take_tail_call(tail: &mut Value, filled: u16) -> Value {
        match tail {
            Value::Span(b) => Self::take_tail_call(&mut b.1, filled),
            Value::Return(inner) => Self::take_tail_call(inner, filled),
            _ => std::mem::replace(tail, Value::Var(filled)),
        }
    }

    /// Does a call in `body` take `buf` as an argument (the hidden buffer a work ref fills)
    /// while another of its arguments reads `var`?  Then substituting `var` for `buf` would
    /// hand the callee one store as its input and its output (`@FR-O-Buffer`, loft#2690).
    pub(super) fn buffer_call_reads(body: &[Value], buf: u16, var: u16) -> bool {
        body.iter().any(|stmt| {
            stmt.any_node(&mut |n| {
                matches!(n, Value::Call(_, args)
                if args.iter().any(|a| matches!(a.unspan(), Value::Var(x) if *x == buf))
                    && args.iter().any(|a| {
                        !matches!(a.unspan(), Value::Var(x) if *x == buf) && a.reads_var(var)
                    }))
            })
        })
    }

    pub(super) fn substitute_work_ref(val: &mut Value, from: u16, to: u16) {
        match val {
            Value::Var(v) if *v == from => {
                *v = to;
            }
            Value::Set(slot, body) => {
                if *slot == from {
                    *slot = to;
                }
                Self::substitute_work_ref(body, from, to);
            }
            Value::TuplePut(slot, _, body) => {
                if *slot == from {
                    *slot = to;
                }
                Self::substitute_work_ref(body, from, to);
            }
            Value::Return(body) | Value::Drop(body) | Value::Yield(body) => {
                Self::substitute_work_ref(body, from, to);
            }
            Value::Call(_, args)
            | Value::CallRef(_, args)
            | Value::Insert(args)
            | Value::Tuple(args)
            | Value::Parallel(args) => {
                for a in args.iter_mut() {
                    Self::substitute_work_ref(a, from, to);
                }
            }
            Value::Block(bl) | Value::Loop(bl) => {
                for op in &mut bl.operators {
                    Self::substitute_work_ref(op, from, to);
                }
                Self::rewrite_dep_in_type(&mut bl.result, from, to);
            }
            Value::If(cond, t, f) => {
                Self::substitute_work_ref(cond, from, to);
                Self::substitute_work_ref(t, from, to);
                Self::substitute_work_ref(f, from, to);
            }
            Value::Iter(_, a, b, c) => {
                Self::substitute_work_ref(a, from, to);
                Self::substitute_work_ref(b, from, to);
                Self::substitute_work_ref(c, from, to);
            }
            Value::Span(b) => Self::substitute_work_ref(&mut b.1, from, to),
            Value::Var(_)
            | Value::Int(_)
            | Value::Long(_)
            | Value::Float(_)
            | Value::Single(_)
            | Value::Boolean(_)
            | Value::Text(_)
            | Value::Enum(_, _)
            | Value::Line(_)
            | Value::Break(_)
            | Value::Continue(_)
            | Value::Keys(_)
            | Value::TupleGet(_, _)
            | Value::FnRef(_, _, _)
            | Value::FnRefDnr(_)
            | Value::RawExpr(_)
            | Value::Null => {}
        }
    }

    /// Replace `from` with `to` in any dep list inside `tp`'s
    /// reference-bearing variants.  Mirrors how
    /// `Type::Reference(_, deps)` carries the source-of-lifetime var
    /// list that scope analysis reads.
    fn rewrite_dep_in_type(tp: &mut Type, from: u16, to: u16) {
        let deps_mut: Option<&mut Vec<u16>> = match tp {
            Type::Reference(_, d)
            | Type::Vector(_, d)
            | Type::Enum(_, true, d)
            | Type::Sorted(_, _, d)
            | Type::Hash(_, _, d)
            | Type::Index(_, _, d)
            | Type::Radix(_, _, d)
            | Type::Trie(_, _, d)
            | Type::Text(d) => Some(d),
            _ => None,
        };
        if let Some(d) = deps_mut {
            for v in d.iter_mut() {
                if *v == from {
                    *v = to;
                }
            }
        }
    }

    /// Parse-time NRVO for the intermediate-local return shape.
    ///
    /// After `ref_return` has promoted `cv` to the function's hidden return
    /// buffer attribute, an inner heap-returning call inside the body still
    /// targets its own parser-synthesised `__ref_N` work-ref, and the
    /// `Set(cv, …)` then copies that into `cv`.  `__ref_N`'s store has no
    /// remaining owner — that is the leak.
    ///
    /// S1 substitutes `__ref_N → cv` in the inner Call's hidden-buffer arg
    /// (and anywhere else `__ref_N` is referenced inside the inner Call)
    /// so the inner Call writes directly into the outer fn's hidden buffer.
    /// `Set(cv, …)` becomes a same-store self-copy — already a no-op in
    /// `OpCopyRecord` and exercised today by every direct-return shape.
    ///
    /// Preconditions — fires only when ALL hold:
    ///   1. `cv` is in `ls` (just promoted by `ref_return` immediately above).
    ///   2. Block tail is `Var(cv)` or `Return(Var(cv))` (modulo `Span`).
    ///   3. Penultimate statement is `Set(cv, Call(fn_nr, args))`.
    ///   4. `fn_nr` has a hidden Reference / Vector / struct-Enum attribute
    ///      at some index `i`.
    ///   5. `args[i]` is `Value::Var(work_ref)` and `vars.name(work_ref)`
    ///      starts with `__ref_` / `__rref_` (parser-internal, not a
    ///      user-named alias).
    ///   6. `work_ref != cv` (idempotency).
    ///
    /// Bails silently on any mismatch.  No warnings, no errors.  The
    /// Set/Var pair is left in place — the codegen treats a same-store
    /// `OpCopyRecord` as a no-op, so the IR shape stays uniform with the
    /// direct-return path.
    pub(crate) fn nrvo_collapse_tail_set(&mut self, l: &mut [Value], ls: &[u16]) {
        // The body's first statement may stand behind the buffer's clear on entry
        // (`{ clear(r); r = upto(3) }`, `ref_return`): it is the statement this reads, so it is
        // taken out of that wrapper and put back.  Read as it stands, the one bind of a lambda on
        // one line was no bind, and its call filled a buffer nobody freed.
        // `LOFT_NO_COLLAPSE_BEHIND_CLEAR=1` leaves it in the wrapper.
        let clear = self.data.def_nr("OpClearVector");
        let first = match l.first_mut() {
            Some(Value::Insert(ops))
                if ops.len() == 2
                    && matches!(&ops[0], Value::Call(d, _) if *d == clear)
                    && !crate::env_once!(crate::keys::env_set("LOFT_NO_COLLAPSE_BEHIND_CLEAR")) =>
            {
                ops.pop()
            }
            _ => None,
        };
        let Some(first) = first else {
            self.nrvo_collapse_tail_set_held(l, ls, false);
            return;
        };
        let entry = std::mem::replace(&mut l[0], first);
        self.nrvo_collapse_tail_set_held(l, ls, false);
        let first = std::mem::replace(&mut l[0], entry);
        if let Value::Insert(ops) = &mut l[0] {
            ops.push(first);
        }
    }

    /// [`Self::nrvo_collapse_tail_set`] over the statements `l`, `held` saying whether a
    /// statement before them already mentions a local of `ls`.
    #[expect(
        clippy::too_many_lines,
        reason = "numbered steps that all hold or leave the body as it was, over one pair of tail and call"
    )]
    fn nrvo_collapse_tail_set_held(&mut self, l: &mut [Value], ls: &[u16], held: bool) {
        if self.first_pass || l.is_empty() || ls.is_empty() {
            return;
        }
        let last = l.len() - 1;

        // (0) The tail is a nested value BLOCK, so the
        //     `Set(cv, Call(…))` this collapses sits in the BLOCK's operators rather than in
        //     `l`.  `fn f(n) -> vector<u8> { { v = head(n); v } }` therefore declined at step
        //     (1) — the tail is a `Block`, not a `Var` — and the callee filled its own
        //     `__ref_N` while the buffer the caller handed in was adopted by nobody: one
        //     leaked store per CALL, both backends, scaling with the call count.  The same
        //     statements without the block have always collapsed (`v = n_head(n, v)`, one
        //     store), which is the shape this restores.
        //
        //     Recursing needs no new rule to stay honest: step (1) below still requires the
        //     inner tail to be `Var(cv)` with `cv` in `ls`, so a nested block yielding
        //     anything else — or yielding a local that is not one of the buffers — declines
        //     exactly as it does at this level.
        let mentions = |ops: &[Value]| ops.iter().any(|o| ls.iter().any(|&v| o.reads_var(v)));
        let held_before_tail = held || mentions(&l[..last]);
        if let Some(ops) = Self::tail_block_ops(&mut l[last]) {
            self.nrvo_collapse_tail_set_held(ops, ls, held_before_tail);
            return;
        }

        // (1) Tail must be `Var(cv)` or `Return(Var(cv))`, modulo Span.  A join tail whose arms
        //     answer the ONE local renamed onto the buffer (`if c { r } else { r }`) is the same
        //     delivery spread over arms: that local's single top-level defining call still
        //     fills the buffer (loft#2672).  With two renamed locals both calls would write
        //     the one store, so that declines.  And only a local the ladder RENAMED onto the
        //     buffer (it IS the buffer, or its deps name it): one it copied (`Bind`, `x = later(p)` borrowing
        //     `p`) keeps its call's own buffer, and folded onto `x` the call was handed an unset
        //     local to fill — a nullable tail's join arms answered `null` (loft#2692).
        let Some(cv) = Self::tail_var(&l[last]) else {
            if let [cv] = ls
                && self
                    .return_buffer()
                    .is_some_and(|(_, buf)| *cv == buf || self.vars.tp(*cv).depend().contains(&buf))
            {
                let collapsed = self.nrvo_collapse_defining_call(l, *cv);
                self.suppress_collapsed_workrefs(l, collapsed);
            }
            return;
        };
        if !ls.contains(&cv) {
            return;
        }

        if last == 0 {
            // No prior op to substitute — only the tail Var(cv).
            return;
        }

        // (2) FAST PATH — the penultimate op is `Set(cv, Call(...))`: collapse
        //     it (and any earlier CONSECUTIVE `Set(cv, Call)` chain) below.
        //     When the defining call is EARLIER, with in-place mutation between
        //     it and the tail (`t = base(); t += …; t` — the @PLN85 cluster-462
        //     merge / `game_items()` shape), the penultimate is the mutation,
        //     not the call: fall back to redirecting cv's single top-level
        //     defining call instead of returning (else its `__ref_N` buffer is
        //     allocated, orphaned, and leaks one store per call).
        //     The penultimate STATEMENT: a line marker between the call and the tail is no
        //     statement (step 6 below skips it the same way).  Read as one, the bind and the
        //     tail on two lines (`v = mk(u);` / `v`) declined the collapse that the same two
        //     statements on one line take — a lowering decided by a newline.
        let Some(pen) = (0..last).rev().find(|&k| !matches!(l[k], Value::Line(_))) else {
            return;
        };
        let penultimate_is_set_cv_call = matches!(
            l[pen].unspan(),
            Value::Set(slot, rhs) if *slot == cv && matches!(rhs.unspan(), Value::Call(_, _))
        );
        if !penultimate_is_set_cv_call {
            let collapsed = self.nrvo_collapse_defining_call(l, cv);
            self.suppress_collapsed_workrefs(l, collapsed);
            return;
        }
        // Calls that bind `cv` with other statements between them (`r = f(3); n = len(r);
        // r = f(n); r`) fill the buffer each in turn, as the chain in step (6) does.
        if Self::count_cv_assignments_in(l, cv) > 1 {
            let collapsed = self.nrvo_collapse_defining_call(l, cv);
            if !collapsed.is_empty() {
                self.suppress_collapsed_workrefs(l, collapsed);
                return;
            }
        }
        let held = held || mentions(&l[..pen]);
        let prev = l[pen].unspan_mut();
        let Value::Set(slot, rhs) = prev else { return };
        if *slot != cv {
            return;
        }
        let rhs_inner = rhs.unspan_mut();
        let Value::Call(fn_nr, args) = rhs_inner else {
            return;
        };
        let fn_nr_val = *fn_nr;

        // (3) The callee's return-buffer attribute (see `hidden_return_buffer_attr`).
        let hidden_idx = self.data.def(fn_nr_val).hidden_return_buffer_attr();
        let Some(i) = hidden_idx else { return };

        // (4) args[i] must be a parser-internal __ref_N / __rref_N work-ref,
        //     distinct from cv.
        if args.len() <= i {
            return;
        }
        let work_ref = match args[i].unspan() {
            Value::Var(v) => *v,
            _ => return,
        };
        if work_ref == cv {
            return;
        }
        // (4b) The call must not READ `cv`: handed `cv` as its buffer, the callee builds its
        //      answer into the very record it reads its argument from (`cv = grow(cv, 2); cv`
        //      answered a half-overwritten record, silently, on both backends).
        if Self::args_read_var(args, i, cv) {
            return;
        }
        let nm = self.vars.label(work_ref);
        if !nm.starts_with("__ref_") && !nm.starts_with("__rref_") {
            return;
        }
        // (4c) `cv` holds an earlier value (`x = V { … }; x = f(); x`), and a struct-enum's may be
        //      another variant than the one the callee answers, whose literal would read those
        //      bytes as handles of its own (loft#3076): the call keeps its buffer, and its answer
        //      is copied in.
        if held && self.variants_own_heap(cv) {
            return;
        }

        // (5) Substitute work_ref → cv inside the call's args.
        for a in args.iter_mut() {
            Self::substitute_work_ref(a, work_ref, cv);
        }
        // Each work-ref collapsed onto `cv` is now redirected: the inner call
        // delivers into `cv` directly, so the work-ref's own buffer is orphaned.
        // Collect them and (below, once `l` is final) suppress their eager
        // allocation — without this they leak one store per call (the
        // adopt-and-re-return shape, @PLN85 cluster-462 / #462).
        let mut collapsed_refs = vec![work_ref];

        // (6) Extend the substitution backwards to
        //     EARLIER consecutive `Set(cv, Call(_))` ops (probes 02, 21).
        //     Stops at any non-Set/non-Line op (intervening stmt, If,
        //     etc.) — those are unsafe to swap through (the discard's
        //     RHS may read cv; conditional Sets need branch-aware
        //     reasoning).  Probes 03, 04, 07, 11, 25, 26, 28 remain
        //     leaky; their substitution requires extending into IR
        //     wrappers which is parser-invasive (an earlier attempt
        //     broke loft-suite/attic/scripts/87-store-leaks.loft because
        //     conditional Sets to cv interact with paired_witness in
        //     ways that a blanket "substitute every Set(cv, Call)"
        //     doesn't handle correctly).
        let mut idx = pen;
        while idx > 0 {
            idx -= 1;
            if matches!(l[idx], Value::Line(_)) {
                continue;
            }
            let earlier = l[idx].unspan_mut();
            let Value::Set(eslot, erhs) = earlier else {
                break;
            };
            if *eslot != cv {
                break;
            }
            let erhs_inner = erhs.unspan_mut();
            let Value::Call(efn, eargs) = erhs_inner else {
                break;
            };
            let efn = *efn;
            let ehidden_idx = {
                let def = self.data.def(efn);
                def.attributes().iter().enumerate().find_map(|(i, a)| {
                    if !a.hidden {
                        return None;
                    }
                    if !matches!(
                        &a.typedef,
                        Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
                    ) {
                        return None;
                    }
                    Some(i)
                })
            };
            let Some(ei) = ehidden_idx else { break };
            if eargs.len() <= ei {
                break;
            }
            let ework_ref = match eargs[ei].unspan() {
                Value::Var(v) => *v,
                _ => break,
            };
            if ework_ref == cv {
                continue;
            }
            let enm = self.vars.label(ework_ref);
            if !enm.starts_with("__ref_") && !enm.starts_with("__rref_") {
                break;
            }
            // (4b) as above: an earlier call that reads `cv` must not build into it.
            if Self::args_read_var(eargs, ei, cv) {
                break;
            }
            for a in eargs.iter_mut() {
                Self::substitute_work_ref(a, ework_ref, cv);
            }
            collapsed_refs.push(ework_ref);
        }

        self.suppress_collapsed_workrefs(l, collapsed_refs);
    }

    /// Does a call READ `cv` — any argument but the return buffer at `buf` naming it?  Handed
    /// `cv` as its buffer, such a call would build its answer into the record it reads.
    fn args_read_var(args: &[Value], buf: usize, cv: u16) -> bool {
        args.iter().enumerate().any(|(k, a)| {
            let mut reads = false;
            if k != buf {
                a.walk(&mut |n| {
                    if matches!(n.unspan(), Value::Var(x) if *x == cv) {
                        reads = true;
                    }
                });
            }
            reads
        })
    }

    /// A work-ref collapsed onto `cv` (its inner call now delivers into `cv`
    /// directly) no longer owns a store, so suppress its eager buffer
    /// allocation.  For a VECTOR work-ref `skip_free` flips
    /// `gen_set_first_vector_null` to the no-alloc `OpInitRefSentinel` path and
    /// tells scope analysis there is nothing to free — closing the
    /// adopt-and-re-return leak (#462) at its source instead of minting then
    /// orphaning a store.
    ///
    /// VECTOR-only on purpose: a Reference/struct-Enum work-ref is initialised
    /// through `gen_set_first_ref_*` (a deep-COPY path, not the sentinel
    /// branch), where its store is genuinely live and already freed balanced by
    /// scope analysis (the `render_struct(p) -> Canvas` shape).  Marking
    /// THAT skip_free both skips a real alloc and suppresses a real free →
    /// leak.  Skip a work-ref that still has any live use (a defensive guard; a
    /// freshly-minted call buffer never does).
    pub(super) fn suppress_collapsed_workrefs(&mut self, l: &[Value], refs: Vec<u16>) {
        for w in refs {
            if matches!(self.vars.tp(w), Type::Vector(_, _)) && !Self::ir_var_has_live_use(l, w) {
                self.vars.set_skip_free(w);
            }
        }
    }

    /// General NRVO collapse for the "adopt → mutate in place → return" shape
    /// (`t = base(); t += …; t` — the @PLN85 cluster-462 merge / `game_items()`
    /// case, #462).  The penultimate-op fast path in `nrvo_collapse_tail_set`
    /// misses it because the call defining `cv` is followed by in-place
    /// mutation before the tail.  When `cv` has EXACTLY ONE defining
    /// `Set(cv, Call(fn, [..__ref_N..]))` and it sits at the TOP LEVEL of the
    /// body, redirect that call's hidden buffer arg onto `cv` (the promoted
    /// retbuf) so the inner call delivers there directly — no orphaned buffer.
    /// Returns the collapsed work-ref(s) for the caller's skip_free pass.
    ///
    /// Guarded against the conditional-reassign hazard the penultimate chain
    /// documents (a blanket substitution broke `87-store-leaks.loft`): a SECOND
    /// defining `Set(cv, Call)` ANYWHERE — including nested in an `if`/loop arm
    /// — means `cv` may be conditionally re-defined, so leave it untouched.  A
    /// sole defining call that is itself nested (assigned only inside a branch)
    /// is also skipped: redirecting a conditionally-run delivery into the
    /// retbuf is unsound.
    pub(super) fn nrvo_collapse_defining_call(&self, l: &mut [Value], cv: u16) -> Vec<u16> {
        // VECTOR returns only.  The adopt-then-mutate-then-return shape is
        // proven safe for a vector tail (`t = base(); t += …; t`): the in-place
        // mutations append, never re-own.  A STRUCT (Reference/Enum) tail of the
        // same syntactic shape (`rs = new(); rs.f = …; rs`) instead OVERWRITES
        // owned fields after the defining call, and redirecting that call into
        // the retbuf perturbs the field-overwrite free ordering (a small Sim
        // field leak in the crawler).  That case is a separate, harder shape —
        // left on its existing (correct) delivery path until proven.
        if !matches!(self.vars.tp(cv), Type::Vector(_, _)) {
            return Vec::new();
        }
        // Count EVERY assignment to `cv` (`Set(cv, _)` with ANY rhs, incl.
        // nested in `if`/loop arms), and note the FIRST top-level buffer-call
        // assignment.  `cv` is eligible ONLY when it is assigned exactly once —
        // its defining buffer call — and that lone assignment is at the top
        // level.  A second assignment anywhere means `cv` is conditionally
        // re-defined (`best = mon_none(); … if … { best = cand } … best`, where
        // `cand` is a borrowed view): redirecting the first call into the retbuf
        // and freeing nothing would orphan the buffer the later value never
        // wrote.  Counting ALL assignments (not just call-assignments) is what
        // separates the safe merge shape from this hazard — a `cv = view`
        // re-define is a `Set(cv, Var)`, invisible to a call-only count.
        // …or assigned SEVERAL times, every one of them a top-level buffer call
        // (`x = mk(32); x = mk(34); if c { x } else { p }`): each call fills the buffer in
        // turn, as the bare tail's chain hands each one the local.  Left with their own work
        // buffers, each bind pointed the renamed local at another store, and the last of
        // them was answered where the caller's buffer was expected and freed by nobody
        // (loft#2991).
        let mut assigns = 0usize;
        let mut top_level: Vec<usize> = Vec::new();
        for (idx, op) in l.iter().enumerate() {
            assigns += Self::count_cv_assignments(op, cv);
            if self.buffer_call_workref(op, cv).is_some() {
                top_level.push(idx);
            }
        }
        // A nested assignment, a bare view bind or a literal among them: unsafe, or nothing
        // to redirect.
        if assigns == 0 || assigns != top_level.len() {
            return Vec::new();
        }
        // A call that READS the local is not handed it as its buffer: the callee may clear
        // the buffer before it reads the argument living there (`x = w(x)`).
        if top_level.len() > 1
            && top_level
                .iter()
                .any(|&idx| matches!(l[idx].unspan(), Value::Set(_, rhs) if rhs.reads_var(cv)))
        {
            return Vec::new();
        }
        let mut collapsed = Vec::new();
        for idx in top_level {
            // Re-resolve the work-ref against the (mutable) node, then substitute.
            let Some(work_ref) = self.buffer_call_workref(&l[idx], cv) else {
                continue;
            };
            if let Value::Set(_, rhs) = l[idx].unspan_mut()
                && let Some(call) = Self::defining_call_mut(rhs)
                && let Value::Call(_, args) = call.unspan_mut()
            {
                for a in args.iter_mut() {
                    Self::substitute_work_ref(a, work_ref, cv);
                }
                collapsed.push(work_ref);
            }
        }
        collapsed
    }

    /// The call a bind's value IS: the value itself, or the call a `?? return` block binds
    /// to the temp it answers (`{ _ncr_1 = f(…, __ref_1); if absent { return … }; _ncr_1 }`)
    /// — the guard only leaves, so the bind holds that call's answer and nothing else
    /// (@PLN236 P2-D5: the call kept its own work ref, the bind took that store into the
    /// return buffer, and the store the caller passed was never the one answered).  Any
    /// other value answers `None`: nothing to redirect.
    fn defining_call(v: &Value) -> Option<&Value> {
        match v.unspan() {
            Value::Call(..) => Some(v),
            Value::Block(bl)
                if bl.name == "ncr"
                    && !crate::env_once!(std::env::var_os("LOFT_NO_NCR_COLLAPSE").is_some()) =>
            {
                let Some(Value::Var(t)) = bl.operators.last().map(Value::unspan) else {
                    return None;
                };
                bl.operators.iter().find_map(|o| match o.unspan() {
                    Value::Set(x, rhs) if x == t && matches!(rhs.unspan(), Value::Call(..)) => {
                        Some(&**rhs)
                    }
                    _ => None,
                })
            }
            _ => None,
        }
    }

    fn defining_call_mut(v: &mut Value) -> Option<&mut Value> {
        if matches!(v.unspan(), Value::Call(..)) {
            return Some(v);
        }
        let Value::Block(bl) = v.unspan_mut() else {
            return None;
        };
        if bl.name != "ncr" || crate::env_once!(std::env::var_os("LOFT_NO_NCR_COLLAPSE").is_some())
        {
            return None;
        }
        let Some(Value::Var(t)) = bl.operators.last().map(Value::unspan) else {
            return None;
        };
        let t = *t;
        bl.operators.iter_mut().find_map(|o| match o.unspan_mut() {
            Value::Set(x, rhs) if *x == t && matches!(rhs.unspan(), Value::Call(..)) => {
                Some(&mut **rhs)
            }
            _ => None,
        })
    }

    fn count_cv_assignments_in(l: &[Value], cv: u16) -> usize {
        l.iter().map(|op| Self::count_cv_assignments(op, cv)).sum()
    }

    /// Recursively count assignments to slot `cv` — every `Set(cv, _)` /
    /// `TuplePut(cv, …)`, with ANY right-hand side, anywhere in `node`
    /// (including nested `if`/loop arms).  In-place mutation of `cv` (vector
    /// append, struct field write) is NOT an assignment to `cv`'s slot, so it
    /// is correctly not counted.  `nrvo_collapse_defining_call` uses this to
    /// fire only when `cv` is assigned exactly once.
    fn count_cv_assignments(node: &Value, cv: u16) -> usize {
        let here = matches!(node.unspan(), Value::Set(s, _) | Value::TuplePut(s, _, _) if *s == cv);
        let children = match node {
            Value::Set(_, b) | Value::TuplePut(_, _, b) | Value::Drop(b) | Value::Yield(b) => {
                Self::count_cv_assignments(b, cv)
            }
            // What an earlier exit binds (`return { r = f(1, r); r }`) never reaches the tail.
            Value::Return(_) => 0,
            Value::Span(b) => Self::count_cv_assignments(&b.1, cv),
            Value::Call(_, a)
            | Value::CallRef(_, a)
            | Value::Insert(a)
            | Value::Tuple(a)
            | Value::Parallel(a) => a.iter().map(|x| Self::count_cv_assignments(x, cv)).sum(),
            Value::Block(bl) | Value::Loop(bl) => bl
                .operators
                .iter()
                .map(|o| Self::count_cv_assignments(o, cv))
                .sum(),
            Value::If(c, t, f) => {
                Self::count_cv_assignments(c, cv)
                    + Self::count_cv_assignments(t, cv)
                    + Self::count_cv_assignments(f, cv)
            }
            Value::Iter(_, a, b, c) => {
                Self::count_cv_assignments(a, cv)
                    + Self::count_cv_assignments(b, cv)
                    + Self::count_cv_assignments(c, cv)
            }
            _ => 0,
        };
        usize::from(here) + children
    }

    /// Read-only probe: if `node` is `Set(cv, Call(fn, args))` whose callee has
    /// a hidden heap buffer attribute filled by a parser-internal
    /// `__ref_N`/`__rref_N` work-ref distinct from `cv`, return that work-ref.
    /// Mirrors steps (3)–(4) of `nrvo_collapse_tail_set`'s fast path without
    /// mutating, so it can drive both detection and the redirect.
    fn buffer_call_workref(&self, node: &Value, cv: u16) -> Option<u16> {
        let Value::Set(slot, rhs) = node.unspan() else {
            return None;
        };
        if *slot != cv {
            return None;
        }
        let Value::Call(fn_nr, args) = Self::defining_call(rhs)?.unspan() else {
            return None;
        };
        let def = self.data.def(*fn_nr);
        let i = def.attributes().iter().position(|a| {
            a.hidden
                && matches!(
                    &a.typedef,
                    Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
                )
        })?;
        let work_ref = match args.get(i)?.unspan() {
            Value::Var(v) => *v,
            _ => return None,
        };
        if work_ref == cv {
            return None;
        }
        let nm = self.vars.label(work_ref);
        (nm.starts_with("__ref_") || nm.starts_with("__rref_")).then_some(work_ref)
    }

    /// True when `v` appears in `l` as anything other than its own
    /// null-init `Set(v, Null)` — i.e. a live read (`Var(v)`) or a real
    /// store-producing reassignment (`Set(v, non-null)`).  Used by
    /// `nrvo_collapse_tail_set` to confirm a collapsed work-ref is fully
    /// dead before suppressing its allocation/free (skipping the free of a
    /// still-live owned ref would itself leak).
    pub(super) fn ir_var_has_live_use(l: &[Value], v: u16) -> bool {
        fn walk(val: &Value, v: u16) -> bool {
            match val {
                Value::Var(x) => *x == v,
                // `Set(v, Null)` is the work-ref's own init — not a live use;
                // any other `Set(v, …)` allocates/writes into it (live).
                Value::Set(slot, body) | Value::TuplePut(slot, _, body) => {
                    (*slot == v && !matches!(body.unspan(), Value::Null)) || walk(body, v)
                }
                Value::Return(b) | Value::Drop(b) | Value::Yield(b) => walk(b, v),
                Value::Span(b) => walk(&b.1, v),
                Value::Call(_, args)
                | Value::CallRef(_, args)
                | Value::Insert(args)
                | Value::Tuple(args)
                | Value::Parallel(args) => args.iter().any(|a| walk(a, v)),
                Value::Block(bl) | Value::Loop(bl) => bl.operators.iter().any(|op| walk(op, v)),
                Value::If(c, t, f) => walk(c, v) || walk(t, v) || walk(f, v),
                Value::Iter(_, a, b, c) => walk(a, v) || walk(b, v) || walk(c, v),
                _ => false,
            }
        }
        l.iter().any(|op| walk(op, v))
    }

    /// Walk past `Span` / `Return` wrappers to find a tail `Var(v)`.
    /// Used by `nrvo_collapse_tail_set` to recognise the two shapes the
    /// parser produces for "the body returns variable `v`".
    /// The operator list of a value-yielding BLOCK tail, so a collapse aimed at a block's own
    /// tail can be run on the list that actually holds it.
    ///
    /// `None` for every other tail shape, and for a `Void` / `Never` block — a block that
    /// yields nothing has no tail value to deliver.
    fn tail_block_ops(v: &mut Value) -> Option<&mut Vec<Value>> {
        match v {
            Value::Span(b) => Self::tail_block_ops(&mut b.1),
            Value::Return(inner) => Self::tail_block_ops(inner),
            Value::Block(bl) if !matches!(bl.result.base(), Type::Void | Type::Never) => {
                Some(&mut bl.operators)
            }
            Value::Insert(ops) => Some(ops),
            _ => None,
        }
    }

    pub(super) fn tail_var(v: &Value) -> Option<u16> {
        match v.unspan() {
            Value::Var(v) => Some(*v),
            Value::Return(inner) => Self::tail_var(inner),
            _ => None,
        }
    }
}
