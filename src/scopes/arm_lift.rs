// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! A value BRANCH's arm tails: each path of a branch whose value is bound gets a binding of its
//! own, so the joined binding has one ownership fact per path.

use super::Scopes;
use super::backings::{construction_work_ref, construction_work_refs};
use super::handoff::{copy_carries_drop, copy_moves_drop_from};
use super::join_rewrite::branch_tail_vars;
use super::phase::hidden_return_buffer_var;
use crate::data::{Block, Data, Deps, Type, Value, v_set};
use crate::variables::Function;

/// Is `v` the temp a null DISCHARGE hoists its SUBJECT into?
///
/// `e ?? d` and `e ?? return` bind a non-trivial subject to a temp of their own and hand that
/// temp back from the tail `if`'s present arm, so it is the subject's value wearing a compiler
/// name.  Two questions read it — what the join BORROWS on that path
/// ([`Scopes::lift_arm_tails_into`]), and whether that arm needs a store of its own
/// ([`Scopes::arm_bind`]) — and one home keeps them from drifting apart.
pub(super) fn is_discharge_hoist(function: &Function, v: u16) -> bool {
    crate::variables::is_discharge_hoist_name(function.label(v))
}

/// The call a `join-arm-owner` block binds — `{ buf = call; buf }`, exactly as
/// `Parser::materialise_owned_call` builds it — or `None` for any other contents, which are then
/// not written out.
fn owner_block_call(bl: &Block) -> Option<&Value> {
    let [set, tail] = bl.operators.as_slice() else {
        return None;
    };
    match (set.unspan(), tail.unspan()) {
        (Value::Set(buf, call), Value::Var(t)) if buf == t => Some(call),
        _ => None,
    }
}

/// Is `bl` the construction of a record: a struct literal, a tuple literal written into a record
/// of its own, or a variant without fields (`Z`)?
fn constructs(bl: &Block) -> bool {
    bl.name == "Object"
        || bl.name == "synthetic_tuple_return"
            && !crate::env_once!(std::env::var_os("LOFT_NO_TUPLE_LITERAL_SINK").is_some())
        || bl.name == "EnumUnitLit"
            && !crate::env_once!(std::env::var_os("LOFT_NO_UNIT_VARIANT_SINK").is_some())
}

/// The value a branch arm copies into a buffer of its own for the value form
/// (`Parser::materialize_view_value`: `if <X is null> null else { copy X into w; w }`), or `None`
/// where `arm` is not that copy.  Written out, the arm binds the value itself, and that bind copies
/// (`@FR-B-Copy`).  An arm that is a call which may hand back its argument is held first
/// (`Parser::lift_borrowing_call_value`), and its value is the call.
pub(super) fn copied_arm_value<'a>(arm: &'a Value, data: &Data) -> Option<&'a Value> {
    if crate::env_once!(std::env::var_os("LOFT_NO_COPIED_ARM_SINK").is_some()) {
        return None;
    }
    match arm.unspan() {
        Value::Insert(ops) => match ops.as_slice() {
            [held, copy] => match (held.unspan(), copied_arm_value(copy, data)?.unspan()) {
                (Value::Set(h, call), Value::Var(x)) if h == x => Some(call),
                _ => None,
            },
            _ => None,
        },
        Value::If(test, none, copy) => {
            let Value::Block(bl) = copy.unspan() else {
                return None;
            };
            if bl.name != "materialized_view_return" {
                return None;
            }
            match (test.unspan(), none.unspan()) {
                (Value::Call(t, args), Value::Call(n, _))
                    if data.def(*t).name() == "OpRefIsNull"
                        && data.def(*n).name() == "OpNullRefSentinel" =>
                {
                    args.first()
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Adds to `out` the calls that the arms of the branch `made` bind themselves once it is written
/// out per arm ([`copied_arm_value`]): a temp holding the branch then has what such a call hands
/// back, not the copy.
pub(super) fn copied_arm_calls<'a>(made: &'a Value, data: &Data, out: &mut Vec<&'a Value>) {
    if let Some(call) = copied_arm_value(made, data) {
        if matches!(call.unspan(), Value::Call(..)) {
            out.push(call.unspan());
        }
        return;
    }
    match made.unspan() {
        Value::If(_, t, f) => {
            copied_arm_calls(t, data, out);
            copied_arm_calls(f, data, out);
        }
        Value::Block(b) => {
            if let Some(last) = b.operators.last() {
                copied_arm_calls(last, data, out);
            }
        }
        Value::Insert(ops) => {
            if let Some(last) = ops.last() {
                copied_arm_calls(last, data, out);
            }
        }
        _ => {}
    }
}

/// What a value-branch arm tail is rewritten into ([`Scopes::arm_bind`]).
enum ArmBind {
    /// `{ __lift_N = <tail>; __lift_N }` — a temp of this type, bound by the single-bind
    /// lowering of the tail (adopt, copy, or `OpBindOrCopy`, whichever that bind does).
    Bind(Type),
    /// `{ OpReplaceVector(__lift_N, <var>, elem); __lift_N }` — a function-scoped vector
    /// buffer refilled from the variable, the copy `@FR-B-Copy` asks of a plain bind.
    CopyVector { tp: Type, elem: i32 },
}

/// Does `node` mention variable `v` outside the binds of the temps in `lifted` — i.e. is `v`
/// still read by an arm that was NOT copied into one of them?
fn mentions_var_outside(node: &Value, v: u16, lifted: &[u16]) -> bool {
    match node.unspan() {
        Value::Set(t, _) if lifted.contains(t) => return false,
        Value::Call(_, args) if matches!(args.first().map(Value::unspan), Some(Value::Var(t)) if lifted.contains(t)) =>
        {
            return false;
        }
        Value::Var(x) if *x == v => return true,
        _ => {}
    }
    let mut found = false;
    node.for_each_child(&mut |c| {
        if !found && mentions_var_outside(c, v, lifted) {
            found = true;
        }
    });
    found
}

/// `LOFT_NO_CALL_ARM_HOLDERS=1` (BOTH_BACKEND_SWITCHES.md): a joined binding keeps owning
/// what its CALL arms' temps own — the re-free the store records must then report.
fn call_arm_holders_off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var("LOFT_NO_CALL_ARM_HOLDERS").is_ok_and(|v| v != "0"))
}

/// `@FR-L-CapOwn` — a captured binding whose arm holds a copy of a place does not view the container
/// (loft#3016): with a parameter among its deps the closure's record would borrow the copy, which
/// the frame releases.  Takes out of `deps` each source of `copied` and each of `left` that no arm of
/// `node` answers from; read off the arms' own tails, as a `??` tests its hoist whichever arm ran.
fn drop_unread(node: &Value, copied: &[(u16, u16)], left: &[u16], deps: &mut Vec<u16>) {
    let mut tails: Vec<&Value> = Vec::new();
    super::witness::value_tails(node, &mut tails);
    let gone = |d: u16| left.contains(&d) || copied.iter().any(|&(src, _)| src == d);
    deps.retain(|d| !gone(*d) || tails.iter().any(|t| t.reads_var(*d)));
}

/// `@FR-B-RefType-Return` — does the block `value` end in a call that answers a place
/// (`b = { f(n.es) }`)?  It is bound as the call alone is, in a temp of its own.
fn block_answers_a_place(data: &Data, function: &Function, value: &Value) -> bool {
    let mut tail = match value.unspan() {
        Value::Block(bl) => bl.operators.last(),
        _ => None,
    };
    while let Some(Value::Insert(ops)) = tail.map(Value::unspan) {
        tail = ops.last();
    }
    tail.is_some_and(|t| super::places::answers_a_place(data, function, t))
}

/// Does `tail` read a place inside another value: a projection, or a tuple's member?
fn names_a_member(data: &Data, tail: &Value) -> bool {
    match tail {
        Value::TupleGet(..) => true,
        Value::Call(d, _) => crate::use_analysis::is_projection_op(data, *d),
        _ => false,
    }
}

/// `@FR-O-Complete` — an arm that is `null` is a VALUE of the branch, not the reset of a temporary
/// that was released (`bind_lowering::re_bind`, `null_reset_of_temp`).  So where the branch is
/// written out per arm into the temporary `ov`, that arm releases what an earlier pass of the loop
/// left in it: `for i in 0..n { h = H { f: if i == 1 { null } else { mk(i) } }; }`.
/// `LOFT_NO_NULL_ARM_RELEASE=1` leaves it.
pub(super) fn release_ahead_of_null_arms(
    sunk: &mut Value,
    ov: u16,
    function: &Function,
    data: &Data,
) {
    fn walk(sunk: &mut Value, ov: u16, data: &Data) {
        let is_null = |rhs: &Value| match rhs.unspan() {
            Value::Null => true,
            Value::Call(d, args) => args.is_empty() && data.def(*d).name() == "OpNullRefSentinel",
            _ => false,
        };
        match sunk {
            Value::Span(b) => walk(&mut b.1, ov, data),
            Value::If(_, t, f) => {
                walk(t, ov, data);
                walk(f, ov, data);
            }
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last_mut() {
                    walk(last, ov, data);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    walk(last, ov, data);
                }
            }
            Value::Set(x, rhs) if *x == ov && is_null(rhs) => {
                let reset = std::mem::replace(sunk, Value::Null);
                *sunk = Value::Insert(vec![super::call("OpFreeRef", ov, data), reset]);
            }
            _ => {}
        }
    }
    // @FR-O-Proxy asks free — a temporary that views a place releases nothing here.
    if function.is_compiler_generated(ov)
        && function.proxy_says_owned(ov)
        && !crate::keys::null_arm_leaves_temp()
    {
        walk(sunk, ov, data);
    }
}

/// The local the place `tail` reads is in; `None` where it reads no place of one local.
fn projected_root(data: &Data, tail: &Value) -> Option<u16> {
    match tail.unspan() {
        Value::TupleGet(t, _) => Some(*t),
        Value::Call(d, _) if crate::use_analysis::is_projection_op(data, *d) => {
            super::scan_set::base_container_var(tail, data)
        }
        _ => None,
    }
}

impl Scopes<'_> {
    /// `OpReplaceKeyed(<branch>, r, tp)` with per-arm temps lifted out of `<branch>`, or
    /// `None` where the value is not that op, its branch has no qualifying arm, or it was
    /// rewritten already (the arms then end in `Insert`s whose tails are temps, not calls).
    pub(super) fn rewrite_keyed_replace_branch(
        &mut self,
        val: &Value,
        function: &mut Function,
        data: &Data,
    ) -> Option<Value> {
        let Value::Call(d, args) = val.unspan() else {
            return None;
        };
        if data.def(*d).name() != "OpReplaceKeyed" || args.len() < 2 {
            return None;
        }
        let Value::Var(target) = args[1].unspan() else {
            return None;
        };
        if !Self::is_value_branch(&args[0])
            || !self.arm_tails_need_binding(&args[0], *target, data, function)
        {
            return None;
        }
        let home = self.var_scope.get(target).copied().unwrap_or(self.scope);
        let mut branch = args[0].clone();
        let _ = self.lift_join_arm_tails(&mut branch, home, *target, function, data);
        let mut new_args = args.clone();
        new_args[0] = branch;
        let call = Value::Call(*d, new_args);
        Some(match val {
            Value::Span(b) => Value::Span(Box::new((b.0, call))),
            _ => call,
        })
    }

    /// How many loops enclose scope `home` — the loop depth a binding declared THERE sees,
    /// as opposed to the depth at the current position.  `self.loops` holds the scope ids of
    /// the loops entered so far and `self.stack` the enclosing scopes outer-to-inner, so the
    /// loops that enclose `home` are those at or before it on that stack.
    pub(super) fn loop_depth_at(&self, home: u16) -> usize {
        if home == self.scope {
            return self.loops.len();
        }
        match self.stack.iter().position(|&sc| sc == home) {
            Some(idx) => self
                .loops
                .iter()
                .filter(|&&l| l == home || self.stack[..idx].contains(&l))
                .count(),
            None => self.loops.len(),
        }
    }

    /// Is this RHS a BRANCH — an `if` expression, or a `match` lowered to a value block whose
    /// tail is the `if` chain?  Only a branch is rewritten: a bare call is the bound spelling
    /// already, and rewriting it into a bound temp would scan the same shape forever.
    /// The statement form of `Set(v, <value branch>)`: every arm tail `t` becomes `Set(ov, t)`
    /// and the arms stop yielding a value — or `None` where an arm tail is not one a plain
    /// bind can take as it is: the binding itself, a compiler temp (a `??` hoist, a lift, a
    /// literal's work-ref), or a shape this cannot read.  `ov` is the ORIGINAL id, so each
    /// sunk `Set` takes the same scope mapping the value form would have.
    ///
    /// An arm that is not a block of its own — a bare tail, or an `Insert` as the `??` and scalar
    /// `match` lowerings write it — is given one.  A sunk `Set` can take a snapshot of the record
    /// it displaces, and that temp is registered at the scope the `Set` runs in and released at
    /// that scope's exit.  Without a block that scope is the ENCLOSING one, whose exit also runs on
    /// the paths where this arm, and the temp's declaration with it, never ran.
    ///
    /// `beside_any` also writes out a call arm's owner block beside a PROJECTION arm.  The scan
    /// declines that shape — the analyses before it read the value form, so the written-out
    /// projection would lack the view facts its own assignment gets — and the rewrite ahead of a
    /// rescan accepts it (`rewrite_written_out`), because there those analyses run afterwards.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(super) fn sink_set_into_arms(
        v: u16,
        ov: u16,
        value: &Value,
        function: &Function,
        data: &Data,
        beside_any: bool,
    ) -> Option<Value> {
        // The chain's own block is a UNIT as an ARM (see `sinkable`), so as the VALUE being
        // bound it is not a branch to sink into: `b = e ?? d` is already the statement a sunk
        // arm would write, and sinking it would rebuild the same `Set` around it forever.
        if matches!(value.unspan(), Value::Block(bl) if bl.name == "ncc") {
            return None;
        }
        fn sinkable(tail: &Value, v: u16, ov: u16, function: &Function, data: &Data) -> bool {
            match tail.unspan() {
                _ if copied_arm_value(tail, data).is_some() => true,
                // The binding itself: written out, that arm is `v = v`, the identity (#330).
                Value::Var(x) if *x == v || *x == ov => true,
                Value::Var(x) => {
                    (*x as usize) < function.count() as usize && !function.is_compiler_generated(*x)
                }
                Value::Null | Value::Call(_, _) | Value::CallRef(_, _) => true,
                // An arm that leaves hands the binding nothing (`match x { 3 => continue, … }`).
                Value::Return(_) | Value::Break(_) | Value::Continue(_) => true,
                Value::If(_, t, f) => {
                    sinkable(t, v, ov, function, data) && sinkable(f, v, ov, function, data)
                }
                // A call arm the parser gave an owner so the VALUE form's join had one; written
                // out, the arm binds that call itself.
                Value::Block(bl) if bl.name == crate::parser::Parser::JOIN_ARM_OWNER => {
                    owner_block_call(bl).is_some()
                }
                // A literal's construction, which ends in the work-ref holding the finished
                // record.  Written out, the arm binds that construction whole and the binding
                // adopts the record, as a single bind of the literal does
                // (`construction_work_refs`).
                Value::Block(bl) if constructs(bl) => {
                    construction_work_ref(tail, function).is_some()
                }
                // loft#1612 — a `??` chain's own block, sunk as a UNIT.  Its tail is the
                // hoisted `__ncc_N` temp, which is compiler-generated and so not a tail a
                // plain bind may take; the BLOCK is, and written out the arm binds the join
                // exactly as a statement of its own would (`b = e ?? d`).  Left unsinkable it
                // declines the WHOLE sink, and then a chosen VARIABLE arm beside it records no
                // hand-off: `b = x ?? (c() ?? d())` released `x`'s record from `b` AND from
                // `x`, the second release on freed memory — `@FR-H-Move`, and a double release
                // only a type with an `OpDrop` hook can witness.
                //
                // Only where every arm of that chain is OWNED, which is the question
                // `ncc_arms_are_all_owned` already asks for `inline_struct_return`: an arm
                // that VIEWS a place the program can still reach owes the destination a COPY
                // (`@FR-B-Copy`), and a written-out `Set` binds what it is given — the copy is
                // the parser's to emit and it is not there to emit one here.  Without the
                // clause `x: H = if k > 0 { s.h ?? b } else { mk(3) }` aliased `b`, which
                // `ownership_drop_gate`'s copy census names.
                Value::Block(bl) if bl.name == "ncc" => {
                    !crate::keys::no_chain_arm_sink() && Scopes::ncc_arms_are_all_owned(bl, data)
                }
                Value::Block(bl) if !matches!(bl.result, Type::Void | Type::Null) => bl
                    .operators
                    .last()
                    .is_some_and(|l| sinkable(l, v, ov, function, data)),
                Value::Insert(ops) => ops
                    .last()
                    .is_some_and(|l| sinkable(l, v, ov, function, data)),
                _ => false,
            }
        }
        // A nested `if` is not wrapped: its own arms are, when `sink` reaches them.
        fn block_arm(arm: &mut Value) {
            if matches!(arm.unspan(), Value::Block(_) | Value::If(_, _, _)) {
                return;
            }
            let inner = std::mem::replace(arm, Value::Null);
            *arm = Value::Block(Box::new(Block {
                name: "sunk arm",
                operators: vec![inner],
                result: Type::Void,
                scope: 0,
                var_size: 0,
            }));
        }
        // An owner block is written out only beside LOCAL arms and `null`.  Beside a projection,
        // or a call answering a view (which the parser leaves unowned), that arm is a `(B-View)`
        // view, and written out it would lose the dep that keeps it one.  Asked only of a value
        // `sinkable` accepted, so every block on a tail path is already a value block.
        fn owners_beside_locals_only(node: &Value) -> bool {
            fn walk(n: &Value, owner: &mut bool, other: &mut bool) {
                match n.unspan() {
                    Value::Var(_)
                    | Value::Null
                    | Value::Return(_)
                    | Value::Break(_)
                    | Value::Continue(_) => {}
                    Value::If(_, t, f) => {
                        walk(t, owner, other);
                        walk(f, owner, other);
                    }
                    Value::Block(bl) if bl.name == crate::parser::Parser::JOIN_ARM_OWNER => {
                        *owner = true;
                    }
                    Value::Block(bl) => {
                        if let Some(last) = bl.operators.last() {
                            walk(last, owner, other);
                        }
                    }
                    Value::Insert(ops) => {
                        if let Some(last) = ops.last() {
                            walk(last, owner, other);
                        }
                    }
                    _ => *other = true,
                }
            }
            let (mut owner, mut other) = (false, false);
            walk(node, &mut owner, &mut other);
            !owner || !other
        }
        fn sink(node: &mut Value, v: u16, ov: u16, data: &Data) {
            let whole = copied_arm_value(node, data).cloned();
            // An arm that hands back the binding itself keeps the value it already holds: it
            // moves nothing, displaces nothing and releases nothing (`@FR-H-Move`).  So does one
            // that would copy the binding for the value form (`v = { v = mk(2); v }`).
            if let Value::Var(x) = whole.as_ref().unwrap_or(node).unspan()
                && (*x == v || *x == ov)
            {
                *node = Value::Insert(Vec::new());
                return;
            }
            if let Some(whole) = whole {
                *node = Value::Set(ov, Box::new(whole));
                return;
            }
            if let Value::Block(bl) = node
                && bl.name == crate::parser::Parser::JOIN_ARM_OWNER
                && let Some(call) = owner_block_call(bl).cloned()
            {
                *node = Value::Set(ov, Box::new(call));
                return;
            }
            if let Value::Block(bl) = node
                && constructs(bl)
            {
                let construction = std::mem::replace(node, Value::Null);
                *node = Value::Set(ov, Box::new(construction));
                return;
            }
            // A `??` chain's block is the arm's VALUE, bound whole (loft#1612): descending
            // into it would bind its `__ncc_N` temp, which is the view the chain hands back
            // and not a value a bind may adopt.
            if let Value::Block(bl) = node
                && bl.name == "ncc"
            {
                let chain = std::mem::replace(node, Value::Null);
                *node = Value::Set(ov, Box::new(chain));
                return;
            }
            match node {
                Value::Return(_) | Value::Break(_) | Value::Continue(_) => {}
                Value::Span(b) => sink(&mut b.1, v, ov, data),
                Value::If(_, t, f) => {
                    sink(t, v, ov, data);
                    sink(f, v, ov, data);
                    block_arm(t);
                    block_arm(f);
                }
                Value::Block(bl) => {
                    if let Some(last) = bl.operators.last_mut() {
                        sink(last, v, ov, data);
                    }
                    bl.result = Type::Void;
                }
                Value::Insert(ops) => {
                    if let Some(last) = ops.last_mut() {
                        sink(last, v, ov, data);
                    }
                }
                tail => {
                    let t = std::mem::replace(tail, Value::Null);
                    *tail = Value::Set(ov, Box::new(t));
                }
            }
        }
        // A construction is an ARM, never the branch: written out on its own it would be the
        // bind it already is, and the scan would write it out again forever.
        if matches!(value.unspan(), Value::Block(bl) if constructs(bl))
            || !sinkable(value, v, ov, function, data)
            || (!beside_any && !owners_beside_locals_only(value))
        {
            return None;
        }
        let mut out = value.clone();
        sink(&mut out, v, ov, data);
        Some(out)
    }

    /// Is this value produced by a BRANCH — one whose paths may each need a binding of their
    /// own ([`Self::lift_join_arm_tails`])?
    ///
    /// A value block counts through its TAIL, and the tail is not always an `if`.  A
    /// `?? return` discharge leaves the absent path by an early return, so what remains is a
    /// statement `if` that diverges and then a bare `Var` naming the temp the block hoisted its
    /// subject into — one surviving arm, spelled without a join.  Read as "not a branch" that
    /// arm never reached [`Self::arm_bind`], so a discharged projection kept aliasing a
    /// container across a `remove` that renumbered it while the `??`-with-default spelling of
    /// the very same read materialised.  One arm is still a path.
    ///
    /// Only a tail naming a local the block ITSELF bound qualifies, never an arbitrary
    /// variable: the value has to be one computed here for a per-path binding to mean anything.
    /// Does the bind of `v` to `value` give its arms temps of their own
    /// ([`Self::lift_join_arm_tails`])?  Read with `first_set` as the bind leaves it.
    pub(super) fn lifts_arm_tails(
        &mut self,
        value: &Value,
        v: u16,
        function: &Function,
        data: &Data,
    ) -> bool {
        // A RECORD only: a collection tail is lifted through `OpReplaceVector`, which reads an
        // absent vector as empty (`[for z in v { z }]` over a `vector<integer>?` element).
        let local_tail = if let Value::Block(bl) = value.unspan()
            && matches!(bl.operators.last().map(Value::unspan), Some(Value::Var(_)))
        {
            bl.result.base().heap_def_nr().is_some()
        } else {
            false
        };
        // A write PLACE is the record the write lands in (`@FR-E-Asgn-Compound`, step 5: the
        // write goes through the SAME temp): its arms are never lifted into copies.  Lifted, the
        // `!` unwrap's whole-local arm (`u!.key -= 1` binds `__place_N = { test; u }`) was
        // copied, and the write landed in the copy.
        !function.is_place_temp(v)
            && (Self::is_value_branch(value)
                || local_tail
                || self.views_to_materialise.contains_key(&v)
                    && block_answers_a_place(data, function, value)
                || self.witnessed_copy(value, v, function, data))
            && self.arm_tails_need_binding(value, v, data, function)
    }

    /// `@FR-B-Copy` — a plain read of a place that has to be a copy, into a record local whose
    /// stores a witness releases (one that another bind gives a value branch).  Such a local
    /// never owns by itself, so the emitters store the read as the view it is: the copy is made
    /// in a temp, as an arm's is.  Only a read the emitters copy into it: any other the temp would
    /// name as a view, and release.  Not into a captured local the emitters copy into already:
    /// its store goes with the closure.
    pub(super) fn witnessed_copy(
        &self,
        value: &Value,
        v: u16,
        function: &Function,
        data: &Data,
    ) -> bool {
        self.views_to_materialise.contains_key(&v)
            && function.owner_witness(v).is_some()
            && !function.copies_captured_projection(v)
            && function.tp(v).base().heap_def_nr().is_some()
            && matches!(value.unspan(), Value::Call(d, _)
                if crate::use_analysis::is_projection_op(data, *d))
            && crate::use_analysis::is_copyable_projection(data, value)
            && !crate::env_once!(std::env::var_os("LOFT_NO_WITNESSED_COPY").is_some())
    }

    /// `@FR-O-Complete`, `@FR-H-Free` — the arm lifts of each rebind in loop `lp` of a binding
    /// live on entry, made BEFORE the body is scanned.  Such a lift is homed where the binding
    /// lives, outside the loop, so it holds the last pass's store at every exit of the next
    /// pass; the scan places each exit's frees as it reaches it, so a lift made at its bind is
    /// missing from every exit ahead of that bind, and an early `return` there leaked the
    /// store the lift held.  Made here, the lift is in every exit's sweep (null before its
    /// first bind), and [`Self::lift_arm_tails_into`] takes it ([`Self::take_pre_lift`]).
    /// `LOFT_NO_LOOP_PRE_LIFT=1` makes each lift at its bind.
    pub(super) fn pre_make_loop_arm_lifts(
        &mut self,
        lp: &crate::data::Block,
        function: &mut Function,
        data: &Data,
    ) {
        if crate::env_once!(std::env::var_os("LOFT_NO_LOOP_PRE_LIFT").is_some()) {
            return;
        }
        for op in &lp.operators {
            self.walk_pre_lift(op, function, data);
        }
    }

    /// Homes the text local a value block hands out at the function's body scope, its init at
    /// the root.
    pub(super) fn home_text_tail(&mut self, orig: u16, function: &Function) {
        let v = *self.var_mapping.get(&orig).unwrap_or(&orig);
        if !self.var_scope.contains_key(&v)
            && !function.is_argument(v)
            && !function.is_skip_free(v)
            && matches!(function.tp(v).base(), Type::Text(_))
            && !self.lift_texts.contains(&v)
        {
            self.var_scope.insert(v, 1);
            self.var_order.push(v);
            self.lift_texts.push(v);
        }
    }

    /// `@FR-H-Free` — the text locals the value blocks of loop `lp` hand out, homed BEFORE the
    /// body is scanned.  The scan places each exit's frees as it reaches it, so a home made at
    /// its block was missing from every `return` ahead of that block, and the text of the last
    /// pass was left behind.  Only where the body returns.  `LOFT_NO_LOOP_TEXT_HOME=1` homes
    /// each at its block.
    pub(super) fn pre_home_loop_text_tails(
        &mut self,
        lp: &crate::data::Block,
        function: &Function,
    ) {
        if !lp.operators.iter().any(holds_return)
            || crate::env_once!(std::env::var_os("LOFT_NO_LOOP_TEXT_HOME").is_some())
        {
            return;
        }
        let mut bound = Vec::new();
        for op in &lp.operators {
            self.walk_text_homes(op, &mut bound, function);
        }
    }

    /// (`bound`: what the walk met a bind of already, in the scan's order; a local bound ahead
    /// of its block is that scope's own.)
    fn walk_text_homes(&mut self, node: &Value, bound: &mut Vec<u16>, function: &Function) {
        if let Value::Block(bl) = node.unspan()
            && matches!(bl.result.base(), Type::Text(_))
            && let Some(last) = bl.operators.last()
        {
            let mut tails = Vec::new();
            super::scan::tail_vars_through_arms(last, &mut tails);
            for t in tails {
                if !bound.contains(&t) {
                    self.home_text_tail(t, function);
                }
            }
        }
        node.for_each_child(&mut |child| self.walk_text_homes(child, bound, function));
        if let Value::Set(v, _) = node.unspan()
            && !bound.contains(v)
        {
            bound.push(*v);
        }
    }

    /// `@FR-O-Borrow` — a `match` that hands out a view of its subject (`f(match g(x) { A { v } =>
    /// v, … })`) keeps the subject for whoever reads the view: homed here, at the scope around
    /// the block, it is released at that scope's end.  Left in the block, it was released before
    /// the call, the literal or the append read the view.  A bind makes the same home itself
    /// (`scan_set`'s reserved deps).  Answers what it homed, for the null in front of the block.
    /// `LOFT_NO_MATCH_SUBJECT_HOME=1` leaves the subject in the block.
    ///
    /// (Only a subject bound from a call: whether that bind copies is decided as the block is
    /// scanned, and any other subject is a view of what is bound outside.)
    pub(super) fn home_match_subjects(
        &mut self,
        bl: &crate::data::Block,
        function: &Function,
        data: &Data,
    ) -> Vec<u16> {
        fn called(node: &Value, function: &Function, data: &Data, out: &mut Vec<u16>) {
            if let Value::Set(v, rhs) = node.unspan()
                && match rhs.unspan() {
                    Value::Call(d, _) => !data.def(*d).name().starts_with("Op"),
                    Value::CallRef(_, _) => true,
                    _ => false,
                }
                && function.label(*v).starts_with("_match_subj")
            {
                out.push(*v);
            }
            out.extend(super::unnamed_vectors::list_holder(node, function, data));
            node.for_each_child(&mut |child| called(child, function, data, out));
        }
        let mut homed = Vec::new();
        if !is_heap(&bl.result)
            || crate::env_once!(std::env::var_os("LOFT_NO_MATCH_SUBJECT_HOME").is_some())
        {
            return homed;
        }
        let mut subjects = Vec::new();
        for op in &bl.operators {
            called(op, function, data, &mut subjects);
        }
        if subjects.is_empty() {
            return homed;
        }
        let mut pending: Vec<u16> = bl.result.depend().clone();
        let mut seen: Vec<u16> = Vec::new();
        while let Some(d) = pending.pop() {
            let v = *self.var_mapping.get(&d).unwrap_or(&d);
            if v >= function.count() || seen.contains(&v) {
                continue;
            }
            seen.push(v);
            if subjects.contains(&d)
                && is_heap(function.tp(v))
                && !self.var_scope.contains_key(&v)
                && !function.is_skip_free(v)
            {
                self.var_scope.insert(v, self.scope);
                self.var_order.push(v);
                // (A path that skips the block still reaches the release.)
                if self.cond_in_scope {
                    self.entry_inits.push(v);
                }
                homed.push(v);
            }
            pending.extend(function.tp(v).depend());
        }
        homed
    }

    fn walk_pre_lift(&mut self, node: &Value, function: &mut Function, data: &Data) {
        if let Value::Set(ov, rhs) = node.unspan() {
            let v = *self.var_mapping.get(ov).unwrap_or(ov);
            if let Some(&home) = self.var_scope.get(&v)
                && (home == self.scope || self.stack.contains(&home))
            {
                let saved = std::mem::replace(&mut self.first_set, u16::MAX);
                let mut tps = Vec::new();
                if self.lifts_arm_tails(rhs, v, function, data) {
                    self.arm_bind_types(rhs, v, function, data, &mut tps);
                }
                self.first_set = saved;
                for tp in tps {
                    let t = self.alloc_lift_var(function, &tp);
                    self.var_scope.insert(t, home);
                    self.lift_decl_depth.insert(t, self.loop_depth_at(home));
                    self.pre_lifts.entry(v).or_default().push_back(t);
                }
            }
        }
        node.for_each_child(&mut |child| self.walk_pre_lift(child, function, data));
    }

    /// The types of the temps [`Self::lift_arm_tails_into`] binds the arms of `node` to, in its
    /// order: the arms [`Self::arm_bind`] answers `Bind` for.
    fn arm_bind_types(
        &mut self,
        node: &Value,
        bound: u16,
        function: &Function,
        data: &Data,
        out: &mut Vec<Type>,
    ) {
        match node {
            Value::Span(b) => self.arm_bind_types(&b.1, bound, function, data, out),
            Value::If(_, t, f) => {
                self.arm_bind_types(t, bound, function, data, out);
                self.arm_bind_types(f, bound, function, data, out);
            }
            Value::Block(bl) if !matches!(bl.result.base(), Type::Void | Type::Null) => {
                if let Some(last) = bl.operators.last() {
                    self.arm_bind_types(last, bound, function, data, out);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last() {
                    self.arm_bind_types(last, bound, function, data, out);
                }
            }
            Value::CallRef(..) | Value::Call(..) | Value::Var(_) | Value::TupleGet(..) => {
                if let Some(ArmBind::Bind(tp)) =
                    self.arm_bind(node, bound, data, function, &mut false)
                {
                    out.push(tp);
                }
            }
            _ => {}
        }
    }

    /// The temp the loop's pre-pass made for the next arm of `bound` that binds one of type
    /// `tp` ([`Self::pre_make_loop_arm_lifts`]); `None` where it made none.
    fn take_pre_lift(&mut self, bound: u16, tp: &Type, function: &Function) -> Option<u16> {
        let queue = self.pre_lifts.get_mut(&bound)?;
        if queue.front().is_some_and(|&t| function.tp(t) == tp) {
            queue.pop_front()
        } else {
            None
        }
    }

    pub(super) fn is_value_branch(node: &Value) -> bool {
        match node.unspan() {
            Value::If(_, _, _) => true,
            Value::Block(bl) if !matches!(bl.result, Type::Void | Type::Null) => {
                let tail = bl.operators.last();
                tail.is_some_and(Self::is_value_branch)
                    || matches!(tail.map(Value::unspan), Some(Value::Var(x))
                        if bl.operators.iter().any(|o|
                            matches!(o.unspan(), Value::Set(s, _) if s == x)))
            }
            _ => false,
        }
    }

    /// Does any arm of this value-yielding branch end in a tail that gets a binding of its
    /// own ([`Self::arm_bind`])?  The read-only twin of [`Self::lift_join_arm_tails`], so the
    /// RHS is cloned only when something in it will be rewritten.  A value branch is seen
    /// through its wrappers: a `Span`, a value `Block` (a plain arm, or a `scalar_match`
    /// behind its subject binding) and an `Insert` all yield their LAST operator.
    pub(super) fn arm_tails_need_binding(
        &mut self,
        node: &Value,
        bound: u16,
        data: &Data,
        function: &Function,
    ) -> bool {
        match node.unspan() {
            Value::If(_, t, f) => {
                self.arm_tails_need_binding(t, bound, data, function)
                    || self.arm_tails_need_binding(f, bound, data, function)
            }
            Value::Block(bl) if !matches!(bl.result, Type::Void | Type::Null) => bl
                .operators
                .last()
                .is_some_and(|l| self.arm_tails_need_binding(l, bound, data, function)),
            Value::Insert(ops) => ops
                .last()
                .is_some_and(|l| self.arm_tails_need_binding(l, bound, data, function)),
            Value::CallRef(..) | Value::Call(..) | Value::Var(_) | Value::TupleGet(..) => self
                .arm_bind(node, bound, data, function, &mut false)
                .is_some(),
            _ => false,
        }
    }

    /// Each `__lift_N = a` is a whole-value copy the collector never saw when it first ran
    /// (the lift is built after it), so the drop moves here by the same rule — and PER PATH
    /// by construction, since these temps are one per arm.  Recording the temps is what lets
    /// the collector reach the same answer when it meets these copies later, from inside the
    /// arm.
    ///
    /// `@FR-H-Move` / `@FR-H-Drop` (loft#1617) — the lift holds the STRUCTURE on the path
    /// that copied, so the lift is what releases it and the source is what stops.  The
    /// copy is a move of a value this frame owns, and the hook belongs to the record the
    /// new owner holds; stopping the LIFT instead left the hook on the source's record,
    /// which the binding that views the lift has since written (`x.id = 7` read back as the
    /// source's old value in the hook).  The count was right either way, which is why only
    /// a cell that separates the two records sees it.  Per path, because the arm may not
    /// run: the flag is `false` where it did not, and there the source still owes its
    /// release.  Off a PARAMETER the copy stops itself, as before — the caller owns that
    /// record, so neither the lift nor a flag may release it (`@FR-H-Drop`'s closing
    /// clause).
    fn move_lifted_drops(&mut self, copied: &[(u16, u16)], function: &mut Function, data: &Data) {
        for &(src, tmp) in copied {
            self.arm_lift_temps.insert(tmp);
            let Some(stopped) = copy_moves_drop_from(function, data, tmp, src, true) else {
                continue;
            };
            // A source that OUTLIVES the loop keeps its release: the lift is per ITERATION, so
            // running the hook there releases one record once a pass — `(H-Spent)`, the same
            // reason the per-arm write-out declines such a branch
            // ([`Self::source_outlives_loop`]).
            if stopped == src && !self.source_outlives_loop(src, function) {
                self.per_path_pairs.insert((tmp, src));
                self.mint_handoff_flag(function, src);
            } else {
                self.drop_transferred.insert(tmp);
            }
        }
    }

    /// `@FR-O-Complete` — give each path of a value branch its own binding.  Every arm tail
    /// [`Self::arm_bind`] answers for is rewritten into the BOUND spelling on a `__lift_N`
    /// temp — `{ __lift_N = <tail>; __lift_N }`, or a refill of a vector buffer — declared at
    /// `home`, the scope the joined binding lives in, so it outlives the arm and dies with the
    /// binding that borrows it.  The joined binding `bound` then borrows the temps: its dep
    /// list is rewritten to name them in place of the variables the arms copied, so the fact
    /// it carries is true on every path (a variable another arm still views stays).
    pub(super) fn lift_join_arm_tails(
        &mut self,
        node: &mut Value,
        home: u16,
        bound: u16,
        function: &mut Function,
        data: &Data,
    ) -> bool {
        let mut copied: Vec<(u16, u16)> = Vec::new();
        let mut viewed: Vec<u16> = Vec::new();
        // The temps a CALL arm's answer was bound to: held per path like a copied arm's,
        // so the joined binding borrows them as well (`@FR-O-Buffer`: one owner per store).
        let mut called: Vec<u16> = Vec::new();
        // The containers whose place an arm copied into its temp: `bound` views none of them.
        let mut left: Vec<u16> = Vec::new();
        let mut materialised = false;
        // A KEYED binding is not one of them: `OpReplaceKeyed` copies the arm that ran into the
        // binding's own store, so the binding owns that copy and each temp keeps its own free.
        let keyed = bound != u16::MAX && crate::parser::vectors::is_keyed(function.tp(bound));
        self.lift_arm_tails_into(
            node,
            home,
            bound,
            function,
            data,
            &mut copied,
            &mut viewed,
            &mut called,
            &mut left,
            &mut materialised,
        );
        // Nor does it borrow a `??` temp an arm hands back (`f(a) ?? r(2)`, `r` a function value):
        // named as borrowed, the binding's own copy was released by nothing
        // (`LOFT_NO_KEYED_JOIN_OWNS=1` names it).
        if keyed {
            called.clear();
            if !crate::env_once!(std::env::var_os("LOFT_NO_KEYED_JOIN_OWNS").is_some()) {
                viewed.clear();
            }
        }
        self.move_lifted_drops(&copied, function, data);
        if bound == u16::MAX || (copied.is_empty() && viewed.is_empty() && called.is_empty()) {
            return materialised;
        }
        // A binding assigned elsewhere keeps the parser's fact: the runtime join bind copies
        // its arms there, and naming a hoist here would make it a borrow at every Set it has.
        if self.multi_assigned.contains(&bound) {
            // …but the FIRST of those Sets binds plainly where an arm is a lift's copy, so the
            // binding names the lift's store on that path, and a later rebind's displaced free and
            // the lift's own free would release it twice (loft#2475).  The copy was made FOR this
            // binding and moves into it at the bind ([`Scopes::lift_moves_into`]); where it does
            // not, the binding's frees decline where it names the lift, which releases its copy.
            // `LOFT_NO_LIFT_VIEW_GUARD=1` restores the double free.
            // The temp of an arm that is a call holds what the call answered, and is one of them.
            let kept: Vec<u16> = copied
                .iter()
                .map(|&(_, tmp)| tmp)
                .chain(called.iter().copied())
                .filter(|&t| !self.lift_moves_into(bound, t, function, data))
                .collect();
            self.note_lift_viewers(bound, &kept);
            return materialised;
        }
        // From here the binding BORROWS its per-arm temps and releases nothing, so an arm it was
        // owning has no owner left: a minting call's answer lives only in the value the join
        // hands over, because the call's `__ref_N` buffer starts as the null sentinel and a
        // callee handed null mints a store of its own.  Each such arm is given a temp too —
        // `x = a ?? mk(7)` then owns `mk(7)`'s store on the path that made it, exactly as the
        // `if` spelling of the same join does through its `join-arm-owner` block
        // (`formal/heap-history.md` D-heap-16).
        let mut owned: Vec<u16> = Vec::new();
        self.lift_owned_call_tails(node, home, function, data, &mut owned);
        // loft#1623 — every frame-owned temp this join's value may live in, recorded against the
        // binding that borrows them.  Three sources and the third is why this is a record rather
        // than a dep read: the arm lifts (`copied`), the minting-call arms this pass just gave a
        // temp (`owned`), and the arms the PARSER already owns, whose `join-arm-owner` `__ref_N`
        // the binding's dep list never names.
        let mut holders: Vec<u16> = copied.iter().map(|&(_, t)| t).collect();
        holders.extend(called.iter().copied());
        for w in owned
            .iter()
            .copied()
            .chain(construction_work_refs(node, function, data))
        {
            if !holders.contains(&w) {
                holders.push(w);
            }
        }
        // @FR-O-Complete, @FR-L-CapOwn (loft#2131) — the same holders are the binding's JOIN
        // OWNERS: the stores it may hold, one per path, settled by store identity wherever a
        // closure record adopts the binding.  Without them the capture side saw one dep (the
        // copied arm's lift) and no join, so a record that leaves the frame adopted the binding
        // while the frame still freed every arm — the escaping closure read a released store.
        if bound != u16::MAX && holders.len() > 1 {
            function.add_join_owners(bound, &holders);
        }
        if bound != u16::MAX && !holders.is_empty() {
            let slot = self.join_holders.entry(bound).or_default();
            for w in holders {
                if !slot.contains(&w) {
                    slot.push(w);
                }
            }
        }
        let mut deps: Vec<u16> = function.tp(bound).depend().clone();
        for tmp in owned {
            deps.push(tmp);
        }
        // A `??` hoist the join hands back as an arm is a binding the join BORROWS on that
        // path — say so, or the joined binding reads as owning what the hoist holds, and a
        // return of it cannot be seen to hand the hoist's store out.
        for x in viewed {
            if !deps.contains(&x) {
                deps.push(x);
            }
        }
        let lifted: Vec<u16> = copied.iter().map(|&(_, tmp)| tmp).collect();
        for &(src, _) in &copied {
            if !mentions_var_outside(node, src, &lifted) {
                deps.retain(|&d| d != src);
            }
        }
        if function.is_captured(bound) {
            drop_unread(node, &copied, &left, &mut deps);
        }
        for tmp in copied
            .iter()
            .map(|&(_, tmp)| tmp)
            .chain(called.iter().copied())
        {
            if !deps.contains(&tmp) {
                deps.push(tmp);
            }
        }
        // `@FR-H-Move` — a temp whose store the bind takes is reset behind it: the binding borrows
        // none of those, and releases what it took.
        if !crate::keys::moved_arm_store_off() {
            let moved = super::scan_set::moved_join_holders(node, function, data);
            deps.retain(|d| !moved.contains(d));
        }
        function.depend_on_all(bound, &deps);
        materialised
    }

    /// Does an arm of the value branch `value` hand back a variable declared OUTSIDE the
    /// innermost loop this statement runs in — or a parameter, which every loop is inside?
    ///
    /// Moving such a variable into the binding moves it once per iteration, so from the second
    /// iteration on the arm reads a name `(H-Spent)` has already spent.  Not a variable the
    /// loop's body refills on every pass (`x = a ?? mk(); a = x`): the next pass reads the new
    /// value, so that move is the one-pass move the written-out arms already decide.
    pub(super) fn arm_source_outlives_loop(&self, value: &Value, function: &Function) -> bool {
        branch_tail_vars(value)
            .iter()
            .any(|&src| self.source_outlives_loop(src, function))
    }

    /// Is `src` a variable declared OUTSIDE the innermost loop this statement runs in — or a
    /// parameter, which every loop is inside?
    ///
    /// The per-source half of [`Self::arm_source_outlives_loop`], and ONE home for it, because
    /// the two deciders that read it must agree: the per-arm write-out declines such a branch,
    /// and [`Self::lift_join_arm_tails`] keeps the release with the source for the same reason.
    /// A `(H-Spent)` name may be moved once, and a source outside the loop is moved once per
    /// ITERATION — so the second pass reads a name already spent, and whichever side the
    /// release is put on it runs once per pass over ONE record.  Keeping it with the source is
    /// the answer that releases once; moving it to the per-iteration lift doubles it
    /// (`ownership_drop_gate`'s `p_l1`).  Until the rules' error exists, this is the fallback
    /// both sites take.
    fn source_outlives_loop(&self, src: u16, function: &Function) -> bool {
        !self.loops.is_empty()
            && !function.is_compiler_generated(src)
            && self
                .var_scope
                .get(&src)
                .is_none_or(|&home| self.loop_depth_at(home) < self.loops.len())
            && !self
                .loop_refills
                .last()
                .is_some_and(|refilled| refilled.contains(&src))
    }

    /// `@FR-O-Owner`, `@FR-H-Free` — a tuple releases nothing of a member it views, so a record that
    /// an arm of such a member's choice makes (`p = (if k { mk() } else { nd(x) }, 1)`, the return
    /// of `nd` naming `x`) takes a temp of its own, declared at `home`, where the tuple lives.
    /// `tp` is the type of the name bound to the tuple, `None` for one handed to a call straight,
    /// which owns no member.  A member that is one call has its owner from the parser.  Answers
    /// whether an arm took a temp.
    pub(super) fn lift_viewed_member_arms(
        &mut self,
        node: &mut Value,
        tp: Option<&Type>,
        home: u16,
        function: &mut Function,
        data: &Data,
    ) -> bool {
        let Value::Tuple(items) = node.unspan_mut() else {
            return false;
        };
        let mut lifted = false;
        for (at, item) in items.iter_mut().enumerate() {
            let elem = tp.and_then(|t| match t.base() {
                Type::Tuple(elems) => elems.get(at),
                _ => None,
            });
            if matches!(item.unspan(), Value::Tuple(_)) {
                lifted |= self.lift_viewed_member_arms(item, elem, home, function, data);
            // @FR-O-Proxy asks oracle — the class of each arm's own call is asked beside it.
            } else if elem.is_none_or(|e| !e.depend().is_empty())
                && super::witness::has_an_arm_that_names_its_argument(item, data)
            {
                let mut temps = Vec::new();
                self.lift_owned_call_tails(item, home, function, data, &mut temps);
                lifted |= !temps.is_empty();
            }
        }
        lifted
    }

    /// Give every arm tail that is a bare call MINTING a record a `__lift_N` temp of its own —
    /// `{ __lift_N = <call>; __lift_N }`, declared at `home` — and collect the temps in `out`.
    ///
    /// For a join whose binding [`Self::lift_join_arm_tails`] marks as a borrow: the binding
    /// does not release what an arm hands it, so a store minted solely on one arm needs an
    /// owner on that arm's path.  The `__lift_N` temp owns it and stays null on every other
    /// arm.  Arms already lifted by [`Self::arm_bind`] or given a `__ref_N` owner by the
    /// parser end in their temp rather than a bare call.
    fn lift_owned_call_tails(
        &mut self,
        node: &mut Value,
        home: u16,
        function: &mut Function,
        data: &Data,
        out: &mut Vec<u16>,
    ) {
        match node {
            Value::Span(b) => self.lift_owned_call_tails(&mut b.1, home, function, data, out),
            Value::If(_, t, f) => {
                self.lift_owned_call_tails(t, home, function, data, out);
                self.lift_owned_call_tails(f, home, function, data, out);
            }
            Value::Block(bl) if !matches!(bl.result, Type::Void | Type::Null) => {
                if let Some(last) = bl.operators.last_mut() {
                    self.lift_owned_call_tails(last, home, function, data, out);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    self.lift_owned_call_tails(last, home, function, data, out);
                }
            }
            Value::Call(d, _) => {
                let Some(tp) = self
                    .arm_call_owner(*d, node, u16::MAX, data, function)
                    .filter(|tp| tp.base().heap_def_nr().is_some())
                else {
                    return;
                };
                let tmp = self.new_lift_var(function, &tp);
                self.var_scope.insert(tmp, home);
                self.lift_decl_depth.insert(tmp, self.loop_depth_at(home));
                let tail = std::mem::replace(node, Value::Null);
                *node = Value::Insert(vec![v_set(tmp, tail), Value::Var(tmp)]);
                out.push(tmp);
            }
            _ => {}
        }
    }

    /// `@FR-G-Own`, `@FR-H-Free` — give every VECTOR a generator step hands to a binding that
    /// borrows (`y = if c { h#next } else { [8] }`, whose literal arm lives in a buffer of its
    /// own) a holder for the function's life, as the buffer of a call's vector answer is.  The
    /// binding releases nothing, so the step's store was owned by nobody.  A binding that owns
    /// adopts the step's store and needs none.
    ///
    /// Made before the scan, which places each exit's frees as it reaches it: a holder made at
    /// the bind is missing from every exit ahead of it.
    ///
    /// `@FR-F-Ret` — a function that answers through its caller's buffer (`if c { h#next }
    /// else { [8] }` as its value) copies such a vector into that buffer from its holder: the
    /// caller reads the answer as the buffer's and releases no other store.
    pub(super) fn hold_borrowed_steps(
        &mut self,
        code: &mut Value,
        function: &mut Function,
        data: &Data,
    ) {
        code.map_nodes(&mut |n| {
            if let Value::Set(v, rhs) = n
                && matches!(function.tp(*v).base(), Type::Vector(..))
                && !function.tp(*v).depend().is_empty()
                && !function.proxy_says_owned(*v)
            {
                self.hold_step_results(rhs, None, function, data);
            }
        });
        let returned = data.def(self.d_nr).returned();
        if let Type::Vector(elem, deps) = returned.base()
            && !deps.is_empty()
            && let Some(buffer) = hidden_return_buffer_var(self.d_nr, function, data)
            && let Some(elem) = data.vector_element_type(elem, self.database)
        {
            let into = Some((buffer, i32::from(elem)));
            code.map_nodes(&mut |n| {
                if let Value::Return(value) = n {
                    self.hold_step_results(value, into, function, data);
                }
            });
            self.hold_step_results(code, into, function, data);
        }
    }

    /// Hold every step vector `node` can result in; `into` names the buffer it is then copied
    /// to, with the id of its elements' type.
    fn hold_step_results(
        &mut self,
        node: &mut Value,
        into: Option<(u16, i32)>,
        function: &mut Function,
        data: &Data,
    ) {
        match node.unspan_mut() {
            Value::If(_, t, f) => {
                self.hold_step_results(t, into, function, data);
                self.hold_step_results(f, into, function, data);
            }
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last_mut() {
                    self.hold_step_results(last, into, function, data);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    self.hold_step_results(last, into, function, data);
                }
            }
            step => {
                let Some(item) =
                    crate::coroutine_layout::step_hands_over(data, function, self.database, step)
                else {
                    return;
                };
                let (elem, opt) = item.peel_optional();
                if !matches!(elem, Type::Vector(..)) {
                    return;
                }
                let tp = Self::reopt(opt, elem.with_deps(&Deps::none()));
                let holder = self.new_buffer_var(function, &tp);
                function.mark_inline_ref(holder);
                self.var_scope.insert(holder, 1);
                let held = Value::Var(holder);
                let answer = match into {
                    None => held.clone(),
                    // An ended generator's answer is absent, which the buffer cannot say.
                    Some((buffer, elem)) => Value::If(
                        Box::new(Value::Call(
                            data.def_nr("OpVectorIsNull"),
                            vec![held.clone()],
                        )),
                        Box::new(Value::Call(data.def_nr("OpNullRefSentinel"), vec![])),
                        Box::new(Value::Insert(vec![
                            Value::Call(
                                data.def_nr("OpReplaceVector"),
                                vec![Value::Var(buffer), held, Value::Int(elem)],
                            ),
                            Value::Var(buffer),
                        ])),
                    ),
                };
                let value = std::mem::replace(step, Value::Null);
                *step = Value::Insert(vec![v_set(holder, value), answer]);
            }
        }
    }

    /// The walk behind [`Self::lift_join_arm_tails`]; `copied` collects `(source, temp)` for
    /// every VARIABLE arm that was copied into a temp, `viewed` every `??` hoist temp an arm
    /// hands back as it is.
    #[allow(clippy::too_many_arguments)]
    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn lift_arm_tails_into(
        &mut self,
        node: &mut Value,
        home: u16,
        bound: u16,
        function: &mut Function,
        data: &Data,
        copied: &mut Vec<(u16, u16)>,
        viewed: &mut Vec<u16>,
        called: &mut Vec<u16>,
        left: &mut Vec<u16>,
        materialised: &mut bool,
    ) {
        match node {
            Value::Span(b) => {
                self.lift_arm_tails_into(
                    &mut b.1,
                    home,
                    bound,
                    function,
                    data,
                    copied,
                    viewed,
                    called,
                    left,
                    materialised,
                );
            }
            Value::If(_, t, f) => {
                self.lift_arm_tails_into(
                    t,
                    home,
                    bound,
                    function,
                    data,
                    copied,
                    viewed,
                    called,
                    left,
                    materialised,
                );
                self.lift_arm_tails_into(
                    f,
                    home,
                    bound,
                    function,
                    data,
                    copied,
                    viewed,
                    called,
                    left,
                    materialised,
                );
            }
            Value::Block(bl) if !matches!(bl.result, Type::Void | Type::Null) => {
                if let Some(last) = bl.operators.last_mut() {
                    self.lift_arm_tails_into(
                        last,
                        home,
                        bound,
                        function,
                        data,
                        copied,
                        viewed,
                        called,
                        left,
                        materialised,
                    );
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    self.lift_arm_tails_into(
                        last,
                        home,
                        bound,
                        function,
                        data,
                        copied,
                        viewed,
                        called,
                        left,
                        materialised,
                    );
                }
            }
            Value::CallRef(..) | Value::Call(..) | Value::Var(_) | Value::TupleGet(..) => {
                let src = if let Value::Var(x) = node {
                    Some(*x)
                } else {
                    None
                };
                let place = projected_root(data, node);
                // `@FR-I-For`, `@FR-Col-Group` — a name for the list itself takes no copy of it.
                let names_the_list = src.is_some()
                    && bound != u16::MAX
                    && function.is_amp_link(bound)
                    && matches!(function.tp(bound).base(), Type::Vector(..));
                let answer = if names_the_list {
                    None
                } else {
                    self.arm_bind(node, bound, data, function, materialised)
                };
                if let Some(x) = src
                    && is_discharge_hoist(function, x)
                    && crate::data::is_dbref(function.tp(x).base())
                    && (answer.is_none() || !function.is_captured(bound))
                {
                    viewed.push(x);
                }
                match answer {
                    Some(ArmBind::Bind(tp)) => {
                        let tmp = if let Some(t) = self.take_pre_lift(bound, &tp, function) {
                            self.attach_pending_join_witness(t);
                            t
                        } else {
                            self.new_lift_var(function, &tp)
                        };
                        self.var_scope.insert(tmp, home);
                        self.lift_decl_depth.insert(tmp, self.loop_depth_at(home));
                        let tail = std::mem::replace(node, Value::Null);
                        *node = Value::Insert(vec![v_set(tmp, tail), Value::Var(tmp)]);
                        if let Some(src) = src {
                            copied.push((src, tmp));
                        } else if !call_arm_holders_off() {
                            called.push(tmp);
                            if let Some(root) = place {
                                left.push(root);
                            }
                        }
                    }
                    Some(ArmBind::CopyVector { tp, elem }) => {
                        // The binding's materialise buffer where the pass before the scan made
                        // one: that buffer is in every exit's frees, where one made here is
                        // missing from each exit the scan already placed — an early `return`
                        // before the bind leaked the entry-allocated store
                        // (`LOFT_ARM_COPY_FRESH_BUFFER=1`).
                        let tmp = if bound != u16::MAX
                            && !crate::env_once!(
                                std::env::var_os("LOFT_ARM_COPY_FRESH_BUFFER").is_some()
                            ) {
                            self.materialise_buffer(function, &tp, bound)
                        } else {
                            self.new_buffer_var(function, &tp)
                        };
                        let tail = std::mem::replace(node, Value::Null);
                        *node = Value::Insert(vec![
                            Value::Call(
                                data.def_nr("OpReplaceVector"),
                                vec![Value::Var(tmp), tail, Value::Int(elem)],
                            ),
                            Value::Var(tmp),
                        ]);
                        if let Some(src) = src {
                            copied.push((src, tmp));
                        }
                    }
                    None => {}
                }
            }
            _ => {}
        }
    }

    /// `@FR-O-Owner`, `@FR-H-Free` — is `bound` a view of what the arm it takes answers, though the
    /// arm's call makes it a record of its own?  A return that names an argument the call copies
    /// (`witness::copies_what_it_names`) types the name as a view, which releases nothing, and a
    /// witness of it counts every such choice as a view.  Between a name typed as a view and a
    /// class that says "owned" the record had no owner, or two where a later assignment made the
    /// name one (loft#3643).
    fn views_its_arms(&self, bound: u16, function: &Function) -> bool {
        // @FR-O-Proxy asks oracle — the class of the arm's own call is asked beside it.
        self.owner_witness.contains_key(&bound)
            || !function.tp(bound).depend().is_empty() && !function.proxy_says_owned(bound)
    }

    /// Who owns the record an arm's CALL answers: `None` where the binding that takes the arm
    /// does, or where the call makes none; else the type of the temp that has to.  The one
    /// question for every arm, asked before the lift, and again of a binding the lift made a view
    /// ([`Self::lift_owned_call_tails`]); `u16::MAX` where no binding owns what it is handed.
    fn arm_call_owner(
        &self,
        d: u32,
        tail: &Value,
        bound: u16,
        data: &Data,
        function: &Function,
    ) -> Option<Type> {
        // `@FR-G-Own` — a generator step's answer is the arm's own store: a binding that owns
        // adopts it, one that borrows had it held before the scan
        // ([`Self::hold_borrowed_steps`]), and an argument's branch binds nothing.
        if let Some(item) =
            crate::coroutine_layout::step_hands_over(data, function, self.database, tail)
        {
            let (elem, opt) = item.peel_optional();
            return (bound == u16::MAX).then(|| Self::reopt(opt, elem.with_deps(&Deps::none())));
        }
        let def = data.def(d);
        if !data.loft_defined(d) {
            return None;
        }
        // `@FR-B-RefType-Return`, `@FR-H-DropOnce` — a call that answers a place binds as that
        // place does.  A record with a drop hook and no copy of its own stays a view: a temp
        // copied from it runs the hook of a record its owner still holds (loft#3185).
        if def.returned_ref
            && crate::keys::lent_answer_copy()
            && def.returned().heap_def_nr().is_some_and(|r| {
                data.drop_cascade_nr(r) != u32::MAX && !crate::lease::leases_whole(data, r)
            })
        {
            return None;
        }
        let (returned, opt) = def.returned().peel_optional();
        let tp = match returned {
            Type::Reference(r, _) => Type::Reference(*r, Deps::none()),
            Type::Enum(r, true, _) => Type::Enum(*r, true, Deps::none()),
            _ => return None,
        };
        // `None` means "no temp needed", the answer for a tail whose binding owns it.
        // Declining on `Unknown` would BIND a temp on a shape the oracle cannot read, which
        // adds a store rather than withholding a free; the safe direction here is not
        // obviously the conservative one.
        let own = crate::use_analysis::ownership_of(data, self.d_nr, tail);
        let binding_owns = bound != u16::MAX
            && !(super::witness::copies_what_it_names(data, d, own)
                && self.views_its_arms(bound, function));
        let held = own == crate::use_analysis::Own::Unknown
            || binding_owns && own == crate::use_analysis::Own::Owned;
        (!held).then(|| Self::reopt(opt, tp))
    }

    /// `@FR-L-CapOwn` — the closure a function value answers in an arm is the binding's, as the one a
    /// call by name answers is: a temp that held it too would release it a second time.
    /// `LOFT_NO_ARM_CLOSURE_BINDING=1` gives it the temp.
    fn binding_takes_closure(bound: u16, function: &Function) -> bool {
        bound != u16::MAX
            && matches!(function.tp(bound).base(), Type::Function(..))
            && !crate::env_once!(std::env::var_os("LOFT_NO_ARM_CLOSURE_BINDING").is_some())
    }

    /// What gives this arm tail a binding of its own, or `None` where the arm keeps the value
    /// it has.  The answer is what the SINGLE bind `t = <tail>` would leave `t` holding, and
    /// the temp is bound by that single bind's own lowering — nothing here re-derives a copy:
    ///
    ///   * a fn-ref call — [`Self::arm_callref_lift_type`];
    ///   * a named call answering a RECORD the caller must COPY (`@FR-O-Move`: a borrowed or
    ///     `Join` return; codegen's `callee_of` arm is the copy) — an owned temp.  A named
    ///     call's OWNED record and every named COLLECTION return stay: the binding owns what
    ///     they hand it, and where the lift makes the binding a borrow instead,
    ///     [`Self::lift_owned_call_tails`] gives the record arm a temp of its own;
    ///   * a plain VARIABLE, which a plain bind COPIES (`@FR-B-Copy`) — a record temp bound
    ///     from it (codegen copies a same-struct `Var` bind on its first and every later
    ///     Set), or a vector buffer refilled from it (`OpReplaceVector`).  Not a compiler temp
    ///     — a `__lift_N` is this rewrite's own product, an `_elm_N` a slot inside a container
    ///     — except a null-discharge HOIST on a binding the walk has NAMED: there the temp
    ///     holds the subject projection (`@FR-B-View-Depth`) and copies exactly as the inline
    ///     spelling of it does.  Not the binding itself (`r = if c { r } else { … }`), whose
    ///     transition free already reads that it is read.  Not a keyed collection, which
    ///     `OpReplaceKeyed` copies whatever the arm.  Not a `&` binding, which has no
    ///     `Var`-copy lowering to hand the temp to.  A struct-`Enum` variable IS one: it is
    ///     the same heap record shape as a struct (`Type::heap_def_nr`), and both emitters
    ///     copy its `Var` bind.
    ///
    /// The fallback `None` is *"the join borrows this arm as it did"*: a literal or a
    /// comprehension owns through its per-site buffer, a projection is a view, and a shape
    /// this cannot read costs the alias or the leak it already had — never a free of a store
    /// the caller still names.
    fn arm_bind(
        &mut self,
        tail: &Value,
        bound: u16,
        data: &Data,
        function: &Function,
        materialised: &mut bool,
    ) -> Option<ArmBind> {
        match tail.unspan() {
            // A PROJECTION tail, when the joined binding is one `(B-View)`'s materialise clause
            // names: this arm VIEWS a container that is disturbed while the binding is live, so
            // this path needs a store of its own — `(O-Complete)`, per binding and per PATH.
            // An owned temp is how it gets one: `__lift_N = h.inner` carrying no deps is the
            // plain projection bind the F1 materialise already copies on both backends, so
            // nothing here re-derives a copy, which is this function's whole contract.
            //
            // Gated on the walk's answer and not on the shape, because a projection arm whose
            // container is NEVER disturbed must keep aliasing — that is what `(B-View)` is for,
            // and copying it would lose a write that lands today.  Only the ARM is rewritten;
            // an arm that mints keeps its own store and the join reconciles them as before.
            // A tuple's member is such a place too: the tuple releases it (loft#3074).
            Value::Call(..) | Value::CallRef(..) | Value::TupleGet(..)
                if bound != u16::MAX
                    && self.views_to_materialise.contains_key(&bound)
                    && (names_a_member(data, tail.unspan())
                        || matches!(function.tp(bound).base(), Type::Vector(_, _))
                            && super::places::answers_a_place(data, function, tail)) =>
            {
                *materialised = true;
                let (base, opt) = function.tp(bound).peel_optional();
                match base {
                    Type::Reference(r, _) => Some(ArmBind::Bind(Self::reopt(
                        opt,
                        Type::Reference(*r, Deps::none()),
                    ))),
                    Type::Enum(r, true, _) => Some(ArmBind::Bind(Self::reopt(
                        opt,
                        Type::Enum(*r, true, Deps::none()),
                    ))),
                    // A COLLECTION arm needs the copy EMITTED, not just a temp bound: the
                    // vector bind's copy-vs-view is decided at PARSE time, so a temp typed
                    // without deps arrives too late to be heard.  Same buffer-and-refill the
                    // whole-vector copy takes, reached here because the walk NAMES a
                    // collection view on this tree — the same idea is inert where it does not.
                    Type::Vector(inner, _) => {
                        let wrapper = data.vector_wrapper_name(inner);
                        if data.name_type(&wrapper, data.def(self.d_nr).source) == u16::MAX {
                            return None;
                        }
                        let elem = data.vector_element_type(inner, self.database)?;
                        Some(ArmBind::CopyVector {
                            tp: Type::Vector(inner.clone(), Deps::none()),
                            elem: i32::from(elem),
                        })
                    }
                    _ => None,
                }
            }
            Value::CallRef(_, _) if Self::binding_takes_closure(bound, function) => None,
            Value::CallRef(_, _) => self
                .arm_callref_lift_type(tail, data, function)
                .map(ArmBind::Bind),
            Value::Call(d, _) => self
                .arm_call_owner(*d, tail, bound, data, function)
                .map(ArmBind::Bind),
            Value::Var(x) => {
                // A branch consumed as a call ARGUMENT binds nothing: the argument ALIASES
                // the caller's variable (calls.md F-ParamHeap), and a callee that hands its
                // argument back must hand back that variable's store, not a temp's.  Copying
                // the arm there gave D-own-16's `c = maybe_b(c ?? M {}, i)` a temp that died
                // at the statement while `c` still named it.
                // The arm names the binding itself through the split `@FR-B-Scope` made of its name
                // (`var_mapping`): the parser's number is the ended binding's, the bound is the
                // split's.  A split exists only once the earlier binding ended, so an arm naming
                // the name here can only mean the binding being rebound.  Unmapped, `x = alt(x)
                // ?? x` after an ended `x` deep-copied `x` on every run.
                // `LOFT_NO_SELF_REBIND_MAPPED=1` compares the parser's number.
                let mapped =
                    if crate::env_once!(std::env::var_os("LOFT_NO_SELF_REBIND_MAPPED").is_some()) {
                        *x
                    } else {
                        *self.var_mapping.get(x).unwrap_or(x)
                    };
                if bound == u16::MAX || *x == bound || mapped == bound {
                    return None;
                }
                // A compiler temp is not a plain variable a bind may copy: a `__lift_N` is
                // this rewrite's own product and an `_elm_N` is a slot inside a container.
                // The ONE exception is a null-discharge HOIST on a binding the walk has named
                // as a view to materialise.  There the arm is the subject PROJECTION wearing
                // the temp the lowering hoisted it into — the arm right above copies that same
                // projection when it is spelled inline — and `(H-Materialise)` gives the path
                // a store of its own, which is what makes `c = v[1] ?? d` agree with `c = v[1]`
                // across a disturbance of `v`.
                //
                // Gated on the walk's answer and not on the shape, for the reason the
                // projection arm states: a discharge whose container is NEVER disturbed must
                // keep aliasing, and copying it would lose a write that lands today.
                //
                // A hoist that holds a WHOLE local is the other exception, and it needs no walk:
                // `(e as B?) ?? d`, `(if c { s } else { null }) ?? d` hand the binding the local
                // itself, which `(B-Copy)` copies wherever it is spelled — the temp only saved a
                // second evaluation of the subject (`whole_value_hoists_in`).
                if function.is_compiler_generated(*x) && !self.whole_value_hoists.contains(x) {
                    if !((is_discharge_hoist(function, *x)
                        || self.arm_projection_temps.contains(x))
                        && self.views_to_materialise.contains_key(&bound))
                    {
                        return None;
                    }
                    *materialised = true;
                }
                // Only for a binding the join is the ONE assignment of.  A binding assigned
                // elsewhere as an owner — first bound by a plain copy and re-bound from the
                // join, `r = x; for … { r = v[i] ?? x }` — takes the runtime join bind
                // (`OpBindOrCopy` in codegen), which copies whatever the join hands it; lifting
                // there would turn one binding's fact into a borrow at every one of its Sets
                // and orphan the copies the others made (`@FR-O-Latest`: the fact belongs to
                // the assignment, and a type-level list cannot carry two).
                //
                // Unless the walk has NAMED this binding, which is a fact about THIS
                // assignment and not about the type: the arm needs a store of its own or the
                // binding aliases a container that has been disturbed under it.  Nothing
                // type-level is claimed either way — `lift_join_arm_tails` skips the dep
                // rewrite for a multi-assigned binding on its own, so the copy lands and the
                // other Sets keep the fact they had.  The PROJECTION arm above never asked
                // this question, so a `c = Box{…}; c = v[1] ?? Box{…}` differed from its
                // inline twin only in which of the two arms the projection was spelled in.
                // A whole-value hoist bound into a binding the parser typed as a VIEW is the
                // same kind of fact: no runtime join bind copies into a borrow, so without the
                // lift `t = S{…}; t = (if c { s } else { null }) ?? d` aliased `s`.
                // An owner-typed binding keeps the runtime copy it already gets.
                // @FR-O-Proxy asks copy — chooses whether this arm copies; authorises no free.
                let whole_into_view = (self.whole_value_hoists.contains(x)
                    || !function.is_compiler_generated(*x))
                    && !function.tp(bound).depend().is_empty();
                // A binding's FIRST assignment is the exception: no other Set has given it a
                // store yet, and the deps strip makes it an owner from here on, so a plain adopt
                // of a variable's store would let its next rebind release that variable's — the
                // caller's record for a parameter arm (`@FR-B-Copy`).  The lift copies
                // the arm as the bare `at = a` copies it, and `lift_join_arm_tails` keeps the
                // binding's own fact for a multi-assigned binding.  A WITNESSED binding lifts on
                // every assignment (`@FR-O-Witness`, `@FR-B-Copy`): no runtime join bind copies
                // into it, and its witness releases what it owns without copying anything, so
                // without the lift the binding ALIASED the local and a write through it changed
                // that local (`x = alt(n) ?? d; x.k = 9` wrote `d.k`).  Not where the copy carries
                // a drop hook: there it is a MOVE (`@FR-H-Move`), the source is not read again
                // (`read-after-move`), and the binding takes the record whose hook runs at its
                // displacement (`@FR-H-Drop`), which a lift's own release would run late.
                // `LOFT_NO_WITNESSED_ARM_LIFT=1` leaves a witnessed binding unlifted.
                let witnessed_lifts = self.owner_witness.contains_key(&bound)
                    && !copy_carries_drop(function, data, bound, function.tp(*x))
                    && !crate::env_once!(std::env::var_os("LOFT_NO_WITNESSED_ARM_LIFT").is_some());
                if self.multi_assigned.contains(&bound)
                    && !self.views_to_materialise.contains_key(&bound)
                    && !whole_into_view
                    && !witnessed_lifts
                    && (self.first_set != bound || self.owner_witness.contains_key(&bound))
                {
                    return None;
                }
                let (base, opt) = function.tp(*x).peel_optional();
                match base {
                    Type::Reference(r, _) => Some(ArmBind::Bind(Self::reopt(
                        opt,
                        Type::Reference(*r, Deps::none()),
                    ))),
                    // A struct-enum is the same heap record shape (`Type::heap_def_nr`), and
                    // codegen copies its `Var` bind exactly as a struct's.
                    Type::Enum(r, true, _) => Some(ArmBind::Bind(Self::reopt(
                        opt,
                        Type::Enum(*r, true, Deps::none()),
                    ))),
                    Type::Vector(inner, _) => {
                        // The buffer's function-entry allocation names the wrapper type by
                        // name; a vector kind this program never built has none, and the
                        // refill op names the element type only the registry knows.
                        let wrapper = data.vector_wrapper_name(inner);
                        if data.name_type(&wrapper, data.def(self.d_nr).source) == u16::MAX {
                            return None;
                        }
                        let elem = data.vector_element_type(inner, self.database)?;
                        Some(ArmBind::CopyVector {
                            tp: Type::Vector(inner.clone(), Deps::none()),
                            elem: i32::from(elem),
                        })
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The type a per-arm temp takes for this fn-ref call, or `None` where the arm keeps the
    /// value it has: the target must resolve and the fn-ref must capture no store the oracle
    /// cannot name.  What the temp is typed as is what the SINGLE bind of that call would leave
    /// the binding holding — `@FR-O-Complete` asks for the fact per binding, per path, and the
    /// temp is that binding:
    ///
    ///   * an OWNED return — the closure minted the store — is adopted, so the temp owns;
    ///   * a BORROWED return is what `@FR-O-Move` says the caller COPIES: a record's bind does
    ///     that in codegen (`callee_of`, the same arm a direct call takes), and a collection
    ///     is copied by the CALLEE into its per-call buffer — so both own.  A collection the
    ///     callee hands back as a raw view (`returns_borrowed_view`, a keyed field or an index
    ///     read, which the delivery does not copy) is the one shape left alone: the join then
    ///     borrows the caller's store on that arm, which is the view it always was;
    ///   * a `Join` return is the runtime question: a record temp owns either way through the
    ///     bound spelling's `OpBindOrCopy`, and a collection temp carries the base as its dep,
    ///     which is what `scan_set` reads to free it by identity.
    ///
    /// The fallback `None` is *"this arm hands the join a value the join may keep borrowing"*:
    /// an unresolved target or a blocked capture answers as before (the arm's store leaks
    /// rather than being freed under a caller), and a view stays a view.
    fn arm_callref_lift_type(&self, val: &Value, data: &Data, function: &Function) -> Option<Type> {
        let Value::CallRef(v_nr, _) = val.unspan() else {
            return None;
        };
        // `@FR-B-RefType-Return` — a function value that answers a place gives the arm a record
        // copied from it, as [`Self::arm_call_owner`] gives the same call by name; a collection
        // is copied where the walk names the binding ([`Self::arm_bind`]).
        if crate::use_analysis::callref_answers_a_place(function, val) {
            let Type::Function(_, ret, ..) = function.tp(*v_nr).peel_link() else {
                return None;
            };
            let rec = ret.heap_def_nr()?;
            if crate::keys::lent_answer_copy()
                && data.drop_cascade_nr(rec) != u32::MAX
                && !crate::lease::leases_whole(data, rec)
            {
                return None;
            }
            let (returned, opt) = ret.peel_optional();
            return Some(Self::reopt(opt, returned.with_deps(&Deps::none())));
        }
        let d_nr = match self.fnref_target.get(v_nr).copied() {
            Some(d) if d != u32::MAX => d,
            // `@FR-O-Owner` — a function value nothing resolves (a parameter, a local bound to
            // two lambdas): the arm's answer is owned by the temp that takes it, as the same
            // call written without the branch is.
            _ if crate::keys::opaque_call_tail_lift() => {
                return self.callref_owned_return(val, data, function, u32::MAX);
            }
            _ => return None,
        };
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        if def_body.code == Value::Null
            || crate::use_analysis::callref_capture_blocks(data, self.d_nr, val)
        {
            return None;
        }
        let _ = function;
        let (returned, opt) = def.returned().peel_optional();
        let record = matches!(returned, Type::Reference(_, _) | Type::Enum(_, true, _));
        let witness = match crate::use_analysis::ownership_of(data, self.d_nr, val) {
            crate::use_analysis::Own::Join { base } => {
                if base == u16::MAX {
                    return None;
                }
                if record {
                    Deps::none()
                } else {
                    Deps::frame1(base)
                }
            }
            // Under `LOFT_OWN_DECLINES=witness`, decline on `Unknown`; off by default because
            // the `Owned | Unknown` arm below inspects the callee directly when the `CallRef`
            // summary cannot name a base, and skipping that inspection drops required lifts.
            crate::use_analysis::Own::Unknown if crate::keys::own_declines("witness") => {
                return None;
            }
            crate::use_analysis::Own::Owned | crate::use_analysis::Own::Unknown => {
                // ⚠ `Own::Owned` is ALSO the `CallRef` arm's fallback for a base it cannot
                // name — its own doc says so — so at a site that frees it is not a verdict.
                // A second hop reaches it: `fwd = fn(q) { inner(q) }` resolves (a fn-ref
                // capture is resolvable) and answers `Owned` because the base
                // arrives through the capture, while the callee's own type says the return
                // borrows `q`.  Taking that at face value gave the temp an unwitnessed free
                // of the CALLER's collection, one per evaluation.
                //
                // So ask the CALLEE, which is where the fact is: a return that borrows a
                // visible parameter is not owned, whatever the caller-side walk resolved.
                // Its DECLARED dep still names WHICH parameter, so the arm keeps a binding
                // and the store is decided per execution by identity against the argument —
                // the borrow arm hands back that store and declines, the mint arm is
                // distinct and frees.  With no nameable argument there is no witness, and
                // the arm keeps the leak it had rather than freeing blind.
                if def.returns_borrowed_view() {
                    let base =
                        crate::use_analysis::callref_declared_borrow_base(data, self.d_nr, val)?;
                    if self.multi_assigned.contains(&base) {
                        return None;
                    }
                    if record {
                        Deps::none()
                    } else {
                        Deps::frame1(base)
                    }
                } else {
                    Deps::none()
                }
            }
            crate::use_analysis::Own::Borrowed { .. } => {
                if !record && def.returns_borrowed_view() {
                    return None;
                }
                Deps::none()
            }
        };
        let tp = match returned {
            Type::Reference(d, _) => Type::Reference(*d, Deps::none()),
            Type::Enum(d, true, _) => Type::Enum(*d, true, Deps::none()),
            Type::Vector(inner, _) => Type::Vector(inner.clone(), witness),
            Type::Hash(d, k, _) => Type::Hash(*d, k.clone(), witness),
            Type::Sorted(d, k, _) => Type::Sorted(*d, k.clone(), witness),
            Type::Index(d, k, _) => Type::Index(*d, k.clone(), witness),
            Type::Radix(d, k, _) => Type::Radix(*d, k.clone(), witness),
            Type::Trie(d, k, _) => Type::Trie(*d, k.clone(), witness),
            _ => return None,
        };
        Some(Self::reopt(opt, tp))
    }
}

fn holds_return(node: &Value) -> bool {
    if matches!(node.unspan(), Value::Return(_)) {
        return true;
    }
    let mut found = false;
    node.for_each_child(&mut |child| found = found || holds_return(child));
    found
}

/// A record, a payload enum or a plain vector: what a value block hands out as a view.  Null or not is no matter.
fn is_heap(tp: &Type) -> bool {
    matches!(
        tp.base(),
        Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
    )
}
