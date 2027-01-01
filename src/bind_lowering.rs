// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! How an assignment is LOWERED — the one decision of what `Set(v, value)` does to stores
//! (doc/claude/STORE_RECORDS_LOWERING.md).
//!
//! An IR `Set` does not say whether it binds `v` to the value, deep-copies the value into a
//! fresh store of `v`'s own, adopts a store a callee minted, or copies-or-adopts per run.  The
//! code generator decides, and the store records need the same answer.  This module is where
//! the decision lives, so both read ONE answer: the code generator emits the arm this names,
//! and the records give the arm its store meaning.
//!
//! The arms carry the names `LOFT_TRACE_BIND` prints.

use crate::data::{Data, Type, Value};
use crate::variables::Function;
use std::collections::HashMap;

/// The lowering of a FIRST assignment `v = value` (the variable has no slot yet).  The order
/// of the tests in [`first_arm`] is the order of the old condition chain, and it decides:
/// a later arm is reached only when every earlier one declined.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FirstArm {
    /// A text local: its own path, not a store.
    Text,
    /// `F1` — a reference local's null init: the sentinel, no store.
    RefNull,
    /// An iterator handle's null init.
    IterNull,
    /// `F2` — `v = OpCopyRecord(..)`: a fresh store of `v`'s own, filled by the copy.
    RecordCopyCall { d_nr: u32 },
    /// `F3` — `v = src`, both one heap record type: `v` gets its own record (a copy, or a
    /// move where `src` is not read again).
    RecordVarCopy { src: u16, d_nr: u32 },
    /// `F4` — an element read bound to a local that owns: materialised into a fresh store.
    ElementCopy { d_nr: u32 },
    /// `F5` — a tuple element bound to a local that owns: a deep copy into a fresh store.
    TupleElementCopy { d_nr: u32 },
    /// `F6` — a closure call whose answer may borrow `base`: copied when the answer is
    /// `base`'s store, adopted when the callee minted it (`OpBindOrCopy`).
    CallRefJoin { d_nr: u32, base: u16 },
    /// `F7-copy` — a nullable bind from a call that may answer any of several arguments:
    /// copied into a fresh store on every run.
    NullableCallCopy { d_nr: u32 },
    /// `F7-join` — a nullable bind from a call that may answer `base`: copy or adopt per run.
    NullableCallJoin { d_nr: u32, base: u16 },
    /// `F8` — a closure call whose target is unresolved: copy a store it hands back that is
    /// not its own, adopt one it minted (`OpBindFnRefResult`).
    OpaqueCallRef { rec: u32 },
    /// `F9a` — a call whose answer is a runtime join on `base`: copy or adopt per run.
    CallJoin { d_nr: u32, base: u16 },
    /// `F9b` — a call answering a fresh store: `v` adopts it.
    CallAdopt,
    /// `F9c` — a call answering a store `v` may not take: deep-copied into a fresh store.
    CallCopy { d_nr: u32 },
    /// `F10` — a nullable vector's null init.
    NullableVectorNull,
    /// `F11` — a vector's null init.
    VectorNull,
    /// `F12` — a keyed collection's null init.
    KeyedNull,
    /// A tuple's null init.
    TupleNull,
    /// A function reference: not a store.
    FnRef,
    /// `v = src`, both `&` links: the cell is copied, no store.
    RefVar,
    /// `F13` — everything else: the value is pushed and `v` binds to it as it is.
    Plain,
}

impl FirstArm {
    /// The name `LOFT_TRACE_BIND` prints for this arm.
    #[must_use]
    pub fn trace_name(self) -> &'static str {
        match self {
            FirstArm::Text => "first-text",
            FirstArm::RefNull => "F1",
            FirstArm::IterNull => "first-iter-null",
            FirstArm::RecordCopyCall { .. } => "F2",
            FirstArm::RecordVarCopy { .. } => "F3",
            FirstArm::ElementCopy { .. } => "F4",
            FirstArm::TupleElementCopy { .. } => "F5",
            FirstArm::CallRefJoin { .. } => "F6",
            FirstArm::NullableCallCopy { .. } => "F7-copy",
            FirstArm::NullableCallJoin { .. } => "F7-join",
            FirstArm::OpaqueCallRef { .. } => "F8",
            FirstArm::CallJoin { .. } => "F9a",
            FirstArm::CallAdopt => "F9b",
            FirstArm::CallCopy { .. } => "F9c",
            FirstArm::NullableVectorNull => "F10",
            FirstArm::VectorNull => "F11",
            FirstArm::KeyedNull => "F12",
            FirstArm::TupleNull => "first-tuple-null",
            FirstArm::FnRef => "first-fn",
            FirstArm::RefVar => "first-refvar",
            FirstArm::Plain => "F13",
        }
    }
}

/// A variable's name in a bind trace row: `-` for none, `args` for the base that names one of
/// several arguments (`u16::MAX`).
fn trace_var(function: &Function, v: Option<u16>) -> String {
    match v {
        None => "-".to_string(),
        Some(u16::MAX) => "args".to_string(),
        Some(v) if v < function.count() => function.name(v).to_string(),
        Some(v) => format!("#{v}"),
    }
}

/// The facts of `v = value` every bind row names: the callee (a loft-defined function the value
/// calls) and whether the bind adopts the store that callee minted in its buffer
/// (`adopts_minted_at_bind`).  Empty for a value that is not such a call.
fn trace_call_facts(
    data: &Data,
    d_nr: u32,
    function: &Function,
    v: u16,
    value: &Value,
) -> Vec<String> {
    let Some(callee) =
        crate::use_analysis::callee_of(data, d_nr, value).filter(|&c| data.loft_defined(c))
    else {
        return Vec::new();
    };
    vec![
        format!("callee={}", data.def(callee).name()),
        format!(
            "adopt={}",
            u8::from(crate::use_analysis::adopts_minted_at_bind(
                data, d_nr, function, v, value
            ))
        ),
    ]
}

impl FirstArm {
    /// Does `v` end this first bind holding a store of its OWN on every run — a copy, an
    /// adopted fresh answer, or a runtime choice between the two (`F2`–`F9c`)?  The question a
    /// holder of `v`'s value asks to know it took a store nobody else releases (an owner
    /// witness binding the `!` discharge's `_ncr_N`, loft#2669).  A nullable join may also end
    /// null, which holds no store and so changes no answer a release guards.
    #[must_use]
    pub fn holds_own_store(self) -> bool {
        matches!(
            self,
            FirstArm::RecordCopyCall { .. }
                | FirstArm::RecordVarCopy { .. }
                | FirstArm::ElementCopy { .. }
                | FirstArm::TupleElementCopy { .. }
                | FirstArm::CallRefJoin { .. }
                | FirstArm::NullableCallCopy { .. }
                | FirstArm::NullableCallJoin { .. }
                | FirstArm::OpaqueCallRef { .. }
                | FirstArm::CallJoin { .. }
                | FirstArm::CallAdopt
                | FirstArm::CallCopy { .. }
        )
    }

    /// The facts a first bind's lowering acted on, for `LOFT_TRACE_BIND`: the join's base, the
    /// copy's source, and the callee's facts (`trace_call_facts`).  Empty when there are none.
    #[must_use]
    pub fn trace_facts(
        self,
        data: &Data,
        d_nr: u32,
        function: &Function,
        v: u16,
        value: &Value,
    ) -> String {
        let mut facts = Vec::new();
        match self {
            FirstArm::CallRefJoin { base, .. }
            | FirstArm::NullableCallJoin { base, .. }
            | FirstArm::CallJoin { base, .. } => {
                facts.push(format!("base={}", trace_var(function, Some(base))));
            }
            FirstArm::RecordVarCopy { src, .. } => {
                facts.push(format!("src={}", trace_var(function, Some(src))));
            }
            // The two choices inside an arm that decide a store: whether the null init mints,
            // and whether the copy releases its source — each the one shared answer.
            FirstArm::VectorNull => {
                facts.push(format!("mint={}", u8::from(vector_null_mints(function, v))));
            }
            FirstArm::NullableCallCopy { .. } | FirstArm::CallCopy { .. } => {
                facts.push(format!(
                    "srcfree={}",
                    u8::from(crate::use_analysis::call_return_frees_source(
                        data, d_nr, value
                    ))
                ));
            }
            _ => {}
        }
        facts.extend(trace_call_facts(data, d_nr, function, v, value));
        facts.join(" ")
    }
}

/// The lowering of the first assignment `v = value` in function `d_nr`; the reason for each
/// test is beside it.  `state::codegen::gen_set_first_at_tos` emits the answer.
#[must_use]
#[expect(clippy::too_many_lines, reason = "dispatches every first-bind arm")]
pub fn first_arm(data: &Data, d_nr: u32, function: &Function, v: u16, value: &Value) -> FirstArm {
    let tp = function.tp(v);
    // A `text?` local routes to the text path too: `.base()` peels the marker (@PLN25).
    if matches!(tp.base(), Type::Text(_)) {
        return FirstArm::Text;
    }
    // `.base()`: a `τ?` local's null init is the same sentinel write as `τ`'s.  Asked bare, an
    // `Optional(Reference)` temp fell to the plain bind, which lands the shared null store in
    // the slot, and its scope-exit free then trips the stack-store guard (#306).
    if matches!(tp.base(), Type::Reference(_, _) | Type::Enum(_, true, _)) && *value == Value::Null
    {
        return FirstArm::RefNull;
    }
    // `z: iterator<τ>? = null` is a null HANDLE, the sentinel a nullable collection writes.
    if matches!(tp.base(), Type::Iterator(..)) && *value == Value::Null {
        return FirstArm::IterNull;
    }
    if let Type::Reference(rec, _) = tp
        && let Value::Call(op_nr, _) = value.unspan()
        && data.def(*op_nr).name() == "OpCopyRecord"
    {
        return FirstArm::RecordCopyCall { d_nr: *rec };
    }
    // `@FR-B-Copy` — a whole-value bind of a heap record is INDEPENDENT: `d = c` gives `d` its
    // own record.  Asked through `heap_def_nr`, so a struct-enum copies as a struct does, and
    // through `base()`, so `S?` (the same storage, @FR-L-Null) copies too.
    // `record_copy_source` reads a `&S` source as its `S` (@FR-C-Ref).
    if let Some(rec) = tp.base().heap_def_nr()
        && let Value::Var(src) = value
        && let Some(src_d_nr) = function.record_copy_source(data, v, *src)
        && data.copies_as(rec, src_d_nr)
    {
        return FirstArm::RecordVarCopy {
            src: *src,
            d_nr: rec,
        };
    }
    // `@FR-O-Proxy` — an element read bound to a local whose deps are EMPTY (it owns: the deps
    // were stripped because it is reassigned later) is MATERIALISED into a store of its own.
    // Bound as the interior pointer, the reassignment's free would release the CONTAINER;
    // a binding that kept its deps still aliases.  Not for a WITNESSED local
    // (@FR-O-Witness): its deps are empty only because a later copy stripped them.
    // Through `heap_def_nr` and `base()`, so a struct-enum or nullable element view
    // materialises too.
    // A witnessed CAPTURE the copy rule materialised copies too: its witness exists because it
    // is captured (`scopes::witness`), and its deps are empty because the walk stripped them.
    // Not into a local the frame never frees (`skip_free`: a literal field's temporary,
    // `__ref_N = __lift.code`): a copy there has no owner and leaks one record per bind.
    if let Some(rec) = tp.base().heap_def_nr()
        && tp.depend().is_empty()
        && (function.owner_witness(v).is_none() || function.copies_captured_projection(v))
        && !function.is_skip_free(v)
        && crate::use_analysis::is_copyable_projection(data, value)
    {
        return FirstArm::ElementCopy { d_nr: rec };
    }
    // `@FR-O-Proxy` — a tuple element bound to a local that OWNS (empty deps) is deep-copied;
    // one whose deps say borrow aliases, or the copy has an owner nobody frees.
    if let Type::Reference(rec, _) = tp
        && let Value::TupleGet(_, _) = value
        && tp.depend().is_empty()
        && function.owner_witness(v).is_none()
    {
        return FirstArm::TupleElementCopy { d_nr: *rec };
    }
    // A CLOSURE call whose answer may borrow: copy when the answer is the witness's store,
    // adopt when the closure minted it (loft#1248).
    if let Some((rec, base)) = crate::use_analysis::callref_join_first_bind(data, d_nr, tp, value) {
        return FirstArm::CallRefJoin { d_nr: rec, base };
    }
    // A NULLABLE heap local first bound from a call that may answer an argument: the `-> S`
    // twin's per-run copy-or-adopt, or a copy on every run when the borrow is of one of
    // several arguments (loft#1106, loft#1550).
    if let Some((rec, base)) = crate::use_analysis::nullable_join_first_bind(data, d_nr, tp, value)
    {
        return if base == u16::MAX {
            FirstArm::NullableCallCopy { d_nr: rec }
        } else {
            FirstArm::NullableCallJoin { d_nr: rec, base }
        };
    }
    // A closure call whose target is unresolved: copy a store it hands back that is a
    // capture, adopt one it minted (@FR-O-Unknown decides).
    // @FR-B-RefType-Return — a call to a place-returning `-> &T` function or `fn(...) -> &T`
    // value: when the local keeps its borrow deps (`e = first(s)`), it views the returned place
    // directly (`FirstArm::Plain`, zero copy); when its deps were stripped (materialised before a
    // disturbance of `s`, or `first(mk())` over a temporary), `CallCopy` copies into `e`'s store.
    let is_ret_ref_callref = crate::use_analysis::callref_answers_a_place(function, value);
    if (is_ret_ref_callref
        || crate::use_analysis::callee_of(data, d_nr, value)
            .is_some_and(|fn_nr| data.def(fn_nr).returned_ref))
        && !tp.depend().is_empty()
    {
        return FirstArm::Plain;
    }
    if is_ret_ref_callref
        && tp.depend().is_empty()
        && let Type::Reference(rec, _) | Type::Enum(rec, true, _) =
            crate::use_analysis::first_bind_shape(tp).clone()
    {
        return FirstArm::CallCopy { d_nr: rec };
    }
    if let Some(rec) = crate::use_analysis::opaque_callref_bind(data, d_nr, function, v, value) {
        return FirstArm::OpaqueCallRef { rec };
    }
    // A call to a loft-defined function (`Call` and a `CallRef` that reaches a definition,
    // loft#1245; methods and monomorphs too, loft#810), into a heap record local: a runtime
    // JOIN answer copies-or-adopts per run (@PLN85); a FRESH answer is adopted (also when the
    // view is elided, @PLN157 § V-g, or the callee returns the local it promoted onto its
    // buffer, @FR-O-Move); any other answer is tied to an argument or a reused buffer and is
    // deep-copied (#429 for the struct-enum).
    if let Type::Reference(rec, _) | Type::Enum(rec, true, _) =
        crate::use_analysis::first_bind_shape(tp).clone()
        && let Some(fn_nr) = crate::use_analysis::callee_of(data, d_nr, value)
        && data.loft_defined(fn_nr)
    {
        if crate::keys::join_own_enabled()
            && let Some(join_d_nr) = join_record(crate::use_analysis::first_bind_shape(tp))
            && !function.is_view_elided(v)
            && let crate::use_analysis::Own::Join { base } =
                crate::use_analysis::ownership_of(data, d_nr, value)
            && base != u16::MAX
        {
            return FirstArm::CallJoin {
                d_nr: join_d_nr,
                base,
            };
        }
        if data.def(fn_nr).return_adopts_fresh_store()
            || function.is_view_elided(v)
            || crate::use_analysis::adopts_minted_at_bind(data, d_nr, function, v, value)
        {
            return FirstArm::CallAdopt;
        }
        return FirstArm::CallCopy { d_nr: rec };
    }
    // `@FR-B-Copy` — a choice handing another heap variable over whole on one arm and a store of
    // its own on the others (`chain = if p { f() ?? NdNull } else { NdNull }`) joins on that
    // variable, as the rebind does (`join_base`) and the C writer's `join_bind` does for a first
    // bind.  Bound plainly, `v` named the variable's store, and a later rebind releasing what `v`
    // displaces freed it under the variable (the self-hosted elaborator's `enum_field`).
    if let Some(base) = first_bind_choice_join(data, d_nr, function, v, value)
        && let Some(rec) = join_record(crate::use_analysis::first_bind_shape(tp))
    {
        return FirstArm::CallJoin { d_nr: rec, base };
    }
    first_arm_plain(function, tp, value)
}

/// The variable a first bind from a choice joins on ([`choice_var_arm`]), for a local that OWNS
/// what it binds: its deps are empty and no later copy witnessed it, as for an element copy.  A
/// local that keeps its deps is a view the exit does not free, so a copy into it would leak.
/// The C writer's `join_stmt` asks the same.
pub(crate) fn first_bind_choice_join(
    data: &Data,
    d_nr: u32,
    function: &Function,
    v: u16,
    value: &Value,
) -> Option<u16> {
    let tp = function.tp(v);
    if !crate::keys::join_own_enabled()
        || matches!(crate::use_analysis::first_bind_shape(tp), Type::Optional(_))
        || !tp.depend().is_empty()
        || function.owner_witness(v).is_some()
        || function.is_view_elided(v)
    {
        return None;
    }
    choice_var_arm(data, d_nr, function, value, v)
}

/// The arms of a first assignment that is not a heap record bind: the null inits, a function
/// reference, an `&` link, and the plain bind.
fn first_arm_plain(function: &Function, tp: &Type, value: &Value) -> FirstArm {
    // `Value::unspan`'s contract: a `Span` must not hide the null or the link source.
    let value = value.unspan();
    if *value == Value::Null
        && matches!(tp, Type::Optional(_))
        && matches!(tp.base(), Type::Vector(_, _))
    {
        return FirstArm::NullableVectorNull;
    }
    if matches!(tp, Type::Vector(_, _)) && *value == Value::Null {
        return FirstArm::VectorNull;
    }
    if crate::parser::vectors::owns_keyed_store(tp) && *value == Value::Null {
        return FirstArm::KeyedNull;
    }
    if matches!(tp.base(), Type::Tuple(_)) && *value == Value::Null {
        return FirstArm::TupleNull;
    }
    if matches!(tp, Type::Function(..)) {
        return FirstArm::FnRef;
    }
    if matches!(tp, Type::RefVar(_))
        && let Value::Var(src) = value
        && matches!(function.tp(*src), Type::RefVar(_))
    {
        return FirstArm::RefVar;
    }
    FirstArm::Plain
}

/// How a reassignment releases the store it displaces.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DisplacedFree {
    /// No free at this assignment.
    None,
    /// The old reference is stashed before the value is built and freed after it, unless the
    /// new value names the same store (`free_stashed`): the value reads `v`, builds a record
    /// into a container `v` may view, or `v` is nullable.
    Stash,
    /// Freed before the value is built.  `witness` (a projection's container, or the hidden
    /// buffer the right-hand call is handed) keeps it when it is the witness's store.
    Pre { witness: Option<u16> },
}

/// The lowering of a REASSIGNMENT `v = value` (the variable holds a slot already), after the
/// displaced store's free.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReArm {
    /// `B0` — a keyed local assigned null: cleared in place.
    KeyedNull,
    /// `R1` — a runtime JOIN answer on `base`: `OpBindOrCopy` adopts the owned arm and copies
    /// the borrowed one.
    Join { d_nr: u32, base: u16 },
    /// `R2a` — a closure call with an unresolved target: copy-or-adopt
    /// (`OpBindFnRefResult`) into a fresh store.
    OpaqueCallRef { rec: u32 },
    /// `R2b` — a call whose answer `v` may not take: deep-copied into a store of `v`'s own.
    CallCopy { d_nr: u32, fn_nr: u32 },
    /// `R2c` — `v = src`, one heap record type: copied (`OpBindOrCopy` with `src` as witness).
    VarCopy { src: u16, d_nr: u32 },
    /// `R2d` — an element read into a local that owns: materialised into a fresh store.
    ElementCopy { d_nr: u32 },
    /// `R3` — `set_var`: the value is pushed and `v` binds to it as it is.
    Plain,
}

impl ReArm {
    /// The name `LOFT_TRACE_BIND` prints for this arm.
    #[must_use]
    pub fn trace_name(self) -> &'static str {
        match self {
            ReArm::KeyedNull => "B0",
            ReArm::Join { .. } => "R1",
            ReArm::OpaqueCallRef { .. } => "R2a",
            ReArm::CallCopy { .. } => "R2b",
            ReArm::VarCopy { .. } => "R2c",
            ReArm::ElementCopy { .. } => "R2d",
            ReArm::Plain => "R3",
        }
    }
}

/// Everything a reassignment's lowering is decided on, and the decision.  The facts are
/// public because the emission reads them too: where the copy allocates, which arguments are
/// bracketed, how the stashed free is witnessed.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts, each read on its own"
)]
#[derive(Clone, Copy, Debug)]
pub struct ReBind {
    pub arm: ReArm,
    pub free: DisplacedFree,
    /// The right-hand call writes into `v` itself: `v` is passed at a HIDDEN parameter
    /// position (`nrvo_collapse_tail_set`'s substitution).
    pub s1_substituted: bool,
    /// `v` is this function's own hidden buffer parameter, handed on to that call.
    pub is_hidden_buf_arg: bool,
    /// The value reads `v` (`@FR-O-Detach`).
    pub rhs_reads_v: bool,
    /// The oracle's borrow base of the value, when it borrows or joins.
    pub rhs_base: Option<u16>,
    /// The value may name `v`'s own store.
    pub rhs_may_alias_v: bool,
    /// The entry witness of a promoted return buffer (`@FR-O-Buffer`).
    pub entry_w: Option<u16>,
    /// `v` owns the store it displaces, so this assignment frees it (`@FR-O-Proxy`).
    pub owned_ref: bool,
    /// The value is an `OpNewRecord`: an interior record of a container.
    pub rhs_is_new_record: bool,
    /// `v` is nullable.
    pub nullable_local: bool,
    /// `v` has an owner witness that releases its stores (`@FR-O-Witness`).
    pub witnessed: bool,
    /// `v` is a captured local with no owner witness, and this bind gives it a store of its own
    /// (`captured_call_arm`): the slot names nothing the copy may refill, and nothing is released.
    pub captured_bind: bool,
    /// `v` adopted a construction buffer's store, which that buffer releases (loft#1522).
    pub buffer_kept: bool,
    /// The hidden buffer the right-hand call is handed, as a witness of the displaced free.
    pub buffer_witness: Option<u16>,
    /// `@FR-H-SwapRebind` on the bytecode (STORE_MODEL D43): the copy (R2b) of a call that gives
    /// its answer up lands in the store `v` holds, exchanged into it without a reset, as the C
    /// binds it — so that store is not freed before the call, and no other is made after it.
    pub exchange: bool,
    /// The call MOVES `v` in (`variants`, `@FR-F-ParamHeap`): the store `v` held is the
    /// callee's from the call on, freed on every exit that does not answer it.
    pub moved_in: bool,
    /// A plain bind's stash whose store the new value can never name: the value reads neither
    /// `v` nor a view of it, and the call's buffer witness, if any, cannot hold it (the bind
    /// runs once per frame).  The stashed free after the bind is then plain (@PLN239 P3 S5).
    pub stash_distinct: bool,
    /// The stash is taken for nothing but the null a nullable local may hold: `v` owns its
    /// store, and the value reads neither `v` nor a view of it (a local whose deps name `v`,
    /// such as a lift of `v ?? d`) and is no new record.  A pass that would serve that null
    /// another way asks this, never the fields it is made of (`reads_view` is none of them).
    pub stash_for_null_only: bool,
}

impl ReBind {
    /// Does the code generator reset `v` to null after its frees?  It does for an owner whose
    /// displaced store goes first or is exchanged (`stack.owned_reassigned`), and the store
    /// records follow it.
    #[must_use]
    pub fn displaces_owned(&self) -> bool {
        self.exchange || matches!(self.free, DisplacedFree::Pre { .. })
    }

    /// Every fact this reassignment's lowering read, for `LOFT_TRACE_BIND`: the displaced free
    /// (`b2`) and the facts behind it, then the value's oracle base, whether it may name `v`'s
    /// own store, the copy's source and the callee's facts (`trace_call_facts`).  The arm itself
    /// is the writer's note: it names the arm it emitted.
    #[must_use]
    pub fn trace_facts(
        &self,
        data: &Data,
        d_nr: u32,
        function: &Function,
        v: u16,
        value: &Value,
    ) -> String {
        let b2 = match self.free {
            DisplacedFree::Stash => "stash",
            DisplacedFree::Pre { .. } => "pre",
            DisplacedFree::None if self.exchange => "exchange",
            DisplacedFree::None => "none",
        };
        let mut facts = vec![format!(
            "b2={b2} owned_ref={} s1={} reads_v={} witnessed={} entry_w={} buffer_w={} \
             nullable={} kept={} base={} alias_v={}",
            u8::from(self.owned_ref),
            u8::from(self.s1_substituted),
            u8::from(self.rhs_reads_v),
            u8::from(self.witnessed),
            u8::from(self.entry_w.is_some()),
            u8::from(self.buffer_witness.is_some()),
            u8::from(self.nullable_local),
            u8::from(self.buffer_kept),
            trace_var(function, self.rhs_base),
            u8::from(self.rhs_may_alias_v),
        )];
        if let ReArm::VarCopy { src, .. } = self.arm {
            facts.push(format!("src={}", trace_var(function, Some(src))));
        }
        if let ReArm::CallCopy { .. } = self.arm {
            facts.push(format!(
                "srcfree={}",
                u8::from(crate::use_analysis::call_return_frees_source(
                    data, d_nr, value
                ))
            ));
        }
        facts.extend(trace_call_facts(data, d_nr, function, v, value));
        facts.join(" ")
    }

    /// Does a copying reassignment (`ReArm::CallCopy`) land in a FRESH store, rather than
    /// re-initialise `v`'s own store in place?  The ONE answer the interpreter's code generator
    /// emits (`Codegen::generate_set_inner`, arm R2b) and the store records read: a witnessed
    /// local whose value reads it, and wherever the displaced store waits for its stashed free
    /// and the value may alias `v` — or does not read `v` at all (`LOFT_NO_STASH_FRESH`).
    #[must_use]
    pub fn copies_into_fresh(&self) -> bool {
        (self.witnessed && self.rhs_reads_v)
            // A store moved into the callee is not `v`'s to copy into: an in-place re-init
            // would clear the record the callee answered, or one it already freed.
            || (self.moved_in && crate::keys::moved_fresh_enabled())
            || (self.free == DisplacedFree::Stash
                && (self.rhs_may_alias_v || (!self.rhs_reads_v && crate::keys::stash_fresh())))
    }

    /// Does the copy arm reset `v`'s slot only after the call has run?  A call that READS `v`
    /// must see the store `v` holds, so the reset waits for it wherever the call can read it:
    /// a stashed displaced store, a witnessed local's, and a store the call moves into the
    /// callee (`moved_in`).  Reset before, the call was handed the null sentinel: `e =
    /// early(e, 1)` answered null and leaked the store `e` held (`@FR-O-Detach`).  The code
    /// generator emits the reset by this answer, and the store records read it.
    #[must_use]
    pub fn resets_after_call(&self) -> bool {
        self.free == DisplacedFree::Stash
            || (self.witnessed && self.rhs_reads_v)
            || (self.moved_in && crate::keys::moved_fresh_enabled())
    }

    /// Is `v`'s OLD store spared by the copy (compared through a stashed reference), so the
    /// copy's source-free cannot release it?  Where `v` is one of the call's
    /// protectable reference arguments (`v_is_ref_arg`) and the value reads it: a witnessed
    /// local, and a copy into a fresh store — there the stashed free is the old store's one
    /// release (`LOFT_NO_FRESH_PROTECTS_OLD` leaves it out of the bracket).
    #[must_use]
    pub fn protects_old(&self, v_is_ref_arg: bool) -> bool {
        self.rhs_reads_v
            && v_is_ref_arg
            // A moved store is the callee's: answered back, the copy's source-free is its one
            // release, and protected it would leak.
            && !(self.moved_in && crate::keys::moved_fresh_enabled())
            && (self.witnessed
                || (self.copies_into_fresh() && !crate::keys::fresh_protects_old_off()))
    }
}

/// Is `v` the function's return buffer with a local's name — a hidden parameter other than
/// `__retbuf`?
#[must_use]
pub(crate) fn is_promoted_return_buffer(
    data: &Data,
    d_nr: u32,
    function: &Function,
    v: u16,
) -> bool {
    let name = function.name(v);
    function.label(v) != "__retbuf"
        && data
            .def(d_nr)
            .attr_names
            .get(name)
            .is_some_and(|&a| data.def(d_nr).attributes()[a].hidden)
}

/// loft#2021 — a return temp (`__ret_N`) bound in a branch written out per arm, whose deps
/// name no store of this frame: each arm's bind copies into it, so it owns what an arm
/// displaces.  A dep is a hidden return buffer, or a parameter an arm borrows from
/// (`if c { pass_on(mk()) } else { e.items[0] }`): that arm hands up a view of the CALLER's
/// store, which the caller's bind copies (`@FR-F-Ret`), and it must not stop the other arm's
/// bind from copying a view of the local it was handed, which the frame frees at exit.
fn is_return_temp_owning_its_arms(data: &Data, d_nr: u32, function: &Function, v: u16) -> bool {
    let name = function.label(v);
    if !name.starts_with("__ret_") {
        return false;
    }
    let deps = function.tp(v).depend();
    !deps.is_empty()
        && deps.iter().all(|&d| {
            (d as usize) < function.count() as usize && {
                let n = function.name(d);
                let def = data.def(d_nr);
                function.label(d) == "__retbuf"
                    || function.is_argument(d)
                    || def
                        .attr_names
                        .get(n)
                        .is_some_and(|&a| def.attributes()[a].hidden)
            }
        })
}

/// `@FR-F-Ret`, `@FR-B-View` — is `v = value` an arm that answers a place of a PARAMETER
/// (`if c { pass_on(mk()) } else { e.items[0] }`)?  The return temp then names the caller's own
/// record, as the tail of `fn f(e: E) -> Ex { e.items[0] }` does, and the caller's bind copies
/// it.  No write can fall between: the temp is read by the return alone.  A place of anything
/// else ends with the frame and is copied.
fn hands_up_the_callers_place(
    data: &Data,
    d_nr: u32,
    function: &Function,
    v: u16,
    value: &Value,
) -> bool {
    is_return_temp_owning_its_arms(data, d_nr, function, v)
        && crate::use_analysis::projection_container_var(data, value)
            .is_some_and(|root| function.is_argument(root))
}

/// Does `value` name `v` on a path that can complete — anywhere except inside an arm that
/// leaves by `return`, `break` or `continue`?  [`Value::reads_var`] with the exit arms skipped:
/// the frees a discharge's exit carries name every owned local, the destination of the bind
/// included, and none of them is a read the bound value depends on.
fn reads_var_unless_exiting(value: &Value, v: u16) -> bool {
    fn exits(node: &Value) -> bool {
        match node.unspan() {
            Value::Return(_) | Value::Break(_) | Value::Continue(_) => true,
            Value::Block(bl) => bl.operators.iter().any(exits),
            Value::Insert(ops) => ops.iter().any(exits),
            Value::If(_, t, e) => exits(t) && exits(e),
            _ => false,
        }
    }
    match value.unspan() {
        Value::If(c, t, e) => {
            reads_var_unless_exiting(c, v)
                || (!exits(t) && reads_var_unless_exiting(t, v))
                || (!exits(e) && reads_var_unless_exiting(e, v))
        }
        other => {
            other.names_var_here(v) || {
                let mut found = false;
                other.for_each_child(&mut |c| found = found || reads_var_unless_exiting(c, v));
                found
            }
        }
    }
}

fn is_checked_read(bl: &crate::data::Block) -> bool {
    bl.name == "ncr" && !crate::env_once!(std::env::var_os("LOFT_NO_CHECKED_READ_TAIL").is_some())
}

/// The locals a JOIN answers: each arm's tail variable of `w = if c { …; t } else { u }`, through
/// the blocks the arms are.  The bind takes that arm's store by pointer and the join's type
/// names none of an owning temporary, so `w` holds the store `t` owns with no dep to say it:
/// `v = if c { __lift_1 = f(v); __lift_1 } else { v }` in a loop hands the next pass's call the
/// store the lift is about to displace (loft#2989).  A bare `w = t` is a copy and names nothing.
///
/// The block of a `!` read answers its tail the same way: `cur = { …; __lift_1 = _ncr_1; __lift_1 }`
/// borrows the copy the block took of the part, and the part the next pass of a loop reads lies in
/// it.  `LOFT_NO_CHECKED_READ_TAIL=1` names nothing there.
fn join_tail_locals(val: &Value, in_join: bool, found: &mut impl FnMut(u16)) {
    match val.unspan() {
        Value::If(_, t, e) => {
            join_tail_locals(t, true, found);
            join_tail_locals(e, true, found);
        }
        Value::Block(bl) => {
            if let Some(last) = bl.operators.last() {
                join_tail_locals(last, in_join || is_checked_read(bl), found);
            }
        }
        Value::Var(t) if in_join => found(*t),
        _ => {}
    }
}

/// `@FR-H-FreeTwice` — does `value` read a local that VIEWS `v`'s store (one whose deps name
/// `v`)?  Then the call may be handed the very store `v` displaces, so the displaced free waits
/// until after it, and runs only when the stores differ (`DisplacedFree::Stash`): `x = m(x)`
/// where `x` views a lift temp that owns each delivery.  `rhs_reads_v` is syntactic and sees
/// only `v` itself.
///
/// A view of a view is one too: `bl = block[0]` out of a match capture `_mv_block_1` of `b`
/// names `_mv_block_1`, whose deps name `b`, so `b = ex(NdBlock { block: [bl] })` copies out of
/// the store a pre-free had already released (a silent wrong answer on the interpreter, the
/// self-hosted elaborator's `parse_code`).  The views are closed over their dep chains;
/// `LOFT_NO_TRANSITIVE_VIEW_READ=1` asks the direct deps alone again.
///
/// A local's dep list is ONE per variable and names its last-parsed bind, so a name bound in
/// two sibling blocks (`bl = block[0]` under two `match`es, each over its own subject) carries
/// only the later capture's base: the earlier `bl`, a view of `b`, read as a view of the other
/// subject, and `b = ex(… [bl] …)` released `b` before copying out of it (loft#2627).  So a local
/// is also a view of `v` where ANY bind of it sets it to a projection rooted in a view of `v`
/// (`use_analysis::projection_container_var`, the one root derivation), or to a join one of
/// whose arms answers a view of `v` (`join_tail_locals`).
pub(crate) fn rhs_reads_a_view_of(
    data: &Data,
    d_nr: u32,
    function: &Function,
    value: &Value,
    v: u16,
) -> bool {
    if crate::keys::transitive_view_read_off() {
        return (0..function.count())
            .any(|w| w != v && function.tp(w).depend().contains(&v) && value.reads_var(w));
    }
    let n = function.count();
    let mut views = vec![false; usize::from(n)];
    if usize::from(v) < views.len() {
        views[usize::from(v)] = true;
    }
    // Each bind `w = <projection of root>` in the body, as (w, root).
    let binds = crate::use_analysis::view_binds(data, d_nr, || {
        let mut binds: Vec<(u16, u16)> = Vec::new();
        if d_nr != u32::MAX && (d_nr as usize) < data.definitions() as usize {
            data.body(d_nr).code().walk(&mut |nd| {
                if let Value::Set(w, val) = nd
                    && let Some(root) = crate::use_analysis::projection_container_var(data, val)
                    && root != *w
                {
                    binds.push((*w, root));
                }
                if let Value::Set(w, val) = nd {
                    join_tail_locals(val, false, &mut |root| {
                        if root != *w {
                            binds.push((*w, root));
                        }
                    });
                }
            });
        }
        binds
    });
    let is_view = |views: &[bool], d: u16| views.get(usize::from(d)).copied().unwrap_or(false);
    let mut grew = true;
    while grew {
        grew = false;
        for w in 0..n {
            if !views[usize::from(w)]
                && (function.tp(w).depend().iter().any(|&d| is_view(&views, d))
                    // A local bound per arm views the store of whichever arm ran, and its type
                    // names one of them: the others are its join owners.
                    || crate::keys::opaque_call_tail_lift()
                        && function.join_owners(w).iter().any(|&d| is_view(&views, d))
                    || binds
                        .iter()
                        .any(|&(bw, root)| bw == w && is_view(&views, root)))
            {
                views[usize::from(w)] = true;
                grew = true;
            }
        }
    }
    (0..n).any(|w| w != v && views[usize::from(w)] && value.reads_var(w))
}

/// Is `value` a call to a moved variant handed `v` at a moved parameter (`variants`)?  Only a
/// local that owns its store is moved in, which `owned_ref` states — or a fn-ref local, whose
/// displaced closure record the IR releases itself (`scopes::closure_keep`'s `__fkeep_N`) and
/// never this lowering, so `owned_ref` is false for it and the move changes nothing here.
fn moves_in(
    data: &Data,
    d_nr: u32,
    function: &Function,
    value: &Value,
    v: u16,
    owned_ref: bool,
) -> bool {
    let Value::Call(f, args) = value.unspan() else {
        return false;
    };
    let mask = data.def(*f).moved_params();
    let moved = mask != 0
        && args.iter().enumerate().any(|(i, a)| {
            i < 64 && mask & (1u64 << i) != 0 && matches!(a.unspan(), Value::Var(x) if *x == v)
        });
    let fn_ref = matches!(function.tp(v).base(), Type::Function(..));
    debug_assert!(
        !moved || owned_ref || fn_ref,
        "{}: a moved call rebinds `{}`, which does not own its store",
        data.def(d_nr).name(),
        function.name(v)
    );
    moved
}

/// The facts a reassignment `v = value` in function `d_nr` is lowered on, and the lowering;
/// the reason for each fact is beside it.  `state::codegen::generate_set_inner` emits the
/// answer.
#[must_use]
#[expect(
    clippy::too_many_lines,
    reason = "one fact per statement, each with its reason beside it; the facts feed one struct"
)]
pub fn re_bind(data: &Data, d_nr: u32, function: &Function, v: u16, value: &Value) -> ReBind {
    // Free the old store before reassigning an owned Reference.
    // Only safe when the variable truly owns its store (dep empty).
    // The dep was cleared on first assignment only when codegen will
    // deep-copy (gen_set_first_ref_call_copy). O-B2 adopted stores
    // keep their dep, so this won't fire for them.
    // Skip when this is an S1-substituted call
    // (`Set(v, Call(fn, [.., Var(v), ..]))` — the inner Call's
    // hidden-buffer arg has been substituted to be v itself by
    // `nrvo_collapse_tail_set`).  In that shape, the Call writes
    // its result INTO v's existing store, so freeing v's old
    // content here destroys what the Call is about to write into.
    // Detection (#360): an arg of the RHS Call is `Var(v)` AT A
    // HIDDEN parameter position — only the hidden buffer arg is
    // what `nrvo_collapse_tail_set` substitutes.  A VISIBLE
    // `Var(v)` argument (`s = grow(s)` passing s as plain data) is
    // NOT the S1 shape: classifying it as S1 skipped both the
    // pre-Set free and the deep-copy, so `s` adopted the call-site
    // buffer store and the next iteration's callee `OpDatabase`
    // wiped it while `x` still pointed there — every later
    // iteration read null.  Pairs with the evaluate-call-first
    // re-init order in the deep-copy emission below (the interp
    // half of loft#290).  Bails for every other shape
    // (struct-literal RHS, non-S1 calls, non-tail patterns) —
    // those keep the load-bearing pre-Set FreeRef intact, so
    // the moros_* suite stays green.
    let s1_substituted = if let Value::Call(fn_nr, args) = value.unspan() {
        let attrs = data.def(*fn_nr).attributes();
        args.iter().enumerate().any(|(i, a)| {
            matches!(a.unspan(), Value::Var(av) if *av == v)
                && attrs.get(i).is_some_and(|at| at.hidden)
        })
    } else {
        false
    };
    // Also skip the pre-Set OpFreeRef
    // when `v` is a hidden-buffer parameter AND the call IS S1-
    // substituted (the call's args contain `v` itself).  In that
    // case the callee's OpDatabase routes through
    // `state/io.rs::database` which does `clear(cv); claim(cv,
    // size)` — an in-place reuse of the caller's buffer store.
    // No leak, no corruption: store_nr is preserved.
    //
    // When the call is NOT S1-substituted (probes 04 + 28: the
    // call's hidden buf is a fresh `__ref_N` distinct from `v`),
    // the in-place-reuse assumption breaks — `v`'s current store
    // (e.g. from a preceding struct-literal init) becomes
    // orphan when the reassignment writes the deep-copied
    // result.  We must fall through to the reassignment path so
    // the pre-Set free runs on `v`.  `s1_substituted` is the
    // already-computed check we need.
    let is_hidden_buf_arg = s1_substituted
        && function.is_argument(v)
        && data
            .def(d_nr)
            .attributes()
            .iter()
            .any(|a| a.hidden && function.var(a.var_name()) == v);
    // Enforces @FR-O-Detach — this is the site that gets the order right, and the
    // one the other three are measured against: the free is DEFERRED past the
    // assignment when the RHS reads `v`, rather than the slot being prepared first.
    //
    // #330 — ONE recursive "does the RHS read v?" predicate decides
    // the free strategy (shared with scopes' #316 transition logic).
    // The old top-level-arg S1 scan missed struct-literal field
    // initialisers (`x = S { v: x.v + 1 }`) and the bare self-assign
    // (`x = x`): the pre-Set free released the store, the literal's
    // OpDatabase reused the slot, and the RHS read the recycled
    // record — silent null/corruption on both backends.
    //
    // When the RHS reads v, the old DbRef is STASHED on the eval
    // stack before anything runs and freed AFTER the assignment via
    // OpFreeRefIfDistinct — which also degrades to a no-op for the
    // S1 in-place shapes (the new value IS the old store).
    let rhs_reads_v = value.reads_var(v);
    // @FR-O-Detach — may the value being assigned name `v`'s OWN store, so that
    // re-initialising that store IN PLACE would wipe the record the copy reads from?
    //
    // Three facts were tried here and two of them are wrong in opposite directions;
    // the measurements are in `formal/ownership-history.md` D-own-41, and the short form is:
    //
    // - `value.reads_var(v)` is SYNTACTIC and answers NO for the defect, because a `??`
    //   HOISTS the read of `v` into a temporary in a PRIOR statement — the lowering
    //   `(O-Detach)` itself prescribes — so the assignment mentions `v` nowhere.  It also
    //   answers YES for `s = grow(s)`, which needs the in-place destination and leaks one
    //   store per loop pass without it.
    // - `Def::returns_borrowed_view` (the return's dep names a visible param) is true for
    //   a callee that MINTS its record and carries a dep through a `text` field, so it
    //   forces freshness on the same leaking shape.
    //
    // The fact that separates them is the ORACLE's borrow BASE: a `Borrowed`/`Join` whose
    // base may hold `v`'s store.  The `??` hoist temp carries a dep naming `v` —
    // `__lift_1` reads `["c", "__ref_p2_1"]` — because the hoist moved the READ and not
    // the VALUE.  A view of some OTHER binding has a base whose deps do not name `v`
    // (measured: `w`, `d`, `target` in `1184-a-view-assigned-back-onto-its-own-source`,
    // all with empty dep lists), and that population needs the in-place destination
    // precisely because it is assigning a view back onto its own source.
    let rhs_base = match crate::use_analysis::ownership_of(data, d_nr, value) {
        crate::use_analysis::Own::Borrowed { base } | crate::use_analysis::Own::Join { base } => {
            Some(base)
        }
        _ => None,
    };
    // A base of `u16::MAX` names no variable — a borrow of one of several arguments
    // (loft#1550) — so it may be `v` exactly when the value reads `v`.
    let rhs_may_alias_v = match rhs_base {
        Some(u16::MAX) => rhs_reads_v,
        Some(base) => base == v || function.tp(base).depend().contains(&v),
        None => false,
    };
    // An OWNED heap variable that is re-assigned must free the
    // store it is dropping, and `Vector` was missing from this list while
    // `Reference` / `Enum` had it.  A `??` materialises its subject into a
    // function-scope owner (`__ncc_N`, see
    // `parser/operators.rs::handle_null_coalesce`); re-assigning it once per
    // loop iteration overwrote the previous store with nothing freeing it, so
    // `for … { ns = list_dir(d) ?? [] }` leaked exactly (iterations - 1)
    // stores.  Empty deps is loft's owned-vs-borrowed convention, so a view
    // (`vv[i]`, a `??` result naming its owner) still takes no free here.
    // Empty deps is only a PROXY for ownership, and it reads
    // "owned" for a borrow whose dep list was never populated.  A `??`
    // subject of Reference type is exactly that: the parser materialises
    // it into `__ncc_N` and marks it `skip_free` — the carried fact that
    // says its store belongs to someone else — while its type keeps empty
    // deps.  `skip_free`'s whole contract is "never emit `OpFreeRef` for
    // this var", so it must veto the proxy here rather than only at the
    // scope-exit sweep that `get_free_vars` runs.
    //
    // Consulting it only there left the unconditional pre-Set free below
    // reachable, and in a LOOP that free lands on the NEXT iteration's
    // store: `for … { e = f().items[0] ?? P {} }` freed the subject at the
    // body exit, `f()` reallocated the same slot, and the pre-Set free then
    // released that live store before the element read — silent stale bytes
    // without `LOFT_POISON`, SIGSEGV with it.  The sentinel reset
    // cannot cover it: that reset hangs off a block-exit free, which a
    // `skip_free` var by definition does not have.
    //
    // An OWNED Vector `??` subject is unaffected — the parser marks that one
    // `inline_ref`, not `skip_free`, precisely so it keeps that free.
    //
    // The five KEYED kinds are here for the same reason `Vector` is, and were missing:
    // a keyed local's handle is the same store-backed slot, so `c = null` (which lowers
    // to `OpNullRefSentinel`, NOT to the in-place clear above) displaced its store
    // with nothing naming it — one orphan per evaluation on BOTH backends, values right
    // throughout.  Read through `base()`, because the shape that reaches this is the
    // NULLABLE one: a dense keyed local cannot be assigned the sentinel at all.
    //
    // `Vector` is read through `base()` for the same reason, and once did not be:
    // the bare spelling carried the claim that a nullable vector *"already releases
    // through its own path"*, so widening it *"would free twice"*.  Re-measured, that
    // is false — `x: vector<τ>? = null; for i in 0..N { x = m(i) }` over a fn-ref held
    // one store per iteration on BOTH backends, and the peak grew 1:1 with N while the
    // dense twin beside it stayed flat.  What makes the peel safe is `nullable_local`
    // below: an `Optional` destination routes to the runtime-GUARDED post-free, which
    // `free_displaced` no-ops on a same-store, free-protected or stack-record ref —
    // so the double free the bare spelling was avoiding cannot be reached from here.
    // Enforces @FR-O-Proxy, and is a SECOND home for the question
    // `Scopes::owns_freeable_store` already answers — *may this function free the
    // store this binding names?*  The last three conjuncts are that predicate
    // restated: `depend().is_empty() && !is_skip_free(v)` verbatim, and
    // `!is_hidden_buf_arg` where it spells the argument carve-out
    // `(!is_argument(v) || is_promoted_ret_buffer(..))`.  Two spellings of one rule
    // is what lets them disagree, and they do: the shape test in front of them does
    // not peel `Optional`, so a NULLABLE heap-record local (`c: S?` is
    // `Optional(Reference(S))`) matches no arm and skips this whole free path —
    // pre-free, stash and post-free alike — while its dense twin gets all three.
    // Folding this onto
    // `owns_freeable_store` is where the peel belongs, so it lands once rather than
    // at whichever site a leak was noticed
    // (doc/claude/plans/own16-displaced-store-free/, step 2).
    //
    // ⚠ The peel is NOT sound on its own, which is why this comment is not a TODO to
    // widen the `matches!`: the empty dep list the rule above calls a PROXY reads
    // `OWNS` for a local a lambda has CAPTURED, and freeing there is a use-after-free
    // against the closure's capture-time DbRef.  The licence has to come from a
    // per-run witness.
    // @FR-O-Proxy asks free — the pre-Set free of the store `v` is displacing.  The
    // fact-reading half is `Function::owns_displaced_store`, the ONE spelling both
    // backends read (@FR-O-NoDiverge; the C's twin is `displacing_rebind`).  What this
    // side adds is the interpreter's own: the hidden
    // buffer ARGUMENT is excluded, because the caller owns that store.
    // `@FR-O-Buffer` — a promoted return buffer may hold the store the CALLER handed,
    // which no free below may release: every one of them is guarded by the entry
    // witness the scope pass minted (native compares `_rb_w_<name>` at its rebind).
    let entry_w = function.entry_witness(v);
    // The hidden buffer argument is excluded only where no entry witness can tell the
    // caller's store from one this frame minted.  With one, the buffer is freed like any
    // owned local, guarded, as native's `owned_ref_reassign` does with `_rb_w_<name>`
    // (@FR-O-NoDiverge).  Excluding it outright left the store a frame minted for a
    // null-handed buffer to nobody when a call that took the buffer answered another
    // store: `none = rec(k - 1, none)` leaked one record per top-level call.
    // loft#2021 — a return temp bound in a branch written out per arm: its one dep
    // names the hidden return buffer, which the proxy reads as a borrow, while each
    // arm's bind copies into the temp (that is what the write-out is for), so the
    // temp owns what the arm displaces — the sentinel its pre-init put there.
    // An ARGUMENT frees what it displaces only with an entry witness, which tells the caller's
    // store from one this frame minted (`@FR-O-Buffer`).  Without one the release is not this
    // free's: a rebound by-value parameter is detached in the IR before each rebind
    // (`OpFreeRefIfDistinct(p, snapshot)` and its reset to the sentinel), and a renamed return
    // buffer holds the store its CALLER handed it, which a free here released under the caller
    // (a re-free under `LOFT_NO_ADOPT_BUFFER_REUSE=1`, in the `decode` of
    // tests/scripts/a-value-read-and-dropped-is-built-outside-the-store.loft).  The C writer's `displacing_rebind` frees no
    // such argument either.
    // `LOFT_ARG_DISPLACED_FREE=1` keeps the free for every argument but the hidden
    // buffer, as before.
    // Only the free BEFORE the bind is the scope pass's: `owned_ref` still decides the copy arms
    // below, since a rebound parameter that owns its binding copies a call's answer as any owner
    // does, and a stashed free (the value reads the parameter, or it is nullable) still runs —
    // it is what the copy arms' fresh-store choice reads (#360).
    // A keyed local whose null init minted nothing (`keyed_null_mints`) and that is only ever
    // bound to a null or a borrow (`__kvb_N = b.0`, a temporary viewing a store another binding
    // owns) never holds a store of its own, so a reassignment displaces nothing — the C and
    // rustc writers free nothing there either.  One that takes a call's answer may hold a store
    // that call minted, and keeps its free.  `LOFT_KEYED_VIEW_DISPLACED_FREE=1` frees
    // again.
    let keyed_view = crate::parser::vectors::owns_keyed_store(function.tp(v))
        && !keyed_null_mints(function, v)
        && !crate::keys::keyed_view_displaced_free()
        && only_null_or_borrowed(data, d_nr, v);
    let owned_ref = (function.owns_displaced_store(v, value, data)
        || is_return_temp_owning_its_arms(data, d_nr, function, v))
        && (!is_hidden_buf_arg || entry_w.is_some())
        && !keyed_view;
    let frees_displaced = owned_ref
        && (crate::keys::arg_displaced_free() || !function.is_argument(v) || entry_w.is_some());
    // An `OpNewRecord` RHS returns an INTERIOR ref into an existing
    // container's backing store (a vector element / nested field), so
    // the new value can land in the SAME store as v's old value —
    // consecutive elements of one vector share its backing.  The
    // unconditional pre-Set `OpFreeRef` below whole-store-frees that
    // backing, killing the live data: `xs[i].field = V{a: [literal]}`
    // (field-of-element set built in place) silently freed
    // `xs[i].field.a`'s store (correct bytes until churn overwrote the
    // freed slot; SIGSEGV/UAF under the armed build — the native
    // generator's `if _old.store_nr != new.store_nr` guard already
    // protects it).  Route it through the runtime-guarded post-free
    // (`OpFreeRefIfDistinct`) so a same-store reassignment is a no-op.
    let rhs_is_new_record = matches!(
        value.unspan(),
        Value::Call(fn_nr, _) if data.def(*fn_nr).name() == "OpNewRecord"
    );
    // A NULLABLE heap local's slot does not always hold an owned heap store: on the
    // paths where it never took one it holds the null sentinel, and where its record
    // was stack-allocated it holds a stack-record ref.  The pre-Set free below is
    // UNCONDITIONAL and whole-store, which is sound only for a local that always
    // holds a store of its own — a dense `Reference` does, an `Optional` one does
    // not.  Route it to the runtime-GUARDED post-free instead, which is the same
    // answer `rhs_is_new_record` above takes for the same reason: `free_displaced`
    // no-ops on a same-store, free-protected or stack-record displaced ref, where
    // `OpFreeRef` can only refuse it loudly (`#306`).  @FR-H-Free's `store(r) ≠ 0`
    // side condition is what separates the two frees; see `Stores::free_displaced`.
    let nullable_local = matches!(function.tp(v), Type::Optional(_));
    // @FR-O-Witness — a local whose OWNER WITNESS releases its stores.
    // It is never-free, so `owned_ref` above is false and none of the frees below
    // are emitted for it; but the COPY arms further down must still run, because
    // @FR-B-Copy does not depend on who frees: a whole-value bind is independent.
    // Every copy into such a local lands in a FRESH store (the slot is reset before
    // the allocation), since the local may be holding a VIEW at that moment and an
    // in-place `OpDatabase` would write the copy into the viewed record.
    let witnessed = function.owner_witness(v).is_some();
    // loft#1522's veto (`rebind_keeps_displaced`) takes the displaced FREE away from an
    // owner that adopted a construction buffer's store — a struct literal built apart
    // because the local later borrows — and `owned_ref` above is false for it.  A VIEW
    // can carry the veto too (one path of `e = v[i]?` adopts a work ref) and is no owner:
    // its slot names the viewed record, which a copy arm would mint over.  It does
    // not take the COPY away: @FR-B-Copy does not depend on who frees, so the copy arms
    // below run for it as they do for a witnessed local, and add no free.  Without them
    // `x = S { … }; x = id(u)` aliased `u`, and the scope-exit free released `u`'s store
    // while `u` still named it — on the interpreter alone; the C backend copies at every
    // such bind.  A right-hand side that reads `x` keeps the plain bind: the callee may
    // answer `x`'s own store, which a copy arm would clear before copying from it.
    let buffer_kept = !rhs_reads_v
        && function.rebind_keeps_displaced(v)
        && function.owns_its_binding(v, value, data);
    // `@FR-O-Buffer` — the hidden buffer a right-hand-side CALL is handed may come
    // back as the call's result, and a POOLED buffer (`OpClear` on re-entry, one store
    // per site per activation) holds the previous call's record — which is what `v`
    // holds now.  Native frees the displaced store after the call and only when the new
    // value names another store (`owned_ref_reassign`); the unconditional pre-Set free
    // here released the pooled buffer under the callee, and the next pass wrote its
    // record into a freed store (measured: `x = a ?? mk(i)` in a loop,
    // `a-join-bound-local-owns-what-it-was-handed` jo2, once every exit literal built
    // into the buffer).  So the buffer is one more WITNESS of the displaced free below:
    // it keeps its position ahead of the call (the adopt pins read it there) and stops
    // firing exactly when the store it would release is the buffer's.
    let buffer_witness = function.displaced_buffer_witness(v, value, data);
    // `@FR-H-FreeTwice` — the compiler writes a null into one of its OWN temporaries only
    // after it released that temporary's store or handed it over: a free-source copy took it
    // (`take_local`), a consuming call did (`Scopes::scan_args`), or the temp's free just ran
    // (a displaced snapshot's reset, `scopes::drops`).  Its displaced store is gone, so the
    // reset frees nothing; a free here is the second release of that store.  A user's
    // `c = null` keeps its free: there the store the local held is the one being let go.
    let null_reset_of_temp = function.is_compiler_generated(v)
        && is_null_value(data, value)
        && !crate::keys::temp_null_reset_frees();
    let reads_view = rhs_reads_a_view_of(data, d_nr, function, value, v);
    // The free that goes first, with its witness, where nothing asks for the stash.
    let pre = (frees_displaced && !s1_substituted).then(|| {
        if crate::keys::displaced_witness_enabled() {
            crate::use_analysis::projection_container_var(data, value)
        } else {
            None
        }
        .or(buffer_witness)
    });
    // A nullable local's stash, when nothing but the null it may hold asks for one: the
    // exchange below serves it as it serves the dense twin (@PLN160, one road).
    let stash_for_null_only =
        owned_ref && nullable_local && !rhs_reads_v && !rhs_is_new_record && !reads_view;
    // @PLN239 P4 S4 — the call MOVES `v` in (`variants`): the callee owns the store `v` held
    // and frees it on every exit that does not answer it, so this assignment displaces nothing.
    let moved_in = moves_in(data, d_nr, function, value, v, owned_ref);
    // An argument with no entry witness frees nothing it displaces (`frees_displaced`), and a
    // stash taken only for the null it may hold would free nothing else: the rebound by-value
    // parameter was detached to the sentinel just before.  The C writer's `displacing_rebind`
    // frees none either, and both read this one answer.  A value that reads the parameter keeps
    // its stash, which the copy arms' fresh-store choice reads (#360).
    let null_stash_of_argument = stash_for_null_only && !frees_displaced;
    let free = if null_reset_of_temp || moved_in || null_stash_of_argument {
        DisplacedFree::None
    } else if owned_ref && (rhs_reads_v || rhs_is_new_record || nullable_local || reads_view) {
        DisplacedFree::Stash
    } else if let Some(witness) = pre {
        // `@FR-E-Asgn` — where a `break`, `continue` or `return` can leave the value, `v` keeps
        // what it held: released first, the next free of `v` would release that store again.
        if crate::ir_shape::can_leave(value) {
            DisplacedFree::Stash
        } else {
            DisplacedFree::Pre { witness }
        }
    } else {
        DisplacedFree::None
    };
    let mut rb = ReBind {
        arm: ReArm::Plain,
        free,
        s1_substituted,
        is_hidden_buf_arg,
        rhs_reads_v,
        rhs_base,
        rhs_may_alias_v,
        entry_w,
        owned_ref,
        rhs_is_new_record,
        nullable_local,
        witnessed,
        captured_bind: false,
        buffer_kept,
        buffer_witness,
        exchange: false,
        moved_in,
        stash_distinct: false,
        stash_for_null_only,
    };
    if let Some(arm) = captured_call_arm(data, d_nr, function, v, value, &rb) {
        rb.arm = arm;
        rb.captured_bind = true;
    } else {
        rb.arm = re_arm(data, d_nr, function, v, value, &rb);
    }
    let first = match rb.free {
        DisplacedFree::Pre { witness } => Some(witness),
        DisplacedFree::Stash if stash_for_null_only => pre,
        _ => None,
    }
    .is_some_and(|witness| witness.is_none_or(|w| Some(w) == rb.buffer_witness));
    exchange_if_free(data, d_nr, value, &mut rb, first);
    // @PLN239 P3 S5 — a slot that receives one store in the whole body holds only its null
    // before that store's bind, on every run: the free that goes first frees nothing.
    // @PLN239 P3 S5 — the witness of a free that goes first can hold the displaced store only
    // if this statement ran before in the frame: outside every loop, with the witness's store
    // reaching nothing else, the identity test always answers "distinct".
    if let DisplacedFree::Pre { witness: Some(w) } = rb.free
        && !crate::keys::env_set("LOFT_NO_SOLE_WITNESS")
        && witness_is_this_statements(data, d_nr, function, v, value, w)
    {
        rb.free = DisplacedFree::Pre { witness: None };
    }
    // @PLN239 P3 S5 — the slot holds no live store at this bind on any path: the last write on
    // each was a reference's null bind or a plain free.  The free, first or stashed, frees
    // nothing; only where the free decides nothing else (a plain bind, or a free that goes first).
    if (matches!(rb.free, DisplacedFree::Pre { .. })
        || (rb.free == DisplacedFree::Stash && rb.arm == ReArm::Plain))
        && !crate::keys::env_set("LOFT_NO_RELEASED_BIND")
        && released_at(data, d_nr, function, v, value)
    {
        rb.free = DisplacedFree::None;
    }
    if matches!(rb.free, DisplacedFree::Pre { .. })
        && !crate::keys::env_set("LOFT_NO_BOUND_ONCE")
        && crate::use_analysis::bound_once(data, d_nr, || bound_once_locals(data, d_nr, function))
            .contains(&v)
    {
        rb.free = DisplacedFree::None;
    }
    // @PLN239 P3 S5 — the value cannot name the stashed store: it reads neither `v` nor a view
    // of it (a nullable local stashed for nothing but the null it may hold), or it is a store
    // it mints (`Own::Owned`; `Unknown` is no such answer), not written into `v`'s own (`s1`).
    let reads_nothing_of_v = !rhs_reads_v && !reads_view;
    let mints_its_store = !s1_substituted
        && !crate::keys::env_set("LOFT_NO_STASH_DISTINCT_MINT")
        && matches!(
            crate::use_analysis::ownership_of(data, d_nr, value),
            crate::use_analysis::Own::Owned
        );
    // @PLN239 P3 S5 — the call is handed `v` as its return buffer and answers that buffer on
    // every exit (`answers_its_buffer`): `v` gets back the store it held, re-initialised in
    // place, or a store minted into its null.  The stashed free would always find the same
    // store, or a null, so there is none.
    if rb.free == DisplacedFree::Stash
        && rb.arm == ReArm::Plain
        && let Value::Call(fn_nr, args) = value.unspan()
        && let Some(at) = data.def(*fn_nr).hidden_return_buffer_attr()
        && matches!(args.get(at).map(Value::unspan), Some(Value::Var(x)) if *x == v)
        && crate::use_analysis::answers_its_buffer(data, *fn_nr)
    {
        rb.free = DisplacedFree::None;
    }
    // `@FR-H-FreeTwice` — a block that ends in `v` itself (`v = { clear(v); append(v, l); v }`)
    // answers the store `v` holds there, and a bind of `v` inside it released what that bind
    // displaced.  So this bind displaces nothing, on every run.  `LOFT_OWN_ANSWER_STASH=1`
    // keeps the store aside and compares it.
    if rb.free == DisplacedFree::Stash
        && rb.arm == ReArm::Plain
        && matches!(delivered_tail(value), Value::Var(x) if *x == v)
        && !crate::keys::env_set("LOFT_OWN_ANSWER_STASH")
    {
        rb.free = DisplacedFree::None;
    }
    rb.stash_distinct = rb.free == DisplacedFree::Stash
        && rb.arm == ReArm::Plain
        && !rb.exchange
        && (reads_nothing_of_v || mints_its_store)
        && !rb.rhs_may_alias_v
        && !witnessed
        && entry_w.is_none()
        && !function.is_captured(v)
        && !crate::keys::env_set("LOFT_NO_STASH_DISTINCT")
        && stash_carriers(data, function, v, value, rb.buffer_witness)
            .into_iter()
            .all(|w| witness_is_this_statements(data, d_nr, function, v, value, w));
    rb
}

/// The compiler temporaries whose stores `v = value` may hand `v`, one for each arm of a choice,
/// which `v` may already hold from an
/// earlier pass of the frame: a call's return buffer (`buffer_witness`), or the local a value
/// answers as its tail — a record literal built in a buffer of its own (`{#Object …;
/// __ref_p2_N}`), as an arm of a choice that may answer null builds it.  The frame re-uses that
/// buffer, so in a loop the stash and the new value can be one store, and a plain free of the
/// stash released the value just bound (`@FR-H-FreeTwice`).  `LOFT_NO_STASH_DISTINCT_TAIL=1`
/// reads only the call's buffer, as before.
fn stash_carriers(
    data: &Data,
    function: &Function,
    v: u16,
    value: &Value,
    buffer_witness: Option<u16>,
) -> Vec<u16> {
    if let Some(w) = buffer_witness {
        return vec![w];
    }
    if crate::keys::env_set("LOFT_NO_STASH_DISTINCT_TAIL") {
        return Vec::new();
    }
    match delivered_tail(value).unspan() {
        Value::Var(w) if *w != v && function.is_compiler_generated(*w) => vec![*w],
        Value::If(_, yes, no) => [yes, no]
            .into_iter()
            .flat_map(|arm| {
                let buffer = function.displaced_buffer_witness(v, arm, data);
                stash_carriers(data, function, v, arm, buffer)
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Can the store `w` holds reach `v` only through the bind `v = value` itself, and has that bind
/// not run before in this frame?  `w` is a compiler temporary whose store leaves its slot in
/// one place only ([`sole_uses`]), and that place is this bind, outside every loop.  A bind not
/// found so keeps the test.
fn witness_is_this_statements(
    data: &Data,
    d_nr: u32,
    function: &Function,
    v: u16,
    value: &Value,
    w: u16,
) -> bool {
    if d_nr == u32::MAX
        || d_nr as usize >= data.definitions() as usize
        || !function.is_compiler_generated(w)
        || function.is_argument(w)
        || function.is_captured(w)
    {
        return false;
    }
    let uses = crate::use_analysis::sole_uses(data, d_nr, || sole_uses(data, d_nr));
    uses.get(&w).is_some_and(|u| {
        u.count == 1 && u.bind == Some(v) && !u.in_loop && u.value.unspan() == value.unspan()
    })
}

/// Per local of `d_nr`, where its store leaves its slot: every appearance but as the slot an
/// operator mints, clears, writes into, frees or tests (a projection of it, a call argument, a
/// copy, a tuple or iterator use).  Each is counted, with the innermost `Set` that holds it, its
/// value, and whether a loop encloses it.
fn sole_uses(data: &Data, d_nr: u32) -> HashMap<u16, crate::use_analysis::SoleUse> {
    // An operator that takes the slot it works on as its first argument without handing the
    // store on.
    fn keeps_slot(name: &str) -> bool {
        [
            "OpDatabase",
            "OpFree",
            "OpClear",
            "OpSet",
            "OpInit",
            "OpAppend",
        ]
        .iter()
        .any(|p| name.starts_with(p))
            || matches!(
                name,
                "OpDistinctStore" | "OpConvBoolFromRef" | "OpRefIsNull"
            )
    }
    struct Walk<'a> {
        data: &'a Data,
        uses: HashMap<u16, crate::use_analysis::SoleUse>,
    }
    impl Walk<'_> {
        fn escape(&mut self, x: u16, bind: Option<(u16, &Value)>, in_loop: bool) {
            let u = self
                .uses
                .entry(x)
                .or_insert_with(|| crate::use_analysis::SoleUse {
                    count: 0,
                    bind: bind.map(|(b, _)| b),
                    value: bind.map_or(Value::Null, |(_, val)| val.clone()),
                    in_loop,
                });
            u.count += 1;
        }
        fn walk(&mut self, node: &Value, bind: Option<(u16, &Value)>, in_loop: bool, slot: bool) {
            let in_loop = in_loop || matches!(node, Value::Loop(_) | Value::Iter(..));
            match node {
                Value::Var(x) if !slot => self.escape(*x, bind, in_loop),
                Value::Call(op, args) => {
                    let keeps = keeps_slot(self.data.def(*op).name());
                    for (i, a) in args.iter().enumerate() {
                        self.walk(a.unspan(), bind, in_loop, keeps && i == 0);
                    }
                }
                Value::Set(x, val) => self.walk(val, Some((*x, val)), in_loop, false),
                // The node a span wraps is walked in the span's place.
                Value::Span(_) => node.for_each_child(&mut |c| self.walk(c, bind, in_loop, slot)),
                Value::Iter(x, ..)
                | Value::TupleGet(x, _)
                | Value::TuplePut(x, _, _)
                | Value::FnRef(_, x, _)
                | Value::FnRefDnr(x) => {
                    self.escape(*x, bind, in_loop);
                    node.for_each_child(&mut |c| self.walk(c, bind, in_loop, false));
                }
                _ => node.for_each_child(&mut |c| self.walk(c, bind, in_loop, false)),
            }
        }
    }
    let mut cx = Walk {
        data,
        uses: HashMap::new(),
    };
    cx.walk(data.body(d_nr).code(), None, false, false);
    cx.uses
}

/// Does `v` hold no live store at every bind `v = value` of `d_nr` (`released_binds`)?  A bind
/// not found answers no.
fn released_at(data: &Data, d_nr: u32, function: &Function, v: u16, value: &Value) -> bool {
    if d_nr == u32::MAX
        || d_nr as usize >= data.definitions() as usize
        || v >= function.count()
        || function.is_argument(v)
        || function.is_captured(v)
    {
        return false;
    }
    let binds =
        crate::use_analysis::released_binds(data, d_nr, || released_binds(data, d_nr, function));
    let value = value.unspan();
    let mut found = false;
    for (val, released) in binds.get(&v).into_iter().flatten() {
        if val.unspan() == value {
            if !released {
                return false;
            }
            found = true;
        }
    }
    found
}

/// The walk [`released_binds`] runs: the binds found so far, per local.
struct ReleasedWalk<'a> {
    data: &'a Data,
    function: &'a Function,
    binds: HashMap<u16, Vec<(Value, bool)>>,
}
impl ReleasedWalk<'_> {
    fn leaves_null(&self, x: u16, value: &Value) -> bool {
        is_null_value(self.data, value)
            && x < self.function.count()
            && matches!(
                self.function.tp(x).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
    }
    /// Every local a node under `n` may write a store into.
    fn live_writes(&self, n: &Value, out: &mut std::collections::HashSet<u16>, all: &mut bool) {
        n.walk(&mut |c| match c {
            Value::Set(x, value) => {
                if !self.leaves_null(*x, value) {
                    out.insert(*x);
                }
            }
            Value::Call(d, _) if self.data.def(*d).name().starts_with("OpFree") => {}
            Value::Span(_) => {}
            _ => crate::use_analysis::slots_written_here(c, self.data, false, &mut |w| match w {
                Some(x) => {
                    out.insert(x);
                }
                None => *all = true,
            }),
        });
    }
    fn walk(&mut self, n: &Value, facts: &mut std::collections::HashSet<u16>) {
        match n {
            Value::Block(bl) => {
                for op in &bl.operators {
                    self.walk(op, facts);
                }
            }
            Value::Insert(ops) => {
                for op in ops {
                    self.walk(op, facts);
                }
            }
            Value::Loop(_) | Value::Iter(..) => {
                let mut written = std::collections::HashSet::new();
                let mut all = false;
                self.live_writes(n, &mut written, &mut all);
                if all {
                    facts.clear();
                } else {
                    facts.retain(|x| !written.contains(x));
                }
                let mut inner = facts.clone();
                n.for_each_child(&mut |c| self.walk(c, &mut inner));
            }
            Value::If(c, t, f) => {
                self.walk(c, facts);
                let mut tf = facts.clone();
                self.walk(t, &mut tf);
                self.walk(f, facts);
                facts.retain(|x| tf.contains(x));
            }
            Value::Set(x, value) => {
                self.walk(value, facts);
                self.binds
                    .entry(*x)
                    .or_default()
                    .push(((**value).clone(), facts.contains(x)));
                if self.leaves_null(*x, value) {
                    facts.insert(*x);
                } else {
                    facts.remove(x);
                }
            }
            Value::Call(d, args) if self.data.def(*d).name().starts_with("OpFree") => {
                for a in args {
                    self.walk(a, facts);
                }
                if self.data.def(*d).name() == "OpFreeRef"
                    && let [arg] = &args[..]
                    && let Value::Var(x) = arg.unspan()
                {
                    facts.insert(*x);
                }
            }
            // The node a span wraps is walked in the span's place.
            Value::Span(_) => n.for_each_child(&mut |c| self.walk(c, facts)),
            _ => {
                n.for_each_child(&mut |c| self.walk(c, facts));
                crate::use_analysis::slots_written_here(n, self.data, false, &mut |w| match w {
                    Some(x) => {
                        facts.remove(&x);
                    }
                    None => facts.clear(),
                });
            }
        }
    }
}

/// Per local of `d_nr`, each of its binds with whether the slot holds no live store there on
/// every path: the last write before it on each path was a reference's null bind (the sentinel,
/// `first_arm`'s `RefNull`) or a plain `OpFreeRef` of it, and nothing wrote it since
/// (`slots_written_here`, every spelling).  A forward fact over the structured body: an `if`
/// keeps what both arms keep, a loop starts without every local its body writes a store into,
/// and a conditional free (`OpFreeRefIfDistinct`, …) changes nothing: it releases a store or
/// leaves it held, and a released slot stays released.  A call through a function value may
/// write any slot, which ends every fact.
fn released_binds(data: &Data, d_nr: u32, function: &Function) -> HashMap<u16, Vec<(Value, bool)>> {
    let mut cx = ReleasedWalk {
        data,
        function,
        binds: HashMap::new(),
    };
    cx.walk(
        data.body(d_nr).code(),
        &mut std::collections::HashSet::new(),
    );
    cx.binds
}

/// The locals of `d_nr` whose slot receives exactly one store in the whole body: one `Set` of a
/// non-null value, outside every loop, and no other write of the slot but a reference's null
/// bind or a free (`slots_written_here`, every spelling: a mint, a `&` argument, an init, a
/// put).  The body runs that `Set` at most once per frame — a loop is the only way back, and a
/// tail self-call is a loop by now (`opt::tail_self` wraps the body in one) — so before it the
/// slot holds the null its declaration wrote.  An argument (the caller's value) and a captured
/// local (another frame's) are never in it.  A non-reference's null bind mints an empty store
/// (`first_arm`: the vector, keyed and tuple null arms), so it counts as a store.
fn bound_once_locals(
    data: &Data,
    d_nr: u32,
    function: &Function,
) -> std::collections::HashSet<u16> {
    fn walk(
        data: &Data,
        function: &Function,
        node: &Value,
        in_loop: bool,
        stores: &mut std::collections::HashMap<u16, u32>,
    ) {
        let in_loop = in_loop || matches!(node, Value::Loop(_) | Value::Iter(..));
        match node {
            Value::Set(x, value) => {
                // Only a reference's null bind writes the sentinel (`first_arm`'s `RefNull`):
                // a vector's, a keyed collection's or a tuple's null bind mints an empty store.
                let leaves_null = is_null_value(data, value)
                    && *x < function.count()
                    && matches!(
                        function.tp(*x).base(),
                        Type::Reference(_, _) | Type::Enum(_, true, _)
                    );
                if !leaves_null {
                    *stores.entry(*x).or_default() += if in_loop || is_null_value(data, value) {
                        2
                    } else {
                        1
                    };
                }
            }
            Value::Call(d, _) if data.def(*d).name().starts_with("OpFree") => {}
            // The node a span wraps is counted as its child.
            Value::Span(_) => {}
            _ => crate::use_analysis::slots_written_here(node, data, false, &mut |w| {
                if let Some(x) = w {
                    *stores.entry(x).or_default() += 2;
                } else {
                    // A call through a function value may write any slot.
                    *stores.entry(u16::MAX).or_default() += 2;
                }
            }),
        }
        node.for_each_child(&mut |c| walk(data, function, c, in_loop, stores));
    }
    let mut stores = std::collections::HashMap::new();
    if d_nr == u32::MAX || d_nr as usize >= data.definitions() as usize {
        return std::collections::HashSet::new();
    }
    walk(data, function, data.body(d_nr).code(), false, &mut stores);
    if stores.contains_key(&u16::MAX) {
        return std::collections::HashSet::new();
    }
    stores
        .into_iter()
        .filter(|&(x, n)| {
            n == 1 && x < function.count() && !function.is_argument(x) && !function.is_captured(x)
        })
        .map(|(x, _)| x)
        .collect()
}

/// The rebind exchanges the call's answer into the store `v` holds, in place of the displaced
/// free, where it may.  `v` owns its store and keeps it, the call's answer moves in, and `v`'s old
/// tree leaves with the released slot.  Only where the free went first (`first`) with no
/// witness but the call's own buffer (or would have, for a nullable local stashed only for the
/// null it may hold), the answer is given up, and `v` is a plain owner (no entry witness or
/// owner witness).  `LOFT_NO_SWAP_REBIND=1` frees first and copies, as before.
fn exchange_if_free(data: &Data, d_nr: u32, value: &Value, rb: &mut ReBind, first: bool) {
    if first
        && matches!(rb.arm, ReArm::CallCopy { .. })
        && rb.entry_w.is_none()
        && rb.owned_ref
        && !rb.witnessed
        && crate::keys::swap_rebind_enabled()
        && (crate::use_analysis::call_return_frees_source(data, d_nr, value)
            // @PLN239 P4 S6a — an answer the callee never made is copied into the kept store
            // (`keys::COPY_EXCHANGE_KEEPS_SOURCE`), as the refused exchange copied it.
            || crate::use_analysis::callee_of(data, d_nr, value)
                .is_some_and(|f| crate::use_analysis::never_mints(data, f)))
    {
        rb.free = DisplacedFree::None;
        rb.exchange = true;
    }
}

/// `@FR-O-Unknown` — may `v` take a closure call's answer through the runtime copy-or-adopt
/// (`ReArm::OpaqueCallRef`: copied when it predates the call, adopted when the call minted it)?
/// Any local; and a renamed return buffer where an entry witness tells the caller's store from
/// this frame's (`@FR-O-Buffer`), as the C writer's `opaque_callref_stmt` takes it.  Another
/// argument's store is its caller's, which no bind here may adopt.
/// `LOFT_NO_BUFFER_OPAQUE_CALL=1` leaves the return buffer to the plain bind.
fn opaque_call_destination(
    data: &Data,
    d_nr: u32,
    function: &Function,
    v: u16,
    rb: &ReBind,
) -> bool {
    !function.is_argument(v)
        || (is_promoted_return_buffer(data, d_nr, function, v)
            && rb.entry_w.is_some()
            && !crate::keys::buffer_opaque_call_off())
}

/// `@FR-B-Copy` — the local and the record a rebind of the CAPTURED local `v` from another whole
/// local copies.  A captured local owns nothing by the proxy, so the owner's copy arm declines
/// it, yet its value is no less its own: a loop's element bound plainly
/// (`for e in v { if c { r = e; return fn() { r.n }; } }`) left `r` naming the vector's store,
/// which the closure then released a second time (loft#3010).  `None` for a view (deps) and
/// for a local the frame does not free.  `LOFT_NO_CAPTURED_LOCAL_COPY=1` answers `None`.
fn captured_whole_copy(
    data: &Data,
    function: &Function,
    v: u16,
    value: &Value,
) -> Option<(u16, u32)> {
    let Value::Var(src) = value.unspan() else {
        return None;
    };
    let tp = function.tp(v);
    if *src == v
        || !function.is_captured(v)
        || function.is_argument(v)
        || function.is_skip_free(v)
        || !tp.depend().is_empty()
        || crate::keys::captured_local_copy_off()
    {
        return None;
    }
    let rec = tp.base().heap_def_nr()?;
    let src_d = function.record_copy_source(data, v, *src)?;
    data.copies_as(rec, src_d).then_some((*src, rec))
}

/// The arm of a reassignment, given its facts: the tests in the order the old chain took them.
#[expect(
    clippy::too_many_lines,
    reason = "one test per arm, in the order the chain decides them"
)]
fn re_arm(
    data: &Data,
    d_nr: u32,
    function: &Function,
    v: u16,
    value: &Value,
    rb: &ReBind,
) -> ReArm {
    let tp = function.tp(v);
    if crate::parser::vectors::owns_keyed_store(tp) && *value == Value::Null {
        return ReArm::KeyedNull;
    }
    let stashed = rb.free == DisplacedFree::Stash;
    // A stashed displaced free (a nullable local) runs after the join as it runs after a copy,
    // and a `τ?` local joins as its `τ` twin does (`first_bind_shape`) — the C writer's
    // `join_stmt` rebind.  Only for a CALL that does not read `v`, as there — either call
    // spelling, a `CallRef` whose target resolves (`callee_of`) included: a call handed `v`
    // may answer `v`'s own store, which the copy arm would refill under it (#360), and the
    // join's "fresh" test is a call's — a `??` block's stored-reference arm names a store
    // neither `v` nor the base owns.  `LOFT_NO_STASHED_JOIN=1` copies them instead.
    let stashed_join = !crate::keys::stashed_join_off();
    let join_shape = if stashed_join {
        crate::use_analysis::first_bind_shape(tp)
    } else {
        tp
    };
    // `@FR-O-Move` — a call handed `v` itself as its buffer (S1, `__ref_N = f(x, __ref_N)`, the
    // shape a join arm's owning call is bound in) whose answer may be an ARGUMENT's store: the
    // answer is the buffer the callee filled, a store it made, or `x`'s.  Bound plainly, `v`
    // named `x`'s store on that path and both were freed (the elaborator's
    // `arm_delivery`).  Joined on `x` it is copied there and adopted elsewhere; the stashed
    // displaced free releases the buffer's store where the answer is not it.
    // `LOFT_NO_S1_JOIN=1` binds it plainly again.
    let s1_join = rb.s1_substituted
        && stashed
        && !crate::keys::s1_join_off()
        && matches!(value.unspan(), Value::Call(..))
        && crate::use_analysis::callee_of(data, d_nr, value).is_some();
    if (rb.owned_ref || rb.buffer_kept)
        && (!rb.s1_substituted || s1_join)
        && (!stashed
            || s1_join
            || (stashed_join
                && !rb.rhs_reads_v
                && matches!(value.unspan(), Value::Call(..) | Value::CallRef(..))
                && crate::use_analysis::callee_of(data, d_nr, value).is_some()))
        && !matches!(value.unspan(), Value::Var(_))
        && crate::keys::join_own_enabled()
        && !function.is_view_elided(v)
        && let Some(base) = join_base(data, d_nr, function, value, v)
        && base != u16::MAX
        && base != v
        && let Some(rec) = join_record(join_shape)
    {
        return ReArm::Join { d_nr: rec, base };
    }
    // `@FR-B-Copy`, `@FR-L-CapHeap` — a CAPTURED local owns nothing by the proxy
    // (`Function::owns_its_binding`), since a closure may share what it displaces, yet its
    // projection rebind still copies: the capture shares the store the local names AT THE
    // BUILD, and a bind's value is independent of who frees.  The copy lands in a fresh store
    // and frees nothing, as the C writer's `element_copy` does (`@FR-O-NoDiverge`); bound
    // plainly, the local aliased the container and the record's cascade released it.  A
    // WITNESSED capture copies too: the copy rule's materialised capture is witnessed
    // (`scopes::witness`), and the witness releases what the rebind displaces by identity.
    let captured_copies = function.copies_captured_projection(v)
        && tp.depend().is_empty()
        && !function.is_skip_free(v);
    if captured_copies
        && !rb.owned_ref
        && !rb.buffer_kept
        && !rb.s1_substituted
        && !rb.rhs_reads_v
        && !rb.rhs_is_new_record
        && let Some(rec) = tp.base().heap_def_nr()
        && crate::use_analysis::is_copyable_projection(data, value)
    {
        return ReArm::ElementCopy { d_nr: rec };
    }
    if !rb.owned_ref
        && !rb.buffer_kept
        && !rb.witnessed
        && let Some((src, rec)) = captured_whole_copy(data, function, v, value)
    {
        return ReArm::VarCopy { src, d_nr: rec };
    }
    if !((rb.owned_ref || rb.witnessed || rb.buffer_kept) && !rb.s1_substituted) {
        return ReArm::Plain;
    }
    // `@FR-B-RefType-Return`, `@FR-B-Copy` — the place a function value answers is copied into a
    // local that owns, as a first bind copies it (`FirstArm::CallCopy`) and as the same call by
    // name does below: adopted, the local and the place's container each released one store.
    if tp.depend().is_empty()
        && opaque_call_destination(data, d_nr, function, v, rb)
        && !function.is_skip_free(v)
        && !function.is_view_elided(v)
        && crate::use_analysis::callref_answers_a_place(function, value)
        && let Some(rec) = tp.base().heap_def_nr()
    {
        return ReArm::ElementCopy { d_nr: rec };
    }
    if rb.owned_ref
        && !rb.witnessed
        && opaque_call_destination(data, d_nr, function, v, rb)
        && !function.is_view_elided(v)
        && let Some(rec) = crate::use_analysis::opaque_callref_bind(data, d_nr, function, v, value)
    {
        return ReArm::OpaqueCallRef { rec };
    }
    if let Type::Reference(rec, _) | Type::Enum(rec, true, _) = tp.base().clone()
        && (!function.is_argument(v)
            // A renamed return buffer whose value reads it copies too where the copy lands in
            // a FRESH store (`copies_into_fresh`): an in-place copy would wipe the source it
            // reads, which is what excluded it, and bound plain it aliased whatever the call
            // answered — a view into another store its exit release then freed
            // (`@FR-H-FreeTwice`, O-Buffer's `class = pick(class, c)`).
            // `LOFT_NO_BUFFER_FRESH_COPY=1` keeps the plain bind.
            || (is_promoted_return_buffer(data, d_nr, function, v)
                && (!rb.rhs_reads_v
                    || (rb.copies_into_fresh() && !crate::keys::buffer_fresh_copy_off()))))
        && matches!(value.unspan(), Value::Call(_, _) | Value::CallRef(_, _))
        && let Some(fn_nr) = crate::use_analysis::callee_of(data, d_nr, value)
        && data.loft_defined(fn_nr)
        && (if crate::keys::reassign_copy_enabled() {
            !data.def(fn_nr).return_adopts_fresh_store()
        } else {
            data.def(fn_nr).attributes().iter().any(|a| {
                !a.hidden
                    && matches!(
                        a.typedef.base(),
                        Type::Reference(_, _) | Type::Enum(_, true, _)
                    )
            })
        })
        && !(rb.rhs_reads_v
            && !rb.witnessed
            && data.def(fn_nr).returns_borrowed_view()
            && !(rb.rhs_base == Some(u16::MAX) && stashed)
            // The pass-through exists for an answer that may BE `v`'s own store (#360: a copy
            // would wipe the source it reads; and a recursion handing `v` back, `t = insert(t,
            // k)`, must not copy per call).  An answer that can never be `v`'s store
            // (`!rhs_may_alias_v`: `c = cond2(c, t, 3)` answering a mint or `t`) copies like any
            // other — bound plain, `c` aliased `t` and both freed it (`@FR-H-FreeTwice`).
            // `LOFT_NO_FRESH_COPY_OF_VIEW=1`.
            && !(!rb.rhs_may_alias_v && !crate::keys::fresh_copy_of_view_off()))
        && !function.is_view_elided(v)
        // `@FR-B-RefType-Return` — a call that answers a PLACE (`-> &S`), bound into a local that
        // keeps its deps, is a view of the argument, as at a first bind.  A witnessed local's
        // witness takes no store from it (`scopes::witness_set_kind`), so nothing released the
        // copy the interpreter made here.
        && !(data.def(fn_nr).returned_ref && !rb.owned_ref && !tp.depend().is_empty())
        // `@FR-O-Move` — an answer the callee minted in the buffer it was handed transfers to
        // the binding at every bind, as the first-bind arm and the C writer take it: the
        // displaced free is witnessed by that buffer (`buffer_witness`), and the scope pass
        // pairs the local with it.  `LOFT_NO_REBIND_ADOPTS_MINTED=1` adopts at a deferred first
        // bind only and copies at a rebind.
        && !((function.is_deferred_first_bind(v) || !crate::keys::rebind_adopts_minted_off())
            && crate::use_analysis::adopts_minted_at_bind(data, d_nr, function, v, value))
    {
        return ReArm::CallCopy { d_nr: rec, fn_nr };
    }
    if let Some(rec) = tp.base().heap_def_nr()
        && let Value::Var(src) = value.unspan()
        && *src != v
        && let Some(src_d) = function.record_copy_source(data, v, *src)
        && data.copies_as(rec, src_d)
    {
        return ReArm::VarCopy {
            src: *src,
            d_nr: rec,
        };
    }
    let reads_v_on_exit_only = rb.rhs_reads_v && stashed && !reads_var_unless_exiting(value, v);
    // A KEPT local (one a construction buffer's store was adopted into) is released at its
    // exits too (`OpFreeRefIfDistinct(v, buffer)`), so a projection bound into it plainly made
    // it a view the exit then freed, and a refill of the container rewrote it (`cond = mc.cond`
    // in a loop beside `cond = NdIf { … }`: a wrong answer on the interpreter, a double free on
    // both backends; main).  It copies as an owner does.  `LOFT_NO_KEPT_ELEMENT_COPY=1`.
    // An OWNING kept local only: one with deps is a view on some path, and a copy into it
    // would have no owner.
    let kept_copies = rb.buffer_kept && tp.depend().is_empty() && crate::keys::kept_element_copy();
    if (rb.owned_ref || kept_copies)
        && let Some(rec) = tp.base().heap_def_nr()
        && (!rb.rhs_reads_v || reads_v_on_exit_only)
        && !rb.rhs_is_new_record
        && crate::use_analysis::is_copyable_projection(data, value)
        && !hands_up_the_callers_place(data, d_nr, function, v, value)
    {
        return ReArm::ElementCopy { d_nr: rec };
    }
    // `@FR-B-Copy` — an owning record local rebound from a value that reads it and answers a
    // VIEW on some path (`x = x.next ?? y`: a stored reference's record, or another local):
    // copied into a fresh store with the value computed first (`R2d`), since bound plainly the
    // local named the other store and both freed it (`@FR-H-FreeTwice`).
    // `LOFT_NO_READING_VIEW_COPY=1` keeps the plain bind.
    if rb.owned_ref
        && stashed
        && rb.rhs_reads_v
        && !rb.rhs_is_new_record
        && let Some(rec) = tp.base().heap_def_nr()
        && answers_a_view_to_copy(data, d_nr, function, value)
    {
        return ReArm::ElementCopy { d_nr: rec };
    }
    ReArm::Plain
}

/// `@FR-B-Copy`, `@FR-L-CapHeap` — the arm of a bind of a loft function's answer into a CAPTURED
/// local that has no owner witness.  By the proxy such a local owns nothing
/// (`Function::owns_its_binding`), because the closure record owns the store it named at the
/// build; that settles who frees, and not what the bind leaves in the local.  Bound plainly,
/// `k = part(x)` left `k` in `x`'s store, which the record then released too.  So the call joins or
/// copies as it does at the local's first bind ([`first_arm`]): the two differ only in that a null
/// went into the slot earlier, for a local a `??` reads before the closure is built.  A whole
/// local has [`captured_whole_copy`] and a projection its own arm.
/// `LOFT_NO_CAPTURED_BIND_COPY=1` answers `None`.
fn captured_call_arm(
    data: &Data,
    d_nr: u32,
    function: &Function,
    v: u16,
    value: &Value,
    rb: &ReBind,
) -> Option<ReArm> {
    // @FR-O-Proxy asks copy — a local that borrows nothing by its type takes a copy or a joined
    // answer at this bind; nothing is freed here.
    if !function.is_captured(v)
        || function.is_argument(v)
        || function.is_skip_free(v)
        // @FR-O-Proxy asks copy — chooses copy-vs-alias; the closure record owns what `v` named.
        || !function.tp(v).depend().is_empty()
        || rb.owned_ref
        || rb.witnessed
        || rb.buffer_kept
        || rb.s1_substituted
        || rb.rhs_reads_v
        || rb.rhs_is_new_record
        || crate::keys::captured_bind_copy_off()
    {
        return None;
    }
    let fn_nr = crate::use_analysis::callee_of(data, d_nr, value)?;
    match first_arm(data, d_nr, function, v, value) {
        FirstArm::CallCopy { d_nr } | FirstArm::NullableCallCopy { d_nr } => {
            Some(ReArm::CallCopy { d_nr, fn_nr })
        }
        FirstArm::CallJoin { d_nr, base } | FirstArm::NullableCallJoin { d_nr, base } => {
            Some(ReArm::Join { d_nr, base })
        }
        _ => None,
    }
}

/// The record a runtime JOIN bind (`OpBindOrCopy`: adopt a fresh answer, copy a borrowed one)
/// copies into, for a local of type `tp`: a heap record, or a heap enum, which the copy walks
/// the same way (the C writer's `join_bind` takes both).  `None` for every other type, and for
/// an enum under `LOFT_NO_ENUM_JOIN=1`, which deep-copies it at every bind as before.
/// The base a rebind joins on (R1): a choice's whole-variable arm ([`choice_var_arm`]), else
/// the oracle's `Join` base.
fn join_base(data: &Data, d_nr: u32, function: &Function, value: &Value, v: u16) -> Option<u16> {
    join_base_with(
        data,
        d_nr,
        function,
        value,
        v,
        !crate::keys::discharge_block_join(),
    )
}

/// The C writer's twin of [`join_base`]: keeps the discharge-block exclusion even when
/// `LOFT_DISCHARGE_BLOCK_JOIN=1` toggles the interpreter's `bind_lowering` falsifier
/// (`tests/bind_census.rs`).
pub(crate) fn join_base_c(
    data: &Data,
    d_nr: u32,
    function: &Function,
    value: &Value,
    v: u16,
) -> Option<u16> {
    join_base_with(data, d_nr, function, value, v, true)
}

fn join_base_with(
    data: &Data,
    d_nr: u32,
    function: &Function,
    value: &Value,
    v: u16,
    skip_discharge: bool,
) -> Option<u16> {
    choice_var_arm(data, d_nr, function, value, v).or_else(|| {
        if skip_discharge && block_hands_over_its_own(data, d_nr, function, value) {
            return None;
        }
        // `@FR-H-Move` — a `??` the bind took hands over a store on every path.  The buffer a call
        // in it answers (`r = ident(V { … }) ?? d`, loft#3538) is reset behind the bind, so it is
        // no base to copy from: the store it names there is the one `v` takes.
        if crate::scopes::binds_a_moved_join(function, value) {
            return None;
        }
        match crate::use_analysis::ownership_of(data, d_nr, value) {
            crate::use_analysis::Own::Join { base } => Some(base),
            _ => None,
        }
    })
}

/// `@FR-O-Move` — a block whose value is a local the block itself bound to a store of its own
/// (a discharge, `{ t = f(b); if !t { panic } t }`): the local's first bind already joined,
/// copied or adopted the call's answer, so the block hands over a store nothing else names.
/// The oracle reads through `t` to the call and answers that call's `Join`; joined again at
/// the outer bind, the copy arm could never run (the answer is never the base's store by
/// then), and the C writer, which asks the value and not the oracle, binds it as it is.  The
/// outer bind is the plain one on every writer.  Any other block, and a local whose own bind
/// keeps a view, answer `false` and keep the oracle's reading.
/// `LOFT_DISCHARGE_BLOCK_JOIN=1` joins such a block again.
fn block_hands_over_its_own(data: &Data, d_nr: u32, function: &Function, value: &Value) -> bool {
    let Value::Block(b) = value.unspan() else {
        return false;
    };
    let Some(Value::Var(w)) = b.operators.last().map(Value::unspan) else {
        return false;
    };
    b.operators.iter().any(|op| {
        matches!(op.unspan(), Value::Set(sv, e) if sv == w && matches!(
            first_arm(data, d_nr, function, *w, e),
            FirstArm::RecordCopyCall { .. }
                | FirstArm::CallRefJoin { .. }
                | FirstArm::NullableCallCopy { .. }
                | FirstArm::NullableCallJoin { .. }
                | FirstArm::OpaqueCallRef { .. }
                | FirstArm::CallJoin { .. }
                | FirstArm::CallAdopt
                | FirstArm::CallCopy { .. }
        ))
    })
}

/// `@FR-B-Copy` — the variable a CHOICE hands over whole on one of its arms
/// (`class = bound ?? Owned`, `x = if c { y } else { mk() }`) while every other arm answers a
/// store of its own or null.  Bound plainly, `v` named that variable's store beside it and the
/// two were freed apart; the choice is a join on that variable, copied where the answer is its
/// store and adopted where it is a fresh arm's.  Decided by the arms, not by the oracle's answer
/// for the whole, which reads through the variable's own definitions (an owning local first
/// bound from a parameter's view reads as that view).  `None` for anything else — a second
/// such variable, or an arm that may be a view — which keeps the lowering it had
/// (`LOFT_NO_CHOICE_VAR_JOIN=1` answers `None` always).
pub(crate) fn choice_var_arm(
    data: &Data,
    d_nr: u32,
    function: &Function,
    value: &Value,
    v: u16,
) -> Option<u16> {
    fn leaves<'a>(data: &Data, n: &'a Value, out: &mut Vec<&'a Value>) {
        match n.unspan() {
            Value::If(_, t, e) => {
                leaves(data, t, out);
                leaves(data, e, out);
            }
            Value::Block(b) if !b.operators.is_empty() => {
                // A block's value is its tail; a block that ends in a jump answers nothing.  A
                // `??` block (`ncc`) is the choice its `if` makes, followed by the frees of its
                // lifted operands, which answer nothing.
                let tail = if b.name == "ncc" && !crate::keys::ncc_choice_join_off() {
                    b.operators.iter().rev().find(|op| !is_free_call(data, op))
                } else {
                    b.operators.last()
                };
                // The tail answers the block: a nested block or choice is walked the same way.
                if let Some(last) = tail {
                    if matches!(last.unspan(), Value::If(..) | Value::Block(_)) {
                        leaves(data, last, out);
                    } else {
                        out.push(last);
                    }
                }
            }
            _ => out.push(n),
        }
    }
    fn is_free_call(data: &Data, op: &Value) -> bool {
        matches!(op.unspan(), Value::Call(f, _)
            if matches!(data.def(*f).name(), "OpFreeRef" | "OpFreeRefIfDistinct"))
    }
    if crate::keys::choice_var_join_off() || !matches!(value.unspan(), Value::If(..)) {
        return None;
    }
    // The temp of a `??` whose store the bind took holds nothing behind it (`@FR-H-Move`,
    // loft#3291): no variable to copy from.
    if crate::scopes::binds_a_moved_join(function, value) {
        return None;
    }
    let mut arms = Vec::new();
    leaves(data, value, &mut arms);
    let mut var = None;
    for arm in arms {
        match arm.unspan() {
            Value::Var(w)
                if *w != v
                    && *w < function.count()
                    && !function.is_argument(*w)
                    && function.tp(*w).base().heap_def_nr().is_some()
                    // A `??`'s temp (`__ncc_N`) owns the store its subject answered, freed
                    // where the `??` runs again and at the exit: a whole variable here too.
                    // A `?? return` chain's temp (`_ncr_N`) that took an OWNED answer is no
                    // variable to copy from: the value moves to the binding (`@FR-O-Move`),
                    // which views the temp where the temp releases it (`Scopes::lift_viewers`).
                    // Joined on, the bind deep-copied it and the copy and the temp each ran the
                    // type's `OpDrop` (loft#2552).  One that VIEWS what a projection reads keeps
                    // its deps and is copied from, as any view is.
                    // `LOFT_NO_NCR_ARM_MOVE=1` joins on it again.
                    && (!function.label(*w).starts_with("_ncr_")
                        || !function.tp(*w).depend().is_empty()
                        || crate::env_once!(std::env::var_os("LOFT_NO_NCR_ARM_MOVE").is_some()))
                    && (!function.label(*w).starts_with("__")
                        || (function.label(*w).starts_with("__ncc_")
                            && !crate::keys::ncc_choice_join_off())) =>
            {
                if var.is_some_and(|x| x != *w) {
                    return None;
                }
                var = Some(*w);
            }
            a if crate::use_analysis::holds_no_store(data, a) => {}
            // A construction's work-ref (`{ OpDatabase(__ref_N); …; __ref_N }`) or a call that
            // answers a store of its own.
            Value::Var(w) if function.label(*w).starts_with("__ref_") => {}
            a if matches!(
                crate::use_analysis::ownership_of(data, d_nr, a),
                crate::use_analysis::Own::Owned
            ) && !matches!(a.unspan(), Value::Var(_)) => {}
            _ => return None,
        }
    }
    var
}

fn join_record(tp: &Type) -> Option<u32> {
    match tp {
        Type::Reference(rec, _) => Some(*rec),
        Type::Enum(rec, true, _) if !crate::keys::enum_join_off() => Some(*rec),
        // A nullable local is joined only where its caller peeled it (`first_bind_shape`, under
        // `nullable_ret_buffer`): the nullability is the caller's question, not this one's.
        Type::Optional(_) => None,
        _ => None,
    }
}

/// Is every value function `d_nr` binds to `v` a null or a borrow of another binding
/// (`use_analysis::Own::Borrowed`)?  Then `v` never holds a store of its own.  A value of any
/// other ownership — a call's answer, a join, a mint — answers no, which only keeps a free.
fn only_null_or_borrowed(data: &Data, d_nr: u32, v: u16) -> bool {
    fn walk(data: &Data, d_nr: u32, v: u16, node: &Value, ok: &mut bool) {
        if !*ok {
            return;
        }
        if let Value::Set(var, value) = node.unspan()
            && *var == v
            && !is_null_value(data, value)
            && !matches!(
                crate::use_analysis::ownership_of(data, d_nr, value),
                crate::use_analysis::Own::Borrowed { .. }
            )
        {
            *ok = false;
            return;
        }
        node.for_each_child(&mut |c| walk(data, d_nr, v, c, ok));
    }
    let mut ok = true;
    walk(data, d_nr, v, data.body(d_nr).code(), &mut ok);
    ok
}

/// Is `value` a null — `null`, or the sentinel a reference reset writes?
fn is_null_value(data: &Data, value: &Value) -> bool {
    match value.unspan() {
        Value::Null => true,
        Value::Call(d, args) if args.is_empty() => {
            matches!(
                data.def(*d).name(),
                "OpNullRefSentinel" | "OpConvRefFromNull"
            )
        }
        _ => false,
    }
}

/// The node a value delivers: the last operator through spans, inserts and blocks.
fn delivered_tail(value: &Value) -> &Value {
    match value.unspan() {
        Value::Insert(ops) => ops.last().map_or(value, delivered_tail),
        Value::Block(bl) => bl.operators.last().map_or(value, delivered_tail),
        v => v,
    }
}

/// Does a vector local's FIRST null init (`FirstArm::VectorNull`) mint a store of its own?  Not
/// for a local that borrows (`skip_free`, which also marks a match bind's or a `??`'s view), a
/// lift temporary overwritten before it is read (`inline_ref`), a lazy buffer that mints at its
/// first use (`@FR-O-LazyBuffer`), or a view (a dep).  The one answer the interpreter's code
/// generator (`gen_set_first_vector_null`) and the store records read.
#[must_use]
pub fn vector_null_mints(function: &Function, v: u16) -> bool {
    !(function.is_skip_free(v) || function.is_inline_ref(v) || function.is_lazy_buffer(v))
        // A `vector?` local's null init is `NullableVectorNull`, which mints nothing here.
        && match function.tp(v) {
            Type::Optional(_) => false,
            Type::Vector(_, dep) => dep.is_empty(),
            _ => false,
        }
}

/// Does a keyed local's FIRST null init (`FirstArm::KeyedNull`) mint a store of its own?  Not
/// for one that borrows an outer store (`inline_ref`) or a binding overwritten by its view
/// (`is_overwritten_view`, loft#1155); a never-free keyed local that hands its store on still
/// mints (`gen_keyed_null`).
#[must_use]
pub fn keyed_null_mints(function: &Function, v: u16) -> bool {
    !(function.is_inline_ref(v) || function.is_overwritten_view(v))
}

/// Is `v = value` a MINT — a fresh, empty store for a vector local?  A null written to a vector
/// that owns its store makes one, on its first init (`vector_null_mints`) and on any later
/// write alike, as the C writer lowers it: a rebind that takes the buffer's value aside first
/// hands the callee that store (`Scopes::producer_owned_rebind`, loft#2919).  So does a lazy
/// buffer's later `Set(v, Null)`, which the scope pass places behind `OpRefIsNull(v)`
/// (`@FR-O-LazyBuffer`): its entry init wrote only the sentinel.  A borrowing or inline-ref
/// vector keeps the sentinel, and so does a `vector<T>?`, whose null is a value.  Read by the
/// interpreter's code generator (`set_var`) and the store records.
#[must_use]
pub fn vector_null_mints_at(function: &Function, v: u16, value: &Value) -> bool {
    matches!(value.unspan(), Value::Null)
        && (function.is_lazy_buffer(v) || vector_null_mints(function, v))
        && !matches!(function.tp(v), Type::Optional(_))
        && matches!(function.tp(v).base(), Type::Vector(_, dep) if dep.is_empty())
}

/// The value half of the reading-view copy (`re_arm`'s `R2d` arm, the C writer's
/// `Body::reading_view_copy`): a value that answers a VIEW on some path — another local, a
/// stored reference's record — and is not a call's answer, whose delivery is its own (bare, or
/// the tail of the insert that hands it a literal: `s = me(Bx { … })`, where a copy orphans the
/// handed store).  An owned-join `??` a bind moved answers no view (`binds_a_moved_join`).
/// `LOFT_NO_READING_VIEW_COPY=1` answers no.
#[must_use]
pub fn answers_a_view_to_copy(data: &Data, d_nr: u32, function: &Function, value: &Value) -> bool {
    !crate::keys::reading_view_copy_off()
        && !crate::scopes::binds_a_moved_join(function, value)
        && !matches!(
            delivered_tail(value).unspan(),
            Value::Var(_) | Value::Call(_, _) | Value::CallRef(_, _)
        )
        && matches!(
            crate::use_analysis::ownership_of(data, d_nr, value),
            crate::use_analysis::Own::Borrowed { .. } | crate::use_analysis::Own::Join { .. }
        )
}

/// The lowering `bind_lowering` decides for `v = value`, as a writer's trace row names it beside
/// its own arm (`lowering=R1/b2=stash join`): the first arm's name for a first bind, the
/// reassignment's arm with its displaced free otherwise.  Only a trace asks it.
#[must_use]
pub fn decided_lowering(
    data: &Data,
    d_nr: u32,
    function: &Function,
    v: u16,
    value: &Value,
    first: bool,
) -> String {
    if first {
        return first_arm(data, d_nr, function, v, value)
            .trace_name()
            .to_string();
    }
    let rb = re_bind(data, d_nr, function, v, value);
    let b2 = match rb.free {
        DisplacedFree::Stash => "stash",
        DisplacedFree::Pre { .. } => "pre",
        DisplacedFree::None => "none",
    };
    format!("{}/b2={b2}", rb.arm.trace_name())
}

/// The source line a bind trace row names for `v = value`: the value's own position where the
/// parser spanned it, else the line the writer last passed (`fallback`), so the three writers
/// name one assignment by one line even where a writer's own position stream skips a function.
#[must_use]
pub fn row_line(value: &Value, fallback: u32) -> u32 {
    value.span_pos().map_or(fallback, |p| p.line)
}

/// Is the bind trace the environment variable `env` names switched on?  A writer asks it before
/// computing what only the trace prints.
#[must_use]
pub fn trace_enabled(env: &str) -> bool {
    std::env::var_os(env).is_some_and(|p| !p.is_empty())
}

/// The lowering census (STORE_RECORDS.md § Phases, 2): one row per assignment a writer lowers,
/// `function⇥variable⇥first|re⇥L<line>⇥arm`, appended to the file the environment variable
/// `env` names (`LOFT_TRACE_BIND_C`, `LOFT_TRACE_BIND_NATIVE`; the interpreter's own is
/// `LOFT_TRACE_BIND`).  `line` is the source line of the assignment, so rows pair by site even
/// where a writer emits one assignment more than once (an unrolled loop, a guarded twin).  A
/// no-op when it is unset.  Rows from one process go to one file, in emission order.
pub fn trace_row(env: &str, function: &str, var: &str, first: bool, line: u32, arm: &str) {
    use std::io::Write as _;
    use std::sync::Mutex;
    static SINKS: Mutex<Vec<(String, crate::file_access::File)>> = Mutex::new(Vec::new());
    let Ok(path) = std::env::var(env) else {
        return;
    };
    if path.is_empty() {
        return;
    }
    let Ok(mut sinks) = SINKS.lock() else {
        return;
    };
    if !sinks.iter().any(|(e, _)| e == env)
        && let Ok(f) = crate::file_access::create(path.as_str())
    {
        sinks.push((env.to_string(), f));
    }
    if let Some((_, f)) = sinks.iter_mut().find(|(e, _)| e == env) {
        let kind = if first { "first" } else { "re" };
        let _ = writeln!(f, "{function}\t{var}\t{kind}\tL{line}\t{arm}");
    }
}
