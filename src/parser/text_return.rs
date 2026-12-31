// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! Returning a text: whether the tail owns its bytes or views a store, and the caller's buffer a
//! function takes when it must hand the text over.

use super::control::{FORWARD_CALL, is_match_wrapper};
use super::{DefType, Parser, Type, Value, v_block, v_set};
use crate::data::Deps;
use crate::variables::VarName;

/// @PLN85 text-return analysis framework (SHADOW — not yet wired to codegen).
///
/// The ONE property behind the stacked per-shape promotion predicates (2d
/// native-call, 3a view-of-local, 3b user-call, 3c if/match arm) and the p281
/// borrow exclusion: *does a text return TAIL deliver a fresh OWNED text (→
/// promote to a hidden `&text` caller buffer) or BORROW a caller-owned value
/// (→ forward the borrow, never promote)?*  `classify_text_return` is the pure
/// selector; `OwnedVia`/`BorrowVia` record WHICH shape produced the verdict so
/// the corpus can verify it.  Verified beside the tests (via the `LOFT_TRA_DUMP`
/// dump) before any codegen switch — see
/// `plans/85-store-lifetime-retirement/probes/text-tail-return/framework/`.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum TextReturn {
    /// Fresh owned text — promote the return to a hidden `&text` caller buffer.
    Owned(OwnedVia),
    /// A borrow of a caller-owned value — forward it, do NOT promote.
    Borrow(BorrowVia),
    /// Not a promotable text-return shape: a literal-only tail, or a shape
    /// whose leak (if any) is NOT in the return delivery (a consumed local, a
    /// native-internal buffer) — the framework points AWAY from return promotion.
    Plain,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum OwnedVia {
    /// Native text-dest call in tail position (`u.to_json()`) — attempt 2d.
    NativeCall,
    /// User fn call that itself delivers owned text (`inner()`) — slice 3b.
    UserCall,
    /// Text field/index view of a LOCAL composite built in this body
    /// (`a.v.0`, `d.ts[0]`) — slice 3a.
    ViewOfLocal,
    /// A user fn call that returns a forward-borrow of a VISIBLE param
    /// (`extract(p) -> text["p"]`), but where THIS call site fills that param
    /// with a LOCAL composite built here (`extract(Pair{…})` / `extract(pr)`).
    /// The borrow is of a value that dies with this frame, so the tail is
    /// materialised (copied) into the promoted `&text` buffer before the local
    /// is freed — owned, exactly like [`ViewOfLocal`], just delivered through a
    /// call.  Distinct variant so `tret_bind_ok` can gate it on a BACKWARD-ref
    /// callee (same pass-stability rule as `UserCall`); the direct
    /// `ViewOfLocal` needs no such gate.  @PLN85 p54_b6.
    ViewOfLocalCall,
    /// An `if`/`match` (match lowers to `If`) with an owned-text arm — slice 3c.
    IfMatchArm,
    /// A built-up local text — accumulator / interpolation / literal-concat /
    /// rebind — delivered as the tail var; `text_return` already promotes these.
    BuiltLocal,
    /// A TUPLE-constructor return (`return (x.to_text(), "mid", …)`) at least
    /// one of whose text elements delivers owned text — p329/p330_pair.  Needs
    /// per-element `&text` buffer promotion (the `__ret_text_N` hoist).
    TupleElement,
    /// A fn-REF call in tail position (`f(42)`, `g.fmt(42)` — `Value::CallRef`)
    /// delivering owned text — p227.  Promotable, but the fn-ref dispatch ABI
    /// is adaptive, so the wiring must keep it uniform.
    FnRefCall,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum BorrowVia {
    /// A text field-view rooted at a caller-owned ARGUMENT (`fn f(p) { p.a }`).
    Argument,
    /// A call to a fn that itself returns an argument-borrow (`f(s){ g(s) }`,
    /// `g(s) -> text["s"]`) — the p281 shape; promoting it breaks the forward.
    ForwardArg,
}

impl TextReturn {
    /// Stable label for the `LOFT_TRA_DUMP` shadow dump + corpus verification.
    pub(crate) fn label(self) -> &'static str {
        match self {
            TextReturn::Owned(OwnedVia::NativeCall) => "Owned:NativeCall",
            TextReturn::Owned(OwnedVia::UserCall) => "Owned:UserCall",
            TextReturn::Owned(OwnedVia::ViewOfLocal) => "Owned:ViewOfLocal",
            TextReturn::Owned(OwnedVia::ViewOfLocalCall) => "Owned:ViewOfLocalCall",
            TextReturn::Owned(OwnedVia::IfMatchArm) => "Owned:IfMatchArm",
            TextReturn::Owned(OwnedVia::BuiltLocal) => "Owned:BuiltLocal",
            TextReturn::Owned(OwnedVia::TupleElement) => "Owned:TupleElement",
            TextReturn::Owned(OwnedVia::FnRefCall) => "Owned:FnRefCall",
            TextReturn::Borrow(BorrowVia::Argument) => "Borrow:Argument",
            TextReturn::Borrow(BorrowVia::ForwardArg) => "Borrow:ForwardArg",
            TextReturn::Plain => "Plain",
        }
    }

    /// True when this owned return is delivered by the `__tret` bind-and-promote.
    ///
    /// Scoped to the FORWARD-REFERENCE-SAFE verdicts:
    /// - `ViewOfLocal` — a field/index view resolves to `OpGetText` on PASS 1,
    ///   so the buffer lands in the signature before any forward-ref caller is
    ///   compiled (verified: `fref_view`).
    /// - `NativeCall` — a native text-dest CALL tail (attempt 2d).  A method
    ///   call resolves only on PASS 2, so this binds pass-2-only in practice
    ///   (identical to 2d) and carries 2d's latent forward-ref limitation.
    ///
    /// - `UserCall` — a user-fn text CALL tail, but the callee-side gate in
    ///   `tret_bind_ok` additionally restricts it to a BACKWARD reference (callee
    ///   defined before this fn).  A forward-referenced callee classifies `Plain`
    ///   on pass 1 (its return type is unresolved there) and `UserCall` on pass 2,
    ///   so promoting it pass-2-only diverges the ABI and crashes a forward-ref
    ///   caller ("Too few parameters" — the viewer/p281 class).  A backward ref is
    ///   `UserCall` on BOTH passes → pass-stable → safe.
    ///
    /// `IfMatchArm` is delivered by the per-arm accumulator (`push_text_arms_into`).
    /// `BuiltLocal` is already promoted by `text_return`.  `FnRefCall` promotes
    /// through the P227 adaptive hidden-`&text`-buffer fn-ref ABI (a `CallRef`
    /// tail is structurally stable across passes, so it needs no backward-ref
    /// gate).  `TupleElement` still needs its own per-element delivery.  The
    /// forward-ref `UserCall` case (and generic-monomorph callees, whose def_nr
    /// is minted pass-2 and so reads as forward) await the signature pre-pass.
    fn wants_tret_bind(self) -> bool {
        matches!(
            self,
            TextReturn::Owned(
                OwnedVia::NativeCall
                    | OwnedVia::ViewOfLocal
                    | OwnedVia::ViewOfLocalCall
                    | OwnedVia::UserCall
                    | OwnedVia::FnRefCall
            )
        )
    }
}

/// @PLN85 D-own-1 — the delivery mechanism for a `Type::Reference` (struct) return,
/// the Reference counterpart of [`Delivery`]. Two mechanisms keyed on the deps fact:
/// rename the tail's work-ref(s) onto `__retbuf`, or materialise-copy a tail that
/// borrows a LOCAL (#306) before it escapes. (The nullable-unwrap tail is handled by
/// its own earlier `block_result` arm and is NOT routed here.)
/// @PLN85 D-own-1 — the per-var verdict for `text_return`'s promotion of a
/// return-dep variable (see `classify_text_dep`).
enum TextDep {
    /// Already an attribute — record its index in the return dep.
    Attr(u16),
    /// Captured closure var — read from the closure record; never promoted.
    SkipCaptured,
    /// A tuple LOCAL — no hoist; the B5-L3 temp covers the copy.
    SkipTupleLocal,
    /// A non-argument LOCAL (loft#771) — no hoist; promoting it would hand the
    /// free obligation to a caller that never receives the store.
    SkipOwnedLocal,
    /// A text local in a function that already carries a work buffer (loft#1113)
    /// — no hoist; the fn-ref call ABI passes exactly one, so a second is
    /// unreachable through it.
    SkipSecondTextBuf,
    /// A text local — promote to a hidden `RefVar(Text)` work-buffer param.
    PromoteHidden,
    /// Any other dep type — promote as a plain (visible) parameter.
    PromotePlain,
}

impl Parser {
    /// @PLN85 D-own-1 — the per-var verdict of `text_return`'s promotion loop,
    /// as a PURE selector (the classify/apply split `classify_vector_delivery` /
    /// `classify_reference_delivery` use for tail shapes, applied to the per-var
    /// rule ladder).  One variant per documented rule; `text_return` applies.
    fn classify_text_dep(&self, v: u16) -> TextDep {
        let n = self.vars.name(v);
        // A name that is already an attribute records its index in the return
        // dep (dedup at the apply site).
        if let Some(a) = self.data.def(self.context).attr_names.get(n) {
            return TextDep::Attr(*a as u16);
        }
        // A captured text variable is read from the closure record at runtime —
        // it must NOT become a hidden RefVar(Text) work-buffer argument (that
        // would shift `__closure` to a wrong stack position).
        if self.captured_names.iter().any(|(name, _)| name == n) {
            return TextDep::SkipCaptured;
        }
        // `@FR-L-CapWrite` — a text LOCAL a closure writes is boxed into a cell
        // (`flip_scalars_to_box_types`), the one place both the frame and the closure write.
        // As the hidden `&text` return buffer it would stay unboxed and the closure would
        // write its own copy (loft#2297), so it stays a local, delivered by copy like
        // `SkipOwnedLocal`.  The list is filled as each lambda is parsed, before the tail
        // asks, on both passes.
        if !self.vars.is_argument(v)
            && self
                .data
                .def(self.context)
                .scalars_to_box()
                .iter()
                .any(|s| s == n)
        {
            return TextDep::SkipOwnedLocal;
        }
        // `@FR-R-TextBorrow` — a `for` loop's own variable stays a local, delivered by copy:
        // promoted to the return buffer it would be copied INTO on every turn (the caller's
        // `&text`), where left a local a walk over a vector of texts borrows each element
        // instead (server `Request.header`, `return h[wl + 1..].trim()` inside
        // `for h in self.headers`).  `was_loop_var` is set by the loop header, which the
        // parser meets before any `return` in its body, on both passes.
        if self.vars.was_loop_var(v) && !self.vars.is_argument(v) {
            return TextDep::SkipOwnedLocal;
        }
        let tp = self.vars.tp(v);
        // A text local promotes to a HIDDEN RefVar(Text) out-param buffer.
        // @PLN25 DN1 (#487 / 449): `.base()` peel — an `Optional(Text)` local
        // shares `Text`'s storage (a null `text?` is the null text in the same
        // slot), so it hoists to the SAME hidden buffer.  Without the
        // peel it fell to the plain-VALUE promotion below and call sites
        // pushed a `null` placeholder into a frame laid out for a work buffer
        // (`realloc(): invalid next size` in the multiplayer/ws consumers).
        if matches!(tp.base(), Type::Text(_)) {
            // loft#1113 — one text work buffer per lambda, and the first asker
            // takes it (`holds_text_work_buf`).  Two promotions can meet in one
            // body: `parse_return` promotes at the `return`, and the block tail
            // promotes the `??` / `?` / `if` accumulator afterwards.
            if self.holds_text_work_buf() {
                TextDep::SkipSecondTextBuf
            } else {
                TextDep::PromoteHidden
            }
        } else if matches!(tp, Type::Tuple(_)) {
            // A tuple local must NOT hoist to a parameter — call sites
            // would push a 12-byte null DbRef where the slot is 16+ bytes per
            // text element, corrupting the callee frame.  The dep drops; the
            // B5-L3 `__ret_N` deep-copy temp (scopes.rs) covers the value.
            TextDep::SkipTupleLocal
        } else if !self.vars.is_argument(v) {
            // A LOCAL must not be promoted.  Promotion makes it an ARGUMENT, and an
            // argument is the caller's to free — but the caller was never handed this
            // store: `add_defaults` fills a promoted slot with `null` unless the callee
            // writes into it (NRVO), which a freshly-allocated record does not.  So the
            // record the function itself allocated is orphaned, once per call, for as
            // long as the program runs (loft#771: 5000 calls retained 5000 records).
            // Dropping the dep leaves it a local, so `get_free_vars` frees it — and the
            // returned text does not need it, because a text return is delivered by
            // COPY into the caller's `&text` buffer.  Routing the same field read
            // through a local first (`x = v.nm; return x;`) always did exactly this and
            // freed, which is what says the promotion was never load-bearing.
            //
            // The verdict must read only PASS-STABLE facts.  Keying it on ownership
            // (`deps.is_empty()`) looked sharper and was not: deps accumulate while a
            // body parses, so a var could read as owned on pass 1 and borrowed on
            // pass 2 — the attribute then appeared on pass 2 only, which is the
            // cross-pass divergence the H5 two-pass contract exists to catch.
            // `is_argument` is stable, because a var promoted on an earlier pass is
            // an attribute and takes the `Attr` branch above.
            TextDep::SkipOwnedLocal
        } else {
            // Any other dep type promotes as a plain (visible) parameter.
            TextDep::PromotePlain
        }
    }

    /// Does the LAMBDA being parsed already carry a hidden `RefVar(Text)` work
    /// buffer?
    ///
    /// A lambda takes at most ONE, because that is what the fn-ref call ABI
    /// passes.  A call site holding a fn-typed slot cannot know which lambda is
    /// in it, so it injects exactly one buffer and the callee either uses it or
    /// has it popped (`State::fn_call_ref`).  A callee carrying TWO leaves the
    /// frame one DbRef span short, and the callee then reads its `__closure`
    /// slot from the wrong offset (loft#1113).
    ///
    /// So the FIRST promotion to ask for a buffer takes it, and every later text
    /// local stays a local — its value is delivered by copy into the caller's
    /// `&text` buffer, which is what `SkipOwnedLocal` already describes for a
    /// local it declines to hoist.
    ///
    /// Scoped to lambdas, and the narrowness is measured rather than cautious: a
    /// NAMED function's call sites lower against a known signature and carry as
    /// many buffers as it declares, and applying the rule to them instead moved
    /// five suite results (`float=0.25` came back `0` through the sqlite
    /// bridges).  A named function that shares a fn-ref's signature does reach
    /// the generated dispatch arm, which forwards one buffer twice and fails to
    /// compile — that is a separate, older defect and is not cured here.
    ///
    /// The verdict is pass-stable: a var promoted on pass 1 is an attribute by
    /// pass 2 and takes `classify_text_dep`'s `Attr` branch, so it re-acquires the
    /// same buffer rather than asking for a new one.
    /// Mint the hidden `&text` work buffers a fn-ref call of this signature must carry,
    /// and answer their variables.
    ///
    /// A `&text` is a pointer into the CALLER's frame, so only the caller can supply a
    /// buffer that outlives the call — and a call through a fn-typed slot cannot know which
    /// function the slot holds.  So it mints what the widest candidate of that signature
    /// could want and `State::fn_call_ref` trims the frame to what the actual target
    /// declares (loft#1116).
    ///
    /// **Every site that builds a text-returning `CallRef` must mint through here.**  The
    /// trim is computed from the same count, so a site that mints fewer has a REAL buffer
    /// trimmed away, and the callee then reads its `__closure` from the wrong offset — a
    /// corrupt `DbRef` rather than a diagnostic.
    ///
    /// The count grows between the passes where a wider function stands below this body, so
    /// only the FIRST buffer draws from the numbering the two passes share, on both of them.
    /// The others are pass 2's own ([`crate::variables::Function::work_text_p2`]): drawn from
    /// `__work_N`, they shifted it, and a buffer pass 1 had made this function's own `&text`
    /// return buffer was handed on as a text.
    /// [`Self::push_fnref_text_buffers`] builds the argument blocks on pass 2.
    pub(crate) fn fnref_text_buffer_vars(&mut self, params: usize, ret: &Type) -> Vec<u16> {
        let n = self.data.fnref_text_buffers(params, ret);
        let mut out = Vec::with_capacity(n);
        if n > 0 {
            out.push(self.vars.work_text(&mut self.lexer));
        }
        if !self.first_pass {
            out.extend((1..n).map(|_| self.vars.work_text_p2(&mut self.lexer)));
        }
        out
    }

    /// Append one `OpCreateStack` argument block per buffer from
    /// [`Self::fnref_text_buffer_vars`], cleared so a loop iteration starts fresh.
    ///
    /// Order matters and is the callee's: visible parameters, then work buffers, then the
    /// closure `fn_call_ref` reads out of the fn-ref slot.
    pub(crate) fn push_fnref_text_buffers(&mut self, args: &mut Vec<Value>, work_vars: &[u16]) {
        let ref_def = self.data.def_nr("reference");
        for &wv in work_vars {
            let create = self.cl("OpCreateStack", &[Value::Var(wv)]);
            args.push(v_block(
                vec![crate::data::v_set(wv, Value::Text(String::new())), create],
                Type::Reference(ref_def, Deps::frame1(wv)),
                "cref_work_buf",
            ));
        }
    }

    /// The variable of the one hidden text buffer a LAMBDA already holds — the `__work_ret`
    /// the fn-ref ABI hands it, or a buffer an earlier promotion in the same body took —
    /// or `None` for a named function or a lambda that has none yet.  The tail promotions
    /// read it as their pass-2 gate: a lambda whose `return` took the buffer on pass 1
    /// never minted an `__acc` / `__tret` attribute, so the attribute-based gate declined
    /// on pass 2 and the tail was never rewritten at all.
    pub(super) fn lambda_text_buffer_var(&self) -> Option<u16> {
        if !self.holds_text_work_buf() {
            return None;
        }
        let def = self.data.def(self.context);
        def.attributes()
            .iter()
            .find(|a| {
                a.hidden && matches!(&a.typedef, Type::RefVar(t) if matches!(**t, Type::Text(_)))
            })
            .map(|a| self.vars.var(a.var_name()))
            .filter(|&v| v != u16::MAX)
    }

    fn holds_text_work_buf(&self) -> bool {
        self.data
            .def(self.context)
            .label()
            .starts_with("n___lambda_")
            && self.data.def(self.context).text_work_buffers() > 0
    }

    pub(crate) fn text_return(&mut self, ls: &[u16]) {
        // @PLN25 slice (c): peel `Optional` — a `-> text?` function needs the SAME
        // work-buffer conversion (`RefVar(Text)` hidden out-param + `__ret_N` capture) as
        // `-> text`; without it a `text?` tail whose arm is a concat/work-var fell to the
        // `Return(Null)` synthesis (the value was freed and null returned). The `?` is
        // re-applied when the returned type is rewritten below.
        let (mut dep, ret_is_optional) =
            match &self.data.definitions[self.context as usize].returned {
                Type::Text(cur) => (cur.clone(), false),
                Type::Optional(inner) if matches!(**inner, Type::Text(_)) => {
                    let Type::Text(cur) = &**inner else {
                        unreachable!()
                    };
                    (cur.clone(), true)
                }
                _ => return,
            };
        {
            // @PLN85 D-own-1 — classify ONCE per var (the pure selector), then
            // apply the one mechanism per verdict.  The rule rationale lives on
            // the `TextDep` variants; the arms carry only emission mechanics.
            for v in ls {
                match self.classify_text_dep(*v) {
                    TextDep::Attr(a) => {
                        if !dep.contains(&a) {
                            dep.push(a);
                        }
                        // @PLN85 — a var already registered as a HIDDEN
                        // RefVar(Text) work-buffer attribute (promoted on an
                        // earlier pass — the pass-1 `__tret` bind) must
                        // re-acquire the RefVar var-type + argument marking so
                        // pass 2 lowers its body as the promoted buffer, not a
                        // plain text.  Without this the both-pass `__tret` bind
                        // double-classifies (the empty-return bug 2d dodged by
                        // staying pass-2-only); WITH it the bind is
                        // signature-consistent, fixing forward-reference callers.
                        let promoted_buf = {
                            let at = &self.data.def(self.context).attributes()[a as usize];
                            at.hidden && matches!(at.typedef, Type::RefVar(_))
                        };
                        if promoted_buf {
                            self.vars.become_argument(*v);
                            self.vars
                                .set_type(*v, Type::RefVar(Box::new(Type::Text(Deps::none()))));
                        }
                    }
                    TextDep::SkipCaptured
                    | TextDep::SkipTupleLocal
                    | TextDep::SkipOwnedLocal
                    | TextDep::SkipSecondTextBuf => {
                        // SkipTupleLocal: the dep drops on purpose — the
                        // return type loses this local, which lets scopes'
                        // B5-L3 single-text branch deep-copy the tail into a
                        // `__ret_N` temp before the local frees (the
                        // family one layer up; hoisting the tuple local was
                        // the wrong escape hatch — call sites would push a
                        // 12-byte null DbRef where the slot is 16+ bytes).
                    }
                    // loft#1616 — pass 2 FOLLOWS pass 1 for an author's local (loft#1099's
                    // rule): a promotion grows a hidden `&text` PARAMETER, so a verdict pass 1
                    // did not reach would move a signature pass 1 already published.  A local
                    // pass 1 promoted arrives here as `Attr`; one reaching this arm on pass 2
                    // was not, and is delivered by copy like `SkipSecondTextBuf`.  The tail's
                    // dep LIST is what differs between passes (`a ?? b ?? "d"` lists `a` on
                    // pass 1 and `b` on pass 2 from a byte-identical body).  A compiler temp
                    // (`__tret`, `___acc`) is minted on the pass that promotes it, so it is not
                    // gated — unless pass 1 already published a hidden text buffer under another
                    // name.  A pooled work text is a compiler temp whose NUMBER follows the pool
                    // (`__work_4` on pass 1, `__work_3` on pass 2 once a capture changes which
                    // buffers are free), so promoting it again grew a second `&text` parameter
                    // pass 1 never published: the attribute and variable orders crossed and the
                    // interpreter wrote the result through a corrupted buffer (loft#2286).
                    //
                    // So a compiler temp follows pass 1 too: on pass 2 it is promoted only where
                    // pass 1 promoted it, which arrives as `Attr`.  Pass 1 can promote nothing at
                    // all where it could not type the tail — a `match` whose subject's type is
                    // declared lower in the file or in a later module is left an "unresolved
                    // match" there — and promoting a `__work_N` of its arms on pass 2 alone grew
                    // the signature after a caller above had been lowered against it: the H5
                    // contract's abort, or with the check gone, a call one argument short.  A
                    // `force_tret` definition is the exception: the targeted promotion after
                    // pass 2 has DECIDED its buffer and patches every caller (Phase B).  So is a
                    // definition pass 1 never parsed (a generic instance): pass 2 is its first.
                    TextDep::PromoteHidden
                        if !self.first_pass
                            && self.context < self.pass1_defs
                            && !self.force_tret.contains(&self.context) => {}
                    TextDep::PromoteHidden => {
                        let n = self.vars.name(*v);
                        let a = self.data.add_attribute(
                            &mut self.lexer,
                            self.context,
                            n,
                            Type::RefVar(Box::new(Type::Text(Deps::none()))),
                        );
                        // Zero-cost: mark the work-buffer HIDDEN so it rides the
                        // same adaptive hidden-return-buffer dispatch struct/vector use
                        // (`fn_call_ref` pushes one per hidden buf — 0 for a fn with no
                        // promotable local).  This replaces the static `cref_work_buf`
                        // injection and keeps the buffer out of the fn-ref TYPE without
                        // the deps-based exclusion that wrongly dropped returned params.
                        self.data.definitions[self.context as usize].attributes[a].hidden = true;
                        self.data.definitions[self.context as usize].attributes[a].name_made =
                            self.vars.made(*v);
                        self.vars.become_argument(*v);
                        self.vars.mark_nullable_text_buffer(*v);
                        dep.push(a as u16);
                        self.vars
                            .set_type(*v, Type::RefVar(Box::new(Type::Text(Deps::none()))));
                    }
                    TextDep::PromotePlain => {
                        let n = self.vars.name(*v);
                        let tp = self.vars.tp(*v).clone();
                        let a = self
                            .data
                            .add_attribute(&mut self.lexer, self.context, n, tp);
                        self.vars.become_argument(*v);
                        dep.push(a as u16);
                    }
                }
            }
            // P227: ensure every text-returning LAMBDA has at least one
            // `RefVar(Text)` hidden work-buffer attribute so the fn-ref
            // dispatch ABI is uniform — callers always allocate exactly
            // one buffer per text-returning fn-ref call, regardless of
            // whether the assigned lambda's body uses formatting.
            // Limited to lambdas (`n___lambda_*` prefix); the fix matches
            // the trio used by the existing text_return arm above:
            // (1) add_attribute, (2) create_var, (3) become_argument.
            // Gated on first_pass to avoid duplicate-add on the second
            // pass; the second-pass `__closure` injection (if any)
            // happens later in parse_lambda so the trailing position is
            // preserved.
            // Only LAMBDAS carry a `RefVar(Text)` work-buffer: their fn-ref
            // dispatch (control.rs) is the ONE text path that hands the callee a
            // caller-owned buffer.  Named/literal text fns return owned text (no
            // buffer) — giving them one (a reverted option) broke par
            // workers (#273) and the markdown viewer, because not every call site
            // injects the buffer.  Zero-cost: the fn-ref dispatch no longer
            // injects a text buffer (see `text_fn_ref_owned` below), so even a
            // named text fn works as a fn-value without one.
            let is_lambda = self
                .data
                .def(self.context)
                .label()
                .starts_with("n___lambda_");
            if self.first_pass && is_lambda && !self.holds_text_work_buf() {
                let work_tp = Type::RefVar(Box::new(Type::Text(Deps::none())));
                let a = self.data.add_attribute(
                    &mut self.lexer,
                    self.context,
                    "__work_ret",
                    work_tp.clone(),
                );
                // Zero-cost: hidden like the text_return buffer above, so the
                // runtime fn-ref dispatch pushes it adaptively (no static injection).
                self.data.definitions[self.context as usize].attributes[a].hidden = true;
                self.data.definitions[self.context as usize].attributes[a].name_made = true;
                let v = self.create_var(VarName::made("__work_ret"), &work_tp);
                if v != u16::MAX {
                    self.vars.become_argument(v);
                }
                dep.push(a as u16);
            }
            // ATTR space, stated rather than inherited.  Every entry collected above is
            // an ATTRIBUTE index — each is an `add_attribute` result — and
            // `Definition.returned` is the DEF-space home, which `call_dependencies`
            // reads with `as_attr_indices`.  `dep` starts as the CURRENT return type's
            // list, so without this it carries whatever space that had and the same
            // number reads as a caller FRAME variable (@FR-F-Ret).
            let dep = Deps::attrs(dep.to_vec());
            let new_ret = if ret_is_optional {
                Type::optional(Type::Text(dep))
            } else {
                Type::Text(dep)
            };
            self.data.definitions[self.context as usize].returned = new_ret;
        }
    }

    /// @PLN85 category A — re-run the text-return promotion on a freshly-minted
    /// generic MONOMORPH so it delivers through a hidden `&text` caller buffer,
    /// identical to its non-generic twin.  Monomorphs are built by IR
    /// substitution (`try_generic_instantiation`), NOT by `parse_block`, so the
    /// parse-time `do_tret_bind` + `text_return` promotion never engages and the
    /// monomorph returns an owned `String` by value (the interpreter orphans it →
    /// leak; native RAII drops it).  Both promoters couple to exactly
    /// `self.context` + `self.vars`, so we swap those two onto the monomorph,
    /// replicate the `do_tret_bind` rebind (`Set(__tret, tail); __tret`), and call
    /// the identical `text_return` — then restore.  Called from
    /// `try_generic_instantiation` BEFORE it returns `d_nr`, so the promoted
    /// signature is in place when the call site lowers its call.
    ///
    /// `parse_block` decides this in TWO mutually exclusive branches and both are
    /// replicated here: `do_tret_bind` for a CALL tail, and `do_if_acc`
    /// ([`Self::monomorph_if_acc_ok`]) for a value-yielding `if`/`match` tail, whose
    /// arms are pushed into an accumulator rather than bound as one value.  Copying
    /// only the first is what made "identical to its non-generic twin" false for
    /// every `-> T` generic: an `a?` discharge is an `If`, so it landed on the
    /// missing branch and orphaned one `String` per call (@FR-F-Ret: an instance owes its
    /// twin's delivery).
    ///
    /// Closes the BOUND/discarded cases (only the monomorph needs promoting); a
    /// RETURNED monomorph result (`run() -> text { first(nums) }`) also needs the
    /// caller to promote, which the def_nr backward-ref gate blocks (monomorph
    /// minted after the caller) — that half awaits the forward-ref pre-pass.
    /// @PLN104 — after pass 2, flag every user text-returning fn that returns `Owned`
    /// text (`use_analysis::return_ownership`) WITHOUT a hidden `&text` retbuf — the
    /// owned-by-value shape the interpreter orphans, against @FR-F-Ret. Flagged defs
    /// go into `force_tret`, which drives `targeted_tret_promotion` to re-lower them with
    /// a `&text` retbuf (`do_tret_bind` + the `a==v` renumber in `block_result`) IN PLACE
    /// and patch their callers. DEFAULT-ON — opt OUT with `LOFT_NO_TRET_FIX` (a debug escape
    /// hatch that restores the leak). `LOFT_TRET_REPORT` additionally prints each flagged
    /// def. When testing the flag directly, set `LOFT_NO_CACHE=1` (the whole-program cache
    /// is content-keyed and ignores env flags). See
    /// `doc/claude/plans/104-tret-promotion/targeted-promotion-design.md`.
    pub(crate) fn report_tret_promotions(&mut self, among: Option<&[u32]>) {
        let report = crate::env_once!(std::env::var_os("LOFT_TRET_REPORT").is_some());
        // The #568 leak fix is on by default; LOFT_NO_TRET_FIX is a debug escape hatch.
        let fix = crate::env_once!(std::env::var_os("LOFT_NO_TRET_FIX").is_none());
        if !report && !fix {
            return;
        }
        let _own_memo = crate::use_analysis::ownership_memo_scope(&self.data);
        let mut flagged: Vec<u32> = Vec::new();
        let all: Vec<u32> = match among {
            Some(some) => some.to_vec(),
            None => (0..self.data.definitions()).collect(),
        };
        for d in all {
            crate::data::checkpoint_def("parse/tret-promotion", &self.data, d);
            let def = self.data.def(d);
            // Every definition but the standard library's: a module's function leaves its text
            // behind as the program's own does (loft#3144).  Under a session's `parse_str` (the
            // REPL, the live-reload shadow, the test harness) the program's own have the
            // stdlib's id on a file that is not the stdlib.  Asked by FILE there, because the
            // id cannot tell the two apart, and the shadow must promote exactly what the
            // running program promoted (@PLN162 step 14).  A session's eval is never promoted.
            let owned = def.source != crate::data::STD_SOURCE
                || !crate::file_access::is_stdlib_source(def.position.file.as_str());
            if def.def_type != DefType::Function || !owned || def.is_reentered_eval() {
                continue;
            }
            // The #568 orphan predicate lives in ONE place (`use_analysis`) so this oracle
            // and the `--show-ownership` overlay flag exactly the same class.
            let Some(kind) = crate::use_analysis::text_return_orphan_risk(&self.data, d) else {
                continue;
            };
            if report {
                eprintln!(
                    "[tret-promote] def #{d} `{}` ({kind}), no retbuf — needs promotion (#568)",
                    def.original_name()
                );
            }
            flagged.push(d);
        }
        if fix {
            for d in flagged {
                self.force_tret.insert(d);
            }
        }
    }

    /// @PLN104 targeted promotion — Phase A (CALLEE): promote a `force_tret` def's owned-text
    /// return to a hidden `&text` retbuf IN PLACE on the pass-2 IR — NO whole-file re-parse
    /// (the third pass re-lowers every def non-idempotently, damaging unpromoted collateral —
    /// the `var__vec` / diagnostic / s5-s7 class).  Mirrors `promote_monomorph_text_return`
    /// (swap the def's var table + code onto `self`, rebind the tail + early returns through
    /// `__tret`, `text_return`), THEN the `a == v` renumber + stamps the block type.  The
    /// promotion is already DECIDED (`force_tret`), so there is no tail-promotability gate.
    /// Phase B (`patch_tret_callers`) pushes the retbuf arg at each call site.
    pub(crate) fn promote_text_return_def(&mut self, d_nr: u32) {
        if !matches!(
            self.data.definitions[d_nr as usize].returned.base(),
            Type::Text(_)
        ) {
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
            let tv = self.create_unique("__tret", &Type::Text(Deps::none()));
            if tv != u16::MAX {
                // Route every EARLY `return <e>` through the buffer, then the tail:
                // bare `<call>` → `Set(__tret, <call>); __tret`; `return <call>` likewise.
                let last = bl.operators.len() - 1;
                for op in &mut bl.operators[..last] {
                    Self::rewrite_text_returns_into(op, tv);
                }
                if matches!(bl.operators[last].unspan(), Value::Return(_)) {
                    let ret = std::mem::replace(
                        &mut bl.operators[last],
                        Value::Return(Box::new(Value::Var(tv))),
                    );
                    bl.operators
                        .insert(last, crate::data::v_set(tv, Self::peel_to_inner_call(ret)));
                } else if Self::ir_diverges(&bl.operators[last]) {
                    // The tail YIELDS NOTHING: every path through it returns
                    // (`fn f() -> text { if c { return a; } else { return b; } }`, and the
                    // same after a `match` lowers to nested `If`).  Binding it as a value
                    // emits `__tret = (if … { return … } else { return … })` — a store
                    // control can never reach.  The interpreter survives that (the
                    // `return` leaves before the store completes), but rustc cannot type
                    // `.to_string()` on `!` and rejects the whole function for an unknown type, so
                    // an ordinary shape compiled on one backend and not the other.
                    //
                    // It is the same job the loop above does for every EARLIER operator,
                    // just reached at the tail: route each inner `return <e>` through the
                    // buffer.  The trailing `Var(tv)` keeps the block's result the
                    // `text["__tret"]` shape `text_return` and `av_renumber_retbuf` expect;
                    // it is unreachable, exactly like the value it replaces.
                    Self::rewrite_text_returns_into(&mut bl.operators[last], tv);
                    bl.operators.push(Value::Var(tv));
                } else {
                    let call = std::mem::replace(&mut bl.operators[last], Value::Var(tv));
                    bl.operators.insert(last, crate::data::v_set(tv, call));
                }
                // Stamp the hidden `&text` retbuf attr + returned type, then align `a == v`.
                self.text_return(&[tv]);
                bl.result = self.av_renumber_retbuf(&mut bl.operators, tv);
            }
        }
        self.data.bodies[d_nr as usize].code = code;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        self.context = saved_ctx;
    }

    /// @PLN104 targeted promotion — the entry point, replacing the whole-file third pass.
    /// Phase A promotes each `force_tret` callee IN PLACE (its signature gains the `&text`
    /// retbuf); Phase B then patches each direct caller to push the retbuf arg.  A must run
    /// before B (callers need the promoted signature).  Runs post-pass-2, pre-`scopes::check`,
    /// so the added work-text delivery/frees are woven in by the normal scope pass.
    pub(crate) fn targeted_tret_promotion(&mut self, round: u16) -> Vec<u32> {
        // v1 SCOPE — promote only the class Phase A/B lower correctly on BOTH backends:
        // an **owned-by-value** text return (the fn-ref-call / built-local #568 tail) on a
        // def that is CALLED directly.  Defer, with a loud log, the classes that need more
        // than a retbuf rebind (see targeted-promotion-design.md § Verification):
        //   - view-of-local / join-of-local: the return ALIASES a frame-local, so the retbuf
        //     must be filled by MATERIALISING the view (deep-copy), which Phase A does not
        //     emit — a bare rebind SIGSEGVs both backends (553 `textslice` returns `ts[0][0]`).
        //   - address-taken defs (used as a fn-ref VALUE `FnRef(d,…)`): promotion changes the
        //     signature, so every fn-pointer to it stops type-checking (on native).
        let mut addr_taken: std::collections::HashSet<u32> = std::collections::HashSet::new();
        for c in 0..self.data.definitions.len() as u32 {
            self.data.body(c).code.walk(&mut |v| {
                if let Value::FnRef(d, _, _) = v
                    && *d >= 0
                {
                    addr_taken.insert(*d as u32);
                }
            });
        }
        let promote: Vec<u32> = self
            .force_tret
            .iter()
            .copied()
            .filter(|&d| {
                crate::use_analysis::text_return_orphan_risk(&self.data, d).is_some()
                    && !addr_taken.contains(&d)
                    // Only a body that is a block of statements can take the buffer.
                    && matches!(&self.data.body(d).code, Value::Block(b) if !b.operators.is_empty())
            })
            .collect();
        let deferred = self.force_tret.len() - promote.len();
        if deferred > 0 && crate::env_once!(std::env::var_os("LOFT_TRET_TRACE").is_some()) {
            eprintln!(
                "[tret-v2] promoting {}/{} force_tret defs ({deferred} deferred: view/join/address-taken)",
                promote.len(),
                self.force_tret.len(),
            );
        }
        // Narrow force_tret to the promoted set so Phase B (`patch_tret_callers`) patches
        // callers of exactly the defs whose signature actually changed.
        self.force_tret = promote.iter().copied().collect();
        for &d in &promote {
            let before = self.data.def(d).attributes.len();
            let borrows = self.data.def(d).returned.depend();
            self.promote_text_return_def(d);
            if self.data.def(d).attributes.len() > before {
                let late = crate::data::LateText {
                    round,
                    attr: before as u16,
                    borrows,
                };
                self.data.late_text.insert(d, late);
            }
        }
        // A function of another file that got its buffer in this round gets it back here, so its
        // callers take it where the whole build's do.
        self.force_tret.extend(self.data.give_late_text(round));
        self.patch_tret_callers()
    }

    /// @PLN104 targeted promotion — Phase B (CALLER): for every def whose code calls a
    /// promoted `force_tret` def, push the retbuf arg at each such `Call` by re-running
    /// `add_defaults` against the now-promoted signature (its `RefVar(Text)` arm builds the
    /// caller-side work-text buffer — mod.rs).  No re-parse: the pass-2 call carries exactly
    /// the declared args (probed), so `add_defaults` appends precisely the one retbuf.
    /// Answers the callers it patched.
    fn patch_tret_callers(&mut self) -> Vec<u32> {
        let force = self.force_tret.clone();
        let mut callers = Vec::new();
        if force.is_empty() {
            return callers;
        }
        for c in 0..self.data.definitions.len() as u32 {
            let calls_promoted = {
                let mut hit = false;
                self.data.body(c).code.walk(&mut |v| {
                    if let Value::Call(d, _) = v
                        && force.contains(d)
                    {
                        hit = true;
                    }
                });
                hit
            };
            if !calls_promoted {
                continue;
            }
            callers.push(c);
            if self.data.is_generic_template(c) {
                let def_body = self.data.body(c);
                let before = (def_body.code().clone(), def_body.variables().clone());
                self.data
                    .templates_before_late_text
                    .entry(c)
                    .or_insert(before);
            }
            self.patch_tret_caller(c, &force);
        }
        callers
    }

    /// Push the retbuf arg at each call the def `c` makes of one in `force`.
    fn patch_tret_caller(&mut self, c: u32, force: &crate::fxhash::FxHashSet<u32>) {
        let saved_ctx = self.context;
        std::mem::swap(&mut self.vars, &mut self.data.bodies[c as usize].variables);
        self.context = c;
        let before: std::collections::HashSet<u16> = self.vars.work_texts().into_iter().collect();
        // The caller was parsed against the UNPROMOTED callee, and storing it reset the
        // pooling counters, so they lag the work names already in `names`.  Sync them
        // ALL first — every retbuf `add_defaults` mints below has to be a FRESH buffer,
        // never an alias of a live buffer in the same call: a stale `__work_N` collides
        // with a format-arg buffer (on native), and a stale `__work_cN` hands
        // the callee the very buffer holding its own argument (loft#671).
        self.vars.sync_work_counters();
        let mut code = std::mem::replace(&mut self.data.bodies[c as usize].code, Value::Null);
        self.patch_tret_call(&mut code, force);
        // `add_defaults` minted the caller-side retbuf as a fresh work-text but did
        // NOT declare it at the caller's top level; without a top-level first-def
        // `scopes::check` scopes it to the arg block and frees it there — before the
        // callee fills it — orphaning the delivered text (@FR-F-Ret).  Re-parse hoists
        // these decls in `expression_value`; post-parse we replay that hoist here for
        // ONLY the newly-minted work-texts, so each frees at the caller's scope exit.
        if let Value::Block(bl) = &mut code {
            for wt in self.vars.work_texts() {
                if !before.contains(&wt) {
                    bl.operators
                        .insert(0, v_set(wt, Value::Text(String::new())));
                }
            }
        }
        self.data.bodies[c as usize].code = code;
        std::mem::swap(&mut self.vars, &mut self.data.bodies[c as usize].variables);
        self.context = saved_ctx;
    }

    /// `@FR-O-Buffer`, `@FR-G-Mono` — the calls noted in `unbuffered_calls` whose callee has its
    /// hidden `&text` buffer by now hand it one, as every later caller's do.  A callee that still has
    /// none keeps its place: it may be promoted with the program's own functions.
    pub(super) fn complete_unbuffered_calls(&mut self) {
        let mut force: std::collections::BTreeMap<u32, crate::fxhash::FxHashSet<u32>> =
            std::collections::BTreeMap::new();
        let noted = std::mem::take(&mut self.unbuffered_calls);
        for (caller, callee) in noted {
            if self.data.def(callee).text_work_buffers() == 0 {
                self.unbuffered_calls.insert((caller, callee));
            } else {
                force.entry(caller).or_default().insert(callee);
            }
        }
        for (caller, callees) in force {
            self.patch_tret_caller(caller, &callees);
        }
    }

    /// Recurse `node`, appending the retbuf arg to every `Call(d, …)` with `d ∈ force`.
    ///
    /// Also used by `instantiate_nested_generics`: a call retargeted at a freshly created
    /// monomorph faces the same mismatch this solves — the promoted callee takes a hidden
    /// `&text` buffer the already-built call does not pass.
    pub(crate) fn patch_tret_call(
        &mut self,
        node: &mut Value,
        force: &crate::fxhash::FxHashSet<u32>,
    ) {
        match node {
            Value::Call(d, args) => {
                for a in args.iter_mut() {
                    self.patch_tret_call(a, force);
                }
                if force.contains(d) {
                    let d = *d;
                    let n_attrs = self.data.attributes(d);
                    if args.len() < n_attrs {
                        let before = args.len();
                        let mut actual = std::mem::take(args);
                        let mut types = vec![Type::Unknown(0); actual.len()];
                        self.add_defaults(d, &mut actual, &mut types);
                        *args = actual;
                        if self.filling_work_buffers && crate::keys::trace_work_buffer() {
                            eprintln!(
                                "[work-buffer] fn={} call of {} takes its buffers: {before} → {} of {n_attrs}",
                                self.data.def(self.context).name(),
                                self.data.def(d).name(),
                                args.len()
                            );
                        }
                    }
                }
            }
            Value::CallRef(_, xs) | Value::Insert(xs) | Value::Tuple(xs) | Value::Parallel(xs) => {
                for x in xs {
                    self.patch_tret_call(x, force);
                }
            }
            Value::Block(bl) | Value::Loop(bl) => {
                for op in &mut bl.operators {
                    self.patch_tret_call(op, force);
                }
            }
            Value::If(c, t, e) => {
                self.patch_tret_call(c, force);
                self.patch_tret_call(t, force);
                self.patch_tret_call(e, force);
            }
            Value::Set(_, inner)
            | Value::Return(inner)
            | Value::Drop(inner)
            | Value::Yield(inner)
            | Value::TuplePut(_, _, inner) => self.patch_tret_call(inner, force),
            Value::Span(b) => self.patch_tret_call(&mut b.1, force),
            Value::Iter(_, a, b, c) => {
                self.patch_tret_call(a, force);
                self.patch_tret_call(b, force);
                self.patch_tret_call(c, force);
            }
            _ => {}
        }
    }

    /// @PLN85 corpus — true when a NON-tail `return` in `op` delivers a text that
    /// would orphan on the interpreter for a generic monomorph: an owned call /
    /// built-local, or a forward-borrow call (`if c { return x.m() }`).  Recurses
    /// `if`/`match` arms + inline blocks (a return anywhere in them still returns
    /// from the fn); stops at other constructs.  `block` is the fn body for the
    /// `var_built_in_block` check inside `classify_text_return`.
    pub(super) fn early_text_return_orphans(&self, op: &Value, block: &[Value]) -> bool {
        match op.unspan() {
            Value::Return(inner) => {
                matches!(
                    self.classify_text_return(inner, block),
                    TextReturn::Owned(_) | TextReturn::Borrow(BorrowVia::ForwardArg)
                )
                    // `if a { return a? }` returns a value-yielding branch, the
                    // same shape `do_if_acc` promotes in TAIL position.  Its arms are an
                    // argument borrow and a literal, so `classify_text_return` reads `Plain`
                    // and the two verdicts above miss it — while a monomorph's return type
                    // carries no argument deps (the template never derived any), so the
                    // scope pass materialised it into a `skipfree` `__ret_N` nobody frees.
                    || Self::if_tail_yields_text(inner)
            }
            Value::If(_, t, e) => {
                self.early_text_return_orphans(t, block) || self.early_text_return_orphans(e, block)
            }
            Value::Block(bl) => bl
                .operators
                .iter()
                .any(|o| self.early_text_return_orphans(o, block)),
            Value::Insert(ops) => ops.iter().any(|o| self.early_text_return_orphans(o, block)),
            _ => false,
        }
    }

    /// @PLN85 corpus — rewrite every `return <e>` in `op` (recursing `if`/`match`
    /// arms + inline blocks) to deliver into the promoted `&text` buffer `tv`:
    /// `return <e>` → `{ Set(tv, <e>); return tv }`.  The companion of the tail
    /// rebind in `promote_monomorph_text_return`, applied to the EARLY returns so
    /// all paths write the one caller buffer (no orphaned owned copy).
    /// Does every path through `op` leave the block — i.e. does it yield no value?
    ///
    /// A `return` diverges; an `if` diverges when BOTH arms do (a one-armed `if` falls
    /// through); a block diverges when any operator in it does. Used to tell a tail that
    /// produces the function's value from one that only ever returns, which decide
    /// different lowerings (`promote_text_return_def`).
    fn ir_diverges(op: &Value) -> bool {
        match op.unspan() {
            Value::Return(_) => true,
            Value::If(_, t, e) => Self::ir_diverges(t) && Self::ir_diverges(e),
            Value::Block(bl) => bl.operators.iter().any(Self::ir_diverges),
            Value::Insert(ops) => ops.iter().any(Self::ir_diverges),
            _ => false,
        }
    }

    pub(super) fn rewrite_text_returns_into(op: &mut Value, tv: u16) {
        match op {
            Value::Span(b) => Self::rewrite_text_returns_into(&mut b.1, tv),
            Value::Return(_) => {
                let ret = std::mem::replace(op, Value::Null);
                let expr = Self::peel_to_inner_call(ret);
                *op = Value::Insert(vec![
                    crate::data::v_set(tv, expr),
                    Value::Return(Box::new(Value::Var(tv))),
                ]);
            }
            Value::If(_, t, e) => {
                Self::rewrite_text_returns_into(t, tv);
                Self::rewrite_text_returns_into(e, tv);
            }
            Value::Block(bl) => {
                for o in &mut bl.operators {
                    Self::rewrite_text_returns_into(o, tv);
                }
            }
            Value::Insert(ops) => {
                for o in ops {
                    Self::rewrite_text_returns_into(o, tv);
                }
            }
            // A `return` inside a loop body is a delivery site like any other: `for v in it {
            // return v; } d` handed the loop variable up as a view of a local the loop's own
            // free never reached on that path (loft#1357), because this walk stopped at the
            // loop.  `Drop` wraps a statement whose value is discarded and can hold one too.
            Value::Loop(bl) => {
                for o in &mut bl.operators {
                    Self::rewrite_text_returns_into(o, tv);
                }
            }
            Value::Iter(_, a, b, c) => {
                Self::rewrite_text_returns_into(a, tv);
                Self::rewrite_text_returns_into(b, tv);
                Self::rewrite_text_returns_into(c, tv);
            }
            Value::Drop(inner) => Self::rewrite_text_returns_into(inner, tv),
            _ => {}
        }
    }

    /// @PLN85 unified fix — the tail is a value-yielding `if`/`match` text
    /// return (match lowers to nested `If`): an `If` (peeling `Return`) whose
    /// BOTH arms yield a text value.  Drives the per-arm accumulator
    /// materialisation (`push_text_arms_into`).
    pub(super) fn if_tail_yields_text(tail: &Value) -> bool {
        match tail.unspan() {
            Value::Return(inner) | Value::Drop(inner) => Self::if_tail_yields_text(inner),
            Value::If(_, then, els) => Self::arm_yields_text(then) && Self::arm_yields_text(els),
            // @PLN85 corpus — a `??` coalesce (`build_null_coalesce_default`)
            // wraps its selecting `if` in an "ncc" block behind a `Set(__ncc, lhs)`
            // preamble; `?? return` builds the "ncr" twin.  A coalesce whose arms
            // yield text (`v[i] ?? "fb"`) is the SAME promotable value-yielding
            // if-text tail — see through the coalesce block so it takes the per-arm
            // `__acc` promotion (delivered through the caller `&text` buffer),
            // instead of falling to `Plain` and orphaning the owned `__ncc` /
            // result copy that a non-buffered return never frees on the interpreter.
            Value::Block(bl) if bl.name == "ncc" || bl.name == "ncr" => {
                bl.operators.last().is_some_and(Self::if_tail_yields_text)
            }
            // A `match` in tail position lowers to `Block["scalar_match"]{ Set(subj),
            // <nested If chain> }` — structurally the SAME value-yielding branch tail as
            // a bare `if`, just behind the subject-binding wrapper.  Without seeing
            // through it, `do_if_acc` never fires, the arms are not pushed into `__acc`,
            // and `text_return` promotes nothing: native then emits the arm's borrow of a
            // dead `Str` temporary or drops the value and returns `()`,
            // while the interpreter — which keeps the value on its stack — is correct.
            // That accept/reject divergence is what the differential oracle caught in
            // `tests/oracle/27-native-tailcall-return-heap.loft`.  `push_text_arms_into`
            // already descends `Value::Block` and retypes it `Void`, so only the
            // RECOGNISER was blind.  Exactly the `ncc`/`ncr` see-through above.
            //
            // Forward-ref-SAFE for the same reason the `if` arm is: `parse_scalar_match`
            // emits this block on BOTH passes.  A `null` arm still yields `false` via
            // `arm_yields_text`, so a `text?` tail keeps its `(N-Store)` reject.
            // …and every OTHER match lowering's wrapper, by the one predicate that names them
            // (`is_match_wrapper`): an enum match behind its subject binding, a
            // struct, tuple, stream or cursor match.  Listed one name at a time, the enum
            // match's own `match` block was the one left out, and a text tail whose arms
            // return a pattern binding and a built local had both promoted onto hidden
            // buffers — the interpreter answered the built arm's value as "", and `--native`
            // refused the program.
            Value::Block(bl) if is_match_wrapper(bl.name) => {
                bl.operators.last().is_some_and(Self::if_tail_yields_text)
            }
            // A `match v { [slice] => … }` in tail position lowers to
            // `Block["vector_match"]{ Set(subj), <arg init>, return <nested If> }` —
            // the same value-yielding branch tail as a scalar match, behind the
            // slice-binding + rest-materialise scaffolding. Without seeing through it,
            // `do_if_acc` never fires, so a text arm that VIEWS a captured repetition
            // group is promoted to a raw `&text` alias of the group's backing store
            // and freed under it — the captured-group element-access use-after-free
            // (plans/captured-group-elem-uaf.md). With it, each arm's text is COPIED
            // into the `__acc` buffer (owned) before the store is freed — the same
            // proven per-arm delivery the scalar match already takes. Forward-ref-safe
            // (the block is emitted on both passes); a `return`/guard arm still yields
            // `false` via `arm_yields_text`, so a non-text arm keeps its reject.
            _ => false,
        }
    }

    /// True when an `if`/`match` ARM YIELDS a text value (a literal, call, var,
    /// view, or a nested `if` whose sub-arms all yield) — NOT a diverging
    /// `return`/`break`/`continue`, a `null`/empty arm, or an empty block.  A
    /// promotable value-yielding tail needs BOTH arms to yield; a guard `if c {
    /// return … }` does not, and must stay unbound so the missing-return
    /// diagnostic still fires.
    pub(super) fn arm_yields_text(arm: &Value) -> bool {
        match arm.unspan() {
            Value::Return(_) | Value::Break(_) | Value::Continue(_) => false,
            Value::Null => false,
            // A pass-1 placeholder: the call pass 2 builds here yields the arm's value.
            Value::Block(bl) if bl.name == FORWARD_CALL => true,
            Value::Block(bl) => bl.operators.last().is_some_and(Self::arm_yields_text),
            Value::Insert(ops) => ops.last().is_some_and(Self::arm_yields_text),
            Value::If(_, then, els) => Self::arm_yields_text(then) && Self::arm_yields_text(els),
            _ => true,
        }
    }

    /// Rewrite each ARM leaf of an `if`/`match` text tail to deliver into the
    /// text accumulator `av` — `<leaf>` becomes `Set(av, <leaf>)` (which lowers
    /// to a per-arm clear+append into `av`'s buffer).  Recurses `If`/`Block`/
    /// `Insert`/`Span`; the leaf is the arm's terminal value.  Each arm then
    /// writes `av` independently (uniform Rust type on native — no if-expression
    /// to unify) and `av` becomes the single owned text the caller buffer
    /// promotion delivers copy-free.
    /// Bind-site analogue of `do_if_acc`'s tail promotion.
    ///
    /// `q = <branch producing text>` must deliver PER ARM into `q`; it must never lower to
    /// `Set(q, <branch>)`.  Lowered as an expression, each arm emits `&*(callee(…))` — a
    /// borrow of the `Str` temporary the callee returned — and that temporary dies at the
    /// arm's `}`, so the consumer reads a dangling borrow.  Native rejects it
    /// (`match` on a scalar subject) or mismatches when the arms' Rust reps disagree (`if`,
    /// `??`); the interpreter, which keeps the value on its stack, is correct in all of
    /// them — an accept/reject divergence.
    ///
    /// Rewriting each arm leaf to `Set(q, leaf)` yields exactly the shape the `if` TAIL
    /// already emits (`*var_q = …;` per arm), which native compiles.  Returns `true` when
    /// it rewrote `code`, which is then a VOID branch of `Set`s.
    ///
    /// Declines when the RHS reads `q` (the P223 clear-before-read wrap owns that shape),
    /// when any arm yields `null` / `return` (`arm_yields_text`, so a `text?` bind keeps
    /// its `(N-Store)` reject), and on pass 1 — the shape must be stable across passes.
    ///
    /// The leading `Set(q, "")` is load-bearing, not defensive.  The per-arm `Set`s live
    /// INSIDE the branch, so without it this statement never introduces `q`: the
    /// interpreter silently read an empty text (a wrong ANSWER, worse than the reject it
    /// replaced) and native emitted an undeclared `var_q`.  The init defines the
    /// destination exactly where the old `Set(q, <branch>)` did.
    pub(super) fn try_branch_text_bind(&mut self, code: &mut Value, var_nr: u16) -> bool {
        if self.first_pass
            || var_nr == u16::MAX
            || code.reads_var(var_nr)
            || !Self::if_tail_yields_text(code)
        {
            return false;
        }
        Self::push_text_arms_into(code, var_nr, &self.data);
        let branch = std::mem::replace(code, Value::Null);
        *code = Value::Insert(vec![v_set(var_nr, Value::Text(String::new())), branch]);
        true
    }

    pub(crate) fn push_text_arms_into(op: &mut Value, av: u16, data: &crate::data::Data) {
        Self::push_text_arms(op, av, data.def_nr("OpCreateStack"), data);
    }

    /// `create_stack` is `OpCreateStack`'s def_nr, threaded in rather than looked
    /// up per leaf — see the leaf arm for what it decides.
    fn push_text_arms(op: &mut Value, av: u16, create_stack: u32, data: &crate::data::Data) {
        match op {
            Value::Span(b) => Self::push_text_arms(&mut b.1, av, create_stack, data),
            Value::Return(inner) | Value::Drop(inner) => {
                Self::push_text_arms(inner, av, create_stack, data);
            }
            Value::If(_, then, els) => {
                Self::push_text_arms(then, av, create_stack, data);
                Self::push_text_arms(els, av, create_stack, data);
            }
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last_mut() {
                    Self::push_text_arms(last, av, create_stack, data);
                }
                // The arm now ends in a `Set(av, …)` (or a void nested `If`), so
                // the block yields VOID, not text — retype it, else native emits
                // a text trailing value that mismatches the sibling arm's `()`
                // (`if`/`else` incompatible types).
                bl.result = Type::Void;
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    Self::push_text_arms(last, av, create_stack, data);
                }
            }
            // An arm that ends in a call returning nothing yields no text — `panic(…)`, which
            // ends the program, is the one a text arm can hold — so it stays a statement.
            // Delivered, it became `Set(av, panic(…))`: the interpreter stored a void result as a
            // text and crashed, native wrote `().to_string()`, and the C backend refused.
            Value::Call(d, _)
                if *d < data.definitions()
                    && matches!(data.def(*d).returned().base(), Type::Void) => {}
            leaf => {
                let mut v = std::mem::replace(leaf, Value::Null);
                // A `text_ref` arm ends in `OpCreateStack(buf)` — a BORROW of the
                // work buffer, not a value, and the enclosing scope frees that
                // buffer before the accumulator is read. Deliver the BUFFER
                // instead, so the accumulator copies the bytes it is about to own.
                //
                // This is the shape `return x ?? "fallback"` takes when the
                // fallback is not a bare variable: the `??` lowers to an `if`
                // whose else arm is a text_ref block, and `av` then held a
                // dangling reference. The interpreter answered `""` — a wrong
                // value, silently — and native emitted `*var_acc = ().to_string()`,
                // which is not Rust. Binding the result to a local first
                // (`x = a ?? b; return x`) avoided it, which is what made the
                // failure look like it was about `??` rather than about delivery.
                if let Value::Call(d, args) = &v
                    && *d == create_stack
                    && args.len() == 1
                {
                    v = args[0].clone();
                }
                *leaf = crate::data::v_set(av, v);
            }
        }
    }

    // ── @PLN85 text-return analysis framework (SHADOW) ────────────────────
    // The single selector that replaces the stacked per-shape predicates.
    // Pure + read-only: it classifies a text return TAIL into `TextReturn`.
    // Verified beside the tests via `LOFT_TRA_DUMP`; not yet wired to codegen.

    /// Gate the `__tret` bind: the verdict must want it, AND — for the
    /// forward-reference-UNSTABLE `UserCall` verdict — the callee must be a
    /// BACKWARD reference (its def_nr precedes this fn's).  A later-defined callee
    /// classifies `Plain` on pass 1 (return type unresolved there) and `UserCall`
    /// on pass 2, so promoting it pass-2-only diverges the ABI and crashes a
    /// forward-ref caller compiled earlier in pass 2 (`page_landing` class); a
    /// backward ref is `UserCall` on both passes → pass-stable.  Native / view /
    /// built-local carry their own pass behavior and are not gated here.
    /// True when the current def already carries a `__tret` return-buffer
    /// attribute — i.e. `do_tret_bind` promoted it on a PRIOR pass.  Used to gate
    /// pass-2 promotion so it follows pass 1 (the pass-stability contract that
    /// `do_tret_bind`'s signature growth requires; see its call site).  The temp
    /// is minted as `___tret_<n>` (`vars::unique` prefixes `_` and suffixes the
    /// dedup counter onto `__tret`), and a def carries at most one.
    pub(super) fn def_has_tret_attr(&self) -> bool {
        let def = self.data.def(self.context);
        def.attr_names
            .values()
            .any(|&a| def.attributes()[a].label().starts_with("___tret"))
    }

    /// The `__acc` twin of [`Self::def_has_tret_attr`] — did PASS 1 promote this function's
    /// text accumulator to a hidden `&text` parameter?  It is the whole pass-2 verdict
    /// (loft#1099): the accumulator changes the signature, so pass 2 must not reach a
    /// different answer than the one pass 1 already published to every caller.
    pub(super) fn def_has_acc_attr(&self) -> bool {
        let def = self.data.def(self.context);
        def.attr_names
            .values()
            .any(|&a| def.attributes()[a].label().starts_with("___acc"))
    }

    pub(super) fn tret_bind_ok(&self, tail: &Value, block: &[Value]) -> bool {
        let verdict = self.classify_text_return(tail, block);
        // `LOFT_TRET_TRACE`: each text return's verdict, and the callee row a call tail waits on.
        if crate::env_once!(std::env::var_os("LOFT_TRET_TRACE").is_some()) {
            let callee = Self::tail_call_op(tail).map(|op| self.backward_ref_defnr(op));
            eprintln!(
                "[tret] fn={} pass={} verdict={verdict:?} callee={} row={:?}",
                self.data.def(self.context).name(),
                if self.first_pass { 1 } else { 2 },
                callee.map_or("-", |c| self.data.def(c).name()),
                callee.map(|c| self.row_of(c)),
            );
        }
        if !verdict.wants_tret_bind() {
            return false;
        }
        if matches!(
            verdict,
            TextReturn::Owned(OwnedVia::UserCall | OwnedVia::ViewOfLocalCall)
        ) {
            // Both depend on the callee's resolved return signature: promote ONLY where
            // that signature is final for this walk (`@FR-F-Order`, `row_of`) — an
            // instance by its template.
            return Self::tail_call_op(tail).is_some_and(|op| {
                self.row_of(self.backward_ref_defnr(op)) == super::rows::Row::Final
            });
        }
        true
    }

    /// The def_nr that governs the backward-ref gate for a call tail.  Normally the
    /// callee itself — but a GENERIC MONOMORPH is minted at its call site (pass 2),
    /// so its OWN def_nr reads forward even when the generic is defined textually
    /// BEFORE the caller.  Map such a callee (`t_<Type>_<fn>`) back to its TEMPLATE
    /// (`n_<fn>`, `DefType::Generic`), which is where the callee is really defined and
    /// is pass-stable: pass 1 resolves the call to the template, pass 2 to the
    /// monomorph, and both then compare the SAME template def_nr.  @PLN85 forward-ref
    /// class (g1b — a `-> text` monomorph returned through a non-generic caller).
    fn backward_ref_defnr(&self, op: u32) -> u32 {
        if (op as usize) < self.data.definitions.len() {
            let def = self.data.def(op);
            // `D-Key` — an instance's key names its template outright.
            if def.def_type() == DefType::Function {
                let tmpl = self.data.instance_key_target(op);
                if tmpl != u32::MAX && self.data.def_type(tmpl) == DefType::Generic {
                    return tmpl;
                }
            }
            if def.def_type() == DefType::Function && def.name().starts_with("t_") {
                let tmpl = self.data.def_nr(&format!("n_{}", def.original_name()));
                if tmpl != u32::MAX && self.data.def_type(tmpl) == DefType::Generic {
                    return tmpl;
                }
            }
        }
        op
    }

    /// The callee def_nr of a CALL return tail (peeling `Block`/`Insert`/
    /// `Return`/`Drop` wrappers), or `None` when the tail is not a direct call.
    fn tail_call_op(tail: &Value) -> Option<u32> {
        match tail.unspan() {
            Value::Block(bl) => bl.operators.last().and_then(Self::tail_call_op),
            Value::Insert(ops) => ops.last().and_then(Self::tail_call_op),
            Value::Return(inner) | Value::Drop(inner) => Self::tail_call_op(inner),
            Value::Call(op, _) => Some(*op),
            _ => None,
        }
    }

    /// Classify a text (or `text?`) return TAIL — see `TextReturn`.  `block`
    /// is the operator list the tail lives in (its siblings), needed to tell a
    /// LOCAL composite (constructed here) from a caller-owned argument.
    pub(crate) fn classify_text_return(&self, tail: &Value, block: &[Value]) -> TextReturn {
        match tail.unspan() {
            Value::Return(inner) | Value::Drop(inner) => self.classify_text_return(inner, block),
            Value::Block(bl) => bl.operators.last().map_or(TextReturn::Plain, |t| {
                self.classify_text_return(t, &bl.operators)
            }),
            Value::Insert(ops) => ops
                .last()
                .map_or(TextReturn::Plain, |t| self.classify_text_return(t, ops)),
            // A var tail.  A `RefVar(Text)` var is a promoted `&text` caller
            // buffer — a built-up text (accumulator / interpolation / concat /
            // rebind) `text_return` ALREADY promoted, so owned.  A plain-text
            // caller ARGUMENT returned directly is a borrow.  Any other local is
            // a built-up text — owned.
            Value::Var(v) => {
                if matches!(self.vars.tp(*v), Type::RefVar(_)) {
                    TextReturn::Owned(OwnedVia::BuiltLocal)
                } else if self.vars.is_argument(*v) {
                    TextReturn::Borrow(BorrowVia::Argument)
                } else {
                    TextReturn::Owned(OwnedVia::BuiltLocal)
                }
            }
            Value::Call(op, _) => self.classify_text_call(*op, tail, block),
            // A tuple-element view (`r.0` — `Value::TupleGet`): owned iff the
            // tuple LOCAL was built here (freed at scope exit → its text is
            // copied out), a borrow iff it is a caller-owned argument.  Same
            // rule as the `OpGetText` field view (3a).
            Value::TupleGet(root, _) => {
                if self.var_built_in_block(block, *root) {
                    TextReturn::Owned(OwnedVia::ViewOfLocal)
                } else {
                    TextReturn::Borrow(BorrowVia::Argument)
                }
            }
            // A fn-REF call (`f(42)`, `g.fmt(42)`) returning text delivers a
            // fresh owned text (p227) — promotable, with the adaptive fn-ref ABI.
            Value::CallRef(_, _) => TextReturn::Owned(OwnedVia::FnRefCall),
            Value::If(_, then, els) => {
                if self.arm_delivers_owned(then, block) || self.arm_delivers_owned(els, block) {
                    TextReturn::Owned(OwnedVia::IfMatchArm)
                } else {
                    TextReturn::Plain
                }
            }
            // A TUPLE-constructor return: owned iff at least one text element
            // delivers owned text (the others are literals / arg-borrows).
            Value::Tuple(elems) => {
                if elems
                    .iter()
                    .any(|e| matches!(self.classify_text_return(e, block), TextReturn::Owned(_)))
                {
                    TextReturn::Owned(OwnedVia::TupleElement)
                } else {
                    TextReturn::Plain
                }
            }
            _ => TextReturn::Plain,
        }
    }

    /// Classify a CALL tail (`classify_text_return`'s call arm).
    fn classify_text_call(&self, op: u32, tail: &Value, block: &[Value]) -> TextReturn {
        // Native text-dest call (2d).
        if self.native_text_call_tail(tail) {
            return TextReturn::Owned(OwnedVia::NativeCall);
        }
        let def = self.data.def(op);
        let name = def.name();
        // Text concatenation / append operator that BUILDS a fresh text.
        if name == "OpAddText" || name == "OpAppendText" || name == "OpAppendStackText" {
            return TextReturn::Owned(OwnedVia::BuiltLocal);
        }
        // A text field/index VIEW (`OpGetText` chain): owned iff rooted at a
        // LOCAL composite built here (3a); an argument-rooted view is a borrow.
        if op == self.data.def_nr("OpGetText") {
            return match self.text_view_root(tail) {
                Some(root) if self.var_built_in_block(block, root) => {
                    TextReturn::Owned(OwnedVia::ViewOfLocal)
                }
                Some(_) => TextReturn::Borrow(BorrowVia::Argument),
                None => TextReturn::Plain,
            };
        }
        // Any other store getter VIEWS an existing text — not a fresh delivery.
        if name.starts_with("OpGet") {
            return TextReturn::Plain;
        }
        // A user (or native-global) fn call returning text: owned iff its return
        // borrows nothing or only HIDDEN buffer attrs; a return that borrows a
        // VISIBLE argument is a forward-borrow (3b vs p281).
        if matches!(def.returned().base(), Type::Text(_)) {
            let attrs = def.attributes();
            let deps = def.returned().depend();
            let owned = deps
                .iter()
                .all(|&d| (d as usize) < attrs.len() && attrs[d as usize].hidden);
            if owned {
                return TextReturn::Owned(OwnedVia::UserCall);
            }
            // The return forward-borrows ≥1 VISIBLE param.  If EVERY such
            // borrowed param is filled at THIS call site with a LOCAL composite
            // built in this block (`extract(Pair{…})` / `extract(pr)`), the
            // borrow is of a value that dies with this frame, so the tail is
            // materialised into the promoted buffer before the local is freed —
            // owned (ViewOfLocalCall), NOT a true forward.  A borrowed param
            // filled with one of THIS fn's own arguments stays a real forward.
            // (A non-hidden dep is a positional param, so its attr index is the
            // argument position — hidden buffers, which come after, are excluded
            // by the `owned` test above.)
            let Value::Call(_, args) = tail.unspan() else {
                return TextReturn::Borrow(BorrowVia::ForwardArg);
            };
            let all_borrows_local = deps
                .iter()
                .filter(|&&d| !attrs[d as usize].hidden)
                .all(|&d| {
                    args.get(d as usize)
                        .and_then(Self::arg_root_var)
                        .is_some_and(|root| self.var_built_in_block(block, root))
                });
            return if all_borrows_local {
                TextReturn::Owned(OwnedVia::ViewOfLocalCall)
            } else {
                TextReturn::Borrow(BorrowVia::ForwardArg)
            };
        }
        TextReturn::Plain
    }

    /// True when an `if`/`match` ARM tail delivers a fresh owned text (a
    /// native/user owned-text call, recursively through nested `if`/blocks) —
    /// the signal that the branch return is the leaking owned shape (3c).
    fn arm_delivers_owned(&self, arm: &Value, block: &[Value]) -> bool {
        matches!(
            self.classify_text_return(arm, block),
            TextReturn::Owned(OwnedVia::NativeCall | OwnedVia::UserCall | OwnedVia::IfMatchArm)
        )
    }

    /// The root local var of a TEXT field/index view tail — `OpGetText` over a
    /// `OpGetText`/`OpGetVector`/`OpGetField` chain — or `None`.  NOT filtered
    /// by `is_argument` (an NRVO-promoted local reads as an argument here); the
    /// caller uses `var_built_in_block` to tell a local from a true argument.
    fn text_view_root(&self, tail: &Value) -> Option<u16> {
        let gt = self.data.def_nr("OpGetText");
        let gv = self.data.def_nr("OpGetVector");
        let gf = self.data.def_nr("OpGetField");
        fn root(v: &Value, gt: u32, gv: u32, gf: u32) -> Option<u16> {
            match v.unspan() {
                Value::Var(x) => Some(*x),
                Value::Call(d, args) if *d == gt || *d == gv || *d == gf => {
                    args.first().and_then(|a| root(a, gt, gv, gf))
                }
                _ => None,
            }
        }
        match tail.unspan() {
            Value::Return(inner) => self.text_view_root(inner),
            Value::Call(d, _) if *d == gt => root(tail, gt, gv, gf),
            _ => None,
        }
    }

    /// True when `var` is CONSTRUCTED in this block — the target of a `Set` or
    /// an `OpDatabase(var, …)` construction (recursively through
    /// `Block`/`Insert`).  Distinguishes an NRVO-promoted LOCAL composite from
    /// a genuine caller-owned parameter.
    fn var_built_in_block(&self, ops: &[Value], var: u16) -> bool {
        let db = self.data.def_nr("OpDatabase");
        ops.iter().any(|op| self.op_builds_var(op, var, db))
    }

    fn op_builds_var(&self, op: &Value, var: u16, db: u32) -> bool {
        match op.unspan() {
            Value::Set(v, _) => *v == var,
            Value::Call(d, args) if *d == db => {
                matches!(args.first().map(Value::unspan), Some(Value::Var(v)) if *v == var)
            }
            Value::Block(bl) => self.var_built_in_block(&bl.operators, var),
            Value::Insert(ops) => self.var_built_in_block(ops, var),
            Value::Call(_, args) => args.iter().any(|a| self.op_builds_var(a, var, db)),
            _ => false,
        }
    }
}
