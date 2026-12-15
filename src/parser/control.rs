// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! Control flow: blocks and their tails, `if`, loops, `parallel`, returns and what a returned
//! value owns.  The `match` expression and its pattern grammar are sibling parts:
//! `match_expr` (the expression, its arms and their bodies), `match_captures` (the bindings a
//! pattern makes), `match_repetition` (slice repetition and alternation), `match_fields` (field
//! sub-patterns, scalar and cursor matches, sub-rules) and `match_sequences` (vector, slice and
//! tuple matches).  The types they share stay here.  The other sibling parts: `arm_join` (the
//! type a branch's arms join to), `condition_facts` (what a condition proves and where it
//! holds), `method_calls` (which definition a method call reaches), `parallel` (`parallel { … }`
//! and its capture checks) and `type_intrinsics` (`sizeof`, `type_name`, `type_of`).

use crate::data::Deps;
use crate::data::IntegerSpec;
use crate::variables::VarName;
use std::collections::HashSet;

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

/// @PLN35 — what a `( … )` group in a slice pattern desugars to, decided by ONE lexical
/// look-ahead (`peek_group_kind`).  A single peek (never two sequential save/reverts over the
/// same region — those corrupt the lexer's replay buffer) keeps the scan minimal and the
/// downstream diagnostic columns stable.
#[derive(PartialEq, Clone, Copy)]
pub(super) enum SliceGroupKind {
    /// A single-element alternation `(A | B)` or a bare group — handled by the fall-through
    /// (`parse_slice_alternation_element`); the peek stops early so it does not over-scan.
    Other,
    /// A multi-element sequence alternation `(A B | C)` (Phase 4.3) or an optional `(a)?`
    /// (Phase 5, a degenerate `(a | ε)`) — `parse_multi_element_alternation`.
    Alt,
    /// A repetition `( [name:] V )*` / `…+` (Phase 6) — `parse_slice_repetition`.
    Repetition,
}

/// @PLN35 Phase 6.2 — how a repetition separator `( … )` matches: a variant TAG `(Comma)` or a
/// LEXEME literal `(",")` (a `#lexeme`/scalar equality, so a comma-separated token grammar reads
/// `(arg)*(",")` instead of needing a dedicated separator variant).
pub(super) enum SepSpec {
    Variant(i32),
    Lexeme(Value, Type),
}

/// `@FR-P-Rule` — a sub-rule group `(name: rule)` with its quantifier (`*`, `+`, `?`).
pub(super) struct SubruleGroup {
    pub(super) name: String,
    pub(super) fn_nr: u32,
    pub(super) ret_tp: Type,
    pub(super) quant: char,
}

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
    /// is @P387-adaptive, so the wiring must keep it uniform.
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

/// @PLN85 / D-own-1 — how an implicit-tail `t == Vector` return delivers its
/// value into the fn's one `__retbuf` buffer. The SELECTOR
/// (`classify_vector_delivery`) reads the deps fact + tail shape once and picks a
/// variant; the dispatch (`dispatch_vector_delivery`) emits the matching
/// mechanism. This collapses the per-branch shape re-handling the vector arm of
/// `block_result` used to inline (OWNERSHIP_MODEL.md: ownership read once, not
/// re-derived per tail-shape at the delivery site).
enum Delivery {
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
    /// A tuple LOCAL (@P330) — no hoist; the B5-L3 temp covers the copy.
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
    /// `@FR-N-Shape` — a lambda's nullable vector tail when the lambda has no buffer yet:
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
    is_plain_fn: bool,
    newrecord_nr: u32,
    jo_arm_skip: &'a std::collections::HashSet<u16>,
}

enum RefDelivery {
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

use super::{
    DefType, Level, LexItem, Parser, Position, Type, Value, diagnostic_format, merge_dependencies,
    v_block, v_if, v_loop, v_set,
};

/// Why an enclosing-scope capture inside a `parallel {}` arm is rejected.
/// See `parse_parallel` — each arm runs in an isolated worker (read-only heap
/// clone + private stack), so only *reading* an enclosing local is sound.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum ParViolation {
    /// Capturing a function parameter (read or write) — SIGSEGVs at teardown.
    Param,
    /// Writing or mutating an enclosing local — write is silently dropped
    /// (scalar/text) or crashes on the read-only store clone (heap).
    Mutation,
}

/// True for the IR ops that MUTATE their host — the var reachable from the
/// op's `args[0]` spine.  `Set(v, _)` is handled separately (the target var is
/// the node's first field); these are the in-place / element / field forms that
/// hide the host inside a read-projection chain.  (See the plan-57 capture
/// investigation for the exhaustive shape list.)
pub(super) fn is_mutating_op(name: &str) -> bool {
    matches!(
        name,
        "OpSetInt"
            | "OpSetByte"
            | "OpSetShort"
            | "OpSetInt4"
            | "OpSetFloat"
            | "OpSetSingle"
            | "OpSetEnum"
            | "OpSetCharacter"
            | "OpSetText"
            | "OpSetKeyed"
            | "OpReplaceKeyed"
            | "OpClearKeyed"
            | "OpAppendVector"
            | "OpClearVector"
            | "OpNewRecord"
            | "OpFinishRecord"
            | "OpCopyRecord"
    )
        // @PLN157 § V-m — the fused scalar appends.
        || super::FUSED_PUSH_OPS.contains(&name)
}

/// A7.1: walk a body-tail expression and report whether it ends in
/// a literal `Value::Tuple(...)` at any reachable tail position.  Used
/// by `block_result` to decide whether the synthetic-struct rewrite
/// should fire.  Mirrors the recursion shape of
/// `rewrite_tail_tuple_with_work_ref` so the gate and the rewrite stay
/// in sync.
fn tail_has_tuple_leaf(value: &Value, vars: &crate::variables::Function) -> bool {
    match value.tail() {
        Value::Tuple(_) => true,
        // loft#821 — the same stack tuple after something stashed it in a local: the `??`
        // lowering binds its subject to `__ncc_N`, so `v[i] ?? (0, "none")` reaches here as
        // a Var on one arm and a literal on the other.  Both are elements on the stack and
        // both need boxing; recognising only the literal left the two arms disagreeing at
        // the join — a DbRef on one side, three floats on the other.
        Value::Var(v) => matches!(vars.tp(*v).base(), Type::Tuple(_)),
        Value::If(_, then_branch, else_branch) => {
            tail_has_tuple_leaf(then_branch, vars) || tail_has_tuple_leaf(else_branch, vars)
        }
        _ => false,
    }
}

/// Check if the last meaningful expression in a block is divergent.
pub(super) fn is_block_divergent(ops: &[Value]) -> bool {
    ops.iter()
        .rev()
        .any(|v| matches!(v, Value::Return(_) | Value::Break(_) | Value::Continue(_)))
}

/// Is `v` a call of a builtin that HALTS — `exit` or `panic`, the defaults `??` already reads
/// as never returning (`operators.rs`, `(C-Never)`)?  One list for both readers, so a guard
/// and a coalesce cannot disagree about which calls end the program.
pub(crate) fn is_halt_call(data: &crate::data::Data, v: &Value) -> bool {
    matches!(v.unspan(), Value::Call(d, _) if matches!(data.def(*d).name(), "n_exit" | "n_panic"))
}

/// `@FR-C-Never` — does `code` END in a halt: the halt call itself, or a block whose last
/// operator does.  Such a value never arrives, so it fits wherever a value is wanted.
pub(crate) fn ends_in_halt(data: &crate::data::Data, code: &Value) -> bool {
    match code.unspan() {
        Value::Block(bl) => bl.operators.last().is_some_and(|o| ends_in_halt(data, o)),
        other => is_halt_call(data, other),
    }
}

/// Give a value that ends in a halt ([`ends_in_halt`]) the value of type `tp` after the halt,
/// which no run reaches: the halt stays a statement, and every emitter types the result.
pub(super) fn give_halt_a_value(code: &mut Value, value: Value, tp: &Type) {
    if let Value::Block(bl) = code {
        bl.operators.push(value);
        bl.result = tp.clone();
    } else {
        let halt = std::mem::replace(code, Value::Null);
        *code = v_block(vec![halt, value], tp.clone(), "halt");
    }
}

/// Does `ops` reach its last operator only past a halt — the value behind it is never read?
/// A halt is the halting call, and its other spelling, a `return`, `break` or `continue`
/// statement of this block: a value `if` whose arm returns gets its sibling's null pushed behind
/// the `return` (`@FR-C-Never`), and counted as an arm that yields null it made the join `τ?`
/// (loft#2682).
pub(super) fn behind_a_halt(data: &crate::data::Data, ops: &[Value]) -> bool {
    ops.len() > 1
        && ops[..ops.len() - 1].iter().any(|o| {
            is_halt_call(data, o)
                || matches!(
                    o.unspan(),
                    Value::Return(_) | Value::Break(_) | Value::Continue(_)
                )
        })
}

/// `@FR-N-Guard` — can the body of a guard clause NOT fall through: it ends in `return`,
/// `break` or `continue`, or in a halt ([`is_halt_call`]).  Only the guard's narrowing asks
/// this; a block's TAIL conversion keeps asking [`is_block_divergent`], where a halt still
/// has a tail of its own.
fn guard_cannot_fall_through(data: &crate::data::Data, ops: &[Value]) -> bool {
    is_block_divergent(ops) || ops.iter().any(|v| is_halt_call(data, v))
}

/// Collected match arm data for enum/struct-enum match expressions.
pub(super) struct EnumArm {
    /// Discriminants for this arm — Vec allows or-patterns (multiple variants per arm).
    pub(super) discs: Vec<i32>,
    pub(super) code: Value,
    pub(super) tp: Type,
    pub(super) guard: Option<Value>,
    pub(super) bindings: Vec<Value>,
    /// The arm's test, when it is not a discriminant comparison.  A `null` arm over a
    /// nullable HEAP subject is the case: absence there is the store-pointer sentinel, not
    /// a discriminant, so the arm asks `OpRefIsNull` and `discs` says nothing about it
    /// (`@FR-L-Null-Which` — a local, a parameter and a return spell `S?` as the pointer).
    /// `None` keeps the ordinary discriminant chain.
    pub(super) cond: Option<Value>,
}

/// Where a group stands in its slice pattern, for `Parser::bind_alternation_group` (@C161).
#[derive(Clone, Copy)]
pub(super) struct AltSpan {
    pub(super) head_len: i32,
    pub(super) optional: bool,
}

/// The subject a vector match's slice patterns read: its held copy `v`, its element type and
/// size, and the variable its element views borrow from.
#[derive(Clone, Copy)]
pub(super) struct SliceSubject<'a> {
    pub(super) v: u16,
    pub(super) elm_tp: &'a Type,
    pub(super) elm_size: &'a Value,
    pub(super) borrow_src: u16,
}

/// One arm of a vector or tuple `match`, collected before the if-chain is assembled.
///
/// `guard` stays SEPARATE from `cond` instead of being ANDed into it, because the arm's
/// captures are assigned by `bindings` and a guard that reads a capture has to see it
/// already assigned.  ANDing the two ran the guard against unassigned variables, so
/// `(n, _, true) if n > 10` compared `0 > 10` and the arm silently did not match — which
/// is why enabling the parse alone would have turned a clean compile error into a wrong
/// answer (loft#839).
/// `(M-Total)`'s vector clause — what one slice pattern covers: the lengths it admits (`min`
/// alone when `exact`, every length from `min` otherwise) and whether its element patterns
/// are total (bare names, `_`, a type capture), so the arm set can be asked whether it covers
/// every length.  `None` from the reader where a predictive dispatch, a sub-rule or a cursor
/// built the arm: those are not length-shaped.
#[derive(Clone, Copy, Debug)]
pub(super) struct SliceShape {
    pub(super) min: i32,
    pub(super) exact: bool,
    pub(super) total: bool,
}

/// Do these arms, in order, cover every length a vector can have?  An exact arm covers its
/// length, a rest arm every length from its minimum, and an arm counts only with total
/// element patterns and no guard (`total(pat if cond) = false`).  The LAST arm must be one of
/// them: the chain drops its test as the fallback.  The fallback is `false`: an arm set this
/// cannot read keeps today's refusal, which names its cure.
pub(super) fn slice_arms_cover_every_length(arms: &[(Option<SliceShape>, bool)]) -> bool {
    let Some((Some(last), false)) = arms.last() else {
        return false;
    };
    if !last.total {
        return false;
    }
    let total: Vec<&SliceShape> = arms
        .iter()
        .filter(|(_, guarded)| !guarded)
        .filter_map(|(shape, _)| shape.as_ref())
        .filter(|shape| shape.total)
        .collect();
    let Some(open_from) = total.iter().filter(|s| !s.exact).map(|s| s.min).min() else {
        return false;
    };
    (0..open_from).all(|n| total.iter().any(|s| s.exact && s.min == n))
}

pub(super) struct PatternArm {
    /// The pattern test — a length check, element literals, or `None` for a total pattern.
    pub(super) cond: Option<Value>,
    pub(super) guard: Option<Value>,
    /// Assignments for this arm's captures.  Non-empty only when `guard` is `Some`;
    /// without a guard they are already folded into `code`, keeping the emitted IR of
    /// every existing match byte-identical.
    pub(super) bindings: Vec<Value>,
    pub(super) code: Value,
}

/// Is this arm or branch body a `null` — written bare (`0 => null`) or as a BLOCK
/// (`0 => { null }`)?
///
/// loft#936 established that a branch-merge slot must carry the result type's typed null
/// sentinel, never a bare `Value::Null`, which pushes nothing where the merge reads a
/// 12-byte `DbRef`.  The repair then has to RECOGNISE a null arm, and the block spelling is
/// the half that kept getting missed: three of the four match lowerings tested only the bare
/// form, so `match n { 0 => { null }, _ => { [n] } }` answered null for every `n` while the
/// bare-arm spelling of the same function was right.
///
/// One predicate for all of them, because the previous arrangement was one copy each.
///
/// ⚠ Do NOT fold this together with `Parser::arm_is_null`, which looks similar and answers a
/// DIFFERENT question.  That one also counts `OpNullRefSentinel` — the shape a null arm has
/// AFTER this repair has run — because its callers (the return-delivery selectors
/// `tail_if_has_null_arm` and `tail_nonnull_arm_count`) run later in the pipeline and have to
/// recognise the repaired form.  This one runs BEFORE the repair
/// and must match only unrepaired nulls; teaching it the sentinel would make it re-repair its
/// own output.  Two predicates, two lifecycle stages, measured to disagree exactly once over
/// the 858-program corpus — and that one disagreement is the nested-block tail `arm_is_null`
/// recurses into and this deliberately does not.
///
/// It also does not peel the TOP, unlike `arm_is_null`.  Measured before leaving it that way:
/// 4323 spanned values arrive here over the corpus and peeling changes the answer **0** times,
/// because a spanned arm is never a null arm — the same structural fact that keeps
/// `Return`/`Break`/`Continue` unspanned in block-operator position.
/// The null-arm recogniser of @FR-N-Match: which arm of a `match` on `τ?` is the `null` arm,
/// so the other arms bind the `τ`.
///
/// loft#2339 — a block ARM that binds names first (`PN { name } => { …; null }`) arrives as the
/// `match_arm` block of its bindings whose last operator is the body BLOCK; the null is that
/// block's tail.  Not followed, the arm was left a value-less block beside value arms: the
/// interpreter answered null for every arm after it, the C backend refused it.
pub(super) fn arm_body_is_null(code: &Value) -> bool {
    match code {
        Value::Null => true,
        Value::Block(bl) if bl.name == FORWARD_CALL => false,
        Value::Block(bl) => bl.operators.last().is_some_and(|o| {
            matches!(o.unspan(), Value::Null)
                || (matches!(o, Value::Block(_)) && arm_body_is_null(o))
        }),
        _ => false,
    }
}

/// Does every path of `code` answer the bare `null` or leave — a `return`, `break`, `continue`
/// or halt — with at least one path answering the `null`, so the arm's own code carries no
/// value of the join's type?  A nested `match` (an `if` chain) whose arms are `null` or
/// `return` is one; an arm that only leaves is `never`, not a null arm.  Such an arm keeps its
/// code and takes the join's typed null BEHIND it: replacing it dropped its `return` (both
/// backends answered null), and leaving it untyped left the interpreter's chain reading a
/// slot the arm never wrote.  `@FR-N-Join`'s null arm, for an arm that is not the literal.
pub(super) fn yields_only_null(data: &crate::data::Data, code: &Value) -> bool {
    null_paths(data, code) == Some(true)
}

/// `Some(answers_null)` when every path of `code` answers the bare `null` or leaves — true when
/// at least one answers the `null` — and `None` when a path answers anything else.
fn null_paths(data: &crate::data::Data, code: &Value) -> Option<bool> {
    match code.unspan() {
        Value::Null => Some(true),
        Value::Return(_) | Value::Break(_) | Value::Continue(_) => Some(false),
        Value::Block(bl) if bl.name == FORWARD_CALL => None,
        Value::Block(bl) if is_block_divergent(&bl.operators) => Some(false),
        Value::Block(bl) => null_paths(data, bl.operators.last()?),
        Value::If(_, then_b, else_b) => Some(null_paths(data, then_b)? | null_paths(data, else_b)?),
        other => is_halt_call(data, other).then_some(false),
    }
}

/// The name of the block that spells a pass-1 PLACEHOLDER arm: a `match` arm calling a function
/// declared further down, which pass 1 cannot type and builds no IR for.  Left as the bare
/// `Value::Null` it was handed, it read as the `null` literal — to the arm joins (loft#2305) and to
/// the text-accumulator gate (`if_tail_yields_text`), which then answered differently on the two
/// passes and left a `text?` match to native's mixed-arm join (E0308).  Spelled apart, each
/// recogniser answers by the notion: no null arm, and an arm that yields a value, as the call
/// will on pass 2.  Pass-1 IR is never emitted, so nothing downstream sees it.
pub(super) const FORWARD_CALL: &str = "forward_call";

/// Spell a placeholder arm apart from the `null` literal (`FORWARD_CALL`), where
/// [`arm_body_is_null`] finds its bare `Value::Null`.
pub(super) fn mark_forward_call(code: &mut Value) {
    let stand_in = v_block(vec![Value::Null], Type::Unknown(0), FORWARD_CALL);
    match code {
        Value::Block(bl) if bl.name != FORWARD_CALL => {
            // The null [`arm_body_is_null`] finds: the block's last operator, or the tail of a
            // block that is its last operator.
            if let Some(last) = bl.operators.last_mut() {
                if matches!(last.unspan(), Value::Null) {
                    *last = stand_in;
                } else if matches!(last, Value::Block(_)) {
                    mark_forward_call(last);
                }
            }
        }
        Value::Null => *code = stand_in,
        _ => {}
    }
}

/// Put `typed_null` where [`arm_body_is_null`] found the null, in place.
///
/// A block keeps its block — only its LAST operator is replaced, and its result type is
/// restated, so the arm still delivers through the same slot the merge reads.
pub(super) fn set_arm_null_typed(code: &mut Value, typed_null: &Value, result_type: &Type) {
    match code {
        Value::Block(bl) => {
            let last = bl.operators.len() - 1;
            if matches!(bl.operators[last], Value::Block(_)) {
                set_arm_null_typed(&mut bl.operators[last], typed_null, result_type);
            } else {
                bl.operators[last] = typed_null.clone();
            }
            bl.result = result_type.clone();
        }
        other => *other = typed_null.clone(),
    }
}

/// One guarded arm of a `match` chain — `pat if guard => body`, whose pattern test is `cmp` and
/// whose captures are `bindings` — falling to `rest`, the chain of every later arm.
///
/// `@FR-M-Once`: the guard is part of its arm's condition, `cmp && { bindings; guard }`, so
/// `rest` is placed ONCE and a failed guard reaches it as the ordinary fall-through
/// (`@FR-P-Guard`).  The bindings still run once, only after `cmp` holds, and before the guard
/// reads them — a slice arm's `..name` materialisation and a PEG cursor advance cannot run
/// twice.  `LOFT_NO_GUARD_ARM=1` (`keys::guard_arm_enabled`) builds the copying shape instead,
/// `if cmp { bindings; if guard { body } else rest } else rest`, whose copies compound per
/// guard; it answers the same values, so it is the bisect switch and nothing more.
pub(super) fn guarded_arm(
    cmp: Value,
    bindings: Vec<Value>,
    guard: Value,
    body: Value,
    rest: Value,
    tp: &Type,
) -> Value {
    if !crate::keys::guard_arm_enabled() {
        let guarded = v_if(guard, body, rest.clone());
        let inner = if bindings.is_empty() {
            guarded
        } else {
            let mut stmts = bindings;
            stmts.push(guarded);
            v_block(stmts, tp.clone(), "match_arm")
        };
        return v_if(cmp, inner, rest);
    }
    let condition = if bindings.is_empty() {
        guard
    } else {
        let mut stmts = bindings;
        stmts.push(guard);
        v_block(stmts, Type::Boolean, "match_guard")
    };
    v_if(v_if(cmp, condition, Value::Boolean(false)), body, rest)
}

/// Assemble collected [`PatternArm`]s into the match's if-chain, last arm first.
///
/// A guarded arm with a pattern test is [`guarded_arm`]'s, as in the enum and scalar chains; a
/// guarded arm with none (a bare binding or `_`) is `{ <bindings>; if <guard> { <body> } else
/// { <rest> } }`, which places the rest once already.
pub(super) fn chain_pattern_arms(
    arms: Vec<PatternArm>,
    fallback: Value,
    result_type: &Type,
) -> Value {
    // The fn-ref widening `build_scalar_chain` does for a scalar subject, for the
    // pattern subject: an enum arm yielding a non-capturing lambda is the same bare
    // eight-byte d_nr meeting the same twenty-byte join (loft#1469).  The fallback is
    // widened too — it is the value every un-matched subject delivers.
    let mut chain = fallback;
    crate::parser::widen_bare_fn_ref(&mut chain, result_type);
    for mut arm in arms.into_iter().rev() {
        crate::parser::widen_bare_fn_ref(&mut arm.code, result_type);
        let Some(guard) = arm.guard else {
            chain = match arm.cond {
                Some(cond) => v_if(cond, arm.code, chain),
                None => arm.code,
            };
            continue;
        };
        chain = if let Some(cond) = arm.cond {
            guarded_arm(cond, arm.bindings, guard, arm.code, chain, result_type)
        } else {
            let guarded = v_if(guard, arm.code, chain);
            if arm.bindings.is_empty() {
                guarded
            } else {
                let mut stmts = arm.bindings;
                stmts.push(guarded);
                v_block(stmts, result_type.clone(), "match_arm")
            }
        };
    }
    chain
}

/// Returns true if the given AST value definitely returns on all code paths.
/// A block definitely-returns if its last statement is a `return`, or if it is
/// an `if` with an `else` where both branches definitely-return (recursive).
pub(crate) fn definitely_returns(val: &Value) -> bool {
    match val.tail() {
        Value::Return(_) => true,
        Value::If(_, t_branch, f_branch) => {
            // Both branches must definitely-return, and the else must not be null.
            !matches!(**f_branch, Value::Null)
                && definitely_returns(t_branch)
                && definitely_returns(f_branch)
        }
        _ => false,
    }
}

/// Match-arm type unification — strip `Type::RefVar(…)` wrappers before
/// delegating to `Type::is_same`.  Struct-enum pattern bindings yield a
/// `&T` borrow (e.g. `JString { value } => value` has type `&text`), while
/// sibling arms commonly return an owned `T` (`_ => ""`).  Requiring the
/// owned/borrow distinction to match exactly makes the straightforward
/// null-on-mismatch extractor pattern a compile error for no semantic
/// gain — the caller reads the value regardless of ownership.
pub(super) fn match_arm_types_unify(a: &Type, b: &Type) -> bool {
    let strip = |t: &Type| -> Type {
        match t {
            Type::RefVar(inner) => (**inner).clone(),
            _ => t.clone(),
        }
    };
    strip(a).is_same(&strip(b))
}

/// How the definition a method call reaches is chosen — see
/// [`Parser::parse_method_selecting`].
pub(crate) enum MethodSelect {
    /// The caller already knows the definition.
    Fixed(u32),
    /// `x.m(…)` on a concrete receiver: selected after the arguments, by name over the
    /// receiver's `dispatch` type; `fallback` is the attribute slot's routine.
    ByName {
        name: String,
        dispatch: Type,
        fallback: u32,
    },
}

/// `@FR-M-Match` — is `v` a PLACE, read the same each time it is read: a variable, or a field
/// or element of one at a constant or variable position?  A call, an expression that builds a
/// value, or anything else answers no, and the match binds it once.
pub(super) fn is_place(v: &Value, data: &crate::data::Data) -> bool {
    match v.unspan() {
        Value::Var(_) => true,
        Value::Call(d, args) if (*d as usize) < data.definitions.len() => {
            let name = data.def(*d).name();
            (name == "OpGetField" || name.starts_with("OpGetVector"))
                && args.first().is_some_and(|a| is_place(a, data))
                && args[1..]
                    .iter()
                    .all(|a| matches!(a.unspan(), Value::Int(_) | Value::Long(_) | Value::Var(_)))
        }
        _ => false,
    }
}

impl Parser {
    /// Consume the `=>` separator that follows a match-arm pattern.
    ///
    /// If the user wrote `->` instead (a common slip — `->` is the lambda
    /// return-arrow and the historical TUPLES.md design draft used `->`
    /// for arms), emit a precise diagnostic and consume the wrong arrow
    /// so the arm-loop can continue and parse the body.  Without this
    /// recovery the surrounding loop spins on the unconsumed token —
    /// see PROBLEMS.md P206.
    pub(super) fn expect_match_arm_arrow(&mut self) {
        // @PLN46/@PLN25 — `expr_not_null` is a TRANSIENT marker ("the field access just
        // parsed is non-null"), consumed by the very next operator.  A PATTERN reads the
        // subject's fields to bind its captures, so the last capture parsed leaves the
        // marker set with nothing in the pattern to consume it — and the arm BODY then
        // inherits it.  The first `??` in the body reports that stale name: an arm body
        // `(p ?? 0) + (q ?? 0)` under `[(A { p } B { q } |A { p } C { r })]` warned
        // "'r' is 'not null'", naming a capture the body never mentions, and on the
        // `(p ?? 0) + (r ?? 0)` shape it told the author to delete the `r ?? 0` that is
        // doing the work (dropping it yields null).  The `=>` is the pattern→body
        // boundary every arm passes through, so reset here — the same reset the
        // statement boundary already does (parse_block, "leak into a LATER statement").
        self.expr_not_null = false;
        self.expr_not_null_name.clear();
        // The pattern ends here: seal the names it bound into this arm's frame, which the end of
        // the arm's body restores (`end_pattern_arm`).  A guard (`if n > 5`) is before the arrow
        // and reads them; the body reads them; nothing after the arm does.
        let frame = std::mem::take(&mut self.pattern_binds_pending);
        self.pattern_bind_frames.push(frame);
        // Trace point: match arm-arrow consumption.  Captures whether
        // the parser is looking at `->` (wrong), `=>` (right), or
        // something else (recover via `recover_to`).  Recurring
        // vantage during match-pattern debugging (P206, plan-18).
        // Enable with `LOFT_TRACE=match`.
        crate::loft_trace!(
            match_arm,
            "expect arrow: peek_arrow={} peek_eq={} first_pass={}",
            self.lexer.peek_token("->"),
            self.lexer.peek_token("=>"),
            self.first_pass,
        );
        if self.lexer.peek_token("->") {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "match arm separator is `=>`, not `->`"
                );
            }
            self.lexer.has_token("->");
        } else if !self.lexer.has_token("=>") {
            // P206 + plan-18: emit the missing-arrow diagnostic, then
            // recover to the next arm boundary.  Without recovery, a
            // malformed pattern like `x @ 1 | x @ 2 => …` (where the
            // or-pattern loop's `parse_match_pattern` doesn't consume
            // `x @ N`) leaves the lexer parked on an unexpected token;
            // the surrounding scalar/tuple/enum match loop then
            // re-enters pattern parsing on the same unconsumed token
            // and spins (PROBLEMS.md plan-18 phase 01 finding).
            //
            // `token("=>")` already emitted "Expect token =>"; here we
            // skip ahead until a `,`, `}`, or `;` so the outer loop
            // can pick up the next arm or exit cleanly instead of
            // looping forever.
            if !self.first_pass {
                diagnostic!(self.lexer, Level::Error, "Expect token =>");
            }
            self.lexer.recover_to(&[",", "}", ";"]);
        }
    }

    // <block> ::= '}' | <expression> {';' <expression} '}'
    /// Does the definition being parsed take its return type FROM ITS BODY?
    ///
    /// True for a lambda, and only for a lambda. A lambda declares no return type, so its
    /// `returned()` reads `Void` while the body is parsed — the same value a function
    /// DECLARED with no return type has, and the opposite meaning: a placeholder waiting to
    /// be filled rather than a decision that nothing comes back.
    ///
    /// The name is the test the parser already uses for "is this a lambda" (`n___lambda_…`,
    /// minted by [`Parser::next_lambda_name`] in the same order on both passes).
    fn def_infers_its_return(&self) -> bool {
        self.context != u32::MAX
            && self
                .data
                .def(self.context)
                .label()
                .starts_with("n___lambda_")
    }

    /// Is the parser at `try {` — the one spelling of a `try` block (@C67)?
    fn at_try_block(&mut self) -> bool {
        if !matches!(self.lexer.peek().has, crate::lexer::LexItem::Identifier(ref t) if t == "try")
        {
            return false;
        }
        let link = self.lexer.link();
        self.lexer.cont();
        let brace = self.lexer.peek_token("{");
        self.lexer.revert(link);
        brace
    }

    /// Skip one `{ … }` block, nested braces included, when the parser is at its `{`.
    pub(super) fn skip_braced_block(&mut self) {
        if !self.lexer.peek_token("{") {
            return;
        }
        let mut depth = 0;
        loop {
            if self.lexer.has_token("{") {
                depth += 1;
            } else if self.lexer.has_token("}") {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            } else if self.lexer.peek().has == crate::lexer::LexItem::None {
                break;
            } else {
                self.lexer.cont();
            }
        }
    }

    pub(crate) fn parse_block(&mut self, context: &str, val: &mut Value, result: &Type) -> Type {
        // loft#1540 — an arm handed its SIBLING's function type converts with that type's
        // `const` parameters set aside: the join is the parameters BOTH arms declare `const`
        // (`parse_if`, `join_arm_into`), so an arm whose parameter is plain is not refused for
        // the order the arms were written in.  A declared destination still asks the direction
        // (`convert`) where the joined value meets it.
        let sibling_fn;
        let result = if matches!(context, "else" | "if" | "match_arm")
            && let Some(c) = result.function_consts()
            && c.bits() != 0
        {
            sibling_fn = result.with_function_consts(c.without_param_consts());
            &sibling_fn
        } else {
            result
        };
        // Cognitive complexity, charged here because `parse_block`'s `context` already names
        // the construct — one hook instead of one per parser entry point.  `match_arm` is
        // deliberately free: `parse_match` charges once for the whole construct, so a wide
        // flat dispatch stays cheap while nesting does not.
        let cc = match context {
            "if" | "for" | "while" => Some(1 + self.cc_nest),
            "else" => Some(1), // a plain `else` costs 1, with no nesting bonus
            "match_arm" => Some(0),
            _ => None,
        };
        if let Some(add) = cc {
            // Pass 2 only: the parser runs twice over every definition, so charging on both
            // doubles every score (`seq_ifs` read 16 for eight flat `if`s).  The nesting
            // depth still has to track on BOTH passes, or pass-1 bodies would be charged at
            // the wrong depth by a stale counter.
            if add > 0 && !self.first_pass {
                *self.complexity.entry(self.context).or_insert(0) += add;
            }
            self.cc_nest += 1;
            if !self.first_pass {
                let line = self.lexer.pos().line;
                let deepest = self.cc_deepest.entry(self.context).or_insert((0, 0));
                if self.cc_nest > deepest.0 {
                    *deepest = (self.cc_nest, line);
                }
            }
        }
        // @PLN152 step 5 — a nested block runs its own statement loop, which owns
        // `fit_armed`; without this the `if` BODY cleared the arming its own condition had
        // just used and the store was never split.  The fit belongs to the pair of
        // statements that produced it, so it is saved across every block this one contains
        // and restored for the loop that is still in the middle of that pair.
        let outer_fit = self.fit_armed.take();
        // `@FR-B-Scope` — this block is open while its statements parse.
        self.block_ord = self.block_ord.wrapping_add(1);
        self.block_path.push(self.block_ord);
        self.block_rebinds.push(Vec::new());
        // A loop's variable belongs to the loop's BODY (`@FR-B-Scope`, as in Rust): the `for`
        // header binds it, so this block is where it is bound.
        if matches!(context, "for" | "parallel for") {
            // Drained on BOTH passes, so a pass-1 binder never reaches a pass-2 body; recorded
            // on both too, under the pass's own key (loft#1700).
            let binders = std::mem::take(&mut self.pending_loop_binders);
            let lv = self.vars.current_loop_variable();
            for v in std::iter::once(lv).chain(binders) {
                if v != u16::MAX {
                    self.record_binding(v);
                }
            }
        }
        let cc_ret = self.parse_block_inner(context, val, result);
        self.block_path.pop();
        // A binding started after an earlier one ended (loft#1700) ends with this block: the
        // spelling names what it named before, so pass 2 opens every function on the same
        // variables pass 1 did.
        for (name, before) in self
            .block_rebinds
            .pop()
            .unwrap_or_default()
            .into_iter()
            .rev()
        {
            self.vars.set_name(VarName::written(&name), before);
        }
        self.fit_armed = outer_fit;
        if cc.is_some() {
            self.cc_nest -= 1;
        }
        cc_ret
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn parse_block_inner(&mut self, context: &str, val: &mut Value, result: &Type) -> Type {
        let mut last_fact = crate::data::AliasFact::Plain; // @PLN187
        if let Value::Var(v) = val
            && let Type::Reference(r, _) = self.vars.tp(*v).clone()
            && context == "block"
        {
            // We actually scan a record here instead of a block of statements
            // — the LHS is a pre-typed struct variable and `{ ... }` is its
            // body.  Disambiguate between struct-body `{ field: val, ... }`
            // and block-expression `{ expr }` (e.g. `{ S { a: 3 } }`) by peeking
            // at the first two tokens after `{`:
            //   - `ident :`  — struct body (canonical form).
            //   - `ident ,`  — likely struct-body typo (missing colons); keep
            //                  the struct-body path so parse_object's failure
            //                  produces the historical "Expect token ;"
            //                  diagnostic at the first bare identifier (test
            //                  INC#30 locks this wording).
            //   - anything else (e.g. `ident =`, `ident {`, `[`, a literal) —
            //                  block expression; fall through.
            let link = self.lexer.link();
            self.lexer.token("{");
            let looks_like_struct_body = self.lexer.has_identifier().is_some()
                && ((self.lexer.peek_token(":") && !self.lexer.peek_token(":="))
                    || self.lexer.peek_token(","));
            self.lexer.revert(link);
            if looks_like_struct_body {
                let prev_anon = std::mem::replace(&mut self.in_anonymous_object, true);
                self.parse_object(r, val);
                self.in_anonymous_object = prev_anon;
                return Type::Reference(r, Deps::none());
            }
        }
        // loft#1828 — the capture list reported just before this body stood where the body
        // belongs, so the author's body WAS that list: carry on as though the cure were
        // written (`is V { f } { … }`) with an arm of no value, which adopts its sibling's
        // type.  Demanding the `{` here reported the one mistake as four more `Expect token`
        // errors, at the `else` and beyond (the loft#989 discipline).  Only at exactly the
        // token after that list: any other body is the author's, and is read as one.
        if let Some(at) = self.capture_took_body.take()
            && at == self.lexer.peek().position
            && !self.lexer.peek_token("{")
        {
            // `never`, so the join adopts the sibling arm's type (`C-Never`) and the value's
            // consumers stay quiet: `void` here reported the one mistake again at every
            // use of the `if`'s value.
            *val = v_block(Vec::new(), Type::Never, "empty block");
            return Type::Never;
        }
        self.lexer.token("{");
        if self.lexer.has_token("}") {
            *val = v_block(Vec::new(), Type::Void, "empty block");
            return Type::Void;
        }
        let mut t = Type::Void;
        let mut l = Vec::new();
        let mut terminated: Option<&str> = None;
        // Whether a statement of THIS block left it unconditionally — `terminated` is cleared
        // once its warning is out, and this is the fact that outlives the warning.
        let mut diverged = false;
        // `(C-Never)` — a statement whose value never arrives (`x = if c { return 1 } else {
        // return 2 }`) ends the block's reachable part: the statements after it are parsed for
        // their diagnostics and kept out of the IR, which no run reaches (loft#2388).
        let mut unreachable_rest = false;
        // @PLN25/#585 guard-clause flow-narrowing: a `narrowed_non_null` push made INSIDE this
        // block (by a fall-through guard, below) holds only for the rest of THIS block, so record
        // the entry depth and restore it before returning. Without the restore the proof leaks to
        // sibling blocks / later functions (whose var slots collide), silently suppressing real
        // `(N-Store)` warnings.
        let nn_base = self.narrowed_non_null.len();
        // …and the same discipline for the INDEX in-bounds proofs a fall-through guard
        // establishes (`@FR-N-Domain`'s "guard" elision).  Same reason as above: a pair pushed
        // by a guard clause inside this block holds only for the rest of THIS block, and var
        // slots collide across functions, so leaking it would elide a `τ?` somewhere unrelated.
        let ib_base = self.index_bounded.len();
        // …and the DIVISOR proof, the third of `@FR-N-Domain`'s families, on the same discipline.
        let dz_base = self.divisor_nonzero.len();
        // …and the MATH family's sign proofs, on the same block discipline.
        let ms_base = self.math_sign_proven.len();
        let vp_base = self.variant_proven.len();
        let mut block_capture_aliases: Vec<(String, Option<u16>)> = Vec::new();
        // T1.7: track the start-position of the last expression for not-null diagnostics.
        let mut last_expr_peek = self.lexer.peek().clone();
        self.block_tail_null_literal = false;
        self.block_tail_empty_literal = false;
        // @PLN152 step 5 — the narrow store this block pushed LAST, and where it sits in `l`.
        // The fit-failure of a store lives across exactly one statement boundary: offered to
        // the statement that follows, and gone after it.  Held here rather than on the
        // parser because "the previous statement of THIS block" is a fact only this loop
        // has, and a nested block must not inherit it.
        let mut pending_fit: Option<crate::parser::fit::FitFusion> = None;
        let mut fit_store_at = 0usize;
        // `@FR-O-Borrow-Final` — where the block's last statement starts, and the count of
        // unsettled calls before it: the tail's value reads through one when the count moved.
        let mut tail_at = *self.lexer.pos();
        let mut tail_mark = self.unsettled_calls;
        loop {
            let line = self.lexer.pos().line;
            if line > self.line {
                if matches!(l.last(), Some(Value::Line(_))) {
                    l.pop();
                }
                l.push(Value::Line(line));
                self.line = line;
                // loft#665 piece 3 — where the parse is, so an internal panic points at the
                // user's line instead of a compiler source file (`parse_file`).
                self.compile_pos = Some(*self.lexer.pos());
            }
            if self.lexer.has_token(";") {
                continue;
            }
            // The statement before this one may hold a `loop-source-written` notice until
            // what follows it is known.
            self.settle_loop_write();
            if self.lexer.peek_token("}") {
                break;
            }
            // @PLN244 — a marker above the loop this statement is.
            if self.has_loop_mark() {
                continue;
            }
            self.state_trace("stmt");
            let stmt_at = *self.lexer.pos();
            // Where the statement's first token starts: `pos()` is the END of the token the
            // lexer holds, so a cure that inserts before the statement needs the peek.
            let stmt_start = *self.lexer.peek_pos();
            tail_at = stmt_at;
            tail_mark = self.unsettled_calls;
            // @C67 — loft has no `try { … } catch { … }`, and was refusing it as a bare
            // "Expect token ;" that named neither the decision nor the spelling to use.  Said
            // by name, then both blocks are skipped so nothing cascades.  Only `try` directly
            // followed by `{`: a variable called `try` stays an ordinary name.
            if self.at_try_block() {
                if !self.first_pass {
                    // At the `try` the parser is holding, not the token before it.
                    let at = self.lexer.peek().clone();
                    self.lexer.specific(
                        &at,
                        Level::Error,
                        "loft has no `try`/`catch` — an operation that can fail answers a value \
                         you test: `r = f(); if r == null { … }`, or `f() ?? <default>`.  An \
                         internal fault is not caught; it stops the program so its supervisor \
                         sees it",
                    );
                }
                self.lexer.cont();
                self.skip_braced_block();
                if matches!(self.lexer.peek().has, crate::lexer::LexItem::Identifier(ref t) if t == "catch")
                {
                    self.lexer.cont();
                    if matches!(self.lexer.peek().has, crate::lexer::LexItem::Identifier(_)) {
                        self.lexer.cont();
                    }
                    self.skip_braced_block();
                }
                continue;
            }
            // detect file-scope-only declarations inside a block and
            // emit a single clean diagnostic instead of cascading parse
            // errors like "Expect token =" + "Expect constants to be in
            // upper case".  `fn` is special-cased because `fn(args) {...}`
            // is also a lambda expression — only reject `fn <name>(...)`.
            let bad_kw: Option<&'static str> = if self.lexer.peek_token("struct") {
                Some("struct")
            } else if self.lexer.peek_token("enum") {
                Some("enum")
            } else if self.lexer.peek_token("type") {
                Some("type")
            } else if self.lexer.peek_token("interface") {
                Some("interface")
            // @F47 — library imports / module system (use forms, pub)
            } else if self.lexer.peek_token("use") {
                Some("use")
            } else if self.lexer.peek_token("pub") {
                Some("pub")
            } else if self.lexer.peek_token("fn") {
                // distinguish `fn(args)` (lambda) from `fn name(args)`.
                let lexer_link = self.lexer.link();
                self.lexer.token("fn");
                let is_named_fn =
                    !matches!(self.lexer.peek().has, crate::lexer::LexItem::Token(t) if t == "(");
                self.lexer.revert(lexer_link);
                if is_named_fn { Some("fn") } else { None }
            } else {
                None
            };
            if let Some(kw) = bad_kw {
                if !self.first_pass {
                    // About the token the parser is HOLDING, not about anything it has
                    // consumed: the offending keyword is still the current token here
                    // (`token(kw)` below is what consumes it).  So this site names its
                    // position rather than taking `report_pos`'s consumed-source default,
                    // which would put the caret on the line above.
                    let at = self.lexer.peek().clone();
                    // @C63 — a `fn` is defined at file scope only; one inside a body or block is
                    // refused.
                    self.lexer.specific(
                        &at,
                        Level::Error,
                        &format!(
                            "'{kw}' definitions must be at file scope, not inside a function or block"
                        ),
                    );
                }
                // Consume the offending declaration: skip until the matching
                // top-level `}` or the outer block's `}`/`;`.
                self.lexer.token(kw);
                let mut depth: i32 = 0;
                while depth >= 0 {
                    if self.lexer.has_token("{") {
                        depth += 1;
                    } else if self.lexer.peek_token("}") {
                        if depth == 0 {
                            break;
                        }
                        self.lexer.token("}");
                        depth -= 1;
                    } else if self.lexer.peek().has == crate::lexer::LexItem::None {
                        break;
                    } else {
                        self.lexer.cont();
                    }
                }
                self.lexer.has_token(";");
                continue;
            }
            // Warn about unreachable code after an unconditional terminator.
            if let Some(kind) = terminated {
                if !self.first_pass {
                    // About the token the parser is HOLDING — the first token of the
                    // unreachable statement, which is what the caret should sit on.  So
                    // this site names its position rather than taking `report_pos`'s
                    // consumed-source default, which would point at the terminator above.
                    let at = self.lexer.peek().position;
                    self.lexer.pos_diagnostic_coded(
                        Level::Warning,
                        &at,
                        "unreachable-code",
                        &format!("Unreachable code after {kind}"),
                    );
                    self.lexer.fix_last(crate::diagnostics::Fix {
                        kind: crate::diagnostics::FixKind::Mechanical,
                        title: "delete the unreachable statements".to_string(),
                        condition: None,
                        edit: None,
                        concept: "functions",
                        concept_ref: "@F16",
                    });
                }
                // Only warn once per terminator
                terminated = None;
            }
            let mut n = Value::Null;
            last_expr_peek = self.lexer.peek().clone();
            // @PLN22 Phase 1 — hint the block's expected enum so a bare
            // value-position variant tail (`fn f() -> Light { Red }`, or an
            // `if c { Red } else { Green }` block) resolves against it.  SAVE and
            // RESTORE the prior hint rather than clearing to Unknown, so sibling
            // statements / if-branches under the same expected type each still see
            // it (clearing made only the FIRST branch of an `if`-return resolve).
            let saved_expected = self.expected.clone();
            // @PLN90 W8 — thread a VECTOR result type into the block's statements too (not just
            // enum tails), so an empty `[]` value-tail (`match e { _ => { [] } }`) is TYPED and
            // materialises a REAL empty vector instead of folding to `Void`. Without it the empty
            // arm collapses, desyncing single-line (a `Null` else) vs multi-line (a `return null`
            // fallthrough) delivery — a layout-sensitive fragility. Mirrors the enum-tail hint and
            // the explicit-`return []` type-threading (@P365). The fresh-vector-in-arm double
            // `OpFreeRef` this exposes is PRE-EXISTING (a non-empty `{ [7,8,9] }` arm has it too)
            // and POISON-idempotent — not introduced here.
            // loft#703 — a KEYED result threads for the same reason: `[K { … }]` infers
            // `vector<K>` wherever it stands, so a keyed tail has no other way to say
            // which container to build.
            // @PLN124/loft#837 — an INTERPOLATION TARGET threads for the third time for
            // the same reason: `fn q(name: text) -> Query { "hi {name}" }` has no other
            // way to say which type the string builds, and LOFT_LITERALS.md § "Building a value
            // instead of text" lists the return type beside the assignment and the
            // parameter.  `interpolation_target` is a pure lookup (Reference → struct →
            // defines `lit`), so widening the gate costs a def-table probe on block tails
            // whose result is a struct.
            // loft#1067 — a `fn(…)` result threads for the FOURTH time for the same
            // reason: `fn make() -> fn(integer) -> integer { |x| { x * 2 } }` has no
            // other way to say what `x` is, and the return type is as much an expected
            // type as a parameter is.
            // loft#1122 — a TUPLE result threads for the fifth, and it is the entry that
            // says this list wants a rule rather than a fifth `||`: a member whose parse
            // needs the expected type (a bare variant, an empty collection literal) had
            // nothing to resolve against here, while a DECLARED LOCAL of the same type
            // accepted it — that position reads its destination from `var_tp` and never
            // needed the channel.  `seeds_tuple_hint` is the one home for the tuple
            // question, asked at the argument sites too; the general census of this
            // channel's ten push sites and six admission lists is QUALITY-history.md § B6t.
            // loft#1130 — and `yield` is the SAME question about the same declared type,
            // so the list is one home both spellings read (`seed_leaving_value_hint`).
            self.seed_leaving_value_hint(result);
            // @PLN46/@PLN25: `expr_not_null` is a TRANSIENT marker — "the field access just
            // parsed is non-null" — used by the very next operator (`p.field ?? d`'s defended
            // read, the redundant-null-check on `p.field == null`). A field access that ENDS a
            // statement (`m.value = 20;`) leaves it set with nothing to consume it, so it would
            // leak into a LATER statement's null-check and mis-fire "redundant null check" on an
            // unrelated operand (surfaced by F2: `m.value`/`cur.value` became non-null, so
            // `while cur != null` wrongly warned "always true" naming the stale 'value'). Reset
            // it at each statement boundary; the within-statement `?? d` / `== null` tracking is
            // untouched (both operand and consumer parse inside this one `self.expression`).
            self.expr_not_null = false;
            // `@FR-E-Uncomp-Seen` — arm the preceding store's fit status for THIS statement, and
            // only when it opens with `if`: that is the whole of the adjacency rule, and the
            // `take` is what makes it one statement wide rather than "until someone asks".
            let (armed, unfused) = match pending_fit.take() {
                Some(c) if self.lexer.peek_token("if") => (Some(c), None),
                other => (None, other),
            };
            // C127 — death one: the next statement does not open with `if`, so no `!place`
            // can reach this store's fit status.  `retire_fit_candidate` is the one home for
            // all three deaths.
            self.retire_fit_candidate(unfused);
            self.fit_armed = armed;
            self.fit_candidate = None;
            // loft#1382 — statement position, decided by the ONE reader that knows it.  A
            // statement beginning with `if` or `match` has its value discarded
            // (`@FR-F-Block`), so its arms need not agree with each other; a value-position
            // one never starts its statement (`v = if …` starts with `v`), which is what
            // makes a single peek sufficient.  `parse_if` consumes the flag, so a nested
            // value-`if` inside a statement one does not inherit it.
            let saved_stmt_if = self.stmt_if_pending;
            self.stmt_if_pending = self.lexer.peek_token("if") || self.lexer.peek_token("match");
            let pending_before = self.pending_arm_mismatch.take();
            let outer_walk_mark = std::mem::replace(&mut self.walk_write_mark, false);
            t = self.expression(&mut n);
            let walk_marked = std::mem::replace(&mut self.walk_write_mark, outer_walk_mark);
            if self.lexer.has_token("..") {
                self.lexer.has_token("=");
                // `@FR-I-Cursor` — `r = a..b as iterator<T>` meant the parenthesised cast.
                let end_cast = self.range_end_casts_to_cursor();
                if end_cast {
                    self.refuse_range_end_cast();
                }
                if !self.lexer.peek_token(";") && !self.lexer.peek_token("}") {
                    let mut discard_till = Value::Null;
                    self.expression(&mut discard_till);
                }
                if !self.first_pass && !end_cast {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a range is not a value — iterate it in a `for` loop or cast it to a \
                         cursor with `(a..b) as iterator<integer>`"
                    );
                }
            }
            last_fact = std::mem::take(&mut self.operand_fact); // @PLN187
            self.state_trace_value(&stmt_at, &t);
            self.state_trace_vars(&stmt_at);
            // `@FR-H-Write-Else` — an `else` left over after a whole statement can only be a
            // store's failure arm: an `if` or a value-`if` has already consumed its own.
            if self.lexer.peek_token("else") {
                self.parse_store_else(&mut n);
                t = Type::Void;
            }
            if unreachable_rest {
                // Behind a value that never arrives: parsed, not kept.
                self.lexer.has_token(";");
                if self.lexer.peek_token("}") {
                    break;
                }
                continue;
            }
            // `(C-Never)` — a local bound to a value that never arrives has no value to hold:
            // the statement is the diverging value itself.  Its local is typed `Never`, which
            // the slot allocator gives no slot, so the store into it was dropped with its
            // `return`s (a text local: the function answered the code after it) or its read
            // was an internal error (an integer).  An error's poison is a `Never` local too —
            // reported already, in a program that will not run — so a parse with an error
            // leaves the statement as it was: rewritten there, the parse lost its footing and
            // added an "Expect token ;" to a program's own two errors.
            if !self.first_pass
                && self.lexer.diagnostics().error_count() == 0
                && let Value::Set(v, rhs) = n.unspan()
                && matches!(self.vars.tp(*v).base(), Type::Never)
                && !matches!(rhs.unspan(), Value::Null)
            {
                n = (**rhs).clone();
                t = Type::Never;
                unreachable_rest = true;
                terminated = Some("a value that never arrives");
                self.lexer.has_token(";");
            }
            self.block_tail_null_literal = matches!(&last_expr_peek.has, LexItem::Token(tok) if *tok == "null")
                && matches!(n.unspan(), Value::Null);
            // loft#2407 — a tail `[]` read with no element type (`parse_vector`'s `Insert([Null])`).
            self.block_tail_empty_literal = matches!(&last_expr_peek.has, LexItem::Token(tok) if *tok == "[")
                && match n.unspan() {
                    Value::Null => true,
                    Value::Insert(items) => matches!(items.as_slice(), [Value::Null]),
                    _ => false,
                };
            self.stmt_if_pending = saved_stmt_if;
            // @PLN152 step 5 — a `!place` in that `if`'s condition took the fit temp, so
            // split the store that is already in `l`: the checked cast binds the temp, and
            // the store's own range guard now reads it.  Values are unchanged by
            // construction — an out-of-range subject casts to null and `OpRangeDefault`
            // answers the same default it answered for the raw value, and an in-range one
            // passes straight through.
            // C127 — death two: the `if` ran but its condition named no `!place` of this
            // store, so the candidate comes back with no temp.
            let retired = self.fit_armed.take();
            if retired.as_ref().is_some_and(|f| f.fit_var.is_none()) {
                self.retire_fit_candidate(retired.clone());
            }
            if let Some(fit) = retired.and_then(|f| f.fit_var.map(|v| (f, v))) {
                let (cand, fit_var) = fit;
                let mut composed = Value::Null;
                if let Some(slot) = crate::parser::fit::guard_slot(&self.data, &mut l[fit_store_at])
                    && let Value::Call(_, guard_args) = slot.unspan_mut()
                {
                    composed = std::mem::replace(&mut guard_args[0], Value::Var(fit_var));
                }
                debug_assert!(
                    !matches!(composed, Value::Null),
                    "@PLN152 armed a store whose range guard could not be found"
                );
                self.dn4_checked_cast(&mut composed, &Type::Integer(cand.spec), &crate::data::I64);
                l.insert(fit_store_at, v_set(fit_var, composed));
            }
            // …and CONFIRM it here, where the `;` is finally visible.  `@FR-F-Block` discards
            // a block's value *"only where the BLOCK itself is a statement — a `;`-terminated
            // one"*, and a leading `if` does not prove that: a function TAIL also begins its
            // statement, and there the value is the function's, so its arms must still agree
            // (`fn t() { if c { 2 } else { "a" } }` is a real error, `parse_errors::wrong_if`).
            // The gate below therefore RECORDS the mismatch instead of reporting it, and this
            // is where it is either dropped — the construct was a statement — or reported.
            // Deciding here rather than by looking ahead is what keeps the lexer untouched:
            // a scan to the end of the construct has to re-lex it, and reverting that left
            // the parser mis-positioned on 250 tests.
            if let Some(m) = self.pending_arm_mismatch.take()
                && !self.lexer.peek_token(";")
            {
                self.arm_mismatch_report(&m);
            }
            self.pending_arm_mismatch = pending_before;
            self.expected = saved_expected;
            // Track unconditional terminators at block scope.
            // if/else/loop/match contain terminators inside branches — not unconditional.
            match &n {
                Value::Return(_) => terminated = Some("return"),
                Value::Break(_) => terminated = Some("break"),
                Value::Continue(_) => terminated = Some("continue"),
                _ => {}
            }
            diverged |= terminated.is_some();
            // A PROJECTION proof holds for the first statement of the block and no further.
            // Unlike a name's, its lifetime cannot be tracked — anything reaching any part of
            // the path invalidates it, including a call the parser cannot see through — so it
            // is dropped after one statement rather than reasoned about.  That is exactly what
            // keeps `if !db.map[k] { … } else { db.map[k].val }` narrowed while
            // `else { f(); db.map[k].val }` is not, and it errs toward WARNING, which is the
            // safe direction: a missed narrowing costs a diagnostic on correct code, a wrong
            // one costs silence on a null read.
            self.narrowed_non_null_exprs.clear();
            // @PLN25/#585 guard-clause flow-narrowing: after `if <null-test> { <unconditional
            // exit> }` WITHOUT an else, the null case has already left the block, so the
            // fall-through proves the tested var non-null for the rest of THIS block — the same
            // fact `if v { … }` establishes for its THEN branch, applied to the fall-through.
            // Conservative: only a SIMPLE negated-nullness test of one name (`!v` / `v == null`,
            // i.e. `narrowing_from_condition` proving `v` non-null on the ELSE side) and only an
            // UNCONDITIONALLY divergent body with no else. A body that can fall through, a
            // `v != null` / truthy `v` guard (fall-through is the NULL case), or a compound
            // condition all correctly decline to narrow (they still warn).
            // `@FR-N-Guard` — a guard whose test is an `||` of tests (`if a || p == null {
            // return … }`) fails every one of them on the fall-through, so each disjunct proves
            // its else side there: one test is the one-disjunct case.
            if let Value::If(test, true_code, false_code) = n.unspan()
                && matches!(false_code.unspan(), Value::Null)
                && let Value::Block(bl) = true_code.unspan()
                && guard_cannot_fall_through(&self.data, &bl.operators)
            {
                for d in disjuncts(test) {
                    if let Some((v, false)) = self.narrowing_from_condition(d)
                        && !self.narrowed_non_null.contains(&v)
                    {
                        self.narrowed_non_null.push(v);
                    }
                }
            }
            // The INDEX twin of the guard clause above, on the same three conditions — no else,
            // an unconditionally divergent body, and a condition that proves the fact on the
            // FALL-THROUGH.  `if idx < 0 or idx >= len(v) { return … }` states the bad case and
            // leaves, so the rest of this block has `v[idx]` in-bounds; `@FR-N-Domain` names a
            // GUARD among its elisions and this is one, but only the `if idx < len(v) { … }`
            // spelling was ever read, so the promise depended on which way the test was written
            // (published `stage` 0.18.1 `frame_of` writes the second).
            if let Value::If(test, true_code, false_code) = n.unspan()
                && matches!(false_code.unspan(), Value::Null)
                && let Value::Block(bl) = true_code.unspan()
                && guard_cannot_fall_through(&self.data, &bl.operators)
            {
                let caps = std::collections::HashMap::new();
                for d in disjuncts(test) {
                    for pair in
                        crate::parser::operators::collect_guard_pairs_negated(d, &self.data, &caps)
                    {
                        if !self.index_bounded.contains(&pair) {
                            self.index_bounded.push(pair);
                        }
                    }
                }
                // The DIVISOR twin, and the reason all three of these sit together: `if d == 0 {
                // return … } … a / d` is the index gap one family over, and the fact was already
                // being computed — `divisor_proof_from_condition` answers "proven on the ELSE
                // side" for `d == 0` — with nothing consuming it on the fall-through.  Walking
                // `@FR-N-Domain` as a RULE rather than as a site is what turned that up: one
                // promise, three families, three sets of admissible spellings.
                for d in disjuncts(test) {
                    if let Some((v, false)) = self.divisor_proof_from_condition(d)
                        && !self.divisor_nonzero.contains(&v)
                    {
                        self.divisor_nonzero.push(v);
                    }
                    // …and the MATH twin: `if x < 0.0 { return … } … sqrt(x)` is the same
                    // guard clause one family over.
                    if let Some((v, sg, false)) = self.math_sign_proof_from_condition(d)
                        && !self.math_sign_proven.iter().any(|(slot, _)| *slot == v)
                    {
                        self.math_sign_proven.push((v, sg));
                    }
                    // …and the VARIANT twin (`@FR-N-Guard` × `@FR-E-Is`): `if s is not Circle {
                    // return … }` (or `if !(s is Circle) { return … }`) proves `s` is `Circle`
                    // (or in `V₁ | … | Vₖ`) for the rest of this block.
                    if let Some((subj, discs, false)) = self.variant_proof_from_condition(d) {
                        self.prove_variant(subj, discs);
                    }
                }
            }
            let guard_capture_binds =
                if let Some((caps, binds)) = self.pending_guard_captures.take() {
                    for (name, v_nr) in caps {
                        let old = self.name_capture(&name, v_nr);
                        block_capture_aliases.push((name, old));
                    }
                    binds
                } else {
                    Vec::new()
                };
            // `@FR-N-Guard` — an `assert` proves its condition on the fall-through: a failed
            // assert halts, and it is checked in every build.  So it feeds the same four
            // families as the guard clause above, from the condition's THEN side.
            if let Some(test) = self.assert_condition(&n) {
                let test = test.clone();
                // Every fact the condition proves where it holds — `assert(a != null && b !=
                // null)` proves BOTH (`t₁ && t₂` proves what each tᵢ proves).  The single-fact
                // `narrowing_from_condition` answers a compound with its FIRST fact only, which
                // narrowed `a` and left `b` nullable: two reads of one shape answered apart.
                for (v, p) in self.narrowings_from_condition(&test) {
                    if p && !self.narrowed_non_null.contains(&v) {
                        self.narrowed_non_null.push(v);
                    }
                }
                let caps = std::collections::HashMap::new();
                for pair in crate::parser::operators::collect_guard_pairs(&test, &self.data, &caps)
                {
                    if !self.index_bounded.contains(&pair) {
                        self.index_bounded.push(pair);
                    }
                }
                if let Some((v, true)) = self.divisor_proof_from_condition(&test)
                    && !self.divisor_nonzero.contains(&v)
                {
                    self.divisor_nonzero.push(v);
                }
                if let Some((v, sg, true)) = self.math_sign_proof_from_condition(&test)
                    && !self.math_sign_proven.iter().any(|(slot, _)| *slot == v)
                {
                    self.math_sign_proven.push((v, sg));
                }
                if let Some((subj, discs, true)) = self.variant_proof_from_condition(&test) {
                    self.prove_variant(subj, discs);
                }
            }
            // `@FR-I-Replace` — a statement that may replace an enclosing walk's source is
            // bracketed by two empty `walk replace` blocks, where the isolation puts the walk's
            // copy; its own statements stay where they are, in this block's scope.
            let bracket_walk_write = walk_marked
                && !matches!(n.unspan(), Value::Null)
                && !matches!(n.unspan(), Value::Insert(ls) if ls.is_empty());
            if bracket_walk_write {
                l.push(v_block(Vec::new(), Type::Void, "walk replace"));
            }
            if let Value::Insert(ls) = n {
                let spliced = !ls.is_empty();
                Self::move_insert_elements(&mut l, ls);
                // The statement's own parts are spliced flat, so mark where it ENDS: a
                // `Line` marker is the statement boundary the scope pass reads, and without it
                // `v = [mk(2)]` and `v = []; v += [mk(2)]` on one line lower to the same
                // statements (`(H-Drop)`'s reassignment clause releases between them).  The
                // next statement's own marker replaces it when the line advances, and the
                // block's end drops a trailing one.
                if spliced && !matches!(l.last(), Some(Value::Line(_))) {
                    l.push(Value::Line(self.line));
                }
                // preserve `Type::Rewritten(_)` when flattening an
                // Insert.  A first-pass `parse_object` struct literal
                // returns `Type::Rewritten(Type::Reference(_))` together
                // with a Value::Insert body that has no terminating
                // Var — the Rewritten tag is the only signal that a
                // value of that type is produced.  Blindly resetting
                // `t = Void` here caused `x = { S { a: 3 } }` to infer
                // `x: void` in first_pass, which then tripped the
                // "cannot change type from void to S" diagnostic in
                // second_pass when the real Reference(S) type arrived.
                //
                // …and preserve `Type::Never` for the same reason: a `return` whose value is
                // COPIED into the caller's buffer (`return b.items`, a projection of a local)
                // is lowered as an Insert of copy, frees and the `return` itself, and the
                // statement still diverges.  Reset to Void, the arm read as a statement and
                // the `if` around it as one too, so a sibling `else { head(n) }` had its
                // value dropped and the function answered an empty vector — silently, on
                // both backends, while the diverging arm's own path (the only one loft#1495's
                // guard ran) was right.
                if !matches!(t, Type::Rewritten(_) | Type::Never) {
                    t = Type::Void;
                }
            } else if match t {
                Type::Void | Type::Never => false,
                // On the first pass a call to a function declared further down is typed
                // `Unknown`: whether the statement yields a value is not known yet, and taking
                // it for one wrapped a `match` whose arms return nothing in a `Drop` and
                // demanded the `;` (F-Block) asks only of a value (loft#2312).  The second
                // pass knows the type and decides.
                Type::Unknown(_) => !self.first_pass,
                _ => true,
            } && (self.lexer.peek_token(";") || *result == Type::Void)
            {
                // `@FR-H-Drop` — a value no structure owns dies at the end of the statement
                // that discarded it (loft#2861).  Left to the scope pass it lived to the end of
                // the enclosing block (a lifted call, a literal's work ref), or nothing released
                // it at all (a `vector` a call answered, an `if` choosing between two calls), so
                // `w.pass_into(t, c);` kept its pass open for the rest of the function.  It is
                // bound to a hidden local in a block of its own — `{ _discard_N = value; }`,
                // exactly the user's `{ q = value; }` — so the bind's own release runs at the
                // statement's end on every shape.  It is marked as a name the user wrote, so it
                // is `{ _q = value; }` to the passes after this one: a compiler temp is homed at
                // the function's scope inside an `if` arm and its vector is never released
                // there.  Only a type that owns a droppable: a store's free has no observable
                // moment.  `LOFT_NO_DISCARD_SCOPE=1` keeps the `drop`.
                // `@FR-F-Unread` (@C201) — a dropped call result is warned (`dropped-result`) and counted
                // by the coding standard's census.  `_ = f()` drops one on purpose: that
                // statement is a bind, not a value statement, so it never reaches here.
                if !self.first_pass && !self.default {
                    let callee = match n.unspan() {
                        // A routine declared with no result answers nothing to read, whatever
                        // type the statement carries (a call through a nullable receiver is
                        // typed by its null branch).
                        Value::Call(c, _)
                            if matches!(self.data.def_type(*c), DefType::Function)
                                && !self.data.def(*c).name().starts_with("Op")
                                && !matches!(self.data.def(*c).returned.base(), Type::Void) =>
                        {
                            Some(self.data.def(*c).original_name().clone())
                        }
                        Value::CallRef(..) => Some("a function value".to_string()),
                        _ => None,
                    };
                    if let Some(callee) = callee {
                        if crate::cs_census::on() {
                            let detail = format!("{callee} -> {}", self.data.type_name_str(&t));
                            crate::cs_census::note(
                                &mut self.data,
                                "dropped",
                                self.context,
                                stmt_at.line,
                                detail,
                            );
                        }
                        self.warn_dropped_result(&callee, &stmt_start);
                    }
                }
                if self.data.type_owns_droppable_anywhere(&t)
                    && discards_a_fresh_value(&n, &self.data)
                    && !crate::env_once!(std::env::var_os("LOFT_NO_DISCARD_SCOPE").is_some())
                {
                    // A construction's deps name only its own work ref, which the bind takes
                    // over (`construction_work_ref`): no store the hidden local views.
                    let held_tp = if matches!(n.unspan(), Value::Block(bl) if bl.name == "Object") {
                        t.without_deps()
                    } else {
                        t.clone()
                    };
                    let held = self.create_unique("discard", &held_tp);
                    self.vars.mark_user_named(held);
                    l.push(v_block(vec![v_set(held, n)], Type::Void, "discard"));
                } else {
                    l.push(Value::Drop(Box::new(n)));
                }
                // A DROPPED value is not the block's value.  Every statement but the LAST
                // reaches the `t = Type::Void` at the foot of this loop, so only a tail
                // could keep a type here — and a tail is dropped exactly when the enclosing
                // definition returns nothing, which is the one case where the block's type
                // and the signature must agree and did not.  `--interpret` ignored the
                // mismatch and ran; `--native` takes the signature from the DECLARED return
                // (void, right) and the body's trailing value from the block's INFERRED type,
                // so it emitted `0 as u8` inside a `()` function and rustc refused the
                // generated file with a bare `E0308` (loft#1075).  On the interpreter the
                // same block type kept a dropped struct-literal tail alive to program exit
                // ("1 stores not freed").  `fn main() { f(); }` — the same IR down to the
                // `drop` — always worked on both, because the `;` sent the statement round
                // the loop to that reset.
                //
                // Narrow, because `result == Void` reaches here meaning two different
                // things and only one of them is a decision:
                //
                //   * a FUNCTION BODY (`context == "return from block"`) of a definition
                //     declared with no return type — the decision, and the case above;
                //   * a placeholder that something else will fill in.  A LAMBDA declares no
                //     return type either, so its body carries the same Void while its
                //     return type is INFERRED from this very `t`; and a `{ … }` in
                //     statement position is parsed against Void even when it is the TAIL of
                //     an enclosing block, which is the value that block yields.
                //
                // Both placeholders were measured, not reasoned about: zeroing `t` for a
                // lambda gave every stored short `|x| { … }` a void return (`parse_map`
                // then refuses it with D-clo-2's "cannot infer the type of the function
                // passed to `map`"), and zeroing it for a nested block made
                // `x = {{ …; count }}` infer void.
                if context == "return from block" && !self.def_infers_its_return() {
                    t = Type::Void;
                }
            } else {
                l.push(n);
            }
            if bracket_walk_write {
                l.push(v_block(Vec::new(), Type::Void, "walk replace end"));
            }
            // @PLN152 step 5 — offer this statement's narrow store to the next one, but only
            // once the pushed node really carries the `OpRangeDefault` guard the fused form
            // rewrites.  Asked of the node rather than assumed from the seam, so a shape this
            // cannot split can never reach the point where a `!` has already been redirected
            // to a temp nothing binds.  A candidate raised inside a nested block fails the
            // same test, because the node pushed here is the enclosing construct.
            // C127 — death three: the pushed node carries no `OpRangeDefault` slot to
            // rewrite, so the pair could never have fused whatever the next statement says.
            let raised = self.fit_candidate.take();
            let has_slot = l
                .last()
                .is_some_and(|last| crate::parser::fit::has_guard_slot(&self.data, last));
            if !has_slot {
                self.retire_fit_candidate(raised.clone());
            }
            pending_fit = raised.filter(|_| has_slot);
            fit_store_at = l.len().saturating_sub(1);
            if self.lexer.peek_token("}") {
                break;
            }
            // loft#1496 — past that `break`, the statement just pushed is NOT this block's
            // value: another statement follows it.  So a BRANCH here is a statement, nothing
            // reads what its arms yield, and an arm that dropped its tail must stop claiming
            // the dropped value's type.  Left claiming it, the interpreter's eval stack was
            // one short of what the arm promised and every read after the branch was
            // misaligned: `t = 0; if n > 0 { t += 1; } else { 5 }; return t` answered null
            // for `n == 0`, and with two locals live across the branch, both of them.
            //
            // Decided HERE and not inside the arm, because the arm cannot tell.  Measured: the
            // same `result == Void` and the same `Drop` reach the else arm of
            // `if n > 0 { …; return b.items; } else { head(n) }`, whose value IS the
            // function's, so voiding on either of those facts made that function return
            // nothing at all.  What separates the two cases is only whether anything follows
            // the branch, which is what this point in the loop knows and the arm does not.
            if let Some(last) = l.last_mut() {
                Self::void_dropped_statement_arms(last);
            }
            // Preserve Never for blocks that end with return/break/continue.
            if !matches!(t, Type::Never) {
                t = Type::Void;
            }
            last_fact = crate::data::AliasFact::Plain;
            match l.last() {
                Some(
                    Value::If(_, _, _) | Value::Loop(_) | Value::Block(_) | Value::Parallel(_),
                ) => (),
                _ => {
                    if !self.lexer.token(";") {
                        // L1: recover to the next statement boundary or the
                        // block end so a missing `;` doesn't cascade into
                        // "Expect token }", "Expect constants to be in upper
                        // case style", etc. on the following lines.
                        if self.lexer.recover_to(&[";", "}"]) {
                            self.lexer.has_token(";");
                            continue;
                        }
                        break;
                    }
                }
            }
            if !guard_capture_binds.is_empty() {
                l.extend(guard_capture_binds);
            }
        }
        self.lexer.token("}");
        if matches!(l.last(), Some(Value::Line(_))) {
            l.pop();
        }
        if unreachable_rest {
            t = Type::Never;
        }
        // A function body that RETURNED before its last statement cannot fall off its end:
        // the statements after the `return` are the `unreachable-code` warning's, and the
        // body's value is the returned one.  Typed by its last statement instead, `fn f() ->
        // integer { return 3; println("after"); }` drew a second, false error — *"expected
        // integer, got void on return from block"* — about a fall-off no path reaches.  The
        // unreachable statements are dropped with it, so the body is exactly the one that
        // ends at its `return`: kept, `--native` emitted the last of them as the function's
        // `return` value and rustc refused the file.  Only the function body: a loop body or
        // a branch arm is typed for its enclosing construct, and `Never` there changes which
        // arm decides a join.
        if diverged
            && context == "return from block"
            && matches!(t.base(), Type::Void)
            && let Some(at) = l
                .iter()
                .position(|s| matches!(s, Value::Return(_) | Value::Break(_) | Value::Continue(_)))
        {
            l.truncate(at + 1);
            t = Type::Never;
        }
        // A block that YIELDS a value must not have dropped its own tail.
        //
        // Every `{ … }` reaching `expression` is parsed against `Type::Void` — it is a
        // STATEMENT block as far as that site can tell — so its tail is wrapped in a `Drop`.
        // That is right for a statement, and wrong for a block whose value someone reads:
        // `fn f() -> integer { { 5 } }` answered `null` on `--interpret` and `0` on
        // `--native`, silently, and `fn g() -> integer { n = 5; { n } }` answered `5` on one
        // backend and `0` on the other. The TYPE flowed out correctly the whole time — `t`
        // is the tail's type, which is how the function type-checked — and only the value
        // was thrown away.
        //
        // Undone here rather than prevented at the parse, because this is the first point
        // that knows which statement turned out to be the LAST one, and because the expected
        // type the parse site would need is not threaded for a plain scalar (the wider
        // question of loft#942/#943). The rule is local and total: a block typed as a value
        // ends in that value; whether anyone WANTS it is the enclosing level's question, and
        // the enclosing level wraps this whole block in a `Drop` of its own when the answer
        // is no.
        //
        // `t` is `Void` for a tail that was legitimately dropped — the `;` form, whose reset
        // runs at the foot of the loop, and the body of a function declared with no return
        // type (`formal/calls.md` `(F-Drop)`) — so both are untouched.
        //
        // Restricted to a bare `{ … }`, which is the only context that reaches here with a
        // `Void` it did not mean.  A `for` / `while` / `parallel for` / `fields` body is
        // handed `Void` because it IS a statement — its tail cannot be anyone's value — and
        // undoing the drop there leaks whatever the tail returned: measured, `for i in 0..8
        // { dcr_make(i) }` leaked one store per round, which is loft#725 reopened.
        if context == "block"
            && !matches!(t, Type::Void | Type::Never)
            && let Some(tail @ Value::Drop(_)) = l.last_mut()
            && let Value::Drop(inner) = std::mem::replace(tail, Value::Null)
        {
            *tail = *inner;
        }
        if matches!(t, Type::RefVar(_))
            && !(context == "return from block"
                && self.context != u32::MAX
                && self.data.def(self.context).returned_ref
                && matches!(
                    self.data.def(self.context).returned().base(),
                    Type::RefVar(_)
                ))
        {
            let mut code = l.pop().unwrap().clone();
            self.un_ref(&mut t, &mut code);
            l.push(code);
        }
        // T1.7: check for null assigned to `integer not null` tuple elements in the
        // last expression of the block (the implicit return value).
        // After emitting the error, update the type to remove Null elements so that
        // type-conversion validation does not produce a redundant type-mismatch error.
        if !self.first_pass
            && !l.is_empty()
            && let Type::Tuple(expected) = result
            && let Type::Tuple(t_elems) = &t
        {
            let expected = expected.clone();
            let t_elems = t_elems.clone();
            let mut fixed = false;
            let new_elems: Vec<Type> = t_elems
                .iter()
                .zip(expected.iter())
                .map(|(te, ex)| {
                    if matches!(te, Type::Null)
                        && matches!(ex, Type::Integer(IntegerSpec { not_null: true, .. }))
                    {
                        fixed = true;
                        ex.clone()
                    } else {
                        te.clone()
                    }
                })
                .collect();
            if fixed && let Some(Value::Tuple(elems)) = l.last_mut() {
                let expected = expected.clone();
                for (elem_val, elem_tp) in elems.iter_mut().zip(expected.iter()) {
                    if matches!(elem_val, Value::Null)
                        && matches!(elem_tp, Type::Integer(IntegerSpec { not_null: true, .. }))
                    {
                        specific!(
                            &mut self.lexer,
                            &last_expr_peek,
                            Level::Error,
                            "cannot assign null to 'integer not null' element"
                        );
                        *elem_val = Value::Call(self.data.def_nr("OpConvIntFromNull"), vec![]);
                    }
                }
                t = Type::Tuple(new_elems);
            }
        }
        // Plan-07 phase 4d.2 — defensive-check flow-analysis.  When
        // a fault-prone op's result is assigned to a variable AND
        // the immediately-following sibling is an `if` whose
        // condition mentions that variable, the user has written
        // defensive code (`if x != null { … }`, `if x { … }`,
        // `if x > 10 { … }`, etc.) — swap the source op to its
        // Nullable peer at COMPILE TIME so neither runtime path
        // (production log + continue, OR development halt + render)
        // fires.  Both modes get the same silent-sentinel behaviour
        // because the Nullable peer never calls `s.raise`.
        //
        // Both `if x != null` and bare `if x` (truthy check) are
        // accepted; loft's `if x` lowers to a Reference→Boolean
        // conversion that's `false` for null DbRef / 0 / null int —
        // exactly the defensive shape we want to honor.  An over-
        // broad test like `if x > 10` also counts: any mention of
        // `Var(x)` in the if condition signals defensive intent.
        //
        // Single-block, single-step lookahead: covers the canonical
        // pattern.  Cross-function defenses or many-statement gaps
        // fall through to the raising peer + log path; phase 4e's
        // compile-time warning will nudge those toward the
        // recognised defenses.
        if !self.first_pass {
            self.rewrite_defended_fault_sites(&mut l);
        }
        // @PLN85 text-return analysis framework (SHADOW) — classify the raw tail
        // and print the verdict, WITHOUT changing codegen.  Verified beside the
        // tests via the corpus (framework/corpus.loft).  Fires on the codegen
        // pass for a text/`text?` return tail.
        if !self.first_pass
            && context == "return from block"
            && matches!(result.base(), Type::Text(_) | Type::Tuple(_))
            && let Some(path) =
                crate::env_once!(@value Option<String>, std::env::var("LOFT_TRA_DUMP").ok())
            && let Some(tail) = l.last()
        {
            let verdict = self.classify_text_return(tail, &l);
            let fname = self.data.def(self.context).original_name();
            // Append to the dump FILE (open+write+close per line, flushed on
            // drop) — a deterministic channel: loft's `eprintln!` stderr races
            // with `process::exit` and truncates unreliably.
            use std::io::Write;
            if let Ok(mut f) = crate::file_access::open_with(
                path,
                std::fs::OpenOptions::new().create(true).append(true),
            ) {
                let _ = writeln!(f, "TRA {fname} => {}", verdict.label());
            }
        }
        // @PLN85 attempt 2d (text-tail-return-leak.md) — a text-returning fn whose
        // TAIL is a bare NATIVE text-dest CALL delivers a fresh owned text with no
        // promotable var, so it falls to the leaking owned-text `__ret_N` copy (and
        // the `-> text?` UAF).  Bind it to a synthetic local FLAT — two SIBLING ops
        // `Set(__tret, call); Var(__tret)` — so `block_result`'s existing var-tail
        // `text_return` promotes `__tret` to a hidden `&text` caller buffer and the
        // call dest-passes into it (no owned-text copy), matching the proven-clean
        // `t = call(); t` rebind (every native text-dest fn 0-leak).
        //
        // Driven by the analysis framework's verdict (`classify_text_return`):
        // one selector replaces the stacked per-shape predicates (native / view
        // of a local composite / user call / if-match owned arm).
        //
        // Fires in BOTH passes so the hidden `&text` buffer lands in the fn
        // SIGNATURE on pass 1 — every call site, INCLUDING a forward reference
        // compiled earlier in pass 2, then sees the promoted ABI.  (Pass-2-only
        // promotion was the "Too few parameters on n_<fn>" regression class: the
        // buffer was added after a forward-ref caller had already emitted its
        // call.)  On pass 2 the `__tret` name is already an attribute, so
        // `text_return`'s `Attr` arm re-applies `RefVar` to the var — the
        // double-classify 2d avoided by staying pass-2-only.
        // Exclude the debugger/REPL's throwaway `replmain_*` eval fns: the
        // frame-reenter eval path (`eval_frame_reenter`) expects an OWNED-text
        // return (it reads the value straight back / serialises with `.to_json()`
        // that survives frame teardown, @P293), NOT a hidden `&text` buffer — so
        // promoting one leaves the eval caller passing no buffer and the callee
        // reading an undefined arg slot (SIGSEGV in `rpc_eval_*`).  A run-once
        // eval fn gains nothing from the leak-opt anyway.
        let do_tret_bind = context == "return from block"
            && !self.data.def(self.context).returned_ref
            && matches!(result.base(), Type::Text(_))
            && !self.data.def(self.context).is_reentered_eval()
            && l.last().is_some_and(|tail| self.tret_bind_ok(tail, &l))
            // Pass-stability gate.  `do_tret_bind` promotes `__tret` to a hidden
            // `&text` SIGNATURE buffer, so it MUST fire IDENTICALLY on both passes
            // — a pass-2-only promotion grows the ABI after a forward-ref caller
            // already emitted its call, crashing it ("Too few parameters",
            // codegen.rs:272 / the H5 two-pass-contract assert).  `classify_text_
            // return` is not pass-stable for every tail: a fn-ref call (`f(x)` →
            // `CallRef` only after pass-2 lowering) and a local vector INDEX
            // (`tv[0]` → `OpGetText`-of-local only after pass-2 lowering) read as
            // `Plain`/`Borrow` on pass 1 but `Owned(FnRefCall)`/`Owned(ViewOfLocal)`
            // on pass 2 — whereas a field view (`res.name`) is `OpGetText`-of-local
            // on BOTH passes and stays stable.  Rather than enumerate which tail
            // shapes lower stably, make pass 2 FOLLOW pass 1: promote on pass 2
            // only if pass 1 already minted the `__tret` attribute.  (Pass 1 always
            // evaluates the verdict directly; the attr it mints persists into pass
            // 2, so a genuinely pass-stable tail like `res.name` still promotes on
            // both passes.)
            && (self.first_pass
                || self.def_has_tret_attr()
                || self.force_tret.contains(&self.context)
                || self.lambda_text_buffer_var().is_some());
        if do_tret_bind {
            let tv = self.create_unique("__tret", &Type::Text(Deps::none()));
            if tv != u16::MAX {
                let last = l.len() - 1;
                // The same move as the accumulator below: a lambda that already holds its
                // buffer keeps `__tret` a local and delivers through the buffer.
                let ret = match self.lambda_text_buffer_var() {
                    Some(buf) if buf != tv => buf,
                    _ => tv,
                };
                if matches!(l[last].unspan(), Value::Return(_)) {
                    // explicit `return <call>` → `Set(__tret, call); return __tret`
                    let call =
                        std::mem::replace(&mut l[last], Value::Return(Box::new(Value::Var(ret))));
                    l.insert(last, crate::data::v_set(tv, Self::peel_to_inner_call(call)));
                } else {
                    // bare `<call>` tail → `Set(__tret, call); __tret`
                    let call = std::mem::replace(&mut l[last], Value::Var(ret));
                    l.insert(last, crate::data::v_set(tv, call));
                }
                if ret != tv {
                    let last = l.len() - 1;
                    l.insert(last, crate::data::v_set(ret, Value::Var(tv)));
                }
                t = Type::Text(Deps::frame1(ret));
            }
        }
        // @PLN85 unified fix — a value-yielding `if`/`match` text tail (match
        // lowers to nested `If`).  Do NOT bind the whole `if` as one value
        // (`__tret = (if{a}else{b})`) — native rejects mixed arm Rust types
        // (E0308, 533/534).  Instead materialise PER-ARM into a text
        // accumulator: push `Set(__acc, <arm tail>)` into each arm and return
        // `__acc`.  Each arm becomes an independent buffer-write of uniform type
        // (native-safe) and `text_return` promotes `__acc` (BuiltLocal) to the
        // caller `&text` buffer (leak-free) — the proven `acc = ""; if c { acc =
        // … } else { acc = … }; acc` shape.  This is the text analogue of the
        // vector `materialize_vector_arms_into` per-arm delivery.
        //
        // Forward-ref-SAFE: an `if` is structurally an `If` on both passes.
        // Gated on BOTH arms YIELDING a text value (not a guard `if c { return
        // … }` — that would suppress the missing-return diagnostic).
        //
        // NULLABILITY DOES NOT GATE THIS PROMOTION — it is reported instead.
        //
        // The accumulator writes each arm into the caller's text buffer, and it retypes the
        // tail as the accumulator, so a `(N-Store)` check downstream then compares two
        // non-null types and stays silent.  Declining to promote is what used to keep that
        // diagnostic for a nullable tail in a `-> text` function, and it cost the program its
        // `--native` build: with no accumulator each arm stays `&*(callee(…))`, a borrow of
        // the `Str` temporary its callee returned and dead at the arm's `}` (E0716 — E0308
        // once the arms' Rust representations also disagree), while the interpreter ran it.
        //
        // `@FR-N-Store` does not leave that open: storing `e:τ?` into a non-null `τ` slot is a
        // WARNING that "compiles + runs, the slot holds null" wherever the null is
        // representable-and-distinct, which `text` is (types.md's per-type table); only the
        // narrow integer widths error, where the sentinel collides with a real value.  So the
        // store is reported below from the tail's OWN type, BEFORE the rewrite erases it, and
        // the promotion proceeds — a diagnostic describes the SOURCE program, and which
        // lowering the compiler picks for it cannot decide whether the program is diagnosed
        // (loft#1100, `calls.md` D-call-5).
        //
        // Both earlier keyings failed for the same reason: one tail type was answering two
        // questions.  Keying on the TAIL excluded a `-> text?` tail from per-arm delivery too,
        // so the whole `match` compiled as ONE Rust expression whose arms must unify — a
        // buffered call yields `Str` where a formatted string yields `&String` (loft#741,
        // E0308).  Keying on the DECLARED RETURN restored that and left this case refused.
        // Neither is needed once the report no longer rides on the gate.
        let nullable_into_nonnull =
            !matches!(result, Type::Optional(_)) && matches!(t, Type::Optional(_));
        let do_if_acc = !do_tret_bind
            && context == "return from block"
            && !self.data.def(self.context).returned_ref
            && matches!(result.base(), Type::Text(_))
            && !self.data.def(self.context).is_reentered_eval()
            && l.last().is_some_and(Self::if_tail_yields_text)
            // Pass-stability gate — the same one `do_tret_bind` carries above, for the same
            // reason and by the same means.  This promotion grows a hidden `&text`
            // SIGNATURE parameter (`text_return` promotes `__acc`), so a pass-2-only
            // verdict moves the ABI after pass 1 fixed it: `ownership.md`'s *"a verdict
            // that differed across passes would move the hidden buffer argument between
            // them"*, which the H5 two-pass contract turns into a fatal abort.
            //
            // The unstable term is the tail's INFERRED type just above.  Measured
            // (loft#1099): `fn f(k) -> text { a = "ab"; match k { -1 => null, _ => a } }`
            // reads `t = Optional(Text)` on pass 1 and `Text` on pass 2 from IR that is
            // byte-identical on both, so the accumulator was minted on pass 2 alone and
            // every such program aborted the compiler.  Rather than enumerate which tails
            // infer stably, make pass 2 FOLLOW pass 1: promote on pass 2 only where pass 1
            // already minted the `__acc` attribute.  Pass 1 evaluates the verdict directly
            // and the attribute it mints persists, so a stable tail still promotes twice.
            && (self.first_pass
                || self.def_has_acc_attr()
                || self.lambda_text_buffer_var().is_some());
        // `LOFT_DBG_ACC=1` — one line per pass per text-returning function, printing every
        // term of the gate above.  It is what located loft#1099: the two lines for one
        // function differ in `optOk` alone, which is how a non-pass-stable term shows
        // itself.  Read them in PAIRS; a single line says nothing about stability.
        if crate::env_once!(std::env::var_os("LOFT_DBG_ACC").is_some())
            && matches!(result.base(), Type::Text(_))
            && context == "return from block"
        {
            eprintln!(
                "[acc] fn={} pass1={} tret={} nstore={} yields={} acc_attr={} t={t:?} \
                 => {do_if_acc}",
                self.data.def(self.context).name(),
                self.first_pass,
                do_tret_bind,
                nullable_into_nonnull,
                l.last().is_some_and(Self::if_tail_yields_text),
                self.def_has_acc_attr(),
            );
        }
        if do_if_acc {
            // loft#1100 — report the nullable-into-non-null store from the tail's OWN type,
            // here, because the rewrite below retypes the tail as the accumulator (non-null
            // `Text`) and `block_result`'s `(N-Store)` check would then see two non-null
            // types and stay silent.
            //
            // Refusing the promotion is what USED to keep this diagnostic, and it cost the
            // program its `--native` build: each arm stayed a borrow of the `Str` temporary
            // its callee returned, which dies at the arm's `}` (E0716 — E0308 once the arms'
            // Rust types also disagree), while the interpreter ran it.  @FR-N-Store does not
            // leave that open: for a type whose null is representable-and-distinct it is a
            // WARNING that compiles and runs, so a backend REFUSING it is a deviation and
            // not the other half of a design choice.  A diagnostic describes the SOURCE
            // program; which lowering the compiler picks for it cannot decide whether the
            // program is diagnosed.
            if nullable_into_nonnull
                && !l
                    .last()
                    .is_some_and(|tail| self.returns_a_place_that_may_be_missing(tail))
            {
                // The tail's own span, else its first token: a tail with no span (a local
                // read, an `if` the parser built) is the value, where the slot is the signature.
                let at = l
                    .last()
                    .and_then(Value::span_pos)
                    .copied()
                    .or(Some(last_expr_peek.position));
                self.n_store_violation(&t, result, "the return value", at.as_ref());
            }
            // The accumulator IS the return value, so it carries the declared
            // return's nullability. Typing it non-null while a `-> text?` tail
            // writes nullable arms through it would leave the destination
            // lying about what it holds — and a nullable-into-non-null store
            // that no diagnostic fires on is exactly the hole this rewrite
            // must not open (loft#741).
            let acc_type = if matches!(result, Type::Optional(_)) {
                Type::Optional(Box::new(Type::Text(Deps::none())))
            } else {
                Type::Text(Deps::none())
            };
            // A lambda carries at most ONE hidden text buffer (`holds_text_work_buf`), and
            // `parse_return` may already have taken it before this tail asks, so `text_return`
            // declines to promote this accumulator (`SkipSecondTextBuf`) and it stays a
            // local.  That is the right outcome: the scope pass delivers a returned text
            // local through the buffer the lambda holds (`free_vars`, @FR-F-Ret), staged
            // where the value reads that buffer.  What must not happen is the gate above
            // declining to accumulate at all on pass 2 — that left `return cap ?? "x"` as a
            // view of its `??` temp, one orphaned `String` per call (loft#1357).  Writing
            // the arms straight into the buffer is not an option either: `return lloc ??
            // "x"` reads the very buffer `lloc` was promoted to.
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
                // loft#733 — introduce `av` at THIS scope, BEFORE the branch that
                // writes it. The per-arm `Set`s live INSIDE the branch, so without
                // this statement nothing introduces `av` here: codegen declares it
                // where it is first assigned — inside the `ncc` block — and the read
                // that follows the block is out of scope.
                //
                // Non-generic code hid this: `text_return` promotes `av` to the
                // hidden `&text` PARAMETER, so there is no local to misplace. A
                // generic MONOMORPH re-runs promotion in
                // `promote_monomorph_text_return`, which binds its own `__tret` and
                // promotes THAT — leaving `av` a block-local read from outside. The
                // interpreter then read an empty text (a wrong ANSWER, exit 0) and
                // native failed to compile: the accept/reject divergence in #733.
                //
                // The bind-site analogue (`push_text_arms_into`'s caller) already
                // documents this leading `Set` as load-bearing for exactly the same
                // reason; the tail promotion was missing it.
                l.insert(last, crate::data::v_set(av, Value::Text(String::new())));
                // A lambda already holding its one buffer cannot promote `av` to a second
                // (`SkipSecondTextBuf`), so `av` stays a local: move its bytes into that
                // buffer and return the buffer.  The local then takes its ordinary
                // scope-exit free.  Returning `av` itself handed up a view of a local the
                // frame never freed — one orphaned `String` per call (loft#1357).
                let ret = match self.lambda_text_buffer_var() {
                    Some(buf) if buf != av => {
                        l.push(crate::data::v_set(buf, Value::Var(av)));
                        buf
                    }
                    _ => av,
                };
                l.push(if is_ret {
                    Value::Return(Box::new(Value::Var(ret)))
                } else {
                    Value::Var(ret)
                });
                t = Type::Text(Deps::frame1(ret));
            }
        }
        // loft#1368 / `@FR-F-Ret` — a returned whole heap value is FRESH, never a view of a
        // parameter.  A function tail that is a value BRANCH hands back each arm's own borrow
        // (`fn pick(p, q, …) -> Node["p", "q"]?`), and a caller can witness only ONE of them,
        // so the arm that borrowed the OTHER source was adopted and a write through the result
        // reached the caller's argument — on both backends, silently.
        //
        // Bind the branch to a local FIRST, which is exactly the workaround the issue
        // documents (`r: Node = if first { p } else { q }; r`) and which works because a bind
        // COPIES each arm through its own temp (`@FR-B-Copy`, the join-arm lift of loft#1321).
        // Writing it here means every `-> S` / `-> S?` return gets it, not only the ones whose
        // author knew to.  The scope pass then sees an ordinary local return, which is the
        // shape its machinery is already correct for.
        // Not in a generic TEMPLATE: its body is cloned into each monomorph, and a local
        // minted here reaches codegen in the clone with no slot (`__ret_join[65535]`).  The
        // monomorph is parsed as an ordinary function and takes the rewrite there, which is
        // where the concrete return type is known anyway.
        let in_generic_template = self.context != u32::MAX
            && matches!(self.data.def(self.context).def_type(), DefType::Generic);
        // @PLN239 P2 S5, `@FR-F-Ret` — a `??` tail whose subject is the return buffer itself
        // (`palt(p) ?? p`: pass 1 renamed the `??` temp onto it) answers the buffer on its present
        // arm, and only its default arm can hand up something else.  That arm is copied into the
        // buffer where it stands — the buffer has just tested absent there, so the copy needs no
        // store test — and the tail then answers the buffer on both arms.  Bound whole instead
        // (below), the join was copied into the buffer under `OpDistinctStore(join, buffer)`,
        // a test of which arm ran.  `LOFT_NO_NCC_ARM_COPY=1` binds it whole.
        if !self.first_pass
            && !in_generic_template
            && context == "return from block"
            && !self.data.def(self.context).returned_ref
            && !crate::env_once!(std::env::var_os("LOFT_NO_NCC_ARM_COPY").is_some())
            && let Type::Reference(td, _) | Type::Enum(td, true, _) = result.base()
        {
            let td = *td;
            let tests = PresenceTests {
                conv: self.data.def_nr("OpConvBoolFromRef"),
                not: self.data.def_nr("OpNot"),
                is_null: self.data.def_nr("OpRefIsNull"),
            };
            if let Some(last) = l.last_mut()
                && let Some(x) = ncc_present_subject(last, &tests)
                && self.is_promoted_buffer(x)
                && let Some(f) = ncc_default_arm_of_buffer(last, x, &tests)
            {
                self.state_route("block_result=ncc-arm-copy");
                let outer = std::mem::replace(&mut self.ret_buffer_tested_absent, true);
                self.materialize_return_into(td, f, x);
                self.ret_buffer_tested_absent = outer;
            }
        }
        if !self.first_pass
            && !in_generic_template
            && context == "return from block"
            && !self.data.def(self.context).returned_ref
            && matches!(
                result.base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
            && self.tail_is_borrowing_branch(&l)
        {
            let last = l.len() - 1;
            let tmp = self.create_unique("__ret_join", result);
            self.vars.defined(tmp);
            let branch = std::mem::replace(&mut l[last], Value::Null);
            l[last] = crate::data::v_set(tmp, branch);
            l.push(Value::Var(tmp));
            t = result.clone();
        }
        // Only a body's own tail is a return site; a loop body's or an arm's last statement
        // is not, and is read as part of the statement that holds it.
        if context == "return from block" {
            self.ret_site_reads(tail_at, tail_mark);
        }
        t = self.block_result(context, result, &t, &mut l, &last_expr_peek.position);
        self.ret_site_unsettled = false;
        // @PLN25/#585: drop any guard-clause fall-through narrowing this block introduced — the
        // proof does not escape the block (see `nn_base` above).
        self.narrowed_non_null.truncate(nn_base);
        self.index_bounded.truncate(ib_base);
        self.divisor_nonzero.truncate(dz_base);
        self.math_sign_proven.truncate(ms_base);
        self.variant_proven.truncate(vp_base);
        for (name, old) in block_capture_aliases.into_iter().rev() {
            if let Some(old_nr) = old {
                self.vars.set_name(VarName::written(&name), old_nr);
            } else {
                self.vars.remove_name(VarName::written(&name));
            }
        }
        // @PLN187 — a block's value carries its last expression's fact.
        if self.abstract_on() {
            self.operand_fact = last_fact.clone();
            self.produced = Some(last_fact);
        }
        *val = v_block(l, t.clone(), "block");
        t
    }

    /// Find `Set(x, fault_op)` statements whose null a FOLLOWING null-check owns, and swap
    /// the fault op to its silent `*Nullable` peer.
    ///
    /// This is `(E-Report)`'s guarded half: *"a GUARDED site (the operand of `??` / a
    /// following null-check) emits the silent `*Nullable` op and reports NOTHING (the guard
    /// owns the null)"*.  The swap suppresses both the log entry and the development-mode
    /// halt, because the Nullable peers never call `s.raise`.
    ///
    /// The check need not be the very next statement — it needs only to come before anything
    /// else touches the variable.  That is the soundness condition, and it is what the scan
    /// below encodes: skip siblings that neither read nor write `x`, then require the first
    /// one that DOES mention it to be an `if` testing it.  A statement that reads `x` first
    /// has already consumed the null, so a check after it does not own it; a statement that
    /// REASSIGNS `x` means the check tests a different value, and `reads_var` counts a write
    /// target too, so both stop the scan at the same place.
    ///
    /// ⚠ Deliberately an UNDER-approximation.  Widening the notion of "guarded" SUPPRESSES a
    /// diagnostic, so a wrong answer here goes silent, while a missed one is merely noisy —
    /// the two failure directions are not equally bad and the predicate leans to the loud one.
    /// Known shapes it still reports on, both recorded as deviations in
    /// [`formal/operational.md`](../../doc/claude/formal/operational.md): a check with no
    /// intermediate binding (`if v[i] == null`), where the fault site is inside the test
    /// rather than before it; and a `match`, which lowers to a subject temp so the guard
    /// reaches the value through a COPY rather than by naming it.
    pub(crate) fn rewrite_defended_fault_sites(&self, ops: &mut [Value]) {
        // Two-pass to avoid borrow conflicts.  First pass: collect
        // the indices of statements that need rewriting.  Second
        // pass: apply rewrites.
        let mut to_rewrite: Vec<usize> = Vec::new();
        for i in 0..ops.len() {
            let Value::Set(var, _) = ops[i].unspan() else {
                continue;
            };
            let var = *var;
            // Skip siblings that do not mention the variable at all.
            let mut j = i + 1;
            while j < ops.len()
                && (matches!(ops[j].unspan(), Value::Line(_)) || !ops[j].reads_var(var))
            {
                j += 1;
            }
            if j >= ops.len() {
                continue;
            }
            // The first sibling that mentions it must be an `if` TESTING it — or a `match`,
            // which reaches the value through ONE copy and so needs following.
            match ops[j].unspan() {
                Value::If(test, _, _) if test.reads_var(var) => to_rewrite.push(i),
                Value::Block(bl) if Self::block_null_tests_a_copy(&bl.operators, var) => {
                    to_rewrite.push(i);
                }
                _ => {}
            }
        }
        for i in to_rewrite {
            if let Value::Set(_, source) = ops[i].unspan_mut() {
                Self::rewrite_outer_arith_to_nullable(source, &self.data);
            }
        }
        // The spelling with no binding at all — `if v[i] == null { … }`.  The loop above
        // keys on a `Set`, and here the fault site sits INSIDE the test rather than before
        // it, so there is nothing for it to hook and the site kept reporting a fault the
        // program had already defended (`D-op-5`).
        //
        // This needs no adjacency window and no dataflow: the guard is the SAME expression.
        for op in ops.iter_mut() {
            if let Value::If(test, _, _) = op.unspan_mut() {
                Self::rewrite_direct_null_test(test, &self.data);
            }
        }
    }

    /// Does this block copy `var` into a temp and then NULL-TEST that temp?
    ///
    /// `match x { null => … }` has no `Value::Match` in the IR: it lowers to a nested block
    /// whose first act is `_match_subj_N = x`, after which the arms test the TEMP. So the
    /// guard names a copy and the adjacency scan above, which looks for an `if` testing the
    /// variable itself, saw a `Block` and gave up — leaving a defended site reporting
    /// (`D-op-5`, the half the no-binding fix did not reach).
    ///
    /// Exactly ONE copy is followed, and only from the block's own first statement, so this
    /// stays adjacency rather than becoming dataflow.
    ///
    /// ⚠ The arm has to be a NULL test, not merely a test. `match x { 5 => … }` lowers to
    /// the same copy followed by `OpEqInt(subj, 5)` — the null flows into that comparison as
    /// an ordinary operand and on into the program, so that site still owes its report.
    fn block_null_tests_a_copy(ops: &[Value], var: u16) -> bool {
        let Some(Value::Set(tmp, source)) = ops.first().map(Value::unspan) else {
            return false;
        };
        if !matches!(source.unspan(), Value::Var(v) if *v == var) {
            return false;
        }
        let tmp = *tmp;
        ops.iter().skip(1).any(
            |op| matches!(op.unspan(), Value::If(test, _, _) if Self::is_null_test_of(test, tmp)),
        )
    }

    /// Is `test` a null check on `var` — in either spelling the IR uses?
    ///
    /// `x == null` reaches the IR as an equality against the null literal, and a `match`'s
    /// `null` arm as `OpNot(OpConvBoolFrom*(x))`. The second reads like a truthiness test and
    /// is not one: `op_conv_bool_from_long` is `val != i64::MIN`, so it asks precisely
    /// "is this not the null sentinel" and its negation is precisely "is this null".
    fn is_null_test_of(test: &Value, var: u16) -> bool {
        let Value::Call(_, args) = test.unspan() else {
            return false;
        };
        // `OpNot(OpConvBoolFrom*(var))`
        if args.len() == 1
            && let Value::Call(_, inner) = args[0].unspan()
            && inner.len() == 1
            && matches!(inner[0].unspan(), Value::Var(v) if *v == var)
        {
            return true;
        }
        // `var == null` / `null == var`, in either order.
        args.len() == 2
            && args
                .iter()
                .any(|a| matches!(a.unspan(), Value::Var(v) if *v == var))
            && args
                .iter()
                .any(|a| matches!(a.unspan(), Value::Call(_, inner) if inner.is_empty()))
    }

    /// Swap a fault-prone expression compared DIRECTLY against `null` to its silent
    /// Nullable peer, and answer whether one was found.
    ///
    /// `(E-Report)` gives the null to whatever guards it, and a test of the form
    /// `<expr> == null` guards `<expr>` completely: the null it produces is consumed by
    /// this comparison and nothing else can observe it. So the site owes no report.
    ///
    /// ⚠ Narrow deliberately, because widening "guarded" SUPPRESSES a diagnostic — an
    /// over-approximation goes quiet on real faults, while an under-approximation is only
    /// noisy. The test must be an equality against the null LITERAL (`OpConv*FromNull`,
    /// which is how a written `null` reaches the IR), so `if v[i] > 3` — which lowers to
    /// `OpLtInt(3, …)` with no such operand — cannot match it and still reports, as does a
    /// null that escapes to any other reader before its check.
    fn rewrite_direct_null_test(test: &mut Value, data: &crate::data::Data) -> bool {
        // `a || b` and `a && b` SHORT-CIRCUIT, so they reach the IR as a nested `if`
        // (`if a true else b`) rather than as a call — descend all three limbs, or a null
        // test in the second operand of an `||` is never seen.
        if let Value::If(cond, then, els) = test.unspan_mut() {
            let mut found = Self::rewrite_direct_null_test(cond, data);
            found |= Self::rewrite_direct_null_test(then, data);
            found |= Self::rewrite_direct_null_test(els, data);
            return found;
        }
        let Value::Call(def_nr, args) = test.unspan_mut() else {
            return false;
        };
        let name = data.def(*def_nr).original_name();
        // A condition is a tree, and the null test can sit anywhere in it —
        // `if v[i] == null || …` puts an `OpOr` on top.  Descend to FIND the comparison,
        // but rewrite only its DIRECT operand below, so a site whose null is consumed by
        // something else on the way (`f(v[i]) == null`, where `f` sees it) is not touched.
        if !(name.starts_with("Eq") || name.starts_with("Ne")) || args.len() != 2 {
            let mut found = false;
            for arg in args.iter_mut() {
                found |= Self::rewrite_direct_null_test(arg, data);
            }
            return found;
        }
        // A written `null` reaches the IR as a nullary `OpConv<Type>FromNull`, one per
        // scalar type — matched as the family so a new type joins without a list to update.
        let is_null_literal = |v: &Value| {
            matches!(v.unspan(), Value::Call(d, a) if a.is_empty() && {
                let n = data.def(*d).original_name();
                n.starts_with("Conv") && n.ends_with("FromNull")
            })
        };
        let guarded = if is_null_literal(&args[1]) {
            0
        } else if is_null_literal(&args[0]) {
            1
        } else {
            // An equality that is not against `null` guards nothing, but a null test may
            // still sit deeper inside its operands.
            let mut found = false;
            for arg in args.iter_mut() {
                found |= Self::rewrite_direct_null_test(arg, data);
            }
            return found;
        };
        Self::rewrite_outer_arith_to_nullable(&mut args[guarded], data);
        true
    }

    pub(crate) fn un_ref(&mut self, t: &mut Type, code: &mut Value) {
        if let Type::RefVar(tp) = t.clone() {
            self.convert(code, t, &tp);
            *t = *tp;
            for on in t.depend() {
                *t = t.depending(on);
            }
        }
    }

    pub(crate) fn move_insert_elements(l: &mut Vec<Value>, elms: Vec<Value>) {
        for el in elms {
            if let Value::Insert(ls) = el {
                Self::move_insert_elements(l, ls);
            } else {
                l.push(el);
            }
        }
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
    fn tail_is_borrowing_branch(&self, l: &[Value]) -> bool {
        let Some(tail) = l.last() else {
            return false;
        };
        self.is_borrowing_branch(tail)
    }

    /// [`Self::tail_is_borrowing_branch`] asked of one value.
    /// Is `x` the local pass 1 renamed onto this function's hidden return buffer?  It is an
    /// argument by pass 2, but it holds what this frame put there, not a caller's value.
    fn is_promoted_buffer(&self, x: u16) -> bool {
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

    fn is_borrowing_branch(&self, tail: &Value) -> bool {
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

    #[expect(clippy::too_many_lines, reason = "inherited")]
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
            adopted = self.boxed_tuple_return(t.unrewritten().without_deps());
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
        // loft#2188 — a block VALUE whose tail is a call that may hand back an argument.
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
            // loft#2188 — pass 1 reports what pass 2 lowers this to: an owned copy, not a borrow
            // of the block's local.  The binding takes its type from pass 1, and a branch
            // `r = if s == 0 { mk(q) } else { t = mk(w); t }` read as a borrow of `t` there,
            // so `r` was never freed and the other arm's fresh store leaked on every run that
            // took it — on both backends.
            if self.first_pass {
                return Type::Reference(td, Deps::none());
            }
            let last = l.len() - 1;
            let w = self.materialize_view_value(td, &mut l[last]);
            return self.vars.tp(w).clone();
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
        // #416 — set when the vector match/if tail below was materialised into the
        // return buffer; gates the type-keyed vector arm (which is reached only in
        // the IMPLICIT-tail `t = Vector` case) so it doesn't re-process / re-promote
        // an arm buffer the materialise already delivered.
        let mut vec_arm_handled = false;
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
            // `parse_return`; refusing one and not the other would leave the rule asked at
            // one of its two construction sites, which is the shape loft#1006 already was.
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
            // they read this and not `context == "else"` (loft#1380).
            // A `match` ARM is an else arm too (loft#1380's twin): the destination checks the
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
                        let same_shape = if let Type::Tuple(elems) = t {
                            let names: Vec<String> =
                                elems.iter().map(|e| e.name(&self.data)).collect(); // schema-key — the `__tuple<…>` SCHEMA KEY this compares against
                            format!("__tuple<{}>", names.join(","))
                                == self.data.def(synthetic_d_nr).name()
                        } else {
                            false
                        };
                        if same_shape {
                            let ref_tp = Type::Reference(synthetic_d_nr, Deps::none());
                            let w = self.vars.work_refs(&ref_tp, &mut self.lexer);
                            let kt = self.data.def(synthetic_d_nr).known_type();
                            self.rewrite_tail_tuple_with_work_ref(
                                synthetic_d_nr,
                                kt,
                                w,
                                &mut l[last],
                            );
                            boxed_arm_w = Some(w);
                        }
                        same_shape
                    } else {
                        self.rewrite_tail_tuple_to_synthetic_struct(synthetic_d_nr, &mut l[last]);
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
                // The remaining exclusion also suppressed the DELIVERY, and that is
                // loft#1098: at most ONE arm can BE the buffer (the promotion renames it),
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
            // *"expected A, got B on else"* for a join `match` accepts (loft#1117).  The
            // arm keeps its own type and `parse_if` joins the two to their enum.
            let sibling_variant = arm_of_sibling && self.arm_joins_to_enum(t, result);
            // @FR-I-Widen — an arm WIDER than its sibling (`if c { 1 } else { 2.5 }`) is not a
            // conversion question either: `float ⤳ integer` is licensed by nothing, and the join
            // is the float (`numeric_join`).  The arm keeps its own type, and the site that owns
            // the join converts the narrower siblings to it — `parse_if` its then arm, a `match`
            // the arms it already assembled (`join_open_arm`) — loft#1793.
            let numeric_widen = arm_of_sibling && Self::numeric_join(result, t).is_some();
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
            let needs_convert = !tuple_rewritten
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
                    self.convert_admitting(&mut l[last], t, result)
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
            // different space entirely — grafting frame vars onto those is the
            // cross-space read loft#666 was made of, so the shape alone is taken there,
            // exactly as before.
            tp = if arm_of_sibling {
                // loft#1103 — the SHAPE comes from the expected type, but the arm's own
                // NULLABILITY does not: `(N-Join)` says a join is optional iff some arm is,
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
                    // and its `(F-Block)` discard gate (loft#1381) keys on exactly one arm
                    // being void — so the mirror would parse here and then hand rustc a raw
                    // E0308.  The `if`'s own join is decided in `parse_if` from the THEN
                    // arm and is unaffected.
                    t.clone()
                } else if sibling_variant || numeric_widen {
                    t.clone()
                } else if let Some(w) = boxed_arm_w {
                    // The arm was boxed into `w` (loft#1350): its value is that work-ref,
                    // and naming it is the same mint marker a struct-literal arm carries.
                    result.with_deps(&Deps::frame1(w))
                } else {
                    result.with_deps_of(t)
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
                self.tail_ret_view_local(l, inner)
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
                    || l.last().is_some_and(|x| self.is_null_value(x)))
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
            } else if let Type::Text(ls) = t.base() {
                // @PLN25 slice (c): `.base()` — a `-> text?` return dispatches to the same
                // work-buffer conversion as `-> text` (text_return re-applies the `?`).
                self.text_return(ls);
                // @PLN104 — restore `a == v` for a late-promoted retbuf (the third-pass
                // `do_tret_bind` mints it AFTER the inherited `__work_1`, so its variable
                // index exceeds its attribute index; the returned dep, resolved in BOTH
                // spaces, then orphans the owned text — loft#568).  Shared with the targeted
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
                // SHARED"* this arm is what enforces for a record return (loft#1202,
                // `formal/closures.md` D-clo-17).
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
                // makes no placement decision; the runtime @P290 bracket then refuses the
                // free for a store belonging to a protected argument, which is the
                // borrow-vs-owned split `use_analysis::protectable_ref_args` describes and
                // has covered keyed arguments since loft#981.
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

#[derive(Clone, Copy)]
enum PlaceRoot {
    Param(u16),
    Local(u16),
    NotAPlace,
}

impl Parser {
    /// `@FR-B-RefType-Return` — rewrite a `-> &(A, B)` return expression whose type is `Tuple(_)`
    /// back to its stored `__tuple<A, B>` `DbRef` place (`stored_tuple_dest`), refusing non-place
    /// tuple literals.
    /// `@FR-L-Null-Which` — a return is not a slot, so a tagged `S?` (an inline record or
    /// struct-enum slot) leaving through one is read through its tag there: absent is the
    /// pointer's null, as a local's bind reads it.  Left in the slot's spelling, a dense
    /// return took the payload unconditionally — an empty slot came back as a record of
    /// zeroes, and `(N-Store)`, which asks only the pointer spelling, said nothing.  A
    /// `-> &τ?` place return hands back the slot itself (binding.md `(B-RefType-Return)`),
    /// spelled `Optional` or, for an inline record, the slot's own `__nullable<S>`.
    pub(crate) fn return_leaves_its_slot(&self, result: &Type) -> bool {
        self.context != u32::MAX
            && !(self.data.def(self.context).returned_ref
                && (matches!(result, Type::Optional(_)) || self.data.is_nullable_wrapper(result)))
    }

    pub(crate) fn prepare_place_return_expr(
        &mut self,
        expr: &mut Value,
        t: &Type,
        expected: &Type,
    ) -> Option<Type> {
        if let Type::Reference(d, _) = expected.base()
            && self.data.def(*d).name().starts_with("__tuple<")
            && matches!(t.base(), Type::Tuple(_))
        {
            let mut ok = true;
            Self::unbox_tuple_place_leaves(expr, expected.base(), &self.data, &mut ok);
            if !ok && !self.first_pass {
                self.refuse_tuple_value_link();
            }
            let out = if matches!(t, Type::Optional(_)) {
                Type::optional(expected.base().clone())
            } else {
                expected.clone()
            };
            return Some(out);
        }
        // @FR-B-RefType-Return — Phase C: scalar (`-> &integer`, …) and text (`-> &text`)
        // place-returning functions lower every place leaf to its raw `DbRef` / link pointer.
        if matches!(expected.base(), Type::RefVar(_)) {
            self.lower_refvar_return_leaves(expr, expected.base());
            return Some(expected.clone());
        }
        None
    }

    fn lower_refvar_return_leaves(&mut self, expr: &mut Value, expected: &Type) {
        match expr {
            Value::Span(b) => self.lower_refvar_return_leaves(&mut b.1, expected),
            Value::If(_, t, e) => {
                self.lower_refvar_return_leaves(t, expected);
                self.lower_refvar_return_leaves(e, expected);
            }
            Value::Block(bl) if bl.name == "place_ref_call" => {
                let n = bl.operators.len();
                if n >= 2
                    && let Value::Set(tmp, _) = &bl.operators[n - 2]
                {
                    let t_nr = *tmp;
                    bl.operators[n - 1] = self.cl("OpVarRef", &[Value::Var(t_nr)]);
                    bl.result = self.vars.tp(t_nr).clone();
                    bl.name = "place_ref_ret";
                }
            }
            Value::Block(bl) if bl.name != "ncr" => {
                let mut lowered_tail = false;
                if let Some(last) = bl
                    .operators
                    .iter_mut()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                    && !matches!(last.unspan(), Value::Return(_))
                {
                    self.lower_refvar_return_leaves(last, expected);
                    lowered_tail = true;
                }
                if lowered_tail && !matches!(bl.result.base(), Type::Void | Type::Never) {
                    bl.result = expected.clone();
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops
                    .iter_mut()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                {
                    self.lower_refvar_return_leaves(last, expected);
                }
            }
            Value::Null => {
                *expr = self.cl("OpNullRefSentinel", &[]);
            }
            Value::Var(v) if matches!(self.vars.tp(*v).base(), Type::RefVar(_)) => {
                let v_nr = *v;
                *expr = self.cl("OpVarRef", &[Value::Var(v_nr)]);
            }
            leaf => {
                if Self::is_amp_place(leaf, &self.data)
                    && let Some(place) = self.scalar_place_ref(leaf)
                {
                    *leaf = place;
                }
            }
        }
    }

    fn unbox_tuple_place_leaves(
        expr: &mut Value,
        expected: &Type,
        data: &crate::data::Data,
        ok: &mut bool,
    ) {
        if let Some(place) = Self::stored_tuple_dest(expr)
            && place.is_place_read(data)
        {
            *expr = place;
            return;
        }
        match expr {
            Value::Span(b) => Self::unbox_tuple_place_leaves(&mut b.1, expected, data, ok),
            Value::If(_, t, e) => {
                Self::unbox_tuple_place_leaves(t, expected, data, ok);
                Self::unbox_tuple_place_leaves(e, expected, data, ok);
            }
            Value::Block(bl) => {
                let mut lowered_tail = false;
                if let Some(last) = bl
                    .operators
                    .iter_mut()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                    && !matches!(last.unspan(), Value::Return(_))
                {
                    Self::unbox_tuple_place_leaves(last, expected, data, ok);
                    lowered_tail = true;
                }
                if lowered_tail && !matches!(bl.result.base(), Type::Void | Type::Never) {
                    bl.result = expected.clone();
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops
                    .iter_mut()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                {
                    Self::unbox_tuple_place_leaves(last, expected, data, ok);
                }
            }
            Value::Null => {}
            // A variable is left to the root check, which names why it is no place a caller
            // can hold — a local's frame is freed, a by-value parameter is a copy — where the
            // tuple refusal would call it a literal (@PLN236 P2-G3).
            Value::Var(_) => {}
            _ => *ok = false,
        }
    }

    /// `@FR-B-RefType-Return` — validate all exit expressions of a `-> &T` function body, enforce
    /// the single-parameter place invariant (`|D| = 1`) and `@FR-Const-Value`, mark local view
    /// aliases with `set_amp_link`, strip outer `OpRefFromChildRec` when returning out-of-line
    /// fields, and publish `Deps::attrs(vec![param_idx])` on `def.returned`.
    #[expect(
        clippy::too_many_lines,
        reason = "validates all exits, single-parameter rule, and OOL stripping together"
    )]
    pub(crate) fn finalize_place_return_body(
        &mut self,
        l: &mut [Value],
        tail_tp: &Type,
        tail_pos: &crate::lexer::Position,
    ) {
        let mut env: Vec<(u16, Value)> = Vec::new();
        for op in l.iter() {
            if let Value::Set(v, rhs) = op.unspan() {
                env.push((*v, (**rhs).clone()));
            }
        }
        let mut param_roots: Vec<u16> = Vec::new();
        let mut has_ool_leaf = false;
        let mut has_non_ool_leaf = false;
        let mut had_error = false;
        let mut has_any_exit = false;

        // Walk explicit `return` statements inside `l`.
        let mut explicit_returns: Vec<(Value, Option<crate::lexer::Position>)> = Vec::new();
        for op in l.iter() {
            let default_pos = op.span_pos().copied();
            op.walk(&mut |n| {
                if let Value::Return(inner) = n {
                    let pos = inner.span_pos().copied().or(default_pos);
                    explicit_returns.push(((**inner).clone(), pos));
                }
            });
        }
        for (ret_val, pos) in &explicit_returns {
            has_any_exit = true;
            let at = pos.unwrap_or(*tail_pos);
            self.check_place_return_value(
                ret_val,
                &env,
                &at,
                0,
                &mut param_roots,
                &mut has_ool_leaf,
                &mut has_non_ool_leaf,
                &mut had_error,
            );
        }

        // Walk implicit tail if present and not already a `Value::Return`.
        if !matches!(tail_tp.base(), Type::Void | Type::Never)
            && let Some(last) = l
                .iter()
                .rev()
                .find(|o| !matches!(o.unspan(), Value::Line(_)))
            && !matches!(last.unspan(), Value::Return(_))
        {
            has_any_exit = true;
            let at = last.span_pos().copied().unwrap_or(*tail_pos);
            self.check_place_return_value(
                last,
                &env,
                &at,
                0,
                &mut param_roots,
                &mut has_ool_leaf,
                &mut has_non_ool_leaf,
                &mut had_error,
            );
        }

        let fn_name = self.data.def(self.context).original_name();
        let ret_disp = self
            .data
            .display_type_name(self.data.def(self.context).returned());

        if !self.first_pass && !had_error {
            if param_roots.len() > 1 {
                let names: Vec<String> = param_roots
                    .iter()
                    .filter_map(|&idx| {
                        self.data
                            .def(self.context)
                            .attributes()
                            .get(idx as usize)
                            .map(|a| format!("'{}'", a.name))
                    })
                    .collect();
                self.lexer.pos_diagnostic(
                    Level::Error,
                    tail_pos,
                    &format!(
                        "'{fn_name}' returns a place from more than one parameter ({}) — a \
                         `-> &{ret_disp}` function must borrow from a single parameter so callers \
                         can track its container",
                        names.join(", ")
                    ),
                );
                had_error = true;
            } else if param_roots.is_empty() && has_any_exit {
                // Only `null` returned across all exits: allowed iff there is exactly one
                // place-capable parameter to tie the nullable signature to; refused when zero.
                let cand: Vec<u16> = self
                    .data
                    .def(self.context)
                    .attributes()
                    .iter()
                    .enumerate()
                    .filter(|(_, a)| {
                        !a.hidden
                            && !a.label().starts_with("__")
                            && Self::param_can_root_place(&a.typedef)
                    })
                    .map(|(i, _)| i as u16)
                    .collect();
                if cand.len() == 1 {
                    param_roots.push(cand[0]);
                } else {
                    self.lexer.pos_diagnostic(
                        Level::Error,
                        tail_pos,
                        &format!(
                            "'{fn_name}' is declared `-> &{ret_disp}` and must borrow a place from \
                             one parameter"
                        ),
                    );
                    had_error = true;
                }
            }
        }

        if let Some(&p_attr) = param_roots.first()
            && !had_error
        {
            self.data.definitions[self.context as usize].returned_ref_param = p_attr;
            let cur_ret = self.data.def(self.context).returned().clone();
            let updated_ret = cur_ret.rewrap_deps(&Deps::attrs(vec![p_attr]));
            self.data.definitions[self.context as usize].returned = updated_ret;
        }

        // A tagged slot place return (`-> &S?` of a struct off every size cycle) hands back the
        // tagged record as it is.
        let tagged_slot_return = self.data.def(self.context).returned_ref
            && self
                .data
                .is_nullable_wrapper(self.data.def(self.context).returned());
        if self.data.is_slot_place_return(self.context) && !had_error {
            let expected = self.data.def(self.context).returned().clone();
            for op in l.iter_mut() {
                self.lower_slot_in_returns(op, &expected);
            }
            if !matches!(tail_tp.base(), Type::Void | Type::Never)
                && let Some(last) = l
                    .iter_mut()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                && !matches!(last.unspan(), Value::Return(_))
            {
                self.lower_slot_return_leaf(last, &expected);
            }
        } else if has_ool_leaf && !has_non_ool_leaf && !had_error && !tagged_slot_return {
            self.data.definitions[self.context as usize].returned_ref_ool = true;
            let null_sentinel = self.cl("OpNullRefSentinel", &[]);
            for op in l.iter_mut() {
                Self::strip_ool_in_returns(op, &self.data, &null_sentinel);
            }
            if !matches!(tail_tp.base(), Type::Void | Type::Never)
                && let Some(last) = l
                    .iter_mut()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                && !matches!(last.unspan(), Value::Return(_))
            {
                Self::strip_ool_leaf(last, &self.data, &null_sentinel);
            }
        }
    }

    fn param_can_root_place(tp: &Type) -> bool {
        if matches!(tp.base(), Type::RefVar(_)) {
            return true;
        }
        matches!(
            tp.base(),
            Type::Reference(_, _)
                | Type::Enum(_, true, _)
                | Type::Vector(_, _)
                | Type::Sorted(_, _, _)
                | Type::Hash(_, _, _)
                | Type::Index(_, _, _)
                | Type::Radix(_, _, _)
                | Type::Trie(_, _, _)
        )
    }

    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "accumulates and diagnoses place-return leaf shapes in one walk"
    )]
    fn check_place_return_value(
        &mut self,
        val: &Value,
        env: &[(u16, Value)],
        at: &crate::lexer::Position,
        depth: u8,
        param_roots: &mut Vec<u16>,
        has_ool_leaf: &mut bool,
        has_non_ool_leaf: &mut bool,
        had_error: &mut bool,
    ) {
        if depth > 16 {
            return;
        }
        match val.unspan() {
            Value::Null => {}
            Value::Call(d, args)
                if args.is_empty()
                    && (self.data.def(*d).name() == "OpNullRefSentinel"
                        || self.data.def(*d).name().starts_with("OpConv")
                            && self.data.def(*d).name().ends_with("FromNull")) => {}
            Value::If(_, t, e) => {
                self.check_place_return_value(
                    t,
                    env,
                    at,
                    depth + 1,
                    param_roots,
                    has_ool_leaf,
                    has_non_ool_leaf,
                    had_error,
                );
                self.check_place_return_value(
                    e,
                    env,
                    at,
                    depth + 1,
                    param_roots,
                    has_ool_leaf,
                    has_non_ool_leaf,
                    had_error,
                );
            }
            Value::Block(bl)
                if !matches!(
                    bl.name,
                    "Object" | "Vector" | "EnumUnitLit" | "Formatted string"
                ) =>
            {
                let mut inner_env = env.to_vec();
                for op in &bl.operators {
                    if let Value::Set(v, rhs) = op.unspan() {
                        inner_env.push((*v, (**rhs).clone()));
                    }
                }
                if let Some(inner) = Value::place_ref_call_inner(val) {
                    self.check_place_return_value(
                        inner,
                        &inner_env,
                        at,
                        depth + 1,
                        param_roots,
                        has_ool_leaf,
                        has_non_ool_leaf,
                        had_error,
                    );
                } else if let Some(tail) = bl
                    .operators
                    .iter()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                {
                    self.check_place_return_value(
                        tail,
                        &inner_env,
                        at,
                        depth + 1,
                        param_roots,
                        has_ool_leaf,
                        has_non_ool_leaf,
                        had_error,
                    );
                }
            }
            Value::Insert(ops) => {
                let mut inner_env = env.to_vec();
                for op in ops {
                    if let Value::Set(v, rhs) = op.unspan() {
                        inner_env.push((*v, (**rhs).clone()));
                    }
                }
                if let Some(tail) = ops
                    .iter()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                {
                    self.check_place_return_value(
                        tail,
                        &inner_env,
                        at,
                        depth + 1,
                        param_roots,
                        has_ool_leaf,
                        has_non_ool_leaf,
                        had_error,
                    );
                }
            }
            Value::Var(v) if !self.vars.is_argument(*v) => {
                // @FR-O-Proxy asks oracle — distinguishes an owned local from a view alias for the place-return check.
                let user_owned_local = !self.vars.is_compiler_generated(*v)
                    && !matches!(self.vars.tp(*v).base(), Type::RefVar(_))
                    && self.vars.tp(*v).depend().is_empty()
                    && !env.iter().rev().any(|(x, rhs)| {
                        x == v
                            && matches!(
                                rhs.unspan(),
                                Value::Call(d, _)
                                    if (*d as usize) < self.data.definitions.len()
                                        && self.data.def(*d).returned_ref
                            )
                    });
                let bound_rhs = (!user_owned_local)
                    .then(|| {
                        env.iter()
                            .rev()
                            .find(|(x, rhs)| x == v && !matches!(rhs.unspan(), Value::Null))
                    })
                    .flatten();
                if let Some((_, rhs)) = bound_rhs {
                    // Local view/link returned: mark it `set_amp_link` so reshape refusals guard
                    // it, and trace its bound RHS to verify it aliases a parameter place.
                    self.vars.set_amp_link(*v);
                    if self.first_pass {
                        self.slot_links
                            .note(self.context, *v, self.vars.name(*v))
                            .passed = true;
                    }
                    self.check_place_return_value(
                        rhs,
                        env,
                        at,
                        depth + 1,
                        param_roots,
                        has_ool_leaf,
                        has_non_ool_leaf,
                        had_error,
                    );
                } else if !self.first_pass {
                    let fn_name = self.data.def(self.context).original_name();
                    let vname = self.vars.written_name(*v).to_string();
                    self.lexer.pos_diagnostic(
                        Level::Error,
                        at,
                        &format!(
                            "'{fn_name}' cannot return a place rooted in local '{vname}' — its \
                             frame is freed when '{fn_name}' returns"
                        ),
                    );
                    *had_error = true;
                }
            }
            leaf => {
                // @PLN236 value-or-place census: a place return of a whole binder.
                if !self.first_pass
                    && crate::vp_census::on()
                    && let Value::Var(p) = leaf.unspan()
                    && let Some(binder) = self.vp_binder(*p)
                    && binder != "linkparam"
                {
                    self.vp_report_at(&format!("link-of:{binder}"), *p, at, "return");
                }
                if let Some((what, why)) = self.missing_place_exit(leaf, env) {
                    let fn_name = self.data.def(self.context).original_name();
                    let ret = self.fn_value_return(self.context);
                    let tau = self.data.display_type_name(ret.base());
                    self.lexer.pos_diagnostic(
                        Level::Error,
                        at,
                        &format!(
                            "'{fn_name}' returns {what} as a writable `&{tau}?` — the `?` of a \
                             writable place return is what the place holds{}",
                            why.replace('τ', &tau)
                        ),
                    );
                    *had_error = true;
                }
                if self.out_of_line_place(leaf).is_some() {
                    *has_ool_leaf = true;
                } else {
                    *has_non_ool_leaf = true;
                }
                match self.resolve_place_leaf_root(leaf, env, 0) {
                    PlaceRoot::Param(p_var) => {
                        let attr_idx = self
                            .vars
                            .arguments()
                            .iter()
                            .position(|&x| x == p_var)
                            .unwrap_or(p_var as usize);
                        let p_name = self.vars.written_name(p_var).to_string();
                        let attr_tp = self
                            .data
                            .def(self.context)
                            .attributes()
                            .get(attr_idx)
                            .map_or_else(|| self.vars.tp(p_var).clone(), |a| a.typedef.clone());
                        let is_const_param = self
                            .data
                            .def(self.context)
                            .attributes()
                            .get(attr_idx)
                            .is_some_and(|a| a.value_const)
                            || self.vars.is_value_const(p_var);
                        let is_val_struct = matches!(attr_tp.base(), Type::Reference(d, _)
                            if self.data.is_value_struct(*d));
                        if (!Self::param_can_root_place(&attr_tp) || is_val_struct)
                            && !self.first_pass
                        {
                            let fn_name = self.data.def(self.context).original_name();
                            self.lexer.pos_diagnostic(
                                Level::Error,
                                at,
                                &format!(
                                    "'{fn_name}' cannot return a place from by-value parameter \
                                     '{p_name}' — it is a copy in '{fn_name}'s frame; declare \
                                     `{p_name}: &…` or return by value"
                                ),
                            );
                            *had_error = true;
                        } else if is_const_param
                            && !self.data.def(self.context).returned_const
                            && !self.first_pass
                        {
                            let fn_name = self.data.def(self.context).original_name();
                            let ret_disp = self
                                .data
                                .display_type_name(self.data.def(self.context).returned());
                            self.lexer.pos_diagnostic(
                                Level::Error,
                                at,
                                &format!(
                                    "'{fn_name}' returns a writable `&{ret_disp}` place from \
                                     `const` parameter '{p_name}' — declare `-> const &{ret_disp}`, \
                                     remove `const` on '{p_name}', or return by value"
                                ),
                            );
                            *had_error = true;
                        } else if !param_roots.contains(&(attr_idx as u16)) {
                            param_roots.push(attr_idx as u16);
                        }
                    }
                    PlaceRoot::Local(v) => {
                        if !self.first_pass {
                            let fn_name = self.data.def(self.context).original_name();
                            let vname = self.vars.written_name(v).to_string();
                            let is_cap = v == self.closure_param
                                || self.vars.label(v) == "__closure"
                                || self.captured_names.iter().any(|(n, _)| n == &vname);
                            if is_cap {
                                self.lexer.pos_diagnostic(
                                    Level::Error,
                                    at,
                                    &format!(
                                        "'{fn_name}' cannot return a place rooted in a captured \
                                         closure variable — pass the container as a parameter \
                                         instead"
                                    ),
                                );
                            } else {
                                self.lexer.pos_diagnostic(
                                    Level::Error,
                                    at,
                                    &format!(
                                        "'{fn_name}' cannot return a place rooted in local \
                                         '{vname}' — its frame is freed when '{fn_name}' returns"
                                    ),
                                );
                            }
                            *had_error = true;
                        }
                    }
                    PlaceRoot::NotAPlace => {
                        if !self.first_pass {
                            let fn_name = self.data.def(self.context).original_name();
                            let ret_disp = self
                                .data
                                .display_type_name(self.data.def(self.context).returned());
                            self.lexer.pos_diagnostic(
                                Level::Error,
                                at,
                                &format!(
                                    "'{fn_name}' is declared `-> &{ret_disp}`, which must return \
                                     an addressable place in one parameter, not a temporary or \
                                     computed value"
                                ),
                            );
                            *had_error = true;
                        }
                    }
                }
            }
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "traces place roots across vars, calls, fn-refs, and blocks"
    )]
    fn resolve_place_leaf_root(
        &mut self,
        leaf: &Value,
        env: &[(u16, Value)],
        depth: u8,
    ) -> PlaceRoot {
        if depth > 16 {
            return PlaceRoot::NotAPlace;
        }
        match leaf.unspan() {
            Value::Var(v) => {
                // @FR-O-Proxy asks oracle — distinguishes an owned local from a view alias for the place-return check.
                let user_owned_local = !self.vars.is_argument(*v)
                    && !self.vars.is_compiler_generated(*v)
                    && !matches!(self.vars.tp(*v).base(), Type::RefVar(_))
                    && self.vars.tp(*v).depend().is_empty()
                    && !env.iter().rev().any(|(x, rhs)| {
                        x == v
                            && matches!(
                                rhs.unspan(),
                                Value::Call(d, _)
                                    if (*d as usize) < self.data.definitions.len()
                                        && self.data.def(*d).returned_ref
                            )
                    });
                if self.vars.is_argument(*v) && !self.vars.label(*v).starts_with("__") {
                    PlaceRoot::Param(*v)
                } else if !user_owned_local
                    && let Some((_, rhs)) = env
                        .iter()
                        .rev()
                        .find(|(x, rhs)| x == v && !matches!(rhs.unspan(), Value::Null))
                {
                    self.vars.set_amp_link(*v);
                    self.resolve_place_leaf_root(rhs, env, depth + 1)
                } else {
                    PlaceRoot::Local(*v)
                }
            }
            Value::Call(d_nr, args) => {
                let def = self.data.def(*d_nr);
                if def.returned_ref {
                    let p = if def.returned_ref_param == u16::MAX {
                        0
                    } else {
                        def.returned_ref_param as usize
                    };
                    return match args.get(p) {
                        Some(arg) => self.resolve_place_leaf_root(arg, env, depth + 1),
                        None => PlaceRoot::NotAPlace,
                    };
                }
                let name = def.name();
                let is_proj = name.starts_with("OpGet")
                    || matches!(
                        name,
                        "OpVectorRef"
                            | "OpVectorRefNullable"
                            | "OpRefFromChildRec"
                            | "OpSlotTag"
                            | "OpVarRef"
                            | "OpCreateStack"
                    );
                if is_proj && let Some(first) = args.first() {
                    self.resolve_place_leaf_root(first, env, depth + 1)
                } else {
                    PlaceRoot::NotAPlace
                }
            }
            Value::CallRef(fv, args)
                if self
                    .vars
                    .tp(*fv)
                    .function_consts()
                    .is_some_and(crate::data::ConstParams::ret_ref) =>
            {
                let cands: Vec<usize> = self
                    .vars
                    .tp(*fv)
                    .base()
                    .fn_return_deps_attrs()
                    .unwrap_or_else(|| vec![0]);
                if cands.len() == 1
                    && let Some(arg) = args.get(cands[0])
                {
                    self.resolve_place_leaf_root(arg, env, depth + 1)
                } else {
                    PlaceRoot::NotAPlace
                }
            }
            Value::Block(bl) => {
                let mut inner_env = env.to_vec();
                for op in &bl.operators {
                    if let Value::Set(v, rhs) = op.unspan() {
                        inner_env.push((*v, (**rhs).clone()));
                    }
                }
                if let Some(inner) = Value::place_ref_call_inner(leaf) {
                    self.resolve_place_leaf_root(inner, &inner_env, depth + 1)
                } else {
                    bl.operators
                        .iter()
                        .rev()
                        .find(|o| !matches!(o.unspan(), Value::Line(_)))
                        .map_or(PlaceRoot::NotAPlace, |tail| {
                            self.resolve_place_leaf_root(tail, &inner_env, depth + 1)
                        })
                }
            }
            // A slot cell handed to a `&` parameter (`Parser::slot_cell_argument`): the cell set,
            // then its address — the place is what the cell was set to.
            Value::Insert(ops) => {
                let mut inner_env = env.to_vec();
                for op in ops {
                    if let Value::Set(v, rhs) = op.unspan() {
                        inner_env.push((*v, (**rhs).clone()));
                    }
                }
                ops.iter()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                    .map_or(PlaceRoot::NotAPlace, |tail| {
                        self.resolve_place_leaf_root(tail, &inner_env, depth + 1)
                    })
            }
            _ => PlaceRoot::NotAPlace,
        }
    }

    pub(super) fn lower_slot_in_returns(&mut self, node: &mut Value, expected: &Type) {
        match node {
            Value::Return(inner) => self.lower_slot_return_leaf(inner, expected),
            Value::Span(b) => self.lower_slot_in_returns(&mut b.1, expected),
            Value::If(_, t, e) => {
                self.lower_slot_in_returns(t, expected);
                self.lower_slot_in_returns(e, expected);
            }
            Value::Loop(lp) => {
                for op in &mut lp.operators {
                    self.lower_slot_in_returns(op, expected);
                }
            }
            Value::Block(bl) => {
                for op in &mut bl.operators {
                    self.lower_slot_in_returns(op, expected);
                }
            }
            Value::Insert(ops) => {
                for op in ops {
                    self.lower_slot_in_returns(op, expected);
                }
            }
            _ => {}
        }
    }

    /// `@FR-B-RefType-Return`, `@FR-B-OutOfLine` — lower an exit expression of an
    /// `is_slot_place_return` function to the raw 12-byte slot `DbRef`: `*slot` via
    /// `OpGetStackRef(OpVarRef(slot), 0)` for a `&S?` slot link, `OpSlotTag(field)` for a direct
    /// or `slot_vars` out-of-line field, and `OpSlotTag(OpNullRefSentinel())` for `null`.
    pub(super) fn lower_slot_return_leaf(&mut self, node: &mut Value, expected: &Type) {
        match node {
            Value::Span(b) => self.lower_slot_return_leaf(&mut b.1, expected),
            Value::If(_, t, e) => {
                self.lower_slot_return_leaf(t, expected);
                self.lower_slot_return_leaf(e, expected);
            }
            Value::Block(bl) if bl.name == "place_ref_call" => {
                if let Some(Value::Var(tmp)) = bl.operators.last().map(Value::unspan).cloned() {
                    let vref = self.cl("OpVarRef", &[Value::Var(tmp)]);
                    let raw = self.cl("OpGetStackRef", &[vref, Value::Int(0)]);
                    if let Some(last) = bl.operators.last_mut() {
                        *last = raw;
                    }
                    bl.result = expected.clone();
                    bl.name = "place_ref_ret";
                }
            }
            Value::Block(bl) if bl.name != "ncr" => {
                if let Some(last) = bl
                    .operators
                    .iter_mut()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                {
                    self.lower_slot_return_leaf(last, expected);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops
                    .iter_mut()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                {
                    self.lower_slot_return_leaf(last, expected);
                }
            }
            Value::Null => {
                let null_ref = self.cl("OpNullRefSentinel", &[]);
                *node = self.cl("OpSlotTag", &[null_ref]);
            }
            Value::Call(d, args)
                if args.is_empty()
                    && matches!(
                        self.data.def(*d).name(),
                        "OpNullRefSentinel" | "OpConvRefFromNull"
                    ) =>
            {
                let null_ref = self.cl("OpNullRefSentinel", &[]);
                *node = self.cl("OpSlotTag", &[null_ref]);
            }
            Value::Var(v) if self.data.slot_link_def(self.vars.tp(*v)).is_some() => {
                let v_nr = *v;
                let vref = self.cl("OpVarRef", &[Value::Var(v_nr)]);
                *node = self.cl("OpGetStackRef", &[vref, Value::Int(0)]);
            }
            Value::Var(v) => {
                let v_nr = *v;
                if let Some(&(slot_v, _)) = self.slot_vars.get(&(self.context, v_nr)) {
                    *node = self.cl("OpSlotTag", &[Value::Var(slot_v)]);
                }
            }
            leaf => {
                if let Some((field, _)) = self.out_of_line_place(leaf) {
                    *leaf = self.cl("OpSlotTag", &[field]);
                }
            }
        }
    }

    fn strip_ool_in_returns(node: &mut Value, data: &crate::data::Data, null_sentinel: &Value) {
        match node {
            Value::Return(inner) => Self::strip_ool_leaf(inner, data, null_sentinel),
            Value::Span(b) => Self::strip_ool_in_returns(&mut b.1, data, null_sentinel),
            Value::If(_, t, e) => {
                Self::strip_ool_in_returns(t, data, null_sentinel);
                Self::strip_ool_in_returns(e, data, null_sentinel);
            }
            Value::Block(bl) => {
                for op in &mut bl.operators {
                    Self::strip_ool_in_returns(op, data, null_sentinel);
                }
            }
            Value::Insert(ops) => {
                for op in ops {
                    Self::strip_ool_in_returns(op, data, null_sentinel);
                }
            }
            _ => {}
        }
    }

    pub(super) fn strip_ool_leaf(
        node: &mut Value,
        data: &crate::data::Data,
        null_sentinel: &Value,
    ) {
        match node {
            Value::Span(b) => Self::strip_ool_leaf(&mut b.1, data, null_sentinel),
            Value::If(_, t, e) => {
                Self::strip_ool_leaf(t, data, null_sentinel);
                Self::strip_ool_leaf(e, data, null_sentinel);
            }
            Value::Block(bl) => {
                if let Some(last) = bl
                    .operators
                    .iter_mut()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                {
                    Self::strip_ool_leaf(last, data, null_sentinel);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops
                    .iter_mut()
                    .rev()
                    .find(|o| !matches!(o.unspan(), Value::Line(_)))
                {
                    Self::strip_ool_leaf(last, data, null_sentinel);
                }
            }
            Value::Null => {
                *node = null_sentinel.clone();
            }
            Value::Call(d, args)
                if data.def(*d).name() == "OpRefFromChildRec" && args.len() == 1 =>
            {
                *node = args.remove(0);
            }
            _ => {}
        }
    }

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
    fn keyed_local_field_copy_out(&mut self, tail: &mut Value, t: &Type) -> Option<Vec<u16>> {
        if crate::env_once!(std::env::var_os("LOFT_NO_KEYED_FIELD_RETURN_COPY").is_some()) {
            return None;
        }
        let mut roots = Vec::new();
        self.keyed_field_leaves_copy_out(tail, &t.without_deps(), &mut roots);
        if roots.is_empty() {
            return None;
        }
        let mut ls = t.base().depend();
        ls.retain(|d| !roots.contains(d));
        Some(ls)
    }

    fn keyed_field_leaves_copy_out(&mut self, tail: &mut Value, t: &Type, roots: &mut Vec<u16>) {
        match tail {
            Value::Return(inner) | Value::Drop(inner) => {
                self.keyed_field_leaves_copy_out(inner, t, roots);
            }
            Value::Span(b) => self.keyed_field_leaves_copy_out(&mut b.1, t, roots),
            Value::If(_, a, b) => {
                self.keyed_field_leaves_copy_out(a, t, roots);
                self.keyed_field_leaves_copy_out(b, t, roots);
            }
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last_mut() {
                    self.keyed_field_leaves_copy_out(last, t, roots);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    self.keyed_field_leaves_copy_out(last, t, roots);
                }
            }
            leaf => {
                let get_field = self.data.def_nr("OpGetField");
                if !matches!(leaf, Value::Call(d, _) if *d == get_field) {
                    return;
                }
                let root = match self.field_place(leaf) {
                    Some((root, _)) if self.vars.is_argument(root) => return,
                    Some((root, _)) => root,
                    None => u16::MAX,
                };
                if self.materialize_collection_value(leaf, t) != u16::MAX {
                    roots.push(root);
                }
            }
        }
    }

    /// @PLN104 — restore the `a == v` invariant for a promoted text retbuf `tv` (its return
    /// dep is resolved in BOTH attribute- and variable-space, so the two indices must agree,
    /// else the owned text orphans on the interpreter — loft#568).  Swap `tv` into the
    /// variable slot matching its attribute index (its position among `arguments()`), moving
    /// the body IR `l`, the typedef deps, and the variable table in tandem.  Returns the block
    /// type naming the retbuf's (post-swap) slot.  Shared by `block_result`'s third-pass swap
    /// and the targeted promotion's Phase A.  `self.vars` / `self.context` must already be the
    /// promoted def's (block_result is inside its parse; Phase A swaps them in first).
    fn av_renumber_retbuf(&mut self, l: &mut [Value], tv: u16) -> Type {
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
    /// fact because both delivery selectors ask it — they disagreed once, and the
    /// Reference side's silent `AsIs` is loft#867's null-filled struct.
    fn tail_forwards_own_store(tail: &Value, data: &crate::data::Data) -> bool {
        matches!(tail.unspan(), Value::Call(d, _) if {
            let cd = data.def(*d);
            *cd.code() == Value::Null
                && (!cd.native().is_empty() || !cd.rust().is_empty())
                && matches!(
                    cd.returned(),
                    Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
                )
        })
    }

    fn classify_vector_delivery(&self, ls: &[u16], l: &[Value], context: &str) -> Delivery {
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
            let native_forwarder = Self::tail_forwards_own_store(last, &self.data);
            if !extra.is_empty() && !callee_forwards {
                Delivery::Rename(extra)
            } else if native_forwarder {
                Delivery::ForwardCopy
            } else {
                Delivery::AsIs
            }
        } else if !self.first_pass
            && ls.iter().any(|&d| self.vars.is_argument(d))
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
    fn dispatch_vector_delivery(
        &mut self,
        delivery: Delivery,
        elm: &Type,
        l: &mut [Value],
    ) -> bool {
        match delivery {
            Delivery::Rename(ws) => {
                self.ref_return(&ws, l, RetSite::BlockTail);
                // @P377 / S1: collapse `cv = inner_call(...); cv` so the inner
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
    fn state_route_delivery(&self, d: &RefDelivery) {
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
    fn classify_reference_delivery(&self, ls: &[u16], l: &[Value], context: &str) -> RefDelivery {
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
            // copy on the forwarding path — the cost `formal/closures.md` D-clo-12 already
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
                // struct out of `text as Struct` on native (loft#867). Copy the
                // forwarded record into the buffer instead.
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
        {
            // #306: the tail borrows a LOCAL's store — copy it before it escapes.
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
            // decided ONCE, which is what that contract asks; loft#1468's own shape carries
            // the same deps on both passes, so nothing it needs is lost.
            // loft#1468, `@FR-F-Ret` — the tail borrows an ARGUMENT's store, so handing it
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
    fn tail_calls_a_fnref_parameter(tail: &Value, vars: &crate::variables::Function) -> bool {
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
    fn ls_can_be_record_buffer(&self, ls: &[u16]) -> bool {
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
    fn work_ref_of_another_record(&self, v: u16, ret: &Type) -> bool {
        let record_of = |d: u32| {
            if self.data.def_type(d) == DefType::EnumValue {
                self.data.def(d).parent()
            } else {
                d
            }
        };
        let is_record = |d: u32| {
            matches!(
                self.data.def_type(d),
                DefType::Struct | DefType::Enum | DefType::EnumValue
            )
        };
        v < self.vars.count()
            && matches!((self.vars.tp(v).heap_def_nr(), ret.heap_def_nr()),
                (Some(vd), Some(rd)) if is_record(vd) && is_record(rd) && record_of(vd) != record_of(rd))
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
            Value::Call(_, args) => args
                .iter()
                .all(|a| crate::same_read::pure_or_declared(&self.data, a)),
            v => is_guarded_mint(v),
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
        let mut staged: Vec<Value> = Vec::new();
        for op in &mut bl.operators {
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
            staged.append(&mut bl.operators);
            bl.operators = staged;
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
    fn literal_exits_into_buffer(&mut self, l: &mut [Value]) {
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
    fn leaves_on_every_path(v: &Value) -> bool {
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
    fn dispatch_reference_delivery(&mut self, delivery: RefDelivery, td: u32, l: &mut [Value]) {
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
        let fwd = self.create_var(
            VarName::made("__fwd"),
            &Type::Vector(Box::new(elm_ty.clone()), Deps::none()),
        );
        if fwd == u16::MAX {
            return;
        }
        let rec_tp = self.append_elem_tp(&elm_ty);
        let clear = self.cl("OpClearVector", &[Value::Var(buf_var)]);
        // @PLN174 F5 — the caller's buffer VIEWS a foreign answer, copies an owned one.
        let append = self.cl(
            "OpAdoptVector",
            &[Value::Var(buf_var), Value::Var(fwd), Value::Int(rec_tp)],
        );
        let Some(last) = l.last_mut() else {
            return;
        };
        let orig = std::mem::replace(last, Value::Null);
        let set_fwd = crate::data::v_set(fwd, orig);
        *last = crate::data::v_block(
            vec![set_fwd, clear, append, Value::Var(buf_var)],
            Type::Vector(Box::new(elm_ty.clone()), Deps::frame1(buf_var)),
            "fwd_copy_409",
        );
        // A buffer-bound function delivers at EVERY return (`returned_uses_buffer`): an
        // early `return own` beside this tail, `own` a view of a lifted call's record, was
        // handed back raw while the frame freed that record (loft#2443).
        let tail = l.len() - 1;
        self.deliver_mid_vector_returns(&elm_ty, &mut l[..tail], buf_var);
        self.set_delivered_vector_return(elm_ty, buf_attr);
    }

    /// Does `Set(w, rhs)` bind the return buffer `buf` to a store the call MINTS?  Never a
    /// projection (`OpGet…` answers a view into a store that already exists) and never a value
    /// read out of the buffer itself, which clearing the buffer would empty before the adopt.
    fn mints_into_buffer(data: &crate::data::Data, buf: u16, w: u16, rhs: &Value) -> bool {
        w == buf
            && Self::tail_forwards_own_store(rhs, data)
            && !matches!(rhs.unspan(), Value::Call(d, _) if data.def(*d).name().starts_with("OpGet"))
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
        let data = &self.data;
        let fills = |w: u16, rhs: &Value| Self::mints_into_buffer(data, buf_var, w, rhs);
        let bound = body.any_node(&mut |n| matches!(n, Value::Set(w, rhs) if fills(*w, rhs)));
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
        let rec_tp = self.append_elem_tp(&elm);
        let clear = self.cl("OpClearVector", &[Value::Var(buf_var)]);
        let adopt = self.cl(
            "OpAdoptVector",
            &[Value::Var(buf_var), Value::Var(fwd), Value::Int(rec_tp)],
        );
        let data = &self.data;
        let fills = |w: u16, rhs: &Value| Self::mints_into_buffer(data, buf_var, w, rhs);
        body.map_nodes(&mut |n| {
            if let Value::Set(w, rhs) = n
                && fills(*w, rhs)
            {
                let call = std::mem::replace(rhs.as_mut(), Value::Null);
                *n = crate::data::v_block(
                    vec![crate::data::v_set(fwd, call), clear.clone(), adopt.clone()],
                    Type::Void,
                    "fwd_bind_409",
                );
            }
        });
    }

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
    fn tail_call_of(tail: &Value) -> Option<&Value> {
        match tail {
            Value::Span(b) => Self::tail_call_of(&b.1),
            Value::Return(inner) => Self::tail_call_of(inner),
            c @ Value::Call(_, _) => Some(c),
            _ => None,
        }
    }

    /// Take the call [`Self::tail_call_of`] found out of `tail`, leaving `filled` — the work
    /// ref it delivers into — in its place.
    fn take_tail_call(tail: &mut Value, filled: u16) -> Value {
        match tail {
            Value::Span(b) => Self::take_tail_call(&mut b.1, filled),
            Value::Return(inner) => Self::take_tail_call(inner, filled),
            _ => std::mem::replace(tail, Value::Var(filled)),
        }
    }

    /// Does a call in `body` take `buf` as an argument (the hidden buffer a work ref fills)
    /// while another of its arguments reads `var`?  Then substituting `var` for `buf` would
    /// hand the callee one store as its input and its output (`@FR-O-Buffer`, loft#2690).
    fn buffer_call_reads(body: &[Value], buf: u16, var: u16) -> bool {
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

    fn substitute_work_ref(val: &mut Value, from: u16, to: u16) {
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

    /// @P377 / S1 — parse-time NRVO for the intermediate-local return shape.
    ///
    /// After `ref_return` has promoted `cv` to the function's hidden return
    /// buffer attribute, an inner heap-returning call inside the body still
    /// targets its own parser-synthesised `__ref_N` work-ref, and the
    /// `Set(cv, …)` then copies that into `cv`.  `__ref_N`'s store has no
    /// remaining owner — that's the @P377 leak.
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
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn nrvo_collapse_tail_set(&mut self, l: &mut [Value], ls: &[u16]) {
        if self.first_pass || l.is_empty() || ls.is_empty() {
            return;
        }
        let last = l.len() - 1;

        // (0) loft#1491's sibling one construct over: the tail is a nested value BLOCK, so the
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
        if let Some(ops) = Self::tail_block_ops(&mut l[last]) {
            self.nrvo_collapse_tail_set(ops, ls);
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

        // (6) @PLAN51 Cluster II — extend the substitution backwards to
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
    /// scope analysis (the @P377 `render_struct(p) -> Canvas` shape).  Marking
    /// THAT skip_free both skips a real alloc and suppresses a real free →
    /// leak.  Skip a work-ref that still has any live use (a defensive guard; a
    /// freshly-minted call buffer never does).
    fn suppress_collapsed_workrefs(&mut self, l: &[Value], refs: Vec<u16>) {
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
    fn nrvo_collapse_defining_call(&self, l: &mut [Value], cv: u16) -> Vec<u16> {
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
        let mut assigns = 0usize;
        let mut top_level_idx: Option<usize> = None;
        for (idx, op) in l.iter().enumerate() {
            assigns += Self::count_cv_assignments(op, cv);
            if top_level_idx.is_none() && self.buffer_call_workref(op, cv).is_some() {
                top_level_idx = Some(idx);
            }
        }
        if assigns != 1 {
            return Vec::new();
        }
        let Some(idx) = top_level_idx else {
            // The sole assignment is not a top-level buffer call (a bare view
            // bind, or nested in a branch) — unsafe / nothing to redirect.
            return Vec::new();
        };
        // Re-resolve the work-ref against the (mutable) node, then substitute.
        let Some(work_ref) = self.buffer_call_workref(&l[idx], cv) else {
            return Vec::new();
        };
        if let Value::Set(_, rhs) = l[idx].unspan_mut()
            && let Some(call) = Self::defining_call_mut(rhs)
            && let Value::Call(_, args) = call.unspan_mut()
        {
            for a in args.iter_mut() {
                Self::substitute_work_ref(a, work_ref, cv);
            }
            vec![work_ref]
        } else {
            Vec::new()
        }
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

    /// Recursively count assignments to slot `cv` — every `Set(cv, _)` /
    /// `TuplePut(cv, …)`, with ANY right-hand side, anywhere in `node`
    /// (including nested `if`/loop arms).  In-place mutation of `cv` (vector
    /// append, struct field write) is NOT an assignment to `cv`'s slot, so it
    /// is correctly not counted.  `nrvo_collapse_defining_call` uses this to
    /// fire only when `cv` is assigned exactly once.
    fn count_cv_assignments(node: &Value, cv: u16) -> usize {
        let here = matches!(node.unspan(), Value::Set(s, _) | Value::TuplePut(s, _, _) if *s == cv);
        let children = match node {
            Value::Set(_, b)
            | Value::TuplePut(_, _, b)
            | Value::Return(b)
            | Value::Drop(b)
            | Value::Yield(b) => Self::count_cv_assignments(b, cv),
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
    fn ir_var_has_live_use(l: &[Value], v: u16) -> bool {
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

    fn tail_var(v: &Value) -> Option<u16> {
        match v.unspan() {
            Value::Var(v) => Some(*v),
            Value::Return(inner) => Self::tail_var(inner),
            _ => None,
        }
    }

    /// loft#1742 — a heap-carrying tuple returned straight from a CALL arrives in its stored
    /// spelling (`__tuple<text,integer>`), which the return's tuple rewrite does not take, so a
    /// member widening into the declared `__tuple<text,float>` (`@FR-C-Num`) failed `convert`.
    /// Bound to a stack-tuple local first — the shape the same function written
    /// `a: (text, integer) = mk(); a` has — the rewrite writes each member at the declared type,
    /// converting it.  Answers the tail's new type, or `None` when the tail is not that pair.
    /// Asked by both return sites, the tail of a body and a `return` statement.
    pub(crate) fn unbox_stored_tuple_tail(
        &mut self,
        t: &Type,
        result: &Type,
        tail: &mut Value,
    ) -> Option<Type> {
        let (Type::Reference(d, _), Type::Reference(r, _)) = (t, result) else {
            return None;
        };
        if self.first_pass
            || d == r
            || !self.data.def(*d).name().starts_with("__tuple<")
            || !self.data.def(*r).name().starts_with("__tuple<")
            || !self.changes_representation(t, result)
        {
            return None;
        }
        let (elems, declared) = (
            self.stored_tuple_elements(t),
            self.stored_tuple_elements(result),
        );
        if elems.len() != declared.len()
            || !elems
                .iter()
                .zip(&declared)
                .all(|(x, y)| x.is_equal(y) || self.changes_representation(x, y))
        {
            return None;
        }
        let unboxed = self.unbox_tuple_from_dbref(tail.clone(), &elems);
        let src = Type::Tuple(Self::unboxed_member_types(&unboxed, &elems));
        let tmp = self.create_unique("_tret", &src);
        *tail = v_block(
            vec![v_set(tmp, unboxed), Value::Var(tmp)],
            src.clone(),
            "tuple_return_unbox",
        );
        Some(src)
    }

    pub(crate) fn rewrite_tail_tuple_to_synthetic_struct(
        &mut self,
        synthetic_d_nr: u32,
        tail: &mut Value,
    ) {
        // A7.1: allocate ONE shared work-ref up front, then descend
        // recursively through `If` / `Block` / `Insert` / `Span`
        // wrappers so every leaf `Value::Tuple` writes into the same
        // record.  Sharing avoids ref_return promoting two separate
        // hidden args (one per branch); the function then returns a
        // single work-ref whose value is well-defined at the join
        // point.  Mirrors the unification done by P236's
        // `unify_if_branches_work_refs` for struct returns.
        let synth_ref_type = Type::Reference(synthetic_d_nr, Deps::none());
        let w = self.vars.work_refs(&synth_ref_type, &mut self.lexer);
        let known_type = self.data.def(synthetic_d_nr).known_type();
        self.rewrite_tail_tuple_with_work_ref(synthetic_d_nr, known_type, w, tail);
    }

    /// `@FR-F-Ret`, @C155 — a tail leaf that is a CALL answering this same stored tuple
    /// (`if n == 0 { (p, n) } else { tp(n - 1, p) }`) arrives unboxed: `{tuple_unbox __ref_b =
    /// call(…, __ref_a); (__ref_b.0, …)}`, which the member copy below then writes into `w`.
    /// The call delivers into a buffer of its own and the copy follows it, so a self-call
    /// there is no tail (R-TailSelf left it a call — 10 000 frames — where the same call as
    /// the body's tail jumps).  The call is handed `w` as its buffer instead, the one-buffer
    /// chain `{ w = call(…, w); w }` the body tail takes (`chain_site_set_shape`): the callee
    /// writes the members where the copy would have put them, and nothing follows the call.
    ///
    /// Only that exact leaf: a call whose LAST argument is its hidden `__retbuf` and whose
    /// stored tuple is the one `w` holds.  Anything else answers `false` and keeps the copy —
    /// a call that RETURNS a view of an argument (`returns_borrowed_view`) included, because
    /// what comes back there is not `w`, and a different tuple type, whose members the copy
    /// converts.
    fn deliver_tuple_call_leaf(&mut self, synthetic_d_nr: u32, w: u16, tail: &mut Value) -> bool {
        if self.first_pass {
            return false;
        }
        let Value::Block(b) = tail.unspan() else {
            return false;
        };
        if b.name != "tuple_unbox" || b.operators.len() != 2 {
            return false;
        }
        let Some(Value::Set(_, call)) = b.operators.first().map(Value::unspan) else {
            return false;
        };
        let Value::Call(d, args) = call.unspan() else {
            return false;
        };
        let def = self.data.def(*d);
        let takes_buffer = def
            .attributes()
            .last()
            .is_some_and(|a| a.hidden && a.label() == "__retbuf")
            && args.len() == def.attributes().len();
        if !takes_buffer
            || def.returns_borrowed_view()
            || !matches!(def.returned().base(), Type::Reference(td, _) if *td == synthetic_d_nr)
        {
            return false;
        }
        let (d, mut args) = (*d, args.clone());
        *args.last_mut().expect("a buffer argument") = Value::Var(w);
        *tail = crate::data::v_block(
            vec![crate::data::v_set(w, Value::Call(d, args)), Value::Var(w)],
            Type::Reference(synthetic_d_nr, Deps::frame1(w)),
            "one_buffer_chain",
        );
        true
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn rewrite_tail_tuple_with_work_ref(
        &mut self,
        synthetic_d_nr: u32,
        known_type: u16,
        w: u16,
        tail: &mut Value,
    ) {
        // Before the walk: the leaf is itself a block, which the `Block` arm would enter.
        if self.deliver_tuple_call_leaf(synthetic_d_nr, w, tail) {
            return;
        }
        match tail {
            Value::Span(b) => {
                self.rewrite_tail_tuple_with_work_ref(synthetic_d_nr, known_type, w, &mut b.1);
                return;
            }
            Value::If(_, then_branch, else_branch) => {
                self.rewrite_tail_tuple_with_work_ref(synthetic_d_nr, known_type, w, then_branch);
                self.rewrite_tail_tuple_with_work_ref(synthetic_d_nr, known_type, w, else_branch);
                return;
            }
            Value::Block(b) => {
                if let Some(last) = b.operators.last_mut() {
                    self.rewrite_tail_tuple_with_work_ref(synthetic_d_nr, known_type, w, last);
                }
                b.result = Type::Reference(synthetic_d_nr, Deps::frame1(w));
                return;
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    self.rewrite_tail_tuple_with_work_ref(synthetic_d_nr, known_type, w, last);
                }
                return;
            }
            _ => {}
        }
        // loft#821 — a leaf that IS a stack tuple but is not written as one.  Reading it
        // element-by-element is what the literal path does too; `emit_tuple_set_ops`
        // stashes the source once and writes each element at the record's own offset.
        // `@FR-C-Tuple` over `@FR-C-Num` — a returned tuple variable whose member changes
        // REPRESENTATION on the way into the declared return (`integer` → `float`) is written
        // member by member below at the VARIABLE's types, which stored an `integer`'s bits into
        // the `float` slot.  It is rewritten into the literal of its converted member reads,
        // which the literal path writes at the declared types.
        if !self.first_pass
            && let Value::Var(v) = tail.unspan()
            && let Type::Tuple(elems) = self.vars.tp(*v).base()
        {
            let v = *v;
            let elems = elems.clone();
            let declared: Vec<Type> = self
                .data
                .def(synthetic_d_nr)
                .attributes()
                .iter()
                .map(|a| a.typedef.clone())
                .collect();
            if declared.len() == elems.len()
                && elems
                    .iter()
                    .zip(&declared)
                    .any(|(s, d)| self.changes_representation(s, d))
            {
                let mut members = Vec::with_capacity(elems.len());
                for (i, (s, d)) in elems.iter().zip(&declared).enumerate() {
                    let mut member = Value::TupleGet(v, i as u16);
                    self.convert(&mut member, s, d);
                    members.push(member);
                }
                *tail = Value::Tuple(members);
            }
        }
        if let Some(elems) = Self::stack_tuple_leaf_in(tail, &self.vars) {
            let src = tail.clone();
            let mut ops = vec![
                crate::data::v_set(w, Value::Null),
                self.cl(
                    "OpDatabase",
                    &[Value::Var(w), Value::Int(i32::from(known_type))],
                ),
            ];
            ops.extend(self.emit_tuple_set_ops(&Value::Var(w), 0, &elems, src));
            ops.push(Value::Var(w));
            *tail = crate::data::v_block(
                ops,
                Type::Reference(synthetic_d_nr, Deps::frame1(w)),
                "synthetic_tuple_return",
            );
            return;
        }
        let elements = match std::mem::replace(tail, Value::Null) {
            Value::Tuple(elems) => elems,
            other => {
                *tail = other;
                return;
            }
        };
        let mut ops: Vec<Value> = Vec::with_capacity(elements.len() + 3);
        ops.push(crate::data::v_set(w, Value::Null));
        ops.push(self.cl(
            "OpDatabase",
            &[Value::Var(w), Value::Int(i32::from(known_type))],
        ));
        for (i, elem) in elements.into_iter().enumerate() {
            // E1 (pre-existing, gate-OFF too): a bare-`null` tuple element must become the
            // field's TYPED null (`OpConvIntFromNull` → the i64 sentinel, etc.), exactly as
            // struct-field construction does. Raw `Value::Null` made native emit `()` into the
            // typed slot → E0308; interp tolerated it. `self.null` peels `Optional` to the base
            // sentinel, so a `τ?` element types correctly too.
            // A `null` for a nullable COLLECTION member is the reserved ABSENT id in the
            // slot, exactly as `H { xs: null }` writes it (loft#917) — `self.null(&ftp)`
            // appends nothing and leaves an EMPTY collection, so `(null, 2)` read back as
            // `[]` and `miss.0 == null` answered false, on both backends (QUALITY-history.md B7t).
            // The null arrives as a bare `Value::Null` from a concrete declaration and as the
            // TYPED null a template gave a `T?` element (`OpNullRefSentinel()`, since the
            // template compiled `T` as a record) from a monomorph — one absence, two
            // spellings, and the slot takes the same id for both.
            let is_null_elem = match elem.unspan() {
                Value::Null => true,
                Value::Call(d, args) if args.is_empty() => {
                    let n = self.data.def(*d).name();
                    n == "OpNullRefSentinel" || (n.starts_with("OpConv") && n.ends_with("FromNull"))
                }
                _ => false,
            };
            if is_null_elem
                && let stored = self.data.attr_type(synthetic_d_nr, i)
                && (matches!(stored.base(), Type::Vector(_, _))
                    || crate::parser::vectors::is_keyed(stored.base()))
                && (matches!(stored, Type::Optional(_))
                    || self.data.attr_nullable(synthetic_d_nr, i))
                && let Some(pos) = crate::data::stored_tuple_offsets_for_def(
                    &self.data,
                    &self.database,
                    synthetic_d_nr,
                    self.data.def(synthetic_d_nr).attributes().len(),
                )
                .and_then(|o| o.get(i).copied())
            {
                let mark = self.mark_collection_absent(&Value::Var(w), i32::from(pos));
                ops.push(mark);
                continue;
            }
            let elem = if matches!(elem.unspan(), Value::Null) {
                let ftp = self.data.attr_type(synthetic_d_nr, i).clone();
                self.null(&ftp)
            } else {
                elem
            };
            // loft#1109 — `set_field_no_check` copies a heap member INTO the record's own
            // storage, so the frame-local backing a tuple literal wraps the member in
            // (`tuple_member_copy`, loft#1102) is a copy this path immediately copies again.
            // Unwrapping to the source leaves exactly one copy and the same semantics: the
            // record still owns its member and the local still cannot alias it.
            let elem = match self.tuple_member_copy_source(&elem) {
                Some(src) => src,
                None => elem,
            };
            // A NULLABLE record member is a TAGGED slot (`__nullable<S>`: discriminant +
            // payload), and a dense `S` written into it by the plain field write lands on
            // the discriminant — presence becomes a data byte, and `(x, 1)` read back as
            // `4294967199` where `x.a` was `7`, on both backends (QUALITY-history.md B7t; the
            // loft#1134 shape, at the tuple return).  The tagged write the element-wise
            // path already uses (`tuple_elem_tag_write`) decides from the STORED type and
            // the member's own spelling, so ask it first and fall back to the field write.
            // The member's spelling is the ELEMENT's own static type, not the slot's: a
            // struct literal in a `S?` position is already lowered to the tagged
            // `__nullable<S>::Some` record (`#NullableSome`), and so is a nullable field
            // read (`#ncc`), and for those the plain copy IS the right write — wrapping one
            // a second time buried the real discriminant one payload deep and `(NvW { nv_n:
            // 7 }, 9)` read `2`, the tag, for `7` (tests 1123/1139 on the corpus census).
            // Only a dense pointer — a `S` or `S?` local, a parameter, a call — needs the tag.
            let tagged = match self.data.attr_type(synthetic_d_nr, i) {
                Type::Enum(syn, true, _) => self.nullable_payload_struct(syn).and_then(|payload| {
                    let in_slot_form =
                        |tp: &Type| matches!(tp.base(), Type::Enum(s, true, _) if *s == syn);
                    let already = match elem.unspan() {
                        Value::Var(v) => in_slot_form(self.vars.tp(*v)),
                        Value::Block(bl) => in_slot_form(&bl.result),
                        Value::Call(d, _) => in_slot_form(self.data.def(*d).returned()),
                        _ => false,
                    };
                    if already {
                        return None;
                    }
                    let spelled = Type::Optional(Box::new(Type::Reference(payload, Deps::none())));
                    let pos = crate::data::stored_tuple_offsets_for_def(
                        &self.data,
                        &self.database,
                        synthetic_d_nr,
                        self.data.def(synthetic_d_nr).attributes().len(),
                    )
                    .and_then(|o| o.get(i).copied())?;
                    self.tuple_elem_tag_write(
                        synthetic_d_nr,
                        i,
                        &Value::Var(w),
                        pos,
                        &spelled,
                        &elem,
                    )
                }),
                _ => None,
            };
            match tagged {
                Some(writes) => ops.extend(writes),
                None => {
                    ops.push(self.set_field_no_check(synthetic_d_nr, i, 0, Value::Var(w), elem));
                }
            }
        }
        ops.push(Value::Var(w));
        *tail = crate::data::v_block(
            ops,
            Type::Reference(synthetic_d_nr, Deps::frame1(w)),
            "synthetic_tuple_return",
        );
    }

    // <operator> ::= '..' ['='] |
    //                '||' | 'or' |
    //                '&&' | 'and' |
    //                '==' | '!=' | '<' | '<=' | '>' | '>=' |
    //                '|' |
    //                '^' |
    //                '&' |
    //                '<<' | '>>' |
    //                '-' | '+' |
    //                '*' | '/' | '%'
    // <operators> ::= <single>  { '.' <field> | '[' <index> ']' } | <operators> <operator> <operators>

    // @F27 — if / else as an expression

    /// Deliver an indirect call THROUGH a `&fn(…)` link.
    ///
    /// `Value::CallRef` names a VARIABLE, and `State::fn_call_ref` reads the 20-byte fn-ref pair
    /// straight out of that variable's slot (`get_var`, behind an `assert!(fn_var >= 20)`).  A
    /// link's slot holds a 12-byte stack reference instead, so naming the link is not something
    /// the call can be taught — the pair has to EXIST at a slot first.
    ///
    /// So the pair is materialised into a temp of plain `fn(…)` type and the call names the
    /// temp.  Reading the link already yields the pair (`OpGetStackFnRef`, loft#1455), which is
    /// why this needs no new primitive.  `@FR-B-Ref-Uniform`: a `&τ` variable is used exactly
    /// like a τ variable, and this is what "exactly like" costs for a call.
    ///
    /// ONE home for both arities.  The zero-argument call and `try_fn_ref_call` each resolve a
    /// fn-ref call in their own place, and a second spelling of this materialisation is how the
    /// two would come to disagree (loft#1455).
    fn call_through_fn_link(
        &mut self,
        v_nr: u16,
        slot_tp: &Type,
        args: Vec<Value>,
        ret: &Type,
    ) -> Value {
        let temp = self.create_unique("__fnlink", slot_tp);
        v_block(
            vec![
                Value::Set(temp, Box::new(Value::Var(v_nr))),
                Value::CallRef(temp, args),
            ],
            ret.clone(),
            "fnlink",
        )
    }

    /// The fn-ref slot a variable names, looking THROUGH a `&` link.
    ///
    /// `@FR-B-Ref-Uniform` — a `&τ` variable is used exactly like a τ variable, so a
    /// `&fn(…)` local names a fn-ref slot and is callable.  Both indirect-call sites ask
    /// through this rather than each peeling for itself.
    pub(crate) fn fn_slot_type(tp: &Type) -> &Type {
        match tp {
            Type::RefVar(inner) => inner.base(),
            other => other.base(),
        }
    }

    /// @PLN25 DN3 fault-op — read a non-zero divisor proof out of a parsed `if` condition.
    /// Returns the var slot proven non-zero in the THEN branch by `if v != 0` (`v` on either
    /// side of a `0` literal). Only `!= 0` narrows (the else of `if v == 0` is a later slice).
    /// @PLN25 DN3 fault-op — read a "divisor `v` is non-zero" proof from an `if` condition, with
    /// the branch it holds in: `v != 0` proves it in the THEN branch (`Some((v, true))`); `v == 0`
    /// proves it in the ELSE branch (`Some((v, false))`) — the common `if b == 0 { … } else { a / b }`
    /// safe-division idiom. Mirrors `narrowing_from_condition`'s then/else convention.
    /// `@FR-E-Truthy-1` — a truthiness position whose subject cannot be absent is CONSTANT.
    ///
    /// `LOFT.md` § Conversions states the language's rule — *"`false` and null are falsy;
    /// an `integer` holding its null, `i64::MIN`, is falsy; every other value is truthy"* — and the formal `(E-Truthy)`
    /// records only the `null` half.  The behaviour is documented and is NOT changing here: the
    /// silence at the call site was the defect, because the shape reads to a programmer as a
    /// test.  What is constant is a HEAP value that cannot be absent: `if v` on a non-optional
    /// `vector` or `text` always runs its THEN branch.
    ///
    /// `warning` rather than `advice` by CLAUDE.md's split — ignoring it can produce a wrong
    /// RESULT, and did: `if !d { return -1; } … a / d` divides by zero because that guard never
    /// fires, which is what reverted the divisor family's truthy arm within the hour of its
    /// being written.
    ///
    /// Quiet on a NULLABLE subject, which is the cell that keeps this honest: `if x` on an
    /// `integer?` is a genuine presence test (measured — an absent one takes the ELSE branch),
    /// and is exactly what `(E-Truthy)` licenses.  Read through `Type::peel_optional`, the
    /// `@FR-N-Shape` home, because a bare `matches!(tp, Type::Optional(_))` is what
    /// `ir_walker_audit.py optional` counts as an OPAQUE site.
    fn warn_constant_condition(
        &mut self,
        tp: &Type,
        code: &Value,
        at: &crate::lexer::Position,
        kw: &str,
    ) {
        // Pass 1 parses every body a second time, so an unguarded report lands twice — measured
        // exactly 2x on every cell before this line existed.
        if self.first_pass || !crate::keys::constant_condition_enabled() {
            return;
        }
        // Two spellings of a vector VALUE reach here typed as something else, and are the same
        // constant (loft#1919, loft#1922): a vector slice, typed as the iterator it is lowered
        // from until `convert_condition` materialises it (`(Slice-Value)`: a FRESH vector),
        // and an untyped `[]`, whose element type is unknown.
        let slice_tp;
        let tp = if Self::is_untyped_empty_literal(code, tp) {
            slice_tp = Type::Vector(Box::new(Type::Unknown(0)), crate::data::Deps::none());
            &slice_tp
        } else if let Type::Iterator(elm, ..) = tp.base()
            && Self::slice_shaped(code)
        {
            slice_tp = Type::Vector(elm.clone(), crate::data::Deps::none());
            &slice_tp
        } else {
            tp
        };
        let (base, nullable) = tp.peel_optional();
        if nullable {
            return;
        }
        // An ALLOW-list of concrete types, not a deny-list of the ones to skip.  The gate is
        // deliberately this way round: a type missing from it costs the LINT, never a false
        // report — the same trade `src/opt/hoist.rs` makes, and the opposite of the
        // drifted mutation deny-lists PERFORMANCE-history.md § P8 records.  Measured why: a deny-list
        // fired on `if got != want` inside the stdlib's own generics, where a comparison on a
        // BOUND type variable types as `AssertValue` rather than `boolean` at parse time — 32
        // false reports on an empty program, and a user generic is the same shape.  A type
        // variable is a `Reference` to its def, so there is no variant to exclude by name.
        // HEAP kinds only, and the exclusion is measured rather than cautious.  A SCALAR's
        // absent value is IN-BAND and reachable from a non-optional declaration — `LOFT.md`
        // § Conversions: *"an `integer` holding its null, `i64::MIN`, is falsy"* — so `if d` on a plain `integer` is a
        // genuine two-state test, not a constant: measured on both backends, an `integer`
        // holding `i64::MIN` takes the ELSE branch.  A heap value has no such in-band value;
        // it is falsy exactly when it is null (`heap-value-as-a-condition.loft`), and a
        // NON-optional one cannot be, so the condition really is constant.
        //
        // The scalar case is not un-linted, it is someone else's: `!x` on a scalar whose
        // declaration gave the sentinel up is `redundant-null-negation`, which reads
        // `IntegerSpec::non_null_reads_null` — the same question asked where the answer is
        // known.  Adding a type list here that re-answered it would be a second decoder.
        //
        // `text` is not on the list: its absence is in band too (`Type::non_null_slot_reads_null`
        // answers yes), so a `text` local, field or argument that `(N-Store)` let a null into
        // takes the ELSE branch of `if t`, and calling that condition constant was false.
        if !matches!(
            base,
            Type::Vector(_, _) | Type::Hash(_, _, _) | Type::Sorted(_, _, _) | Type::Index(_, _, _)
        ) {
            return;
        }
        let shown = match base {
            Type::Vector(elm, _) if elm.is_unknown() => "vector".to_string(),
            _ => base.source_name(&self.data),
        };
        diagnostic_at!(
            self.lexer,
            at,
            Level::Warning,
            code = "constant-condition",
            "a non-null `{shown}` is always true in a `{kw}` condition — a heap value is falsy \
             only when absent, and this one cannot be"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: "compare explicitly — `if d != 0`, `if len(v) > 0`, `if s != \"\"`".to_string(),
            condition: Some(
                "a value of this type has no `false` state, so the branch it guards always runs"
                    .to_string(),
            ),
            edit: None,
            concept: "truthiness",
            concept_ref: "@F12",
        });
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: "for a PRESENCE test the value must be nullable (`d: integer?`)".to_string(),
            condition: Some(
                "`(E-Truthy)` reads an absent value as false, which is the two-state test this \
                 spelling looks like"
                    .to_string(),
            ),
            edit: None,
            concept: "truthiness",
            concept_ref: "@F12",
        });
    }

    pub(crate) fn parse_if(&mut self, code: &mut Value) -> Type {
        // loft#1382 — take statement position from the caller and CLEAR it, so a value-`if`
        // nested inside a statement one (`if c { v = if d { 1 } else { 2 } }`) does not
        // inherit it.  Held across the arms in `arms_of_statement_construct`, which is what
        // the arm-agreement gate reads, and restored at exit so a sibling construct in the
        // same statement is unaffected.  Cleared HERE and not in `parse_if_expecting`,
        // because an `else if` CHAIN recurses through that one and its arms belong to the
        // same statement construct.
        let is_stmt = std::mem::replace(&mut self.stmt_if_pending, false);
        let outer_arms = std::mem::replace(&mut self.arms_of_statement_construct, is_stmt);
        let outer_direct = std::mem::replace(&mut self.in_direct_stmt_if, is_stmt);
        // `@FR-E-Uncomp-Seen` — open the fused-fit window.  This is the one site that knows
        // STATEMENT position, which is what the adjacency rule is about: only an `if` that
        // IS the next statement stands where the preceding store's fit status is still
        // reachable.  `parse_if_expecting` closes it the moment the condition is complete,
        // so a `!place` in the BODY reads the slot exactly as it always did.
        self.fit_in_condition = is_stmt && self.fit_armed.is_some();
        let r = self.parse_if_expecting(code, &Type::Unknown(0));
        self.fit_in_condition = false;
        self.in_direct_stmt_if = outer_direct;
        self.arms_of_statement_construct = outer_arms;
        r
    }

    /// [`parse_if`](Self::parse_if) with the type its THEN arm is expected to answer in:
    /// `Unknown` for an `if` that names its own type — every one an author opens — and the
    /// enclosing then arm's type for an `else if` CHAIN, whose arms are else arms and convert
    /// at their tails exactly as a plain `else` block does (@FR-N-Decl, loft#1380).
    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn parse_if_expecting(&mut self, code: &mut Value, expected: &Type) -> Type {
        let is_direct_stmt_if = std::mem::replace(&mut self.in_direct_stmt_if, false);
        let mut test = Value::Null;
        // loft#986 — the `{` after this condition opens a BLOCK; an empty `{ }` must not
        // read as a struct literal here.
        let outer_head = self.in_control_head;
        self.in_control_head = true;
        let cond_at = self.lexer.peek().position;
        let tp = self.expression(&mut test);
        let cond_fact = std::mem::take(&mut self.operand_fact);
        self.check_subject(&cond_fact, "branching on it"); // @PLN187
        self.in_control_head = outer_head;
        self.warn_constant_condition(&tp, &test, &cond_at, "if");
        // @PLN152 step 5 — the condition is complete, so the fused-fit window closes here:
        // the arms below, and an `else if` chain's own conditions, are past the pair.
        self.fit_in_condition = false;
        self.convert_condition_at(&mut test, &tp, Some(&cond_at));
        let neg_captures = std::mem::take(&mut self.is_neg_captures);
        let mut neg_bindings = std::mem::take(&mut self.is_neg_capture_bindings);
        let neg_pos = self.is_neg_capture_pos.take();
        // `@FR-N-Guard`: the THEN branch reads with what the condition proves where it holds.
        let then_facts = self.assume_condition(&test, true);
        let is_aliases: Vec<(String, Option<u16>)> = std::mem::take(&mut self.is_capture_aliases);
        let is_bindings: Vec<Value> = std::mem::take(&mut self.is_capture_bindings);
        let mut true_code = Value::Null;
        let write_state = self.vars.save_and_clear_write_state();
        self.vars.clear_write_state();
        let mut true_type = self.parse_block("if", &mut true_code, expected);
        // loft#2407, `@FR-Col-Cons` — an untyped `[]` (`Insert([Null])`, typed by an expectation
        // there is none of) takes its element from the other arm: read as unknown, as a `null`
        // arm is, so the `else` is read for its own type and the `[]` built as that vector.
        let true_is_empty_literal = self.block_tail_empty_literal;
        let true_fact = std::mem::take(&mut self.operand_fact); // @PLN187
        let mut false_fact = crate::data::AliasFact::Empty;
        let true_is_null_literal = self.block_tail_null_literal;
        // The then arm IS a null: the literal, or a value typed `null` (a constant).  On pass 1
        // the code cannot say so — see `first_pass_null_arm`.
        let true_is_null = true_is_null_literal || matches!(true_type.base(), Type::Null);
        if !is_bindings.is_empty()
            && let Value::Block(bl) = &mut true_code
        {
            let mut new_ops = is_bindings;
            new_ops.append(&mut bl.operators);
            bl.operators = new_ops;
        }
        for (name, old) in &is_aliases {
            if let Some(old_nr) = old {
                self.vars.set_name(VarName::written(name), *old_nr);
            } else {
                self.vars.remove_name(VarName::written(name));
            }
        }
        // …and the ELSE branch with what it proves where it fails (`if v == null { … } else {
        // v.f }`, `if b == 0 { … } else { a / b }`, `if i >= len(v) { … } else { v[i] }`).
        self.forget_facts(then_facts);
        let else_facts = self.assume_condition(&test, false);
        let mut false_type = Type::Void;
        // Read before the else arm is parsed, as the then arm's is (`peek_literal_null_block`).
        let mut false_is_null_literal = false;
        let mut false_code = Value::Null;
        // What an `else if` CHAIN borrows, when its type is not adopted as `false_type`.
        let mut chain_borrow: Option<Type> = None;
        // @PLN25 DN1: whether there is a REAL user `else`. An if-WITHOUT-else in value position is
        // already an error and synthesises a `null` else for recovery; the DN1 widening below must
        // NOT treat that synthesised null as a nullable branch (it would add a spurious `τ?`).
        let had_else = self.lexer.has_token("else");
        // `(Slice-Value)` — a THEN arm whose value is a vector slice is the fresh vector, owed
        // at every value position (`Parser::slice_shaped` already walks `if` arms).  Left the
        // iterator it is lowered from, it typed the whole `if` as an iterator and the else arm's
        // vector was refused as a generator body's discarded tail (loft#1941).  Only where an
        // else follows: an `if` without one has no value.
        if had_else {
            true_type = self.slice_arm_as_vector(&mut true_code, true_type);
        }
        // Where the else arm starts: a tuple arm pair that does not join is reported there.
        let else_pos = *self.lexer.pos();
        if had_else {
            let mut neg_aliases: Vec<(String, Option<u16>)> = Vec::new();
            for (name, v_nr) in &neg_captures {
                let old = self.name_capture(name, *v_nr);
                neg_aliases.push((name.clone(), old));
            }
            self.vars.restore_write_state(&write_state);
            self.vars.clear_write_state();
            // A bare-`null` THEN arm has no type of its own — it adopts the sibling's,
            // whatever the sibling turns out to be.  Marked BEFORE the sibling is
            // parsed, because parsing it is what makes that type available.
            // loft#1682 — a then arm answering a tuple WITH a `null` member has no type of
            // its own either: the member is the sibling's to name, and the two join
            // element-wise once the sibling is parsed (`join_tuple_arms`).
            let then_tuple_nulls: Option<Type> = if self.tuple_join_open(&true_type) {
                Some(true_type.clone())
            } else {
                None
            };
            // `@FR-C-Never` — a then arm that ends in a halt answers nothing: it takes the
            // sibling's type, as a `null` arm does, and the value behind its halt below.
            if matches!(true_type.base(), Type::Void) && ends_in_halt(&self.data, &true_code) {
                true_type = Type::Never;
            }
            // A then arm that never finishes by a construct of its own — a `match` whose every
            // arm leaves — keeps that construct: it is the arm's code, not a `null` to retype.
            let then_never = matches!(true_type.base(), Type::Never);
            if matches!(true_type, Type::Null | Type::Never)
                || then_tuple_nulls.is_some()
                || true_is_empty_literal
            {
                true_type = Type::Unknown(0);
            }
            if self.lexer.has_token("if") {
                // loft#936 — an `else if` CHAIN is a sibling like any other.  Its
                // result type used to be discarded here, so `if a { null } else if b
                // { null } else { [n] }` left the whole chain typed by its untyped
                // first arm and answered `null` for EVERY input — the value arm was
                // unreachable, on both backends and on released 2026.8.0.  A THEN arm
                // that already names the merged type keeps `false_type` at `Void`
                // exactly as before; nothing downstream reads the chain's type there.
                // @FR-N-Decl — the chain's arms are ELSE arms, and an else arm answers in
                // the then arm's type or is refused, at its own tail, through the same
                // `parse_block` conversion the plain `else` block below takes.  The chain
                // used to be parsed expecting nothing, so its value was never held to the
                // type this expression reports: `if a { 1 } else if b { 2.5 } else { 3 }`
                // into an `integer` read the float's bits as a number, and `if a { p } else
                // if b { p + q } else { q }` put 260 into a `u8` — a local, an argument and
                // a return alike, both backends (loft#1380).  A statement `if` (a `Void`
                // then arm) expects nothing of its chain, as before; a then arm that names
                // no type yet (`null`, a return) adopts the chain's, as before.
                let chain_expected = if matches!(true_type, Type::Void) {
                    Type::Unknown(0)
                } else {
                    self.sibling_arm_expectation(&true_type)
                };
                let mut chain_type = self.parse_if_expecting(&mut false_code, &chain_expected);
                // The same rule for an `else if` chain: its value is the nested `if`.
                if self.mixed_null_spellings(&true_type, &chain_type, false) {
                    self.read_arm_through_tag(&mut true_code, &mut true_type);
                } else if self.mixed_null_spellings(&chain_type, &true_type, true_is_null) {
                    self.read_arm_through_tag(&mut false_code, &mut chain_type);
                }
                if let Some(fit) = self.arm_fits_named_width(&true_type, &false_code, &chain_type) {
                    chain_type = fit;
                }
                false_fact = std::mem::take(&mut self.operand_fact);
                if true_type == Type::Unknown(0) {
                    false_type = chain_type;
                } else {
                    // @FR-C-Var — a chain whose arms are OTHER variants of the then arm's
                    // enum joins to that enum, exactly as the plain else below does; the
                    // inner `if` has already joined its own two arms, so the chain arrives
                    // as the enum or as one sibling variant.
                    let variant_enum = self.variant_parent_enum(&true_type);
                    if let Some(enum_tp) = &variant_enum
                        && self.joins_to_enum(enum_tp, &true_type, &chain_type)
                    {
                        true_type = enum_tp.clone();
                    }
                    // @FR-I-Widen — a chain that joined WIDER than the then arm widens the then
                    // arm to it (loft#1793): `if a { 1 } else if b { 2.5 } else { 3 }` is float.
                    if let Some(joined) = Self::numeric_join(&true_type, &chain_type) {
                        let from = true_type.clone();
                        self.convert_arm_tail(&mut true_code, &from, &joined);
                        true_type = joined;
                    }
                    // loft#978 — the chain's TYPE deliberately stays out of `false_type`
                    // (above), but what it BORROWS is still a value this if-expression can
                    // deliver, so it has to reach the join below.  Without it an
                    // `else if` arm yielding a container view was erased by a plain
                    // `if` arm yielding a fresh record, and the local read as owned.
                    chain_borrow = Some(chain_type);
                }
            } else {
                // @FR-C-Var — an `else` arm is checked against the ENUM, not against its
                // SIBLING.  `types.md (C-Var)` licenses `Reference(S) ⤳ Enum(E)` for
                // `S ∈ variants(E)` and licenses nothing between two variants, so handing
                // the then-arm's type down asked a question the rules do not answer:
                // `if c { E::A { … } } else { E::B { … } }` was refused *"expected A, got B
                // on else"* while `match` — which lowers to this very node — accepted the
                // identical join (loft#1117).  `match` gets this right by expecting
                // `Unknown` per arm; an `if` cannot, because its else arm needs the
                // sibling's type for `null` / `[]` / a bare variant name.  The enum is the
                // type that serves both: it is what the arms actually join to, and it still
                // carries the context those spellings need.
                let variant_enum = self.variant_parent_enum(&true_type);
                false_type = self.parse_block(
                    "else",
                    &mut false_code,
                    &self.sibling_arm_expectation(&true_type),
                );
                false_fact = std::mem::take(&mut self.operand_fact);
                false_is_null_literal = self.block_tail_null_literal;
                // `@FR-L-Null-Which` — a tagged `__nullable<S>` arm joined with a bare `null` leaves
                // its slot HERE: the join is a value, and a value of `S?` outside a slot is the
                // pointer, `nullref` for absence.  Left in the slot's spelling, the `null` arm
                // answered the pointer sentinel into a join typed as the slot, and the consumer
                // projected the payload past a tag it never tested: `if k == 0 { h.a } else {
                // null }` with `h.a` absent answered a default record (`n == 0`), on every backend.
                // Two slot arms keep the slot's spelling and are read once at the consumer.
                if self.mixed_null_spellings(&true_type, &false_type, false_is_null_literal) {
                    self.read_arm_through_tag(&mut true_code, &mut true_type);
                } else if self.mixed_null_spellings(&false_type, &true_type, true_is_null) {
                    self.read_arm_through_tag(&mut false_code, &mut false_type);
                }
                // loft#2545 — an empty literal `[]` beside a then arm of no type yet (on pass 1 a
                // forward callee) names no type either: it answers `Unknown`, as the same `[]`
                // does as a THEN arm (`true_is_empty_literal`).  Parsed against `Unknown` it came
                // back `void`, the `if` adopted it, and `m = if … { mk(t) } else { [] }` bound
                // `m` as void on pass 1 — then refused its vector on pass 2.
                if self.block_tail_empty_literal
                    && true_type == Type::Unknown(0)
                    && false_type == Type::Void
                {
                    false_type = Type::Unknown(0);
                }
                // loft#2066 — a NAMED-width sibling expects nothing of this arm
                // (`arm_expectation`), so a bare `null` here takes the sibling's typed null, as
                // it did when the sibling was its expectation: native reads an untyped one as 0.
                // A nullable sibling is expected as `integer?` already, so it needs nothing here.
                let named_width = !matches!(true_type, Type::Optional(_))
                    && matches!(true_type.base(), Type::Integer(sp) if sp.forced_size.is_some());
                if false_is_null_literal
                    && named_width
                    && let Value::Block(bl) = &mut false_code
                    && let Some(last) = bl.operators.last_mut()
                {
                    *last = self.null_value(&true_type);
                    bl.result = true_type.clone();
                    false_type = true_type.clone();
                }
                if let Some(fit) = self.arm_fits_named_width(&true_type, &false_code, &false_type) {
                    false_type = fit;
                }
                // loft#1540 — two functions join to the parameters BOTH declare `const`: the
                // value is whichever arm ran, so the expression promises no more than either.
                if let (Some(tc), Some(fc)) =
                    (true_type.function_consts(), false_type.function_consts())
                    && tc.common(fc) != tc
                {
                    true_type = true_type.with_function_consts(tc.common(fc));
                }
                // @FR-C-Var — two DIFFERENT variants of one enum join to the ENUM, and
                // that is this expression's type.  `parse_block` accepted the sibling arm
                // and kept its own type (see its `arm_joins_to_enum` carve-out); deciding
                // the join is this site's half, because only here are both arms in hand.
                //
                // The widening is what keeps the acceptance sound.  Left at the then-arm's
                // variant, `v: A = if c { E::A { … } } else { E::B { … } }` would be
                // accepted and a slot declared as one variant would hold another, read at
                // this variant's offsets (loft#980's class).  Two arms of the SAME variant
                // widen nothing, so a variant-typed destination stays legal for them.
                if let Some(enum_tp) = &variant_enum
                    && self.joins_to_enum(enum_tp, &true_type, &false_type)
                {
                    true_type = enum_tp.clone();
                }
                // ...and when the arms really are two DIFFERENT variants, the join is the
                // ENUM, so that is this expression's type.  Keeping the then-arm's variant
                // would let `v: A = if c { E::A { … } } else { E::B { … } }` through — a
                // slot declared as one variant holding another, whose fields are read at
                // this variant's offsets (loft#980's class).  `(C-Var)` converts the enum
                // to nothing narrower, so the declaration is refused where it belongs.
                //
                // Two arms of the SAME variant keep that variant: nothing was widened, and
                // a `v: A` destination stays legal for them.
                if let Some(enum_tp) = &variant_enum
                    && self.joins_to_enum(enum_tp, &true_type, &false_type)
                {
                    true_type = enum_tp.clone();
                }
                // @FR-I-Widen — an else arm WIDER than the then arm (`block_result` kept its
                // own type) makes the join that wider type, and the then arm converts to it
                // exactly as an else arm converts to a wider then arm (loft#1793).
                if let Some(joined) = Self::numeric_join(&true_type, &false_type) {
                    let from = true_type.clone();
                    self.convert_arm_tail(&mut true_code, &from, &joined);
                    true_type = joined;
                }
            }
            if true_type == Type::Unknown(0)
                && true_is_null
                && then_tuple_nulls.is_none()
                && matches!(false_type, Type::Never)
            {
                // `@FR-C-Never`, loft#2341 — an else that never finishes gives the then arm's
                // `null` nothing to adopt: the join is `null` (`merge_dependencies` defers to
                // it), and the `null` keeps its own type for the conversion that types it.
                // Adopting the else's `never` typed the whole `if` as never finishing, so no
                // conversion reached the null and the arm pushed nothing.
                true_type = Type::Null;
            } else if true_type == Type::Unknown(0) {
                if let Some(orig) = &then_tuple_nulls {
                    // loft#1682 — both tails take the element-wise join.  A pair that does not
                    // join is REFUSED here, as the plain else arm is: the tail conversion below
                    // only answers whether it converted and reports nothing, so leaving it to
                    // that read `(Tri {…}, 2)` at `(Circle, integer)`'s offsets in silence.  The
                    // sibling's type is kept for recovery.
                    let joined = if let Some(j) = self.join_tuple_arms(orig, &false_type) {
                        j
                    } else {
                        if !self.first_pass
                            && !matches!(
                                false_type.base(),
                                Type::Void | Type::Never | Type::Null | Type::Unknown(_)
                            )
                        {
                            let want = orig.source_name(&self.data);
                            let have = false_type.source_name(&self.data);
                            diagnostic_at!(
                                self.lexer,
                                &else_pos,
                                Level::Error,
                                "expected {want}, got {have} on else"
                            );
                        }
                        false_type.clone()
                    };
                    self.convert_arm_tail(&mut true_code, orig, &joined);
                    let false_orig = false_type.clone();
                    self.convert_arm_tail(&mut false_code, &false_orig, &joined);
                    false_type = joined;
                } else if let Value::Block(bl) = &mut true_code
                    // The empty arm a capture list took the place of (`never`) holds nothing
                    // to give the sibling's type.
                    && !bl.operators.is_empty()
                {
                    let p = bl.operators.len() - 1;
                    // A then arm of no type yet is a `null`, or on pass 1 an expression pass 1
                    // cannot type (`first_pass_null_arm`): only the null takes the sibling's null.
                    if then_never
                        || bl
                            .operators
                            .last()
                            .is_some_and(|o| ends_in_halt(&self.data, o))
                    {
                        // `@FR-C-Never` — the halt stays, the sibling's null goes behind it.
                        bl.operators.push(self.null_value(&false_type));
                    } else if true_is_empty_literal
                        && matches!(false_type.base(), Type::Vector(_, _))
                    {
                        bl.operators[p] = self.empty_vector_value(&false_type);
                    } else if !is_block_divergent(&bl.operators)
                        && (true_is_null || !self.first_pass)
                    {
                        // loft#936 — `null_value`, not `null`: the arm's null travels
                        // to the merge on the eval stack, so a COLLECTION arm needs the
                        // DbRef sentinel.  `null`'s catch-all answers a bare
                        // `Value::Null`, which pushes nothing, and the join then read an
                        // uninitialised 12-byte slot as a live reference.
                        let typed = self.null_value(&false_type);
                        if !matches!(bl.operators[p].unspan(), Value::Null)
                            && yields_only_null(&self.data, &bl.operators[p])
                        {
                            // An arm of no type that is no `null` literal — a nested `match`
                            // whose paths answer null or return — keeps its code.
                            bl.operators.push(typed);
                        } else {
                            bl.operators[p] = typed;
                        }
                    }
                    bl.result = false_type.clone();
                }
                true_type = false_type.clone();
            }
            if !neg_bindings.is_empty() {
                if let Value::Block(bl) = &mut false_code {
                    neg_bindings.append(&mut bl.operators);
                    bl.operators = neg_bindings;
                } else {
                    neg_bindings.push(false_code);
                    false_code = v_block(neg_bindings, false_type.clone(), "else_is_not");
                }
            }
            for (name, old) in neg_aliases.into_iter().rev() {
                if let Some(old_nr) = old {
                    self.vars.set_name(VarName::written(&name), old_nr);
                } else {
                    self.vars.remove_name(VarName::written(&name));
                }
            }
        } else {
            self.vars.restore_write_state(&write_state);
            if !neg_captures.is_empty() {
                let diverges = matches!(&true_code, Value::Block(bl)
                    if guard_cannot_fall_through(&self.data, &bl.operators))
                    || matches!(true_type.base(), Type::Never);
                if is_direct_stmt_if && diverges {
                    self.pending_guard_captures = Some((neg_captures, neg_bindings));
                } else if !self.first_pass {
                    let names: Vec<&str> = neg_captures.iter().map(|(n, _)| n.as_str()).collect();
                    let msg = crate::diagnostics::diagnostic_format(
                        Level::Error,
                        format_args!(
                            "field capture `{{ {} }}` on `is not` requires an `else` branch or a \
                             diverging body (`return`, `break`, `continue`, or `panic`)",
                            names.join(", ")
                        ),
                    );
                    if let Some(p) = neg_pos {
                        self.lexer.pos_diagnostic(Level::Error, &p, &msg);
                    } else {
                        diagnostic!(self.lexer, Level::Error, "{msg}");
                    }
                }
            }
            if !matches!(true_type, Type::Void | Type::Never) {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "If-expression produces a value but has no else clause; add an else branch or make the body a statement"
                    );
                }
                false_code = v_block(vec![self.null_value(&true_type)], true_type.clone(), "else");
            }
        }
        self.vars.restore_write_state(&write_state);
        // Both branches parsed: the proof holds only inside the if/else, not after it.
        self.forget_facts(else_facts);
        // @PLN25 DN1: a branch that yields a bare `null` makes the if-expression NULLABLE — its
        // result widens to `Optional(τ)` where τ is the non-null SCALAR sibling's type. The bare
        // null is otherwise coerced to the sibling's typed-null sentinel and the if types as a
        // plain `τ`, hiding the nullability; widening here lets the existing DN3 `(N-Store)` force
        // the caller to declare `τ?` or discharge. Only fires when exactly one branch yields null
        // and the other is a non-null scalar (heap types stay nullable; both-null stays as-is).
        let mut result_tp = merge_dependencies(&true_type, &false_type);
        // `@FR-I-Join` — the two arms' integer ranges join to their union.
        if let Some(union) = self.integer_arm_union(&true_type, &false_type) {
            // An arm held in 32 bits cannot carry a union past i32 (`arm_held_below`).
            if self.arm_held_below(&true_type, &union) {
                let from = true_type.clone();
                self.convert_arm_tail(&mut true_code, &from, &union);
                true_type = union.clone();
            }
            if self.arm_held_below(&false_type, &union) {
                let from = false_type.clone();
                self.convert_arm_tail(&mut false_code, &from, &union);
                false_type = union.clone();
            }
            result_tp = union;
        }
        // ...and so does an `else if` CHAIN, which is an arm too (loft#2066): its arms are
        // parsed expecting the full `integer` (`arm_expectation`), so its range has to reach
        // the join, or a declared destination checks only the then arm's.
        if let Some(chain) = &chain_borrow
            && let Some(union) = self.integer_arm_union(&result_tp, chain)
        {
            // The chain's own arms widened inside it; the then arm widens here.
            if self.arm_held_below(&true_type, &union) {
                let from = true_type.clone();
                self.convert_arm_tail(&mut true_code, &from, &union);
                true_type = union.clone();
            }
            result_tp = union;
        }
        if let Some(chain) = &chain_borrow {
            result_tp = result_tp.joined_deps(chain);
        }
        // loft#1103 — `(N-Join)`: the join is OPTIONAL iff SOME arm is.  `merge_dependencies`
        // takes the THEN arm's shape and merges only the deps, so a nullable arm on the other
        // side was joined away: `x: integer = if c { 1 } else { maybe(k) }` typed the join
        // `integer`, the destination's `(N-Store)` teeth had nothing to bite, and a declared
        // non-null slot held null with no diagnostic on either backend — including `u8`, where
        // `(N-Store)` is a hard ERROR precisely because the null collides with a real value.
        //
        // The `null` LITERAL in the same position was always caught, by the DN1 walkers just
        // below: they match the `OpConv*FromNull` node the literal lowers to.  A nullable-TYPED
        // value produces no null-shaped node at all, so nothing asked about it — one notion, two
        // spellings, one of them looked for.  This asks the TYPE, which is the spelling-free
        // form of the same question, and it runs BEFORE the DN1 block so neither double-wraps.
        //
        // Widening here rather than at the arm keeps `(N-Decl)` / `(N-Store)` as the things that
        // REPORT: the destination compares its declaration against an honest join and speaks for
        // itself, so every store site — a declared local, a field, a return — is covered by the
        // teeth it already had, and a `τ?` destination stays legal and silent.
        //
        // An `else if` CHAIN counts as an arm here, because it IS one — loft#936's words, and
        // its type reaches this point in `chain_borrow` rather than in `false_type` (the chain
        // deliberately keeps its SHAPE out of the join; only what it borrows was being read).
        // Left out, `if a { 1 } else if b { 2 } else { maybe(k) }` and every `match` with more
        // than two arms stayed silent, since a `match` lowers to exactly this nesting.
        if had_else
            && crate::keys::pln25_dn1_enabled()
            && !matches!(result_tp, Type::Optional(_))
            && (matches!(true_type, Type::Optional(_))
                || matches!(false_type, Type::Optional(_))
                || chain_borrow
                    .as_ref()
                    .is_some_and(|c| matches!(c, Type::Optional(_))))
        {
            result_tp = Type::optional(result_tp);
        }
        if had_else && crate::keys::pln25_dn1_enabled() && !matches!(result_tp, Type::Optional(_)) {
            let t_null = self.branch_yields_null(&true_code)
                || Self::first_pass_null_arm(self.first_pass, true_is_null);
            let f_null = self.branch_yields_null(&false_code)
                || Self::first_pass_null_arm(self.first_pass, false_is_null_literal);
            if t_null != f_null {
                let other = if t_null { &false_type } else { &true_type };
                if Self::is_non_null_scalar(other) {
                    result_tp = Type::optional(other.clone());
                }
            }
            // A struct, collection or enum sibling: the arm written `{ null }`, read from the
            // source before the arm was parsed (`peek_literal_null_block`).
            let (t_lit, f_lit) = (true_is_null_literal, false_is_null_literal);
            if !matches!(result_tp, Type::Optional(_)) && t_lit != f_lit {
                let other = if t_lit { &false_type } else { &true_type };
                if !Self::is_non_null_scalar(other) && Self::null_arm_widens(other) {
                    result_tp = Type::optional(other.clone());
                }
            }
        }
        *code = v_if(test, true_code, false_code);
        // @PLN187 — an `if` that yields a value carries what its branches yield.
        if had_else && !matches!(result_tp.base(), Type::Void | Type::Never) {
            self.settle_join(&[true_fact, false_fact]);
        } else if self.abstract_on() {
            self.produced = Some(crate::data::AliasFact::Plain);
        }
        self.operand_fact = self.produced.clone().unwrap_or_default();
        // loft#1019 — an arm that OWNS what it yields needs a home in this frame when
        // the merged type is a view (`Parser::own_joined_call_arms`).
        self.own_joined_call_arms(code, &result_tp);
        result_tp
    }

    pub(crate) fn for_type(&mut self, in_type: &Type) -> Type {
        // unwrap &vector<T> so the element type resolves correctly.
        if let Type::RefVar(inner) = in_type {
            return self.for_type(inner);
        }
        // …and peel `τ?` for the same reason (@PLN25's dn1 audit named this site and
        // prescribed exactly this: *"`for x in nullable` misses Text/Integer arms"*).
        //
        // The ELEMENT type of a nullable collection is its element type; the `?` is a fact
        // about the collection, not about what it holds.  Left unpeeled, every arm below
        // missed and the fall-through reported *"Unknown in expression type vector<T>?"* —
        // a second error for one mistake, and the unhelpful one of the two, since
        // `Parser::iterator` already refuses the loop by naming the `?` and the discharge
        // that clears it.  Peeling does not make the loop legal: there is no `τ? ⤳ τ`
        // ([types.md](../../doc/claude/formal/types.md) N-Coal / N-Default), so the refusal
        // still stands — it just stands alone.
        if let Type::Optional(inner) = in_type {
            return self.for_type(inner);
        }
        if let Type::Vector(t_nr, dep) = &in_type {
            // A struct-enum element stays the ENUM for the loop variable, as an index read
            // (`x = v[i]`) and a `vector<E?>` loop variable keep it.  Not `Reference(E)` for a
            // hand-written enum: that record spelling of the same value is one the null tests,
            // the `E?` parameter and the variant join of a `??` default do not recognise, so
            // `for e in v` would refuse `f(e)` into an `E?` parameter and `e ?? Variant {…}`,
            // and read an absent element as present.  Variant field
            // access, narrowing, captures, `match` and writes through the variable answer
            // the same in either spelling.
            let mut t = *t_nr.clone();
            // P189b: vector elements that are tuples live as inline bytes
            // in the vector record.  Iteration yields a 12-byte DbRef
            // pointing at those bytes; treat the loop var as a reference
            // to the synthetic `__tuple<...>` struct so per-element loads
            // happen through `OpVarRef` + `OpGet*(offset)` rather than the
            // stack-tuple `OpTupleGet` which would read DbRef bytes as
            // garbage integers.  parse_part recognises the def-name prefix
            // `__tuple<` and routes `.0` / `.1` to TupleGet IR.
            if let Type::Tuple(ref elems) = t {
                let elems_clone = elems.clone();
                let tuple_d = self.data.tuple_def(&mut self.lexer, &elems_clone);
                // No record while a member is a forward stub (pass 1): the bare tuple stays,
                // and pass 2 — with the member declared — builds the reference.
                if tuple_d != u32::MAX {
                    t = Type::Reference(tuple_d, Deps::none());
                }
            }
            for d in dep {
                t = t.depending(*d);
            }
            t
        } else if let Type::Sorted(dnr, _, dep)
        | Type::Index(dnr, _, dep)
        | Type::Hash(dnr, _, dep)
        | Type::Radix(dnr, _, dep)
        | Type::Trie(dnr, _, dep) = &in_type
        {
            // C60 path 2c piece 2: hash iteration yields `reference<T>`,
            // same shape as Sorted/Index.  This is the parser-side
            // prerequisite before fill_iter (src/parser/fields.rs:599)
            // can flip the hash arm to `on = 4`.  Without this, for-loop
            // body parsing sees `e` as Type::Null and field access on
            // `e.name` fails with "Unknown type null".
            //
            // @PLN25 E2 — a synth `__nullable<S>` element keeps `Enum(.., true)`
            // so the loop body's field access unwraps through `Some` (mirrors
            // the Vector arm above and the `index_type` lookup path); without
            // it `e.field` errors "Unknown field __nullable<S>.field" because
            // the enum itself carries no payload field.  Inert gate-off (no
            // keyed element type is ever a `__nullable<` enum).
            if self.data.def(*dnr).name.starts_with("__nullable<") {
                Type::Enum(*dnr, true, dep.clone())
            } else {
                Type::Reference(*dnr, dep.clone())
            }
        } else if let Type::Iterator(i_tp, ..) = &in_type {
            if **i_tp == Type::Null {
                self.count_type()
            } else {
                *i_tp.clone()
            }
        } else if let Type::Text(_) = in_type {
            Type::Character
        } else if let Type::Reference(_, _) | Type::Integer(_) | Type::Enum(_, true, _) = in_type {
            // I13: check for custom iterator protocol before falling back.
            let next_d_nr =
                self.data
                    .find_fn(u16::MAX, &crate::data::Data::op_key("next"), in_type);
            // Only an `operator next` drives `for` (`@FR-Op-Mark`); the refusal is the
            // iteration's (`parse_for_iter_setup`).
            if next_d_nr != u32::MAX && self.data.def(next_d_nr).operator_form() {
                let item = self.data.def(next_d_nr).returned().clone();
                // @PLN102 D1 — `next(self) -> Item?` uses null as the iteration TERMINATOR: the
                // loop stops the moment `next` yields null, so the body only ever binds a present
                // value. Type the loop variable as the non-null `Item`, not `Item?` — otherwise
                // N-Prop would spuriously nullify `sum += x` on a value that is never null here.
                // The null-check that ends the loop is structural (`parse_for_iter_setup`), so
                // peeling the marker does not disturb termination.
                //
                // loft#2850 — `next`'s declared deps are ATTRIBUTE indices of `next` (a heap
                // item names its hidden buffer); read in this frame they named whichever local
                // held that number.  The loop variable is typed before the step call exists, so
                // it takes no deps here: the bind from that call says what the item borrows.
                let item = match item {
                    Type::Optional(inner) => *inner,
                    other => other,
                };
                return if item.carries_deps() {
                    item.without_deps()
                } else {
                    item
                };
            }
            in_type.clone()
        } else if !self.first_pass {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Unknown in expression type {}",
                in_type.source_name(&self.data)
            );
            Type::Null
        } else {
            // First pass, iterable type not yet resolved — a forward or
            // cross-package reference whose definition registers later in the
            // recursion (#375: a dependency imported at a high source number is
            // parsed AFTER the importing package on pass 1).  Return Unknown,
            // not Null, so downstream field/method access on the loop variable
            // routes through the existing `Type::Unknown` defer-guard in
            // `field()` and DEFERS to pass 2, instead of hard-erroring
            // "Unknown type null" — which would abort pass 1 before the
            // dependency's definitions are registered, leaving pass 2 (which
            // would resolve cleanly) unreachable.
            Type::Unknown(0)
        }
    }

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
            // @P330: a tuple local must NOT hoist to a parameter — call sites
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
    /// slot from the wrong offset — loft#717's fault line, reached by a second
    /// route (loft#1113).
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
    /// corrupt `DbRef` rather than a diagnostic.  Minting happens on BOTH passes so the
    /// work-variable numbering does not shift across the pass boundary;
    /// [`Self::push_fnref_text_buffers`] builds the argument blocks on pass 2.
    pub(crate) fn fnref_text_buffer_vars(&mut self, params: usize, ret: &Type) -> Vec<u16> {
        (0..self.data.fnref_text_buffers(params, ret))
            .map(|_| self.vars.work_text(&mut self.lexer))
            .collect()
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
    fn lambda_text_buffer_var(&self) -> Option<u16> {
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
                        // SkipTupleLocal (@P330): the dep drops on purpose — the
                        // return type loses this local, which lets scopes'
                        // B5-L3 single-text branch deep-copy the tail into a
                        // `__ret_N` temp before the local frees (the @P329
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
                        // @P387 zero-cost: mark the work-buffer HIDDEN so it rides the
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
            // buffer) — giving them one (the reverted @P387 option A) broke par
            // workers (#273) and the markdown viewer, because not every call site
            // injects the buffer.  Zero-cost @P387: the fn-ref dispatch no longer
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
                // @P387 zero-cost: hidden like the text_return buffer above, so the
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
    /// missing branch and orphaned one `String` per call (loft#1026).
    ///
    /// Closes the BOUND/discarded cases (only the monomorph needs promoting); a
    /// RETURNED monomorph result (`run() -> text { first(nums) }`) also needs the
    /// caller to promote, which the def_nr backward-ref gate blocks (monomorph
    /// minted after the caller) — that half awaits the forward-ref pre-pass.
    /// @PLN104 — after pass 2, flag every user text-returning fn that returns `Owned`
    /// text (`use_analysis::return_ownership`) WITHOUT a hidden `&text` retbuf — the
    /// owned-by-value shape the interpreter orphans (loft-lang/loft#568). Flagged defs
    /// go into `force_tret`, which drives `targeted_tret_promotion` to re-lower them with
    /// a `&text` retbuf (`do_tret_bind` + the `a==v` renumber in `block_result`) IN PLACE
    /// and patch their callers. DEFAULT-ON — opt OUT with `LOFT_NO_TRET_FIX` (a debug escape
    /// hatch that restores the leak). `LOFT_TRET_REPORT` additionally prints each flagged
    /// def. When testing the flag directly, set `LOFT_NO_CACHE=1` (the whole-program cache
    /// is content-keyed and ignores env flags). See
    /// `doc/claude/plans/104-tret-promotion/targeted-promotion-design.md`.
    pub(crate) fn report_tret_promotions(&mut self) {
        let report = crate::env_once!(std::env::var_os("LOFT_TRET_REPORT").is_some());
        // The #568 leak fix is on by default; LOFT_NO_TRET_FIX is a debug escape hatch.
        let fix = crate::env_once!(std::env::var_os("LOFT_NO_TRET_FIX").is_none());
        if !report && !fix {
            return;
        }
        let _own_memo = crate::use_analysis::ownership_memo_scope(&self.data);
        let mut flagged: Vec<u32> = Vec::new();
        for d in 0..self.data.definitions() {
            crate::data::checkpoint_def("parse/tret-promotion", &self.data, d);
            let def = self.data.def(d);
            // The reader's own definitions: the program's source under `parse`, and under a
            // session's `parse_str` (the REPL, the live-reload shadow, the test harness) the
            // stdlib's id on a file that is not the stdlib.  Asked by FILE there, because the
            // id cannot tell the two apart, and the shadow must promote exactly what the
            // running program promoted (@PLN162 step 14).  A session's eval is never promoted.
            let owned = def.source == crate::data::MAIN_SOURCE
                || (def.source == crate::data::STD_SOURCE
                    && !crate::file_access::is_stdlib_source(def.position.file.as_str()));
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

    /// `parse_block`'s `do_if_acc` gate, asked about a MONOMORPH.
    ///
    /// Both halves matter and both come from the parse-time site.  The tail must be a
    /// value-yielding `if`/`match` over text (`if_tail_yields_text` — a guard arm that
    /// `return`s or yields `null` is excluded, so the missing-return diagnostic still
    /// fires).  And the nullability test reads the DECLARED RETURN, not the tail
    /// (loft#741): performing the per-arm store for a nullable tail into a non-null
    /// return is the nullable-into-non-null store `(N-Store)` exists to report, so it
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
    /// signature over a bare-tuple body: garbage on the interpreter, E0308 on native), which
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
            &mut self.data.definitions[d_nr as usize].variables,
        );
        self.context = d_nr;
        let mut code =
            std::mem::replace(&mut self.data.definitions[d_nr as usize].code, Value::Null);
        if let Value::Block(bl) = &mut code
            && bl
                .operators
                .iter()
                .any(|op| Self::yields_stack_tuple(op, &self.vars, true))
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
        self.data.definitions[d_nr as usize].code = code;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.definitions[d_nr as usize].variables,
        );
        self.context = saved_ctx;
    }
    /// Does `v` yield a STACK tuple — a tuple literal, a local of tuple type, or a
    /// branch/block whose tail does — where `tail` says the value is in tail position (so a
    /// bare leaf counts) rather than a statement (where only a `return` counts)?
    pub(crate) fn yields_stack_tuple(
        v: &Value,
        vars: &crate::variables::Function,
        tail: bool,
    ) -> bool {
        match v.unspan() {
            Value::Return(inner) => Self::yields_stack_tuple(inner, vars, true),
            Value::Tuple(_) => tail,
            // A local of tuple type, and a CALL answering a stack tuple — a callback
            // `f: fn(T) -> U` at a pure-value tuple keeps the bare tuple ABI, so `-> U { f(x) }`
            // hands one up where the instance returns the record.
            Value::Var(_) | Value::CallRef(..) => {
                tail && Self::stack_tuple_leaf_in(v, vars).is_some()
            }
            Value::If(_, t, e) => {
                Self::yields_stack_tuple(t, vars, tail) || Self::yields_stack_tuple(e, vars, tail)
            }
            Value::Block(b) | Value::Loop(b) => {
                let n = b.operators.len();
                b.operators
                    .iter()
                    .enumerate()
                    .any(|(i, op)| Self::yields_stack_tuple(op, vars, tail && i + 1 == n))
            }
            Value::Insert(ops) => {
                let n = ops.len();
                ops.iter()
                    .enumerate()
                    .any(|(i, op)| Self::yields_stack_tuple(op, vars, tail && i + 1 == n))
            }
            _ => false,
        }
    }
    /// The member types of a LEAF that is a stack tuple without being written as one: a local
    /// of tuple type, or a fn-ref call whose function type answers a stack tuple.  `None` for
    /// anything else, a tuple literal included (the literal path writes it member by member).
    fn stack_tuple_leaf_in(v: &Value, vars: &crate::variables::Function) -> Option<Vec<Type>> {
        let tp = match v.unspan() {
            Value::Var(x) if (*x as usize) < vars.count() as usize => vars.tp(*x).clone(),
            Value::CallRef(f, _) if (*f as usize) < vars.count() as usize => {
                match vars.tp(*f).base() {
                    Type::Function(_, ret, ..) => (**ret).clone(),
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
    /// and a write through the result wrote the argument, on both backends (QUALITY-history.md B7t).
    ///
    /// Two rewrites, both on the substituted body: a `Set(v, Var(u))` whose target the TEMPLATE
    /// typed as the type variable and both sides now type as vectors becomes
    /// `OpReplaceVector(v, u)` — the copy into the store the vector local's null-init allocates
    /// (@FR-B-Copy); and where the return's own summary says the body hands a PARAMETER up
    /// (@FR-O-Oracle, a pure borrow), every such leaf is copied into one fresh local the frame
    /// then returns, so the caller adopts a mint as it does for the concrete twin.  Runs in the
    /// MONOMORPH's frame, like the other two.
    /// loft#1387 / `@FR-F-Ret` — give a MONOMORPH's return tail the per-arm copy the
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
            &mut self.data.definitions[d_nr as usize].variables,
        );
        self.context = d_nr;
        let mut code =
            std::mem::replace(&mut self.data.definitions[d_nr as usize].code, Value::Null);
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
        self.data.definitions[d_nr as usize].code = code;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.definitions[d_nr as usize].variables,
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
        // A SELF call is `(R-TailSelf)`'s to judge — a jump, or the @C155 refusal — and bound
        // into a local it would no longer stand in tail position for either.  And only a branch
        // being BOUND: a function's own return branch is delivered per arm by `ref_return`.
        if *fn_nr == self.context || !self.in_bind_rhs {
            return None;
        }
        let callee = self.data.def(*fn_nr);
        if !callee.is_loft_defined() || !callee.returns_borrowed_view() {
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
        if !matches!(ret.base(), Type::Reference(_, _) | Type::Enum(_, true, _))
            || !ret.depend().is_empty()
        {
            return;
        }
        let saved_ctx = self.context;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.definitions[d_nr as usize].variables,
        );
        self.context = d_nr;
        let mut code =
            std::mem::replace(&mut self.data.definitions[d_nr as usize].code, Value::Null);
        if let Value::Block(bl) = &mut code {
            let n = bl.operators.len();
            for (i, op) in bl.operators.iter_mut().enumerate() {
                self.copy_returned_params(op, &ret, i + 1 == n);
            }
        }
        self.data.definitions[d_nr as usize].code = code;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.definitions[d_nr as usize].variables,
        );
        self.context = saved_ctx;
    }

    /// The walk of [`Self::copy_param_returns_of_fresh_instance`]: each record PARAMETER in
    /// return position — under a `return`, or as the tail when `tail` — becomes a copy into a
    /// fresh local, which is then what the site returns.
    fn copy_returned_params(&mut self, node: &mut Value, ret: &Type, tail: bool) {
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
        let copied = |p: &mut Self, x: Value| {
            let tmp = p.create_unique("__ret_param", ret);
            p.vars.defined(tmp);
            (crate::data::v_set(tmp, x), tmp)
        };
        match node {
            Value::Span(b) => self.copy_returned_params(&mut b.1, ret, tail),
            Value::Return(inner) => {
                if is_param(self, inner) {
                    let x = std::mem::replace(&mut **inner, Value::Null);
                    let (set, tmp) = copied(self, x);
                    *node = Value::Insert(vec![set, Value::Return(Box::new(Value::Var(tmp)))]);
                } else {
                    self.copy_returned_params(inner, ret, true);
                }
            }
            Value::Var(_) if tail && is_param(self, node) => {
                let x = std::mem::replace(node, Value::Null);
                let (set, tmp) = copied(self, x);
                *node = Value::Insert(vec![set, Value::Var(tmp)]);
            }
            Value::If(_, t, e) => {
                self.copy_returned_params(t, ret, tail);
                self.copy_returned_params(e, ret, tail);
            }
            Value::Block(b) => {
                let n = b.operators.len();
                for (i, op) in b.operators.iter_mut().enumerate() {
                    self.copy_returned_params(op, ret, tail && i + 1 == n);
                }
            }
            // A loop's last statement is not the function's value; only a `return` in it is.
            Value::Loop(b) => {
                for op in &mut b.operators {
                    self.copy_returned_params(op, ret, false);
                }
            }
            Value::Insert(ops) => {
                let n = ops.len();
                for (i, op) in ops.iter_mut().enumerate() {
                    self.copy_returned_params(op, ret, tail && i + 1 == n);
                }
            }
            _ => {}
        }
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
        fn walk(
            node: &Value,
            data: &crate::data::Data,
            vars: &crate::variables::Function,
            seen: &mut Leaves,
        ) {
            match node.unspan() {
                Value::If(_, then, els) => {
                    walk(then, data, vars, seen);
                    walk(els, data, vars, seen);
                }
                Value::Block(bl) => {
                    if let Some(last) = bl.operators.last() {
                        walk(last, data, vars, seen);
                    }
                }
                Value::Var(x) if vars.is_argument(*x) => seen.borrowed = true,
                // A local in a leaf owns what it holds: the join's arm owner
                // (`{ __ref = call; __ref }`) holds a call's result.
                Value::Var(_) => seen.minted = true,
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
        walk(tail, &self.data, &self.vars, &mut seen);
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
            &mut self.data.definitions[d_nr as usize].variables,
        );
        self.context = d_nr;
        let mut code =
            std::mem::replace(&mut self.data.definitions[d_nr as usize].code, Value::Null);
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
            let mut declared: Vec<u16> = Vec::new();
            for op in &mut bl.operators {
                self.rewrite_generic_vector_binds(op, &tv_typed, &mut declared);
            }
            // F-Ret: a returned parameter is copied.  Every visible vector parameter a return
            // leaf yields, not only the one a pure borrow names: a JOIN — the argument on one
            // arm, a recursive call on the other (loft#1872) — handed the caller's own vector
            // up on its borrow arm, and the call site's lift then freed the argument through
            // the result.  The concrete twin copies that arm into its return buffer; this is
            // the same copy, into one fresh local every such arm fills.
            let n_attrs = self.data.def(d_nr).attributes().len();
            let mut yielded: Vec<u16> = (0..n_attrs)
                .filter(|&a| !self.data.def(d_nr).attributes()[a].hidden)
                .filter_map(|a| u16::try_from(a).ok())
                .filter(|&a| {
                    (a as usize) < self.vars.count() as usize
                        && self.vars.is_argument(a)
                        && matches!(self.vars.tp(a).base(), Type::Vector(_, _))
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
            let views = self.owned_return_views(d_nr, g_nr, &bl.operators);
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
        self.data.definitions[d_nr as usize].code = code;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.definitions[d_nr as usize].variables,
        );
        self.context = saved_ctx;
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

    fn rewrite_generic_vector_binds(
        &mut self,
        node: &mut Value,
        tv_typed: &dyn Fn(u16, &crate::variables::Function) -> bool,
        declared: &mut Vec<u16>,
    ) {
        match node {
            Value::Span(b) => self.rewrite_generic_vector_binds(&mut b.1, tv_typed, declared),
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
                    for d in self.vars.tp(v).depend() {
                        self.vars.make_independent(v, d);
                    }
                    *node = if first {
                        Value::Insert(vec![crate::data::v_set(v, Value::Null), replace])
                    } else {
                        replace
                    };
                } else {
                    self.rewrite_generic_vector_binds(rhs, tv_typed, declared);
                }
            }
            Value::Block(b) | Value::Loop(b) => {
                for op in &mut b.operators {
                    self.rewrite_generic_vector_binds(op, tv_typed, declared);
                }
            }
            Value::Insert(ops) => {
                for op in ops.iter_mut() {
                    self.rewrite_generic_vector_binds(op, tv_typed, declared);
                }
            }
            Value::If(_, t, e) => {
                self.rewrite_generic_vector_binds(t, tv_typed, declared);
                self.rewrite_generic_vector_binds(e, tv_typed, declared);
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
                        !stores.is_empty() && deps != stores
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

    /// Does the body hand `x` up — as the tail or through a `return`?
    fn yields_var(ops: &[Value], x: u16) -> bool {
        fn leaf(v: &Value, x: u16, tail: bool) -> bool {
            match v.unspan() {
                Value::Return(inner) => leaf(inner, x, true),
                Value::Var(y) => tail && *y == x,
                Value::If(_, t, e) => leaf(t, x, tail) || leaf(e, x, tail),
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
                _ => false,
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
        let copy = self.create_unique("__ret_copy", &owned);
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
        if views {
            let n = ops.len();
            for (i, op) in ops.iter_mut().enumerate() {
                self.copy_returned_views_into(op, copy, &owned, rec_tp, i + 1 == n);
            }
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
        !Self::every_return_leaf_views_one_of_as(
            &self.data,
            ops,
            &params,
            g_nr,
            crate::parser::closures::collection_return_views_whole_binds(ret),
            &self.vars,
        )
    }

    /// Is `v` a projection of a store — not a bare variable, which the copies above take —
    /// in return position?  Its root is a variable: a call's field is a store the call minted.
    fn is_view_leaf(&self, v: &Value) -> bool {
        !matches!(v.unspan(), Value::Var(_))
            && crate::use_analysis::projection_container_var(&self.data, v).is_some()
    }

    /// Does `node` hold a return leaf [`Self::is_view_leaf`] takes?  The tail when `tail`, and
    /// a `return` anywhere; a loop's last statement is not the function's value.
    fn has_view_leaf(&self, node: &Value, tail: bool) -> bool {
        match node.unspan() {
            Value::Return(inner) => self.has_view_leaf(inner, true),
            Value::If(_, t, e) => self.has_view_leaf(t, tail) || self.has_view_leaf(e, tail),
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
            v => tail && self.is_view_leaf(v),
        }
    }

    /// The copy of [`Self::owned_return_views`]: each view leaf becomes a whole copy into
    /// `copy` — `OpReplaceVector` for a vector, `OpReplaceKeyed` for a keyed kind, the ops the
    /// concrete spelling of the same bind emits — followed by `copy`.
    fn copy_returned_views_into(
        &mut self,
        node: &mut Value,
        copy: u16,
        owned: &Type,
        rec_tp: i32,
        tail: bool,
    ) {
        let replace = |p: &mut Self, leaf: Value| -> Option<Value> {
            if matches!(owned.base(), Type::Vector(_, _)) {
                return Some(p.cl(
                    "OpReplaceVector",
                    &[Value::Var(copy), leaf, Value::Int(rec_tp)],
                ));
            }
            let kt = p.keyed_known_type(owned)?;
            Some(p.cl(
                "OpReplaceKeyed",
                &[leaf, Value::Var(copy), Value::Int(i32::from(kt))],
            ))
        };
        if tail && self.is_view_leaf(node) {
            let leaf = std::mem::replace(node, Value::Null);
            match replace(self, leaf.clone()) {
                Some(r) => *node = Value::Insert(vec![r, Value::Var(copy)]),
                None => *node = leaf,
            }
            return;
        }
        match node {
            Value::Span(b) => self.copy_returned_views_into(&mut b.1, copy, owned, rec_tp, tail),
            Value::Return(inner) => {
                if self.is_view_leaf(inner) {
                    let leaf = std::mem::replace(&mut **inner, Value::Null);
                    match replace(self, leaf.clone()) {
                        Some(r) => {
                            *node =
                                Value::Insert(vec![r, Value::Return(Box::new(Value::Var(copy)))]);
                        }
                        None => **inner = leaf,
                    }
                } else {
                    self.copy_returned_views_into(inner, copy, owned, rec_tp, true);
                }
            }
            Value::If(_, t, e) => {
                self.copy_returned_views_into(t, copy, owned, rec_tp, tail);
                self.copy_returned_views_into(e, copy, owned, rec_tp, tail);
            }
            Value::Block(b) => {
                let n = b.operators.len();
                for (i, op) in b.operators.iter_mut().enumerate() {
                    self.copy_returned_views_into(op, copy, owned, rec_tp, tail && i + 1 == n);
                }
                if tail {
                    b.result = owned.clone();
                }
            }
            Value::Loop(b) => {
                for op in &mut b.operators {
                    self.copy_returned_views_into(op, copy, owned, rec_tp, false);
                }
            }
            Value::Insert(ops) => {
                let n = ops.len();
                for (i, op) in ops.iter_mut().enumerate() {
                    self.copy_returned_views_into(op, copy, owned, rec_tp, tail && i + 1 == n);
                }
            }
            _ => {}
        }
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
                    let replace = self.cl(
                        "OpReplaceVector",
                        &[Value::Var(copy), Value::Var(x), Value::Int(rec_tp)],
                    );
                    *node = Value::Insert(vec![replace, Value::Return(Box::new(Value::Var(copy)))]);
                } else {
                    self.copy_returned_var_into(inner, x, copy, rec_tp, true);
                }
            }
            Value::Var(y) if tail && *y == x => {
                let replace = self.cl(
                    "OpReplaceVector",
                    &[Value::Var(copy), Value::Var(x), Value::Int(rec_tp)],
                );
                *node = Value::Insert(vec![replace, Value::Var(copy)]);
            }
            Value::If(_, t, e) => {
                self.copy_returned_var_into(t, x, copy, rec_tp, tail);
                self.copy_returned_var_into(e, x, copy, rec_tp, tail);
            }
            Value::Block(b) | Value::Loop(b) => {
                let n = b.operators.len();
                for (i, op) in b.operators.iter_mut().enumerate() {
                    self.copy_returned_var_into(op, x, copy, rec_tp, tail && i + 1 == n);
                }
                if tail {
                    b.result = Type::Vector(
                        match self.vars.tp(copy).base() {
                            Type::Vector(elm, _) => elm.clone(),
                            other => Box::new(other.clone()),
                        },
                        Deps::none(),
                    );
                }
            }
            Value::Insert(ops) => {
                let n = ops.len();
                for (i, op) in ops.iter_mut().enumerate() {
                    self.copy_returned_var_into(op, x, copy, rec_tp, tail && i + 1 == n);
                }
            }
            _ => {}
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
                && matches!(this.vars.tp(y).base(), Type::Vector(_, _))
        };
        match node {
            Value::Span(b) => self.copy_other_returned_locals(&mut b.1, params, copy, rec_tp, tail),
            Value::Return(inner) => {
                if let Value::Var(y) = inner.unspan()
                    && other(*y, self)
                {
                    let y = *y;
                    let replace = self.cl(
                        "OpReplaceVector",
                        &[Value::Var(copy), Value::Var(y), Value::Int(rec_tp)],
                    );
                    *node = Value::Insert(vec![replace, Value::Return(Box::new(Value::Var(copy)))]);
                } else {
                    self.copy_other_returned_locals(inner, params, copy, rec_tp, true);
                }
            }
            Value::Var(y) if tail && other(*y, self) => {
                let y = *y;
                let replace = self.cl(
                    "OpReplaceVector",
                    &[Value::Var(copy), Value::Var(y), Value::Int(rec_tp)],
                );
                *node = Value::Insert(vec![replace, Value::Var(copy)]);
            }
            Value::If(_, t, e) => {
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
            _ => {}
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
            &mut self.data.definitions[d_nr as usize].variables,
        );
        self.context = d_nr;
        let mut code =
            std::mem::replace(&mut self.data.definitions[d_nr as usize].code, Value::Null);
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
        self.data.definitions[d_nr as usize].code = code;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.definitions[d_nr as usize].variables,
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
            &mut self.data.definitions[d_nr as usize].variables,
        );
        self.context = d_nr;
        let mut code =
            std::mem::replace(&mut self.data.definitions[d_nr as usize].code, Value::Null);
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
                // per call (loft#1026, the loft#568 class).  An `a?` discharge is an
                // `If`, which is why a `-> T` generic reaches this and not the bind above.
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
        self.data.definitions[d_nr as usize].code = code;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.definitions[d_nr as usize].variables,
        );
        self.context = saved_ctx;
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
            &mut self.data.definitions[d_nr as usize].variables,
        );
        self.context = d_nr;
        let mut code =
            std::mem::replace(&mut self.data.definitions[d_nr as usize].code, Value::Null);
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
                    // `.to_string()` on `!` and rejects the whole function with E0282, so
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
        self.data.definitions[d_nr as usize].code = code;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.definitions[d_nr as usize].variables,
        );
        self.context = saved_ctx;
    }

    /// @PLN104 targeted promotion — the entry point, replacing the whole-file third pass.
    /// Phase A promotes each `force_tret` callee IN PLACE (its signature gains the `&text`
    /// retbuf); Phase B then patches each direct caller to push the retbuf arg.  A must run
    /// before B (callers need the promoted signature).  Runs post-pass-2, pre-`scopes::check`,
    /// so the added work-text delivery/frees are woven in by the normal scope pass.
    pub(crate) fn targeted_tret_promotion(&mut self) {
        // v1 SCOPE — promote only the class Phase A/B lower correctly on BOTH backends:
        // an **owned-by-value** text return (the fn-ref-call / built-local #568 tail) on a
        // def that is CALLED directly.  Defer, with a loud log, the classes that need more
        // than a retbuf rebind (see targeted-promotion-design.md § Verification):
        //   - view-of-local / join-of-local: the return ALIASES a frame-local, so the retbuf
        //     must be filled by MATERIALISING the view (deep-copy), which Phase A does not
        //     emit — a bare rebind SIGSEGVs both backends (553 `textslice` returns `ts[0][0]`).
        //   - address-taken defs (used as a fn-ref VALUE `FnRef(d,…)`): promotion changes the
        //     signature, so every fn-pointer to it stops type-checking (native E0308/E0425).
        let mut addr_taken: std::collections::HashSet<u32> = std::collections::HashSet::new();
        for c in 0..self.data.definitions.len() as u32 {
            self.data.def(c).code.walk(&mut |v| {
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
            self.promote_text_return_def(d);
        }
        self.patch_tret_callers();
    }

    /// @PLN104 targeted promotion — Phase B (CALLER): for every def whose code calls a
    /// promoted `force_tret` def, push the retbuf arg at each such `Call` by re-running
    /// `add_defaults` against the now-promoted signature (its `RefVar(Text)` arm builds the
    /// caller-side work-text buffer — mod.rs).  No re-parse: the pass-2 call carries exactly
    /// the declared args (probed), so `add_defaults` appends precisely the one retbuf.
    fn patch_tret_callers(&mut self) {
        let force = self.force_tret.clone();
        if force.is_empty() {
            return;
        }
        for c in 0..self.data.definitions.len() as u32 {
            let calls_promoted = {
                let mut hit = false;
                self.data.def(c).code.walk(&mut |v| {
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
            let saved_ctx = self.context;
            std::mem::swap(
                &mut self.vars,
                &mut self.data.definitions[c as usize].variables,
            );
            self.context = c;
            let before: std::collections::HashSet<u16> =
                self.vars.work_texts().into_iter().collect();
            // The caller was parsed against the UNPROMOTED callee, and storing it reset the
            // pooling counters, so they lag the work names already in `names`.  Sync them
            // ALL first — every retbuf `add_defaults` mints below has to be a FRESH buffer,
            // never an alias of a live buffer in the same call: a stale `__work_N` collides
            // with a format-arg buffer (native E0506/E0499), and a stale `__work_cN` hands
            // the callee the very buffer holding its own argument (loft#671).
            self.vars.sync_work_counters();
            let mut code =
                std::mem::replace(&mut self.data.definitions[c as usize].code, Value::Null);
            self.patch_tret_call(&mut code, &force);
            // `add_defaults` minted the caller-side retbuf as a fresh work-text but did
            // NOT declare it at the caller's top level; without a top-level first-def
            // `scopes::check` scopes it to the arg block and frees it there — before the
            // callee fills it — orphaning the delivered text (loft#568).  Re-parse hoists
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
            self.data.definitions[c as usize].code = code;
            std::mem::swap(
                &mut self.vars,
                &mut self.data.definitions[c as usize].variables,
            );
            self.context = saved_ctx;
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
                        let mut actual = std::mem::take(args);
                        let mut types = vec![Type::Unknown(0); actual.len()];
                        self.add_defaults(d, &mut actual, &mut types);
                        *args = actual;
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
    fn early_text_return_orphans(&self, op: &Value, block: &[Value]) -> bool {
        match op.unspan() {
            Value::Return(inner) => {
                matches!(
                    self.classify_text_return(inner, block),
                    TextReturn::Owned(_) | TextReturn::Borrow(BorrowVia::ForwardArg)
                )
                    // loft#1026 — `if a { return a? }` returns a value-yielding branch, the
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

    fn rewrite_text_returns_into(op: &mut Value, tv: u16) {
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

    /// Walk a return expression to find work-ref variables passed as hidden
    /// Reference arguments to struct-returning calls.  Used by `block_result`
    /// to recover deps that `filter_hidden` stripped from the return type.
    /// Issue #120: without this, the work-ref stays a local and gets freed
    /// before the caller reads the return value.
    /// True iff the callee returns a FOREIGN store it never writes into the
    /// hidden return buffer it was handed — `fn f() -> vector { g() }` where
    /// `g`'s result is delivered by `g` itself (a native builtin, or another
    /// forwarder), not built into `f`'s buffer.  Read off the callee's BODY
    /// (the tail is a `Call` whose own callee exposes no hidden heap buffer
    /// arg for `f`'s value), which is pass-stable.  A callee whose body is
    /// not parsed yet (forward ref, `code == Null`) is assumed to CONSUME —
    /// the common multi-site wrapper case #355 needs.
    pub(super) fn callee_forwards_foreign_store(&self, d_nr: u32) -> bool {
        let def = self.data.def(d_nr);
        if *def.code() == Value::Null {
            return false; // unparsed / native stub — assume it consumes.
        }
        fn tail_forwards(node: &Value, data: &crate::data::Data) -> bool {
            match node.unspan() {
                Value::Call(d, _) => {
                    Parser::collect_hidden_ref_args(node, data).is_empty()
                        && matches!(
                            data.def(*d).returned(),
                            Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
                        )
                }
                Value::Block(bl) => bl.operators.last().is_some_and(|o| tail_forwards(o, data)),
                Value::Insert(ops) => ops.last().is_some_and(|o| tail_forwards(o, data)),
                Value::Return(inner) => tail_forwards(inner, data),
                _ => false,
            }
        }
        tail_forwards(def.code(), &self.data)
    }

    pub(crate) fn collect_hidden_ref_args(val: &Value, data: &crate::data::Data) -> Vec<u16> {
        match val {
            Value::Call(d_nr, args) => {
                let mut result = Vec::new();
                let attrs = data.def(*d_nr).attributes();
                for (i, attr) in attrs.iter().enumerate() {
                    if attr.hidden
                        && matches!(
                            attr.typedef,
                            Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
                        )
                        && let Some(Value::Var(v)) = args.get(i)
                    {
                        result.push(*v);
                    }
                }
                result
            }
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last() {
                    Self::collect_hidden_ref_args(last, data)
                } else {
                    vec![]
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last() {
                    Self::collect_hidden_ref_args(last, data)
                } else {
                    vec![]
                }
            }
            Value::Set(_, inner) => Self::collect_hidden_ref_args(inner, data),
            // P198 convention: the parser wraps most expressions — including a
            // body-tail call — in `Value::Span` for diagnostics.  Unwrap so a
            // `Span(Call(...))` tail is recognised, matching the Block/Insert/
            // Set/If arms.  Without this, a thin wrapper `fn f() -> S { g() }`
            // whose tail is `Span(Call(g, [..., __ref_N]))` recovers no hidden
            // work-ref, `ref_return` never promotes the placeholder to f's
            // hidden return dest, and the local `__ref_N` is freed at f's exit
            // — corrupting the returned struct's store once it is reused (#299).
            Value::Span(b) => Self::collect_hidden_ref_args(&b.1, data),
            Value::If(_, t, f) => {
                let mut r = Self::collect_hidden_ref_args(t, data);
                r.extend(Self::collect_hidden_ref_args(f, data));
                r
            }
            _ => vec![],
        }
    }

    /// #306: true when a ref-typed return value may alias a LOCAL's store —
    /// a transitive dep of `ls` resolves to a variable that is not a function
    /// attribute.  The direct `ls` entries themselves are the NRVO-promotion
    /// candidates (handled by `ref_return`); it is their *deps* that reveal a
    /// borrow.  Such a view dangles the moment the local owner's store is
    /// freed at function exit, so the return value must be materialised.
    /// @PLN85 move-on-block-return — does block body `l` DEFINE variable `v`
    /// (an assignment `Set(v, …)` at statement level, incl. through Span/Line/
    /// Insert wrappers)? True ⇒ `v` is a fresh block-local that dies at block
    /// exit, so a tail viewing it must be materialised (copied) rather than
    /// escaping as a borrow. False ⇒ `v` is defined in an enclosing scope (an
    /// outer local / param returned by the block) — a genuine borrow to keep.
    /// Is `v` BOUND to a branch join (`v = if c { … } else { … }`)?  Ask before renaming a
    /// local onto the caller's return buffer: a local this answers `true` for may not be.
    ///
    /// Enforces @FR-O-Owner / @FR-O-Move.  The rename is sound only where the local's value
    /// is BUILT INTO the buffer, as a literal is.  A join is not: each arm mints its own
    /// backing and the assignment REBINDS the slot (`PutRef`), so the buffer ends up with
    /// no owner and the arm's store is handed back to a caller whose binding does not name
    /// it — two stores with no owner, from one return.  Refusing the rename leaves the
    /// candidate on `Bind`, which keeps the local and copies it into a separate `__retbuf`;
    /// that is the delivery a join written at the function TAIL already takes.
    ///
    /// The question is STRUCTURAL rather than a reading of `deps` because the answer is
    /// needed on pass 1, where the deps are still empty (`vector_db` runs only on pass 2).
    /// The two passes must agree here — the verdict decides whether the function takes a
    /// hidden buffer argument, so a verdict that differed would move the ABI between them.
    /// `match` lowers to nested `If`, so one shape covers both spellings.  (loft#1081,
    /// D-own-8 in `formal/ownership.md`.)
    /// Is the vector local `v` rebound, inside a LOOP or a BRANCH, from a call handed a return
    /// buffer of its own (`v = f(…, __ref_N)`)?  Such a rebind points `v` at that buffer's store
    /// instead of filling `v`'s, and the collapse that hands the call `v` itself fires only for
    /// a rebind on the straight line.  So a local renamed onto the return buffer would answer a
    /// store its caller never handed in, and the caller, freeing only its own buffer, leaks it
    /// (loft#1599).  A literal, a copy and `[]` refill the buffer in place and are not asked.
    fn var_call_rebound_nested(&self, l: &[Value], v: u16) -> bool {
        fn own_buffer(a: &Value, this: &Parser) -> bool {
            let Value::Var(b) = a.unspan() else {
                return false;
            };
            let vector = matches!(this.vars.tp(*b).base(), Type::Vector(_, _));
            vector && this.vars.label(*b).starts_with("__ref_")
        }
        fn walk(op: &Value, v: u16, nested: bool, this: &Parser) -> bool {
            match op.unspan() {
                Value::Set(w, rhs) if *w == v && nested => {
                    let Value::Call(_, args) = rhs.unspan() else {
                        return false;
                    };
                    args.iter().any(|a| own_buffer(a, this))
                }
                Value::Loop(bl) => bl.operators.iter().any(|o| walk(o, v, true, this)),
                Value::If(_, t, f) => walk(t, v, true, this) || walk(f, v, true, this),
                Value::Block(bl) => bl.operators.iter().any(|o| walk(o, v, nested, this)),
                Value::Insert(ops) => ops.iter().any(|o| walk(o, v, nested, this)),
                _ => false,
            }
        }
        l.iter().any(|op| walk(op, v, false, self))
    }

    /// Is the vector local `v` rebound, ANYWHERE in the body, from a call that READS `v`
    /// through one of its arguments (`v = g(v)`, `v = f(w, v.len())`)?  Once `v` is renamed
    /// onto the return buffer, the straight-line collapse hands that call `v` itself as ITS
    /// return buffer, so the callee empties the buffer it is reading — `acc = g(acc)` answered
    /// `[]` on both backends (loft#1895).  Refusing the rename leaves `v` a local of its own
    /// on `Bind`: the call fills a work-ref and the return copies `v` into the buffer.
    ///
    /// Structural, so both passes agree: it asks for the call and the mention, never for the
    /// `__ref_N` the call is handed, which a callee declared later has on pass 2 only.
    fn var_rebound_reading_itself(&self, l: &[Value], v: u16) -> bool {
        fn reads(arg: &Value, v: u16) -> bool {
            let mut seen = false;
            arg.walk(&mut |n| {
                if matches!(n, Value::Var(x) if *x == v) {
                    seen = true;
                }
            });
            seen
        }
        fn walk(op: &Value, v: u16, this: &Parser) -> bool {
            match op.unspan() {
                Value::Set(w, rhs) if *w == v => {
                    let Value::Call(d, args) = rhs.unspan() else {
                        return false;
                    };
                    !this.data.def(*d).name.starts_with("Op") && args.iter().any(|a| reads(a, v))
                }
                Value::Loop(bl) | Value::Block(bl) => bl.operators.iter().any(|o| walk(o, v, this)),
                Value::If(_, t, f) => walk(t, v, this) || walk(f, v, this),
                Value::Insert(ops) => ops.iter().any(|o| walk(o, v, this)),
                _ => false,
            }
        }
        l.iter().any(|op| walk(op, v, self))
    }

    /// Is the vector local `v` bound, ANYWHERE in the body, from a call that cannot be handed a
    /// buffer at all — one returning a vector with no `__ref_N` among its arguments, which is a
    /// native (`arguments()`, `s.split(',')`, `j.keys()`) handing back a FRESH store?  The
    /// collapse that makes a straight-line rebind fill the buffer hands the call `v` itself as
    /// its buffer; such a call has no buffer to hand, so the bind points `v` at the fresh store
    /// and a local renamed onto the return buffer answers a store its caller never handed in —
    /// loft#1599's leak, reached on the straight line.  Measured: `fn r() -> vector<text> { p =
    /// arguments(); p }` leaked one store per call on both backends (the interpreter hid it
    /// while the callee's unguarded free of the caller's buffer let the fresh store reuse that
    /// number, and leaked as soon as the right-hand side allocated first).
    ///
    /// The verdict must be the same on both passes, and is: a stdlib native is complete on
    /// both, and a loft function returning a vector is handed a buffer on every pass it is
    /// known on (the buffer is reserved at signature time); one declared later has no known
    /// return type on pass 1 and a buffer on pass 2, so neither pass asks about it.
    fn var_bound_from_fresh_call(&self, l: &[Value], v: u16) -> bool {
        fn fresh_call(rhs: &Value, this: &Parser) -> bool {
            match rhs.unspan() {
                // A file read (`f#read(n) as vector<T>`) fills a temp of its own and answers it:
                // renamed onto the buffer, the bind re-pointed the caller's handle at that store,
                // which no one released — one leak per call (loft#2760).
                Value::Block(bl) => matches!(
                    bl.name,
                    "Vector comprehension"
                        | "reduce"
                        | "iter_vec"
                        | "predicted_vec_call"
                        | "reading file"
                ),
                Value::CallRef(_, _) => true,
                Value::Call(d, args) => {
                    let def = this.data.def(*d);
                    !def.name.starts_with("Op")
                        && matches!(def.returned().base(), Type::Vector(_, _))
                        && !args.iter().any(|a| {
                            matches!(a.unspan(), Value::Var(b)
                                if this.vars.label(*b).starts_with("__ref_"))
                        })
                }
                _ => false,
            }
        }
        fn walk(op: &Value, v: u16, this: &Parser) -> bool {
            match op.unspan() {
                Value::Set(w, rhs) if *w == v => fresh_call(rhs, this),
                Value::Loop(bl) | Value::Block(bl) => bl.operators.iter().any(|o| walk(o, v, this)),
                Value::If(_, t, f) => walk(t, v, this) || walk(f, v, this),
                Value::Insert(ops) => ops.iter().any(|o| walk(o, v, this)),
                _ => false,
            }
        }
        l.iter().any(|op| walk(op, v, self))
    }

    fn var_bound_to_branch(l: &[Value], v: u16) -> bool {
        fn rhs_is_branch(node: &Value) -> bool {
            match node.unspan() {
                Value::If(_, _, _) => true,
                Value::Block(bl) => bl.operators.last().is_some_and(rhs_is_branch),
                Value::Insert(ops) => ops.last().is_some_and(rhs_is_branch),
                _ => false,
            }
        }
        fn scan(op: &Value, v: u16) -> bool {
            match op.unspan() {
                Value::Set(w, rhs) => *w == v && rhs_is_branch(rhs),
                Value::Insert(ops) => ops.iter().any(|o| scan(o, v)),
                Value::Block(bl) => bl.operators.iter().any(|o| scan(o, v)),
                _ => false,
            }
        }
        l.iter().any(|op| scan(op, v))
    }

    /// A branch in STATEMENT position yields nothing, so every arm of it discards — in the
    /// BODY and in the TYPE alike, because the interpreter balances its eval stack against
    /// both.
    ///
    /// An arm that already dropped its tail keeps only the wrong type; an arm that still ends
    /// in its value keeps only the wrong body.  Both were measured, and each leaves the stack
    /// off by one in its own direction: `else { 5 }` (dropped body, `integer` type) promised a
    /// value it never pushed, and the value-carrying middle arm of an `else if` CHAIN pushed
    /// one nothing pops.  So the arm is made to discard both ways, which is what a statement
    /// means and what the `;` form has always done.
    ///
    /// A DIVERGING arm is left alone: `Never` is not a claim to yield, and control leaves
    /// before the branch's end.
    ///
    /// Recurses through an `else if` chain, whose arms are nested `If` values rather than
    /// blocks, so a value-carrying middle arm is reached too.
    fn void_dropped_statement_arms(v: &mut Value) {
        match v {
            Value::Span(b) => Self::void_dropped_statement_arms(&mut b.1),
            // Only the ARMS of a branch, and only reached THROUGH the branch.  A bare `Block`
            // in statement position must never be touched: a keyed literal through a CAPTURE
            // arrives as exactly that — a block whose ops build STRAIGHT INTO the destination
            // (@PLN93 build-into-target, loft#1326) — so dropping its tail and voiding its type
            // destroys the build and the collection reads as `0xDEADBEEF` under `LOFT_POISON=1`.
            // The defect this cures is a BRANCH's arms disagreeing with themselves, and nothing
            // wider.
            Value::If(_, t, f) => {
                Self::void_statement_arm(t);
                Self::void_statement_arm(f);
            }
            _ => {}
        }
    }

    /// One arm of a branch already known to be in STATEMENT position: make it discard in the
    /// BODY and in the TYPE alike.
    ///
    /// Recurses through an `else if` chain, whose arms are nested `If` values rather than
    /// blocks, so a value-carrying middle arm is reached too.
    fn void_statement_arm(v: &mut Value) {
        match v {
            Value::Span(b) => Self::void_statement_arm(&mut b.1),
            Value::If(_, t, f) => {
                Self::void_statement_arm(t);
                Self::void_statement_arm(f);
            }
            Value::Block(bl) => {
                if matches!(bl.result.base(), Type::Void | Type::Never) {
                    return;
                }
                if let Some(tail) = bl.operators.last_mut()
                    && !matches!(tail.unspan(), Value::Drop(_))
                {
                    let value = std::mem::replace(tail, Value::Null);
                    *tail = Value::Drop(Box::new(value));
                }
                bl.result = Type::Void;
            }
            _ => {}
        }
    }

    fn block_defines_var(l: &[Value], v: u16) -> bool {
        l.iter().any(|op| Self::stmt_defines_var(op, v))
    }

    /// loft#918 — the variable a block hands back, when its tail is nothing but a
    /// name: `… ; w_t }` and `… ; return w_t; }` both answer `w_t`.
    ///
    /// Both spellings reach the same promotion, so both must be recognised — the
    /// explicit `return` form types as `Never` rather than as the variable, which is
    /// why the caller cannot read the tail's TYPE to find it.
    fn tail_bare_var(l: &[Value]) -> Option<u16> {
        let mut node = l.last()?;
        loop {
            match node.unspan() {
                Value::Var(v) => return Some(*v),
                Value::Return(inner) => node = inner,
                _ => return None,
            }
        }
    }

    fn stmt_defines_var(op: &Value, v: u16) -> bool {
        match op.unspan() {
            Value::Set(w, _) => *w == v,
            Value::Insert(ops) => ops.iter().any(|o| Self::stmt_defines_var(o, v)),
            _ => false,
        }
    }

    fn return_views_local(&self, ls: &[u16]) -> bool {
        let attr_names = &self.data.def(self.context).attr_names;
        // A SELF-dep on a user local is the mark a self-read rebind leaves (`cur = cur.next`,
        // #328): the local views a record reached through its own field, which may be any
        // store this frame frees — a sibling local's, as in a walker over a chain built
        // here.  The walk below cannot see it, because the local is already in `seen`, so
        // it read as an owner and the view was handed up raw (loft#1337, @FR-F-Ret).  A
        // mint's self-dep (a work-ref) is the ownership marker, not a view.
        if ls.iter().any(|&v| {
            v < self.vars.count()
                && !attr_names.contains_key(self.vars.name(v))
                && !self.var_is_mint(v)
                && self.vars.tp(v).depend().contains(&v)
        }) {
            return true;
        }
        let mut work: Vec<u16> = ls.to_vec();
        let mut seen: std::collections::HashSet<u16> = work.iter().copied().collect();
        let mut i = 0;
        while i < work.len() {
            let v = work[i];
            i += 1;
            if v >= self.vars.count() {
                continue;
            }
            for d in self.vars.tp(v).depend() {
                if d < self.vars.count() && seen.insert(d) {
                    // `@FR-H-Move` — a `??` temp whose join borrows nothing holds the store
                    // its local owns on that path, and every other arm's store is a mint
                    // of this frame: the local is no view, so its return moves.  Read as a
                    // view, the return copied it, a second structure whose drop hook ran
                    // again (loft#2737).  The mark holds only for a local's FIRST binding
                    // (`Parser::parse_assign` clears it on a rebind).
                    // `LOFT_NO_OWNED_JOIN_RETURN=1` copies again.
                    if self.vars.is_owned_join(d)
                        && !crate::env_once!(
                            std::env::var_os("LOFT_NO_OWNED_JOIN_RETURN").is_some()
                        )
                    {
                        continue;
                    }
                    if !attr_names.contains_key(self.vars.name(d)) {
                        return true; // borrows from a non-parameter local
                    }
                    work.push(d);
                }
            }
        }
        false
    }

    /// Is `d` a MINT — a compiler-generated slot that OWNS the store it points at,
    /// minted to back one binding (`__vdb_N`, a return work-ref)?
    ///
    /// The middle of @FR-O-Proxy's three readings, and the one that makes the other two
    /// separable: a dep on a mint says *I own a store*, a dep on anything else that is
    /// not a parameter says *I borrow that one*.  Both facts are read, because neither
    /// alone answers it — `_elm_N` and `__lift_N` are compiler-generated too and are
    /// borrows (`inline_ref`, so they own nothing), while a user local that owns a store
    /// is still somebody else's owner as far as this binding is concerned.
    fn var_is_mint(&self, d: u16) -> bool {
        self.vars.is_compiler_generated(d) && self.vars.owns_store(d)
    }

    /// Is `d` a vector's OWN backing — a compiler-generated record of a `main_vector<T>`
    /// wrapper, whose one field is the vector (`__vdb_N`)?  A projection rooted there is the
    /// vector itself, not a view into another value; the mint @FR-O-Proxy means.
    fn var_is_vector_backing(&self, d: u16) -> bool {
        self.vars.is_compiler_generated(d)
            && matches!(self.vars.tp(d).base(), Type::Reference(t, _)
                if self.data.def(*t).name().starts_with("main_vector<"))
    }

    /// Does expression `e` READ OUT OF a store this function frees — an element or field
    /// of a local, or of an inline call's temporary?
    ///
    /// The same shape `return_projects_into_local` recognises at a tail, with one
    /// difference that matters at a BINDING: a projection rooted at a MINT is not a
    /// borrow.  The vector backing rewrites an owned literal into `OpGetField(__vdb_N, 0)`
    /// on pass 2, so reading the tail predicate here verbatim called `vv = [[…]]` a view
    /// of something on pass 2 and not on pass 1 — a verdict that moves between the
    /// passes, which at this site moves the ABI with it.  @FR-O-Proxy via
    /// [`var_is_mint`](Self::var_is_mint) is what keeps the two passes saying the same
    /// thing.
    fn expr_borrows_local(&self, e: &Value) -> bool {
        let (get_field, get_vector) = (
            self.data.def_nr("OpGetField"),
            self.data.def_nr("OpGetVector"),
        );
        match e.unspan() {
            Value::Call(d, args) if *d == get_field || *d == get_vector => {
                match args.first().map(Self::projection_base) {
                    // Only the binding's OWN backing is exempt: a vector wrapper mint
                    // (`__vdb_N`), whose one field IS the vector.  A projection into any
                    // other local — a match subject, a work-ref — reads a PART of a store
                    // the function frees: a borrow (loft#2314).  Decided on the base's type,
                    // which both passes agree on.
                    Some(Value::Var(base)) => {
                        !self.vars.is_argument(*base) && !self.var_is_vector_backing(*base)
                    }
                    Some(inner @ Value::Call(bd, _)) if *bd == get_field || *bd == get_vector => {
                        self.expr_borrows_local(inner)
                    }
                    // An inline call's result is an owned temporary (`__lift_N`), freed
                    // on the way out — the H9 case.
                    Some(Value::Call(_, _)) => true,
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// Is `v` DEFINED by a projection into something this function frees?  The same
    /// question `return_projects_into_local` asks of a tail, asked of the statement that
    /// produced the tail's variable.
    ///
    /// It exists because one projection shape cannot answer through `deps`.  A read out
    /// of an inline call's result (`e = mk().items; e`) borrows a `__lift_N` temp, and
    /// loft#882/#889 record the container dep at the SUBSCRIPT only — a bare field read
    /// is left to "the delivery machinery already copies out", which is true of the tail
    /// `mk().items` and false the moment the read is BOUND: the tail is then a bare
    /// `Var` with an empty dep list, so the rename fires, `e` becomes `__retbuf`, and
    /// `OpFreeRef(__lift_1)` two statements later frees what it now points at.
    /// @FR-O-Borrow — the borrow is real whether or not a dep records it.
    /// Does a `return v` among `stmts` hand back a vector local DEFINED as a view into
    /// something this frame frees ([`Self::var_defined_by_projection`] over the whole
    /// `body`) — a field of an inline call's lifted record above all, whose deps name the
    /// call's arguments rather than the temporary (loft#2443)?
    fn mid_return_views_frame_temp(&self, stmts: &[Value], body: &[Value]) -> bool {
        fn walk(p: &Parser, v: &Value, body: &[Value]) -> bool {
            match v.unspan() {
                Value::Return(inner) => match inner.unspan() {
                    Value::Var(r) => {
                        p.vars.exists(*r)
                            && !p.vars.is_argument(*r)
                            && matches!(p.vars.tp(*r).base(), Type::Vector(_, _))
                            && p.var_defined_by_projection(body, *r)
                    }
                    _ => false,
                },
                Value::If(_, t, f) => walk(p, t, body) || walk(p, f, body),
                Value::Block(bl) => bl.operators.iter().any(|x| walk(p, x, body)),
                Value::Insert(ops) => ops.iter().any(|x| walk(p, x, body)),
                Value::Loop(bl) => bl.operators.iter().any(|x| walk(p, x, body)),
                _ => false,
            }
        }
        stmts.iter().any(|s| walk(self, s, body))
    }

    fn var_defined_by_projection(&self, body: &[Value], v: u16) -> bool {
        // Every assignment counts, an arm's too: a `match` binds its arm's capture inside the
        // `If` that tests the arm, and any one of them borrowing makes the value a view on
        // that path (loft#2314).
        fn any_def(node: &Value, v: u16, f: &mut dyn FnMut(&Value) -> bool) -> bool {
            match node.unspan() {
                Value::Set(w, rhs) if *w == v => f(rhs),
                Value::Insert(ops) => ops.iter().any(|o| any_def(o, v, f)),
                Value::Block(bl) => bl.operators.iter().any(|o| any_def(o, v, f)),
                Value::If(_, t, e) => any_def(t, v, f) || any_def(e, v, f),
                Value::Set(_, rhs) => any_def(rhs, v, f),
                _ => false,
            }
        }
        body.iter()
            .any(|s| any_def(s, v, &mut |rhs| self.expr_borrows_local(rhs)))
    }

    /// Does `v` BORROW another local's store?  The BINDING form of the view a tail
    /// spells inline — `e = vv[0]; e` beside the bare `vv[0]`, `e = t.0; e` beside `t.0`.
    ///
    /// Ask before renaming a local onto the caller's return buffer.  The rename says
    /// *this local IS the buffer*, which is an ownership claim; for a view the owner is
    /// the base local, the callee frees it at scope exit, and the caller is handed a
    /// store that has been freed and recycled.  Enforces @FR-O-Move / @FR-O-Borrow: a
    /// value that aliases another must not be transferred out as owned — the caller
    /// COPIES instead, which is what refusing the rename leaves, on `Bind`.
    ///
    /// @FR-O-Oracle is the fact this wants, and it is structurally unavailable at a
    /// PARSER site: the oracle classifies a finished body from `data.def(d_nr).code`
    /// and the parser has no def handle (`formal/ownership.md` measured this for
    /// `vector_needs_db`).  So it reads the sharpened @FR-O-Proxy fact the same
    /// register writes down — a dep list carries THREE meanings, not two: EMPTY (no
    /// store yet), a dep on the binding's OWN mint (`__vdb_N`, which says *I own a
    /// store*), and a dep on ANOTHER LOCAL (*I borrow that one*).  Only the third is a
    /// borrow, so bare non-emptiness is the wrong reading.
    ///
    /// Skipping the mint is what makes the verdict agree on BOTH PARSER PASSES, and
    /// that is a correctness requirement rather than a refinement.  `vector_db` adds
    /// the mint dep on pass 2 only, while a borrow dep comes from the projection and
    /// is present on both: an owning `o` reads `[]` then `["__vdb_1"]`, a viewing `e`
    /// reads `["vv"]` on both.  Bare non-emptiness would therefore answer *owns* on
    /// pass 1 and *borrows* on pass 2 for one body — and this verdict decides whether
    /// the function takes a hidden buffer argument, so the ABI would move between the
    /// passes (the shape loft#1099 cost).  `var_bound_to_branch` states the same
    /// two-pass obligation and answers it structurally, for the same reason.
    ///
    /// An ARGUMENT dep is deliberately not a borrow here: the CALLER owns that store,
    /// so it outlives the call, and `classify_vector_delivery`'s `CopyBorrow` leg
    /// already gives that shape value semantics.
    /// loft#1485, `@FR-F-Ret` — does this candidate view a store the ENCLOSING frame holds?
    ///
    /// The CAPTURE twin of [`Self::var_views_local`] and [`Self::var_views_an_argument`]: the
    /// local case DANGLES, the argument case ALIASES the caller, and this one aliases the frame
    /// that built the closure.  `(L-CapHeap)` shares the store in the direction the closure
    /// READS and says nothing about what it RETURNS, so `(F-Ret)` is unopposed.
    ///
    /// TWO SPELLINGS, because the two PASSES represent a capture differently: on pass 1 it is a
    /// NAME (`captured_names`, empty again by pass 2), and by pass 2 it is a read out of the
    /// closure RECORD, so the fact has moved into a dep naming `__closure`.  A matcher keyed on
    /// either alone fires on one pass and not the other.
    fn var_views_a_capture(&self, v: u16, body: &[Value]) -> bool {
        if v >= self.vars.count() {
            return false;
        }
        // A MINT owns its store whatever its fields were READ from — the same reasoning
        // `var_views_local` applies when it walks through one.
        if self.var_is_mint(v) {
            return false;
        }
        let named = |v: u16| {
            v < self.vars.count()
                && self
                    .captured_names
                    .iter()
                    .any(|(name, _)| name == self.vars.name(v))
        };
        let from_closure = |v: u16| {
            v < self.vars.count()
                && self
                    .vars
                    .tp(v)
                    .depend()
                    .iter()
                    .any(|&d| d < self.vars.count() && self.vars.label(d) == "__closure")
        };
        if named(v) || from_closure(v) {
            return true;
        }
        // A LOCAL bound from either spelling.  On pass 1 `e = q` gives `e` no deps at all, so
        // the binding has to be read off the BODY.
        body.iter()
            .any(|op| Self::set_rhs_names(&self.data, op, v, &named))
    }

    /// Is `v` assigned anywhere in this op from a PLACE whose root satisfies `pred`?
    fn set_rhs_names(
        data: &crate::data::Data,
        op: &Value,
        v: u16,
        pred: &dyn Fn(u16) -> bool,
    ) -> bool {
        match op.unspan() {
            Value::Set(w, rhs) => {
                (*w == v && Self::place_root(data, rhs).is_some_and(pred))
                    || Self::set_rhs_names(data, rhs, v, pred)
            }
            Value::Return(inner) | Value::Drop(inner) => Self::set_rhs_names(data, inner, v, pred),
            Value::If(c, t, e) => {
                Self::set_rhs_names(data, c, v, pred)
                    || Self::set_rhs_names(data, t, v, pred)
                    || Self::set_rhs_names(data, e, v, pred)
            }
            Value::Block(bl) | Value::Loop(bl) => bl
                .operators
                .iter()
                .any(|o| Self::set_rhs_names(data, o, v, pred)),
            Value::Insert(ops) | Value::Parallel(ops) => {
                ops.iter().any(|o| Self::set_rhs_names(data, o, v, pred))
            }
            _ => false,
        }
    }

    /// The variable a value is a PLACE of — itself, or the container a projection chain reads
    /// out of.  `None` for anything that is not a place, a CALL above all: walking a general
    /// call's first argument as a projection base reads `f(__closure, …)` as a view of the
    /// capture.
    fn place_root(data: &crate::data::Data, val: &Value) -> Option<u16> {
        match val.unspan() {
            Value::Var(u) => Some(*u),
            Value::Return(inner) | Value::Drop(inner) => Self::place_root(data, inner),
            Value::Block(bl) => bl.operators.last().and_then(|t| Self::place_root(data, t)),
            Value::Insert(ops) => ops.last().and_then(|t| Self::place_root(data, t)),
            other => crate::use_analysis::projection_container_var(data, other),
        }
    }

    /// Is this tail, itself, a `DbRef` read out of the closure record?  The pass-2 spelling of a
    /// bare capture tail, and deliberately NOT reached through a block: an object literal's
    /// block also bottoms out in the closure when one of its FIELDS reads a capture, and
    /// materialising that copies a freshly minted record per call.
    fn tail_is_closure_read(&self, tail: Option<&Value>) -> bool {
        let mut node = match tail {
            Some(t) => t.unspan(),
            None => return false,
        };
        loop {
            match node {
                Value::Return(inner) | Value::Drop(inner) => node = inner.unspan(),
                Value::Call(d, args) if self.data.def(*d).name() == "OpGetDbRef" => {
                    // The BASE must be the closure record.  `OpGetDbRef` is also how an
                    // auto-Reference POINTER FIELD is read (`h.link`), so the op alone names
                    // two notions: without this the control in
                    // `1374-an-absent-pointer-leaves-its-slot-as-nullref` materialised an
                    // absent pointer field and stopped answering null, on both backends.
                    return matches!(
                        args.first().map(Value::unspan),
                        Some(Value::Var(v)) if *v < self.vars.count()
                            && self.vars.label(*v) == "__closure"
                    );
                }
                _ => return false,
            }
        }
    }

    /// [`Self::var_views_a_capture`] over a dep LIST, plus the TAIL — a bare capture tail
    /// publishes no dep at all on pass 1, so `ls` is empty and only the tail names it.
    ///
    /// ⚠ Only meaningful at the FUNCTION's return: `block_result` runs for every block, so the
    /// caller asks this under `context == "return from block"`.
    fn return_views_a_capture(&self, ls: &[u16], body: &[Value]) -> bool {
        if self.tail_is_closure_read(body.last()) {
            return true;
        }
        // A dep on the closure RECORD itself: an `if` whose arm reads a capture carries
        // `__closure` in the value's own deps, with no local in between to ask.
        if ls
            .iter()
            .any(|&d| d < self.vars.count() && self.vars.label(d) == "__closure")
        {
            return true;
        }
        ls.iter().any(|&v| self.var_views_a_capture(v, body))
            || body
                .last()
                .and_then(|t| Self::place_root(&self.data, t))
                .is_some_and(|v| self.var_views_a_capture(v, body))
    }

    /// loft#1482, `@FR-F-Ret` — does this candidate BORROW a store the CALLER still holds?
    ///
    /// The ARGUMENT twin of [`Self::var_views_local`], and the question that one
    /// deliberately does not ask: it walks PAST an argument dep because the caller's store
    /// outlives the frame, so nothing dangles.  Nothing dangles here either — the value
    /// ALIASES.  Renaming such a local onto `__retbuf` publishes *the result IS the buffer
    /// you allocated* over a record the caller already owns, so a write through one call's
    /// result lands in the argument the next call reads.
    ///
    /// Shallow on purpose, and the depth is the rule rather than a budget: a record bind
    /// COPIES (`(B-Copy)`), so a local one hop further along (`e = p[0]; e2 = e; e2`) owns
    /// its own store and is free to carry the rename.  Only a local whose OWN deps name a
    /// parameter is still looking at the caller's record.
    ///
    /// The one home for the notion — [`Self::return_views_an_argument`] is this predicate
    /// over a dep LIST, and the two must answer alike or a delivery and a promotion would
    /// disagree about the same variable.
    fn var_views_an_argument(&self, v: u16) -> bool {
        v < self.vars.count()
            && !self.vars.is_argument(v)
            && self
                .vars
                .tp(v)
                .depend()
                .iter()
                .any(|&d| d < self.vars.count() && self.vars.is_argument(d))
    }

    /// `@FR-R-Rebind` (U4, the bind form) with `@FR-B-Copy` — the by-value record parameter
    /// whose whole copy is local `v`'s one bind, `r = p`, when no statement after that bind reads
    /// `p` and the body has no `return`.  Such a local may BE the return buffer: the bind lowers
    /// as a copy into it ([`Self::copy_param_into_buffer`]), made once per call where it was
    /// made twice (into the local, then into the buffer), and at `x = f(x)`, where the caller
    /// hands `x`'s record as the buffer and as `p`, it is a copy onto itself
    /// (`@FR-H-CopySelf`), so the writes after it land in place.  Nothing reads `p` after the
    /// bind, so no read can see those writes.  `None` answers every other shape: a second
    /// bind, a bind inside a branch or a loop, a source that is not a whole by-value parameter
    /// of `v`'s own type, a later read of the parameter, an early exit.
    /// `LOFT_NO_PARAM_COPY_BUFFER=1` answers `None`.
    fn param_copy_bind(&self, v: u16, body: &[Value]) -> Option<u16> {
        // Asked on the first pass, which decides the rename: on the second the renamed local is
        // the buffer argument, and a local the first pass kept is not renamed late.
        if crate::keys::param_copy_buffer_off()
            || !self.first_pass
            || v >= self.vars.count()
            || self.vars.is_argument(v)
        {
            return None;
        }
        let Type::Reference(td, _) = self.vars.tp(v) else {
            return None;
        };
        let td = *td;
        let mut at: Option<(usize, u16)> = None;
        for (i, s) in body.iter().enumerate() {
            match s.unspan() {
                Value::Set(x, val) if *x == v => {
                    let Value::Var(p) = val.unspan() else {
                        return None;
                    };
                    if at.is_some() {
                        return None;
                    }
                    at = Some((i, *p));
                }
                other => {
                    if other.any_node(&mut |n| matches!(n, Value::Set(x, _) if *x == v)) {
                        return None;
                    }
                }
            }
        }
        let (i, p) = at?;
        if p >= self.vars.count() || !self.vars.is_argument(p) || self.is_hidden_param(p) {
            return None;
        }
        if !matches!(self.vars.tp(p), Type::Reference(d, _) if *d == td) {
            return None;
        }
        if body[i + 1..].iter().any(|s| s.reads_var(p))
            || body
                .iter()
                .any(|s| s.any_node(&mut |n| matches!(n, Value::Return(_))))
        {
            return None;
        }
        Some(p)
    }

    fn var_views_local(&self, v: u16) -> bool {
        let mut work: Vec<u16> = vec![v];
        let mut seen: std::collections::HashSet<u16> = work.iter().copied().collect();
        let mut i = 0;
        while i < work.len() {
            let cur = work[i];
            i += 1;
            if cur >= self.vars.count() {
                continue;
            }
            for d in self.vars.tp(cur).depend() {
                if d >= self.vars.count() || !seen.insert(d) {
                    continue;
                }
                if self.vars.is_argument(d) {
                    continue;
                }
                if self.var_is_mint(d) {
                    // Its own mint: owns a store and borrows nothing.  Walk through it
                    // rather than stopping, so a mint that itself views a local counts.
                    work.push(d);
                    continue;
                }
                return true;
            }
        }
        false
    }

    /// #306: rewrite a return value that views a local's store into an owned
    /// copy — `{ __ref_N = null; OpDatabase(__ref_N, kt);
    /// OpCopyRecord(<orig>, __ref_N, kt); __ref_N }`.  The returned work-ref
    /// is then NRVO-promoted by `ref_return`, so the copy lands directly in
    /// the caller-provided buffer (no extra allocation in the adopt case).
    /// Returns the work-ref var so the caller passes `[w]` to `ref_return`.
    fn materialize_view_return(&mut self, td: u32, tail: &mut Value) -> u16 {
        let td = self.return_copy_type(td);
        let ref_tp = Type::Reference(td, Deps::none());
        let w = self.vars.work_refs(&ref_tp, &mut self.lexer);
        // A join whose arms copy a type that declares `OpCopy` is copied per arm as well: a fresh
        // arm copied WHOLE into `w` would be a second structure the rules never asked for, and the
        // lease would run on a value nothing copied (`(H-Copy-Lease)`).
        if self.return_buffer().is_none()
            || (Self::return_tail_is_join(tail) && self.return_copies_a_leasing_value(tail))
        {
            // A buffer-less return (`-> S?`) is delivered as the DbRef the tail yields, so
            // the copy is made only on the arms that VIEW something this frame frees: a
            // `null` arm stays null and an owned arm is handed up as it is (loft#1337).
            self.materialize_view_arms(td, tail, w);
        } else {
            self.materialize_return_into(td, tail, w);
        }
        w
    }

    /// The per-arm form of [`Self::materialize_return_into`]: walk the tail through its
    /// `if` arms and blocks, and rewrite exactly the leaves that view a store this frame
    /// frees — a projection rooted at a local, or a local whose deps view one (a self-dep
    /// included).  Every rewritten arm lands in the ONE work-ref `w`; only one arm runs, and
    /// an arm that was not rewritten never allocates it.
    fn materialize_view_arms(&mut self, td: u32, tail: &mut Value, w: u16) {
        match tail {
            Value::Return(inner) | Value::Drop(inner) => self.materialize_view_arms(td, inner, w),
            Value::Span(b) => self.materialize_view_arms(td, &mut b.1, w),
            Value::If(_, t, f) => {
                self.materialize_view_arms(td, t, w);
                self.materialize_view_arms(td, f, w);
            }
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last_mut() {
                    self.materialize_view_arms(td, last, w);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    self.materialize_view_arms(td, last, w);
                }
            }
            leaf => {
                if !self.return_leaf_is_owned_or_null(leaf)
                    || self.return_copies_a_leasing_value(leaf)
                {
                    self.materialize_return_into(td, leaf, w);
                }
            }
        }
    }

    /// Is this return leaf something a `-> S?` return may hand up AS IT IS — a `null`, an
    /// owned local or parameter, a struct literal, or a call that mints its own store?
    ///
    /// The leaf rule of [`Self::materialize_view_arms`], stated in the direction @FR-F-Ret
    /// makes safe: everything NOT provably owned is copied.  A projection of any kind, a keyed
    /// lookup, a lifted call temporary's element, a joined value — none of these can be shown
    /// to own the store they yield, so each is copied before it escapes.  Stating the rule
    /// the other way — copy what LOOKS like a view — is what let a keyed element of an
    /// inline call's temporary slip through as an owner (the `882` poison cells).
    fn return_leaf_is_owned_or_null(&self, leaf: &Value) -> bool {
        match leaf.unspan() {
            Value::Null => true,
            Value::Var(v) => {
                *v >= self.vars.count()
                    // The leaf IS a parameter: `keep(s) -> S? { s }`.  Handing a parameter
                    // straight back is loft#1368's settled shape and the CALLER copies it, so
                    // copying here as well would only add a second one.
                    || self.vars.is_argument(*v)
                    // …but a LOCAL that views a parameter is not owned either, and it was
                    // read as owned because `return_views_local` walks PAST an argument dep
                    // (that store outlives the frame, so nothing dangles).  loft#1468: it
                    // aliases instead — `match p { [a, ..] => a, … }` binds the element to a
                    // local whose dep is `p`, and the view escaped into the caller, where a
                    // write through the result landed on the argument.  `@FR-F-Ret` asks for
                    // a FRESH value, not merely a non-dangling one, and the dense twin
                    // already copies through its `__retbuf` — `@FR-N-Shape` refuses that
                    // asymmetry between `-> S` and `-> S?`.
                    || !(self.return_views_local(&[*v]) || self.return_views_an_argument(&[*v]))
            }
            Value::Call(d, args) => {
                let name = self.data.def(*d).name();
                if name == "OpNullRefSentinel" && args.is_empty() {
                    return true;
                }
                // A loft-defined callee that mints its own store hands it up; one whose
                // return is tied to a passed buffer or argument does not.
                self.data.def(*d).is_loft_defined() && self.data.def(*d).return_adopts_fresh_store()
            }
            // A struct literal builds into a work-ref of this frame, which the return
            // transfers (`collect_return_sources` names it); a block that ends in anything
            // else is judged by its tail.
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|t| self.return_leaf_is_owned_or_null(t)),
            _ => false,
        }
    }

    /// `materialize_view_return` for a block used as a VALUE — the same owned-copy
    /// rewrite, but drawing its work-ref from the PASS-2-ONLY `__ref_p2_N` sequence
    /// (`Vars::work_ref_p2`), because the move-on-block-return site that calls it is
    /// guarded by `!first_pass`.  Drawing from the shared counter handed this site
    /// the name pass 1 left on the RETURN BUFFER, so the block materialised its value
    /// into the buffer the real return re-mints — and the return copied from the
    /// destroyed store, answering `null` (loft#848).  A block VALUE is not a return
    /// and has no claim on the return buffer.
    fn materialize_view_value(&mut self, td: u32, tail: &mut Value) -> u16 {
        let ref_tp = Type::Reference(td, Deps::none());
        let w = self.vars.work_refs_p2(&ref_tp, &mut self.lexer);
        self.materialize_return_into(td, tail, w);
        w
    }

    /// Rewrite a return-site value so it lands in `w` (an existing DbRef
    /// var) as an owned copy: `{ w = null; OpDatabase(w, kt);
    /// OpCopyRecord(<orig>, w, kt); w }`.  Used with a fresh work-ref by
    /// `materialize_view_return` (#306 views) and with the fn's ONE return
    /// buffer by `ref_return`'s copy leg (a named local another return
    /// site can read must not alias the buffer, so it is copied at the
    /// return instead).
    /// The record type a return copy is made in.  A join of two nullable field reads is typed
    /// in the SLOT's spelling, `__nullable<S>`, while the value the tail yields is already the
    /// `S` read through the tag (`read_through_tag`): copied with the wrapper's layout, the
    /// payload's text and vector were read at the wrong offsets.  A copy into a return is
    /// always of the dense `S` (`@FR-L-Null-Which`).
    fn return_copy_type(&self, td: u32) -> u32 {
        self.nullable_payload_struct(td).unwrap_or(td)
    }

    /// The local `cond` proves present on the THEN path when that path is the local itself:
    /// `OpConvBoolFromRef(x)` or `!OpRefIsNull(x)` with a then arm of `x`.
    fn condition_proves_present(&self, cond: &Value, then: &Value) -> Option<u16> {
        let Value::Var(x) = then.unspan() else {
            return None;
        };
        let tested = match cond.unspan() {
            Value::Call(d, args) if args.len() == 1 => match self.data.def(*d).name() {
                "OpConvBoolFromRef" => args[0].unspan().clone(),
                "OpNot" => match args[0].unspan() {
                    Value::Call(n, inner)
                        if inner.len() == 1 && self.data.def(*n).name() == "OpRefIsNull" =>
                    {
                        inner[0].unspan().clone()
                    }
                    _ => return None,
                },
                _ => return None,
            },
            _ => return None,
        };
        matches!(tested, Value::Var(t) if t == *x).then_some(*x)
    }

    /// loft#2673, `@FR-F-Ret` — a return copy runs only where its source is not the destination: a bound
    /// join one arm of which is the local pass 1 renamed onto the buffer (`palt(p) ?? p`, the `??`
    /// temp) is already where the copy would put it on that run.  Copied anyway, `OpDatabase(w)`
    /// cleared the record and the copy read the cleared record back: a zeroed `P`, silently.  The
    /// join's deps are not known yet here, so the fact read is the one `ref_return` has: the
    /// buffer is a local the body assigns (`ret_copy_may_alias`).
    fn unless_source_is_buffer(&mut self, source: Option<u16>, w: u16, copy: Value) -> Value {
        match source {
            Some(src) => crate::data::v_if(
                self.cl("OpDistinctStore", &[Value::Var(src), Value::Var(w)]),
                copy,
                Value::Var(w),
            ),
            None => copy,
        }
    }

    /// The source of [`Self::unless_source_is_buffer`]'s guard, where there is one.
    fn copy_source_may_be_buffer(&self, orig: &Value, w: u16) -> Option<u16> {
        match orig.unspan() {
            Value::Var(src)
                if (*src == w || (self.ret_copy_may_alias && !self.ret_buffer_tested_absent))
                    && crate::keys::self_copy_guard() =>
            {
                Some(*src)
            }
            _ => None,
        }
    }

    /// `@FR-F-Ret` — does `v` already deliver its record in `w` on every non-null path (a bare
    /// `Var(w)`, a `Block`/`Insert` whose tail delivers `w`, or a branch whose arms each deliver
    /// `w` or a null sentinel)?  Any other shape — a call, a projection, or a literal/local in
    /// another variable — produces its value outside `w`, so answering `false` conservatively
    /// copies it into `w`.
    fn tail_delivers_var(&self, v: &Value, w: u16) -> bool {
        match v.unspan() {
            Value::Var(x) => *x == w,
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|last| self.tail_delivers_var(last, w)),
            Value::Insert(ops) => ops
                .last()
                .is_some_and(|last| self.tail_delivers_var(last, w)),
            Value::If(_, t, f) => {
                let t_null = self.is_null_value(t);
                let f_null = self.is_null_value(f);
                (!t_null || !f_null)
                    && (t_null || self.tail_delivers_var(t, w))
                    && (f_null || self.tail_delivers_var(f, w))
            }
            _ => false,
        }
    }

    fn materialize_return_into(&mut self, td: u32, tail: &mut Value, w: u16) {
        let td = self.return_copy_type(td);
        if let Value::Return(inner) = tail {
            return self.materialize_return_into(td, inner, w);
        }
        // `@FR-F-Ret`, loft#2673 — a tail that already delivers `w` (a bare `Var(w)` or an
        // already-materialised block/branch into `w`) is where the copy would put it; copied
        // again, `OpDatabase(w)` cleared the record before `OpCopyRecord` read it back.
        if self.tail_delivers_var(tail, w) {
            return;
        }
        // A branch that can yield null is copied ARM BY ARM, and a null arm is left as it
        // is: `OpCopyRecord` of the whole branch filled `w` on the null path too, so
        // `{ r = S {…}; if ok { r } else { null } }` answered a default record where it
        // held none (@FR-F-Block, @FR-N-Join: the branch is `S?`, loft#1722).  Only one arm runs, so
        // every copying arm shares the one `w`, as `materialize_view_arms`' do.  So is a
        // branch with an arm that is a NULLABLE local (`match w { Pn { p } => p, _ => … }`
        // with `p: Pt?`): the whole copy filled `w` where `p` held nothing, so a `-> Pt?`
        // answered a record for an absent field once it took the buffer (loft#1934); per
        // arm, that leaf takes the present-only copy below.
        // So is a branch that can LEAVE the function from inside an arm (a `return` of its
        // own): copied whole, its source had to be bound to a local first so that the buffer
        // was minted only on the path that copies (loft#2384), and no one answer fits that
        // local — an arm ending in a literal or in a call hands it a buffer the frame frees,
        // an arm ending in a view hands it the caller's record.  Freed, it freed a call's
        // buffer twice; not freed, its guarded copy of a view was nobody's.  Per arm, each
        // leaf is copied where it stands, by the lowering its own kind already has, and the
        // buffer is minted after the arm's statements.  `LOFT_NO_RET_ARM_COPY=1` copies such
        // a branch whole.
        let leaving_branch = matches!(
            tail.unspan(),
            Value::If(_, _, _) | Value::Block(_) | Value::Insert(_)
        ) && !matches!(tail.unspan(), Value::Block(bl) if bl.name == "Object")
            && {
                let mut leaves = false;
                tail.walk(&mut |n| {
                    if matches!(n, Value::Return(_)) {
                        leaves = true;
                    }
                });
                leaves
            }
            && !crate::env_once!(std::env::var_os("LOFT_NO_RET_ARM_COPY").is_some());
        if leaving_branch || self.arms_yield_null(tail) || self.branch_has_nullable_leaf(tail) {
            self.state_route("materialize_return_into=arms");
            match tail {
                Value::Span(b) => self.materialize_return_into(td, &mut b.1, w),
                Value::If(c, t, f) => {
                    // `@FR-N-Road` — a then arm that is the very local the condition tested
                    // present (a discharge's `if OpConvBoolFromRef(__ncc_N) __ncc_N else …`)
                    // is proven present there: its copy takes no absence test.  The test it
                    // had answered the sentinel on a path that cannot run, and that dead
                    // null arm kept `(R-ValueRecord)` off every `return v[i]?` of a record.
                    let proven = self.condition_proves_present(c, t);
                    let outer = std::mem::replace(&mut self.ret_proven_present, proven);
                    self.materialize_return_into(td, t, w);
                    self.ret_proven_present = outer;
                    self.materialize_return_into(td, f, w);
                }
                Value::Block(bl) => {
                    if let Some(last) = bl.operators.last_mut() {
                        self.materialize_return_into(td, last, w);
                    }
                    // The block now yields `w` or null, no longer a view of its local.
                    if matches!(bl.result.base(), Type::Reference(_, _)) {
                        bl.result = Type::Reference(td, Deps::frame1(w));
                    }
                }
                Value::Insert(ops) => {
                    if let Some(last) = ops.last_mut() {
                        self.materialize_return_into(td, last, w);
                    }
                }
                // A null leaf hands up the sentinel it already is.
                _ => {}
            }
            return;
        }
        self.state_route("materialize_return_into=whole");
        let kt = self.data.def(td).known_type();
        let copy_d = self.data.def_nr("OpCopyRecord");
        let mut orig = std::mem::replace(tail, Value::Null);
        // A source that may be nothing but cannot be RE-READ, because a user call is in it
        // (loft#2006), is read once into a local first, and the copy tests that local.
        let bind = self.bind_return_source(td, &mut orig);
        let bind = bind.or_else(|| self.bind_leaving_source(td, &mut orig));
        // A NULLABLE local as the source (`cur: Node?` after a walk) may hold nothing, and
        // `OpCopyRecord` of a null source leaves the destination an allocated EMPTY record —
        // presence standing in for absence.  Copy only where the source is present; the
        // absent arm hands up the sentinel (loft#1337).
        // A stored `reference<T>?` read (`h.link`, loft#1977) is the same: absent when the
        // field holds null, so a `-> S?` copies it only where present.  The read is pure, so
        // the test re-reads it.
        // A local typed DENSE can hold nothing too (`@FR-N-Store`: a `null` handed to a dense
        // parameter is held by it, and a bind of that parameter copies the null), so the
        // copy tests every local it is of, whatever the local and the function are typed
        // (`@FR-N-Road`).
        let absent_guard = match orig.unspan() {
            // Proven present by the branch this copy stands in (`condition_proves_present`).
            Value::Var(v) if self.ret_proven_present == Some(*v) => None,
            Value::Var(v) if self.record_local_may_be_absent(*v) => Some(Value::Var(*v)),
            // A local the binds above read the source into holds what a call answered, which
            // may be nothing whatever the local is typed (a join arm's work ref is dense).
            Value::Var(v) if bind.is_some() => Some(Value::Var(*v)),
            // A FIELD of a record that may be absent is absent with it (loft#2006).  The read
            // is pure, so the test re-reads it.
            // So is an element or a keyed entry that is not there, and anything read off one.
            // The re-read is safe only where no user call is in it.
            // Every other source is tested unless it is PROVEN present (`@FR-N-Road`): the
            // question is asked that way round because the two mistakes do not cost the same —
            // a test too many is one branch, a test too few is an EMPTY record handed up for an
            // absent value.  An element read has two spellings (`OpGetVector`, `OpVectorRef`)
            // and a branch arm wraps its read in a block; a list of the shapes that may be
            // absent missed both.  The re-read is safe only where no user call is in it; a
            // source with one was bound above.  Guard:
            // `tests/scripts/2561-a-record-copied-out-of-a-view-is-absent-where-its-source-is.loft`.
            _ if !self.ir_has_user_call(&orig) && !self.copy_source_is_present(&orig) => {
                Some(orig.clone())
            }
            _ => None,
        };
        let self_source = self.copy_source_may_be_buffer(&orig, w);
        let copy = crate::data::v_block(
            vec![
                crate::data::v_set(w, Value::Null),
                self.cl("OpDatabase", &[Value::Var(w), Value::Int(i32::from(kt))]),
                Value::Call(copy_d, vec![orig, Value::Var(w), Value::Int(i32::from(kt))]),
                Value::Var(w),
            ],
            Type::Reference(td, Deps::frame1(w)),
            "materialized_view_return",
        );
        let copy = self.unless_source_is_buffer(self_source, w, copy);
        let tested = match absent_guard {
            Some(v) => crate::data::v_if(
                self.cl("OpRefIsNull", &[v]),
                self.cl("OpNullRefSentinel", &[]),
                copy,
            ),
            None => copy,
        };
        *tail = match bind {
            Some(set) => crate::data::v_block(
                vec![set, tested],
                Type::Reference(td, Deps::frame1(w)),
                "return_source",
            ),
            None => tested,
        };
        // @PLN130 — parser-emitted materialisation: `return f.field` must publish an OWNED
        // record, not a view into a frame-local. See `ParserMaterialise`.
        crate::copy_manifest::record(
            &self.data,
            self.context,
            w,
            kt,
            crate::copy_manifest::Origin::ParserMaterialise,
        );
    }

    /// The work-ref that carries a return site's VALUE: for a tail call,
    /// the `Var` in the callee's hidden heap-buffer argument slot; for a
    /// plain `Var` tail, the var itself.  Only this ref may bind to the
    /// fn's ONE return buffer — an INNER call's ref (`return wrap(mk(x))`
    /// has two) must stay a plain local, or the outer call's destination
    /// would alias its own argument (the callee's buffer clear then frees
    /// the record the argument still views).
    /// @PLN25 single-payload — is the return body-tail the `__nullable<S>` → dense `S`
    /// unwrap (now a payload sub-ref `OpGetField`, see `unwrap_source_is_nullable`)?  Such
    /// a tail's dense type doesn't match the still-`Enum` tail type `t`, so the type-keyed
    /// `ref_return` branches miss it and the default epilogue demotes it to `return null`.
    /// When this holds, `materialize_view_return` copies the viewed `S` into an owned buffer
    /// and promotes that — the #306 view-return shape.  Gate-off-inert.
    fn tail_is_nullable_unwrap(&self, tail: &Value) -> bool {
        match tail.unspan() {
            Value::Return(inner) => self.tail_is_nullable_unwrap(inner),
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|t| self.tail_is_nullable_unwrap(t)),
            // Single-payload: the `__nullable<S>` → dense `S` unwrap is now a payload
            // SUB-REF `OpGetField(<__nullable<S> value>, payload_offset, S_kt)` (the convert
            // emits it via `get_val`).  Materialise it — copy the viewed `S` into the return
            // buffer so the result is OWNED, not a dangling view into the caller's container —
            // ONLY when the unwrap source is a LOCAL (`Var`, e.g. `return chosen`) or a
            // materialised sub-expression (`Block`/`If`, e.g. `return v[i] ?? d`'s ncc block).
            // A direct `v[i]` index source is the sole returnable that the default epilogue
            // returns correctly; materialising it would NRVO-rename the work-ref onto the
            // caller's buffer and re-`OpDatabase` it → free-list corruption.  The
            // source-is-`__nullable<S>` check distinguishes the unwrap from an ordinary
            // struct-field read (whose source is a dense struct, not the synth enum).
            Value::Call(d, args) => {
                self.data.def(*d).name() == "OpGetField"
                    && args
                        .first()
                        .is_some_and(|s| self.unwrap_source_is_nullable(s))
            }
            _ => false,
        }
    }

    /// Is `src` a `__nullable<S>` value (the source of a payload-unwrap `OpGetField`)?
    /// Only a LOCAL (`Var`), a materialised `Block`/`If` tail qualifies — a direct
    /// index/call source returns `false` so its unwrap is NOT materialised (see
    /// `tail_is_nullable_unwrap`).  Gate-off-inert (no `__nullable<>` type exists).
    fn unwrap_source_is_nullable(&self, src: &Value) -> bool {
        let tp = match src.unspan() {
            Value::Var(v) => self.vars.tp(*v).clone(),
            Value::Block(bl) => bl.result.clone(),
            Value::If(_, t, _) => return self.unwrap_source_is_nullable(t),
            _ => return false,
        };
        matches!(&tp, Type::Enum(d, _, _) | Type::Reference(d, _)
            if self.data.def(*d).name().starts_with("__nullable<"))
    }

    /// #416 — does the tail's OUTERMOST `if`/`match` have a DIRECT `null` arm
    /// (`{ if b { [..] } else { null } }`)? Such a return is nullable, and the
    /// per-arm `__retbuf` materialise must not fire for it (it would force an
    /// owned-buffer return type onto a path that yields null — the native
    /// nullable-vector miscompile). An exhaustive `match`'s default-null is NESTED
    /// (the inner-most else after the variant tests), so it is not a direct arm and
    /// such a match still materialises. Only the outermost branch's arms are
    /// inspected — descending would also catch the unreachable match default.
    fn tail_if_has_null_arm(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::Return(i) | Value::Drop(i) => self.tail_if_has_null_arm(i),
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|x| self.tail_if_has_null_arm(x)),
            Value::Insert(ops) => ops.last().is_some_and(|x| self.tail_if_has_null_arm(x)),
            Value::If(_, t, f) => self.arm_is_null(t) || self.arm_is_null(f),
            _ => false,
        }
    }

    /// How many LEAF arms of this branch tail deliver a value rather than the null
    /// sentinel?  The promotion can rename exactly ONE local onto the caller's return
    /// buffer, so a tail with two or more of these has arms that must MATERIALISE into
    /// the buffer instead — the alternative is a store the callee returns and neither
    /// side frees (loft#1098).  Counts through nested `If`s, which is how a `match`
    /// lowers, so an else-if chain and a `match` answer alike.
    fn tail_nonnull_arm_count(&self, v: &Value) -> usize {
        if self.arm_is_null(v) {
            return 0;
        }
        match v.unspan() {
            Value::Return(i) | Value::Drop(i) => self.tail_nonnull_arm_count(i),
            Value::Block(bl) => bl
                .operators
                .last()
                .map_or(0, |x| self.tail_nonnull_arm_count(x)),
            Value::Insert(ops) => ops.last().map_or(0, |x| self.tail_nonnull_arm_count(x)),
            Value::If(_, t, f) => self.tail_nonnull_arm_count(t) + self.tail_nonnull_arm_count(f),
            _ => 1,
        }
    }

    /// May record local `v` hold nothing when a return copies it?  A local typed `τ?` may.
    /// One typed dense may too (`@FR-N-Store`), where a null can have reached it: a record
    /// PARAMETER holds the `null` it was handed; an OWNED local (no dep) is a copy of some
    /// value or the result of a call, either of which may be nothing; and a local that views
    /// another RECORD is what that record is.  A local that views a COLLECTION is an element
    /// read, absent where the element is not there: `(N-Index)` types a CONSTANT index
    /// non-null by contract, and an overrun is still null at run time (`@C80`), so
    /// `r = v[0]; r` in a `-> S?` answers null for an empty `v` (`@FR-N-Road`).
    /// `LOFT_NO_ELEMENT_VIEW_ABSENT=1` answers present again.  A literal's own buffer is
    /// asked by nobody
    /// ([`Self::branch_has_nullable_leaf`] and the copy stop at an `Object` block).  A local
    /// typed by a template's TYPE VARIABLE is asked only where it is written `T?`: its
    /// instance may be a tuple, whose test is not the record's.
    fn record_local_may_be_absent(&self, v: u16) -> bool {
        fn asks(p: &Parser, v: u16, seen: &mut Vec<u16>) -> bool {
            let tp = p.vars.tp(v);
            if matches!(tp, Type::Optional(_)) {
                return true;
            }
            let record = matches!(tp.base(), Type::Reference(d, _)
                if !p.data.is_type_var_placeholder(*d) && tp.heap_def_nr().is_some());
            // A view of a collection's element may be absent (`r = v[0]` past the end) —
            // except a loop's own element, which the loop only binds to one that exists.
            if !seen.is_empty()
                && crate::parser::vectors::is_collection(tp.base())
                && !crate::keys::element_view_present()
                && !seen.first().is_some_and(|&root| p.vars.was_loop_var(root))
            {
                return true;
            }
            if !record || seen.contains(&v) {
                return false;
            }
            seen.push(v);
            if p.vars.is_argument(v) {
                return true;
            }
            let deps = tp.depend();
            deps.is_empty() || deps.iter().any(|d| asks(p, *d, seen))
        }
        asks(self, v, &mut Vec::new())
    }

    /// May the SOURCE of a whole-record copy be absent: a record local that may hold nothing
    /// ([`Self::record_local_may_be_absent`]), or a FIELD PATH rooted at one — an inline
    /// field of a record that is not there is not there (`o.inner` of a null `o`).  So is
    /// what a read answers (`OpGet…`: an element out of range, a keyed entry that is not
    /// there, a stored reference that holds none) and what a user CALL answers, and
    /// anything read off either (loft#2006).  Whether the copy may RE-READ the source to
    /// test it is a second question, [`Self::bind_return_source`]'s.
    fn copy_source_may_be_absent(&self, src: &Value) -> bool {
        match src.unspan() {
            Value::Var(v) => self.record_local_may_be_absent(*v),
            Value::Call(d, args) if *d == self.data.def_nr("OpGetField") && args.len() == 3 => {
                self.copy_source_may_be_absent(&args[0])
            }
            Value::Call(d, _) => {
                let def = self.data.def(*d);
                let name = def.name();
                name.starts_with("OpGet")
                    || (!name.starts_with("Op") && def.returned().heap_def_nr().is_some())
            }
            _ => false,
        }
    }

    /// Is local `d` a record or a record enum, read through `τ?` (`@FR-N-Shape`)?
    fn names_a_record(&self, d: u16) -> bool {
        matches!(
            self.vars.tp(d).base(),
            Type::Reference(_, _) | Type::Enum(_, true, _)
        )
    }

    /// loft#2006 — read a return copy's SOURCE once, where a user call in it forbids the
    /// re-read its test would be: a read path whose ROOT is a user call binds that call to an
    /// owned local first (`_ret_root_N = f(x)`, the spelling `d = f(x); return d.inner`),
    /// and a read path with a user call elsewhere (an index: `w[next(c)].a`) is read once
    /// into a `τ?` handle that views what it reads (`_ret_src_N`).  `src` is rewritten to
    /// read the local, and the bind is answered for the caller to put first.  Pass 2 only,
    /// and never in a generic template, whose instance may hold a tuple: nothing is bound
    /// there, and such a source stays a bare copy.
    fn bind_return_source(&mut self, td: u32, src: &mut Value) -> Option<Value> {
        let read = |p: &Parser, v: &Value| matches!(v.unspan(), Value::Call(d, args) if !args.is_empty() && p.is_record_read(*d));
        if self.first_pass
            || matches!(self.data.def(self.context).def_type(), DefType::Generic)
            || self.data.is_type_var_placeholder(td)
            || !self.ir_has_user_call(src)
        {
            return None;
        }
        // A branch ARM wraps its read in a block (`if c { f(x)[i] } else { null }`): the block
        // is a view of what its deps name, read once into a handle as a lifted container is.
        //
        // Only where the arm's value IS a read.  An arm that answers a call's own result
        // (`{ …; fresh(v) }`) owns that store, and the deps on its block are the JOIN's — the
        // other arm's view — so bound as a view here the result was released by nobody
        // (`@FR-O-Complete`).
        fn arm_tail(v: &Value) -> &Value {
            match v.unspan() {
                Value::Block(bl) => bl.operators.last().map_or(v, arm_tail),
                Value::Insert(ops) => ops.last().map_or(v, arm_tail),
                _ => v,
            }
        }
        if let Value::Block(bl) = src.unspan()
            && !bl.result.depend().is_empty()
            && !Self::copy_source_is_a_literal(src)
            && read(self, arm_tail(src))
        {
            let tp = Type::Optional(Box::new(Type::Reference(
                td,
                Deps::frame(bl.result.depend()),
            )));
            let v = self.create_unique("_ret_src", &tp);
            self.vars.defined(v);
            let path = std::mem::replace(src, Value::Var(v));
            return Some(crate::data::v_set(v, path));
        }
        // A bare user call (`find(t.right, k)` as the tail of a `-> S?`) is the read path of
        // length zero: rooted at the call, it binds the same way, and the copy tests what the
        // call answered.  Copied untested, a callee's `null` became a record of defaults
        // (@PLN236 P2-D2, `@FR-N-Road`: a whole-record copy tests its source).
        // Only a callee answering `S?`: a dense answer may be a view of an argument (`_ => n`),
        // which a local bound here would own and release (O-Borrow-Final 2660b), and it is
        // not the absent answer this binds for.
        let bare_call = matches!(src.unspan(), Value::Call(d, _)
            if !self.data.def(*d).name().starts_with("Op")
                && matches!(self.data.def(*d).returned(), Type::Optional(_)))
            && !crate::env_once!(std::env::var_os("LOFT_NO_RET_CALL_TEST").is_some());
        if !bare_call && !read(self, src) {
            return self.bind_call_block_source(td, src);
        }
        // The root of the read path: the first operand of each read, down to what it reads.
        fn root_of<'a>(p: &Parser, v: &'a Value) -> &'a Value {
            match v.unspan() {
                Value::Call(d, args) if !args.is_empty() && p.is_record_read(*d) => {
                    root_of(p, &args[0])
                }
                other => other,
            }
        }
        fn replace_root(p: &Parser, v: &mut Value, with: Value) -> Value {
            match v.unspan_mut() {
                Value::Call(d, args) if !args.is_empty() && p.is_record_read(*d) => {
                    replace_root(p, &mut args[0], with)
                }
                other => std::mem::replace(other, with),
            }
        }
        match root_of(self, src) {
            Value::Call(d, _) if !self.data.def(*d).name().starts_with("Op") => {
                let tp = self.data.def(*d).returned().without_deps();
                tp.heap_def_nr()?;
                let v = self.create_unique("_ret_root", &tp);
                self.vars.defined(v);
                let call = replace_root(self, src, Value::Var(v));
                Some(crate::data::v_set(v, call))
            }
            Value::Var(r) => {
                let r = *r;
                let tp = Type::Optional(Box::new(Type::Reference(td, Deps::frame1(r))));
                let v = self.create_unique("_ret_src", &tp);
                self.vars.defined(v);
                let path = std::mem::replace(src, Value::Var(v));
                Some(crate::data::v_set(v, path))
            }
            // A LIFTED container (`f(x)[i]`, `f(x).xs[i]`: the call bound to a temporary inside
            // an `inline_container` or an `inline ref copy` block) is a root of the same kind:
            // the temporary owns the store, so the path is read once into a handle that views
            // it, and the copy tests that handle.
            Value::Block(bl) if !bl.result.depend().is_empty() => {
                let tp = Type::Optional(Box::new(Type::Reference(
                    td,
                    Deps::frame(bl.result.depend()),
                )));
                let v = self.create_unique("_ret_src", &tp);
                self.vars.defined(v);
                let path = std::mem::replace(src, Value::Var(v));
                Some(crate::data::v_set(v, path))
            }
            _ => None,
        }
    }

    /// Is `v` a written `null` as a function's tail lowers it: a bare `Null`, the reference
    /// sentinel, or a `…FromNull()` conversion?  Asked of a TAIL only, never of lowered code
    /// inside a construct, so the sentinel cannot be a comprehension's loop; anything else
    /// answers no and the tail takes the delivery it took before.
    fn is_null_value(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::Null => true,
            Value::Call(d, a) if a.is_empty() => {
                let n = self.data.def(*d).name();
                n == "OpNullRefSentinel" || (n.starts_with("OpConv") && n.ends_with("FromNull"))
            }
            _ => false,
        }
    }

    /// A return copy's source that is a BLOCK answering a call's result is split so the copy
    /// can test it (@PLN236 P2-D2's `if`-arm form; copied untested, a callee's `null` became
    /// a record whose tag is 0, which a bound `== null` read as null and the call in place did
    /// not, P2-D3):
    /// - a block whose tail is a VARIABLE (the arm a join gives an owner, `{ __ref_1 = f(x,
    ///   __ref_1); __ref_1 }`) runs as a statement and the variable is the source — its owner
    ///   already releases the store, so nothing new holds it;
    /// - a block whose tail is the bare call of a `-> S?` reads the call once into a `τ?`
    ///   local that OWNS its answer, since nobody else holds it (a dense callee may answer a
    ///   view of its argument, and is not the absent answer this is for).
    ///
    /// - a block whose tail is a JOIN (a `??`) reads into a local that only views it.
    ///
    /// Any other block answers `None` and the copy stays as it was.  `LOFT_NO_RET_CALL_TEST=1`.
    fn bind_call_block_source(&mut self, td: u32, src: &mut Value) -> Option<Value> {
        fn tail(v: &Value) -> &Value {
            match v.unspan() {
                Value::Block(bl) => bl.operators.last().map_or(v, tail),
                Value::Insert(ops) => ops.last().map_or(v, tail),
                _ => v,
            }
        }
        /// Take the tail variable out of the innermost block that ends in it.
        fn take_tail_var(v: &mut Value) -> Option<u16> {
            let Value::Block(bl) = v.unspan_mut() else {
                return None;
            };
            match bl.operators.last().map(Value::unspan) {
                Some(Value::Var(w)) => {
                    let w = *w;
                    bl.operators.pop();
                    bl.result = Type::Void;
                    Some(w)
                }
                Some(Value::Block(_)) => {
                    let w = take_tail_var(bl.operators.last_mut()?)?;
                    bl.result = Type::Void;
                    Some(w)
                }
                _ => None,
            }
        }
        if !matches!(src.unspan(), Value::Block(_))
            || Self::copy_source_is_a_literal(src)
            || crate::env_once!(std::env::var_os("LOFT_NO_RET_CALL_TEST").is_some())
        {
            return None;
        }
        match tail(src) {
            Value::Var(_) => {
                let mut run = src.clone();
                let w = take_tail_var(&mut run)?;
                *src = Value::Var(w);
                Some(run)
            }
            Value::Call(d, _)
                if !self.data.def(*d).name().starts_with("Op")
                    && matches!(self.data.def(*d).returned(), Type::Optional(_)) =>
            {
                let tp = Type::Optional(Box::new(Type::Reference(td, Deps::default())));
                let v = self.create_unique("_ret_src", &tp);
                self.vars.defined(v);
                let path = std::mem::replace(src, Value::Var(v));
                Some(crate::data::v_set(v, path))
            }
            // A JOIN as the tail — a `??` block (`hit(c, k) ?? find(c.next, k)`) — answers an
            // arm another variable owns (its subject temp, an arm's work ref), so the local
            // only VIEWS it and is never freed.
            Value::If(..) => {
                let deps = match src.unspan() {
                    Value::Block(bl) => bl.result.depend(),
                    _ => Vec::new(),
                };
                let tp = Type::Optional(Box::new(Type::Reference(td, Deps::frame(deps))));
                let v = self.create_unique("_ret_src", &tp);
                self.vars.defined(v);
                self.vars.set_skip_free(v);
                let path = std::mem::replace(src, Value::Var(v));
                Some(crate::data::v_set(v, path))
            }
            _ => None,
        }
    }

    /// Is `d` a READ of a record out of a place — a field, an element, a keyed entry, a child
    /// record?  An element read has two spellings (`OpGetVector` with the element's size,
    /// `OpVectorRef` without), so the question is asked of the notion, not of a name's prefix.
    fn is_record_read(&self, d: u32) -> bool {
        self.data.def(d).name().starts_with("OpGet")
            || crate::use_analysis::is_projection_op(&self.data, d)
    }

    /// Is a return copy's source PROVEN present: a literal, a local that
    /// [`Self::record_local_may_be_absent`] clears, or an inline field path rooted at such a
    /// local — bare, or as the value of a block that holds nothing else (a branch arm's
    /// `{ code }`)?  Everything else may be absent: an element, a keyed entry, a child record,
    /// a call's answer, and whatever is read off one.
    fn copy_source_is_present(&self, src: &Value) -> bool {
        match src.unspan() {
            Value::Var(v) => !self.record_local_may_be_absent(*v),
            // An inline FIELD of a record that is there is there (`e.value` of a loop's `e`).
            Value::Call(d, args) if *d == self.data.def_nr("OpGetField") && args.len() == 3 => {
                self.copy_source_is_present(&args[0])
            }
            Value::Block(bl) if bl.name == "Object" => true,
            Value::Block(bl) if bl.operators.len() == 1 => {
                self.copy_source_is_present(&bl.operators[0])
            }
            _ => Self::copy_source_is_a_literal(src),
        }
    }

    /// Is a return copy's source a record LITERAL — the one source that cannot be absent?
    fn copy_source_is_a_literal(src: &Value) -> bool {
        match src.unspan() {
            Value::Block(bl) if bl.name == "Object" => true,
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(Self::copy_source_is_a_literal),
            Value::Insert(ops) => ops.last().is_some_and(Self::copy_source_is_a_literal),
            _ => false,
        }
    }

    /// loft#2384 — run a return copy's SOURCE before its buffer is minted when the source can
    /// LEAVE the function first: a `match` arm or a block with a `return` of its own.  The copy
    /// mints the buffer, then copies the source into it, so a `return` inside the source left
    /// that mint behind — the buffer is a parameter, so no free on the return path names it,
    /// and the caller frees only the result it is handed (`@FR-O-Complete`).  A pooled buffer
    /// (`@FR-R-Reuse`) hid it: the mint then refilled the caller's own store.  The source is
    /// read into a local (`_ret_src_N`) and the copy reads that, so only the path that copies
    /// mints.  A source with deps is a view, never freed (its owner releases what it views);
    /// one without owns its store, which the frame's exit releases.  A BRANCH that can leave
    /// is not bound here: `materialize_return_into` copies it arm by arm.
    fn bind_leaving_source(&mut self, td: u32, src: &mut Value) -> Option<Value> {
        if self.first_pass
            || matches!(self.data.def(self.context).def_type(), DefType::Generic)
            || self.data.is_type_var_placeholder(td)
        {
            return None;
        }
        let mut leaves = false;
        src.walk(&mut |n| {
            if matches!(n, Value::Return(_)) {
                leaves = true;
            }
        });
        if !leaves {
            return None;
        }
        let deps = match src.unspan() {
            Value::Block(bl) => bl.result.depend(),
            _ => Vec::new(),
        };
        // A source with no deps answers a store of its own (a call's fresh record,
        // `v_if(lc.code, …)` after the arm's early `return`): the local OWNS it, and the
        // frame's exit releases it after the copy.  Never freed, it leaked one record per
        // pass (the self-hosted elaborator's `pattern_cond`).  `LOFT_NO_RET_SRC_OWNS=1`
        // keeps every source a view.
        // Not an arm ending in a LITERAL: its record lies in the literal's own buffer, which the
        // frame releases — freed by the local too, it was freed twice.
        fn tail_is_literal(v: &Value) -> bool {
            match v.unspan() {
                Value::Block(bl) if bl.name == "Object" => true,
                Value::Block(bl) => bl.operators.last().is_some_and(tail_is_literal),
                Value::Insert(ops) => ops.last().is_some_and(tail_is_literal),
                Value::If(_, t, f) => tail_is_literal(t) || tail_is_literal(f),
                _ => false,
            }
        }
        let owns = deps.is_empty()
            && !tail_is_literal(src)
            && !crate::env_once!(std::env::var_os("LOFT_NO_RET_SRC_OWNS").is_some());
        let tp = Type::Optional(Box::new(Type::Reference(td, Deps::frame(deps))));
        let v = self.create_unique("_ret_src", &tp);
        self.vars.defined(v);
        if !owns {
            self.vars.set_skip_free(v);
        }
        let path = std::mem::replace(src, Value::Var(v));
        Some(crate::data::v_set(v, path))
    }

    /// Is `v` a BRANCH (or a block) one of whose arms ends in a local typed `τ?` — a leaf that
    /// may hold nothing at run time though it is no `null` literal?  A bare local is not asked
    /// (its own copy guards it); the arms of an `if` / `match` are, through their block and
    /// insert tails.
    fn branch_has_nullable_leaf(&self, v: &Value) -> bool {
        fn leaf(p: &Parser, v: &Value) -> bool {
            match v.unspan() {
                // A record local is such a leaf whatever its type: a dense one can hold the
                // `null` its parameter was handed (`@FR-N-Store`).
                // …and so is a field path rooted at one.
                Value::Var(_) | Value::Call(_, _) => p.copy_source_may_be_absent(v),
                // A literal's block ends in the buffer it just built, which is there.
                Value::Block(bl) if bl.name == "Object" => false,
                Value::Block(bl) => bl.operators.last().is_some_and(|x| leaf(p, x)),
                Value::Insert(ops) => ops.last().is_some_and(|x| leaf(p, x)),
                Value::If(_, t, f) => leaf(p, t) || leaf(p, f),
                _ => false,
            }
        }
        // A BLOCK ending in one is asked too — a `match` arm is `{ _mv_p = …; _mv_p }`, and
        // its local is assigned INSIDE the block, so only a copy of the block's own tail can
        // test it (a guard around the whole block would read it before the assignment).
        match v.unspan() {
            Value::If(_, t, f) => leaf(self, t) || leaf(self, f),
            Value::Block(bl) if bl.name == "Object" => false,
            Value::Block(bl) => bl.operators.last().is_some_and(|x| leaf(self, x)),
            Value::Insert(ops) => ops.last().is_some_and(|x| leaf(self, x)),
            _ => false,
        }
    }

    /// Can this LOWERED value's tail be a direct null — a null leaf reached through its
    /// blocks and the arms of its branches?  The question `materialize_return_into` asks
    /// before it copies.  [`Self::branch_yields_null`] asks it of a join's arms as they are
    /// parsed and does not know the `OpNullRefSentinel` a record's null arm has lowered to
    /// by now.  A nullable LOCAL is not counted: that copy guards it by itself.
    fn arms_yield_null(&self, v: &Value) -> bool {
        if self.arm_is_null(v) {
            return true;
        }
        match v.unspan() {
            Value::Block(bl) => bl.operators.last().is_some_and(|x| self.arms_yield_null(x)),
            Value::Insert(ops) => ops.last().is_some_and(|x| self.arms_yield_null(x)),
            Value::If(_, t, f) => self.arms_yield_null(t) || self.arms_yield_null(f),
            _ => false,
        }
    }

    /// Does this branch arm reduce to a `null` value (descending through the arm's
    /// block/insert tail)? A `null` vector arm lowers to `{ OpNullRefSentinel() }`,
    /// not a bare `Value::Null`, so both forms count. A nested `if` arm is NOT null
    /// — that's how enc's nested match-default is distinguished from maybe's direct
    /// `else null`.
    ///
    /// A `Return`/`Drop` wrapper is deliberately NOT descended: the question is what this
    /// value hands to the JOIN, and a `return` hands it nothing — it leaves the function.
    /// The `scopes`-side siblings (`is_null_terminal`, `return_has_null_arm`) ask the same
    /// null question about a return EXPRESSION, where that wrapper is the subject rather
    /// than an escape, and pass through it.
    fn arm_is_null(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::Null => true,
            Value::Call(d, _) => *d == self.data.def_nr("OpNullRefSentinel"),
            Value::Block(bl) => bl.operators.last().is_some_and(|x| self.arm_is_null(x)),
            Value::Insert(ops) => ops.last().is_some_and(|x| self.arm_is_null(x)),
            _ => false,
        }
    }

    /// #425 — if the return tail is a projection of a container held by a variable
    /// (a struct/enum FIELD `OpGetField(Var(base), …)`, or a TUPLE element
    /// `TupleGet(base, i)`, possibly wrapped in `Return`/`Block`), return the base var
    /// being projected. Used to decide whether the projected value's record is locally
    /// owned (and freed at scope exit) or caller-owned (a parameter).
    ///
    /// A tuple element is the same question in a different spelling: the read is a
    /// `Value` VARIANT rather than an op call, so it carries its base as a var NUMBER
    /// and never appears as `Call(OpGetField, [Var(base), …])`. Both spellings must
    /// answer, because the caller acts on the projection, not on how it is written.
    fn return_field_base_var(&self, tail: &Value) -> Option<u16> {
        match tail.unspan() {
            Value::Return(inner) | Value::Drop(inner) => self.return_field_base_var(inner),
            Value::TupleGet(base, _) => Some(*base),
            Value::Block(bl) => bl
                .operators
                .last()
                .and_then(|t| self.return_field_base_var(t)),
            Value::Insert(ops) => ops.last().and_then(|t| self.return_field_base_var(t)),
            Value::Call(d, args) if *d == self.data.def_nr("OpGetField") => {
                match args.first().map(Value::unspan) {
                    Some(Value::Var(b)) => Some(*b),
                    // @PLN85 (the chained field-of-local face) — a CHAINED
                    // projection (`return t.inner.value`) roots at the inner
                    // chain's base var (the #488/#489 recursion pattern).
                    // Single-hop-only here let the NRVO rename take `t` as
                    // the promotion candidate: the buffer was renamed onto
                    // the container local, the tail was DISCARDED, and
                    // native returned the typed null (interp survived via
                    // the eval-stack channel — a silent backend divergence
                    // LOFT_POISON made loud).
                    Some(inner @ Value::Call(bd, _)) if *bd == self.data.def_nr("OpGetField") => {
                        self.return_field_base_var(inner)
                    }
                    // An inline-ref capture block in base position
                    // (`mk().inner` captured to an owned `w` copy) roots at
                    // the block's tail var.
                    Some(inner @ (Value::Block(_) | Value::Insert(_))) => {
                        self.return_field_base_var(inner).or_else(|| {
                            if let Value::Block(bl) = inner
                                && let Some(Value::Var(w)) = bl.operators.last().map(Value::unspan)
                            {
                                Some(*w)
                            } else {
                                None
                            }
                        })
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// #425 sibling — is the return tail a heap-field projection of an INLINE
    /// CALL result (`return mk().value`), as opposed to a named local
    /// (`return d.value`)?  The base `mk()` is an owned temporary that scope
    /// analysis lifts to a `__lift_N` local and frees at scope exit; the
    /// projected sub-ref is a VIEW into it, so returning the projection as-is
    /// makes the buffer dangle (native re-reads the freed store → null
    /// sentinel; the `bound_field` workaround `t = mk(); return t.value`
    /// dodges it because the named local reaches `ref_return`'s copy leg).
    /// Returns `true` only for a DIRECT `OpGetField(Call(fn,…), …)` whose base
    /// is a plain function call — NOT a chained projection (`mk().a.b`, whose
    /// intermediate `Reference` is already materialised into a work-ref) and
    /// NOT a `Var`/parameter base (handled by `return_field_base_var`).  The
    /// caller copies the projected field into `__retbuf` via
    /// `materialize_view_return` so the field's record survives the lift's
    /// free — the same owned-copy `return d.value` already performs.
    /// @PLN85 2d — the tail delivers a fresh owned text from a NATIVE text-dest CALL,
    /// either as a bare `<call>` or an explicit `return <call>`.  `parse_block` binds
    /// it to a synthetic local so it promotes to a hidden `&text` caller buffer (the
    /// clean rebind shape).  Same predicate as `wrap_value_text_dest`; a forwarded
    /// USER fn is already promoted (excluded).  Peels `Span`/`Return`.
    fn native_text_call_tail(&self, tail: &Value) -> bool {
        match tail.unspan() {
            Value::Call(op, _) => {
                let def = self.data.def(*op);
                crate::text_calls::is_text_dest_def(def) || self.crosses_text_bridge(*op)
            }
            Value::Return(inner) => self.native_text_call_tail(inner),
            _ => false,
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
            // dead `Str` temporary (E0716) or drops the value and returns `()` (E0599),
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
    /// Bind-site analogue of `do_if_acc`'s tail promotion (the @P323 sibling, 2026-07-10).
    ///
    /// `q = <branch producing text>` must deliver PER ARM into `q`; it must never lower to
    /// `Set(q, <branch>)`.  Lowered as an expression, each arm emits `&*(callee(…))` — a
    /// borrow of the `Str` temporary the callee returned — and that temporary dies at the
    /// arm's `}`, so the consumer reads a dangling borrow.  Native rejects with **E0716**
    /// (`match` on a scalar subject) or **E0308** when the arms' Rust reps disagree (`if`,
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
    /// replaced) and native emitted an undeclared `var_q` (E0425).  The init defines the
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
    fn def_has_tret_attr(&self) -> bool {
        let def = self.data.def(self.context);
        def.attr_names
            .values()
            .any(|&a| def.attributes()[a].label().starts_with("___tret"))
    }

    /// The `__acc` twin of [`Self::def_has_tret_attr`] — did PASS 1 promote this function's
    /// text accumulator to a hidden `&text` parameter?  It is the whole pass-2 verdict
    /// (loft#1099): the accumulator changes the signature, so pass 2 must not reach a
    /// different answer than the one pass 1 already published to every caller.
    fn def_has_acc_attr(&self) -> bool {
        let def = self.data.def(self.context);
        def.attr_names
            .values()
            .any(|&a| def.attributes()[a].label().starts_with("___acc"))
    }

    fn tret_bind_ok(&self, tail: &Value, block: &[Value]) -> bool {
        let verdict = self.classify_text_return(tail, block);
        if !verdict.wants_tret_bind() {
            return false;
        }
        if matches!(
            verdict,
            TextReturn::Owned(OwnedVia::UserCall | OwnedVia::ViewOfLocalCall)
        ) {
            // Both depend on the callee's resolved return signature, so they are
            // forward-ref-UNSTABLE — promote ONLY for a backward-ref callee
            // (def_nr precedes this fn's), pass-stable on both passes.
            return Self::tail_call_op(tail)
                .is_some_and(|op| self.backward_ref_defnr(op) < self.context);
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
            if def.def_type() == DefType::Function
                && let Some(key) = crate::data::Data::split_key(def.name())
                    .filter(|k| k.kind == crate::data::KeyKind::Instance)
            {
                let tmpl = self.data.def_nr(key.rest);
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

    /// The root VAR an argument expression evaluates to — a bare `Var`, or the
    /// tail var of a value-`Block`/`Insert` (an inline composite construction
    /// `Pair{…}` lowers to a block whose last op is `Var(__ref_N)`).  Used by
    /// the `ViewOfLocalCall` classification to check whether the value backing a
    /// forward-borrowed param is a LOCAL built in this block.  `None` when the
    /// argument is not a simple var/composite (e.g. a literal or a call).
    pub(super) fn arg_root_var(arg: &Value) -> Option<u16> {
        match arg.unspan() {
            Value::Var(v) => Some(*v),
            Value::Block(bl) => bl.operators.last().and_then(Self::arg_root_var),
            Value::Insert(ops) => ops.last().and_then(Self::arg_root_var),
            Value::Return(inner) | Value::Drop(inner) => Self::arg_root_var(inner),
            _ => None,
        }
    }

    /// Peel `Span`/`Return` wrappers off an owned tail value, returning the inner
    /// call (spans dropped — codegen-irrelevant).  Used by the 2d bind to lift the
    /// call out of `return <call>` before rebinding it to `__tret`.
    fn peel_to_inner_call(v: Value) -> Value {
        match v {
            Value::Span(b) => Self::peel_to_inner_call(b.1),
            Value::Return(inner) => Self::peel_to_inner_call(*inner),
            other => other,
        }
    }

    /// H12 — true when the returned expression **projects into** something the
    /// callee owns rather than *being* it: a field (`OpGetField`) or element
    /// (`OpGetVector`) read whose base spine reaches a non-argument LOCAL, or an
    /// inline CALL's temporary.
    ///
    /// That distinction is what makes a `Rename` delivery sound or not. Renaming the
    /// tail's work-ref onto the caller's return buffer delivers the value only when
    /// the tail IS that work-ref; when it merely points *inside* it, the record lives
    /// in a store the callee frees at scope exit, so it must be copied into the buffer
    /// first ([`materialize_view_return`](Self::materialize_view_return)).
    ///
    /// Replaces the narrower `return_field_base_is_call`, which saw only one corner of
    /// it — the field-off-a-call case (H9).  The element case had no predicate at all —
    /// `return b.cells[i]` and its implicit-tail twin both handed the caller a
    /// uniformly-null record, which a consumer reads as "absent" rather than
    /// "broken" (moros H12: an unwritten world cell and a dead one became
    /// indistinguishable).
    ///
    /// An ARGUMENT-rooted projection is deliberately excluded: the caller owns that
    /// store, so the view outlives the call and the dep-driven path already handles it.
    /// What a projection's BASE really is, seen through the wrappers a base arrives in.
    ///
    /// `container_dep` (loft#889) binds an inline call to a work-ref and leaves a block
    /// whose result is that ref, so the base of `make_bag().h[k]` is a Block where the
    /// walkers expect the `Var`.  Reading it as neither a var nor a call answered "this
    /// projection is rooted at nothing", and the field was delivered as if it owned what
    /// it points at.
    fn projection_base(v: &Value) -> &Value {
        match v.unspan() {
            Value::Block(bl) => bl.operators.last().map_or(v, Self::projection_base),
            Value::Insert(ops) => ops.last().map_or(v, Self::projection_base),
            other => other,
        }
    }

    /// `(H-Copy-Lease)` at a `return`: does the function hand out a COPY of a value of a type that
    /// declares `OpCopy` — a parameter, a member (`s.h`, `v[i]`, `t.0`), or a local that views
    /// one?  `(H-Move)` makes each of those a copy, and the lowering would hand the caller a view
    /// of the original instead, which takes no lease.  So the value is materialised into the
    /// return buffer, where the copy is a site the lease pass follows with the hook.  A local the
    /// function owns MOVES out and is not copied — a local promoted onto the buffer carries a dep
    /// without viewing anything, so the test is [`Self::var_views_an_argument`], not a dep list, and
    /// a local promoted onto the hidden return buffer is an argument by slot only
    /// ([`Self::is_hidden_param`]);
    /// a join is judged per arm at its own copies.
    fn return_copies_a_leasing_value(&self, tail: &Value) -> bool {
        let leases = self
            .data
            .def(self.context)
            .returned()
            .base()
            .heap_def_nr()
            .is_some_and(|d| crate::lease::leases_whole(&self.data, d));
        if !leases {
            return false;
        }
        let (get_field, get_vector) = (
            self.data.def_nr("OpGetField"),
            self.data.def_nr("OpGetVector"),
        );
        match tail.unspan() {
            Value::Return(inner) => self.return_copies_a_leasing_value(inner),
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|t| self.return_copies_a_leasing_value(t)),
            Value::Insert(ops) => ops
                .last()
                .is_some_and(|t| self.return_copies_a_leasing_value(t)),
            Value::Var(v) => {
                *v < self.vars.count()
                    && !self.vars.is_compiler_generated(*v)
                    && ((self.vars.is_argument(*v) && !self.is_hidden_param(*v))
                        || self.var_views_an_argument(*v))
            }
            Value::TupleGet(..) => true,
            Value::Call(d, _) => *d == get_field || *d == get_vector,
            // A join copies on the arms that do; [`Self::materialize_view_return`] copies those
            // arms alone, so a fresh arm is handed up as the value it already is.
            Value::If(_, t, f) => {
                self.return_copies_a_leasing_value(t) || self.return_copies_a_leasing_value(f)
            }
            _ => false,
        }
    }

    /// Is the value a return hands out a JOIN — an `if` at its tail, through blocks?
    fn return_tail_is_join(tail: &Value) -> bool {
        match tail.unspan() {
            Value::Return(inner) => Self::return_tail_is_join(inner),
            Value::Block(bl) => bl.operators.last().is_some_and(Self::return_tail_is_join),
            Value::Insert(ops) => ops.last().is_some_and(Self::return_tail_is_join),
            Value::If(..) => true,
            _ => false,
        }
    }

    /// loft#1977 — does the tail hand up the record a stored `reference<T>` names (an
    /// `OpGetDbRef` read, on any arm)?  That record's store belongs to whatever holds it, not
    /// to this frame or an argument, so `@FR-F-Ret`'s fresh value is a copy made here.
    fn return_reads_a_stored_reference(&self, tail: &Value) -> bool {
        self.reads_a_stored_reference(tail, &mut Vec::new())
    }

    /// [`Self::return_reads_a_stored_reference`] with the variables a block of the tail bound
    /// to such a read: `h.link ?? S { … }` binds the read to its `__ncc` local and hands the
    /// local up on the arm where it is set (loft#2511).
    fn reads_a_stored_reference(&self, tail: &Value, bound: &mut Vec<u16>) -> bool {
        match tail.unspan() {
            Value::Return(inner) | Value::Drop(inner) => {
                self.reads_a_stored_reference(inner, bound)
            }
            Value::Block(bl) => self.ops_read_a_stored_reference(&bl.operators, bound),
            Value::Insert(ops) => self.ops_read_a_stored_reference(ops, bound),
            Value::If(_, t, f) => {
                self.reads_a_stored_reference(t, bound) || self.reads_a_stored_reference(f, bound)
            }
            Value::Call(d, _) => *d == self.data.def_nr("OpGetDbRef"),
            Value::Var(v) => bound.contains(v),
            _ => false,
        }
    }

    fn ops_read_a_stored_reference(&self, ops: &[Value], bound: &mut Vec<u16>) -> bool {
        let Some((tail, before)) = ops.split_last() else {
            return false;
        };
        let mark = bound.len();
        for op in before {
            if let Value::Set(v, rhs) = op.unspan() {
                if self.reads_a_stored_reference(rhs, bound) {
                    bound.push(*v);
                } else {
                    bound.retain(|b| b != v);
                }
            }
        }
        let hit = self.reads_a_stored_reference(tail, bound);
        bound.truncate(mark.min(bound.len()));
        hit
    }

    fn return_projects_into_local(&self, tail: &Value) -> bool {
        self.projects_into_local(tail, false)
    }

    /// [`Self::return_projects_into_local`], with `every_arm` asking the arms of a join
    /// whatever the return — the question the empty-dep leg of the selector asks, where no
    /// copy leg will copy the arms (loft#2289).
    fn projects_into_local(&self, tail: &Value, every_arm: bool) -> bool {
        let (get_field, get_vector) = (
            self.data.def_nr("OpGetField"),
            self.data.def_nr("OpGetVector"),
        );
        match tail.unspan() {
            Value::Return(inner) | Value::Drop(inner) => self.projects_into_local(inner, every_arm),
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|t| self.projects_into_local(t, every_arm)),
            Value::Insert(ops) => ops
                .last()
                .is_some_and(|t| self.projects_into_local(t, every_arm)),
            // An ARM of the tail is a tail too — `if take { t.l } else { null }` hands up
            // `t.l` on one path.  A function WITH a return buffer copies every arm into it
            // through `ref_return`'s copy leg, so only the buffer-less return (`-> S?`, a
            // nullable record has no buffer) asks here, and it materialises per arm
            // (loft#1337, @FR-F-Ret).
            // …and a NULLABLE return with a buffer (loft#1934): that copy leg does not peel
            // the `?` — copying a `null` arm into the buffer would answer a record — so its
            // arms are asked here as well and materialised per arm, a null arm left null.
            Value::If(_, t, f)
                if every_arm
                    || self.return_buffer().is_none()
                    || matches!(self.data.def(self.context).returned(), Type::Optional(_)) =>
            {
                self.projects_into_local(t, every_arm) || self.projects_into_local(f, every_arm)
            }
            // A TUPLE element read is a projection like the two op calls below, spelled as
            // a `Value` variant: it carries its base as a var NUMBER, so no call pattern
            // can see it. Rooted at a local, its store dies at scope exit like any other.
            Value::TupleGet(base, _) => !self.vars.is_argument(*base),
            Value::Call(d, args) if *d == get_field || *d == get_vector => {
                match args.first().map(Self::projection_base) {
                    // Rooted at a local: freed at scope exit, so the projection dangles.
                    Some(Value::Var(base)) => !self.vars.is_argument(*base),
                    // A field of a tuple element (`t.0.items`) roots at the tuple local.
                    Some(Value::TupleGet(base, _)) => !self.vars.is_argument(*base),
                    // A chained projection — recurse to find the root.
                    Some(inner @ Value::Call(bd, _)) if *bd == get_field || *bd == get_vector => {
                        self.return_projects_into_local(inner)
                    }
                    // A child record is read in its host's store (`is_projection_op`): an
                    // out-of-line field roots where its host does.
                    Some(Value::Call(bd, ba))
                        if ba.len() == 1 && self.data.def(*bd).name() == "OpRefFromChildRec" =>
                    {
                        self.return_projects_into_local(&ba[0])
                    }
                    // An inline call's result is an owned temporary (`__lift_N`), freed
                    // on the way out — the H9 case.
                    Some(Value::Call(_, _)) => true,
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// loft#1468 — do the tail's bindings BORROW an argument's store?
    ///
    /// The `ls` twin of [`Self::return_views_a_caller_store`], and the one that fires for the
    /// filed shape: a `match` arm binds the element to `a` and the tail is then the bare `a`,
    /// so no projection is visible AT the tail and the fact lives in the binding's dep list
    /// instead.  `@FR-F-Ret` asks for a fresh value however the callee spelled the route to it.
    ///
    /// The mirror of [`Self::return_views_local`], which asks the same question about a LOCAL
    /// root and copies for the other reason — that one dangles, this one aliases.
    fn return_views_an_argument(&self, ls: &[u16]) -> bool {
        // `&T` is `(F-Ret)`'s own exception: it exists to hand out a view, so materialising one
        // would BE the defect.  Through `base()`, which peels the `?` and not the `&` — the
        // question is about the route, and `@FR-N-Shape` asks only that `τ` and `τ?` answer
        // alike.
        if matches!(
            self.data.def(self.context).returned().base(),
            Type::RefVar(_)
        ) {
            return false;
        }
        ls.iter().any(|&v| self.var_views_an_argument(v))
    }

    fn site_value_ref(&self, tail: &Value) -> Option<u16> {
        match tail.unspan() {
            Value::Var(v) => Some(*v),
            Value::Return(inner) => self.site_value_ref(inner),
            Value::Block(bl) => bl.operators.last().and_then(|t| self.site_value_ref(t)),
            Value::Call(d, args) => {
                let def = self.data.def(*d);
                let i = def.attributes().iter().position(|a| {
                    a.hidden
                        && matches!(
                            &a.typedef,
                            Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
                        )
                })?;
                match args.get(i).map(Value::unspan) {
                    Some(Value::Var(v)) => Some(*v),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Rewrite a chained return site whose tail is a bare `call(..., w)`
    /// into the canonical NRVO pair `{ w = call(..., w); w }`.  A bare
    /// call tail only delivers its value via eval-stack-top — interp reads
    /// it, but scopes' `returned_var` sees no `Var`, so the fn epilogue
    /// emits `Return(Null)` and native returns the null sentinel.  The
    /// `Set` is a same-store self-assign at runtime (the call already
    /// wrote into `w`'s buffer — the @P377 no-op shape every consumer
    /// understands); a plain `{ call; w }` block would instead make the
    /// call a DISCARD whose result the witness machinery frees.
    /// @PLN85 — true iff a return tail's terminal value is a `match`/`if`,
    /// descending through `Insert`/`Block`/`Span`/`Return` wrappers.
    fn tail_terminal_is_branch(v: &Value) -> bool {
        match v.unspan() {
            Value::If(_, _, _) => true,
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(Self::tail_terminal_is_branch),
            Value::Insert(ops) => ops.last().is_some_and(Self::tail_terminal_is_branch),
            Value::Return(inner) | Value::Drop(inner) => Self::tail_terminal_is_branch(inner),
            _ => false,
        }
    }

    /// #437 + c5/#448 residual — the fresh-local vector deps of a tail expression
    /// that OWNS a fresh store: a named non-argument local vector (#437), OR a
    /// literal / comprehension whose block result owns a `__vdb` store (every dep
    /// a non-argument local — the c5 residual). `None` if it borrows an argument,
    /// already delivers into `__retbuf` (its dep is the hidden buffer arg), or
    /// isn't a fresh-owned vector. The precondition for renaming its store onto
    /// `__retbuf` so the fn delivers via NRVO instead of returning a bare store an
    /// NRVO caller's chain would orphan.
    fn fresh_owned_vector_deps(&self, v: &Value) -> Option<Vec<u16>> {
        match v.unspan() {
            // #437 — a named non-argument local vector with a backing store.
            //
            // loft#938 — `ret_promo_base`, because the LOCAL's own type carries the `?` too.
            // `v = src(i); return v;` from a `-> vector<T>?` types `v` as
            // `Optional(Vector(…, [__ref_1]))`, which matched no arm here, so the tail
            // intercept in `block_result` never fired and `ref_return` was never reached at
            // ALL for that function — no `LOFT_TRACE_RETPROMO` line, the `returned` deps left
            // empty, and the callee handing back its own `__ref_1` store while the caller's
            // `__retbuf` stayed untouched and was freed empty.  Every neighbouring gate had
            // already been peeled (six of them); this one is on the RETURNED VALUE rather
            // than on the return TYPE, which is why it outlived the sweep that fixed them.
            // Identity while `LOFT_NULLABLE_RETBUF` is off.
            // loft#1101 — `!d.is_empty()` reads @FR-O-Proxy as "has a backing store", and a
            // VIEW of another local reads non-empty too (`e = vv[0]; return e;` deps on
            // `vv`).  This arm answers with the local's DEPS, which for an owner is its
            // own mint — the store to rename — and for a view is somebody else's store:
            // `vv`, a `vector<vector<T>>` container, was renamed onto the `vector<T>`
            // -shaped `__retbuf` and the store it abandoned leaked one per call.  A view
            // owns nothing to rename (@FR-O-Move), so it is not this arm's answer; it is
            // `tail_ret_view_local`'s, which delivers it by COPY instead.
            Value::Var(o)
                if self.vars.exists(*o)
                    && !self.vars.is_argument(*o)
                    && !self.var_views_local(*o)
                    && matches!(self.vars.tp(*o).ret_promo_base(), Type::Vector(_, d) if !d.is_empty()) =>
            {
                let Type::Vector(_, d) = self.vars.tp(*o).ret_promo_base() else {
                    unreachable!()
                };
                Some(d.iter().copied().collect())
            }
            // c5 residual — a fresh literal / comprehension block that owns its
            // store. Every dep must be a non-argument local; this excludes a block
            // already delivering into `__retbuf` (whose dep is the hidden buffer
            // arg) and an arg / struct-field borrow (copied, not renamed).
            Value::Block(bl) => match bl.result.ret_promo_base() {
                Type::Vector(_, d)
                    if !d.is_empty()
                        && d.iter()
                            .all(|&x| self.vars.exists(x) && !self.vars.is_argument(x)) =>
                {
                    Some(d.iter().copied().collect())
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// loft#1101 — the VIEW counterpart of [`fresh_owned_vector_deps`](Self::fresh_owned_vector_deps)
    /// for an explicit `return <local>` tail: a named non-argument local that BORROWS
    /// another local's store (`vv = […]; e = vv[0]; return e;`).  Reads the same two
    /// facts the promotion ladder's rung does — the dep list, and the statement that
    /// defined the local — so the explicit and implicit spellings cannot disagree.
    ///
    /// It answers the LOCAL ITSELF rather than that local's deps, and the difference is
    /// the whole point.  An owner's deps ARE the store to rename onto `__retbuf`; a
    /// view's deps are the store somebody else owns, so handing them over renames a
    /// container onto an element-shaped buffer and orphans what it abandoned.  Naming
    /// the local instead puts the explicit-return spelling on exactly the candidate the
    /// IMPLICIT tail already uses (`ls = ["e"]`), where the promotion ladder's
    /// `var_views_local` rung declines the rename and `Bind` copies the view into the
    /// buffer — value semantics, @FR-O-Move.
    ///
    /// Answering `None` here instead is not the same thing and was measured: with no
    /// candidate the `return` is never stripped, the vector arm below never delivers it,
    /// and the signature stays a BARE vector — the pre-#437 shape whose NRVO caller
    /// chains into a buffer the callee never writes, so `--native` answered an empty
    /// vector while the interpreter looked clean.
    fn tail_ret_view_local(&self, body: &[Value], v: &Value) -> Option<Vec<u16>> {
        match v.unspan() {
            Value::Var(o)
                if self.vars.exists(*o)
                    && !self.vars.is_argument(*o)
                    && (self.var_views_local(*o)
                        || self.var_defined_by_projection(body, *o)
                        || self.call_bound_view_of_argument(body, *o))
                    && matches!(self.vars.tp(*o).ret_promo_base(), Type::Vector(_, _)) =>
            {
                Some(vec![*o])
            }
            _ => None,
        }
    }

    /// `@FR-F-Ret`, loft#2692 — does local `o`'s dep list name a VISIBLE argument?  Such a
    /// local may be a view of the caller's store (`x = later(p)`, `later` publishing a borrow
    /// of its argument), so it is no fresh owner whose deps can be renamed onto the buffer:
    /// handed over as `["p"]`, the explicit `return x` was published as a borrow of `p` while
    /// the run that answered a fresh vector returned a store the frame then freed.  A hidden
    /// argument (the return buffer itself) is not a view of anything the caller passed.
    ///
    /// Only a local some assignment binds from a CALL: a projection or an alias of the argument
    /// itself (`e = v[i]`, `x = p`) is a definite view and keeps its borrow (`@FR-O-Move`); the
    /// call is what may answer a store of this frame's instead.
    fn call_bound_view_of_argument(&self, body: &[Value], o: u16) -> bool {
        fn any_call_def(node: &Value, v: u16) -> bool {
            match node.unspan() {
                Value::Set(w, rhs) if *w == v => matches!(rhs.unspan(), Value::Call(_, _)),
                Value::Insert(ops) => ops.iter().any(|x| any_call_def(x, v)),
                Value::Block(bl) => bl.operators.iter().any(|x| any_call_def(x, v)),
                Value::If(_, t, e) => any_call_def(t, v) || any_call_def(e, v),
                Value::Set(_, rhs) => any_call_def(rhs, v),
                _ => false,
            }
        }
        let attrs = self.data.def(self.context).attributes();
        matches!(self.vars.tp(o).ret_promo_base(), Type::Vector(_, d) if d.iter().any(|&a| {
            self.vars.is_argument(a) && attrs.get(a as usize).is_some_and(|at| !at.hidden)
        })) && body.iter().any(|s| any_call_def(s, o))
    }

    /// #448 — is the fn's `returned` type already classified to deliver into the
    /// hidden return-buffer attribute `buf_attr`? When so, EVERY return path must
    /// deliver into `__retbuf`, or the caller's buffer free orphans a path that
    /// builds its own store. The precondition for the copy-into-buffer rewrite of
    /// a fresh-local tail (so it does not re-derive / overwrite the classification).
    fn returned_uses_buffer(&self, buf_attr: u16) -> bool {
        // loft#938 — a nullable collection return carries the same dep under its `?`, so
        // ask the base.  Identity while `LOFT_NULLABLE_RETBUF` is off.
        matches!(
            self.data.def(self.context).returned().ret_promo_base(),
            Type::Vector(_, d) if d.contains(&buf_attr)
        )
    }

    /// #448 — does any statement BEFORE the tail contain a `return` that already
    /// DELIVERS into the return buffer `buf` (its value's terminal is the `__retbuf`
    /// var — the lowered shape of an early `return <call>` that NRVO-adopted into
    /// the buffer)? This is the precise precondition for COPYING a fresh-local tail
    /// into `__retbuf`: the buffer is already TAKEN, so `tail_ret_local` cannot
    /// RENAME the tail onto it. When NO early return delivers the buffer (e.g. the
    /// stdlib `split_text`'s early `return [self]` literal, or a plain single-return
    /// fn), the tail must still be renamed — copying it instead orphans the original
    /// store (the 104-split-text regression). Stays within this fn's own control
    /// flow (does not descend into nested fn / closure bodies).
    fn body_has_buffer_return(stmts: &[Value], buf: u16) -> bool {
        fn terminal_is_buf(v: &Value, buf: u16) -> bool {
            match v.unspan() {
                Value::Var(o) => *o == buf,
                Value::Block(bl) => bl.operators.last().is_some_and(|x| terminal_is_buf(x, buf)),
                Value::Insert(ops) => ops.last().is_some_and(|x| terminal_is_buf(x, buf)),
                _ => false,
            }
        }
        fn walk(v: &Value, buf: u16) -> bool {
            match v.unspan() {
                Value::Return(inner) => terminal_is_buf(inner, buf),
                Value::Drop(inner) => walk(inner, buf),
                Value::If(_, t, f) => walk(t, buf) || walk(f, buf),
                Value::Block(bl) => bl.operators.iter().any(|x| walk(x, buf)),
                Value::Insert(ops) => ops.iter().any(|x| walk(x, buf)),
                _ => false,
            }
        }
        stmts.iter().any(|s| walk(s, buf))
    }

    /// Rewrite a tail whose terminal is a bare local `v` — through spans and a `return` —
    /// into `if OpVectorIsNull(v) { null } else { v }`, the branch
    /// [`Self::materialize_vector_arms_into`] delivers one arm at a time.  `false` when the
    /// terminal is not a bare local, and the tail is left as it was.
    /// Every arm of a branch that ends in a nullable vector local other than the buffer `w`
    /// is split on that local's null test (`split_nullable_vector_tail`, per arm).  An arm
    /// already split is left as it is.
    fn split_nullable_vector_arms(
        &self,
        op: &mut Value,
        w: u16,
        is_null_nr: u32,
        sentinel_nr: u32,
    ) {
        match op {
            Value::Span(sp) => {
                self.split_nullable_vector_arms(&mut sp.1, w, is_null_nr, sentinel_nr)
            }
            Value::Return(inner) | Value::Drop(inner) => {
                self.split_nullable_vector_arms(inner, w, is_null_nr, sentinel_nr);
            }
            Value::If(cond, then_arm, else_arm) => {
                let split_already = matches!(cond.unspan(), Value::Call(d, _) if *d == is_null_nr)
                    && matches!(then_arm.unspan(), Value::Call(d, args) if *d == sentinel_nr && args.is_empty());
                if !split_already {
                    self.split_nullable_vector_arms(then_arm, w, is_null_nr, sentinel_nr);
                    self.split_nullable_vector_arms(else_arm, w, is_null_nr, sentinel_nr);
                }
            }
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last_mut() {
                    self.split_nullable_vector_arms(last, w, is_null_nr, sentinel_nr);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    self.split_nullable_vector_arms(last, w, is_null_nr, sentinel_nr);
                }
            }
            Value::Var(v)
                if *v != w
                    && matches!(self.vars.tp(*v), Type::Optional(_))
                    && matches!(self.vars.tp(*v).base(), Type::Vector(_, _)) =>
            {
                Self::split_nullable_vector_tail(op, is_null_nr, sentinel_nr);
            }
            _ => {}
        }
    }

    /// Is `tail`'s value never null: a block or a variable whose own type has no `?`?
    /// Anything else (a call, a branch) answers `false`, so the caller keeps its null path.
    /// The one variable an element-read tail (`vv[0]`, `vv[k]`) views, when the tail is such a
    /// read: `None` for anything else, a call or a local included, which have legs of their own.
    fn vector_view_tail_root(&self, tail: &Value) -> Option<u16> {
        if crate::env_once!(std::env::var_os("LOFT_NO_VIEW_TAIL_BIND").is_some()) {
            return None;
        }
        let v = match tail {
            Value::Span(b) => return self.vector_view_tail_root(&b.1),
            Value::Return(inner) => return self.vector_view_tail_root(inner),
            Value::Call(d, _) if self.data.def(*d).name() == "OpGetField" => tail,
            _ => return None,
        };
        let roots = crate::use_analysis::view_root_slots(&self.data, v)?;
        match roots.as_slice() {
            [r] if *r < self.vars.count() => Some(*r),
            _ => None,
        }
    }

    /// The value a tail answers, taken out of its `Return`/`Span` wrapping.
    fn take_tail_value(tail: &mut Value) -> Value {
        match tail {
            Value::Span(b) => Self::take_tail_value(&mut b.1),
            Value::Return(inner) => Self::take_tail_value(inner),
            other => std::mem::replace(other, Value::Null),
        }
    }

    fn tail_cannot_be_null(&self, tail: &Value) -> bool {
        match tail {
            Value::Span(b) => self.tail_cannot_be_null(&b.1),
            Value::Return(inner) => self.tail_cannot_be_null(inner),
            Value::Block(bl) => !matches!(bl.result, Type::Optional(_) | Type::Unknown(_)),
            Value::Var(v) => !matches!(self.vars.tp(*v), Type::Optional(_)),
            _ => false,
        }
    }

    fn split_nullable_vector_tail(tail: &mut Value, is_null_nr: u32, sentinel_nr: u32) -> bool {
        match tail {
            Value::Span(b) => Self::split_nullable_vector_tail(&mut b.1, is_null_nr, sentinel_nr),
            Value::Return(inner) => {
                Self::split_nullable_vector_tail(inner, is_null_nr, sentinel_nr)
            }
            Value::Var(v) => {
                let v = *v;
                *tail = Value::If(
                    Box::new(Value::Call(is_null_nr, vec![Value::Var(v)])),
                    Box::new(Value::Call(sentinel_nr, Vec::new())),
                    Box::new(Value::Var(v)),
                );
                true
            }
            _ => false,
        }
    }

    /// @PLN85 cluster II — PER-ARM, native-safe vector NRVO delivery. Descends a
    /// `match`/`if` to each arm's terminal local-vector `Var` and rewrites it to
    /// `Insert([OpClearVector(w), OpAppendVector(w, <local>, rec_tp),
    /// OpFreeRef(<local's __vdb dep>)…, w])`: the arm's element copy is delivered
    /// into the caller's return buffer `w`, the now-dead local backing store is
    /// freed, and the arm yields `w`. So the `If` yields `w` (a hidden param) from
    /// every arm — a return-`if` the native generator already handles — and the
    /// append source is a bare `Var` (not an `if`, which native can't scope in
    /// expression position). This delivers into the eager `__retbuf` work-ref store
    /// (fixing the interp orphan leak) while staying native-compilable. `null` arms
    /// (an exhaustive match's unreachable fall-through) are left untouched.
    fn materialize_vector_arms_into(&mut self, elm: &Type, op: &mut Value, w: u16) -> bool {
        // `@FR-N-Shape` — an arm answering a NULLABLE vector local into a `vector<T>?` result
        // answers null where the local holds null, as a bare nullable tail does
        // (`split_nullable_vector_tail`).  Copied into the buffer, its absence became an EMPTY
        // vector: `if c { r } else { m = f(); return m }` answered `[]` for a null `m`, in
        // silence on both backends.
        if matches!(self.data.def(self.context).returned(), Type::Optional(_)) {
            let is_null = self.data.def_nr("OpVectorIsNull");
            let sentinel = self.data.def_nr("OpNullRefSentinel");
            self.split_nullable_vector_arms(op, w, is_null, sentinel);
        }
        let mut consumed = Vec::new();
        self.materialize_vector_arms_collect(elm, op, w, &mut consumed)
    }

    /// Insert `OpFreeRef(local)` into an arm that did NOT consume `local` — the
    /// cross-arm half of the owned-fresh consume below: the preamble owned-init
    /// allocates the local's store on EVERY path, so the path that never appends
    /// from it must still free it (an already-freed/null ref free is a no-op).
    fn push_arm_free(&mut self, arm: &mut Value, local: u16) {
        let free = self.cl("OpFreeRef", &[Value::Var(local)]);
        match arm {
            Value::Span(b) => self.push_arm_free(&mut b.1, local),
            Value::Insert(ops) if !ops.is_empty() => {
                ops.insert(ops.len() - 1, free);
            }
            Value::Block(bl) if !bl.operators.is_empty() => {
                let n = bl.operators.len() - 1;
                bl.operators.insert(n, free);
            }
            other => {
                let value = std::mem::replace(other, Value::Null);
                *other = Value::Insert(vec![free, value]);
            }
        }
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn materialize_vector_arms_collect(
        &mut self,
        elm: &Type,
        op: &mut Value,
        w: u16,
        consumed: &mut Vec<u16>,
    ) -> bool {
        match op {
            Value::Span(b) => self.materialize_vector_arms_collect(elm, &mut b.1, w, consumed),
            Value::Return(inner) | Value::Drop(inner) => {
                self.materialize_vector_arms_collect(elm, inner, w, consumed)
            }
            Value::If(_, t, f) => {
                let mut ct = Vec::new();
                let mut cf = Vec::new();
                let a = self.materialize_vector_arms_collect(elm, t, w, &mut ct);
                let b2 = self.materialize_vector_arms_collect(elm, f, w, &mut cf);
                // An owned-fresh local consumed in ONE arm was preamble-allocated on
                // BOTH paths — free it on the sibling path too, else that path leaks
                // the untouched store (the `?? [literal]` then-path).
                for &l in &ct {
                    if !cf.contains(&l) {
                        self.push_arm_free(f, l);
                    }
                }
                for &l in &cf {
                    if !ct.contains(&l) {
                        self.push_arm_free(t, l);
                    }
                }
                consumed.append(&mut ct);
                consumed.append(&mut cf);
                a || b2
            }
            // loft#1491 — an arm that BINDS the buffer from a call before yielding it
            // (`{ buf = head(n); buf }`) has rebound `w` to the call's OWN `__ref_N`, so
            // the `Var(w)` tail below is no longer the buffer it names: the callee filled
            // one store, the caller handed in another, and the one the caller never
            // adopts is orphaned — one leaked store per call, on both backends.  The same
            // arm written as a bare `{ head(n) }` is clean, which is what says the value
            // is right and only the DELIVERY is wrong.
            //
            // `nrvo_collapse_tail_set` is the fix and already exists: it redirects a
            // `Set(cv, Call(…))` whose callee takes a hidden return buffer to deliver
            // into `cv` itself.  It was reached only at the FUNCTION tail, and this is the
            // same shape one block down.  Asking it here needs no new rule — its own
            // step (1) declines every block whose tail is not `Var(w)`, so passing `[w]`
            // gates it to exactly the arm this is for.
            Value::Block(bl) => {
                let mut ops = std::mem::take(&mut bl.operators);
                self.nrvo_collapse_tail_set(&mut ops, &[w]);
                bl.operators = ops;
                bl.operators.last_mut().is_some_and(|last| {
                    self.materialize_vector_arms_collect(elm, last, w, consumed)
                })
            }
            Value::Insert(ops) => {
                let mut taken = std::mem::take(ops);
                self.nrvo_collapse_tail_set(&mut taken, &[w]);
                *ops = taken;
                ops.last_mut().is_some_and(|last| {
                    self.materialize_vector_arms_collect(elm, last, w, consumed)
                })
            }
            // A local whose value is a VIEW OF `w` — `_vec_N: vector<T>["__vdb_1"]` where
            // `__vdb_1` IS the buffer — already holds its answer in the buffer, so it is
            // `w` one indirection down and the `*v != w` guard above does not see it.
            // Delivering it emits `OpClearVector(w); OpAppendVector(w, v)`, which empties
            // the buffer before appending it to itself (the arm answered `[]`), and the
            // dep-free leg below then frees `w` — the CALLER's store.  Leave it alone.
            // `.base()`, so a NULLABLE vector local is the same arm: `return b ?? [4]` yields
            // `b: vector<T>?` on the present path, and read as `Type::Optional` it fell past
            // this leg and was handed back AS IS — a vector living in the frame's own store,
            // which the caller never adopts and nothing frees (one leaked store per call, on
            // the interpreter alone, so `(O-NoDiverge)` with it).  The value is right either
            // way; only the DELIVERY was missing (loft#1618).
            // loft#1936 — an arm answering a top-level vector CONSTANT answers a view of the
            // write-locked constant store, which is not the buffer: it is delivered as a copy,
            // as an arm answering a local is.  Left as it was, the arm handed the constant
            // itself back, and a caller filling a FIELD through the buffer read the field
            // empty on `--native` (`S { t: vif(1) }.t` gave `[]`).  Nothing is freed: the
            // constant store is no frame's.
            Value::Call(..) if self.is_const_view(op) => {
                let view = std::mem::replace(op, Value::Null);
                let rec_tp = self.append_elem_tp(elm);
                let clear = self.cl("OpClearVector", &[Value::Var(w)]);
                let append = self.cl("OpAppendVector", &[Value::Var(w), view, Value::Int(rec_tp)]);
                *op = Value::Insert(vec![clear, append, Value::Var(w)]);
                true
            }
            Value::Var(v)
                if *v != w
                    && !self.vars.tp(*v).depend().contains(&w)
                    && matches!(self.vars.tp(*v).base(), Type::Vector(_, _)) =>
            {
                let local = *v;
                let deps = self.vars.tp(local).depend();
                let rec_tp = self.append_elem_tp(elm);
                let clear = self.cl("OpClearVector", &[Value::Var(w)]);
                let append = self.cl(
                    "OpAppendVector",
                    &[Value::Var(w), Value::Var(local), Value::Int(rec_tp)],
                );
                let mut seq = vec![clear, append];
                // Free the now-dead local backing store(s) the arm built (the
                // append copied their elements into `w`); without this the
                // interpreter orphans them. Idempotent with any scope-exit free.
                // EXCEPT a `skip_free` arm — a BORROWED VIEW (a match-field binding
                // `_mv_items_1 = OpGetField(e,…)`) that does NOT own its backing store
                // (it aliases the subject `e`); freeing its deps would over-free `e`
                // (@PLN85 match_return). The append already copied its elements into `w`.
                if !self.vars.is_skip_free(local) {
                    // @FR-O-Proxy asks free — the arm's own backing store is released here,
                    // and the proxy is asked WITH its @FR-O-Override veto as one question
                    // ([`Function::proxy_says_owned`]) rather than leaning on the enclosing
                    // test.  The enclosing test stays because the `else` arm below frees the
                    // deps and needs the same veto; what changes is that this free states its
                    // own obligation instead of inheriting one from a block boundary.
                    if self.vars.proxy_says_owned(local)
                        && self.vars.is_work_ref(local)
                        && !self.vars.is_argument(local)
                    {
                        // OWNED-FRESH local (dep-cleared — e.g. the `?? [literal]`
                        // default work-vector): it OWNS its store, and its only use
                        // is INSIDE this arm, which runs AFTER the pre-return frees
                        // scopes emits.  Consume it HERE (the append copied it into
                        // `w`); the matching pre-return free is DROPPED by
                        // `insert_free`'s reads-filter (scopes.rs) — NOT via
                        // skip_free, which would also suppress the work-ref
                        // preamble owned-alloc (`gen_set_first_vector_null` reads
                        // skip_free as "borrows, no store") and crash the arm's
                        // PreAlloc on a null store.  The early free was a genuine
                        // use-after-free: interp read the freed store silently
                        // (LOFT_POISON SIGSEGVs), native crashed on the 65535
                        // sentinel.  Any residual scope-exit free stays idempotent
                        // (a second free of the sentinelled ref is a no-op).
                        seq.push(self.cl("OpFreeRef", &[Value::Var(local)]));
                        self.vars.set_arm_consumed(local);
                        consumed.push(local);
                    } else {
                        for d in deps {
                            // Only a dep that OWNS its store (`@FR-O-Proxy`): a dep that is
                            // itself a view (`e = vv[0]` over `vv`, a view of `__vdb_1`) is
                            // released by its owner, and freed here it released the owner's
                            // store a second time (`@FR-H-FreeTwice`).
                            // `LOFT_ARM_FREES_VIEW_DEPS=1` frees every dep.
                            // @FR-O-Proxy asks free — `proxy_says_owned` carries @FR-O-Override's veto.
                            // A PARAMETER is the caller's store, whatever its proxy says: an
                            // arm answering a binding of the subject (`match v { [h, ..t] => t,
                            // whole => whole }`) copied it into `w` and freed the caller's
                            // vector — a double free on both backends.
                            // `LOFT_ARM_FREES_PARAM_DEPS=1` frees it again.
                            if self.vars.is_argument(d) && !crate::keys::arm_frees_param_deps() {
                                continue;
                            }
                            if self.vars.proxy_says_owned(d) || arm_frees_view_deps() {
                                seq.push(self.cl("OpFreeRef", &[Value::Var(d)]));
                            }
                        }
                    }
                }
                seq.push(Value::Var(w));
                *op = Value::Insert(seq);
                true
            }
            // A PROJECTION arm — `q.items`, `v[i]`, a keyed lookup — yields a view of a
            // store this frame does not own, and @FR-F-Ret says a returned whole heap value
            // is owned, never a view.  The buffered non-null return copies such a tail
            // (`Delivery::CopyBorrow`), but a nullable return always branches on its null
            // arm, and the projecting arm reached this walk as a call carrying no hidden
            // buffer, which the arm below has nothing to substitute — so the view escaped
            // and the caller's bind aliased the callee's argument field (loft#1345).  Copy
            // the projection's elements into `w`; the source is the argument's store, so
            // nothing is freed here.
            //
            // Both spellings of a projection: the call (`OpGetField` / `OpGetVector` /
            // `OpVectorRef` / `OpGetRecord`) and a tuple element (`TupleGet`), which carries
            // its base as a variable number and is a view of that tuple's store the same way.
            Value::TupleGet(_, _) => {
                let rec_tp = self.append_elem_tp(elm);
                let proj = std::mem::replace(op, Value::Null);
                let clear = self.cl("OpClearVector", &[Value::Var(w)]);
                let append = self.cl("OpAppendVector", &[Value::Var(w), proj, Value::Int(rec_tp)]);
                *op = Value::Insert(vec![clear, append, Value::Var(w)]);
                true
            }
            // A CAPTURE read (`OpGetDbRef(__closure, off)`) is a projection out of the
            // closure record exactly as `OpGetField` is one out of a struct, and `(O-Buffer)`
            // asks every arm of a vector return to be delivered into the caller's buffer.
            // `formal/closures.md` D-clo-7 calls a capture "a separate route" and it was left
            // with NO leg at all, so a branch with a captured default answered its own
            // closure's store on that arm while the sibling arm answered the buffer — one
            // return, two provenances, which no caller can tell apart.  Measured (loft#1621):
            // `g = fn(q: vector<integer>?) -> vector<integer> { q ?? cap }` called in a loop
            // left `len(cap) == 0` and every later read null, on both backends.  The copy is
            // what the sibling arm already pays; the closure keeps its own store, so nothing
            // is freed here — the same terms as the projection leg below.
            Value::Call(d, _) if self.data.def(*d).name() == "OpGetDbRef" => {
                let rec_tp = self.append_elem_tp(elm);
                let proj = std::mem::replace(op, Value::Null);
                let clear = self.cl("OpClearVector", &[Value::Var(w)]);
                let append = self.cl("OpAppendVector", &[Value::Var(w), proj, Value::Int(rec_tp)]);
                *op = Value::Insert(vec![clear, append, Value::Var(w)]);
                true
            }
            Value::Call(d, _) if crate::use_analysis::is_projection_op(&self.data, *d) => {
                let rec_tp = self.append_elem_tp(elm);
                let proj = std::mem::replace(op, Value::Null);
                let clear = self.cl("OpClearVector", &[Value::Var(w)]);
                let append = self.cl("OpAppendVector", &[Value::Var(w), proj, Value::Int(rec_tp)]);
                *op = Value::Insert(vec![clear, append, Value::Var(w)]);
                true
            }
            Value::Call(_, _) => {
                // #437/@PLN85 cluster V cluster I-b (O-Move): a Call-terminal arm
                // (`head(0,value)`) writes its OWN hidden `__ref_N` buffer, which
                // this materialiser left untouched (only `Var` terminals above were
                // rewritten).  The epilogue then freed that `__ref_N` while it was
                // the arm's returned value — a dangling ref / silent clobber.
                // Substitute the arm's hidden buffer ref onto the shared return
                // buffer `w` and unregister it (no null-init, no scope-exit free),
                // exactly as `ref_return` does for a bare-call return — so EVERY
                // arm of a materialised single-tail vector match delivers into the
                // one buffer.  `buf == w` (an arm already writing the buffer) is a
                // no-op via the guard, so this is idempotent.
                let mut changed = false;
                for buf in Self::collect_hidden_ref_args(op, &self.data) {
                    if buf != w {
                        Self::substitute_work_ref(op, buf, w);
                        self.vars.unregister_work_ref(buf);
                        changed = true;
                    }
                }
                changed
            }
            _ => false,
        }
    }

    /// #415 — does the block's tail expression read a STRUCT vector field
    /// (`b.v` where the base is a `Reference`), as opposed to a whole var, a
    /// call, or a vector INDEX read (`vv[i]`, base is a `Vector`)? Gates the
    /// implicit-tail copy below: only a struct-field borrow of an argument needs
    /// copying into the return buffer.
    ///
    /// A vector INDEX / nested-element read (`OpGetField(OpGetVector …)`) is
    /// DELIBERATELY excluded.  #426 (A.1) probed generalizing this funnel to the
    /// index-read tail (`fn idx0(w) -> vector { w[0] }`): forcing it through this
    /// `__retbuf` copy path collides the forward temp's inner-element view
    /// store-nr with a freed sibling store once the caller frame has released a
    /// vector store (the `borrow_tail_copy_104` return-buffer model is proven only
    /// for whole-arg / struct-field tails).  The index-read RETURN (#426B) stays
    /// ALIASED until that store-reuse / return-buffer substrate is fixed (routed
    /// forward, the a7 class — see `STABILITY_REDFLAG_REMEDIATION.md` A.1).
    fn tail_is_struct_field_read(&self, l: &[Value]) -> bool {
        let mut v = match l.last() {
            Some(v) => v,
            None => return false,
        };
        loop {
            match v.unspan() {
                Value::Return(inner) | Value::Drop(inner) => v = inner,
                Value::Block(bl) => match bl.operators.last() {
                    Some(x) => v = x,
                    None => return false,
                },
                Value::Call(d, args) => {
                    if *d != self.data.def_nr("OpGetField") {
                        return false;
                    }
                    return match args.first().map(Value::unspan) {
                        // A NULLABLE record parameter (`s: S?`) too: its field is a view of the
                        // caller's record as much as a dense one's is, and the copy below tests
                        // absence where the answer is nullable (loft#2585).
                        Some(Value::Var(bv)) => {
                            matches!(self.vars.tp(*bv).peel_optional().0, Type::Reference(_, _))
                        }
                        // loft#2585 — an ELEMENT of an argument (`{ h[0] }`, read as
                        // `OpGetField(OpGetVector(h, …), 0, <vector>)`): `(F-Ret)` makes the
                        // answer the caller's own, and the caller adopts the one-buffer result
                        // it is published as, so a write through it wrote the argument.  The
                        // store-reuse hazard #426 met on this path was the premature free
                        // `reclaim_safe` fixed; the copy is the field tail's.
                        // A NULLABLE answer (`-> vector<T>? { v[i] }`) is copied only where the
                        // element is present (`copy_borrow_tail_into_retbuf`'s guarded form):
                        // `(L-Null)` keeps a copy of an absent value absent.
                        Some(base) => self.projection_rooted_at_argument(base),
                        None => false,
                    };
                }
                _ => return false,
            }
        }
    }

    /// Is `v` a vector ELEMENT read (`OpGetVector`) on a projection chain whose root is an
    /// argument of this function?
    fn projection_rooted_at_argument(&self, v: &Value) -> bool {
        let mut v = v;
        let mut through_element = false;
        loop {
            match v.unspan() {
                Value::Var(bv) => return through_element && self.vars.is_argument(*bv),
                Value::Call(d, args) => {
                    let name = self.data.def(*d).name();
                    if name == "OpGetVector" {
                        through_element = true;
                    } else if name != "OpGetField" {
                        return false;
                    }
                    let Some(first) = args.first() else {
                        return false;
                    };
                    v = first;
                }
                _ => return false,
            }
        }
    }

    /// Row-104 funnel: does the body tail return a WHOLE vector PARAMETER
    /// directly (`fn idv(v) -> vector { v }` — the implicit-tail sibling of an
    /// explicit `return v`)?  Such a tail borrows the caller's store, so
    /// returning the param as-is ALIASES the argument.  Returns the param var
    /// so the caller can copy it into `__retbuf` — the same value-semantics
    /// COPY the explicit `return v` path (`parse_return`) and the struct-field
    /// tail (`tail_is_struct_field_read`, #415) both perform.  Narrowed to a
    /// bare `Var` that is a vector argument: index / call / field tails keep
    /// their existing handling, which already gives them value semantics (A.2).
    fn tail_whole_arg_vector(&self, l: &[Value]) -> Option<u16> {
        let mut v = l.last()?;
        loop {
            match v.unspan() {
                Value::Return(inner) | Value::Drop(inner) => v = inner,
                Value::Block(bl) => v = bl.operators.last()?,
                Value::Insert(ops) => v = ops.last()?,
                Value::Var(bv) => {
                    return (self.vars.is_argument(*bv)
                        && matches!(self.vars.tp(*bv), Type::Vector(_, _)))
                    .then_some(*bv);
                }
                _ => return None,
            }
        }
    }

    /// @PLN85 over-free class — does the body tail return a vector LOCAL that
    /// BORROWS a visible argument (its type deps name an arg)?  The canonical
    /// case is a match-arm field binding returned directly
    /// (`Filled { items } => items`, where `items` is a borrowed view of the
    /// subject's `items` field, deps `["c"]`).  Such a tail is neither an
    /// `OpGetField` struct-field read (`tail_is_struct_field_read`) nor a whole
    /// vector ARG (`tail_whole_arg_vector`), so without this it falls through to
    /// the `Rename` path — which promotes the borrowed binding onto the CALLER's
    /// return buffer, aliasing the buffer to the arg's store; the caller's later
    /// buffer free then corrupts the arg (P14 enum-field-vector crash).  Routing
    /// it through `CopyBorrow` copies the view into `__retbuf` (value semantics).
    fn tail_borrows_arg(&self, l: &[Value]) -> bool {
        let mut v = match l.last() {
            Some(v) => v,
            None => return false,
        };
        loop {
            match v.unspan() {
                Value::Return(inner) | Value::Drop(inner) => v = inner,
                Value::Block(bl) => match bl.operators.last() {
                    Some(x) => v = x,
                    None => return false,
                },
                Value::Insert(ops) => match ops.last() {
                    Some(x) => v = x,
                    None => return false,
                },
                Value::Var(bv) => {
                    return matches!(self.vars.tp(*bv), Type::Vector(_, _))
                        && self
                            .vars
                            .tp(*bv)
                            .depend()
                            .iter()
                            .any(|&d| self.vars.is_argument(d));
                }
                _ => return false,
            }
        }
    }

    /// Row-104 funnel: copy a BORROWED implicit-tail vector return into the
    /// function's one `__retbuf` buffer and finalize the return-type dep to
    /// `{buf_attr}`, so the caller adopts an independent copy (value
    /// semantics).  The single home for the "the tail borrows a visible arg →
    /// COPY" decision in `block_result`; the struct-field tail (#415) and the
    /// whole-arg param tail (a2) both route here instead of re-deriving the
    /// copy shape inline.  Mirrors the explicit `return <borrow>` copy in
    /// `parse_return` (~4651): capture the tail value into `__fwd`, then
    /// `OpClearVector(buf); OpAppendVector(buf, __fwd); buf`.  Returns true on
    /// success; false (var allocation failed / no tail) tells the caller to
    /// fall back to the `ref_return` path.
    fn copy_borrow_tail_into_retbuf(
        &mut self,
        elm: &Type,
        l: &mut [Value],
        buf_attr: u16,
        buf_var: u16,
    ) -> bool {
        let elm_ty = elm.clone();
        let Some(last) = l.last_mut() else {
            return false;
        };
        let rec_tp = self.append_elem_tp(&elm_ty);
        let clear = self.cl("OpClearVector", &[Value::Var(buf_var)]);
        // Append the borrowed tail value DIRECTLY into the buffer — no `__fwd`
        // local.  This function is only the BORROWED-arg case (the tail views a
        // visible param: a whole-arg vector, a struct-field of an arg), so `orig`
        // never owns its store and never aliases the hidden buffer.  A captured
        // `__fwd` local carried empty deps, so its scope-exit `OpFreeRef` freed
        // the borrowed source — i.e. the caller's vector (P462 over-free, recycled
        // under allocation pressure -> corruption).  Inlining matches the proven
        // explicit `return <borrow>` path in `parse_return`, which appends inline
        // and frees nothing.
        let orig = std::mem::replace(last, Value::Null);
        // loft#2585 — a NULLABLE answer (`-> vector<T>? { v[i] }`, `{ s.v }` of an `s: S?`)
        // copies only where the value is present; an absent one stays absent (`(L-Null)`),
        // since the copy of an absent vector is an empty vector.  The element is read once
        // into a local that only views it (skip_free: P462's over-free was such a local's free
        // of the borrowed source).
        let guarded = self.data.def(self.context).returned().peel_optional().1;
        let buf_tp = Type::Vector(Box::new(elm_ty.clone()), Deps::frame1(buf_var));
        if guarded {
            let fwd = self.create_unique(
                "fwd_elm",
                &Type::Vector(Box::new(elm_ty.clone()), Deps::none()),
            );
            self.vars.set_skip_free(fwd);
            let append = self.cl(
                "OpAppendVector",
                &[Value::Var(buf_var), Value::Var(fwd), Value::Int(rec_tp)],
            );
            let copy = crate::data::v_block(
                vec![clear, append, Value::Var(buf_var)],
                buf_tp.clone(),
                "borrow_tail_copy_104",
            );
            let absent = self.cl("OpVectorIsNull", &[Value::Var(fwd)]);
            *last = crate::data::v_block(
                vec![
                    crate::data::v_set(fwd, orig),
                    crate::data::v_if(absent, Value::Var(fwd), copy),
                ],
                buf_tp,
                "borrow_tail_copy_104",
            );
        } else {
            let append = self.cl(
                "OpAppendVector",
                &[Value::Var(buf_var), orig, Value::Int(rec_tp)],
            );
            *last = crate::data::v_block(
                vec![clear, append, Value::Var(buf_var)],
                buf_tp,
                "borrow_tail_copy_104",
            );
        }
        // Every return delivers once the function is buffer-bound — the sibling of the
        // forwarder leg's delivery (loft#2443).
        let tail = l.len() - 1;
        self.deliver_mid_vector_returns(&elm_ty, &mut l[..tail], buf_var);
        self.set_delivered_vector_return(elm_ty, buf_attr);
        true
    }

    /// Record that this function's vector result is delivered through `buf_attr`, keeping
    /// the DECLARED `?`.
    ///
    /// The deps belong to the storage and the `?` to the value, so re-typing one must not
    /// drop the other (`ref_return` says the same).  Two delivery legs re-set the returned
    /// type as a bare vector, and a lambda declared `-> vector<T>?` whose tail was such a
    /// delivery then published `fn(Bag) -> vector<integer>` on the pass that delivered and
    /// `-> vector<integer>?` on the pass that did not — refused as a type change of the
    /// variable holding it, while the named twin compiled (loft#1347).
    fn set_delivered_vector_return(&mut self, elm_ty: Type, buf_attr: u16) {
        let delivered = Type::Vector(Box::new(elm_ty), Deps::attrs(vec![buf_attr]));
        let declared = self.data.def(self.context).returned();
        self.data.definitions[self.context as usize].returned = if declared.ret_promo_peels() {
            Type::optional(delivered)
        } else {
            delivered
        };
    }

    fn chain_site_set_shape(ret: &Type, tail: &mut Value, w: u16, data: &crate::data::Data) {
        match tail {
            Value::Span(b) => Self::chain_site_set_shape(ret, &mut b.1, w, data),
            Value::Return(inner) => Self::chain_site_set_shape(ret, inner, w, data),
            // Argument lifting wraps the site call in `Insert([lifts…,
            // call])`; descend to the call so its value still surfaces.
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    Self::chain_site_set_shape(ret, last, w, data);
                }
            }
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last_mut() {
                    Self::chain_site_set_shape(ret, last, w, data);
                }
            }
            // loft#2016 — the chain `{ w = call(…, w); w }` reads the call as a DELIVERY into
            // `w`, and the `Set` is then the same-store no-op it is for one.  A callee whose
            // return BORROWS a visible parameter (`fn id(p: S) -> S { p }`, published as
            // `S["p"]`) delivers nothing on that path: the value that comes back is the
            // ARGUMENT's store, so the no-op `Set` aliases `w` to it and the site's own free of
            // the lifted argument that follows the chain releases what `w` now names (`@FR-F-Ret`:
            // the returned whole value is owned by the caller, never a view).  Left as the bare
            // call, the site takes the shape every other call result no binding holds takes
            // (`scopes/free_vars.rs`, the `__ret_tail_N` wrap): a first bind from the call,
            // which copies a borrowed result and adopts a fresh one by the callee's own
            // ownership facts, exactly as the body-tail spelling of the same call already does.
            Value::Call(d, _) if data.def(*d).returns_borrowed_view() => {}
            Value::Call(_, _) => {
                let block_tp = match ret {
                    Type::Reference(td, _) => Type::Reference(*td, Deps::frame1(w)),
                    Type::Vector(it, _) => Type::Vector(it.clone(), Deps::frame1(w)),
                    other => other.clone(),
                };
                let call = std::mem::replace(tail, Value::Null);
                *tail = crate::data::v_block(
                    vec![crate::data::v_set(w, call), Value::Var(w)],
                    block_tp,
                    "one_buffer_chain",
                );
            }
            _ => {}
        }
    }

    /// Vector counterpart of [`materialize_return_into`]: copy a return
    /// site's vector value into the fn's one buffer by element append —
    /// `{ OpClearVector(w); OpAppendVector(w, <orig>, rec_tp); w }` — the
    /// same element copy the explicit-return vector path has always used.
    /// The clear makes delivery REPLACE the buffer's content: a caller
    /// that re-passes the same buffer (a call inside a loop reuses the
    /// fn-scoped `__ref_N`) must see exactly this invocation's result,
    /// not an accumulation of every iteration's appends.
    fn materialize_vector_return_into(&mut self, elm: &Type, tail: &mut Value, w: u16) {
        if let Value::Return(inner) = tail {
            return self.materialize_vector_return_into(elm, inner, w);
        }
        let rec_tp = self.append_elem_tp(elm);
        let orig = std::mem::replace(tail, Value::Null);
        // `@FR-F-Ret`, loft#2694 — a local that may BE the buffer (`x = if k == 0 { mk(32) }
        // else { x }`, the call arm delivering into the buffer) is already where the copy would
        // put it on that run: cleared first, the copy read the cleared buffer back, `[]`.  The
        // copy runs only where the two are distinct stores, as a record's does (loft#2673).
        // Asked of the STORES at run time, not of the local's borrow list: a call arm's buffer
        // is substituted onto the return buffer after the list was written (`["__ref_1"]` where
        // the arm fills `__retbuf`), and for a local that is never the buffer the test is
        // always true, so the copy runs as before.
        let src = if let Value::Var(s) = orig.unspan() {
            Some(*s)
        } else {
            None
        };
        let single_literal_backing = |s: u16| {
            !self.vars.is_argument(s) && self.vars.save_mentions(s).1 == 1 && {
                let deps = self.vars.tp(s).depend();
                !deps.is_empty()
                    && deps
                        .iter()
                        .all(|&d| self.vars.exists(d) && self.vars.label(d).starts_with("__vdb"))
            }
        };
        let may_be_buffer = src.is_some_and(|s| s != w && !single_literal_backing(s));
        let clear = self.cl("OpClearVector", &[Value::Var(w)]);
        let append = self.cl("OpAppendVector", &[Value::Var(w), orig, Value::Int(rec_tp)]);
        let copy = if may_be_buffer && let Some(s) = src {
            vec![v_if(
                self.cl("OpDistinctStore", &[Value::Var(s), Value::Var(w)]),
                Value::Insert(vec![clear, append]),
                Value::Null,
            )]
        } else {
            vec![clear, append]
        };
        let mut ops = copy;
        ops.push(Value::Var(w));
        *tail = crate::data::v_block(
            ops,
            Type::Vector(Box::new(elm.clone()), Deps::frame1(w)),
            "one_buffer_vec_copy",
        );
    }

    /// Rewrite every mid-body `return <named local vector>` of a
    /// buffer-bound fn into the delivering shape
    /// `Insert([OpClearVector(buf), OpAppendVector(buf, <local>, rec_tp),
    /// Return(buf)])` — the same element copy + replace semantics as
    /// [`materialize_vector_return_into`].  Sites already delivering
    /// (their innermost return value is the buffer var, whether from the
    /// chain shape or the legacy `__ref_1` injection) are left alone, so
    /// the walk is idempotent across parse passes.  Only bare `Var`
    /// values are rewritten: call-chain sites deliver through the callee,
    /// and every other shape keeps its existing behaviour.
    fn deliver_mid_vector_returns(&mut self, elm: &Type, body: &mut [Value], buf_var: u16) {
        for op in body.iter_mut() {
            self.deliver_mid_vector_walk(elm, op, buf_var);
        }
    }

    /// #457 — does `cv` get reassigned to a CALL result anywhere in `body`?
    /// `cv = some_fn(.., __ref_N)` ADOPTS the callee's delivery store, so at the
    /// tail `cv` holds a store DISTINCT from its NRVO buffer.  In-place
    /// `cv += [..]` does NOT count (its `Set` target is the element temp), nor
    /// does the initial `cv: vector = []`.
    fn body_reassigns_var_to_call(body: &[Value], cv: u16) -> bool {
        fn walk(node: &Value, cv: u16) -> bool {
            if let Value::Set(w, val) = node
                && *w == cv
                && matches!(val.unspan(), Value::Call(_, _))
            {
                return true;
            }
            match node {
                Value::Set(_, val) => walk(val, cv),
                Value::Call(_, args)
                | Value::Insert(args)
                | Value::Tuple(args)
                | Value::Parallel(args) => args.iter().any(|a| walk(a, cv)),
                Value::Block(bl) | Value::Loop(bl) => bl.operators.iter().any(|o| walk(o, cv)),
                Value::If(c, t, e) => walk(c, cv) || walk(t, cv) || walk(e, cv),
                Value::Iter(_, c, n, e) => walk(c, cv) || walk(n, cv) || walk(e, cv),
                Value::Return(x) | Value::Drop(x) | Value::Yield(x) => walk(x, cv),
                Value::Span(b) => walk(&b.1, cv),
                _ => false,
            }
        }
        body.iter().any(|o| walk(o, cv))
    }

    fn deliver_mid_vector_walk(&mut self, elm: &Type, op: &mut Value, buf_var: u16) {
        match op {
            Value::Return(inner) => {
                // `.base()`, for the reason the arm materialiser reads it that way: a NULLABLE
                // vector local is the same local one `?` down, and read as `Type::Optional` it
                // fell past this leg and was returned in the frame's own store (loft#1618).
                if let Value::Var(v) = inner.unspan()
                    && *v != buf_var
                    && matches!(self.vars.tp(*v).base(), Type::Vector(_, _))
                {
                    let local = *v;
                    let rec_tp = self.append_elem_tp(elm);
                    // Aliasing-safe deliver: `local` may ALIAS `buf_var` (an
                    // un-reassigned `return out` where `out` borrows the buffer),
                    // and the old `clear(buf); append(buf, out)` then emptied it
                    // (the mid-body-return self-copy).  `OpReplaceVector` no-ops
                    // when the two name the same backing vector.
                    let replace = self.cl(
                        "OpReplaceVector",
                        &[Value::Var(buf_var), Value::Var(local), Value::Int(rec_tp)],
                    );
                    *op =
                        Value::Insert(vec![replace, Value::Return(Box::new(Value::Var(buf_var)))]);
                } else if self.fresh_owned_vector_deps(inner.unspan()).is_some() {
                    // c5/#448 residual sibling — a mid-body `return <fresh literal>`
                    // in an NRVO-promoted vector fn must ALSO deliver into __retbuf,
                    // or the buffer-classified caller frees __retbuf and orphans this
                    // path's store (the `dual` early-path leak). The literal block's
                    // terminal Var is a fresh `_vec`, so the cluster-I per-arm
                    // materialiser delivers it (clear+append+free the __vdb), leaving
                    // the block yielding __retbuf; wrap it back in the `return`.
                    self.materialize_vector_arms_into(elm, inner.unspan_mut(), buf_var);
                } else if matches!(inner.unspan(), Value::If(_, _, _)) {
                    // A mid-body `return <branch>` — a `??` chain is one — delivers ARM BY ARM,
                    // the same walk the tail takes: each arm's own value is copied into the
                    // buffer and the arm that yields a local frees the store it built
                    // (loft#1618).  Without it the branch was returned as it stands, and the
                    // arm that answered a local handed back the frame's store.
                    self.materialize_vector_arms_into(elm, inner.unspan_mut(), buf_var);
                }
            }
            Value::Span(b) => self.deliver_mid_vector_walk(elm, &mut b.1, buf_var),
            Value::Insert(ops) | Value::Parallel(ops) => {
                for o in ops {
                    self.deliver_mid_vector_walk(elm, o, buf_var);
                }
            }
            Value::Block(bl) | Value::Loop(bl) => {
                for o in &mut bl.operators {
                    self.deliver_mid_vector_walk(elm, o, buf_var);
                }
            }
            Value::If(c, t, e) => {
                self.deliver_mid_vector_walk(elm, c, buf_var);
                self.deliver_mid_vector_walk(elm, t, buf_var);
                self.deliver_mid_vector_walk(elm, e, buf_var);
            }
            Value::Iter(_, c, n, e) => {
                self.deliver_mid_vector_walk(elm, c, buf_var);
                self.deliver_mid_vector_walk(elm, n, buf_var);
                self.deliver_mid_vector_walk(elm, e, buf_var);
            }
            // A `return` inside an EXPRESSION — a bind's value (`h = { if c { return []; } … }`,
            // `h = x ?? return []`), a call's or a tuple's operand — leaves the function as one
            // in a statement does, and delivers the same way.  Skipped, its literal's store went
            // back as the frame's own and nothing released it (loft#2555).
            // `LOFT_NO_NESTED_RETURN_DELIVERY=1` stops at statements again.
            Value::Set(_, val)
                if !crate::env_once!(
                    std::env::var_os("LOFT_NO_NESTED_RETURN_DELIVERY").is_some()
                ) =>
            {
                self.deliver_mid_vector_walk(elm, val, buf_var);
            }
            Value::Call(_, args) | Value::Tuple(args)
                if !crate::env_once!(
                    std::env::var_os("LOFT_NO_NESTED_RETURN_DELIVERY").is_some()
                ) =>
            {
                for a in args {
                    self.deliver_mid_vector_walk(elm, a, buf_var);
                }
            }
            // Every other node is a leaf (a variable, a constant) or holds no expression a
            // `return` can sit in, so it has no exit to deliver.
            _ => {}
        }
    }

    /// The fn's ONE hidden return buffer: the first hidden heap-typed
    /// attribute of the current context, as `(attr index, bound var)`.
    /// After the first promotion the attr carries the promoted local's
    /// name (the attr↔var coupling is by name), so the var is looked up
    /// through the attr's CURRENT name.  Returns None when the context
    /// has no hidden heap attr or its var is not in this fn's table.
    pub(crate) fn return_buffer(&self) -> Option<(u16, u16)> {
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

    #[expect(clippy::too_many_lines, reason = "inherited")]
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
        // borrow (loft#677: `fn add(o: Outer, …) -> Outer { o.tags += […];
        // o.items += […]; o }` scored two child allocations under `o`, tripped the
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
        // back (loft#1179), a runtime check that does not care what the deps claim.  `--native`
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
        let copy_bind = ctx.site == RetSite::BlockTail && self.param_copy_bind(v, body).is_some();
        let reassigned = Self::child_allocs(body, v, ctx.newrecord_nr) >= 2 && !copy_bind;
        if reassigned
            && !(!is_work_ref
                && ctx.is_plain_fn
                && ctx.site == RetSite::BlockTail
                && matches!(ctx.ret.ret_promo_base(), Type::Vector(_, _)))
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
        let renamed_too_late = !self.first_pass
            && !self.vars.is_argument(v)
            && self
                .vars
                .tp(v)
                .depend()
                .iter()
                .any(|&d| d < self.vars.count() && self.vars.label(d).starts_with("__vdb_"));
        let allow_rename = !(bound_already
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
        if tail_reads_buffer {
            return RetPromotion::SkipJoinArm;
        }
        // loft#938 gate 5 of 5 — the classification that EMITS the delivery into `__retbuf`.
        if (ctx.is_plain_fn || lambda_binds_reserved_buffer)
            && matches!(
                ctx.ret.ret_promo_base(),
                Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
            )
            && let Some((buf_attr, buf_var)) = self.return_buffer()
            && buf_var != v
        {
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
                substitute: is_work_ref && !a1b_site && !Self::buffer_call_reads(body, v, buf_var),
            };
        }
        // loft#2233's twin in a lambda: with no buffer to bind to, `Grow` would make the
        // nullable local itself the buffer argument — the rename the rung above refused.
        if nullable_vector_local && !ctx.is_plain_fn && self.return_buffer().is_none() {
            return RetPromotion::AwaitReservedBuffer;
        }
        RetPromotion::Grow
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

    #[expect(clippy::too_many_lines, reason = "inherited")]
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
        // loft#974 — it is `ret_dep_shape`, not `ret_promo_base`, because two different
        // questions were being asked with one selector.  A nullable STRUCT return
        // (`-> Item?` reading `b.items[k]`) still owes its caller the SIGNATURE fact that
        // the result borrows `b`; what it must NOT get is a second delivery.  Peeling it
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
        // loft#1143 — the NULLABLE spelling takes the same borrow fact as the dense one.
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
            let is_plain_fn = !self.data.def(self.context).name().contains("__lambda")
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
                is_plain_fn,
                newrecord_nr,
                jo_arm_skip: &jo_arm_skip,
            };
            for (e_idx, v) in expanded.iter().enumerate() {
                let verdict =
                    self.classify_ret_promotion(*v, e_idx >= direct_count, body, &dep, &ctx);
                if rr {
                    eprintln!("[rr]   v={} verdict={verdict:?}", self.vars.name(*v));
                }
                match verdict {
                    RetPromotion::SkipDelivered
                    | RetPromotion::SkipReassigned
                    | RetPromotion::MergeOnly
                    | RetPromotion::SkipInnerRef
                    | RetPromotion::SkipCaptured
                    | RetPromotion::SkipJoinArm
                    | RetPromotion::AwaitReservedBuffer => {}
                    // loft#974 — a shape that carries its own delivery takes the borrow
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
                            // this leg keeps its own store instead (loft#948 tracks the
                            // one-store-per-call leak that leaves on a `return <call>`
                            // forward); a conditional delivery is what would close it.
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
                                        && let Some(root) = self.vector_view_tail_root(tail)
                                    {
                                        // A tail that is an element of a local's vector
                                        // (`vv[0]` of a `vector<vector<T>>`) under a `?` result:
                                        // bound first, as `e = vv[0]; e` binds it, so the
                                        // per-arm leg copies it into the buffer where present.
                                        // Left raw, the answer was a view into the local's
                                        // store, which the frame frees before the caller reads
                                        // it (loft#2644).  `LOFT_NO_VIEW_TAIL_BIND=1` leaves it.
                                        let elm = (**elm).clone();
                                        let tp =
                                            Type::Vector(Box::new(elm.clone()), Deps::frame1(root));
                                        let tmp = self.create_unique("__vtail", &tp);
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
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn parse_return(&mut self, val: &mut Value) {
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
            // E0308) / a garbage DbRef (interpret).  Gated to a `[`-led literal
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
            self.ret_site_reads(ret_at, ret_mark);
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
            // @P374: mirror block_result's tuple→synthetic-struct rewrite for an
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
                    self.rewrite_tail_tuple_to_synthetic_struct(synthetic_d_nr, &mut v);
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
                    // the same line.  @PLN163 P4 added the leasing-copy leg and loft#1659 the
                    // capture leg, each as `projects_into_local || <its own>`; taking either
                    // side of that merge whole would have silently dropped the other's fix,
                    // which is the join-only defect neither branch's gate could see.  They are
                    // independent reasons a mid-body `return` cannot hand its value back as it
                    // stands, so the condition is their union.
                    //
                    // loft#1659, `@FR-F-Ret` — a CAPTURE handed back by an explicit `return`
                    // is the closure's, not a fresh value: the tail selector's loft#1485 leg,
                    // which no mid-body exit reached.
                    //
                    // loft#1977 — and a stored `reference<T>` read, whose record no frame owns.
                    if self.return_projects_into_local(&v)
                        || self.return_copies_a_leasing_value(&v)
                        || self.return_views_a_capture(ls, std::slice::from_ref(&v))
                        || self.return_reads_a_stored_reference(&v)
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
                        // loft#1140's defect one container kind over, which is loft#677's a
                        // second time.  The filter above keeps only a call's work-ref, so a
                        // return that BORROWS a parameter (`return v[i]`) named no site ref
                        // and `ref_return` was never entered at all — `LOFT_TRACE_RETPROMO`
                        // printed no ENTER line for it, exactly as loft#1140's comment
                        // describes.  So `(O-Move)`'s *"if the return borrows a parameter,
                        // the return type records it (`{Attr(param)}`)"* went unwritten,
                        // `(O-Opaque)` read the empty list as *"the callee minted this"* —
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
                if let Type::Vector(elm_tp, dep) = &t {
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
                        // @P314 — narrow-aware element type (see `append_elem_tp`).
                        let elm = (**elm_tp).clone();
                        let rec_tp = self.append_elem_tp(&elm);
                        // Clear first: delivery REPLACES the buffer content
                        // (a caller's loop reuses the same fn-scoped buffer;
                        // without the clear each iteration's elements pile
                        // on top of the previous ones).
                        let clear = self.cl("OpClearVector", &[Value::Var(buf_var)]);
                        let append = self.cl(
                            "OpAppendVector",
                            &[Value::Var(buf_var), v, Value::Int(rec_tp)],
                        );
                        *val = Value::Insert(vec![
                            clear,
                            append,
                            Value::Return(Box::new(Value::Var(buf_var))),
                        ]);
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
                // @PLAN51 probe 39 — Reference parallel of the Vector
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

    /// Parse an assert or panic keyword call: `assert(expr, msg)` / `panic(msg)`.
    /// The opening `(` is consumed by the caller; this function parses args and `)`.
    pub(crate) fn parse_intrinsic_call(&mut self, val: &mut Value, name: &str) -> Type {
        let call_pos = *self.lexer.pos();
        let mut list = Vec::new();
        let mut types = Vec::new();
        if !self.lexer.has_token(")") {
            loop {
                let mut p = Value::Null;
                let t = self.expression(&mut p);
                types.push(t);
                list.push(p);
                if !self.lexer.has_token(",") {
                    break;
                }
            }
            self.lexer.token(")");
        }
        let ret = self.parse_call_diagnostic(val, name, &list, &types, &call_pos);
        // Plan-07 phase 1, step 1.13 — wrap intrinsic-keyword calls
        // (`assert(...)`, `panic(...)`) at the `(` token so runtime
        // failure inside `n_panic` / `n_assert` carries the call site
        // position into `state.source_spans`.  Mirrors the wrap in
        // `parse_call` for the regular fn-call dispatch path.
        if !self.first_pass && matches!(val, Value::Call(_, _) | Value::CallRef(_, _)) {
            let inner = std::mem::replace(val, Value::Null);
            *val = Value::with_span(call_pos, inner);
        }
        ret
    }

    /// Extract the assert condition expression from the source line.
    /// Reads the line at `pos.file:pos.line`, finds `assert(`, and extracts
    /// the text up to the matching `)`.
    fn extract_assert_expr(&self, pos: &crate::lexer::Position) -> String {
        let line = self.read_source_line(pos.file.as_str(), pos.line);
        // Find "assert(" and extract the condition
        if let Some(start) = line.find("assert(") {
            let after = start + 7; // skip "assert("
            let bytes = line.as_bytes();
            let mut depth = 1;
            let mut end = after;
            while end < bytes.len() && depth > 0 {
                match bytes[end] {
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    b'"' => {
                        // Skip string literals
                        end += 1;
                        while end < bytes.len() && bytes[end] != b'"' {
                            if bytes[end] == b'\\' {
                                end += 1;
                            }
                            end += 1;
                        }
                    }
                    _ => {}
                }
                if depth > 0 {
                    end += 1;
                }
            }
            // An assert whose `(` does not close on this line, or whose last string escape
            // ends it, leaves `end` past the line: the text is then the rest of the line.
            let expr = line[after..end.min(bytes.len())].trim();
            // If it contains a comma, only take up to the first top-level comma
            // (the rest is the user message argument).  A comma inside a string literal is
            // part of the condition.
            let mut comma_depth = 0;
            let mut in_string = false;
            let mut escaped = false;
            for (i, b) in expr.bytes().enumerate() {
                if in_string {
                    match b {
                        _ if escaped => escaped = false,
                        b'\\' => escaped = true,
                        b'"' => in_string = false,
                        _ => {}
                    }
                    continue;
                }
                match b {
                    b'"' => in_string = true,
                    b'(' | b'[' | b'{' => comma_depth += 1,
                    b')' | b']' | b'}' => comma_depth -= 1,
                    b',' if comma_depth == 0 => return expr[..i].trim().to_string(),
                    _ => {}
                }
            }
            expr.to_string()
        } else {
            "assert failure".to_string()
        }
    }

    /// Read a single source line from a file (or VirtFS under WASM).
    fn read_source_line(&self, file: &str, line: u32) -> String {
        if let Some(content) = self.lexer.page_file(file) {
            return content
                .lines()
                .nth(line as usize - 1)
                .unwrap_or("")
                .to_string();
        }
        if let Ok(content) = crate::file_access::read_to_string(file) {
            content
                .lines()
                .nth(line as usize - 1)
                .unwrap_or("")
                .to_string()
        } else {
            String::new()
        }
    }

    // <call> ::= [ <expression> { ',' <expression> } ] ')'
    pub(crate) fn parse_call_diagnostic(
        &mut self,
        val: &mut Value,
        name: &str,
        list: &[Value],
        types: &[Type],
        call_pos: &Position,
    ) -> Type {
        if name == "assert" {
            let mut test = list[0].clone();
            // A CONDITION, not an ordinary argument — LOFT.md § Conversions names `assert`
            // beside `if` and `while` for the any-type coercion, and a plain `convert` left
            // a heap handle raw here: the interpreter accepted `assert(v)` while `--native`
            // refused to compile it (`(DbRef) as u8`), which is one program and two drivers
            // disagreeing about whether it is a program at all.
            self.convert_condition_at(&mut test, &types[0], Some(call_pos));
            let message = if list.len() > 1 {
                list[1].clone()
            } else {
                // Extract the assert expression from the source line.
                let expr = self.extract_assert_expr(call_pos);
                Value::str(&expr)
            };
            if self.first_pass {
                *val = Value::Null;
                return Type::Void;
            }
            // loft#1147 — the declared signature carries `file` / `line` and the doc says
            // *"do not pass them manually"*, which is right for a call in user code and
            // wrong for the one case that must: a stdlib FORWARDER (`assert_eq`) has
            // already been handed the caller's position and has to hand it on, or every
            // failure it reports names `01_code.loft` instead of the test.  When the two
            // are supplied they are honoured; the injection stays the default.
            let (a_file, a_line) = if list.len() >= 4 {
                (list[2].clone(), list[3].clone())
            } else {
                (
                    self.site_file(call_pos.file.as_str()),
                    Value::Int(call_pos.line as i32),
                )
            };
            let d_nr = self.data.def_nr("n_assert");
            // `@FR-E-Assert` (loft#2090) — the message is evaluated only when the assertion
            // fails (#873's promise).  A constant message costs nothing to build and keeps the one call; a
            // built one (`"element {i} is {x}"`) is formatted on the failing branch alone, and
            // the passing branch hands `n_assert` the condition's own text, which is what a
            // run that lists its passing assertions (the playground's `report_asserts`) shows.
            if matches!(message.unspan(), Value::Text(_)) {
                *val = Value::Call(d_nr, vec![test, message, a_file, a_line]);
            } else {
                let condition = Value::str(&self.extract_assert_expr(call_pos));
                let pass = Value::Call(
                    d_nr,
                    vec![
                        Value::Boolean(true),
                        condition,
                        a_file.clone(),
                        a_line.clone(),
                    ],
                );
                let fail = Value::Call(d_nr, vec![Value::Boolean(false), message, a_file, a_line]);
                // Inside a block: a bare statement `if` testing a local reads as an author's
                // GUARD of the read that bound it (`rewrite_defended_fault_sites`), and an
                // assert is not one — it must leave that read's fault report as it was.
                *val = v_block(vec![v_if(test, pass, fail)], Type::Void, "assert");
            }
            Type::Void
        } else if name == "panic" {
            let message = if list.is_empty() {
                Value::str("panic")
            } else {
                list[0].clone()
            };
            // Emitted on the first pass too: a `?? panic("…")` default is recognised by the
            // call it is, and a pass that left `Null` there typed the coalesce from a void
            // default instead (@PLN179 finding 019).
            let d_nr = self.data.def_nr("n_panic");
            *val = Value::Call(
                d_nr,
                vec![
                    message,
                    self.site_file(call_pos.file.as_str()),
                    Value::Int(call_pos.line as i32),
                ],
            );
            Type::Void
        } else {
            // log_info / log_warn / log_error / log_fatal
            let message = if list.is_empty() {
                Value::str("")
            } else {
                list[0].clone()
            };
            if self.first_pass {
                *val = Value::Null;
                return Type::Void;
            }
            let fn_name = format!("n_{name}");
            let d_nr = self.data.def_nr(&fn_name);
            *val = Value::Call(
                d_nr,
                vec![
                    message,
                    self.site_file(call_pos.file.as_str()),
                    Value::Int(call_pos.line as i32),
                ],
            );
            Type::Void
        }
    }

    /// `@FR-F-Std` (C23-R6) — the definition a name the source WROTE reaches: in the standard
    /// library any of its own, elsewhere the source's own and then the stdlib's `pub` items
    /// ([`crate::data::Data::written_nr`]).  The compiler's own lookups stay `def_nr`.
    pub(crate) fn written_def(&self, key: &str) -> u32 {
        if self.default {
            self.data.def_nr(key)
        } else {
            self.data.written_nr(key)
        }
    }

    pub(crate) fn parse_call(
        &mut self,
        val: &mut Value,
        source: u16,
        name: &str,
        name_pos: &Position,
    ) -> Type {
        // loft#2409 — the arguments are read with expectations of their own; the caller's
        // (an `if` arm's, a return's) is what it was once the call is read.
        let ambient = self.expected.clone();
        let t = self.parse_call_inner(val, source, name, name_pos);
        self.expected = ambient;
        t
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn parse_call_inner(
        &mut self,
        val: &mut Value,
        source: u16,
        name: &str,
        name_pos: &Position,
    ) -> Type {
        let call_pos = *self.lexer.pos();
        let mut list = Vec::new();
        let mut types: Vec<Type> = Vec::new();
        let mut arg_pos: Vec<Position> = Vec::new();
        if self.lexer.has_token(")") {
            // `@FR-L-Fn` — a fn-ref captured from an enclosing scope is called through the one
            // home every other arity takes, which registers the capture and reads the value out
            // of the closure record; resolved here as a plain local it was `Unknown function`.
            if self
                .capture_context
                .iter()
                .any(|(n, t)| n == name && matches!(t.base(), Type::Function(..)))
                && let Some(tp) = self.try_fn_ref_call(val, name, &[], &[], name_pos)
            {
                return tp;
            }
            // Check for zero-argument fn-ref call
            if self.vars.name_exists(VarName::written(name)) {
                let v_nr = self.vars.var(VarName::written(name));
                // Through the LINK as well as bare (`@FR-B-Ref-Uniform`).  A `&fn(…)` local
                // names a fn-ref slot and is callable; read bare this matched nothing and the
                // call fell through to `Unknown function` (loft#1455).
                let slot_tp = Self::fn_slot_type(self.vars.tp(v_nr)).clone();
                let through_link = matches!(self.vars.tp(v_nr), Type::RefVar(_));
                if let Type::Function(param_types, ret_type, _, consts) = slot_tp.clone()
                    && param_types.is_empty()
                {
                    // `@FR-B-Scope` is asked HERE because this site resolves the name itself
                    // rather than through the bare-name read that asks it (loft#1679).
                    if !self.first_pass {
                        self.check_block_scope(v_nr, name, name_pos);
                    }
                    // @PLN85 L1 — callee-attr-space deps must not leak into the
                    // caller (see `fnref_result_type`), and an index naming no visible
                    // argument names the closure this slot carries (loft#1180).
                    let ret_type = Box::new(Self::fnref_result_type(
                        self.fnref_slot_return(*ret_type, consts, &param_types),
                        &[],
                        Self::capturing_fnref_var(&self.vars, v_nr),
                    ));
                    // P227: a text-returning fn-ref call carries its target's `&text`
                    // work buffers at caller-function scope, because a `&text` is a
                    // pointer into the CALLER's frame — the callee cannot conjure one
                    // that outlives its own return.  The call site cannot know which
                    // function the slot holds, so it pushes what the widest candidate of
                    // this signature wants and `State::fn_call_ref` pops the excess once
                    // the target IS known (loft#1116).
                    let work_vars = self.fnref_text_buffer_vars(0, ret_type.as_ref());
                    if self.first_pass {
                        // Pass 1 answers the call's SHAPE too: the expression around it
                        // decides by it (a text `+=` folds into its target only while its
                        // first operand IS the target), and a decision that differs between
                        // the passes shifts every later work buffer's number (loft#662).
                        *val = Value::CallRef(v_nr, Vec::new());
                    } else {
                        self.var_usages(v_nr, true);
                        let mut args = vec![];
                        // inject work-buffer DbRef blocks before __closure (zero-param case).
                        // clear the work buffer before each call so loop iterations start fresh.
                        self.push_fnref_text_buffers(&mut args, &work_vars);
                        // closure is embedded in the 16-byte fn-ref slot; fn_call_ref
                        // pushes it automatically — no explicit injection needed here.
                        // mark captured vars as read at the call site
                        for &cv in &std::mem::take(&mut self.last_closure_captured_vars) {
                            self.var_usages(cv, true);
                        }
                        let call = if through_link {
                            self.call_through_fn_link(v_nr, &slot_tp, args, ret_type.as_ref())
                        } else {
                            Value::CallRef(v_nr, args)
                        };
                        *val = self.step_from_link_slot(call, ret_type.as_ref(), consts);
                    }
                    return *ret_type;
                }
            }
            if self.first_pass {
                let mut def = std::mem::take(&mut self.call_def_name);
                def.clear();
                def.push_str("n_");
                def.push_str(name);
                let d = self.written_def(&def);
                self.last_forward_call = (d == u32::MAX).then(|| def.clone());
                self.last_forward_value = self.forward_value(d, &def);
                self.call_def_name = def;
            }
            self.written_call = true;
            return self.call(val, source, name, &list, &Vec::new(), &[], &[], name_pos);
        }
        // The callee as the call names it: a qualified `pkg::f(…)` is `pkg`'s `f`, not a
        // same-named function of the calling source.
        let fn_def_nr = if self.first_pass {
            None
        } else {
            let key = format!("n_{name}");
            let d_nr = if source == u16::MAX {
                self.written_def(&key)
            } else {
                self.data.source_nr(source, &key)
            };
            (d_nr != u32::MAX).then_some(d_nr)
        };
        let mut arg_idx = 0usize;
        // @PLN187 — each positional argument's abstract alias, checked against the callee's
        // parameters once `dispatch_call` has chosen it.
        let mut arg_aliases: Vec<crate::data::AliasFact> = Vec::new();
        let mut named_facts: Vec<(String, crate::data::AliasFact)> = Vec::new();
        let mut named_args: Vec<(String, Value, Type)> = Vec::new();
        let mut in_named = false;
        let mut reduce_fwd_init: Option<String> = None;
        loop {
            // @F17 — collect named arguments (`name: expr`) at the call site
            // Check for named argument: `name: expr`
            if let Some(arg_name) = self.lexer.peek_named_arg() {
                in_named = true;
                self.lexer.has_identifier(); // consume name
                self.lexer.has_token(":"); // consume :
                // #432 — a named vector-literal argument (`f(v: [10, 255, 20])`)
                // builds at the parameter's element width too.  Map the name to its
                // parameter to seed the hint, then clear it after parsing.
                let hint_d_nr = self.free_call_hint(source, name, &types);
                if hint_d_nr != u32::MAX {
                    for a in 0..self.data.attributes(hint_d_nr) {
                        if self.data.attr_name(hint_d_nr, a) == arg_name {
                            let expected = self.callee_param_hint(hint_d_nr, a, &types);
                            // loft#1067 — `takes(f: |x| { x * 2 })` names the same
                            // parameter the positional form does, so it must infer the
                            // same way; the spelling of the argument is not the axis.
                            if let Some(h) = self.argument_hint(expected) {
                                self.expected = h;
                            }
                            break;
                        }
                    }
                }
                let mut p = Value::Null;
                let t = self.expression(&mut p);
                self.expected = Type::Unknown(0);
                let fact = std::mem::take(&mut self.operand_fact);
                if self.abstract_on() {
                    named_facts.push((arg_name.clone(), fact));
                }
                named_args.push((arg_name, p, t));
                // accept trailing comma on the last named arg.
                if !self.lexer.has_token(",") || self.lexer.peek_token(")") {
                    break;
                }
                continue;
            }
            if in_named && !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Positional argument after named argument"
                );
            }
            // The `⇐` push belongs to THIS argument. Whatever is still in the
            // channel is the ENCLOSING call's expectation, and a nested call must
            // not inherit it: in `take(build_one("arg"))` the string is
            // `build_one`'s `text` parameter, but the channel still held `take`'s
            // parameter type, so the literal was checked against the wrong one.
            // The hints below each set it when they apply; none of them cleared it
            // when they did not.
            self.expected = Type::Unknown(0);
            if let Some(d_nr) = fn_def_nr
                && arg_idx < self.data.attributes(d_nr)
            {
                let expected = self.data.attr_type(d_nr, arg_idx);
                if matches!(expected, Type::Function(..)) {
                    self.expected = expected;
                }
            }
            // @PLN22 Phase 1 — hint the expected enum so a bare value-position
            // variant argument (`f(Red)`) resolves against the parameter's enum.
            // Resolved on BOTH passes (unlike the pass-2-only `fn_def_nr` above):
            // on pass 1 the callee is already registered, and skipping the hint
            // there would let a bare variant become a stray placeholder var that
            // shadows the real variant on pass 2.
            if !in_named {
                // The parameter type this argument is checked against, from whichever
                // spelling of the callee is in scope: a NAMED function's attribute, or a
                // fn-ref VARIABLE's parameter list.  Both answer "the callee's parameter at
                // this position", and reading only the named one is why the whole chain
                // below was unreachable through a lambda — `axis(North)` resolved the bare
                // variant against `fn axis(d: D)` while `lam(North)` was refused for the
                // IDENTICAL declared parameter type, with a message whose cure ("give the
                // target an enum type") the target already satisfied (loft#1280).  It is
                // the fn-ref call-site position of loft#1122's family.
                let hint_d_nr = self.free_call_hint(source, name, &types);
                let hinted = if hint_d_nr != u32::MAX && arg_idx < self.data.attributes(hint_d_nr) {
                    Some(self.callee_param_hint(hint_d_nr, arg_idx, &types))
                } else {
                    self.fnref_param_hint(name, arg_idx)
                };
                // Every spelling of an argument position pushes the same shapes
                // (`argument_hint`): a `fn(…)` for a short lambda (the fn-ref dispatch of
                // loft#1285 carries it), an enum for a bare variant, a collection for a bare
                // literal's element type (#432), a format string's target (@PLN124), and a
                // tuple's member types (loft#1122) — on BOTH passes, because a bare variant
                // seeded on one pass only becomes a stray placeholder on the other.
                if let Some(expected) = hinted
                    && let Some(h) = self.argument_hint(expected)
                {
                    self.expected = h;
                }
            }
            // for map/filter/reduce, infer lambda hint from the vector
            // element type so that short-form |x| lambdas can infer types.
            // Hint from the receiver's BASE, so a `vector<T>?` seeds the lambda exactly as its
            // dense twin does.  The call is still REFUSED below — `map` does not unwrap a
            // nullable receiver any more than `for` iterates one — but the refusal is the only
            // thing the author should hear.  Read through the `?`, `map(v, |e| e.x)` on a
            // `vector<It>?` had nothing to seed `e` with and reported three errors about the
            // LAMBDA before the one about the receiver: *"Cannot infer type for lambda
            // parameter 'e'"*, *"Unknown variable 'e'"*, *"Field of unknown variable"*, and only
            // then *"map: first argument must be a vector"*.  The author was sent to annotate a
            // parameter the dense spelling infers fine (loft#1453).
            // A program definition of the name steers the argument where it has a `fn(…)`
            // parameter here.  Where it has none — it takes another arity, or another type at
            // this position — and the argument IS a lambda, the program's definition cannot be
            // what the call reaches with it, so the builtin's hint stands: withholding it
            // refused `count_if(v, |x| …)` beside an unrelated three-parameter `count_if`.
            let lambda_unsteered = fn_def_nr.is_none()
                || (!Self::seeds_lambda_hint(&self.expected)
                    && (self.lexer.peek_token("|") || self.lexer.peek_token("||")));
            if lambda_unsteered
                && let Some(receiver) = list.first()
                && let Some(h) = self.special_form_callback_hint(name, arg_idx, &types, receiver)
            {
                self.expected = h;
            }
            let mut p = Value::Null;
            // Capture each argument's start so a later type-mismatch diagnostic
            // (in `process_call_args`) points the caret at the argument, not at
            // the cursor drifted to `)` / `,`.
            self.state_trace("arg");
            arg_pos.push(*self.lexer.peek_pos());
            // loft#1883 — a record-backed `&(…)` parameter names its argument's record, so a
            // struct field of tuple type is read with its address.
            let prev_place = self.tuple_place_wanted;
            self.tuple_place_wanted = fn_def_nr.is_some_and(|d| {
                arg_idx < self.data.attributes(d)
                    && matches!(self.data.attr_type(d, arg_idx).base(), Type::RefVar(inner)
                        if matches!(inner.base(), Type::Reference(t, _)
                            if self.data.def(*t).name().starts_with("__tuple<")))
            });
            self.prepare_lambda_argument(name, arg_idx, &arg_aliases); // @PLN187
            // `@FR-Disp-Hint` — an argument a set's definitions do not hint is parsed knowing
            // which set it is for, so an untyped lambda in it is refused naming them.
            self.unhinted_set = if self.first_pass
                || fn_def_nr.is_some()
                || self.free_call_hint(source, name, &types) != u32::MAX
            {
                None
            } else {
                self.unhinted_set_names(name, types.first())
            };
            let prev_fwd_init = std::mem::replace(
                &mut self.pending_reduce_fwd_init,
                if self.first_pass && name == "reduce" && arg_idx == 2 {
                    reduce_fwd_init.take()
                } else {
                    None
                },
            );
            let mut t = self.expression(&mut p);
            self.pending_reduce_fwd_init = prev_fwd_init;
            if self.first_pass && name == "reduce" && arg_idx == 1 && t.is_unknown() {
                reduce_fwd_init = self.last_forward_call.take();
            }
            self.unhinted_set = None;
            self.tuple_place_wanted = prev_place;
            // A member of a call result handed on as an argument is read where it lives
            // (`call_member_view`): the argument binds without copying, so the copy the terminal
            // projection made would be a structure nobody wrote.
            if let Value::Block(bl) = p.unspan()
                && bl.name == "inline ref copy"
                && let Some(Value::Call(_, cargs)) = bl.operators.get(2).map(Value::unspan)
                && let Some(src) = cargs.first().cloned()
                && let Type::Reference(d_nr, _) = *t.base()
                && let Some((viewed, view_tp)) = self.call_member_view(&src, d_nr)
            {
                p = viewed;
                t = view_tp;
            }
            self.expected = Type::Unknown(0);
            let fact = std::mem::take(&mut self.operand_fact);
            if self.abstract_on() {
                arg_aliases.push(fact);
            }
            types.push(t);
            list.push(p);
            arg_idx += 1;
            // accept trailing comma on the last positional arg —
            // matching the struct-enum field list and enum variant list.
            if !self.lexer.has_token(",") || self.lexer.peek_token(")") {
                break;
            }
        }
        self.lexer.token(")");
        // `@FR-T-Ref-Rep` — a tuple LOCAL handed to a callee pass 1 cannot see yet; whether its
        // parameter is a record-backed `&(…)` is judged between the passes
        // (`record_forward_ref_tuple_links`).  A call to an unknown name leaves no IR to walk.
        if self.first_pass {
            for (i, arg) in list.iter().enumerate() {
                if let Value::Var(v) = arg.unspan()
                    && !self.vars.is_argument(*v)
                    && matches!(self.vars.tp(*v).base(), Type::Tuple(_))
                {
                    self.pending_tuple_args.push((
                        self.context,
                        format!("n_{name}"),
                        i,
                        self.vars.name(*v).to_string(),
                    ));
                }
            }
        }
        self.last_called = u32::MAX;
        // The callee a pass-1 call names before it is dispatched: `u32::MAX` for a name no
        // definition holds yet (`note_unsettled_call` reads it with the call's result).
        let mut named = u32::MAX;
        if self.first_pass {
            // The definition name is built in a reused buffer: a call to a declared function, the
            // common case, allocates nothing here (the front-end allocation pins).
            let mut def = std::mem::take(&mut self.call_def_name);
            def.clear();
            def.push_str("n_");
            def.push_str(name);
            named = self.written_def(&def);
            self.last_forward_call = (named == u32::MAX).then(|| def.clone());
            self.last_forward_value = self.forward_value(named, &def);
            self.call_def_name = def;
        }
        // The untyped lambda refused above is the whole answer (`@FR-Disp-Hint`).
        if std::mem::take(&mut self.unhinted_set_refused) {
            return Type::Never;
        }
        let ret = self.dispatch_call(
            val,
            source,
            name,
            &list,
            &types,
            &named_args,
            &call_pos,
            &arg_pos,
            name_pos,
        );
        if self.first_pass {
            self.note_unsettled_call(named, &list, &types, &ret);
        }
        self.recall_vector_builtin(name, arg_aliases.first());
        self.check_call_arguments(val, &arg_aliases, &named_facts);
        // Plan-07 phase 1, step 1.13 — wrap user-typed Call / CallRef
        // at the `(` token position so runtime errors inside the call
        // (panic, divide-by-zero in callee, etc.) can be reported with
        // the call site's source location.  Skip on first pass and skip
        // when dispatch left val unchanged (e.g. early-return paths).
        if !self.first_pass && matches!(val, Value::Call(_, _) | Value::CallRef(_, _)) {
            let inner = std::mem::replace(val, Value::Null);
            *val = Value::with_span(call_pos, inner);
        }
        ret
    }

    /// loft#757 — `store_persist_copy(x, path)` writes the whole STORE `x` lives in,
    /// not `x`.  A keyed collection reached through a struct FIELD shares its struct's
    /// store, so copying it writes a file rooted at that struct, holding the struct and
    /// every sibling collection — and the file then refuses to load into a bare
    /// collection of the same type, which is how every other tool in a pipeline reads it.
    ///
    /// Measured: `struct Wrap { recs: hash<Rec[k]>, other: hash<Oth[j]> }` written via
    /// `w.recs` names `Rec`, `Oth` AND `Wrap` in its sidecar; a bare `hash<Rec[k]>`
    /// local names only `Rec`.  The records are never damaged and a program that loads
    /// through the same container reads its own output perfectly, so nothing surfaces
    /// until a DIFFERENT program loads the file.
    ///
    /// ADVICE, not a warning: writing a field is CORRECT for a program that also loads
    /// through that container.  What goes wrong is a SECOND program loading the same
    /// collection type as a bare local, and no compile-time check can see that program.
    fn check_persist_copy_root(&mut self, name: &str, list: &[Value], arg_pos: &[Position]) {
        if self.first_pass || name != "store_persist_copy" {
            return;
        }
        // A root local reads as `Var`; anything reached THROUGH something else — a
        // field read, an index — is a call to a getter op, and that is exactly the
        // shape whose store belongs to the container rather than to the collection.
        let Some(arg) = list.first() else { return };
        if matches!(arg.unspan(), Value::Var(_)) {
            return;
        }
        let Some(pos) = arg_pos.first().copied() else {
            return;
        };
        diagnostic_at!(
            self.lexer,
            &pos,
            Level::Advice,
            code = "persist-through-field",
            "store_persist_copy writes the whole store this collection lives in, and a \
             collection reached through a field shares its container's store — so the file \
             is written for the container (with every sibling collection in it) and will \
             not load back into a bare collection of this type"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: "copy a local of the collection\'s own type".to_string(),
            condition: Some("another program loads this file — it is fine as-is when the same container reads it back".to_string()),
            edit: None,
            concept: "store image",
            concept_ref: "@F40",
        });
    }

    /// @PLN196 — a call that hands a value to a store file or to the next build: its type
    /// outlives this program, so its layout changes must convert (`Data::surviving`).
    fn note_store_handoff(&mut self, name: &str, types: &[Type]) {
        if self.first_pass
            || self.default
            || !(name.starts_with("store_load")
                || name.starts_with("store_persist")
                || name == "swap_world")
        {
            return;
        }
        if let Some(t) = types.first() {
            self.store_handoffs.push(t.clone());
        }
    }

    /// `@FR-I-Cursor` — one step of the generator `list[0]` (its type `types[0]`): the advance
    /// `g#next` lowers to, and `next(g)` (refused, still lowered).  `None` when the value is no
    /// generator.
    pub(crate) fn generator_step(
        &mut self,
        val: &mut Value,
        list: &[Value],
        types: &[Type],
    ) -> Option<Type> {
        // CO1.6a: next(gen) — advance a coroutine iterator.
        // Encode value_size as second parameter so codegen can emit it.
        // @P327 — same encoding as the for-loop's `iterator()` path
        // in `parser/collections.rs`: high byte = channel tag
        // (1 = unified `next_into` for tuple yields).  Without this,
        // manual `next()` on `iterator<(integer, integer)>` routes
        // through the legacy text channel (size 16 ≡ `&str`) and
        // returns a `String` where Rust expected a tuple.
        // A nullable handle is one too — an element read with a computed index
        // (`next(tasks[i])`, loft#1585) — and a null one advances to done.
        if let Type::Iterator(inner, ..) = types[0].peel_link().base() {
            let yield_tp = (**inner).clone();
            let byte_size = i32::from(crate::variables::size(
                &yield_tp,
                &crate::data::Context::Argument,
            ));
            // @PLAN16 phase 02 — same packed encoding as the
            // for-loop's `iterator()` path; tag 1 = layout-driven
            // tuple walk (kind codes appended as extra args), tag 2 =
            // fn-ref.  `tuple_kinds` is the shared gate so the consumer
            // and the generator's producer never diverge.
            let tkinds = crate::coroutine_layout::tuple_kinds(&yield_tp);
            // #401 — shared channel decision (float/single/enum get their
            // own tags); the for-loop path uses the same helper, so manual
            // `next()` no longer diverges (it dropped float/single/enum →
            // native E0308 on `let var: f64 = coroutine_next_i64(..)`).
            let channel_tag = crate::coroutine_layout::channel_tag(&yield_tp);
            let value_size: i32 = (channel_tag << 8) | byte_size;
            let op = self.data.def_nr("OpCoroutineNext");
            let mut args = list.to_vec();
            args.push(Value::Int(value_size));
            if let Some(kinds) = &tkinds {
                args.extend(kinds.iter().map(|k| Value::Int(k.code())));
            }
            // A TUPLE has no null of its own: an exhausted advance answers a present
            // tuple whose every member is null — what a missed read of a tuple answers
            // (`v[i]` past the end, `@FR-T-Absent`).  The channel cannot say so (the
            // interpreter's null is chosen by byte size, and an `(integer, integer)` is
            // a `Str`'s), so the advance is followed by the generator's own state: the
            // handle is bound once, and an advance that found it done is replaced.
            if let Type::Tuple(members) = yield_tp.base()
                && !members.is_empty()
                && !args.is_empty()
            {
                let members = members.clone();
                let handle_tp = types[0].peel_link().clone();
                let handle = self.create_unique("next_gen", &handle_tp);
                self.vars.defined(handle);
                // A view of the caller's handle: advancing it must not release it.
                self.vars.set_skip_free(handle);
                let got = self.create_unique("next_val", &yield_tp);
                self.vars.defined(got);
                // A pass-through: the tuple is handed to whoever binds this `next()`
                // (`@FR-G-Own`), so this temporary releases nothing it holds.
                self.vars.set_skip_free(got);
                let source = std::mem::replace(&mut args[0], Value::Var(handle));
                let done = self.cl("OpCoroutineExhausted", &[Value::Var(handle)]);
                let nulls = Value::Tuple(members.iter().map(|m| self.null_value(m)).collect());
                *val = v_block(
                    vec![
                        v_set(handle, source),
                        v_set(got, Value::Call(op, args)),
                        v_if(done, nulls, Value::Var(got)),
                    ],
                    yield_tp.clone(),
                    "next_tuple",
                );
                self.expr_not_null = false;
                return Some(yield_tp);
            }
            *val = Value::Call(op, args);
            // The advance answers null once the generator is done, whatever the
            // argument was: a handle read out of a field (`next(t.g)`, loft#1585) must
            // not leave that field's not-null mark for a `??` to call redundant.
            self.expr_not_null = false;
            return Some(yield_tp);
        }
        None
    }

    /// Dispatch a parsed call to the appropriate handler: diagnostics, special
    /// forms (`map/filter/reduce/sort/parallel_for`), fn-ref calls, or normal calls.
    #[allow(clippy::too_many_arguments)]
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn dispatch_call(
        &mut self,
        val: &mut Value,
        source: u16,
        name: &str,
        list: &[Value],
        types: &[Type],
        named_args: &[(String, Value, Type)],
        call_pos: &Position,
        arg_pos: &[Position],
        name_pos: &Position,
    ) -> Type {
        // Every special case below is the compiler's own lowering of a call NAME, and it is a
        // candidate of last resort: taken only when no definition the program declares takes
        // these argument types (`program_definition_applies`).  A program's `sort(r: Roster)`
        // is what `sort(r)` reaches, and `sort(v)` over a vector still takes the lowering.
        // Pass 1 cannot see a definition below the call yet, so there the file's own
        // declarations defer the special form to pass 2, as any later definition is deferred.
        let special = if self.program_definition_applies(source, name, types)
            || (self.first_pass && self.file_has_pending_fn(name))
        {
            ""
        } else {
            name
        };
        if matches!(
            special,
            "assert" | "panic" | "log_info" | "log_warn" | "log_error" | "log_fatal"
        ) {
            return self.parse_call_diagnostic(val, name, list, types, call_pos);
        }
        // `@FR-Slice-Value` — the collection a built-in walks (`map`, `filter`, `reduce`,
        // `par_fold`, `parallel_for`) is a vector-typed position: a vector slice there
        // (`map(v[1..3], f)`) is the fresh vector a bind makes of it (`iterator_as_vector`, the
        // one home), where each lowering refused it as "first argument must be a vector".
        let mut slice_list;
        let mut slice_types;
        let (list, types) = if matches!(
            special,
            "map" | "filter" | "reduce" | "par_fold" | "parallel_for"
        ) && let Some(first) = types.first()
            && let Type::Iterator(elm, ..) = first.base()
            && list.first().is_some_and(Self::slice_shaped)
        {
            slice_list = list.to_vec();
            slice_types = types.to_vec();
            let want = Type::Vector(elm.clone(), crate::data::Deps::none());
            if let Some(vec_tp) = self.iterator_as_vector(&mut slice_list[0], &types[0], &want) {
                slice_types[0] = vec_tp;
            }
            (&slice_list[..], &slice_types[..])
        } else {
            (list, types)
        };
        self.check_persist_copy_root(name, list, arg_pos);
        self.note_store_handoff(name, types);
        match special {
            // @PLN105 Phase 1 — deliver(tag, value): hand the value's descriptor
            // handle to the host. Lower to OpDeliver(tag, value, db_tp), filling
            // db_tp from the value's static type. The value is passed by VALUE (its
            // code), so `@val` is the record DbRef on both backends (no OpCreateStack
            // slot indirection) — one #rust body ⇒ interpret == native.
            "deliver" if types.len() == 2 => {
                self.state_route("call:deliver");
                self.state_route("call:assert");
                if self.first_pass {
                    return Type::Void;
                }
                let val_type = types[1].clone();
                let db_tp = self.get_type(&val_type);
                let op = self.data.def_nr("OpDeliver");
                *val = Value::Call(
                    op,
                    vec![
                        list[0].clone(),
                        list[1].clone(),
                        Value::Int(i32::from(db_tp)),
                    ],
                );
                return Type::Void;
            }
            // @PLN105 Phase 3 — expose(tag, value) / release(tag, value): the long-lived deliver
            // + its unpin. Lowered like `deliver`, filling `db_tp` from the value's static type.
            "expose" | "release" if types.len() == 2 => {
                self.state_route("call:expose");
                if self.first_pass {
                    return Type::Void;
                }
                let db_tp = self.get_type(&types[1].clone());
                let op = self.data.def_nr(if name == "expose" {
                    "OpExpose"
                } else {
                    "OpRelease"
                });
                *val = Value::Call(
                    op,
                    vec![
                        list[0].clone(),
                        list[1].clone(),
                        Value::Int(i32::from(db_tp)),
                    ],
                );
                return Type::Void;
            }
            // @PLN127 arc B — `type_of(x)`: the declared shape of x's TYPE.
            //
            // The id is resolved HERE, so it is a parse-time constant on both
            // backends — the same mechanism `to_json` uses, and the reason the
            // answer needs no runtime name lookup (which `--native` could not
            // give, since it REPLAYS the type table rather than minting it).
            //
            // The argument is not evaluated. Nothing about the answer depends on
            // the value, and evaluating it would mean discarding a result — the
            // one operation loft's ownership model gets wrong most easily. The
            // contract is C's `sizeof`, and it is stated in the doc comment.
            "type_of" if types.len() == 1 => {
                self.state_route("call:type_of");
                if self.first_pass {
                    // First pass still needs the RESULT type, so an enclosing
                    // `t = type_of(v)` infers `TypeInfo` on both passes and the
                    // name-keyed variable tables do not shift underneath.
                    let ti = self.data.def_nr("TypeInfo");
                    return if ti == u32::MAX {
                        Type::Unknown(0)
                    } else {
                        Type::Reference(ti, crate::data::Deps::none())
                    };
                }
                // `get_type` answers the STORAGE type, which is right for its own
                // callers and wrong here for two scalars: a character is stored as
                // an integer, and a boolean has no entry at all. Reflection must
                // answer what the author DECLARED where the descriptor can express
                // it, so those two are named directly; everything else keeps the one
                // derivation, because a second one would be a second thing to drift.
                let d_nr = self.data.def_nr("n_reflect_type");
                let ti = self.data.def_nr("TypeInfo");
                if d_nr == u32::MAX || ti == u32::MAX {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "type_of is unavailable — default/07_reflect.loft did not load"
                    );
                    return Type::Unknown(0);
                }
                if self.data.mentions_type_var(&types[0]) {
                    let idx = self.pending_reflect_types.len();
                    self.pending_reflect_types.push(types[0].clone());
                    *val = Value::Call(
                        d_nr,
                        vec![
                            Value::Int(Self::REFLECT_TYPE_PENDING),
                            list[0].clone(),
                            Value::Int(idx as i32),
                        ],
                    );
                    return Type::Reference(ti, crate::data::Deps::none());
                }
                let kt = self.reflect_type_id(&types[0]);
                *val = Value::Call(d_nr, vec![Value::Int(i32::from(kt))]);
                return Type::Reference(ti, crate::data::Deps::none());
            }
            // @PLN23 S5 — `field_value(x, position)`: the VALUE half of
            // reflection, and the other half of the same parse-time trick.
            //
            // The type id is resolved HERE for the reason `type_of` resolves it
            // here: `--native` REPLAYS the type table rather than minting it, so
            // a runtime name lookup would have nothing to answer from. Unlike
            // `type_of`, the argument IS evaluated — the value is what is being
            // read.
            "field_value" if types.len() == 2 => {
                self.state_route("call:field_value");
                let fv = self.data.def_nr("ValueInfo");
                // Every refusal below still answers `ValueInfo`. The error is
                // already reported, and handing back `Unknown` would cascade a
                // second, misleading complaint about the enclosing variable
                // changing type — which buries the one that says what to fix.
                let answer = if fv == u32::MAX {
                    Type::Unknown(0)
                } else {
                    Type::Reference(fv, crate::data::Deps::none())
                };
                if self.first_pass {
                    // First pass needs the RESULT type so an enclosing
                    // `v = field_value(row, p)` infers `ValueInfo` on both
                    // passes and the name-keyed variable tables do not shift
                    // underneath — the same reason `type_of` does this.
                    return answer;
                }
                // Only a record (or a type variable / open generic instance that may specialise
                // to a record under `@FR-G-Mono`) has fields to read. Refusing non-record types
                // here beats answering `OtherKind` at run time; for a type variable, the check is
                // repeated per monomorph in `resolve_pending_reflection`.
                if !matches!(types[0].peel_link(), Type::Reference(_, _)) {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "field_value needs a record — {} has no fields to read",
                        types[0].source_name(&self.data)
                    );
                    return answer;
                }
                // @PLN23 S7b — a PATH reads through inline records, and it is
                // the same operation at a greater depth rather than a second
                // one: a one-element path answers what the bare position does.
                // So the two share a name and the argument's type picks the
                // lowering, which is the same decision `types.len()` already
                // makes one line up.
                let path_stride: u8 = match &types[1] {
                    Type::Vector(elm, _)
                        if matches!(elm.base(), Type::Integer(_) | Type::Unknown(_)) =>
                    {
                        crate::data::Data::narrow_vector_element(elm).map_or(8, |(_, _, w)| w)
                    }
                    _ => 0,
                };
                let path_form = path_stride != 0;
                if !path_form && !matches!(types[1], Type::Integer(_)) {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "field_value takes a position or a path of positions — {} is neither",
                        types[1].source_name(&self.data)
                    );
                    return answer;
                }
                let fname = if path_form {
                    "n_reflect_field_path"
                } else {
                    "n_reflect_field"
                };
                let d_nr = self.data.def_nr(fname);
                if d_nr == u32::MAX || fv == u32::MAX {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "field_value is unavailable — default/07_reflect.loft did not load"
                    );
                    return answer;
                }
                let stride_bits = if path_form {
                    i32::from(path_stride) << 16
                } else {
                    0
                };
                if self.data.mentions_type_var(&types[0]) {
                    let idx = self.pending_reflect_types.len();
                    self.pending_reflect_types.push(types[0].clone());
                    *val = Value::Call(
                        d_nr,
                        vec![
                            list[0].clone(),
                            list[1].clone(),
                            Value::Int(Self::REFLECT_FIELD_PENDING),
                            Value::Int((idx as i32) | (i32::from(path_stride) << 24)),
                        ],
                    );
                    return Type::Reference(fv, crate::data::Deps::none());
                }
                let kt = self.get_type(&types[0].peel_link().clone());
                *val = Value::Call(
                    d_nr,
                    vec![
                        list[0].clone(),
                        list[1].clone(),
                        Value::Int(stride_bits | i32::from(kt)),
                    ],
                );
                return Type::Reference(fv, crate::data::Deps::none());
            }
            "parallel_for" => return self.parse_parallel_for(val, list, types),
            "par_fold" => return self.parse_par_fold(val, list, types),
            "map" => return self.parse_map(val, list, types),
            "filter" => return self.parse_filter(val, list, types),
            "reduce" if self.reduce_is_special(source, list, types) => {
                return self.parse_reduce(val, list, types);
            }
            "sort" if self.sort_is_special(source, types) => {
                return self.parse_sort(val, list, types);
            }
            "clear"
                if types.len() == 1
                    && matches!(types[0].peel_link().base(), Type::Vector(_, _))
                    && let Some(ops) = self.vector_clear_lowering(&list[0], &types[0]) =>
            {
                self.state_route("call:clear");
                *val = Value::Insert(ops);
                return Type::Void;
            }
            "insert" => return self.parse_insert(val, list, types, arg_pos),
            "reverse" => return self.parse_reverse(val, list, types),
            "reserve" => return self.parse_reserve(val, list, types),
            "any" => return self.parse_any(val, list, types),
            "all" => return self.parse_all(val, list, types),
            "count_if" => return self.parse_count_if(val, list, types),
            "next" if types.len() == 1 => {
                self.state_route("call:next");
                // `@FR-I-Cursor` (C23-R9) — the step a program writes is `g#next`; `next(g)` is
                // refused and still lowered, so the refusal is all that is said.
                if let Some(tp) = self.generator_step(val, list, types) {
                    self.refuse_step_by_name(&list[0], name_pos, false);
                    return tp;
                }
                if self.first_pass {
                    return Type::Unknown(0);
                }
            }
            // A nullable iterator is one too: a null handle answers true (`coroutine_exhausted`).
            // `@FR-I-Peek` — `peek(c)`: the item the next step gives, left in the cursor.  A
            // record it answers is a view of the one the cursor keeps (the step that takes it
            // hands it over); a text is a copy.
            "peek"
                if types.len() == 1
                    && matches!(types[0].peel_link().base(), Type::Iterator(..)) =>
            {
                let Type::Iterator(inner, ..) = types[0].peel_link().base() else {
                    return Type::Unknown(0);
                };
                let yield_tp = (**inner).clone();
                if matches!(yield_tp.base(), Type::Tuple(_)) {
                    if !self.first_pass {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "`peek` shows the end as null, and a tuple has no null of its own — \
                             step with `next` and keep what it gave"
                        );
                    }
                    return yield_tp;
                }
                let byte_size = i32::from(crate::variables::size(
                    &yield_tp,
                    &crate::data::Context::Argument,
                ));
                let channel_tag = crate::coroutine_layout::channel_tag(&yield_tp);
                let value_size: i32 = (channel_tag << 8) | byte_size;
                *val = Value::Call(
                    self.data.def_nr("OpCursorPeek"),
                    vec![list[0].clone(), Value::Int(value_size)],
                );
                return match (yield_tp.base(), list[0].unspan()) {
                    (Type::Reference(..) | Type::Enum(_, true, _), Value::Var(v)) => {
                        yield_tp.depending(*v)
                    }
                    _ => yield_tp,
                };
            }
            "exhausted"
                if types.len() == 1
                    && matches!(types[0].peel_link().base(), Type::Iterator(..)) =>
            {
                self.state_route("call:exhausted");
                // CO1.3c: exhausted(gen) on a coroutine iterator.
                let op = self.data.def_nr("OpCoroutineExhausted");
                *val = Value::Call(op, list.to_vec());
                return Type::Boolean;
            }
            // `type_name(x)` / `typedef(x)` reach here only when the program declares a function
            // of that name (`parse_variable` then parses an ordinary call) and none of its
            // definitions takes `x`: the special form answers for the argument's type, as it
            // does when nothing is declared.  The argument is not evaluated — `type_of`'s rule.
            "type_name" if types.len() == 1 => {
                self.state_route("call:type_name");
                if !self.first_pass {
                    *val = self.type_name_value(&types[0]);
                }
                return Type::Text(Deps::none());
            }
            "typedef" if types.len() == 1 => {
                self.state_route("call:typedef");
                let tp = self.data.def(self.data.type_def_nr(&types[0])).known_type();
                *val = Value::Int(i32::from(tp));
                return Type::Integer(IntegerSpec {
                    min: 0,
                    max: 65536,
                    not_null: false,
                    forced_size: None,
                });
            }
            _ => {}
        }
        // loft#1147 — `assert_eq` / `assert_ne` take the CALLER's position, exactly as
        // `assert` does and for the same reason: a failure that names `01_code.loft` names
        // the forwarder rather than the test that broke.  Unlike `assert` they are NOT
        // rewritten here — they are ordinary generic loft functions whose bodies live in the
        // stdlib, and their bound is what makes them work on any type — so this supplies the
        // two position arguments and nothing else.  The label is optional: with two
        // arguments the message is the two values alone, which a source position already
        // qualifies.
        if matches!(name, "assert_eq" | "assert_ne")
            && (list.len() == 2 || list.len() == 3)
            && named_args.is_empty()
            // `n_`-prefixed: user-level functions live under that namespace (CODE.md), and
            // the bare name resolves to nothing.  The guard keeps a project that has not
            // loaded the stdlib — or one defining its own two-argument `assert_eq` — on the
            // ordinary call path instead of being handed arguments its signature lacks.
            && self.data.def_nr(&format!("n_{name}")) != u32::MAX
        {
            let mut args = list.to_vec();
            let mut tps = types.to_vec();
            if args.len() == 2 {
                args.push(Value::str(""));
                tps.push(Type::Text(Deps::none()));
            }
            args.push(self.site_file(call_pos.file.as_str()));
            tps.push(Type::Text(Deps::none()));
            args.push(Value::Int(call_pos.line as i32));
            tps.push(Type::Integer(IntegerSpec::wide()));
            self.written_call = true;
            return self.call(
                val, source, name, &args, &tps, named_args, arg_pos, name_pos,
            );
        }
        if let Some(tp) = self.try_fn_ref_call(val, name, list, types, name_pos) {
            return tp;
        }
        self.written_call = true;
        self.call(
            val, source, name, list, types, named_args, arg_pos, name_pos,
        )
    }

    /// The parameter type at `arg_idx` when `name` is a fn-ref in scope — a local of
    /// `Type::Function`, or one this lambda can capture from the enclosing scope.
    ///
    /// The `⇐` expected-type channel's argument push reads a NAMED function's attribute, and
    /// a lambda has no `n_<name>` definition to read.  Its declared parameter list says the
    /// same thing, so this is the second spelling of one question rather than a second
    /// question (loft#1280).
    fn fnref_param_hint(&self, name: &str, arg_idx: usize) -> Option<Type> {
        let v_nr = self.vars.var(VarName::written(name));
        let tp = if v_nr == u16::MAX {
            // A fn-ref reached only through the capture context — the same lookup
            // `try_fn_ref_call` makes before the variable exists in this scope.
            self.capture_context
                .iter()
                .find(|(n, t)| n == name && matches!(t, Type::Function(..)))
                .map(|(_, t)| t.clone())?
        } else {
            self.vars.tp(v_nr).clone()
        };
        match tp.base() {
            Type::Function(params, ..) => params.get(arg_idx).cloned(),
            _ => None,
        }
    }

    /// Try to dispatch as a call through a function-reference variable.
    /// Returns `Some(return_type)` if `name` is a fn-ref variable, `None` otherwise.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn try_fn_ref_call(
        &mut self,
        val: &mut Value,
        name: &str,
        list: &[Value],
        types: &[Type],
        name_pos: &Position,
    ) -> Option<Type> {
        // P215: name lookup for outer-scope fn-ref captures.
        //
        // Bare-name reads route through `parser/objects.rs:162-200`
        // which scans `capture_context`; call syntax `name(args)`
        // bypasses that path and lands here.  When `name` matches a
        // `Type::Function` capturable from the outer scope, we need
        // to (a) push it to `captured_names` (drives
        // `synthesize_closure_record`'s attribute set), (b) create a
        // placeholder local var on the first pass so subsequent
        // lookups find it.  At call-emit time below, an
        // `is_outer_fnref` test on `capture_context` decides whether
        // to wrap the CallRef in a closure-record load.
        let outer_fnref_type = self
            .capture_context
            .iter()
            .find(|(n, t)| n == name && matches!(t, Type::Function(..)))
            .cloned()
            .map(|(_, t)| t);
        if !self.vars.name_exists(VarName::written(name)) {
            let ctype = outer_fnref_type.clone()?;
            if !self.captured_names.iter().any(|(n, _)| n == name) {
                self.captured_names.push((name.to_string(), ctype.clone()));
            }
            let v_nr = self.create_var(VarName::written(name), &ctype);
            self.var_usages(v_nr, true);
        } else if outer_fnref_type.is_some() && !self.captured_names.iter().any(|(n, _)| n == name)
        {
            // Second-pass: var exists from first pass but
            // captured_names is fresh (reset per-lambda).  Re-record.
            if let Some(ctype) = outer_fnref_type.clone() {
                self.captured_names.push((name.to_string(), ctype));
            }
        }
        let v_nr = self.vars.var(VarName::written(name));
        // Through the LINK as well as bare — see the zero-argument twin (loft#1455).
        let slot_tp = Self::fn_slot_type(self.vars.tp(v_nr)).clone();
        let through_link = matches!(self.vars.tp(v_nr), Type::RefVar(_));
        let Type::Function(param_types, ret_type, _, param_consts) = slot_tp.clone() else {
            return None;
        };
        // `@FR-B-Scope`, asked only once the name is known to BE a fn-ref slot: a name that is
        // no local's falls through to the ordinary call below, where the function's own
        // spelling decides.  The zero-argument twin asks the same question at its own site.
        if !self.first_pass {
            self.check_block_scope(v_nr, name, name_pos);
        }
        // @PLN85 L1 — callee-attr-space deps must not leak into the caller
        // (see `fnref_result_type`): map visible-param deps through the actual
        // argument types; an index naming no visible argument names the closure this slot
        // carries, and only a CAPTURING slot has one (loft#1180).
        let mut ret_type = Box::new(Self::fnref_result_type(
            self.fnref_slot_return(*ret_type, param_consts, &param_types),
            types,
            Self::capturing_fnref_var(&self.vars, v_nr),
        ));
        // loft#1327 — an OPAQUE target's heap return may be one of the arguments, and the fn
        // TYPE cannot say so.
        //
        // `(O-Move)` puts the obligation on the return type: *"if the return borrows a
        // parameter, the return type records it"*.  A DEFINITION records it — that is what
        // `fnref_result_type` above maps into the caller's space.  A fn TYPE has nowhere to
        // write it: `fn(vector<integer>?) -> vector<integer>` is the whole of what the author
        // may spell, so the deps arrive empty whatever the target does.  Empty deps then read
        // as *"the callee minted this"*, `u` is typed an owner, and scope exit frees it —
        // releasing the CALLER's vector on the arm where the closure handed its argument back,
        // silently, with the next allocation reusing the slot.
        //
        // A fn-typed PARAMETER is the case where the target is unknowable from this body: no
        // assignment in it can be read to resolve one.  So the return borrows what it might
        // borrow — every heap argument, rooted through the same walk the @P290 bracket uses —
        // and a non-empty dep is what stops the free.  It costs the MINTING arm its owner (one
        // store per call, announced at exit); that trade is the standing one, because a leak is
        // recoverable where a premature free is not.
        //
        // Narrow to a parameter deliberately: a fn-ref LOCAL is resolved from its assignment by
        // `Scopes::fnref_target`, and every route built on that (the lift, the identity free)
        // reads the empty deps this leaves alone.  A local assigned two different lambdas is
        // opaque too and is NOT covered here — the parser cannot see that, and the same free
        // reaches it.
        if self.vars.is_argument(v_nr)
            && crate::data::is_dbref(ret_type.base())
            && ret_type.depend().is_empty()
        {
            let borrows: Vec<u16> = list
                .iter()
                .zip(types.iter())
                .filter(|(_, t)| crate::data::is_dbref(t.base()))
                .filter_map(
                    |(v, _)| match crate::use_analysis::view_root_slots(&self.data, v) {
                        Some(roots) => roots.first().copied(),
                        None => None,
                    },
                )
                .collect();
            if !borrows.is_empty() {
                *ret_type = ret_type.with_deps(&Deps::frame(borrows));
            }
        }
        let ret_type = ret_type;
        // P227 — see the zero-argument twin above: the call site pushes the widest
        // candidate's `&text` buffer count and the dispatcher pops the excess, because a
        // `&text` points into the CALLER's frame and only the caller can supply one that
        // outlives the call (loft#1116).
        let store_text_ret = param_consts.ret_ref()
            && matches!(
                ret_type.base(),
                Type::RefVar(inner) if matches!(inner.base(), Type::Text(_))
            )
            && {
                let cands = slot_tp
                    .base()
                    .fn_return_deps_attrs()
                    .unwrap_or_else(|| vec![0]);
                cands.len() == 1 && {
                    let p = cands[0];
                    !param_types
                        .get(p)
                        .is_some_and(|pt| matches!(pt.base(), Type::RefVar(_)))
                        || list.get(p).is_some_and(|a| self.is_text_place(a))
                }
            };
        let slot_ret_param = if param_consts.ret_ref()
            && let Some(d) = self.data.out_of_line_def(ret_type.as_ref())
        {
            let cands = slot_tp
                .base()
                .fn_return_deps_attrs()
                .unwrap_or_else(|| vec![0]);
            (cands.len() == 1
                && param_types
                    .get(cands[0])
                    .is_some_and(|pt| self.data.slot_link_def(pt) == Some(d)))
            .then(|| cands[0])
        } else {
            None
        };
        let work_vars = self.fnref_text_buffer_vars(param_types.len(), ret_type.as_ref());
        if self.first_pass {
            // Pass 1 answers the call's shape, as the zero-argument twin above does.
            self.note_fn_value_hand_ons(&param_types, list);
            let mut callref_pres = Vec::new();
            for (i, expected) in param_types.iter().enumerate() {
                if matches!(expected.base(), Type::RefVar(_))
                    && let Some(arg) = list.get(i)
                    && let Some((setup, _, _)) = Self::peel_place_ref_call(arg)
                {
                    callref_pres.extend(setup);
                }
            }
            *val = Value::CallRef(v_nr, list.to_vec());
            if let Some(p) = slot_ret_param {
                return Some(self.wrap_slot_place_call(val, p, ret_type.as_ref(), callref_pres));
            }
            if param_consts.ret_ref() && matches!(ret_type.base(), Type::RefVar(_)) {
                return Some(self.wrap_refvar_place_call(
                    val,
                    ret_type.as_ref(),
                    store_text_ret,
                    callref_pres,
                ));
            }
            return Some(*ret_type);
        }
        {
            if list.len() != param_types.len() {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Function reference '{name}' expects {} argument(s), got {}",
                    param_types.len(),
                    list.len()
                );
                return Some(*ret_type);
            }
            for (i, expected) in param_types.iter().enumerate() {
                self.report_const_argument(
                    &list[i],
                    expected,
                    param_consts.is(i),
                    crate::parser::ConstHandOff::FnRef {
                        callee: Some(name),
                        nr: i,
                    },
                );
            }
            let mut converted = list.to_vec();
            let mut callref_pres = Vec::new();
            self.pending_arg_pres.clear();
            self.pending_arg_posts.clear();
            for (i, expected) in param_types.iter().enumerate() {
                if matches!(expected.base(), Type::RefVar(_))
                    && let Some((setup, call, tail)) = Self::peel_place_ref_call(&converted[i])
                {
                    if !param_consts.is(i) && self.call_is_const_place_ref(&call) {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "Cannot pass a `const &` return place to mutable `&` parameter {} of '{name}' — \
                             declare the parameter `const &` or pass a local copy",
                            i + 1
                        );
                    }
                    callref_pres.extend(setup);
                    converted[i] = tail;
                }
                self.convert(&mut converted[i], &types[i], expected);
            }
            // loft#2146 — the temps `convert` linked an argument through, set up and stored back.
            let arg_pres = std::mem::take(&mut self.pending_arg_pres);
            let arg_posts = std::mem::take(&mut self.pending_arg_posts);
            // `@FR-F-ParamText` — a closure may grow the store a text argument views.
            self.copy_store_text_args_to(&param_types, &mut converted);
            // inject hidden work-buffer DbRef args for text-returning lambdas.
            // Each block emits OpCreateStack → 12-byte DbRef, matching callee's &text param.
            // Order: visible params → work bufs → __closure (must match callee slot layout).
            // prepend v_set(wv, "") to clear the buffer so loop iterations start fresh.
            // `@FR-I-Break` — a parameter the function type writes `iterator<T[#break]>` takes
            // a flag right after the visible arguments, where the callee's signature put it.
            let break_mark = self.break_checks.len();
            for (i, pt) in param_types.iter().enumerate() {
                if pt.declares_break() {
                    let arg = converted.get(i).cloned();
                    let written = match arg.as_ref().map(Value::unspan) {
                        Some(Value::Var(v)) => self.vars.name(*v).to_string(),
                        _ => format!("argument {}", i + 1),
                    };
                    let flag = self.break_flag_arg(arg.as_ref(), name, &written);
                    converted.push(flag);
                }
            }
            self.push_fnref_text_buffers(&mut converted, &work_vars);
            // inject hidden __closure argument — the closure allocation
            // expression is generated inline so it runs at the call site, avoiding
            // closure is embedded in the 16-byte fn-ref slot; fn_call_ref
            // pushes it automatically — no explicit injection needed at call sites.
            // mark captured vars as read at the call site
            for &cv in &std::mem::take(&mut self.last_closure_captured_vars) {
                self.var_usages(cv, true);
            }
            self.var_usages(v_nr, true);
            // P215: if we just captured this name from outer scope,
            // populate the placeholder var from the closure record's
            // field BEFORE the CallRef.  Without this the CallRef
            // reads garbage from the uninitialised local slot.  The
            // closure-record attribute was registered in
            // `synthesize_closure_record` (parser/vectors.rs:762);
            // `closure_param` (parser/vectors.rs:419) holds the DbRef
            // at runtime.  `get_field` produces the (d_nr,
            // closure_DbRef) tuple via the new fn_ref_field_read
            // gate added in P215 (parser/mod.rs::get_field).
            let mut call_ir = if through_link {
                self.call_through_fn_link(v_nr, &slot_tp, converted, ret_type.as_ref())
            } else {
                Value::CallRef(v_nr, converted)
            };
            self.wrap_break_checks(&mut call_ir, &ret_type, break_mark);
            // `@C182` — a function value of a link-slot return hands back the link word.
            if slot_ret_param.is_none() {
                call_ir = self.step_from_link_slot(call_ir, ret_type.as_ref(), param_consts);
            }
            // The write-backs around the stepped call, as a named call's are (`calls.rs`).
            self.wrap_arg_write_backs(&mut call_ir, &ret_type, arg_pres, arg_posts);
            // P215: detect "this name was captured from outer scope" by
            // checking `captured_names` (populated either in this turn
            // through Step 1 above, or in a prior pass).  `name_exists`
            // returns true on the second pass even for captured names
            // (placeholder var was created in first pass), so we can't
            // gate just on `captured_via_closure` — that flag only
            // fires on the first pass when the var is created fresh.
            // P215: detect captured-from-outer status via
            // `capture_context` rather than `captured_names`, since
            // `captured_names` only tracks captures ADDED during the
            // current pass — second-pass `inner(y)` lookups don't
            // re-add and the flag would miss them.  `capture_context`
            // is populated at `parse_lambda` entry from the outer
            // scope's all-names (parser/vectors.rs:364) and is stable
            // across both passes.
            let was_captured = self
                .capture_context
                .iter()
                .any(|(n, t)| n == name && matches!(t, Type::Function(..)));
            if was_captured
                && self.closure_param != u16::MAX
                && let closure_rec_d = self.data.def(self.context).closure_record()
                && closure_rec_d != u32::MAX
            {
                let f_nr = self.capture_attr(self.context, closure_rec_d, name);
                if f_nr != usize::MAX {
                    // loft#1869, `@FR-L-CapOwn` — the local is a VIEW of the captured fn-ref:
                    // the closure record it names belongs to this closure's record, never to
                    // the call that reads it.
                    if !self.first_pass {
                        let tp = self.vars.tp(v_nr).depending(self.closure_param);
                        self.change_var_type(v_nr, &tp);
                    }
                    let load = self.closure_capture_read(closure_rec_d, f_nr);
                    *val = v_block(
                        vec![crate::data::v_set(v_nr, load), call_ir],
                        *ret_type.clone(),
                        "captured_fn_ref_call",
                    );
                    return Some(*ret_type);
                }
            }
            *val = call_ir;
            if let Some(p) = slot_ret_param {
                return Some(self.wrap_slot_place_call(val, p, ret_type.as_ref(), callref_pres));
            }
            if param_consts.ret_ref() && matches!(ret_type.base(), Type::RefVar(_)) {
                return Some(self.wrap_refvar_place_call(
                    val,
                    ret_type.as_ref(),
                    store_text_ret,
                    callref_pres,
                ));
            }
            if !callref_pres.is_empty() {
                let call = std::mem::replace(val, Value::Null);
                callref_pres.push(call);
                *val = v_block(callref_pres, *ret_type.clone(), "amp arg setup");
            }
            // for void-return capturing lambdas, write updated closure
            // record fields back to the corresponding outer variables so the caller
            // observes mutations made inside the lambda body (e.g. `count += x`).
            // Non-void returns are not handled here — they require a temp to hold
            // the return value while writing back, which is left for A5.6 (1.1+).
            if matches!(*ret_type, Type::Void)
                && let Some(closure_w) = self.vars.closure_var_of(v_nr)
                && let Type::Reference(closure_rec_d, _) = self.vars.tp(closure_w).clone()
            {
                let n_attrs = self.data.attributes(closure_rec_d);
                let mut block: Vec<Value> = vec![val.clone()];
                for aid in 0..n_attrs {
                    let cap_name = self.data.attr_name(closure_rec_d, aid).clone();
                    let outer_v = self.vars.var(crate::variables::VarName::written(&cap_name));
                    // Plan-22 phase 02d-iii.e + @P319 — skip the
                    // write-back for ALL shared-reference captures,
                    // i.e. those stored in the closure record via the
                    // auto-Reference 12-byte DbRef encoding (the
                    // closure attribute is `Reference(d, deps)` with
                    // NON-EMPTY deps).  This covers boxed `__cell_<T>`
                    // scalars (02d-iii.e, the original case) AND struct
                    // / reference captures such as a captured `Mesh`
                    // whose `.vertices` vector is appended to inside the
                    // lambda (@P319).
                    //
                    // For these the closure holds a DbRef into the LIVE
                    // outer value, so body mutations already propagate
                    // through the shared store.  A bare
                    // `v_set(outer, OpGetDbRef(rec, off))` copies that
                    // 12-byte DbRef back over itself — a value no-op —
                    // but the reassignment's free-old-ref step releases
                    // the store the closure record still references.
                    // That premature free lets the next call reuse the
                    // store, clobbering the captured value: silent data
                    // loss when the trampled field is at offset 0 (a
                    // `len` reads back 0), or a SIGSEGV in `new_record`
                    // when it is at a non-zero offset.  Native compiles
                    // the same IR without the free, so this corrupted
                    // only the interpreter.  Only genuine by-VALUE
                    // captures (inline-bytes encoding, empty deps) need
                    // the write-back to observe their mutations.
                    if matches!(
                        self.data.attr_type(closure_rec_d, aid),
                        Type::Reference(_, ref deps) if !deps.is_empty()
                    ) {
                        continue;
                    }
                    // The binding may be no variable of THIS scope at all: the lambda being
                    // called reaches past it, and this scope is itself a lambda that captured
                    // the name on its behalf.  Then the write-back goes into this lambda's own
                    // closure record, so the next level out observes it the same way.  Asked
                    // BEFORE the value is built, because emitting the read and discarding it
                    // changes what every other function compiles to.
                    let relayed = if outer_v == u16::MAX {
                        self.relayed_capture_attr(&cap_name)
                    } else {
                        None
                    };
                    if outer_v == u16::MAX && relayed.is_none() {
                        continue;
                    }
                    let field_val = self.get_field(closure_rec_d, aid, Value::Var(closure_w));
                    if outer_v != u16::MAX {
                        block.push(v_set(outer_v, field_val));
                    } else if let Some((rec, fnr)) = relayed {
                        let back = self.set_field_no_check(
                            rec,
                            fnr,
                            0,
                            Value::Var(self.closure_param),
                            field_val,
                        );
                        block.push(back);
                    }
                }
                if block.len() > 1 {
                    // Use Insert rather than Block: we must NOT create a new scope
                    // here because ___clos_1 (closure_w) is owned by the outer scope.
                    // A Block would cause scopes.rs to emit OpFreeRef at the inner
                    // scope exit, leaving a dangling ref for the next call.
                    *val = Value::Insert(block);
                }
            }
        }
        Some(*ret_type)
    }

    // Validate and rewrite a user-friendly `parallel_for(fn f, vec, threads)` call
    // into a `Value::Call(n_parallel_for_d_nr, [input, elem_size, return_size, threads, func])`.
    //
    // The parser intercepts calls by name "parallel_for" before normal overload
    // resolution.  Compile-time checks performed here:
    // - First arg must be `Type::Function(args, ret)` (a function's bare name or a lambda).
    // - Second arg must be `Type::Vector(T, _)`.
    // - Worker's first parameter must be a reference to T (type checked by name).
    // - Return type must be a primitive: integer, long, float, or boolean.
    // - Extra arg count must match the worker's extra parameters (args[1..]).
    /// loft#1959 — does a named fold's signature fit `fn(U, T) -> U` for this call?  Refuses
    /// the first part that does not, naming it, and converts `init` into the accumulator
    /// parameter's type.  A `[]` init carries no type, so it fits only a collection accumulator.
    fn reduce_signature_fits(
        &mut self,
        init: &mut Value,
        init_tp: &Type,
        elem_tp: &Type,
        params: &[Type],
        ret: &Type,
    ) -> bool {
        let acc = &params[0].without_deps();
        let elem_param = &params[1].without_deps();
        let ret = &ret.without_deps();
        let init_bare = init_tp.without_deps();
        let misfit = if init_bare.is_unknown() {
            (!acc.is_unknown() && !Self::is_collection_type(acc.base())).then(|| {
                format!(
                    "the initial value gives no type, and the fold accumulates `{}`",
                    acc.source_name(&self.data)
                )
            })
        } else if !acc.is_unknown() && !self.convert(init, &init_bare, acc) {
            Some(format!(
                "the initial value is `{}`, but the fold's accumulator parameter takes `{}`",
                init_bare.source_name(&self.data),
                acc.source_name(&self.data)
            ))
        } else if !elem_param.is_unknown() && !self.can_convert(&elem_tp.without_deps(), elem_param)
        {
            Some(format!(
                "the elements are `{}`, but the fold's element parameter takes `{}`",
                elem_tp.source_name(&self.data),
                elem_param.source_name(&self.data)
            ))
        } else if !acc.is_unknown() && !ret.is_unknown() && !self.can_convert(ret, acc) {
            Some(format!(
                "the fold answers `{}`, but its accumulator parameter takes `{}` — it answers \
                 what it accumulates",
                ret.source_name(&self.data),
                acc.source_name(&self.data)
            ))
        } else {
            None
        };
        let Some(why) = misfit else {
            return true;
        };
        diagnostic!(
            self.lexer,
            Level::Error,
            "reduce: {why}; the fold is `fn(accumulator, element) -> accumulator`"
        );
        false
    }

    /// Compiler special-case for `reduce(v: vector<T>, init: U, f: fn(U, T) -> U) -> U`.
    /// Generates inline bytecode equivalent to a left-fold over the vector.
    /// Does a value of this type live in a STORE (or a text buffer) rather than in the
    /// stack slot itself?  The question the callback builtins ask (loft#945/#951): a
    /// callee answering one of these is handed a caller-allocated buffer, and the
    /// hand-built per-element call each builtin lowers cannot always supply one.
    pub(crate) fn is_heap_storage(t: &Type) -> bool {
        match t.base() {
            Type::Text(_)
            | Type::Vector(_, _)
            | Type::Reference(_, _)
            | Type::Enum(_, true, _)
            | Type::RefVar(_)
            | Type::Sorted(_, _, _)
            | Type::Hash(_, _, _)
            | Type::Index(_, _, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _) => true,
            Type::Tuple(elems) => elems.iter().any(Self::is_heap_storage),
            _ => false,
        }
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn parse_reduce(&mut self, val: &mut Value, list: &[Value], types: &[Type]) -> Type {
        self.state_route("parse_reduce");
        if self.first_pass {
            // The accumulator is the fold's first parameter (loft#1959); the initial value
            // answers only when the fold does not say.
            let predicted = if let Some(Type::Function(params, ..)) = types.get(2)
                && let Some(acc) = params.first()
                && !acc.is_unknown()
            {
                acc.without_deps()
            } else if types.len() >= 2 {
                types[1].clone()
            } else {
                Type::Unknown(0)
            };
            *val = v_block(Vec::new(), predicted.clone(), "reduce");
            return predicted;
        }
        if list.len() != 3 {
            diagnostic!(
                self.lexer,
                Level::Error,
                "reduce requires 3 arguments: reduce(vector, init, f)"
            );
            return Type::Unknown(0);
        }
        let Some(in_elem_type) = self.combinator_source_elem(&types[0]) else {
            if !self.nullable_collection_refusal(
                &types[0],
                "reduce over",
                "can be folded",
                "the initial value",
            ) {
                self.refuse_combinator_source("reduce", &types[0]);
            }
            return Type::Unknown(0);
        };
        let (fn_param_types, fn_ret_type) = if let Type::Function(params, ret, ..) = &types[2] {
            (params.clone(), *ret.clone())
        } else {
            diagnostic!(
                self.lexer,
                Level::Error,
                "reduce: third argument must be a function — pass its name, or a lambda `|acc, x| {{ … }}`"
            );
            return Type::Unknown(0);
        };
        if fn_param_types.len() != 2 {
            diagnostic!(
                self.lexer,
                Level::Error,
                "reduce: function must take exactly two arguments (accumulator, element)"
            );
            return Type::Unknown(0);
        }
        // loft#1540 — the elements of a const collection reach the callback's parameter only when
        // it is `const` (a short lambda over a const subject is hinted so; see `lambda_hint`'s
        // callers).
        if !self.first_pass
            && let Some(consts) = types.get(2).and_then(Type::function_consts)
            && let Some(elem_param) = fn_param_types.get(1)
        {
            let elem_param = elem_param.clone();
            self.report_const_argument(
                &list[0],
                &elem_param,
                consts.is(1),
                crate::parser::ConstHandOff::Callback {
                    builtin: "reduce",
                    nr: 1,
                },
            );
        }
        // loft#956 — the FOLD FUNCTION's first parameter is what the accumulator type is.
        //
        // An empty `[]` written as the init argument carries no element type of its own, so
        // it arrives here as `Unknown(0)` — and every question asked below is asked of the
        // init's type.  `is_heap_storage` answers false for `Unknown`, so the collection
        // refusal did not fire, and `reduce_acc` was minted with no type at all: the
        // interpreter read it back EMPTY and `--native` reached `rust_type` with a `Never`
        // and panicked (*"Incorrect type Never"*).  Both silent about the real cause, which
        // is that nothing had said what `[]` was empty OF.
        //
        // The signature has always known.  `f: fn(U, T) -> U` names `U` in its first
        // parameter, and the init only has to be assignable to it, so read the accumulator
        // off the fold rather than off the literal.  That makes the diagnostic below name
        // the type the program actually meant, and it is the inference the fold needs
        // anyway on the day a collection accumulator is supported.
        let mut acc_type = types[1].clone();
        if acc_type.is_unknown() && !fn_param_types[0].is_unknown() {
            acc_type = fn_param_types[0].without_deps();
        }
        // loft#951 — a COLLECTION accumulator is refused rather than mis-compiled.  Text
        // is not: it is handled below, by the same work-buffer route an ordinary
        // `acc = f(acc, x)` assignment takes.
        //
        // A collection is a different defect with a different shape, not the same one one
        // size larger, which is why it is still refused after loft#951: the fold has to
        // hand the callee a buffer per step, and a collection's is not the text one.
        // @PLN165 E7 — which lowering a template's accumulator takes is the monomorph's to
        // decide: the fold below for a scalar or `text`, the declaration's instance for any
        // other `U`.  The three argument types ride in the stamp's result (`TV_REDUCE`).
        if self.is_type_var_element(&acc_type) {
            let carried = Type::Tuple(vec![types[0].clone(), acc_type.clone(), types[2].clone()]);
            *val = v_block(list.to_vec(), carried, Self::TV_REDUCE);
            return acc_type;
        }
        // loft#1959 — the fold's signature must fit `fn(U, T) -> U`: the initial value is the
        // accumulator parameter's type, the element the element parameter's, and the fold
        // answers what it accumulates.  The accumulator IS the fold's first parameter, so the
        // initial value is converted into it rather than the other way round; unchecked, a
        // float init folded through an integer function read the float's bits as an integer.
        let mut init_code = list[1].clone();
        if !self.reduce_signature_fits(
            &mut init_code,
            &types[1],
            &in_elem_type,
            &fn_param_types,
            &fn_ret_type,
        ) {
            return Type::Unknown(0);
        }
        if !fn_param_types[0].is_unknown() {
            acc_type = fn_param_types[0].without_deps();
        }
        // Still unresolved: neither the init nor the signature said what this folds into.
        // Refuse and name the hole — a variable with no type reaches codegen as `Never`,
        // which is an internal compiler error on `--native` and an empty read on the
        // interpreter (loft#956).
        if acc_type.is_unknown() {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`reduce` cannot tell what its accumulator holds — the initial value gives \
                 no type (`[]` is empty of nothing in particular) and the fold function's \
                 first parameter does not say either. Annotate it: \
                 `acc: <type> = <init>; v.reduce(acc, f)`"
            );
            return Type::Unknown(0);
        }
        // A function named at the call lowers to its definition number, which the fold calls.
        // A function VALUE reaches here only when the declaration `reduce<T, U>` did not take
        // it although its signature fits — an initial value that converts to the accumulator
        // without being it, which a type variable does not do.
        // `@FR-I-Reduce` (loft#2658, loft#2712): a source that is not a vector has no
        // declaration to take a function value or a non-`text` heap accumulator (`reduce<T, U>`
        // is declared over `vector<T>`), so the fold calls through a `reduce_fn` local here,
        // letting `CallRef`'s scope-pass lift manage heap return buffers per step.
        let source_is_vector = matches!(types[0].peel_link(), Type::Vector(_, _));
        let heap_acc =
            Self::is_heap_storage(&acc_type) && !matches!(acc_type.base(), Type::Text(_));
        let fn_ref_var =
            if !heap_acc && (source_is_vector || matches!(list[2].unspan(), Value::Int(_))) {
                None
            } else {
                let v = self.create_unique("reduce_fn", &types[2]);
                self.vars.defined(v);
                Some(v)
            };
        let fn_d_nr = if let Value::Int(d) = list[2].unspan() {
            *d as u32
        } else if fn_ref_var.is_some() {
            u32::MAX
        } else {
            diagnostic!(
                self.lexer,
                Level::Error,
                "reduce: a function held in a variable takes the initial value as exactly its \
                 accumulator type `{}`, and this one is `{}` — write `{}`",
                acc_type.source_name(&self.data),
                types[1].source_name(&self.data),
                format_args!("<init> as {}", acc_type.source_name(&self.data))
            );
            return Type::Unknown(0);
        };

        // loft#951 — a TEXT accumulator is minted as a WORK BUFFER, which puts it at
        // FUNCTION scope rather than inside the `reduce` block.  The block's tail is the
        // accumulator, and generated Rust ends a text block with a BORROW of it
        // (`&var…`), so a block-scoped accumulator is dropped while still borrowed:
        // `error[E0597]: var__reduce_acc_1 does not live long enough`.  Every other
        // text-valued block loft emits — a formatted string, say — already builds into a
        // function-scope `__work_N` for exactly this reason.
        //
        // `work_text_p2`, not `work_text`: this function returns early on pass 1, so a
        // mint here fires on pass 2 ONLY.  Drawing from the shared sequence would shift
        // every later `__work_N` relative to pass 1, and the variable tables persist BY
        // NAME — which is loft#662, pass 2 re-finding pass 1's variables under the wrong
        // roles.  The `_p2` sequence has no pass-1 counterpart to collide with.
        // A KEYED accumulator (`sorted`/`hash`/`index`/`radix`/`trie`) likewise takes a
        // function-scoped `__kvb_N` work-ref (`loft#703`, `loft#2712`): a keyed collection has
        // no wrapper record, so a block-local temp returned as `#reduce`'s tail has its
        // block-exit free suppressed while the outer `OpReplaceKeyed` copies out of it without
        // freeing a `Block` source, leaking one store per fold.
        let boxed_tuple: Option<(u32, Vec<Type>)> = if self
            .unboxes_stored_tuple(&fn_ret_type, &acc_type)
            && let Type::Reference(td, _) = fn_ret_type.base()
        {
            let dst_elems = match acc_type.base() {
                Type::Tuple(elems) => elems.clone(),
                _ => self.stored_tuple_elements(&fn_ret_type),
            };
            Some((*td, dst_elems))
        } else {
            None
        };
        let acc_store_tp = boxed_tuple
            .as_ref()
            .map(|(td, _)| Type::Reference(*td, crate::data::Deps::none()));
        let acc_var = if matches!(acc_type.base(), Type::Text(_)) {
            self.vars.work_text_p2(&mut self.lexer)
        } else if crate::parser::vectors::is_keyed(acc_type.base()) {
            self.vars.work_keyed(&acc_type, &mut self.lexer)
        } else if let Some(ref store_tp) = acc_store_tp {
            self.create_unique("reduce_acc", store_tp)
        } else {
            self.create_unique("reduce_acc", &acc_type)
        };
        self.vars.defined(acc_var);

        let (source_fill, mut create_iter_code, in_type, held) =
            self.combinator_source("reduce", &list[0], &types[0]);
        // A keyed source's snapshot is released as the fold ends, as a `for` releases it.
        let snapshot = match (held, source_fill.unspan()) {
            (None, Value::Set(s, _)) => Some(*s),
            _ => None,
        };

        let iter_var = self.create_unique("reduce_idx", &self.count_type());
        self.vars.defined(iter_var);

        let var_tp = self.for_type(&in_type);
        let for_var = self.create_unique("reduce_elm", &var_tp);
        self.vars.defined(for_var);

        let it = Type::Iterator(
            Box::new(var_tp.clone()),
            Box::new(Type::Null),
            crate::data::CursorKeeps::NONE,
        );
        let loop_nr = self.vars.start_loop();
        let (iter_next, walk_keep) =
            self.iterator_by_key(&mut create_iter_code, &in_type, &it, iter_var, None);
        self.vars.loop_var(for_var);
        self.vars.finish_loop(loop_nr);
        let mut for_next = v_set(for_var, iter_next);

        let coroutine_gen_var = if matches!(in_type.base(), Type::Iterator(..))
            && let Value::Set(_, rhs) = for_next.unspan()
            && let Value::Call(d, next_args) = rhs.unspan()
            && self.data.def(*d).name() == "OpCoroutineNext"
            && let Some(Value::Var(v)) = next_args.first().map(Value::unspan)
        {
            *v
        } else {
            u16::MAX
        };

        let step_var = if coroutine_gen_var == u16::MAX {
            self.split_loop_item_view_unconditional(
                for_var,
                &var_tp,
                &in_type,
                &[&list[0]],
                &mut for_next,
            )
        } else {
            for_var
        };
        self.record_combinator_walk_replace(
            &list[0],
            &types[0],
            &source_fill,
            held,
            for_var,
            step_var,
        );

        // loft#1000 / loft#2415 — match `build_comprehension_code`'s loop termination:
        // a vector ends on its length, a coroutine generator on `OpCoroutineExhausted`, a
        // slice/range iterator inside `for_next`, and every other source on `item_absent`
        // (never truthiness, which ended a `boolean` generator at `false` and failed C
        // compilation on a tuple yield).
        let break_if_null = if let Some(v) = held
            && matches!(in_type.base(), Type::Vector(_, _))
        {
            Value::Insert(self.vector_loop_break(&Value::Var(v), iter_var, false))
        } else if !matches!(in_type.base(), Type::Iterator(..)) {
            let test_for = self.item_absent(step_var, &var_tp);
            v_if(
                test_for,
                v_block(vec![Value::Break(0)], Type::Void, "break"),
                Value::Null,
            )
        } else if coroutine_gen_var != u16::MAX {
            let test_exhausted = self.cl("OpCoroutineExhausted", &[Value::Var(coroutine_gen_var)]);
            v_if(
                test_exhausted,
                v_block(vec![Value::Break(0)], Type::Void, "break"),
                Value::Null,
            )
        } else {
            Value::Null
        };

        // Use Value::Call(d_nr, ...) directly — no fn_ref_var local needed.  loft#945:
        // through `callback_call`, so a fold whose accumulator is TEXT gets the hidden
        // buffer its callee takes (`xs.reduce("", |a, x| { "{a}{x}" })` was an ICE).
        // The ELEMENT parameter takes the same unboxing map/filter/any do: a tuple loop
        // var is a `Reference(__tuple<…>)` and the callee declares the tuple by VALUE, so
        // the fold read a packed DbRef as its element (loft#1074).  The accumulator is
        // untouched — it is a local of the init's own type, never an element reference.
        let (elem_arg, elem_arg_tp) = self.callback_element_arg(&in_type, for_var, &var_tp);
        let acc_arg = if let Some((td, ref dst_elems)) = boxed_tuple {
            self.read_stored_tuple_var(acc_var, td, dst_elems)
        } else {
            Value::Var(acc_var)
        };
        let mut fold_call = if let Some(fv) = fn_ref_var {
            self.callback_call_ref(fv, vec![acc_arg, elem_arg], &fn_ret_type)
        } else {
            self.callback_call(
                fn_d_nr,
                vec![acc_arg, elem_arg],
                vec![acc_type.clone(), elem_arg_tp],
            )
        };
        if boxed_tuple.is_none() && !fn_ret_type.is_same(&acc_type) {
            self.convert(&mut fold_call, &fn_ret_type, &acc_type);
        }
        // loft#951 — a TEXT accumulator cannot take the bare `acc = f(acc, x)`.  A callee
        // answering text writes into ONE caller-allocated buffer and CLEARS it on entry,
        // so binding `acc` straight to that buffer means the next turn erases the fold so
        // far: the interpreter answered the LAST element and `--native` did not compile
        // (`var__reduce_acc_1 does not live long enough`).
        //
        // The cure already exists and is what the hand-written loop has always compiled
        // to.  `assign_text` sees that a right-hand side READS the variable being assigned
        // and routes it through a second, caller-owned work buffer, so the buffer the
        // callee clears is never the one the live accumulator holds.  This is that same
        // sequence — spelled out rather than called, because `assign_text` draws from the
        // shared `__work_N` sequence and this site is pass-2-only (see `acc_var` above).
        //
        // A VECTOR accumulator needs none of it: its assignment target is exactly what
        // H7's `self_feeding_call` looks for, so `rotate_loop_retbufs` already gives the
        // site a partner buffer and ping-pongs the pair.
        // A KEYED accumulator (`sorted`/`hash`/`index`/`radix`/`trie`) owns one dedicated
        // store for its whole life: `Set(acc, call)` would enter `ReArm::OpaqueCallRef`
        // and overwrite the slot with the sentinel before the call runs, whereas the hand-written
        // loop lowers `acc = f(acc, x)` to `OpReplaceKeyed(f(acc, x), acc, kt)` (`src == dest`
        // is a no-op when `f` returns `acc`, and `CallRef`'s scope lift frees a fresh store).
        let fold_step = if matches!(acc_type.base(), Type::Text(_)) {
            let work = self.vars.work_text_p2(&mut self.lexer);
            Value::Insert(vec![
                self.cl("OpClearText", &[Value::Var(work)]),
                self.cl("OpAppendText", &[Value::Var(work), fold_call]),
                v_set(acc_var, Value::Var(work)),
            ])
        } else if let Some(kt) = self.keyed_known_type(&acc_type) {
            self.cl(
                "OpReplaceKeyed",
                &[fold_call, Value::Var(acc_var), Value::Int(i32::from(kt))],
            )
        } else {
            v_set(acc_var, fold_call)
        };

        // `@FR-I-Resume` — the fold may write the collection it walks: keep the key given.
        let mut keep = self.walk_keep_reads(walk_keep, step_var, &mut for_next, &[&fold_step]);
        if step_var != for_var {
            keep.push(v_set(for_var, Value::Var(step_var)));
        }
        let loop_body = vec![for_next, break_if_null, Value::Insert(keep), fold_step];

        // `@FR-I-Reduce`, `@FR-B-Copy` (loft#2712) — seed `acc_var` in a store of its own so an
        // empty source or an in-place mutating fold never aliases or mutates the caller's `init`.
        // For a vector accumulator, `vdb` mints the backing store and immediately clears to
        // `null` (`skip_free`), handing sole ownership to `acc_var` (`Deps::none()`): iteration 1
        // frees it via `ReArm` when replaced, and an empty source hands it out to the caller.
        let mut ops = if let Some((td, ref dst_elems)) = boxed_tuple {
            let db_tp = i32::from(self.data.def(td).known_type());
            let mut init_ops = vec![
                v_set(acc_var, Value::Null),
                self.cl("OpDatabase", &[Value::Var(acc_var), Value::Int(db_tp)]),
            ];
            init_ops.extend(self.emit_tuple_set_ops(&Value::Var(acc_var), 0, dst_elems, init_code));
            init_ops
        } else if let Type::Vector(elm_tp, _) = acc_type.base() {
            let vec_def = self.data.vector_def(&mut self.lexer, elm_tp);
            let vdb = self.vars.work_vec_db(
                &Type::Reference(vec_def, crate::data::Deps::none()),
                &mut self.lexer,
            );
            self.vars.set_skip_free(vdb);
            self.vars.mark_inline_ref(vdb);
            let db_tp = i32::from(self.data.def(vec_def).known_type());
            let vec_kt = i32::from(self.database.vector(
                if matches!(elm_tp.base(), Type::Vector(_, _)) {
                    u16::MAX
                } else {
                    let ed = self.data.type_def_nr(elm_tp);
                    if ed == u32::MAX {
                        u16::MAX
                    } else {
                        self.data.def(ed).known_type()
                    }
                },
            ));
            let mut init_ops = vec![
                self.cl("OpDatabase", &[Value::Var(vdb), Value::Int(db_tp)]),
                v_set(
                    acc_var,
                    self.cl(
                        "OpGetField",
                        &[Value::Var(vdb), Value::Int(0), Value::Int(vec_kt)],
                    ),
                ),
                self.cl(
                    "OpSetInt4",
                    &[Value::Var(vdb), Value::Int(0), Value::Int(0)],
                ),
                v_set(vdb, self.cl("OpNullRefSentinel", &[])),
            ];
            if !matches!(init_code.unspan(), Value::Insert(ls) if ls.len() <= 1) {
                let rec_tp = Value::Int(self.append_elem_tp(elm_tp));
                let op = if matches!(acc_type, Type::Optional(_)) {
                    "OpReplaceVector"
                } else {
                    "OpAppendVector"
                };
                init_ops.push(self.cl(op, &[Value::Var(acc_var), init_code, rec_tp]));
            }
            init_ops
        } else if crate::parser::vectors::is_keyed(acc_type.base()) {
            let mut init_ops = vec![v_set(acc_var, Value::Null)];
            if !matches!(init_code.unspan(), Value::Insert(ls) if ls.len() <= 1)
                && let Some(kt) = self.keyed_known_type(&acc_type)
            {
                init_ops.push(self.cl(
                    "OpReplaceKeyed",
                    &[init_code, Value::Var(acc_var), Value::Int(i32::from(kt))],
                ));
            }
            init_ops
        } else if let Type::Reference(rec_d, _) | Type::Enum(rec_d, true, _) = acc_type.base() {
            let db_tp = i32::from(self.data.def(*rec_d).known_type());
            if matches!(acc_type, Type::Optional(_)) {
                let init_tmp = self.create_unique("reduce_init", &acc_type);
                self.vars.defined(init_tmp);
                if !self.call_gives_away_its_store(&init_code) {
                    self.vars.set_skip_free(init_tmp);
                }
                let copy_tp = db_tp | i32::from(crate::keys::COPY_FRESH_DEST);
                let is_null = self.cl("OpRefIsNull", &[Value::Var(init_tmp)]);
                let copy_branch = v_block(
                    vec![
                        self.cl("OpDatabase", &[Value::Var(acc_var), Value::Int(db_tp)]),
                        self.cl(
                            "OpCopyRecord",
                            &[
                                Value::Var(init_tmp),
                                Value::Var(acc_var),
                                Value::Int(copy_tp),
                            ],
                        ),
                    ],
                    Type::Void,
                    "reduce init copy",
                );
                vec![
                    v_set(acc_var, Value::Null),
                    v_set(init_tmp, init_code),
                    v_if(is_null, Value::Null, copy_branch),
                ]
            } else {
                #[cfg(not(feature = "wasm"))]
                let free_source_bit: i32 = if matches!(init_code.unspan(), Value::Call(_, _))
                    && self.call_gives_away_its_store(&init_code)
                {
                    i32::from(crate::keys::COPY_FREE_SOURCE)
                } else {
                    0
                };
                #[cfg(feature = "wasm")]
                let free_source_bit: i32 = 0;
                let copy_tp = db_tp | free_source_bit | i32::from(crate::keys::COPY_FRESH_DEST);
                vec![
                    v_set(acc_var, Value::Null),
                    self.cl("OpDatabase", &[Value::Var(acc_var), Value::Int(db_tp)]),
                    self.cl(
                        "OpCopyRecord",
                        &[init_code, Value::Var(acc_var), Value::Int(copy_tp)],
                    ),
                ]
            }
        } else {
            vec![v_set(acc_var, init_code)]
        };
        if let Some(fv) = fn_ref_var {
            ops.push(v_set(fv, list[2].clone()));
        }
        ops.extend([
            source_fill,
            create_iter_code,
            v_loop(loop_body, "reduce loop"),
        ]);
        if let Some(s) = snapshot {
            ops.extend(self.release_scratch(s));
        }
        ops.push(Value::Var(acc_var));
        if let Some((_, dst_elems)) = boxed_tuple
            && let Some(store_tp) = acc_store_tp
        {
            let reduce_block = v_block(ops, store_tp, "reduce");
            *val = self.unbox_tuple_from_dbref_p2(reduce_block, &dst_elems, true);
            return Type::Tuple(Self::unboxed_member_types(val, &dst_elems));
        }
        *val = v_block(ops, acc_type.clone(), "reduce");
        acc_type
    }

    pub(crate) fn parse_parameters(&mut self) -> (Vec<Type>, Vec<Value>) {
        let mut list = vec![];
        let mut types = vec![];
        if self.lexer.has_token(")") {
            return (types, list);
        }
        loop {
            let mut p = Value::Null;
            types.push(self.expression(&mut p));
            list.push(p);
            if !self.lexer.has_token(",") {
                break;
            }
        }
        self.lexer.token(")");
        (types, list)
    }
}

/// `@FR-P-IterBound`'s `max_lookahead`: how many elements a `match` over an iterator may pull
/// before it stops with a defined error (loft#1678).  `LOFT_MAX_LOOKAHEAD` overrides the default
/// of one million; `0` removes the bound.  Read at compile time, so both backends bake the same
/// constant into the pull loop.
pub(super) fn max_lookahead() -> i32 {
    static LIMIT: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
    *LIMIT.get_or_init(|| {
        std::env::var("LOFT_MAX_LOOKAHEAD")
            .ok()
            .and_then(|v| v.trim().parse::<i32>().ok())
            .filter(|v| *v >= 0)
            .unwrap_or(1_000_000)
    })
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
    /// to an owned store (`@FR-F-ParamRebind`): such a parameter does not view its entry store
    /// on every path.
    fn amp_rebound_vars(ops: &[Value], data: &crate::data::Data) -> Vec<u16> {
        fn walk(
            n: &Value,
            data: &crate::data::Data,
            cs: u32,
            cache: &mut std::collections::HashMap<u32, Vec<bool>>,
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
        let mut cache = std::collections::HashMap::new();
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
        let Value::Block(bl) = &callee.code else {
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
            vars: &callee.variables,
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

    fn walk(&self, v: &Value, tail: bool, acc: &mut (bool, bool)) {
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

/// `@FR-M-Fixed` — one guard of a `match`, recorded on pass 2 and judged once every body is
/// final: whether it can write the subject depends on what its callees write, and a callee
/// defined after the match has only its pass-1 body while the match is parsed.
pub(crate) struct GuardCheck {
    def_nr: u32,
    guard: Value,
    root: u16,
    at: crate::lexer::Position,
}

impl Parser {
    /// The variable at the root of `subject` when the subject is a PLACE — a variable, or a
    /// field or element read of one — else `u16::MAX`: a computed subject is held in a
    /// temporary, which no guard can name.
    pub(super) fn subject_place_root(&self, subject: &Value) -> u16 {
        match subject.unspan() {
            Value::Var(v) => *v,
            Value::Call(d, args)
                if !args.is_empty()
                    && (*d as usize) < self.data.definitions.len()
                    && (self.data.def(*d).name().starts_with("OpGet")
                        || crate::use_analysis::is_projection_op(&self.data, *d)) =>
            {
                self.subject_place_root(&args[0])
            }
            _ => u16::MAX,
        }
    }

    /// Record guard `guard` of the enclosing match, parsed at `at`, for `check_match_guards`.
    pub(super) fn record_guard(&mut self, guard: &Value, at: crate::lexer::Position) {
        if self.first_pass || self.match_subject_root == u16::MAX {
            return;
        }
        self.guard_checks.push(GuardCheck {
            def_nr: self.context,
            guard: guard.clone(),
            root: self.match_subject_root,
            at,
        });
    }

    /// `@FR-M-Fixed` — refuse every recorded guard that can write its match's subject: one
    /// that writes the subject's root variable, or a view whose dependencies lead to it
    /// (`find_written_vars`, the one home of which variables a piece of code writes — a `Set`,
    /// a `&` argument, a write operator's target, a callee that writes the parameter).
    pub(crate) fn check_match_guards(&mut self) {
        let checks = std::mem::take(&mut self.guard_checks);
        let mut cache = crate::fxhash::FxHashMap::default();
        for g in checks {
            if (g.def_nr as usize) >= self.data.definitions.len() {
                continue;
            }
            let vars = self.data.def(g.def_nr).variables();
            let mut written = crate::fxhash::FxHashSet::default();
            crate::parser::find_written_vars(&g.guard, &self.data, vars, &mut written, &mut cache);
            let reaches_root = |w: u16| {
                let mut seen = vec![w];
                let mut at = 0;
                while at < seen.len() {
                    if seen[at] == g.root {
                        return true;
                    }
                    for d in vars.tp(seen[at]).depend() {
                        if !seen.contains(&d) {
                            seen.push(d);
                        }
                    }
                    at += 1;
                }
                false
            };
            if written.iter().any(|&w| reaches_root(w)) {
                let name = vars.name(g.root).to_string();
                diagnostic_at!(
                    self.lexer,
                    &g.at,
                    Level::Error,
                    "a match guard cannot change '{name}', the value being matched: the arms \
                     after it would test something else.  Change '{name}' in the arm's body, \
                     after the tests, or match on a copy"
                );
            }
        }
    }
}

/// Is `name` the wrapper block a `match` lowering puts around its arm chain — the subject's
/// binding, a slice's scaffolding, a stream's materialise — so that a pass asking
/// about the match's VALUE looks through it to the chain?  One list, beside every lowering that
/// names one: `parse_match_inner` (`match`), `parse_scalar_match` (`scalar_match`),
/// `parse_vector_match` (`vector_match`), the struct, tuple, stream and cursor matches.
pub(super) fn is_match_wrapper(name: &str) -> bool {
    matches!(
        name,
        "match"
            | "scalar_match"
            | "vector_match"
            | "struct_match"
            | "tuple_match"
            | "stream match"
            | "cursor match"
    )
}

/// The tests an `||` chain is made of — `a || b` lowers to `if a { true } else { b }` — or the
/// test itself: what a guard clause's fall-through proves false, one by one (`@FR-N-Guard`).
fn disjuncts(test: &Value) -> Vec<&Value> {
    match test.unspan() {
        Value::If(a, t, b) if matches!(t.unspan(), Value::Boolean(true)) => {
            let mut out = disjuncts(a);
            out.extend(disjuncts(b));
            out
        }
        _ => vec![test],
    }
}

/// `LOFT_NO_MATCH_SUBJ_BORROWS=1` (STORE_RECORDS.md § The checks): a `match` subject temp
/// keeps pass 1's dep-less type and owns the store its subject borrows — the re-free the store
/// records must then report.
pub(super) fn match_subject_borrows_off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var("LOFT_NO_MATCH_SUBJ_BORROWS").is_ok_and(|v| v != "0"))
}

/// `LOFT_ARM_FREES_VIEW_DEPS=1` (STORE_RECORDS.md § The checks): a branch arm delivering a
/// vector local into the return buffer frees every dep of that local, a view's included — the
/// re-free the store records must then report.
fn arm_frees_view_deps() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LOFT_ARM_FREES_VIEW_DEPS").is_ok_and(|v| v != "0"))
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

/// The operators a presence test is spelled with, by definition number.
struct PresenceTests {
    conv: u32,
    not: u32,
    is_null: u32,
}

/// @PLN239 P2 S5 — the default arm of a `??` block (`ncc`) whose subject is the return buffer
/// `w`: `{ w = <call>; if OpConvBoolFromRef(w) w else <default> }`.  `None` for any other shape.
#[expect(
    clippy::many_single_char_names,
    reason = "IR walk in the plan's notation: f holder, g closure, o owner, c capture, v value"
)]
fn ncc_default_arm_of_buffer<'a>(
    tail: &'a mut Value,
    w: u16,
    tests: &PresenceTests,
) -> Option<&'a mut Value> {
    let Value::Block(bl) = tail.unspan_mut() else {
        return None;
    };
    if bl.name != "ncc" {
        return None;
    }
    let Value::If(c, t, f) = bl.operators.last_mut()?.unspan_mut() else {
        return None;
    };
    let is_w = |v: &Value| matches!(v.unspan(), Value::Var(x) if *x == w);
    let tested = match c.unspan() {
        Value::Call(d, a) if *d == tests.conv && a.len() == 1 => is_w(&a[0]),
        Value::Call(d, a) if *d == tests.not && a.len() == 1 => {
            matches!(a[0].unspan(), Value::Call(n, b) if *n == tests.is_null && b.len() == 1 && is_w(&b[0]))
        }
        _ => false,
    };
    (tested && is_w(t)).then_some(&mut **f)
}

/// The local a `??` block (`ncc`) tests and answers on its present arm:
/// `{ …; if OpConvBoolFromRef(x) x else … }` answers `Some(x)`.
fn ncc_present_subject(tail: &Value, tests: &PresenceTests) -> Option<u16> {
    let Value::Block(bl) = tail.unspan() else {
        return None;
    };
    if bl.name != "ncc" {
        return None;
    }
    let Value::If(_, t, _) = bl.operators.last()?.unspan() else {
        return None;
    };
    let Value::Var(x) = t.unspan() else {
        return None;
    };
    let mut probe = tail.clone();
    ncc_default_arm_of_buffer(&mut probe, *x, tests).map(|_| *x)
}

/// `LOFT_NO_VIEW_RETURN_COPY=1` (`@FR-R-Switch`) — an instance's collection return reads a whole
/// record bind as a view and hands a projection leaf up uncopied, as before P4-D25: the first
/// bisect step for a generic return that reads freed or foreign data.
pub(crate) fn view_return_copy_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_VIEW_RETURN_COPY").is_some())
}

/// Does a discarded statement value hold a FRESH value on every path — `(H-Move)`'s first
/// position: a call result, a constructor, a literal — so binding it moves nothing the function
/// already holds?  A variable, a parameter or a member read (`x;`, `p;`, `w.d;`, `v[0];`) is
/// not: bound, the first would MOVE and be spent, the second COPY and be refused, the rest
/// stay views that release nothing — and none of them dies at this statement anyway, its owner
/// does.  A variable the value's own blocks set from a fresh value is fresh (`a ?? b` binds its
/// subject and its fallback that way).  So a shape not named here answers no, and keeps the
/// plain `drop` (loft#2861).
pub(super) fn discards_a_fresh_value(v: &Value, data: &crate::data::Data) -> bool {
    fresh_on_every_path(v, data, &mut Vec::new())
}

fn fresh_on_every_path(v: &Value, data: &crate::data::Data, set_fresh: &mut Vec<u16>) -> bool {
    match v.unspan() {
        Value::Call(d, _) => !crate::use_analysis::is_projection_op(data, *d),
        Value::Var(x) => set_fresh.contains(x),
        Value::Block(bl) if bl.name == "Object" => true,
        Value::Block(_) | Value::Insert(_) => {
            let ops = match v.unspan() {
                Value::Block(bl) => &bl.operators,
                Value::Insert(ops) => ops,
                _ => unreachable!(),
            };
            let Some((tail, head)) = ops.split_last() else {
                return false;
            };
            for op in head {
                if let Value::Set(x, val) = op.unspan() {
                    if fresh_on_every_path(val, data, set_fresh) {
                        set_fresh.push(*x);
                    } else {
                        set_fresh.retain(|y| y != x);
                    }
                }
            }
            fresh_on_every_path(tail, data, set_fresh)
        }
        Value::If(_, then, other) => {
            fresh_on_every_path(then, data, set_fresh)
                && (matches!(other.unspan(), Value::Null)
                    || fresh_on_every_path(other, data, set_fresh))
        }
        _ => false,
    }
}
